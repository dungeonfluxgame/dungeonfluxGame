//! Finishing-move clips (owner request 2026-12-08: "wire in fal.ai seedance 2 finishing move video
//! generation and playback but don't actually send the api call due to budget concerns, just make
//! sure it's ready for testing another time"; planning/battle-finisher.md).
//!
//! When a hero's blow drops a foe dramatically enough
//! ([`settings::FinisherSettings::least_drama`]), the [`FinisherDirector`] asks the
//! [`video::FinisherVideo`] port for a short clip of it, built from what the server knows: the
//! [`prompt::FINISHER_PROMPT`], the names, the move, the place's look and both combatants'
//! pictures from the sprite manifest. The TV plays a clip that is ready
//! in time over the battle (`df_battlefield::finisher`).
//!
//! Cosmetic only: the battle never waits for a clip and a clip never changes it. Every request is
//! owned by the director (dropped with it), has a deadline and is never retried. Spend is capped
//! per battle (its last slot held for the last foe or a boss, [`takes_battle_slot`]), per hour
//! and in total, recorded in the [`ledger`] before the call, and a clip asked for again (same
//! prompt, pictures, provider and model) comes from the clip cache, never a second paid call. Off
//! by default; the live fal adapter needs explicit settings and a spend cap.
pub mod fal;
pub mod ledger;
pub mod moment;
pub mod prompt;
pub mod routes;
pub mod settings;
pub mod video;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::task::JoinSet;
use tokio::time::Instant;

use df_battle_script::BattleSnapshot;
use df_battlefield::finisher::{
    Drama, FinisherEntry, FinisherList, FinisherLogReport, FinisherReason, FinisherState,
};
use df_battlefield::wire::{CombatantView, SceneView};

use df_commerce::margin::ModelKind;

use crate::routes::BattleOutcome;
use crate::spend::{BattleSpendCharge, BattleSpendLedger, BattleSpendList};
use ledger::{Caps, Ledger, LedgerEntry, LedgerStatus, write_ledger};
use moment::{Kill, kills_after};
use prompt::{FinisherReferences, finisher_prompt_for_model};
use settings::{
    FinisherLadder, FinisherProvider, FinisherResolution, FinisherSettings, FinisherSetup,
};
use video::{
    FakeFinisherVideo, FinisherPicture, FinisherRequest, FinisherVideo, FinisherVideoError,
};

/// The clip's default 720p frame size (retained for compatibility; active requests use
/// [`settings::FinisherSettings::resolution`], defaulting to 480p in dev).
pub const CLIP_WIDTH_PX: u32 = 1280;
pub const CLIP_HEIGHT_PX: u32 = 720;
/// The most finishers remembered; the oldest are forgotten first (their clips stay cached).
pub const MAXIMUM_FINISHERS: usize = 64;
/// The most finishers a level's list sends the page, newest last.
pub const MAXIMUM_LISTED: usize = 12;
/// The most entries one page report is recorded with.
pub const MAXIMUM_LOG_ENTRIES: usize = 64;
/// A clip id: the hex SHA-256 of what was asked for.
const CLIP_ID_CHARS: usize = 64;
/// A cached clip's file extension in the clip folder.
const CLIP_EXTENSION: &str = "mp4";

/// "Now", in milliseconds since the Unix epoch: the system clock, or a test's.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// The system clock, read at the edge.
pub fn system_clock() -> Clock {
    Arc::new(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| {
                u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
            })
    })
}

/// One finisher the director remembers.
struct Finisher {
    entry: FinisherEntry,
    level: String,
    /// The level's battle it belongs to (counts restarts).
    battle: u64,
    /// What its clip is asked for under, once known.
    clip: Option<String>,
    prompt: Option<String>,
    asked: Instant,
}

/// What the director has seen of one level's battle.
#[derive(Default)]
struct LevelWatch {
    seen_seq: u64,
    battle: u64,
    /// Clips asked for (not cache hits) in this battle.
    requested: u32,
    /// Whether this battle has ended.
    ended: bool,
}

struct State {
    ledger: Ledger,
    /// Whether the last ledger write worked; nothing more is asked for until one does.
    ledger_writable: bool,
    /// The clips in the clip folder, by id, and whether each carries a sound track.
    cached: BTreeMap<String, bool>,
    in_flight: BTreeSet<String>,
    levels: BTreeMap<String, LevelWatch>,
    finishers: VecDeque<Finisher>,
    next_id: u64,
}

struct Inner {
    settings: FinisherSettings,
    video: Arc<dyn FinisherVideo>,
    backup_video: Option<Arc<dyn FinisherVideo>>,
    spend_ledger: Arc<BattleSpendLedger>,
    assets_directory: PathBuf,
    now_ms: Clock,
    state: Mutex<State>,
    /// The newest ledger revision on disk.
    written: Arc<Mutex<u64>>,
}

/// Asks for finishing-move clips, keeps their ledger and cache, and lists them for the page.
pub struct FinisherDirector {
    inner: Arc<Inner>,
    /// The requests running; dropping the director aborts them.
    tasks: Mutex<JoinSet<()>>,
}

/// How a request was admitted.
enum Admission {
    /// The clip is cached: ready now, nothing asked for; whether it carries a sound track.
    Cached {
        audio: bool,
    },
    /// The same clip is being made for another finisher; this one waits for it.
    Joined,
    Refused(FinisherReason),
    /// Recorded in the ledger: ask for it now.
    Granted,
}

