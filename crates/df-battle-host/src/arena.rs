//! One level's running battle: the Lua runtime (`df_battle_script::BattleRuntime`), its recorded
//! timeline (`crate::replay`), its paced ticks and their pause. The runtime's calls block on its
//! owner thread, so they run on tokio's blocking pool; every call that changes the battle goes
//! through the timeline, one at a time, so each is recorded or checked against the recording. The
//! paced loop is a task that ends when the arena is dropped.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use df_battle_dice::JoltTumbler;
use df_battle_hand::wire::{HandError, HandView};
use df_battle_script::{BattleConfig, BattleError, BattleRuntime, BattleSnapshot};
use df_battlefield::dice_roll::RollView;
use df_battlefield::timeline::{SeekTarget, TimelineView};
use df_battlefield::wire::{BattleView, DataFailureView, MusicView};

use crate::dice::{DiceHold, DicePoll, DiceThrows, maxima as dice_maxima};
use crate::feed::SliceFailures;
use crate::hand::view::{HandContext, hand_view};
use crate::hand::{HandInput, HandState, OfferClock};
use crate::intro::{HoldEnd, OpeningClock, opening_of};
use crate::replay::{Advance, Recording, ReplayError, ReplaySource, Timeline, log_loaded};
use crate::tempo::{BattleMusic, compose, read_table};

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// Why an arena call failed.
#[derive(Debug)]
pub enum ArenaError {
    Runtime(BattleError),
    Replay(ReplayError),
    /// The blocking task running the call stopped before it answered.
    Interrupted,
}

impl std::fmt::Display for ArenaError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Runtime(error) => write!(formatter, "{error}"),
            Self::Replay(error) => write!(formatter, "{error}"),
            Self::Interrupted => formatter.write_str("the battle call was interrupted"),
        }
    }
}

impl std::error::Error for ArenaError {}

impl From<ReplayError> for ArenaError {
    fn from(error: ReplayError) -> Self {
        match error {
            ReplayError::Runtime(error) => Self::Runtime(error),
            other => Self::Replay(other),
        }
    }
}

/// A level's battle and its pace.
pub struct Arena {
    level: String,
    runtime: Arc<BattleRuntime>,
    /// The battle's recording and the point of it shown; held for the whole of each call that
    /// changes the battle.
    timeline: Arc<Mutex<Timeline>>,
    /// What a new recording (after a reset) is of.
    source: ReplaySource,
    paused: AtomicBool,
    tick: Duration,
    /// The last tick error logged, so a standing error is logged once, not every tick.
    last_tick_error: Mutex<Option<String>>,
    /// The data files that failed to load and still stand.
    slice_failures: Mutex<SliceFailures>,
    /// When each phone offer was first seen.
    hand_offers: OfferClock,
    /// The battle's music, when the assets have a music table.
    music: Mutex<Option<BattleMusic>>,
    /// The music's clock: its milliseconds count from here.
    music_clock: Instant,
    /// The battle's opening and its hold on the paced ticks (`crate::intro`); shared with the
    /// work run under the timeline's lock, so a restart holds its opening before a tick can play.
    opening: Arc<Mutex<OpeningClock>>,
    /// The rolls' thrown dice (`crate::dice`).
    dice: Arc<DiceThrows>,
    /// The paced ticks' wait for the TV's dice moments (`crate::dice`).
    dice_hold: Mutex<DiceHold>,
}

/// What a phone's request did, and the battle after it.
pub struct HandAnswer {
    /// `Err` when the request was turned down; the battle is as it was.
    pub outcome: Result<(), HandError>,
    pub view: HandView,
}

impl Arena {
    /// Starts the battle `config` describes, recorded into `source.directory`, and its paced
    /// ticks, one every `tick`.
    pub async fn start(
        config: BattleConfig,
        source: ReplaySource,
        tick: Duration,
    ) -> Result<Arc<Self>, ArenaError> {
        let begin_source = source.clone();
        Self::launch(config, source, tick, false, move |runtime| {
            Timeline::begin(runtime, begin_source)
        })
        .await
    }

