//! Arena construction, initial hero-claim application, asset reloading, and music/timing setup.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use df_battle_script::{BattleConfig, BattleError, BattleRuntime};

use crate::dice::{CaptionHold, DiceHold, DiceThrows};
use crate::feed::SliceFailures;
use crate::hand::OfferClock;
use crate::intro::OpeningClock;
use crate::mcp::{LogSink, ToggleRegistry};
use crate::models::{ModelTiming, MoveHold};
use crate::narration::NarrationState;
use crate::replay::{Recording, ReplayError, ReplaySource, Timeline, log_loaded};
use crate::tempo::table::MusicTable;
use crate::tempo::{BattleMusic, compose, read_table};

use super::pacing::paced_ticks;
use super::{Arena, ArenaError, LaunchInit, NEXT_ARENA_ID, record};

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

    /// Reads the music table and the models' timing again (`assets/battle/audio/music.json`, the
    /// models' manifest): the battle that starts now plays them as they are saved.
    pub(super) async fn reread_assets(&self) {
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
