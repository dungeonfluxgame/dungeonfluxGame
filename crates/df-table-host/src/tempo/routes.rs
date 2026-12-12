//! The tempo routes and the music director behind them.
//!
//! `Core` holds the loaded table, the journey's tempo run and what the director plays. Every
//! change of that state is a boundary: an impulse, `tempo tick`, `tempo reset` or a wake-up the
//! director scheduled when a change was held back by the minimum dwell. A boundary advances the
//! engine to the host clock, asks `cue::decide` which profile should play, and answers at once.
//! Nothing runs per frame and nothing waits for a composition: a profile whose track is not in the
//! library is skipped with an audit line, and `tempo prepare` is where tracks are made.
//!
//! A track change itself is slow (the fade takes seconds), so it is an order to the conductor, one
//! task that applies orders in turn and sleeps until the next scheduled wake-up. The conductor
//! starts with the first order and stops with the routes. An order carries the generation of the
//! run that made it, and a change of table or a reset makes older orders stale; a stale order is
//! dropped and logged.
//!
//! Audit lines (`TEMPO ...`): `table`, `reset`, `tick`, `impulse` (kind, strength, phase,
//! intensity, inertia, momentum, target, fatigue), `decision` (action, reason, the wanted and the
//! playing profile), `cue` (a finished track change), `cue_skipped`, `prepared` and
//! `refused verb=.. error=<key>`. The music itself writes its own `MUSIC` and `PLAYGROUND` lines.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

#[cfg(feature = "dev-surfaces")]
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::response::Response;
#[cfg(feature = "dev-surfaces")]
use axum::routing::{get, post};
use serde::Serialize;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use df_playground::controls::ControlsChange;
use df_playground::limits::MAXIMUM_VOLUME_PERCENT;
use df_playground::scene::SceneChange;
use df_table::ports::Clock as _;
use df_types::saturating_millis;

use super::cue::{Choice, Playing, decide, wanted};
use super::limits::{
    ORDER_QUEUE_CAPACITY, PAUSE_MUSIC_CREATION_DEFAULT, PAUSE_MUSIC_CREATION_ENV,
    PERSIST_THROTTLE_MS,
};
use super::request::{
    CreationPauseRequest, CreationPauseView, DecisionAction, DecisionReason, DecisionView,
    ImpulseRequest, PlayingView, PrepareReport, PrepareStatus, Prepared, RecentView, TableLoaded,
    TempoError, TempoView,
};
use super::run::{Moment, TempoRun};
use super::state_store::{
    PersistedRecentImpulse, PersistedTempoState, TEMPO_STATE_VERSION, load_from_dir, save_to_dir,
};
use super::table::MusicTable;
#[cfg(feature = "dev-surfaces")]
use crate::blocking::run_owned;
use crate::dev_http::{parse_body, reply};
use crate::media_library::media_directory;
use crate::music::routes::held_files;
use crate::music::{MusicService, MusicSource};
use crate::observe::WallClock;
use crate::playground::apply_scene_change;
use crate::state::AppState;

/// The addresses of the tempo dev API.
pub mod path {
    /// Where the journey's tempo stands and what the director plays (GET).
    pub const TEMPO: &str = "/dev/tempo";
    /// Posts one impulse (POST an `ImpulseRequest`).
    pub const IMPULSE: &str = "/dev/tempo/impulse";
    /// Moves the engine to now and lets the director decide (POST, no body).
    pub const TICK: &str = "/dev/tempo/tick";
    /// Starts the journey again and lets the director play the base (POST, no body).
    pub const RESET: &str = "/dev/tempo/reset";
    /// Loads a music table (POST the table file).
    pub const TABLE: &str = "/dev/tempo/table";
    /// Makes or finds every profile's track (POST, no body).
    pub const PREPARE: &str = "/dev/tempo/prepare";
    /// Pauses or resumes new music composition (POST `{"paused": true|false}`).
    pub const CREATION: &str = "/dev/tempo/creation";
}

/// The track that is audible: what the last volume change set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Audible {
    pub(super) file: String,
    pub(super) volume_percent: u8,
}

/// One volume change of a track change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FadeStep {
    pub(super) file: String,
    pub(super) volume_percent: u8,
    /// How long to wait before the next step.
    pub(super) wait_ms: u64,
}

/// Returns the single scene switch that hands `to_file` at `to_volume` to the client.
///
/// The browser's dual-deck equal-power crossfader handles smooth track transitions directly, so
/// the host emits one clean scene revision instead of stair-stepping volume changes across polls.
pub(super) fn fade_plan(
    _from: Option<&Audible>,
    to_file: &str,
    to_volume: u8,
    _crossfade_ms: u32,
) -> Vec<FadeStep> {
    vec![FadeStep {
        file: to_file.to_owned(),
        volume_percent: to_volume,
        wait_ms: 0,
    }]
}

/// A track change the director ordered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Switch {
    generation: u64,
    to: usize,
    file: String,
}

/// What the conductor is told.
enum Order {
    Switch(Switch),
    /// Decide again at this time (a change was held back by the dwell).
    Wake(Instant),
}

/// The loaded table with its run and what the director plays.
struct Loaded {
    table: Arc<MusicTable>,
    run: TempoRun,
    /// The cue the director decided on.
    playing: Option<Playing>,
    /// The track the page was last told to play.
    audible: Option<Audible>,
    last: Option<DecisionView>,
}