    /// Starts a battle on `config` (the replay's level, seed and party) showing `recording` from
    /// its step 0, paused.
    pub async fn load(
        config: BattleConfig,
        source: ReplaySource,
        tick: Duration,
        recording: Recording,
    ) -> Result<Arc<Self>, ArenaError> {
        let open_source = source.clone();
        let started = Instant::now();
        Self::launch(config, source, tick, true, move |runtime| {
            let timeline = Timeline::open(runtime, recording, open_source)?;
            log_loaded(&timeline, started.elapsed().as_millis());
            Ok(timeline)
        })
        .await
    }

    async fn launch(
        config: BattleConfig,
        source: ReplaySource,
        tick: Duration,
        paused: bool,
        timeline: impl FnOnce(&BattleRuntime) -> Result<Timeline, ReplayError> + Send + 'static,
    ) -> Result<Arc<Self>, ArenaError> {
        let scene = config.scene_id.clone();
        let (runtime, timeline, music_table) = tokio::task::spawn_blocking(move || {
            let music_table = read_table(&config.assets_root);
            let runtime = BattleRuntime::new(config).map_err(ArenaError::Runtime)?;
            let timeline = timeline(&runtime)?;
            Ok::<_, ArenaError>((runtime, timeline, music_table))
        })
        .await
        .map_err(|_| ArenaError::Interrupted)??;
        let music =
            music_table.and_then(|table| BattleMusic::new(&source.level, &scene, table, 0).ok());
        if let (Some(composer), Some((profile, prompt, length_ms))) = (
            compose::installed(),
            music.as_ref().and_then(BattleMusic::compose_wish),
        ) {
            composer.request(&source.level, &profile, &prompt, length_ms);
        }
        let arena = Arc::new(Self {
            level: source.level.clone(),
            runtime: Arc::new(runtime),
            timeline: Arc::new(Mutex::new(timeline)),
            source,
            paused: AtomicBool::new(paused),
            tick,
            last_tick_error: Mutex::new(None),
            slice_failures: Mutex::new(SliceFailures::default()),
            hand_offers: OfferClock::default(),
            music: Mutex::new(music),
            music_clock: Instant::now(),
            opening: Arc::new(Mutex::new(OpeningClock::default())),
            dice: Arc::new(DiceThrows::new(Arc::new(JoltTumbler::new()))),
            dice_hold: Mutex::new(DiceHold::default()),
        });
        arena.show_opening().await;
        tokio::spawn(paced_ticks(Arc::downgrade(&arena), tick));
        Ok(arena)
    }

    pub fn level(&self) -> &str {
        &self.level
    }

    /// The hero sheets the battle started with.
    pub fn party(&self) -> &[serde_json::Value] {
        &self.source.party
    }

    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    /// Pauses or resumes the paced ticks (live play, or playing the recording while reviewing);
    /// `None` toggles. Returns whether they are paused now.
    pub fn set_paused(&self, paused: Option<bool>) -> bool {
        let now = paused.unwrap_or(!self.paused());
        self.paused.store(now, Ordering::Relaxed);
        now
    }

    pub fn tick_ms(&self) -> u32 {
        u32::try_from(self.tick.as_millis()).unwrap_or(u32::MAX)
    }

    pub async fn snapshot(&self) -> Result<BattleSnapshot, ArenaError> {
        let runtime = Arc::clone(&self.runtime);
        tokio::task::spawn_blocking(move || runtime.snapshot())
            .await
            .map_err(|_| ArenaError::Interrupted)?
            .map_err(ArenaError::Runtime)
    }

    /// Plays one whole turn now: live, recorded; while reviewing, to the next recorded turn.
    pub async fn step(&self) -> Result<(), ArenaError> {
        self.end_opening(HoldEnd::Step);
        self.with_timeline(|runtime, timeline| timeline.step_turn(runtime))
            .await
    }