/// One finisher in the dev view.
#[derive(Debug, Serialize)]
pub struct FinisherDevEntry {
    pub level: String,
    #[serde(flatten)]
    pub entry: FinisherEntry,
    pub prompt: Option<String>,
}

/// The finisher's dev view (`GET /dev/battle/finisher`).
#[derive(Debug, Serialize)]
pub struct FinisherDevView {
    pub provider: &'static str,
    pub tier: &'static str,
    pub model: String,
    pub backup_model: Option<String>,
    pub ladder: FinisherLadder,
    pub resolution: &'static str,
    pub least_drama: &'static str,
    pub clip_seconds: u32,
    pub most_per_battle: u32,
    pub most_per_hour: u32,
    pub spend_cap_micro_dollars: Option<u64>,
    pub clip_cost_micro_dollars: u64,
    pub deadline_s: u64,
    pub spent_micro_dollars: u64,
    pub requests: u64,
    pub requests_last_hour: usize,
    pub cache_hits: u64,
    pub refusals: u64,
    pub ledger_writable: bool,
    pub cached_clips: usize,
    pub in_flight: usize,
    pub finishers: Vec<FinisherDevEntry>,
}

/// Starts the finisher `setup` describes, with clips' pictures from `assets_directory`; `None`
/// (logged) when it is off or cannot run. Only `fal` with a spend cap and a key builds the live
/// adapter; nothing is sent until a clip is asked for.
pub async fn start(setup: FinisherSetup, assets_directory: &Path) -> Option<Arc<FinisherDirector>> {
    let settings = setup.settings.clone();
    let disabled = |reason: &str| {
        record(format!("BATTLE finisher disabled reason={reason}"));
        None
    };
    let (video, backup_video): (Arc<dyn FinisherVideo>, Option<Arc<dyn FinisherVideo>>) =
        match settings.provider {
            FinisherProvider::Off => return disabled("off"),
            FinisherProvider::Fake => match video::fixture_clip(assets_directory) {
                Ok(clip) => (
                    Arc::new(FakeFinisherVideo::new(clip, settings.fake_delay)),
                    None,
                ),
                Err(error) => {
                    record(format!(
                        "BATTLE finisher fixture_unreadable error={error:?}"
                    ));
                    return disabled("no_fixture");
                }
            },
            FinisherProvider::Fal => {
                if settings.spend_cap_micro_dollars.is_none() {
                    return disabled("no_spend_cap");
                }
                let Some(key) = setup.fal_key() else {
                    return disabled("no_key");
                };
                let primary: Arc<dyn FinisherVideo> =
                    match fal::FalSeedanceVideo::new(&settings.model, key) {
                        Ok(video) => Arc::new(video),
                        Err(fal::FalSetupError::InvalidModel) => return disabled("invalid_model"),
                        Err(fal::FalSetupError::InvalidKey) => return disabled("invalid_key"),
                    };
                let backup = match settings.backup_model() {
                    Some(backup_model) => match fal::FalSeedanceVideo::new(backup_model, key) {
                        Ok(video) => Some(Arc::new(video) as Arc<dyn FinisherVideo>),
                        Err(fal::FalSetupError::InvalidModel) => return disabled("invalid_model"),
                        Err(fal::FalSetupError::InvalidKey) => return disabled("invalid_key"),
                    },
                    None => None,
                };
                (primary, backup)
            }
        };
    let (ledger_path, clips) = (
        settings.ledger_path.clone(),
        settings.clips_directory.clone(),
    );
    let opened = tokio::task::spawn_blocking(move || {
        Ledger::open(&ledger_path).map(|ledger| (ledger, cached_clips(&clips)))
    })
    .await;
    let (ledger, cached) = match opened {
        Ok(Ok(opened)) => opened,
        Ok(Err(error)) => {
            record(format!(
                "BATTLE finisher ledger_unreadable error={:?}",
                error.to_string()
            ));
            return disabled("ledger_unreadable");
        }
        Err(_) => return disabled("ledger_unreadable"),
    };
    record(format!(
        "BATTLE finisher enabled provider={} tier={} model={} backup={} resolution={} \
least_drama={} per_battle={} per_hour={} spend_cap_micro_dollars={} clip_cost_micro_dollars={} \
spent_micro_dollars={} cached={}",
        video.provider().key(),
        settings.tier.key(),
        video.model(),
        backup_video
            .as_ref()
            .map_or("none", |backup| backup.model()),
        settings.resolution.key(),
        settings.least_drama.key(),
        settings.most_per_battle,
        settings.most_per_hour,
        settings
            .spend_cap_micro_dollars
            .map_or_else(|| "none".to_owned(), |cap| cap.to_string()),
        clip_cost(video.as_ref(), &settings),
        ledger.spent_micro_dollars,
        cached.len(),
    ));
    let director = FinisherDirector::new(
        settings,
        video,
        assets_directory.to_owned(),
        ledger,
        cached,
        system_clock(),
    )
    .with_spend_ledger(crate::spend::ledger());
    let director = match backup_video {
        Some(backup) => director.with_backup(backup),
        None => director,
    };
    Some(Arc::new(director))
}

