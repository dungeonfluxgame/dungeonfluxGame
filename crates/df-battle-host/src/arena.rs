//! One level's running battle: the Lua runtime (`df_battle_script::BattleRuntime`), its recorded
//! timeline (`crate::replay`), its paced ticks and their pause. The runtime's calls block on its
//! owner thread, so they run on tokio's blocking pool; every call that changes the battle goes
//! through the timeline, one at a time, so each is recorded or checked against the recording. The
//! paced loop is a task that ends when the arena is dropped.

mod control;
mod holds;
mod launch;
mod narration;
mod pacing;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use df_battle_hand::wire::{HandError, HandView};
use df_battle_script::{BattleError, BattleRuntime, HeroBattleState};
use df_battlefield::wire::CombatantVisual;

use crate::custom_model::CustomModelStore;
use crate::dice::{CaptionHold, DiceHold, DiceThrows};
use crate::feed::SliceFailures;
use crate::hand::OfferClock;
use crate::intro::OpeningClock;
use crate::mcp::{LogSink, ToggleRegistry};
use crate::models::{ModelTiming, MoveHold};
use crate::narration::NarrationState;
use crate::replay::{ReplayError, ReplaySource, Timeline};
use crate::tempo::BattleMusic;

pub(super) fn record(line: String) {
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

/// Process-wide unique counter for [`Arena`] instances so view caches never confuse a restarted
/// battle on the same level with an older instance.
pub(super) static NEXT_ARENA_ID: AtomicU64 = AtomicU64::new(1);

/// A level's battle and its pace.
pub struct Arena {
    id: u64,
    /// Per-arena monotonic revision incremented on every state mutation (`notify`).
    revision: AtomicU64,
    level: String,
    runtime: Arc<BattleRuntime>,
    /// The battle's recording and the point of it shown; held for the whole of each call that
    /// changes the battle.
    timeline: Arc<Mutex<Timeline>>,
    /// What a new recording (after a reset) is of.
    source: ReplaySource,
    paused: AtomicBool,
    /// When the paced ticks were paused, while they are: on resume the holds move on by as long,
    /// as the page's clock stopped too.
    paused_since: Mutex<Option<Instant>>,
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
    /// The paced ticks' wait for the DM's caption, which the page holds until the dice land
    /// (`crate::dice::CaptionHold`).
    caption_hold: Mutex<CaptionHold>,
    /// How the page times the modelled figures (`crate::models`); `None` when the models cannot
    /// be read (every figure is a sprite then). Read again at each reset.
    model_timing: Mutex<Option<Arc<ModelTiming>>>,
    /// The battle assets folder: the music table and the models' timing are read from it again
    /// at each reset, so a saved edit plays from the next battle.
    assets_root: PathBuf,
    /// The scene the battle is in, for its music.
    scene: String,
    /// The paced ticks' wait for the modelled figures' walks and actions (`crate::models`).
    move_hold: Mutex<MoveHold>,
    /// The DM's lines and the paced ticks' wait for them (`crate::narration`); shared with the
    /// task voicing a line.
    narration: Arc<Mutex<NarrationState>>,
    /// Monotonic state-version notifier shared with `BattleHost` to wake active gRPC streams.
    state_version: Arc<tokio::sync::watch::Sender<u64>>,
    /// Structured log ring buffer shared with `BattleHost`.
    log_sink: Arc<LogSink>,
    /// Live feature toggle registry shared with `BattleHost`.
    toggles: Arc<ToggleRegistry>,
    /// Number of spawned player heroes atomically pre-claimed for phone control at launch.
    initial_claimed_count: usize,
    /// Per-combatant custom visuals supplied when this arena launched (`ALPHA-153`, `ALPHA-154`).
    visuals: BTreeMap<String, CombatantVisual>,
    /// Shared custom rigged `.glb` store for accurate per-hero `ModelTiming` hip heights.
    custom_models: Option<Arc<CustomModelStore>>,
    /// True once live play reaches `phase == "ended"` so `paced_ticks` parks without waking.
    ended: AtomicBool,
    /// Wakes a parked `paced_ticks` loop on reset, seek, resume, step, or arena drop.
    wake_ticks: Arc<tokio::sync::Notify>,
    /// Last observed composed-music track count so newly finished background tracks notify once.
    last_composed_count: AtomicUsize,
    /// Persistent explored fog-of-war memory (`0` unexplored, `128` explored) for this arena.
    explored: Mutex<Vec<u8>>,
}

impl Drop for Arena {
    fn drop(&mut self) {
        self.wake_ticks.notify_one();
    }
}

/// Initial per-hero state, human phone-control claims, dynamic encounter roster, and custom
/// combatant visuals applied atomically before step 0.
#[derive(Default)]
pub(crate) struct LaunchInit {
    /// Live player launches get a new recorded seed. Dev resets use the configured seed.
    pub(crate) fresh_seed: bool,
    pub(crate) hero_states: Vec<HeroBattleState>,
    pub(crate) claimed_heroes: Vec<String>,
    pub(crate) encounter: Option<serde_json::Value>,
    pub(crate) visuals: BTreeMap<String, CombatantVisual>,
    pub(crate) custom_models: Option<Arc<CustomModelStore>>,
}

/// What a phone's request did, and the battle after it.
pub struct HandAnswer {
    /// `Err` when the request was turned down; the battle is as it was.
    pub outcome: Result<(), HandError>,
    pub view: HandView,
}

impl Arena {
    /// Number of spawned player heroes pre-claimed for phone control when this arena launched.
    pub fn initial_claimed_count(&self) -> usize {
        self.initial_claimed_count
    }

    /// Per-combatant custom visuals supplied when this arena launched (`ALPHA-153`).
    pub fn visuals(&self) -> &BTreeMap<String, CombatantVisual> {
        &self.visuals
    }

    pub(super) fn notify(&self) {
        self.revision.fetch_add(1, Ordering::Release);
        self.state_version.send_modify(|version| {
            *version = version.wrapping_add(1);
        });
    }

    pub(super) fn is_ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }

    pub(super) fn wake_ticks(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.wake_ticks)
    }

    pub(super) fn mark_active_for_ticks(&self) {
        self.ended.store(false, Ordering::Release);
        self.wake_ticks.notify_one();
    }

    /// Process-unique identifier of this arena instance.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Per-arena monotonic state revision incremented on every tick, pause/resume, step, seek,
    /// reset, hand action, opening, or narration change.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn level(&self) -> &str {
        &self.level
    }

    /// The seed shared by the simulation, presentation cues and recording.
    pub(crate) fn seed(&self) -> u64 {
        self.source.seed
    }

    /// The hero sheets the battle started with.
    pub fn party(&self) -> &[serde_json::Value] {
        &self.source.party
    }

    /// The encounter preset the battle started with (`None` means the script's default).
    pub fn preset(&self) -> Option<&str> {
        self.source.preset.as_deref()
    }

    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn tick_ms(&self) -> u32 {
        u32::try_from(self.tick.as_millis()).unwrap_or(u32::MAX)
    }

    /// Runs `work` on the blocking pool with the runtime and the timeline held.
    pub(super) async fn with_timeline<T: Send + 'static>(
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
}