    /// Starts the battle again from its seed, in a new recording; heroes played by phones stay
    /// theirs. The claims are written before the recording begins, so its step 0 holds them and
    /// no tick plays; the new opening holds before the timeline is let go, so nothing acts before
    /// it, and the first offer comes with the first paced tick after it.
    pub async fn reset(&self) -> Result<(), ArenaError> {
        let (source, level, opening) = (
            self.source.clone(),
            self.level.clone(),
            Arc::clone(&self.opening),
        );
        self.with_timeline(move |runtime, timeline| {
            let claims = HandState::read(runtime)?.claims();
            runtime.reset()?;
            if let Some(claims) = claims {
                runtime.set_resource(&claims.resource, claims.value)?;
            }
            *timeline = Timeline::begin(runtime, source)?;
            show_opening_of(&opening, &level, runtime);
            Ok(())
        })
        .await?;
        self.clear_dice_hold();
        *self
            .slice_failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = SliceFailures::default();
        Ok(())
    }

    /// Moves the battle to `target` of its recording; a divergence found on the way pauses it.
    pub async fn seek(&self, target: SeekTarget) -> Result<TimelineView, ArenaError> {
        let (level, opening) = (self.level.clone(), Arc::clone(&self.opening));
        let diverged = self
            .with_timeline(move |runtime, timeline| {
                timeline.seek(runtime, target)?;
                // Back at its start the battle shows its opening again, held before a tick can
                // play; anywhere else it has none.
                if timeline.position() == 0 {
                    show_opening_of(&opening, &level, runtime);
                } else {
                    opening
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .end(&level, HoldEnd::Seek, Instant::now());
                }
                Ok(timeline.diverged())
            })
            .await?;
        self.clear_dice_hold();
        if diverged {
            self.set_paused(Some(true));
        }
        self.timeline().await
    }

    /// Plays on live from the point shown, in a branch of the recording, and unpauses.
    pub async fn resume(&self) -> Result<TimelineView, ArenaError> {
        self.with_timeline(|runtime, timeline| timeline.resume(runtime))
            .await?;
        self.set_paused(Some(false));
        self.timeline().await
    }

    /// The timeline as the page draws it.
    pub async fn timeline(&self) -> Result<TimelineView, ArenaError> {
        let (playing, tick_ms) = (!self.paused(), self.tick_ms());
        self.with_timeline(move |_, timeline| Ok(timeline.view(playing, tick_ms)))
            .await
    }

    /// The data files that failed to load and still stand, after reading `snapshot`.
    pub fn data_failures(&self, snapshot: &BattleSnapshot) -> Vec<DataFailureView> {
        self.slice_failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .update(snapshot)
    }

    /// Plays a phone's `input` for `hero` (none: only reads), then the battle as that phone sees
    /// it, for `hero` when one is named. While the battle holds its opening every input is turned
    /// down (`HandError::Opening`): a claim or a choice would play a tick under the opening, and no
    /// offer is shown or timed until it ends.
    pub async fn hand(
        &self,
        hero: Option<String>,
        input: Option<HandInput>,
    ) -> Result<HandAnswer, ArenaError> {
        let level = self.level.clone();
        let opening = self.holds_opening();
        let (outcome, view, state) = self
            .with_timeline(move |runtime, timeline| {
                let outcome = match (hero.as_deref(), input) {
                    (Some(_), Some(_)) if opening => Err(HandError::Opening),
                    (Some(hero), Some(input)) => crate::hand::play(runtime, timeline, hero, input)?,
                    _ => Ok(()),
                };
                let snapshot = runtime.snapshot()?;
                let state = HandState::read(runtime)?;
                let context = HandContext {
                    level: &level,
                    hero: hero.as_deref(),
                    reviewing: !timeline.is_live(),
                    opening,
                };
                let view = hand_view(&snapshot, &state, &context);
                Ok((outcome, view, state))
            })
            .await?;
        if !opening {
            self.hand_offers.note(&self.level, &state);
        }
        Ok(HandAnswer { outcome, view })
    }

    /// The music after hearing `snapshot` of this battle; `None` without a music table.
    pub fn music(&self, snapshot: &BattleSnapshot) -> Option<MusicView> {
        let now_ms = u64::try_from(self.music_clock.elapsed().as_millis()).unwrap_or(u64::MAX);
        let composed = compose::installed()
            .map(|composer| composer.composed())
            .unwrap_or_default();
        let mut music = self
            .music
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let music = music.as_mut()?;
        music.observe(snapshot, now_ms, &composed);
        Some(music.view(now_ms))
    }