/// The playable clips in `folder` by id, and whether each carries a sound track (none when the
/// folder does not exist yet). A file that is not a playable clip is left out. Blocking.
fn cached_clips(folder: &Path) -> BTreeMap<String, bool> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return BTreeMap::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let id = path.file_stem()?.to_str()?;
            if path.extension()? != CLIP_EXTENSION || !is_clip_id(id) {
                return None;
            }
            let audio = fal::clip_audio(&std::fs::read(&path).ok()?)?;
            Some((id.to_owned(), audio))
        })
        .collect()
}

/// Whether a finisher of `drama` may take one of its battle's `remaining` clip slots: the last
/// slot is held for the last foe or a boss (or the dev route's), so an ordinary or critical
/// killing blow takes a slot only while more than one remains.
pub fn takes_battle_slot(drama: Drama, remaining: u32) -> bool {
    match drama {
        Drama::Boss | Drama::LastFoe | Drama::OnDemand => remaining >= 1,
        Drama::KillingBlow | Drama::Critical => remaining > 1,
    }
}

/// The estimated cost of one of `video`'s clips: nothing for the fake.
fn clip_cost(video: &dyn FinisherVideo, settings: &FinisherSettings) -> u64 {
    match video.provider() {
        FinisherProvider::Fal => settings.clip_cost_micro_dollars(),
        FinisherProvider::Off | FinisherProvider::Fake => 0,
    }
}