struct PersistMark {
    at_ms: u64,
    profile: Option<String>,
    mood: Option<String>,
    track_media: Option<String>,
}

#[derive(Default)]
struct Session {
    loaded: Option<Loaded>,
    /// Counts loads and resets; an order of an older one is stale.
    generation: u64,
    /// Where each profile's track came from at the last `tempo prepare`.
    sources: HashMap<String, MusicSource>,
    /// Last snapshot written to `<players_dir>/tempo-state.json`, used to throttle signal writes.
    last_persisted: Option<PersistMark>,
}

/// What a boundary leaves to do after it has answered.
struct Boundary {
    view: TempoView,
    switch: Option<Switch>,
    wake_at: Instant,
    persist: bool,
}

/// What moves the run at a boundary.
enum Step {
    /// A scheduled boundary of the director.
    Wake,
    Tick,
    Impulse(ImpulseRequest),
    Reset,
}

/// Reads the startup default for `creation_paused` from `DF_TEMPO_PAUSE_CREATION`, falling back
/// to [`PAUSE_MUSIC_CREATION_DEFAULT`].
fn initial_creation_paused() -> bool {
    match std::env::var(PAUSE_MUSIC_CREATION_ENV) {
        Ok(value) => match value.trim().to_ascii_lowercase().as_str() {
            "0" | "false" | "no" | "off" => false,
            "1" | "true" | "yes" | "on" => true,
            _ => PAUSE_MUSIC_CREATION_DEFAULT,
        },
        Err(_) => PAUSE_MUSIC_CREATION_DEFAULT,
    }
}

/// The state and the work of the director.
struct Core {
    app: Arc<AppState>,
    music: MusicService,
    started: Instant,
    session: Mutex<Session>,
    /// Single switch pausing paid/new music composition while keeping library reuse active.
    creation_paused: AtomicBool,
}

impl Core {
    fn session(&self) -> MutexGuard<'_, Session> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The run's clock: the host's monotonic time since the routes were made.
    fn now_ms(&self) -> u64 {
        saturating_millis(self.started.elapsed())
    }

    fn table(&self) -> Result<Arc<MusicTable>, TempoError> {
        self.session()
            .loaded
            .as_ref()
            .map(|loaded| Arc::clone(&loaded.table))
            .ok_or(TempoError::NoTable)
    }

    /// Installs a checked table and starts a run at rest. What plays stays as it is until the
    /// next boundary.
    fn install(&self, table: MusicTable) -> Result<TableLoaded, TempoError> {
        let run = TempoRun::new(&table, self.now_ms())?;
        let loaded = TableLoaded {
            version: table.version,
            base: table.base.clone(),
            profiles: table.profiles.iter().map(|p| p.id.clone()).collect(),
            impulses: table
                .impulses
                .iter()
                .map(|rule| rule.kind.clone())
                .collect(),
        };
        self.app.record_line(format!(
            "TEMPO table version={} profiles={} impulses={} base={}",
            loaded.version,
            loaded.profiles.len(),
            loaded.impulses.len(),
            loaded.base
        ));
        let mut session = self.session();
        let audible = session.loaded.take().and_then(|loaded| loaded.audible);
        session.sources.clear();
        session.generation += 1;
        session.loaded = Some(Loaded {
            table: Arc::new(table),
            run,
            playing: None,
            audible,
            last: None,
        });
        Ok(loaded)
    }

    /// The tracks of the table's profiles that the library holds, in table order.
    async fn ready_files(&self, table: &MusicTable) -> Vec<Option<String>> {
        let names: Vec<String> = table
            .profiles
            .iter()
            .map(|profile| profile.track_name(&table.director))
            .collect();
        match held_files(&self.app, &names).await {
            Ok(files) => files,
            Err(error) => {
                self.app
                    .record_line(format!("TEMPO library_unreadable error={}", error.key()));
                vec![None; names.len()]
            }
        }
    }

    /// One boundary: advance the engine to now, decide, answer. The library is listed before the
    /// state is locked, and the lock is never held across an await.
    async fn boundary(&self, step: Step) -> Result<Boundary, TempoError> {
        let table = self.table()?;
        if let Step::Impulse(request) = &step {
            request.check()?;
            if table.impulse(&request.kind).is_none() {
                return Err(TempoError::UnknownImpulse {
                    kind: request.kind.clone(),
                });
            }
        }
        let files = self.ready_files(&table).await;
        let mut guard = self.session();
        // The clock is read under the lock, so concurrent boundaries step the run in order.
        let now_ms = self.now_ms();
        let session = &mut *guard;
        let loaded = session.loaded.as_mut().ok_or(TempoError::NoTable)?;
        let scheduled = matches!(step, Step::Wake);
        let persist = matches!(step, Step::Impulse(_));
        if matches!(step, Step::Reset) {
            session.last_persisted = None;
        }
        self.move_run(loaded, &mut session.generation, step, now_ms)?;
        let (switch, decision) = self.choose(loaded, session.generation, &files, now_ms, scheduled);
        let wake_at = self.next_wake(&loaded.table, &decision, now_ms);
        let view = view_of(
            loaded,
            &session.sources,
            now_ms,
            self.creation_paused.load(Ordering::Relaxed),
        );
        Ok(Boundary {
            view,
            switch,
            wake_at,
            persist,
        })
    }