    /// Shows the opening the battle is at now (none when it is not at its start), holding its
    /// paced ticks for it; a battle that cannot be read shows none.
    async fn show_opening(&self) {
        let (runtime, level, opening) = (
            Arc::clone(&self.runtime),
            self.level.clone(),
            Arc::clone(&self.opening),
        );
        // Work that stopped before showing shows no opening, as a battle that cannot be read.
        let _shown =
            tokio::task::spawn_blocking(move || show_opening_of(&opening, &level, &runtime)).await;
    }

    /// Ends the opening's hold for `reason`.
    fn end_opening(&self, reason: HoldEnd) {
        self.opening_clock()
            .end(&self.level, reason, Instant::now());
    }

    /// Whether the paced ticks wait for the dice moments of the last tick's rolls now; logs when
    /// the wait ends.
    fn holds_dice(&self) -> bool {
        let poll = self
            .dice_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .poll(Instant::now());
        if poll == DicePoll::Resumed {
            record(format!("BATTLE dice hold resumed level={}", self.level));
        }
        poll == DicePoll::Held
    }

    fn clear_dice_hold(&self) {
        self.dice_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    /// Holds the paced ticks for the dice moments of the rolls the tick just played.
    async fn hold_for_dice(&self) {
        let Ok(snapshot) = self.snapshot().await else {
            return;
        };
        let dice = Arc::clone(&self.dice);
        let Ok(rolls) = tokio::task::spawn_blocking(move || {
            dice.rolls(&snapshot.feed, &|id: &str| id.to_owned(), &|_: &str| None)
        })
        .await
        else {
            return;
        };
        let held = self
            .dice_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .note(&rolls, Instant::now());
        if let Some((count, ms)) = held {
            record(format!(
                "BATTLE dice hold level={} rolls={count} ms={ms}",
                self.level
            ));
        }
    }

    /// Whether the paced ticks wait for the opening now.
    pub fn holds_opening(&self) -> bool {
        self.opening_clock().holds(&self.level, Instant::now())
    }

    /// The opening the battle holds for now, for the page; its throw lasts as long as the
    /// initiative dice moments among `rolls` (`crate::dice`), when there are any.
    pub fn opening(
        &self,
        rolls: &[df_battlefield::dice_roll::RollView],
    ) -> Option<df_battlefield::intro::OpeningView> {
        let throw_ms: u32 = rolls
            .iter()
            .filter(|roll| roll.kind == df_battlefield::dice_roll::RollKind::Initiative)
            .map(|roll| roll.moment_ms)
            .sum();
        let mut clock = self.opening_clock();
        clock.measure_throw(&self.level, throw_ms);
        clock.view(&self.level, Instant::now())
    }

    /// A page's report of `part` of opening `number` (`crate::intro::take_page_reports`).
    pub fn opening_report(&self, number: u64, part: &str) {
        self.opening_clock()
            .page_report(&self.level, number, part, Instant::now());
    }

    /// The newest rolls of `snapshot`'s feed with their dice thrown, named as `view` names its
    /// combatants (`crate::dice`); none when the throws' task stopped.
    pub async fn dice_rolls(&self, snapshot: &BattleSnapshot, view: &BattleView) -> Vec<RollView> {
        let feed = snapshot.feed.clone();
        let names: BTreeMap<String, String> = view
            .combatants
            .iter()
            .map(|combatant| (combatant.id.clone(), combatant.name.clone()))
            .collect();
        let maxima = dice_maxima(&view.combatants);
        let dice = Arc::clone(&self.dice);
        tokio::task::spawn_blocking(move || {
            let name_of = |id: &str| names.get(id).cloned().unwrap_or_else(|| id.to_owned());
            let maximum_of = |id: &str| maxima.get(id).copied();
            dice.rolls(&feed, &name_of, &maximum_of)
        })
        .await
        .unwrap_or_else(|_| {
            record(format!("BATTLE dice task_stopped level={}", self.level));
            Vec::new()
        })
    }

    /// The hero waiting for its phone's move, when one is; a hand that cannot be read names none.
    pub async fn waiting_on(&self) -> Option<String> {
        let runtime = Arc::clone(&self.runtime);
        let read = tokio::task::spawn_blocking(move || HandState::read(&runtime)).await;
        let state = read.ok()?.ok()?;
        state.waiting().map(|waiting| waiting.id.to_owned())
    }

    fn opening_clock(&self) -> std::sync::MutexGuard<'_, OpeningClock> {
        self.opening
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Milliseconds the hero waited from offer `stamp` to now, when the offer was seen.
    pub fn hand_waited_ms(&self, hero: &str, stamp: u64) -> Option<u128> {
        self.hand_offers.waited_ms(hero, stamp)
    }

    /// Runs `work` on the blocking pool with the runtime and the timeline held.
    async fn with_timeline<T: Send + 'static>(
        &self,
        work: impl FnOnce(&BattleRuntime, &mut Timeline) -> Result<T, ReplayError> + Send + 'static,
    ) -> Result<T, ArenaError> {
        let (runtime, timeline) = (Arc::clone(&self.runtime), Arc::clone(&self.timeline));
        tokio::task::spawn_blocking(move || {
            let mut timeline = timeline
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            work(&runtime, &mut timeline)
        })
        .await
        .map_err(|_| ArenaError::Interrupted)?
        .map_err(ArenaError::from)
    }