/// Whether `id` has a clip id's shape: 64 lowercase hexadecimal characters.
pub fn is_clip_id(id: &str) -> bool {
    id.len() == CLIP_ID_CHARS
        && id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// The id of the clip `request` asks `video` for.
fn clip_id(video: &dyn FinisherVideo, request: &FinisherRequest) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"df-battle-finisher 1\n");
    hasher.update(video.provider().key().as_bytes());
    hasher.update(b"\n");
    hasher.update(video.model().as_bytes());
    hasher.update(
        format!(
            "\n{}s {}x{}\n",
            request.seconds, request.width_px, request.height_px
        )
        .as_bytes(),
    );
    hasher.update(request.prompt.as_bytes());
    for picture in &request.references {
        hasher.update(b"\n");
        hasher.update(Sha256::digest(&picture.bytes));
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

impl FinisherDirector {
    /// A director over `video`, with `ledger` and the `cached` clip ids already read.
    pub fn new(
        settings: FinisherSettings,
        video: Arc<dyn FinisherVideo>,
        assets_directory: PathBuf,
        ledger: Ledger,
        cached: BTreeMap<String, bool>,
        now_ms: Clock,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                settings,
                video,
                backup_video: None,
                spend_ledger: Arc::new(BattleSpendLedger::new()),
                assets_directory,
                now_ms,
                state: Mutex::new(State {
                    ledger,
                    ledger_writable: true,
                    cached,
                    in_flight: BTreeSet::new(),
                    levels: BTreeMap::new(),
                    finishers: VecDeque::new(),
                    next_id: 1,
                }),
                written: Arc::new(Mutex::new(0)),
            }),
            tasks: Mutex::new(JoinSet::new()),
        }
    }

    /// Attaches a shared [`BattleSpendLedger`] for cross-subsystem spend reporting and pool
    /// enforcement.
    #[must_use]
    pub fn with_spend_ledger(mut self, spend_ledger: Arc<BattleSpendLedger>) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.spend_ledger = spend_ledger;
        }
        self
    }

    /// Returns the spend ledger attached to this director.
    pub fn spend_ledger(&self) -> &Arc<BattleSpendLedger> {
        &self.inner.spend_ledger
    }

    /// Attaches an automatic backup video provider invoked when the primary provider fails or
    /// times out (the `backup` slot of the finisher ladder, defaulting to Wan 3.0).
    #[must_use]
    pub fn with_backup(mut self, backup: Arc<dyn FinisherVideo>) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.backup_video = Some(backup);
        }
        self
    }

    /// Completed spend records and pending job count for `level`, oldest first, for
    /// `df-table-host` customer session pool billing (`GET /battle/spend/{level}`).
    pub fn spend_for_level(&self, level: &str) -> BattleSpendList {
        self.inner.spend_ledger.records_for_level(level)
    }

    /// Reads `snapshot`'s new killing blows on `level` (`combatants` as the view shows them, in
    /// `place` with `scene`'s look) and asks for a clip of each dramatic enough one. Returns at
    /// once: the clips are made by the director's own tasks.
    pub fn observe(
        &self,
        level: &str,
        snapshot: &BattleSnapshot,
        combatants: &[CombatantView],
        scene: Option<&SceneView>,
        place: &str,
    ) {
        let newest = snapshot.feed.last().map_or(0, |event| event.seq);
        let (kills, battle) = {
            let mut state = self.inner.lock();
            let watch = state.levels.entry(level.to_owned()).or_default();
            // A restarted battle counts its events from 1 again.
            if newest < watch.seen_seq {
                watch.battle += 1;
                watch.requested = 0;
                watch.seen_seq = 0;
            }
            let kills = kills_after(snapshot, combatants, watch.seen_seq);
            watch.seen_seq = watch.seen_seq.max(newest);
            watch.ended = BattleOutcome::of(snapshot).is_some();
            (kills, watch.battle)
        };
        for kill in kills {
            if kill.drama < self.inner.settings.least_drama {
                record(format!(
                    "BATTLE finisher passed level={level} seq={} drama={}",
                    kill.seq,
                    kill.drama.key()
                ));
                continue;
            }
            self.ask(level, battle, kill, place, scene.cloned());
        }
    }

    /// Asks for a clip of `kill` on `level` now (the dev route's), under the same caps.
    pub fn ask_now(
        &self,
        level: &str,
        kill: Kill,
        place: &str,
        scene: Option<SceneView>,
    ) -> FinisherEntry {
        let battle = self
            .inner
            .lock()
            .levels
            .get(level)
            .map_or(0, |watch| watch.battle);
        self.ask(level, battle, kill, place, scene)
    }

    fn ask(
        &self,
        level: &str,
        battle: u64,
        kill: Kill,
        place: &str,
        scene: Option<SceneView>,
    ) -> FinisherEntry {
        let entry = {
            let mut state = self.inner.lock();
            let id = state.next_id;
            state.next_id += 1;
            let entry = FinisherEntry {
                id,
                seq: kill.seq,
                attacker: kill.attacker.name.clone(),
                target: kill.target.name.clone(),
                move_name: kill.move_name.clone(),
                drama: kill.drama,
                state: FinisherState::Pending,
                reason: None,
                clip: None,
                audio: false,
            };
            state.finishers.push_back(Finisher {
                entry: entry.clone(),
                level: level.to_owned(),
                battle,
                clip: None,
                prompt: None,
                asked: Instant::now(),
            });
            while state.finishers.len() > MAXIMUM_FINISHERS {
                state.finishers.pop_front();
            }
            entry
        };
        let (inner, level, place) = (Arc::clone(&self.inner), level.to_owned(), place.to_owned());
        let mut tasks = self
            .tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Finished requests are reaped here; their outcome is already recorded.
        while tasks.try_join_next().is_some() {}
        tasks.spawn(async move { inner.make(entry.id, level, kill, place, scene).await });
        entry
    }

    /// `level`'s newest finishers, oldest first.
    pub fn list(&self, level: &str) -> FinisherList {
        let state = self.inner.lock();
        let mine: Vec<&Finisher> = state
            .finishers
            .iter()
            .filter(|finisher| finisher.level == level)
            .collect();
        let first = mine.len().saturating_sub(MAXIMUM_LISTED);
        let watch = state.levels.get(level);
        FinisherList {
            enabled: true,
            battle: watch.map_or(0, |watch| watch.battle),
            battle_ended: watch.is_some_and(|watch| watch.ended),
            finishers: mine[first..]
                .iter()
                .map(|finisher| finisher.entry.clone())
                .collect(),
        }
    }

    /// The folder where cached finisher clips are stored.
    pub fn clips_directory(&self) -> &Path {
        &self.inner.settings.clips_directory
    }

    /// Where clip `clip` is cached, when it is.
    pub fn clip_path(&self, clip: &str) -> Option<PathBuf> {
        (is_clip_id(clip) && self.inner.lock().cached.contains_key(clip))
            .then(|| self.inner.clip_path(clip))
    }

    /// Records the page's report of what it did with `level`'s clips.
    pub fn record_page(&self, level: &str, report: &FinisherLogReport) {
        let safe_level = crate::routes::sanitize_log_token(level);
        for entry in report.entries.iter().take(MAXIMUM_LOG_ENTRIES) {
            let reason = entry
                .reason
                .map_or_else(String::new, |reason| format!(" reason={}", reason.key()));
            record(format!(
                "BATTLE finisher {} id={} level={safe_level}{reason} waited_ms={:.0} \
                 duration_ms={:.0}",
                entry.phase.key(),
                entry.id,
                entry.waited_ms,
                entry.duration_ms,
            ));
        }
        let dropped = report.entries.len().saturating_sub(MAXIMUM_LOG_ENTRIES);
        if dropped > 0 {
            record(format!(
                "BATTLE finisher log_dropped level={safe_level} entries={dropped}"
            ));
        }
    }

    /// The dev view: settings, ledger totals and the remembered finishers.
    pub fn dev_view(&self) -> FinisherDevView {
        let settings = &self.inner.settings;
        let now_ms = (self.inner.now_ms)();
        let state = self.inner.lock();
        FinisherDevView {
            provider: self.inner.video.provider().key(),
            tier: settings.tier.key(),
            model: self.inner.video.model().to_owned(),
            backup_model: self
                .inner
                .backup_video
                .as_ref()
                .map(|backup| backup.model().to_owned()),
            ladder: settings.ladder.clone(),
            resolution: settings.resolution.key(),
            least_drama: settings.least_drama.key(),
            clip_seconds: settings.clip_seconds,
            most_per_battle: settings.most_per_battle,
            most_per_hour: settings.most_per_hour,
            spend_cap_micro_dollars: settings.spend_cap_micro_dollars,
            clip_cost_micro_dollars: self.inner.clip_cost(),
            deadline_s: settings.deadline.as_secs(),
            spent_micro_dollars: state.ledger.spent_micro_dollars,
            requests: state.ledger.requests,
            requests_last_hour: state.ledger.last_hour(now_ms),
            cache_hits: state.ledger.cache_hits,
            refusals: state.ledger.refusals,
            ledger_writable: state.ledger_writable,
            cached_clips: state.cached.len(),
            in_flight: state.in_flight.len(),
            finishers: state
                .finishers
                .iter()
                .map(|finisher| FinisherDevEntry {
                    level: finisher.level.clone(),
                    entry: finisher.entry.clone(),
                    prompt: finisher.prompt.clone(),
                })
                .collect(),
        }
    }

    /// Waits for every request asked for so far to end.
    #[cfg(test)]
    pub(crate) async fn settle(&self) {
        let mut tasks = std::mem::take(
            &mut *self
                .tasks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        while tasks.join_next().await.is_some() {}
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn clip_path(&self, clip: &str) -> PathBuf {
        self.settings
            .clips_directory
            .join(format!("{clip}.{CLIP_EXTENSION}"))
    }

    fn clip_cost(&self) -> u64 {
        clip_cost(self.video.as_ref(), &self.settings)
    }

    /// Makes finisher `id`'s clip: its request, its admission, the call and the clip's check.
    async fn make(
        self: Arc<Self>,
        id: u64,
        level: String,
        kill: Kill,
        place: String,
        scene: Option<SceneView>,
    ) {
        let started = Instant::now();
        let (assets, seconds, resolution, model) = (
            self.assets_directory.clone(),
            self.settings.clip_seconds,
            self.settings.resolution,
            self.video.model().to_owned(),
        );
        let kill_for_prepare = kill.clone();
        let place_for_prepare = place.clone();
        let scene_for_prepare = scene.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            prepare(
                &assets,
                &model,
                &kill_for_prepare,
                &place_for_prepare,
                scene_for_prepare.as_ref(),
                seconds,
                resolution,
            )
        })
        .await;
        let (request, refs) = match prepared {
            Ok(Ok(prepared)) => prepared,
            Ok(Err(reason)) => return self.skip(id, None, reason, started),
            Err(_) => return self.skip(id, None, FinisherReason::NoReference, started),
        };
        let clip = clip_id(self.video.as_ref(), &request);
        match self.admit(id, &level, &clip, &request) {
            Admission::Cached { audio } => {
                self.persist().await;
                return self.finish(&clip, Ok(audio), started, "hit");
            }
            Admission::Joined => return,
            Admission::Refused(reason) => {
                self.persist().await;
                return self.skip(id, Some(&clip), reason, started);
            }
            Admission::Granted => {}
        }
        if !self.persist().await {
            self.lock().ledger.settle(&clip, LedgerStatus::Failed, 0);
            return self.finish(
                &clip,
                Err(FinisherReason::LedgerUnwritable),
                started,
                "miss",
            );
        }
        let deadline = self.settings.deadline;
        let primary_supplier = match self.video.provider() {
            FinisherProvider::Fal => self.settings.clip_cost_for_model(self.video.model()),
            FinisherProvider::Off | FinisherProvider::Fake => 0,
        };
        let primary_guard = match self.spend_ledger.reserve(&level, primary_supplier) {
            Ok(guard) => guard,
            Err(refusal) => {
                df_observe::record_audit_line(
                    "SPEND",
                    format!(
                        "SPEND refused kind=video provider={} model={} level={level} \
                         reason={refusal:?}",
                        self.video.provider().key(),
                        self.video.model(),
                    ),
                );
                self.lock().ledger.settle(&clip, LedgerStatus::Failed, 0);
                self.persist().await;
                return self.finish(&clip, Err(FinisherReason::SpendCap), started, "miss");
            }
        };
        let primary_result =
            match tokio::time::timeout(deadline, self.video.generate(&request, deadline)).await {
                Err(_) => Err(FinisherReason::Deadline),
                Ok(Err(error)) => Err(self.failed(id, &error)),
                Ok(Ok(bytes)) => Ok(bytes),
            };
        let generated = match primary_result {
            Ok(bytes) => {
                let billed = primary_guard.commit(BattleSpendCharge {
                    kind: ModelKind::Video,
                    level: level.clone(),
                    clip: clip.clone(),
                    tier: self.settings.tier.key().to_owned(),
                    provider: self.video.provider().key().to_owned(),
                    model: self.video.model().to_owned(),
                    fallback_from: None,
                    resolution_height_px: request.height_px,
                    duration_seconds: request.seconds,
                    supplier_micro_usd: primary_supplier,
                    timestamp_ms: (self.now_ms)(),
                });
                record(format!(
                    "BATTLE finisher billed id={id} level={level} clip={} provider={} model={} \
                     fallback_from=none supplier_micro_usd={} margin_bps={} billed_micro_usd={}",
                    short(&clip),
                    billed.provider,
                    billed.model,
                    billed.supplier_micro_usd,
                    billed.margin_bps,
                    billed.billed_micro_usd,
                ));
                Ok(bytes)
            }
            Err(primary_reason) => {
                if self.video.provider() == FinisherProvider::Fal
                    && matches!(
                        primary_reason,
                        FinisherReason::Deadline | FinisherReason::InvalidClip
                    )
                {
                    let billed = primary_guard.commit(BattleSpendCharge {
                        kind: ModelKind::Video,
                        level: level.clone(),
                        clip: clip.clone(),
                        tier: self.settings.tier.key().to_owned(),
                        provider: self.video.provider().key().to_owned(),
                        model: self.video.model().to_owned(),
                        fallback_from: None,
                        resolution_height_px: request.height_px,
                        duration_seconds: request.seconds,
                        supplier_micro_usd: primary_supplier,
                        timestamp_ms: (self.now_ms)(),
                    });
                    record(format!(
                        "BATTLE finisher billed_post_egress id={id} level={level} clip={} \
                         provider={} model={} reason={} supplier_micro_usd={} margin_bps={} \
                         billed_micro_usd={}",
                        short(&clip),
                        billed.provider,
                        billed.model,
                        primary_reason.key(),
                        billed.supplier_micro_usd,
                        billed.margin_bps,
                        billed.billed_micro_usd,
                    ));
                } else {
                    primary_guard.release();
                }
                if let Some(backup) = &self.backup_video {
                    let backup_supplier = match backup.provider() {
                        FinisherProvider::Fal => self.settings.clip_cost_for_model(backup.model()),
                        FinisherProvider::Off | FinisherProvider::Fake => 0,
                    };
                    let backup_guard = match self.spend_ledger.reserve(&level, backup_supplier) {
                        Ok(guard) => guard,
                        Err(refusal) => {
                            df_observe::record_audit_line(
                                "SPEND",
                                format!(
                                    "SPEND refused kind=video provider={} model={} level={level} \
                                     reason={refusal:?}",
                                    backup.provider().key(),
                                    backup.model(),
                                ),
                            );
                            self.lock().ledger.settle(&clip, LedgerStatus::Failed, 0);
                            self.persist().await;
                            return self.finish(
                                &clip,
                                Err(FinisherReason::SpendCap),
                                started,
                                "miss",
                            );
                        }
                    };
                    record(format!(
                        "BATTLE finisher fallback id={id} level={level} clip={} primary_model={} \
                         backup_model={} reason={}",
                        short(&clip),
                        self.video.model(),
                        backup.model(),
                        primary_reason.key(),
                    ));
                    let backup_request = FinisherRequest {
                        prompt: finisher_prompt_for_model(
                            backup.model(),
                            &kill,
                            &place,
                            scene.as_ref(),
                            refs,
                            None,
                        ),
                        references: request.references.clone(),
                        seconds: request.seconds,
                        width_px: request.width_px,
                        height_px: request.height_px,
                    };
                    let backup_result = match tokio::time::timeout(
                        deadline,
                        backup.generate(&backup_request, deadline),
                    )
                    .await
                    {
                        Err(_) => Err(FinisherReason::Deadline),
                        Ok(Err(error)) => Err(self.failed(id, &error)),
                        Ok(Ok(bytes)) => Ok(bytes),
                    };
                    match backup_result {
                        Ok(bytes) => {
                            let billed = backup_guard.commit(BattleSpendCharge {
                                kind: ModelKind::Video,
                                level: level.clone(),
                                clip: clip.clone(),
                                tier: "backup".to_owned(),
                                provider: backup.provider().key().to_owned(),
                                model: backup.model().to_owned(),
                                fallback_from: Some(self.video.model().to_owned()),
                                resolution_height_px: request.height_px,
                                duration_seconds: request.seconds,
                                supplier_micro_usd: backup_supplier,
                                timestamp_ms: (self.now_ms)(),
                            });
                            record(format!(
                                "BATTLE finisher billed id={id} level={level} clip={} \
                                 provider={} model={} fallback_from={} supplier_micro_usd={} \
                                 margin_bps={} billed_micro_usd={}",
                                short(&clip),
                                billed.provider,
                                billed.model,
                                self.video.model(),
                                billed.supplier_micro_usd,
                                billed.margin_bps,
                                billed.billed_micro_usd,
                            ));
                            Ok(bytes)
                        }
                        Err(backup_reason) => {
                            if backup.provider() == FinisherProvider::Fal
                                && matches!(
                                    backup_reason,
                                    FinisherReason::Deadline | FinisherReason::InvalidClip
                                )
                            {
                                let _ = backup_guard.commit(BattleSpendCharge {
                                    kind: ModelKind::Video,
                                    level: level.clone(),
                                    clip: clip.clone(),
                                    tier: "backup".to_owned(),
                                    provider: backup.provider().key().to_owned(),
                                    model: backup.model().to_owned(),
                                    fallback_from: Some(self.video.model().to_owned()),
                                    resolution_height_px: request.height_px,
                                    duration_seconds: request.seconds,
                                    supplier_micro_usd: backup_supplier,
                                    timestamp_ms: (self.now_ms)(),
                                });
                            } else {
                                backup_guard.release();
                            }
                            Err(backup_reason)
                        }
                    }
                } else {
                    Err(primary_reason)
                }
            }
        };
        let outcome = match generated {
            Err(reason) => Err(reason),
            Ok(bytes) => self.store(&clip, bytes).await,
        };
        let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let status = if outcome.is_ok() {
            LedgerStatus::Ready
        } else {
            LedgerStatus::Failed
        };
        self.lock().ledger.settle(&clip, status, ms);
        self.persist().await;
        self.finish(&clip, outcome, started, "miss");
    }

    /// Records why `error` ended finisher `id`'s call, and its reason.
    fn failed(&self, id: u64, error: &FinisherVideoError) -> FinisherReason {
        match error {
            FinisherVideoError::Fixture(problem) => {
                record(format!(
                    "BATTLE finisher provider_failed id={id} cause=fixture error={:?}",
                    problem.to_string()
                ));
                FinisherReason::Provider
            }
            FinisherVideoError::Provider {
                cause,
                request_id,
                http_status,
            } => {
                record(format!(
                    "BATTLE finisher provider_failed id={id} cause={} request={} status={}",
                    cause.key(),
                    request_id.as_deref().unwrap_or("none"),
                    http_status.map_or_else(|| "none".to_owned(), |status| status.to_string()),
                ));
                match cause {
                    video::ProviderCause::Deadline => FinisherReason::Deadline,
                    video::ProviderCause::Contract => FinisherReason::InvalidClip,
                    video::ProviderCause::Refused | video::ProviderCause::Failed => {
                        FinisherReason::Provider
                    }
                }
            }
        }
    }

    /// Checks `bytes` are a playable clip and caches them as `clip`; whether it carries a sound
    /// track.
    async fn store(&self, clip: &str, bytes: Vec<u8>) -> Result<bool, FinisherReason> {
        let path = self.clip_path(clip);
        let stored = tokio::task::spawn_blocking(move || {
            let Some(audio) = fal::clip_audio(&bytes) else {
                return Err(None::<std::io::Error>);
            };
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder).map_err(Some)?;
            }
            let temporary = path.with_extension("mp4.tmp");
            std::fs::write(&temporary, &bytes).map_err(Some)?;
            std::fs::rename(&temporary, &path).map_err(Some)?;
            Ok(audio)
        })
        .await;
        match stored {
            Ok(Ok(audio)) => Ok(audio),
            Ok(Err(Some(error))) => {
                record(format!(
                    "BATTLE finisher clip_unwritable clip={} error={:?}",
                    short(clip),
                    error.to_string()
                ));
                Err(FinisherReason::InvalidClip)
            }
            Ok(Err(None)) | Err(_) => Err(FinisherReason::InvalidClip),
        }
    }

    /// Decides whether finisher `id` on `level` may ask for `clip`, and records the request
    /// when it may.
    fn admit(&self, id: u64, level: &str, clip: &str, request: &FinisherRequest) -> Admission {
        let now_ms = (self.now_ms)();
        let cost = self.clip_cost();
        let caps = Caps {
            most_per_hour: self.settings.most_per_hour,
            spend_cap_micro_dollars: self.settings.spend_cap_micro_dollars,
        };
        let mut state = self.lock();
        let state = &mut *state;
        let finisher = state
            .finishers
            .iter_mut()
            .find(|finisher| finisher.entry.id == id);
        let battle = finisher.as_ref().map_or(0, |finisher| finisher.battle);
        let drama = finisher
            .as_ref()
            .map_or(Drama::KillingBlow, |finisher| finisher.entry.drama);
        if let Some(finisher) = finisher {
            finisher.clip = Some(clip.to_owned());
            finisher.prompt = Some(request.prompt.clone());
        }
        if let Some(&audio) = state.cached.get(clip) {
            state.ledger.record_cache_hit();
            return Admission::Cached { audio };
        }
        if state.in_flight.contains(clip) {
            return Admission::Joined;
        }
        let watch = state.levels.entry(level.to_owned()).or_default();
        let refusal = if !state.ledger_writable {
            Some(FinisherReason::LedgerUnwritable)
        } else if watch.battle != battle
            || !takes_battle_slot(
                drama,
                self.settings
                    .most_per_battle
                    .saturating_sub(watch.requested),
            )
        {
            Some(FinisherReason::BattleCap)
        } else {
            state.ledger.admit(now_ms, cost, caps).err()
        };
        if let Some(reason) = refusal {
            state.ledger.record_refusal();
            return Admission::Refused(reason);
        }
        watch.requested += 1;
        state.in_flight.insert(clip.to_owned());
        state.ledger.record_request(LedgerEntry {
            at_ms: now_ms,
            clip: clip.to_owned(),
            level: level.to_owned(),
            provider: self.video.provider().key().to_owned(),
            model: self.video.model().to_owned(),
            seconds: request.seconds,
            cost_micro_dollars: cost,
            status: LedgerStatus::Requested,
            ms: None,
        });
        record(format!(
            "BATTLE finisher request id={id} level={level} clip={} provider={} model={} \
seconds={} cost_micro_dollars={cost}",
            short(clip),
            self.video.provider().key(),
            self.video.model(),
            request.seconds,
        ));
        Admission::Granted
    }

    /// Writes the ledger; whether it is on disk. A failed write stops further requests.
    async fn persist(&self) -> bool {
        let (revision, bytes) = self.lock().ledger.to_file();
        let (path, written) = (self.settings.ledger_path.clone(), Arc::clone(&self.written));
        let outcome = match bytes {
            Ok(bytes) => tokio::task::spawn_blocking(move || {
                write_ledger(&path, revision, &bytes, &written).map_err(|error| error.to_string())
            })
            .await
            .unwrap_or_else(|_| Err("the write was interrupted".to_owned())),
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = &outcome {
            record(format!("BATTLE finisher ledger_unwritable error={error:?}"));
        }
        self.lock().ledger_writable = outcome.is_ok();
        outcome.is_ok()
    }

    /// Ends every finisher waiting on `clip` with `outcome`: whether the clip carries a sound
    /// track, or why there is none.
    fn finish(
        &self,
        clip: &str,
        outcome: Result<bool, FinisherReason>,
        started: Instant,
        cache: &str,
    ) {
        let ms = started.elapsed().as_millis();
        let mut state = self.lock();
        state.in_flight.remove(clip);
        if let Ok(audio) = outcome {
            state.cached.insert(clip.to_owned(), audio);
        }
        for finisher in state
            .finishers
            .iter_mut()
            .filter(|finisher| finisher.clip.as_deref() == Some(clip))
            .filter(|finisher| finisher.entry.state == FinisherState::Pending)
        {
            let waited_ms = finisher.asked.elapsed().as_millis();
            match outcome {
                Ok(audio) => {
                    finisher.entry.state = FinisherState::Ready;
                    finisher.entry.clip = Some(clip.to_owned());
                    finisher.entry.audio = audio;
                    record(format!(
                        "BATTLE finisher ready id={} level={} clip={} cache={cache} audio={audio} \
ms={ms} since_kill_ms={waited_ms}",
                        finisher.entry.id,
                        finisher.level,
                        short(clip),
                    ));
                }
                Err(reason) => {
                    finisher.entry.state = FinisherState::Skipped;
                    finisher.entry.reason = Some(reason);
                    record(format!(
                        "BATTLE finisher skipped id={} level={} reason={} ms={ms}",
                        finisher.entry.id,
                        finisher.level,
                        reason.key(),
                    ));
                }
            }
        }
    }

    /// Ends finisher `id` with no clip, for `reason`.
    fn skip(&self, id: u64, clip: Option<&str>, reason: FinisherReason, started: Instant) {
        let mut state = self.lock();
        if let Some(finisher) = state
            .finishers
            .iter_mut()
            .find(|finisher| finisher.entry.id == id)
        {
            finisher.entry.state = FinisherState::Skipped;
            finisher.entry.reason = Some(reason);
            record(format!(
                "BATTLE finisher skipped id={id} level={} reason={} clip={} ms={}",
                finisher.level,
                reason.key(),
                clip.map_or("none", short),
                started.elapsed().as_millis(),
            ));
        }
    }
}