    /// Moves the run for `step` to `now_ms`, and writes the step's audit line (a scheduled wake
    /// writes none).
    fn move_run(
        &self,
        loaded: &mut Loaded,
        generation: &mut u64,
        step: Step,
        now_ms: u64,
    ) -> Result<(), TempoError> {
        match step {
            Step::Reset => {
                loaded.run = TempoRun::new(&loaded.table, now_ms)?;
                loaded.playing = None;
                loaded.last = None;
                *generation += 1;
                self.app.record_line(format!("TEMPO reset at_ms={now_ms}"));
            }
            Step::Impulse(request) => {
                let rule = loaded.table.impulse(&request.kind).ok_or_else(|| {
                    TempoError::UnknownImpulse {
                        kind: request.kind.clone(),
                    }
                })?;
                let strength = request.intensity.unwrap_or(1_000);
                let note_chars = request.note.as_ref().map_or(0, |note| note.chars().count());
                loaded
                    .run
                    .impulse(rule, strength, request.note.clone(), now_ms)?;
                self.app.record_line(format!(
                    "TEMPO impulse kind={} strength={strength} note_chars={note_chars} {}",
                    request.kind,
                    state_fields(&loaded.run.moment(now_ms))
                ));
            }
            Step::Tick => {
                loaded.run.advance(now_ms)?;
                self.app.record_line(format!(
                    "TEMPO tick {}",
                    state_fields(&loaded.run.moment(now_ms))
                ));
            }
            Step::Wake => loaded.run.advance(now_ms)?,
        }
        Ok(())
    }

    /// Decides what plays, records it, and orders the change if one is due. `scheduled` is a
    /// wake-up: it writes a line only when its decision differs from the last one.
    fn choose(
        &self,
        loaded: &mut Loaded,
        generation: u64,
        files: &[Option<String>],
        now_ms: u64,
        scheduled: bool,
    ) -> (Option<Switch>, DecisionView) {
        let ready: Vec<bool> = files.iter().map(Option::is_some).collect();
        let decision = decide(
            &loaded.table,
            &loaded.run.moment(now_ms),
            loaded.playing,
            &ready,
        );
        let wanted = loaded.table.profiles[decision.wanted].id.clone();
        let (action, reason, until_ms) = match decision.choice {
            Choice::Keep(reason) => (DecisionAction::Keep, reason, None),
            Choice::Switch(reason) => (DecisionAction::Switch, reason, None),
            Choice::Hold { until_ms } => {
                (DecisionAction::Hold, DecisionReason::Dwell, Some(until_ms))
            }
            Choice::Skip => (DecisionAction::Skip, DecisionReason::NotPrepared, None),
        };
        let view = DecisionView {
            action,
            reason,
            wanted: wanted.clone(),
            until_ms,
        };
        let repeated = loaded.last.as_ref().is_some_and(|last| {
            (last.action, last.reason, &last.wanted) == (action, reason, &view.wanted)
        });
        if !(scheduled && repeated) {
            self.record_decision(loaded, &view, now_ms);
        }
        let mut switch = None;
        if let Choice::Switch(_) = decision.choice {
            loaded.playing = Some(Playing {
                index: decision.wanted,
                since_ms: now_ms,
            });
            // A switch is only chosen for a profile whose track is ready.
            if let Some(file) = files.get(decision.wanted).cloned().flatten() {
                switch = Some(Switch {
                    generation,
                    to: decision.wanted,
                    file,
                });
            }
        }
        loaded.last = Some(view.clone());
        (switch, view)
    }

    fn record_decision(&self, loaded: &Loaded, view: &DecisionView, now_ms: u64) {
        let playing = loaded.playing.map_or("none", |playing| {
            loaded.table.profiles[playing.index].id.as_str()
        });
        self.app.record_line(format!(
            "TEMPO decision action={} reason={} wanted={} playing={playing} at_ms={now_ms}",
            view.action.key(),
            view.reason.key(),
            view.wanted
        ));
        if view.action == DecisionAction::Skip {
            self.app.record_line(format!(
                "TEMPO cue_skipped profile={} reason=not_prepared",
                view.wanted
            ));
        }
    }

    /// When the director decides next: at the end of the dwell if a change waits for it, else at
    /// the table's tick. This is the only schedule: nothing runs per frame.
    fn next_wake(&self, table: &MusicTable, decision: &DecisionView, now_ms: u64) -> Instant {
        let tick_ms = table.director.tick_ms;
        let wait_ms = decision.until_ms.map_or(tick_ms, |until| {
            until.saturating_sub(now_ms).clamp(1, tick_ms)
        });
        self.started + Duration::from_millis(now_ms.saturating_add(wait_ms))
    }

    /// The tempo as it would stand now, without deciding or changing anything.
    fn state(&self) -> Result<TempoView, TempoError> {
        let guard = self.session();
        let now_ms = self.now_ms();
        let loaded = guard.loaded.as_ref().ok_or(TempoError::NoTable)?;
        let mut shown = loaded.run.clone();
        shown.advance(now_ms)?;
        Ok(view_with(
            loaded,
            &shown,
            &guard.sources,
            now_ms,
            self.creation_paused.load(Ordering::Relaxed),
        ))
    }

