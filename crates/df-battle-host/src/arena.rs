//! One level's running battle: the Lua runtime (`df_battle_script::BattleRuntime`), its recorded
//! timeline (`crate::replay`), its paced ticks and their pause. The runtime's calls block on its
//! owner thread, so they run on tokio's blocking pool; every call that changes the battle goes
//! through the timeline, one at a time, so each is recorded or checked against the recording. The
//! paced loop is a task that ends when the arena is dropped.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use df_battle_hand::wire::{HandError, HandView};
use df_battle_script::{BattleConfig, BattleError, BattleRuntime, BattleSnapshot, HeroBattleState};
use df_battlefield::dice_roll::RollView;
use df_battlefield::timeline::{SeekTarget, TimelineView};
use df_battlefield::wire::{
    BattleView, CombatantVisual, DataFailureView, InspectView, MusicView, NarrationView,
};

use crate::custom_model::CustomModelStore;
use crate::dice::{CaptionHold, DiceHold, DicePoll, DiceThrows, maxima as dice_maxima};
use crate::feed::SliceFailures;
use crate::floor::FloorGrid;
use crate::hand::view::{HandContext, hand_view};
use crate::hand::{HandInput, HandState, OfferClock};
use crate::intro::{HoldEnd, OpeningClock, opening_of};
use crate::mcp::{LogSink, ToggleRegistry};
use crate::models::{ModelTiming, MoveHold, TimingContext};
use crate::narration::{self, Ask, NarratedLine, Narration, NarrationState};
use crate::replay::{Advance, Recording, ReplayError, ReplaySource, Timeline, log_loaded};
use crate::tempo::table::MusicTable;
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

/// Process-wide unique counter for [`Arena`] instances so view caches never confuse a restarted
/// battle on the same level with an older instance.
static NEXT_ARENA_ID: AtomicU64 = AtomicU64::new(1);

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