    /// One paced tick; a divergence pauses the battle where it was found. An opening shown while
    /// the tick waited for the timeline (a restart) holds it: it plays nothing.
    async fn advance(&self) {
        let (level, opening) = (self.level.clone(), Arc::clone(&self.opening));
        let outcome = self
            .with_timeline(move |runtime, timeline| {
                let held = opening
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .holds(&level, Instant::now());
                if held {
                    return Ok(Advance::default());
                }
                timeline.advance(runtime)
            })
            .await;
        let outcome = match outcome {
            Ok(Advance { diverged: true, .. }) => {
                self.set_paused(Some(true));
                Ok(())
            }
            Ok(Advance {
                error: Some(message),
                ..
            }) => Err(ArenaError::Runtime(BattleError::Script { message })),
            Ok(Advance { error: None, .. }) => Ok(()),
            Err(error) => Err(error),
        };
        self.note_tick(outcome);
        let runtime = Arc::clone(&self.runtime);
        let read = tokio::task::spawn_blocking(move || HandState::read(&runtime)).await;
        // A hand that cannot be read now is read again after the next tick; its offer is logged
        // then.
        if let Ok(Ok(state)) = read {
            self.hand_offers.note(&self.level, &state);
        }
        self.hold_for_dice().await;
        // The music hears every tick, whether or not a page is watching.
        let has_music = self
            .music
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_some();
        if has_music && let Ok(snapshot) = self.snapshot().await {
            self.music(&snapshot);
        }
    }

    /// Logs a tick's outcome when it differs from the last one logged.
    fn note_tick(&self, outcome: Result<(), ArenaError>) {
        let error = outcome.err().map(|error| error.to_string());
        let mut last = self
            .last_tick_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *last == error {
            return;
        }
        match &error {
            Some(error) => record(format!(
                "BATTLE tick_failed level={} error={error:?}",
                self.level
            )),
            None => record(format!("BATTLE tick_recovered level={}", self.level)),
        }
        *last = error;
    }
}

/// Shows the opening `runtime`'s battle is at now on `clock` (none when it is not at its start or
/// cannot be read), holding the paced ticks for it.
fn show_opening_of(clock: &Mutex<OpeningClock>, level: &str, runtime: &BattleRuntime) {
    let opening = runtime
        .snapshot()
        .ok()
        .and_then(|snapshot| opening_of(&snapshot));
    clock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .show(level, opening, Instant::now());
}

/// One tick every `tick` while the arena lives and is not paused.
async fn paced_ticks(arena: Weak<Arena>, tick: Duration) {
    let mut pace = tokio::time::interval(tick);
    pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        pace.tick().await;
        let Some(arena) = arena.upgrade() else {
            return;
        };
        if arena.paused() || arena.holds_opening() || arena.holds_dice() {
            continue;
        }
        arena.advance().await;
    }
}