    /// Makes or finds every profile's track, one after another. When `creation_paused` is set,
    /// tracks already in the media library are reused and missing tracks are refused with
    /// `MusicError::MusicOff` without calling the composer.
    async fn prepare(&self) -> Result<PrepareReport, TempoError> {
        let table = self.table()?;
        let paused = self.creation_paused.load(Ordering::Relaxed);
        let ready = if paused {
            Some(self.ready_files(&table).await)
        } else {
            None
        };
        let mut report = PrepareReport {
            profiles: Vec::new(),
            reused: 0,
            composed: 0,
            failed: 0,
            composed_seconds: 0,
        };
        for (index, profile) in table.profiles.iter().enumerate() {
            let request = profile.music_request(&table.director);
            if paused
                && ready
                    .as_ref()
                    .and_then(|files| files.get(index))
                    .and_then(Option::as_ref)
                    .is_none()
                && !crate::music::cache::has_cached(
                    &self.app,
                    &profile.prompt,
                    profile.length_seconds,
                )
            {
                report.failed += 1;
                report.profiles.push(Prepared {
                    profile: profile.id.clone(),
                    track: request.name,
                    length_seconds: profile.length_seconds,
                    status: PrepareStatus::Failed {
                        error: crate::music::MusicError::Disabled,
                    },
                });
                continue;
            }
            let status = match self.music.ensure(&self.app, &request).await {
                Ok(ensured) => {
                    self.session()
                        .sources
                        .insert(profile.id.clone(), ensured.source);
                    match (ensured.source, ensured.compose_ms) {
                        (MusicSource::Composed, Some(compose_ms)) => {
                            report.composed += 1;
                            report.composed_seconds += profile.length_seconds;
                            PrepareStatus::Composed {
                                bytes: ensured.bytes,
                                compose_ms,
                            }
                        }
                        _ => {
                            report.reused += 1;
                            PrepareStatus::Reused {
                                bytes: ensured.bytes,
                            }
                        }
                    }
                }
                Err(error) => {
                    report.failed += 1;
                    PrepareStatus::Failed { error }
                }
            };
            report.profiles.push(Prepared {
                profile: profile.id.clone(),
                track: request.name,
                length_seconds: profile.length_seconds,
                status,
            });
        }
        self.app.record_line(format!(
            "TEMPO prepared profiles={} reused={} composed={} failed={} composed_seconds={}",
            report.profiles.len(),
            report.reused,
            report.composed,
            report.failed,
            report.composed_seconds
        ));
        Ok(report)
    }

    /// Carries out a track change: the volume steps of `fade_plan`, each a scene change, with the
    /// waits between. A stale order, or a step the scene refuses, ends it where it is.
    async fn apply(&self, order: Switch) {
        let Some((profile, table, audible)) = self.change_of(&order) else {
            self.app.record_line(format!(
                "TEMPO cue_dropped reason=stale generation={}",
                order.generation
            ));
            return;
        };
        let steps = fade_plan(
            audible.as_ref(),
            &order.file,
            profile.volume_percent,
            profile.crossfade_ms,
        );
        let step_count = steps.len();
        for (index, step) in steps.into_iter().enumerate() {
            if self.session().generation != order.generation {
                self.app.record_line(format!(
                    "TEMPO cue_dropped reason=stale profile={} step={index}",
                    profile.id
                ));
                return;
            }
            let change = SceneChange::Music {
                media: step.file.clone(),
                target: table.director.target,
                volume_percent: step.volume_percent,
                looping: profile.looping,
            };
            if apply_scene_change(&self.app, change).await.is_err() {
                self.app.record_line(format!(
                    "TEMPO cue_failed profile={} step={index} error=scene",
                    profile.id
                ));
                return;
            }
            self.set_audible(&step);
            if index + 1 < step_count {
                tokio::time::sleep(Duration::from_millis(step.wait_ms)).await;
            }
        }
        self.app.record_line(format!(
            "TEMPO cue profile={} track={} volume={} crossfade_ms={} steps={step_count} from={}",
            profile.id,
            order.file,
            profile.volume_percent,
            profile.crossfade_ms,
            audible
                .as_ref()
                .map_or("none", |audible| audible.file.as_str())
        ));
        self.persist_now(true).await;
    }

    fn take_persist_snapshot(&self, force: bool) -> Option<PersistedTempoState> {
        let mut session = self.session();
        let now_ms = self.now_ms();
        let loaded = session.loaded.as_ref()?;
        let snapshot = snapshot_state(loaded, now_ms);
        let should_write = force
            || session.last_persisted.as_ref().is_none_or(|mark| {
                mark.profile != snapshot.profile
                    || mark.mood != snapshot.mood
                    || mark.track_media != snapshot.track_media
                    || now_ms.saturating_sub(mark.at_ms) >= PERSIST_THROTTLE_MS
            });
        if !should_write {
            return None;
        }
        session.last_persisted = Some(PersistMark {
            at_ms: now_ms,
            profile: snapshot.profile.clone(),
            mood: snapshot.mood.clone(),
            track_media: snapshot.track_media.clone(),
        });
        Some(snapshot)
    }