/// Pre-claims valid spawned player heroes in `battle.hand.controlled` before step 0 is recorded so
/// human-seated heroes wait for phone input instead of running on AI autopilot after the opening.
fn apply_initial_claims(
    runtime: &BattleRuntime,
    claimed_heroes: &[String],
) -> Result<usize, BattleError> {
    if claimed_heroes.is_empty() {
        return Ok(0);
    }
    let snapshot = runtime.snapshot()?;
    let mut hand = match runtime.resource(crate::hand::HAND_RESOURCE)? {
        Some(serde_json::Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    };
    let mut controlled = match hand.remove("controlled") {
        Some(serde_json::Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    };
    let mut applied = 0usize;
    for hero_id in claimed_heroes {
        if hero_id.is_empty() || controlled.contains_key(hero_id) {
            continue;
        }
        if crate::hand::view::is_hero(&snapshot, hero_id) {
            controlled.insert(hero_id.clone(), serde_json::Value::Bool(true));
            applied += 1;
        }
    }
    if applied > 0 {
        hand.insert(
            "controlled".to_owned(),
            serde_json::Value::Object(controlled),
        );
        runtime.set_resource(crate::hand::HAND_RESOURCE, serde_json::Value::Object(hand))?;
    }
    Ok(applied)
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
        let state_version = Arc::new(tokio::sync::watch::channel(0).0);
        Self::start_notifying(
            config,
            source,
            tick,
            state_version,
            Arc::new(LogSink::new()),
            Arc::new(ToggleRegistry::new()),
        )
        .await
    }

    /// Starts the battle `config` describes and notifies `state_version` on every state mutation.
    pub(crate) async fn start_notifying(
        config: BattleConfig,
        source: ReplaySource,
        tick: Duration,
        state_version: Arc<tokio::sync::watch::Sender<u64>>,
        log_sink: Arc<LogSink>,
        toggles: Arc<ToggleRegistry>,
    ) -> Result<Arc<Self>, ArenaError> {
        Self::start_notifying_with_init(
            config,
            source,
            tick,
            state_version,
            log_sink,
            toggles,
            LaunchInit::default(),
        )
        .await
    }

    /// Starts the battle `config` describes, applying `init.hero_states` and pre-claiming
    /// `init.claimed_heroes` before step 0 is recorded or any paced tick runs.
    pub(crate) async fn start_notifying_with_init(
        config: BattleConfig,
        source: ReplaySource,
        tick: Duration,
        state_version: Arc<tokio::sync::watch::Sender<u64>>,
        log_sink: Arc<LogSink>,
        toggles: Arc<ToggleRegistry>,
        init: LaunchInit,
    ) -> Result<Arc<Self>, ArenaError> {
        let begin_source = source.clone();
        let initial_paused = toggles.is_enabled("paused");
        Self::launch(
            config,
            source,
            tick,
            initial_paused,
            state_version,
            log_sink,
            toggles,
            init,
            move |runtime| Timeline::begin(runtime, begin_source),
        )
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
        let state_version = Arc::new(tokio::sync::watch::channel(0).0);
        Self::load_notifying(
            config,
            source,
            tick,
            recording,
            state_version,
            Arc::new(LogSink::new()),
            Arc::new(ToggleRegistry::new()),
        )
        .await
    }

    /// Starts a replay battle and notifies `state_version` on every state mutation.
    pub(crate) async fn load_notifying(
        config: BattleConfig,
        source: ReplaySource,
        tick: Duration,
        recording: Recording,
        state_version: Arc<tokio::sync::watch::Sender<u64>>,
        log_sink: Arc<LogSink>,
        toggles: Arc<ToggleRegistry>,
    ) -> Result<Arc<Self>, ArenaError> {
        let open_source = source.clone();
        let started = Instant::now();
        Self::launch(
            config,
            source,
            tick,
            true,
            state_version,
            log_sink,
            toggles,
            LaunchInit::default(),
            move |runtime| {
                let timeline = Timeline::open(runtime, recording, open_source)?;
                log_loaded(&timeline, started.elapsed().as_millis());
                Ok(timeline)
            },
        )
        .await
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal constructor forwarding shared host handles"
    )]
    async fn launch(
        mut config: BattleConfig,
        source: ReplaySource,
        tick: Duration,
        paused: bool,
        state_version: Arc<tokio::sync::watch::Sender<u64>>,
        log_sink: Arc<LogSink>,
        toggles: Arc<ToggleRegistry>,
        init: LaunchInit,
        timeline: impl FnOnce(&BattleRuntime) -> Result<Timeline, ReplayError> + Send + 'static,
    ) -> Result<Arc<Self>, ArenaError> {
        let scene = config.scene_id.clone();
        let assets_root = config.assets_root.clone();
        let visuals = init.visuals;
        let custom_models = init.custom_models;
        let encounter_for_ecs = init.encounter.clone();
        if let Some(encounter) = init.encounter {
            config.party.push(serde_json::json!({
                "__df_dynamic_encounter": true,
                "encounter": encounter,
            }));
        }
        let (runtime, timeline, music_table, model_timing, initial_claimed_count) =
            tokio::task::spawn_blocking(move || {
                let music_table = read_table(&config.assets_root);
                let model_timing = ModelTiming::read(&config.assets_root);
                let runtime = match crate::motions::battle_motions(&config.assets_root) {
                    Some(motions) => BattleRuntime::with_motions(config, motions),
                    None => BattleRuntime::new(config),
                }
                .map_err(ArenaError::Runtime)?;
                if let Some(encounter) = encounter_for_ecs {
                    runtime
                        .set_resource("battle.encounter", encounter)
                        .map_err(ArenaError::Runtime)?;
                }
                if !init.hero_states.is_empty() {
                    runtime
                        .sync_hero_states(&init.hero_states)
                        .map_err(ArenaError::Runtime)?;
                }
                let claimed = apply_initial_claims(&runtime, &init.claimed_heroes)
                    .map_err(ArenaError::Runtime)?;
                let timeline = timeline(&runtime)?;
                Ok::<_, ArenaError>((runtime, timeline, music_table, model_timing, claimed))
            })
            .await
            .map_err(|_| ArenaError::Interrupted)??;
        let model_timing = timing_of(&source.level, model_timing);
        let music = music_of(&source.level, &scene, music_table, 0);
        let arena = Arc::new(Self {
            id: NEXT_ARENA_ID.fetch_add(1, Ordering::Relaxed),
            revision: AtomicU64::new(1),
            level: source.level.clone(),
            runtime: Arc::new(runtime),
            timeline: Arc::new(Mutex::new(timeline)),
            source,
            paused: AtomicBool::new(paused),
            paused_since: Mutex::new(paused.then(Instant::now)),
            tick,
            last_tick_error: Mutex::new(None),
            slice_failures: Mutex::new(SliceFailures::default()),
            hand_offers: OfferClock::default(),
            music: Mutex::new(music),
            music_clock: Instant::now(),
            opening: Arc::new(Mutex::new(OpeningClock::default())),
            dice: Arc::new(DiceThrows::new()),
            dice_hold: Mutex::new(DiceHold::default()),
            caption_hold: Mutex::new(CaptionHold::default()),
            model_timing: Mutex::new(model_timing),
            assets_root,
            scene,
            move_hold: Mutex::new(MoveHold::default()),
            narration: Arc::new(Mutex::new(NarrationState::default())),
            state_version,
            log_sink,
            toggles,
            initial_claimed_count,
            visuals,
            custom_models,
            ended: AtomicBool::new(false),
            wake_ticks: Arc::new(tokio::sync::Notify::new()),
            last_composed_count: AtomicUsize::new(
                compose::installed().map_or(0, |composer| composer.composed().len()),
            ),
            explored: Mutex::new(Vec::new()),
        });
        arena.show_opening().await;
        arena.notify();
        tokio::spawn(paced_ticks(Arc::downgrade(&arena), tick));
        Ok(arena)
    }

    /// Number of spawned player heroes pre-claimed for phone control when this arena launched.
    pub fn initial_claimed_count(&self) -> usize {
        self.initial_claimed_count
    }

    /// Per-combatant custom visuals supplied when this arena launched (`ALPHA-153`).
    pub fn visuals(&self) -> &BTreeMap<String, CombatantVisual> {
        &self.visuals
    }

    fn notify(&self) {
        self.revision.fetch_add(1, Ordering::Release);
        self.state_version.send_modify(|version| {
            *version = version.wrapping_add(1);
        });
    }

    fn is_ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }

    fn wake_ticks(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.wake_ticks)
    }

    fn mark_active_for_ticks(&self) {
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

    /// Pauses or resumes the paced ticks (live play, or playing the recording while reviewing);
    /// `None` toggles. Returns whether they are paused now.
    pub fn set_paused(&self, paused: Option<bool>) -> bool {
        let now = paused.unwrap_or(!self.paused());
        let was = self.paused.swap(now, Ordering::Relaxed);
        let mut since = self
            .paused_since
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match (was, now) {
            (false, true) => {
                let at = Instant::now();
                *since = Some(at);
                self.freeze_holds(at);
            }
            (true, false) if since.take().is_some() => self.thaw_holds(Instant::now()),
            _ => {}
        }
        if was != now {
            let mut fields = serde_json::Map::new();
            fields.insert("level".to_owned(), serde_json::json!(self.level));
            fields.insert("paused".to_owned(), serde_json::json!(now));
            self.log_sink.record(
                "arena",
                "info",
                if now { "arena_pause" } else { "arena_resume" },
                format!(
                    "arena {} {}",
                    self.level,
                    if now { "paused" } else { "resumed" }
                ),
                fields,
            );
            self.notify();
            if !now {
                self.wake_ticks.notify_one();
            }
        }
        now
    }

    /// Stops the opening, dice, move and caption holds at `at`, the battle paused: the page's play
    /// clock stands still, so none of them may run out or end while it does.
    fn freeze_holds(&self, at: Instant) {
        self.opening_clock().freeze(&self.level, at);
        self.dice_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .freeze(at);
        self.move_hold_now().freeze(at);
        self.caption_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .freeze(at);
    }

    /// Starts the holds again at `at`, each keeping the time it had left, so the page's dice,
    /// walks and caption resume where they stopped.
    fn thaw_holds(&self, at: Instant) {
        self.opening_clock().thaw(&self.level, at);
        let by = self
            .dice_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .thaw(at);
        self.move_hold_now().thaw(at);
        self.caption_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .thaw(at);
        record(format!(
            "BATTLE pause resumed level={} paused_ms={}",
            self.level,
            by.as_millis()
        ));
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

    /// Synchronizes tabletop or previous-wave [`HeroBattleState`] records into this arena's live
    /// battle ECS world, notifying watchers if any hero entity was updated.
    pub async fn sync_hero_states(
        &self,
        states: Vec<HeroBattleState>,
    ) -> Result<usize, ArenaError> {
        if states.is_empty() {
            return Ok(0);
        }
        let updated = self
            .with_timeline(move |runtime, _| Ok(runtime.sync_hero_states(&states)?))
            .await?;
        if updated > 0 {
            self.notify();
        }
        Ok(updated)
    }

    /// Extracts live [`HeroBattleState`] records for every non-token hero combatant in this arena.
    pub async fn extract_hero_states(&self) -> Result<Vec<HeroBattleState>, ArenaError> {
        let runtime = Arc::clone(&self.runtime);
        tokio::task::spawn_blocking(move || runtime.extract_hero_states())
            .await
            .map_err(|_| ArenaError::Interrupted)?
            .map_err(ArenaError::Runtime)
    }

    /// Reads the current snapshot and waiting hero in a single blocking hop on the runtime.
    pub(crate) async fn snapshot_and_waiting(
        &self,
    ) -> Result<(Arc<BattleSnapshot>, Option<String>), ArenaError> {
        let runtime = Arc::clone(&self.runtime);
        tokio::task::spawn_blocking(move || {
            let snapshot = runtime.snapshot().map_err(ArenaError::Runtime)?;
            let waiting = HandState::read(&runtime)
                .ok()
                .and_then(|state| state.waiting().map(|waiting| waiting.id.to_owned()));
            Ok((Arc::new(snapshot), waiting))
        })
        .await
        .map_err(|_| ArenaError::Interrupted)?
    }

    async fn advance_holds_to_snapshot(&self) {
        // What the battle was moved to has been played: only what plays from there holds the
        // ticks, for its own movers and rolls.
        let seen = self
            .snapshot()
            .await
            .ok()
            .and_then(|snapshot| snapshot.feed.iter().map(|event| event.seq).max())
            .unwrap_or(0);
        self.dice_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear_to(seen);
        self.move_hold_now().clear_to(seen);
    }

    /// Plays one whole turn now: live, recorded; while reviewing, to the next recorded turn.
    pub async fn step(&self) -> Result<(), ArenaError> {
        self.end_opening(HoldEnd::Step);
        self.with_timeline(|runtime, timeline| timeline.step_turn(runtime))
            .await?;
        self.advance_holds_to_snapshot().await;
        self.mark_active_for_ticks();
        self.notify();
        Ok(())
    }

    /// Spawns a combatant into this running battle and splices it into initiative order.
    pub async fn add_combatant(
        &self,
        entry: serde_json::Value,
        side: String,
    ) -> Result<serde_json::Value, ArenaError> {
        let added = self
            .with_timeline(move |runtime, _timeline| Ok(runtime.add_combatant(entry, &side)?))
            .await?;
        self.mark_active_for_ticks();
        self.notify();
        Ok(added)
    }

    /// Removes a combatant from this running battle.
    pub async fn remove_combatant(&self, id: String) -> Result<serde_json::Value, ArenaError> {
        let removed = self
            .with_timeline(move |runtime, _timeline| Ok(runtime.remove_combatant(&id)?))
            .await?;
        self.mark_active_for_ticks();
        self.notify();
        Ok(removed)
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
        self.reread_assets().await;
        self.clear_dice_hold();
        self.clear_move_hold();
        self.narration_now().clear();
        self.caption_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        *self
            .slice_failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = SliceFailures::default();
        self.explored
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        let mut fields = serde_json::Map::new();
        fields.insert("level".to_owned(), serde_json::json!(self.level));
        self.log_sink.record(
            "arena",
            "info",
            "arena_reset",
            format!("arena {} reset", self.level),
            fields,
        );
        self.mark_active_for_ticks();
        self.notify();
        Ok(())
    }

    /// Computes party line-of-sight against `floor`, updates this arena's explored fog memory,
    /// and strips unseen enemies from `view` before it is serialized to clients.
    pub fn apply_visibility(&self, floor: &FloorGrid, view: &mut BattleView) {
        let mut explored = self
            .explored
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::view::apply_party_visibility(floor, &mut explored, view);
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
        self.advance_holds_to_snapshot().await;
        self.narration_now().clear();
        self.caption_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        if diverged {
            self.set_paused(Some(true));
        }
        self.mark_active_for_ticks();
        self.notify();
        self.timeline().await
    }

    /// Plays on live from the point shown, in a branch of the recording, and unpauses.
    pub async fn resume(&self) -> Result<TimelineView, ArenaError> {
        self.with_timeline(|runtime, timeline| timeline.resume(runtime))
            .await?;
        self.set_paused(Some(false));
        self.mark_active_for_ticks();
        self.notify();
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
        let had_input = input.is_some();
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
        if had_input && outcome.is_ok() {
            self.notify();
        }
        Ok(HandAnswer { outcome, view })
    }

    /// Reads the music table and the models' timing again (`assets/battle/audio/music.json`, the
    /// models' manifest): the battle that starts now plays them as they are saved.
    async fn reread_assets(&self) {
        let assets_root = self.assets_root.clone();
        let Ok((table, timing)) = tokio::task::spawn_blocking(move || {
            (read_table(&assets_root), ModelTiming::read(&assets_root))
        })
        .await
        else {
            return;
        };
        let now_ms = u64::try_from(self.music_clock.elapsed().as_millis()).unwrap_or(u64::MAX);
        *self
            .music
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            music_of(&self.level, &self.scene, table, now_ms);
        *self
            .model_timing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = timing_of(&self.level, timing);
        record(format!("BATTLE assets reread level={}", self.level));
    }

    /// Square (`col`, `row`) of the battle on `floor` as the rules answer it
    /// (`rules.query("inspect")`: distance and cover from the active combatant).
    pub async fn inspect(
        &self,
        floor: &FloorGrid,
        col: u16,
        row: u16,
    ) -> Result<InspectView, ArenaError> {
        let runtime = Arc::clone(&self.runtime);
        let answer = tokio::task::spawn_blocking(move || {
            runtime.query("inspect", serde_json::json!({ "col": col, "row": row }))
        })
        .await
        .map_err(|_| ArenaError::Interrupted)?
        .map_err(ArenaError::Runtime)?;
        Ok(crate::view::inspected(&answer, floor, col, row))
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

    /// Holds the paced ticks for the dice moments of the rolls in `snapshot`, returning the held
    /// duration in milliseconds (`0` when no new dice hold started).
    async fn hold_for_dice_with(&self, snapshot: Arc<BattleSnapshot>) -> u32 {
        let dice = Arc::clone(&self.dice);
        let Ok(rolls) = tokio::task::spawn_blocking(move || {
            dice.rolls(&snapshot.feed, &|id: &str| id.to_owned(), &|_: &str| None)
        })
        .await
        else {
            return 0;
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
            ms
        } else {
            0
        }
    }

    /// Whether the paced ticks wait for the modelled figures' walks and actions now; logs when
    /// the wait ends.
    fn holds_moves(&self) -> bool {
        let poll = self.move_hold_now().poll(Instant::now());
        if poll == DicePoll::Resumed {
            record(format!("BATTLE move hold resumed level={}", self.level));
        }
        poll == DicePoll::Held
    }

    fn clear_move_hold(&self) {
        self.move_hold_now().clear();
    }

    fn move_hold_now(&self) -> std::sync::MutexGuard<'_, MoveHold> {
        self.move_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Holds the paced ticks for the walks and actions of the modelled figures in the events the
    /// tick just played (`crate::models::MoveHold`), skipping redundant stationary (`squares == 0`)
    /// holds when `dice_hold_ms > 0` already holds for the attack roll.
    fn hold_for_moves_with(&self, snapshot: &BattleSnapshot, dice_hold_ms: u32) {
        let Some(timing) = self
            .model_timing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        else {
            return;
        };
        let context = TimingContext {
            level: &self.level,
            visuals: &self.visuals,
            custom_models: self.custom_models.as_deref(),
        };
        let held = self.move_hold_now().note_with_context(
            &timing,
            snapshot,
            Some(&context),
            dice_hold_ms,
            Instant::now(),
        );
        if let Some(acting) = held {
            record(format!(
                "BATTLE move hold level={} who={} squares={} ms={}",
                self.level, acting.who, acting.squares, acting.ms
            ));
        }
    }

    /// Whether the paced ticks wait for the DM's line now (being written and voiced, or
    /// playing); logs when the wait ends.
    fn holds_narration(&self) -> bool {
        let now = Instant::now();
        let poll = self.narration_now().poll(now);
        if poll == DicePoll::Resumed {
            record(format!(
                "BATTLE narration hold resumed level={}",
                self.level
            ));
        }
        // The page shows a line once the dice before it land, so its caption may end as late as
        // the dice hold plus its time left: the ticks wait for that too.
        let line = self.narration();
        let dice_until = self
            .dice_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .until();
        let mut caption = self
            .caption_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(line) = line {
            let left_ms = u64::from(line.caption_ms).saturating_sub(line.age_ms);
            if caption.note(line.number, left_ms, dice_until, now) {
                let after_dice_ms =
                    dice_until.map_or(0, |until| until.saturating_duration_since(now).as_millis());
                record(format!(
                    concat!(
                        "BATTLE narration caption hold level={} line={} ",
                        "after_dice_ms={} caption_ms={}"
                    ),
                    self.level, line.number, after_dice_ms, left_ms
                ));
            }
        }
        let caption_poll = caption.poll(now);
        if caption_poll == DicePoll::Resumed {
            record(format!(
                "BATTLE narration caption hold resumed level={}",
                self.level
            ));
        }
        poll == DicePoll::Held || caption_poll == DicePoll::Held
    }

    fn narration_now(&self) -> std::sync::MutexGuard<'_, NarrationState> {
        self.narration
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The DM's line playing now, for the page.
    pub fn narration(&self) -> Option<NarrationView> {
        self.narration_now().view(Instant::now())
    }

    /// Asks for the DM's line about the events the tick just played, when they hold a key moment
    /// and the battle plays live: the ticks wait while it is written and voiced in its own task,
    /// at most the narration's deadline, then for the line itself (`crate::narration`).
    fn narrate_with(&self, snapshot: &BattleSnapshot, live: bool) {
        if !live || !self.toggles.is_enabled("narration_enabled") {
            return;
        }
        let Some(narrator) = narration::installed() else {
            return;
        };
        let asked = self.narration_now().ask(
            snapshot,
            narrator.most_lines(),
            narrator.deadline(),
            Instant::now(),
        );
        let (number, ask) = match asked {
            None => return,
            Some(Err(moment)) => {
                let mut fields = serde_json::Map::new();
                fields.insert("level".to_owned(), serde_json::json!(self.level));
                fields.insert("moment".to_owned(), serde_json::json!(moment.key()));
                fields.insert("cause".to_owned(), serde_json::json!("limit"));
                fields.insert(
                    "most_lines".to_owned(),
                    serde_json::json!(narrator.most_lines()),
                );
                self.log_sink.record_event(
                    "narration",
                    "warn",
                    "narration_skipped",
                    format!("narration skipped on {} (limit)", self.level),
                    fields,
                );
                return;
            }
            Some(Ok(asked)) => asked,
        };
        let mut fields = serde_json::Map::new();
        fields.insert("level".to_owned(), serde_json::json!(self.level));
        fields.insert("line".to_owned(), serde_json::json!(number));
        fields.insert("moment".to_owned(), serde_json::json!(ask.moment.key()));
        fields.insert("text_id".to_owned(), serde_json::json!(ask.text_id()));
        fields.insert("seq".to_owned(), serde_json::json!(ask.seq));
        self.log_sink.record_event(
            "narration",
            "info",
            "narration_asked",
            format!("narration asked line={number} moment={}", ask.moment.key()),
            fields,
        );
        tokio::spawn(voice_line(
            narrator,
            ask,
            number,
            self.level.clone(),
            Arc::clone(&self.narration),
            Arc::clone(&self.timeline),
            Arc::clone(&self.state_version),
            Arc::clone(&self.log_sink),
        ));
    }

    /// Whether the paced ticks wait for the opening now.
    pub fn holds_opening(&self) -> bool {
        self.opening_clock().holds(&self.level, Instant::now())
    }

    fn opening_poll(&self) -> DicePoll {
        self.opening_clock().poll(&self.level, Instant::now())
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
        self.notify();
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

    /// Same as [`Self::dice_rolls`], sharing an `Arc<BattleSnapshot>` to avoid cloning `feed`.
    pub(crate) async fn dice_rolls_shared(
        &self,
        snapshot: Arc<BattleSnapshot>,
        view: &BattleView,
    ) -> Vec<RollView> {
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
            dice.rolls(&snapshot.feed, &name_of, &maximum_of)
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
    ///
    /// Only notifies watchers when battle state, tick error, composed music, or opening hold
    /// actually changed (`ALPHA-161`).
    async fn advance(&self, opening_resumed: bool) {
        let (level, opening) = (self.level.clone(), Arc::clone(&self.opening));
        let outcome = self
            .with_timeline(move |runtime, timeline| {
                let poll = opening
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .poll(&level, Instant::now());
                if poll == DicePoll::Held {
                    return Ok((Advance::default(), timeline.is_live(), false));
                }
                let advance = timeline.advance(runtime)?;
                Ok((advance, timeline.is_live(), poll == DicePoll::Resumed))
            })
            .await;
        let (outcome, is_live, changed, diverged, ended, inner_opening_resumed) = match outcome {
            Ok((
                Advance {
                    diverged: true,
                    changed,
                    ended,
                    ..
                },
                live,
                resumed,
            )) => {
                self.set_paused(Some(true));
                (Ok(()), live, changed, true, ended, resumed)
            }
            Ok((
                Advance {
                    error: Some(message),
                    changed,
                    ended,
                    ..
                },
                live,
                resumed,
            )) => (
                Err(ArenaError::Runtime(BattleError::Script { message })),
                live,
                changed,
                false,
                ended,
                resumed,
            ),
            Ok((
                Advance {
                    error: None,
                    changed,
                    ended,
                    ..
                },
                live,
                resumed,
            )) => (Ok(()), live, changed, false, ended, resumed),
            Err(error) => (Err(error), false, false, false, false, false),
        };
        if is_live && ended {
            self.ended.store(true, Ordering::Release);
        }
        let tick_error_changed = self.note_tick(outcome);
        let composed_count = compose::installed().map_or(0, |composer| composer.composed().len());
        let composed_changed = self
            .last_composed_count
            .swap(composed_count, Ordering::Relaxed)
            != composed_count;
        if !changed
            && !diverged
            && !tick_error_changed
            && !composed_changed
            && !opening_resumed
            && !inner_opening_resumed
        {
            return;
        }
        let runtime = Arc::clone(&self.runtime);
        let post_tick = tokio::task::spawn_blocking(move || {
            let hand = HandState::read(&runtime);
            let snapshot = runtime.snapshot().map(Arc::new);
            (hand, snapshot)
        })
        .await;
        if let Ok((hand, snapshot)) = post_tick {
            // A hand that cannot be read now is read again after the next tick; its offer is
            // logged then.
            if let Ok(state) = hand {
                self.hand_offers.note(&self.level, &state);
            }
            if let Ok(snapshot) = snapshot {
                let dice_hold_ms = self.hold_for_dice_with(Arc::clone(&snapshot)).await;
                self.hold_for_moves_with(&snapshot, dice_hold_ms);
                self.narrate_with(&snapshot, is_live);
                // The music hears every tick, whether or not a page is watching.
                let has_music = self
                    .music
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .is_some();
                if has_music {
                    self.music(&snapshot);
                }
            }
        }
        self.notify();
    }

    /// Logs a tick's outcome when it differs from the last one logged; returns whether it changed.
    fn note_tick(&self, outcome: Result<(), ArenaError>) -> bool {
        let error = outcome.err().map(|error| error.to_string());
        let mut last = self
            .last_tick_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *last == error {
            return false;
        }
        match &error {
            Some(error) => record(format!(
                "BATTLE tick_failed level={} error={error:?}",
                self.level
            )),
            None => record(format!("BATTLE tick_recovered level={}", self.level)),
        }
        *last = error;
        true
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

/// Writes and voices line `number` about `ask`, then plays it (`NarrationState::voiced`) and
/// records it in the replay at the step it narrates, or skips it with a log line.
#[expect(
    clippy::too_many_arguments,
    reason = "spawned narration worker taking shared arena handles"
)]
async fn voice_line(
    narrator: Arc<Narration>,
    ask: Ask,
    number: u64,
    level: String,
    state: Arc<Mutex<NarrationState>>,
    timeline: Arc<Mutex<Timeline>>,
    state_version: Arc<tokio::sync::watch::Sender<u64>>,
    log_sink: Arc<LogSink>,
) {
    let text_id = ask.text_id();
    let voiced = match narrator.voice_line_for_level(&level, &ask).await {
        Ok(voiced) => voiced,
        Err(skip) => {
            let mut fields = serde_json::Map::new();
            fields.insert("level".to_owned(), serde_json::json!(level));
            fields.insert("line".to_owned(), serde_json::json!(number));
            fields.insert("moment".to_owned(), serde_json::json!(ask.moment.key()));
            fields.insert("text_id".to_owned(), serde_json::json!(text_id));
            fields.insert("cause".to_owned(), serde_json::json!(skip.key()));
            fields.insert("why".to_owned(), serde_json::json!(skip.to_string()));
            log_sink.record(
                "narration",
                "warn",
                "narration_skipped",
                format!("narration skipped line={number} cause={}", skip.key()),
                fields,
            );
            state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .skipped(number);
            return;
        }
    };
    let line = NarratedLine {
        number,
        moment: ask.moment,
        seq: ask.seq,
        text: voiced.text.clone(),
        voice: narrator.voice_name().to_owned(),
        clip: voiced.clip.clone(),
        duration_ms: voiced.duration_ms,
    };
    let playing = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .voiced(line.clone(), Instant::now());
    if !playing {
        let mut fields = serde_json::Map::new();
        fields.insert("level".to_owned(), serde_json::json!(level));
        fields.insert("line".to_owned(), serde_json::json!(number));
        fields.insert("moment".to_owned(), serde_json::json!(ask.moment.key()));
        fields.insert("text_id".to_owned(), serde_json::json!(text_id));
        fields.insert("cause".to_owned(), serde_json::json!("stale"));
        log_sink.record(
            "narration",
            "warn",
            "narration_skipped",
            format!("narration skipped line={number} cause=stale"),
            fields,
        );
        return;
    }
    state_version.send_modify(|version| {
        *version = version.wrapping_add(1);
    });
    let recorded = tokio::task::spawn_blocking(move || {
        timeline
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .record_narration(line)
    })
    .await
    .unwrap_or(false);
    let mut fields = serde_json::Map::new();
    fields.insert("level".to_owned(), serde_json::json!(level));
    fields.insert("line".to_owned(), serde_json::json!(number));
    fields.insert("moment".to_owned(), serde_json::json!(ask.moment.key()));
    fields.insert("text_id".to_owned(), serde_json::json!(text_id));
    fields.insert("text_ms".to_owned(), serde_json::json!(voiced.text_ms));
    fields.insert("voice_ms".to_owned(), serde_json::json!(voiced.voice_ms));
    fields.insert(
        "duration_ms".to_owned(),
        serde_json::json!(voiced.duration_ms),
    );
    fields.insert(
        "characters".to_owned(),
        serde_json::json!(voiced.characters),
    );
    fields.insert("voice".to_owned(), serde_json::json!(narrator.voice_name()));
    fields.insert("clip".to_owned(), serde_json::json!(voiced.clip));
    fields.insert("recorded".to_owned(), serde_json::json!(recorded));
    log_sink.record("narration", "info", "narration_cue", voiced.text, fields);
}

/// One tick every `tick` while the arena lives and is not paused.
/// The models' timing as read for `level`, logged when it cannot be read.
fn timing_of(level: &str, timing: Result<ModelTiming, String>) -> Option<Arc<ModelTiming>> {
    timing
        .inspect_err(|error| {
            record(format!(
                "BATTLE move hold timing_unreadable level={level} error={error}"
            ));
        })
        .ok()
        .map(Arc::new)
}

/// The music of `level`'s battle in `scene` from `table`, starting at `now_ms` of the arena's
/// music clock; the composer is asked for the new music it wishes for.
fn music_of(
    level: &str,
    scene: &str,
    table: Option<MusicTable>,
    now_ms: u64,
) -> Option<BattleMusic> {
    let music = table.and_then(|table| BattleMusic::new(level, scene, table, now_ms).ok());
    if let (Some(composer), Some((profile, prompt, length_ms))) = (
        compose::installed(),
        music.as_ref().and_then(BattleMusic::compose_wish),
    ) {
        composer.request(level, &profile, &prompt, length_ms);
    }
    music
}

async fn paced_ticks(arena: Weak<Arena>, tick: Duration) {
    let mut pace = tokio::time::interval(tick);
    pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        if let Some(strong) = arena.upgrade() {
            if strong.is_ended() {
                let wake = strong.wake_ticks();
                drop(strong);
                wake.notified().await;
                pace.reset();
                continue;
            }
            drop(strong);
        } else {
            return;
        }
        pace.tick().await;
        let Some(arena) = arena.upgrade() else {
            return;
        };
        if arena.is_ended() {
            continue;
        }
        // Every hold is polled every tick, so each logs its own end.
        let (dice, moves, narration) = (
            arena.holds_dice(),
            arena.holds_moves(),
            arena.holds_narration(),
        );
        if arena.paused() {
            continue;
        }
        let opening_poll = arena.opening_poll();
        if opening_poll == DicePoll::Held || dice || moves || narration {
            if opening_poll == DicePoll::Resumed {
                arena.notify();
            }
            continue;
        }
        arena.advance(opening_poll == DicePoll::Resumed).await;
    }
}
