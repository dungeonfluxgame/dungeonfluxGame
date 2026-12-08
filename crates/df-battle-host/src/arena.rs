//! One level's running battle: the Lua runtime (`df_battle_script::BattleRuntime`), its recorded
//! timeline (`crate::replay`), its paced ticks and their pause. The runtime's calls block on its
//! owner thread, so they run on tokio's blocking pool; every call that changes the battle goes
//! through the timeline, one at a time, so each is recorded or checked against the recording. The
//! paced loop is a task that ends when the arena is dropped.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use df_battle_hand::wire::{HandError, HandView};
use df_battle_script::{BattleConfig, BattleError, BattleRuntime, BattleSnapshot};
use df_battlefield::timeline::{SeekTarget, TimelineView};
use df_battlefield::wire::DataFailureView;

use crate::feed::SliceFailures;
use crate::hand::view::{HandContext, hand_view};
use crate::hand::{HandInput, HandState, OfferClock};
use crate::replay::{Advance, Recording, ReplayError, ReplaySource, Timeline, log_loaded};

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
        let (runtime, timeline) = tokio::task::spawn_blocking(move || {
            let runtime = BattleRuntime::new(config).map_err(ArenaError::Runtime)?;
            let timeline = timeline(&runtime)?;
            Ok::<_, ArenaError>((runtime, timeline))
        })
        .await
        .map_err(|_| ArenaError::Interrupted)??;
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
        });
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
        self.with_timeline(|runtime, timeline| timeline.step_turn(runtime))
            .await
    }

    /// Starts the battle again from its seed, in a new recording; heroes played by phones stay
    /// theirs (written with the first tick).
    pub async fn reset(&self) -> Result<(), ArenaError> {
        let source = self.source.clone();
        self.with_timeline(move |runtime, timeline| {
            let claims = HandState::read(runtime)?.claims();
            runtime.reset()?;
            *timeline = Timeline::begin(runtime, source)?;
            if let Some(claims) = claims {
                timeline.play_input(runtime, vec![claims])?;
            }
            Ok(())
        })
        .await?;
        *self
            .slice_failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = SliceFailures::default();
        Ok(())
    }

    /// Moves the battle to `target` of its recording; a divergence found on the way pauses it.
    pub async fn seek(&self, target: SeekTarget) -> Result<TimelineView, ArenaError> {
        let diverged = self
            .with_timeline(move |runtime, timeline| {
                timeline.seek(runtime, target)?;
                Ok(timeline.diverged())
            })
            .await?;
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
    /// it, for `hero` when one is named.
    pub async fn hand(
        &self,
        hero: Option<String>,
        input: Option<HandInput>,
    ) -> Result<HandAnswer, ArenaError> {
        let level = self.level.clone();
        let (outcome, view, state) = self
            .with_timeline(move |runtime, timeline| {
                let outcome = match (hero.as_deref(), input) {
                    (Some(hero), Some(input)) => crate::hand::play(runtime, timeline, hero, input)?,
                    _ => Ok(()),
                };
                let snapshot = runtime.snapshot()?;
                let state = HandState::read(runtime)?;
                let context = HandContext {
                    level: &level,
                    hero: hero.as_deref(),
                    reviewing: !timeline.is_live(),
                };
                let view = hand_view(&snapshot, &state, &context);
                Ok((outcome, view, state))
            })
            .await?;
        self.hand_offers.note(&self.level, &state);
        Ok(HandAnswer { outcome, view })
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

    /// One paced tick; a divergence pauses the battle where it was found.
    async fn advance(&self) {
        let outcome = self
            .with_timeline(|runtime, timeline| timeline.advance(runtime))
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

/// One tick every `tick` while the arena lives and is not paused.
async fn paced_ticks(arena: Weak<Arena>, tick: Duration) {
    let mut pace = tokio::time::interval(tick);
    pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        pace.tick().await;
        let Some(arena) = arena.upgrade() else {
            return;
        };
        if arena.paused() {
            continue;
        }
        arena.advance().await;
    }
}