    async fn persist_now(&self, force: bool) {
        let Some(snapshot) = self.take_persist_snapshot(force) else {
            return;
        };
        let dir = self.app.players_dir().to_path_buf();
        match tokio::task::spawn_blocking(move || save_to_dir(&dir, &snapshot)).await {
            Ok(Ok(())) => {}
            Ok(Err(reason)) => {
                self.app
                    .record_line(format!("TEMPO state_save_failed reason={reason}"));
            }
            Err(_) => {
                self.app
                    .record_line("TEMPO state_save_failed reason=task_stopped".to_owned());
            }
        }
    }

    /// The profile, table and audible track of a track change, or none when the order is stale.
    fn change_of(
        &self,
        order: &Switch,
    ) -> Option<(super::table::Profile, Arc<MusicTable>, Option<Audible>)> {
        let session = self.session();
        let loaded = session.loaded.as_ref()?;
        if session.generation != order.generation {
            return None;
        }
        let profile = loaded.table.profiles.get(order.to)?.clone();
        Some((profile, Arc::clone(&loaded.table), loaded.audible.clone()))
    }

    fn set_audible(&self, step: &FadeStep) {
        if let Some(loaded) = self.session().loaded.as_mut() {
            loaded.audible = Some(Audible {
                file: step.file.clone(),
                volume_percent: step.volume_percent,
            });
        }
    }
}

/// The tempo's numbers for an audit line.
fn state_fields(moment: &Moment<'_>) -> String {
    format!(
        "phase={} intensity={} inertia={} momentum={} target={} fatigue={} at_ms={}",
        moment.phase.key(),
        moment.intensity,
        moment.inertia,
        moment.momentum.key(),
        moment.target,
        moment.fatigue,
        moment.now_ms
    )
}

fn snapshot_state(loaded: &Loaded, now_ms: u64) -> PersistedTempoState {
    let moment = loaded.run.moment(now_ms);
    let profile = loaded
        .playing
        .and_then(|playing| loaded.table.profiles.get(playing.index))
        .map(|profile| profile.id.clone());
    let mood = moment
        .recent
        .back()
        .map(|impulse| impulse.kind.clone())
        .or_else(|| profile.clone());
    let (track_media, volume_percent) = match &loaded.audible {
        Some(audible) => (Some(audible.file.clone()), Some(audible.volume_percent)),
        None => (None, None),
    };
    let recent = moment
        .recent
        .iter()
        .map(|impulse| PersistedRecentImpulse {
            kind: impulse.kind.clone(),
            intensity: impulse.intensity,
            age_ms: now_ms.saturating_sub(impulse.at_ms),
            note: impulse.note.clone(),
        })
        .collect();
    PersistedTempoState {
        version: TEMPO_STATE_VERSION,
        profile,
        mood,
        phase: moment.phase,
        intensity: moment.intensity,
        inertia: moment.inertia,
        momentum: moment.momentum,
        target: moment.target,
        fatigue: moment.fatigue,
        track_media,
        volume_percent,
        recent,
        saved_at_ms: WallClock.now_ms(),
    }
}

fn view_of(
    loaded: &Loaded,
    sources: &HashMap<String, MusicSource>,
    now_ms: u64,
    creation_paused: bool,
) -> TempoView {
    view_with(loaded, &loaded.run, sources, now_ms, creation_paused)
}

fn view_with(
    loaded: &Loaded,
    run: &TempoRun,
    sources: &HashMap<String, MusicSource>,
    now_ms: u64,
    creation_paused: bool,
) -> TempoView {
    let moment = run.moment(now_ms);
    let table = &loaded.table;
    let playing = loaded.playing.and_then(|playing| {
        let profile = table.profiles.get(playing.index)?;
        Some(PlayingView {
            profile: profile.id.clone(),
            track: profile.track_name(&table.director),
            source: sources
                .get(&profile.id)
                .copied()
                .unwrap_or(MusicSource::Library),
            since_ms: playing.since_ms,
            volume_percent: profile.volume_percent,
        })
    });
    TempoView {
        policy: format!("tempo/{}", table.version),
        policy_version: table.version,
        now_ms,
        phase: moment.phase,
        intensity: moment.intensity,
        inertia: moment.inertia,
        momentum: moment.momentum,
        target: moment.target,
        fatigue: moment.fatigue,
        recent: moment
            .recent
            .iter()
            .map(|impulse| RecentView {
                kind: impulse.kind.clone(),
                intensity: impulse.intensity,
                at_ms: impulse.at_ms,
                note: impulse.note.clone(),
            })
            .collect(),
        playing,
        decision: loaded.last.clone(),
        creation_paused,
    }
}

/// The task that carries out orders in turn and keeps the next wake-up.
struct Conductor {
    orders: mpsc::Sender<Order>,
    task: JoinHandle<()>,
}

impl Conductor {
    fn start(core: Arc<Core>) -> Self {
        let (orders, inbox) = mpsc::channel(ORDER_QUEUE_CAPACITY);
        Self {
            orders,
            task: tokio::spawn(conduct(core, inbox)),
        }
    }

    /// Hands the boundary's leftover work to the task. A full queue drops the order and says so:
    /// the next boundary decides again.
    fn dispatch(&self, app: &AppState, boundary: &mut Boundary) {
        let orders = [
            boundary.switch.take().map(Order::Switch),
            Some(Order::Wake(boundary.wake_at)),
        ];
        for order in orders.into_iter().flatten() {
            if self.orders.try_send(order).is_err() {
                app.record_line("TEMPO order_dropped reason=queue_full".to_owned());
            }
        }
    }
}