/// The first 16 characters of a clip id, for log lines.
fn short(clip: &str) -> &str {
    clip.get(..16).unwrap_or(clip)
}

/// The request for `kill`'s clip: both combatants' pictures from the sprite manifest (a
/// silhouette is no picture) and the prompt naming them in `model`'s reference convention.
/// Blocking.
fn prepare(
    assets: &Path,
    model: &str,
    kill: &Kill,
    place: &str,
    scene: Option<&SceneView>,
    seconds: u32,
    resolution: FinisherResolution,
) -> Result<(FinisherRequest, FinisherReferences), FinisherReason> {
    let manifest = crate::vfx::read_manifest(assets).map_err(|error| {
        record(format!(
            "BATTLE finisher manifest_unreadable error={error:?}"
        ));
        FinisherReason::NoReference
    })?;
    let picture = |fighter: &moment::Fighter| -> Option<FinisherPicture> {
        let art_id = manifest
            .sprites
            .art_for(&fighter.id, &fighter.kind, fighter.size)?;
        let art = manifest.sprites.art.get(art_id)?;
        if art.silhouette {
            return None;
        }
        let bytes = std::fs::read(assets.join(crate::vfx::VFX_DIRECTORY).join(&art.file)).ok()?;
        Some(FinisherPicture {
            art: art_id.to_owned(),
            format: video::PictureFormat::of(&bytes)?,
            bytes,
        })
    };
    let mut references = Vec::new();
    let mut image = |fighter: &moment::Fighter| {
        picture(fighter).map(|found| {
            references.push(found);
            references.len() - 1
        })
    };
    let attacker_image = image(&kill.attacker);
    let target_image = image(&kill.target);
    if references.is_empty() {
        return Err(FinisherReason::NoReference);
    }
    let (width_px, height_px) = resolution.frame_px();
    let refs = FinisherReferences {
        attacker: attacker_image,
        target: target_image,
        scene: None,
    };
    Ok((
        FinisherRequest {
            prompt: finisher_prompt_for_model(model, kill, place, scene, refs, None),
            references,
            seconds,
            width_px,
            height_px,
        },
        refs,
    ))
}

/// The kill a dev request stages on `combatants`: `attacker` (else the first hero standing) on
/// `target` (else the first foe standing, else the first foe); `None` without a hero or a foe.
pub fn staged_kill(
    combatants: &[df_battlefield::wire::CombatantView],
    attacker: Option<&str>,
    target: Option<&str>,
) -> Option<Kill> {
    use df_battlefield::wire::Side;
    let pick = |side: Side, wanted: Option<&str>| {
        let mut on_side = combatants.iter().filter(|combatant| combatant.side == side);
        match wanted {
            Some(id) => on_side.find(|combatant| combatant.id == id),
            None => on_side
                .clone()
                .find(|combatant| combatant.hit_points > 0)
                .or_else(|| on_side.next()),
        }
    };
    Some(Kill {
        seq: 0,
        attacker: moment::Fighter::of(pick(Side::Heroes, attacker)?),
        target: moment::Fighter::of(pick(Side::Enemies, target)?),
        move_name: None,
        damage_type: None,
        drama: Drama::OnDemand,
    })
}