impl Drop for Conductor {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn conduct(core: Arc<Core>, mut inbox: mpsc::Receiver<Order>) {
    let mut wake: Option<Instant> = None;
    loop {
        let deadline = wake;
        let due = async move {
            match deadline {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            order = inbox.recv() => match order {
                None => break,
                Some(Order::Switch(switch)) => core.apply(switch).await,
                Some(Order::Wake(at)) => wake = Some(at),
            },
            () = due => {
                wake = core.wake().await;
            }
        }
    }
}

impl Core {
    /// A scheduled boundary: decide again, carry out a change at once, and say when to wake next.
    async fn wake(&self) -> Option<Instant> {
        match self.boundary(Step::Wake).await {
            Ok(boundary) => {
                if let Some(switch) = boundary.switch {
                    self.apply(switch).await;
                }
                Some(boundary.wake_at)
            }
            Err(error) => {
                self.app
                    .record_line(format!("TEMPO wake_failed error={}", error.key()));
                None
            }
        }
    }
}

/// A closed, strongly-typed gameplay or lobby event that translates to a tempo impulse.
///
/// Callers in the host implement this trait for their domain events (such as [`LobbySignal`])
/// instead of passing raw impulse strings across subsystem boundaries.
pub trait TempoSignal {
    /// Converts this typed signal into a validated [`ImpulseRequest`] for [`TempoDirector`].
    fn into_impulse(self) -> ImpulseRequest;
}

/// Typed lobby state transitions mapped to the impulses of `lobby.music.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LobbySignal {
    LobbyOpen,
    PlayerJoined,
    HeroCreating,
    HeroLocked,
    PlayerReady,
    PartyReady,
    PlayerUnready,
    TableQuiet,
}

impl LobbySignal {
    /// The impulse kind key as named in `lobby.music.json`.
    pub const fn kind(self) -> &'static str {
        match self {
            Self::LobbyOpen => "lobby_open",
            Self::PlayerJoined => "player_joined",
            Self::HeroCreating => "hero_creating",
            Self::HeroLocked => "hero_locked",
            Self::PlayerReady => "player_ready",
            Self::PartyReady => "party_ready",
            Self::PlayerUnready => "player_unready",
            Self::TableQuiet => "table_quiet",
        }
    }
}

impl TempoSignal for LobbySignal {
    fn into_impulse(self) -> ImpulseRequest {
        ImpulseRequest {
            kind: self.kind().to_owned(),
            intensity: None,
            note: None,
        }
    }
}

/// The single shared interface to the host's `df-tempo` engine and music conductor.
///
/// Both the `/dev/tempo/*` HTTP routes and in-process callers (such as the TV lobby) drive the
/// tempo engine exclusively through this handle so there is one clock, one loaded `MusicTable`,
/// one conductor task, and one audit trail.
pub struct TempoDirector {
    core: Arc<Core>,
    conductor: OnceLock<Conductor>,
}

impl TempoDirector {
    /// Creates a new tempo director over `app` and `music`, initialized with the startup
    /// `creation_paused` flag (`DF_TEMPO_PAUSE_CREATION` or [`PAUSE_MUSIC_CREATION_DEFAULT`]).
    pub fn new(app: Arc<AppState>, music: MusicService) -> Arc<Self> {
        Arc::new(Self {
            core: Arc::new(Core {
                app,
                music,
                started: Instant::now(),
                session: Mutex::new(Session::default()),
                creation_paused: AtomicBool::new(initial_creation_paused()),
            }),
            conductor: OnceLock::new(),
        })
    }

    /// Mounts the `/dev/tempo/*` HTTP routes over `director`.
    #[cfg(feature = "dev-surfaces")]
    pub fn router_for(director: Arc<Self>) -> Router {
        Router::new()
            .route(path::TEMPO, get(show))
            .route(path::IMPULSE, post(impulse))
            .route(path::TICK, post(tick))
            .route(path::RESET, post(restart))
            .route(path::TABLE, post(load))
            .route(path::PREPARE, post(prepare))
            .route(path::CREATION, post(creation))
            .with_state(director)
    }

    /// Current state of the loaded tempo run and playing cue.
    pub fn state(&self) -> Result<TempoView, TempoError> {
        self.core.state()
    }

    /// Loads a checked music table (`MusicTable` JSON bytes) and starts a fresh run at rest.
    pub fn load_table(&self, bytes: &[u8]) -> Result<TableLoaded, TempoError> {
        MusicTable::from_json(bytes).and_then(|table| self.core.install(table))
    }

    /// Reads a named music table from the playground assets directory, validates it, resets the
    /// run to play its base cue, and optionally turns on TV music playback.
    pub async fn activate_context(
        &self,
        table_file: &str,
        enable_music: bool,
    ) -> Result<TempoView, TempoError> {
        let path = self.core.app.playground().files().assets().join(table_file);
        let bytes = tokio::fs::read(&path)
            .await
            .map_err(|_| TempoError::NoTable)?;
        self.load_table(&bytes)?;
        let view = self.reset().await?;
        if enable_music && !self.creation_paused() {
            let _ = self.core.app.playground().change_all(
                vec![ControlsChange::Music(true)],
                &[],
                0,
                |_| {},
            );
        }
        Ok(view)
    }

    /// Finds or composes every profile's track in the loaded table through the shared music
    /// service.
    #[cfg(feature = "dev-surfaces")]
    pub async fn prepare(&self) -> Result<PrepareReport, TempoError> {
        let core = Arc::clone(&self.core);
        run_owned(async move { core.prepare().await }, TempoError::Stopped).await
    }

    /// Posts one validated impulse request to the loaded tempo run and lets the conductor decide.
    pub async fn impulse(&self, request: ImpulseRequest) -> Result<TempoView, TempoError> {
        self.step(Step::Impulse(request)).await
    }

    /// Posts a strongly-typed [`TempoSignal`] to the loaded tempo run.
    pub async fn signal(&self, signal: impl TempoSignal) -> Result<TempoView, TempoError> {
        self.impulse(signal.into_impulse()).await
    }

    /// Advances the tempo engine to now with no impulse and lets the conductor decide.
    #[cfg(feature = "dev-surfaces")]
    pub async fn tick(&self) -> Result<TempoView, TempoError> {
        self.step(Step::Tick).await
    }

    /// Whether new music composition in [`Self::prepare`] is currently paused.
    pub fn creation_paused(&self) -> bool {
        self.core.creation_paused.load(Ordering::Relaxed)
    }

    /// Pauses (`true`) or resumes (`false`) tempo music creation and TV music playback.
    pub fn set_creation_paused(&self, paused: bool) -> bool {
        self.core.creation_paused.store(paused, Ordering::Relaxed);
        let _ = self.core.app.playground().change_all(
            vec![ControlsChange::Music(!paused)],
            &[],
            0,
            |_| {},
        );
        self.core
            .app
            .record_line(format!("TEMPO creation paused={paused}"));
        paused
    }

    /// Resets the loaded tempo run and plays the table's base profile.
    pub async fn reset(&self) -> Result<TempoView, TempoError> {
        self.step(Step::Reset).await
    }

    /// Reloads `<players_dir>/tempo-state.json` if present, restores the Tempo engine's intensity,
    /// phase, inertia, fatigue, recent impulses, and active profile onto the currently loaded
    /// table, and immediately re-applies the persisted music track onto the TV scene (`ALPHA-142`).
    ///
    /// Returns `Ok(true)` when a valid persisted snapshot was restored, or `Ok(false)` when no
    /// snapshot existed or the file was unreadable/corrupt (logged and safely ignored).
    pub async fn restore_persisted(&self) -> Result<bool, TempoError> {
        let table = self.core.table()?;
        let players_dir = self.core.app.players_dir().to_path_buf();
        let media_dir = media_directory(self.core.app.playground().files());
        let loaded_disk = tokio::task::spawn_blocking(move || {
            let snapshot = load_from_dir(&players_dir)?;
            let media_exists = snapshot
                .as_ref()
                .and_then(|state| state.track_media.as_deref())
                .filter(|name| {
                    !name.trim().is_empty()
                        && !name.contains('/')
                        && !name.contains('\\')
                        && !name.contains("..")
                })
                .is_some_and(|name| media_dir.join(name).is_file());
            Ok::<_, &'static str>((snapshot, media_exists))
        })
        .await;
        let (snapshot, track_media_exists) = match loaded_disk {
            Ok(Ok((Some(snapshot), media_exists))) => (snapshot, media_exists),
            Ok(Ok((None, _))) => return Ok(false),
            Ok(Err(reason)) => {
                self.core
                    .app
                    .record_line(format!("TEMPO state_restore_ignored reason={reason}"));
                return Ok(false);
            }
            Err(_) => {
                self.core
                    .app
                    .record_line("TEMPO state_restore_ignored reason=task_stopped".to_owned());
                return Ok(false);
            }
        };

        let files = self.core.ready_files(&table).await;
        let (track_to_apply, wake_at, summary) = {
            let mut guard = self.core.session();
            let now_ms = self.core.now_ms();
            let session = &mut *guard;
            let loaded = session.loaded.as_mut().ok_or(TempoError::NoTable)?;
            let run = TempoRun::restore(&loaded.table, &snapshot, now_ms)?;
            let profile_index = snapshot
                .profile
                .as_deref()
                .and_then(|id| loaded.table.profiles.iter().position(|p| p.id == id))
                .or_else(|| {
                    let chosen = wanted(&loaded.table, &run.moment(now_ms));
                    files.get(chosen).and_then(Option::as_ref).map(|_| chosen)
                });
            loaded.run = run;
            loaded.playing = profile_index.map(|index| Playing {
                index,
                since_ms: now_ms,
            });
            loaded.last = None;
            session.generation += 1;

            let profile_ref = profile_index.and_then(|idx| loaded.table.profiles.get(idx));
            let track_to_apply =
                if track_media_exists && let Some(media) = snapshot.track_media.clone() {
                    let default_vol = profile_ref.map_or(30, |profile| profile.volume_percent);
                    let volume = snapshot
                        .volume_percent
                        .unwrap_or(default_vol)
                        .min(MAXIMUM_VOLUME_PERCENT);
                    let looping = profile_ref.is_none_or(|profile| profile.looping);
                    Some((media, loaded.table.director.target, volume, looping))
                } else if let Some(index) = profile_index
                    && let Some(file) = files.get(index).cloned().flatten()
                    && let Some(profile) = loaded.table.profiles.get(index)
                {
                    Some((
                        file,
                        loaded.table.director.target,
                        profile.volume_percent,
                        profile.looping,
                    ))
                } else {
                    None
                };
            let restored_profile = profile_ref.map(|profile| profile.id.clone());
            let moment = loaded.run.moment(now_ms);
            let summary = (
                restored_profile
                    .clone()
                    .unwrap_or_else(|| "none".to_owned()),
                moment.phase.key(),
                moment.intensity,
                moment.inertia,
                moment.fatigue,
            );
            let tick_ms = loaded.table.director.tick_ms;
            session.last_persisted = Some(PersistMark {
                at_ms: now_ms,
                profile: restored_profile,
                mood: snapshot.mood.clone(),
                track_media: track_to_apply
                    .as_ref()
                    .map(|(media, _, _, _)| media.clone()),
            });
            let wake_at = self.core.started + Duration::from_millis(now_ms.saturating_add(tick_ms));
            (track_to_apply, wake_at, summary)
        };

        let applied_track = if let Some((media, target, volume_percent, looping)) = track_to_apply {
            let change = SceneChange::Music {
                media: media.clone(),
                target,
                volume_percent,
                looping,
            };
            if apply_scene_change(&self.core.app, change).await.is_ok() {
                if let Some(loaded) = self.core.session().loaded.as_mut() {
                    loaded.audible = Some(Audible {
                        file: media.clone(),
                        volume_percent,
                    });
                }
                media
            } else {
                self.core.app.record_line(format!(
                    "TEMPO restore_cue_failed track={media} error=scene"
                ));
                "none".to_owned()
            }
        } else {
            "none".to_owned()
        };

        let conductor = self
            .conductor
            .get_or_init(|| Conductor::start(Arc::clone(&self.core)));
        if conductor.orders.try_send(Order::Wake(wake_at)).is_err() {
            self.core
                .app
                .record_line("TEMPO order_dropped reason=queue_full".to_owned());
        }
        let (profile_id, phase_key, intensity, inertia, fatigue) = summary;
        self.core.app.record_line(format!(
            "TEMPO restored profile={profile_id} phase={phase_key} intensity={intensity} \
             inertia={inertia} fatigue={fatigue} track={applied_track}"
        ));
        Ok(true)
    }

    /// Runs a boundary and hands its leftover work to the conductor, started with the first.
    async fn step(&self, step: Step) -> Result<TempoView, TempoError> {
        let mut boundary = self.core.boundary(step).await?;
        let conductor = self
            .conductor
            .get_or_init(|| Conductor::start(Arc::clone(&self.core)));
        conductor.dispatch(&self.core.app, &mut boundary);
        if boundary.persist {
            self.core.persist_now(false).await;
        }
        Ok(boundary.view)
    }
}

/// Answers `result`, recording a refusal first as `TEMPO refused verb=.. error=<key>`.
fn answer<T: Serialize>(app: &AppState, verb: &str, result: Result<T, TempoError>) -> Response {
    if let Err(error) = &result {
        app.record_line(format!("TEMPO refused verb={verb} error={}", error.key()));
    }
    reply::<T, TempoError>(result)
}

async fn show(State(routes): State<Arc<TempoDirector>>) -> Response {
    answer(&routes.core.app, "state", routes.state())
}

async fn impulse(State(routes): State<Arc<TempoDirector>>, bytes: Bytes) -> Response {
    let result = match parse_body::<ImpulseRequest>(&bytes) {
        Ok(request) => routes.impulse(request).await,
        Err(error) => Err(TempoError::InvalidBody(error)),
    };
    answer(&routes.core.app, "impulse", result)
}

#[cfg(feature = "dev-surfaces")]
async fn tick(State(routes): State<Arc<TempoDirector>>) -> Response {
    answer(&routes.core.app, "tick", routes.tick().await)
}

#[cfg(feature = "dev-surfaces")]
async fn restart(State(routes): State<Arc<TempoDirector>>) -> Response {
    answer(&routes.core.app, "reset", routes.reset().await)
}

#[cfg(feature = "dev-surfaces")]
async fn load(State(routes): State<Arc<TempoDirector>>, bytes: Bytes) -> Response {
    answer(&routes.core.app, "table", routes.load_table(&bytes))
}

#[cfg(feature = "dev-surfaces")]
async fn prepare(State(routes): State<Arc<TempoDirector>>) -> Response {
    answer(&routes.core.app, "prepare", routes.prepare().await)
}

#[cfg(feature = "dev-surfaces")]
async fn creation(State(routes): State<Arc<TempoDirector>>, bytes: Bytes) -> Response {
    let result = parse_body::<CreationPauseRequest>(&bytes)
        .map(|request| CreationPauseView {
            paused: routes.set_creation_paused(request.paused),
        })
        .map_err(TempoError::InvalidBody);
    answer(&routes.core.app, "creation", result)
}

/// The tempo routes over `music`, the music engine's shared composer.
#[cfg(feature = "dev-surfaces")]
pub fn router(app: Arc<AppState>, music: MusicService) -> Router {
    let director = TempoDirector::new(Arc::clone(&app), music);
    app.set_tempo(Arc::clone(&director));
    TempoDirector::router_for(director)
}
