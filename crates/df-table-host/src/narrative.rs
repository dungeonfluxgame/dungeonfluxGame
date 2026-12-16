//! Single shared Narrative Engine director (`NarrativeDirector`) for `df-table-host`.
//!
//! Coordinates story plotting (`crate::persona::story::plot_from_setup`), Session Zero + Lines &
//! Veils guardrails from the Game Launcher / Session Setup, opening-scene realization on `/tv`,
//! party persona binding + opening Act asks on `/play`, and typed musical impulses to
//! `crate::tempo::TempoDirector`.

pub mod engine_v2;
#[cfg(test)]
mod engine_v2_tests;
pub(crate) mod lua_runtime;
#[cfg(test)]
mod lua_runtime_tests;
pub(crate) mod prewarm;
#[cfg(test)]
mod prewarm_tests;
mod scene_plate;
mod story_spine;
#[cfg(test)]
mod story_spine_tests;
pub(crate) mod storybook_stage;
#[cfg(test)]
mod storybook_stage_tests;
mod turn_loop;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use serde::Deserialize;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use df_campaign::table_link::descriptor::ProviderCapability;
use df_playground::controls::ControlsChange;
use df_playground::fixture::PlateKind;
use df_playground::limits::MAXIMUM_STORYBOARD_INSETS;
use df_playground::overlay::{Edit, Glyph, Progress, StoryMark};
use df_playground::scene::{
    ImageSlot, SceneChange, StoryboardBoard, StoryboardInset, VisualDisplayMode,
};
use df_playground::seat::wire::{AskKind, StoryDraft, SuggestedLine};

use self::scene_plate::{
    BackgroundPlateOptions, BackgroundPlatePromptInput, CameraShot, PAINTING_SCENE_TITLE,
    PlateRenderSpec, RoomPlatePromptInput, background_plate_cache_key,
    build_composition_background_prompt_with_direction, build_opening_plate_prompt_with_clock,
    resolve_lua_scene_plate_direction,
    build_room_plate_prompt_with_context, collect_seated_hero_visuals, lighting_band_from_clock,
    resolve_cast_sheet_tags, spawn_scene_plate_render, spawn_scene_plate_render_for_strategy,
};
pub use self::scene_plate::{
    SCENE_VISUAL_STRATEGY_VARIABLE, SceneVisualStrategy, scene_visual_strategy_from_env,
    scene_visual_strategy_from_str,
};
pub(crate) use self::story_spine::{
    clear_story_spine, generate_location_town_dossier, set_world_updating_badge,
};
use self::story_spine::{
    SPINE_TURN_WAIT_CAP, STORYTELLER_MODEL_VARIABLE, StorySpineState, bootstrap_campaign_spine,
    bootstrap_retroactive_spine, load_story_spine, save_story_spine,
};
use self::turn_loop::{DmSessionHandle, DmSessionSeed, spawn_dm_loop};
use crate::persona::story::{Story, StoryRequest, StoryScene};
use crate::seat::adventure::AdventureMode;
use crate::seat::book::Book;
use crate::seat::live_state::WitnessedBeat;
use crate::seat::talk::Asking;
use crate::state::AppState;
use crate::tempo::request::ImpulseRequest;
use crate::tempo::{TempoDirector, TempoSignal};
use crate::world::atlas::{
    EdgeKind, EdgeState, MAXIMUM_ATLAS_ID_LEN, PlaceKind, PlaceScale, SeedLink, SeedPlace,
    WorldAtlas, is_valid_atlas_id,
};

/// Live status of the background narrative plotter.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum NarrativePlotStatus {
    #[default]
    Idle,
    Plotting,
    Ready {
        title: String,
        hook: String,
        scenes: usize,
        characters: usize,
    },
    Failed {
        reason: String,
    },
}

/// The picture every story opens on before its first plate is up, by its media library name. It
/// shows nobody, and stands in for a place whose plate cannot be made
/// (`persona::story_present`).
pub(crate) const OPENING_BACKDROP: &str = "tv-lobby-hall.png";
/// Default model for narrative story plotting and intro generation.
pub const NARRATIVE_PLOT_MODEL: &str = "gpt-6-luna";
/// Story stinger clip played on `/tv` when transitioning from the lobby into the story.
pub const STORY_STINGER_MEDIA: &str = "sting-reveal.mp3";
/// Default volume percent for the opening story stinger.
const STORY_STINGER_VOLUME: u8 = 85;
/// Breathing room between the opening reveal stinger and the Storyteller's first spoken line
/// (`ALPHA-131`).
pub(crate) const OPENING_STINGER_LEAD_DELAY: std::time::Duration =
    std::time::Duration::from_millis(1_800);

/// Plays the opening Storyteller TTS clip after [`OPENING_STINGER_LEAD_DELAY`] when the reveal
/// stinger played, so the stinger blooms cleanly before narration starts (`ALPHA-131`). When no
/// stinger played, the clip was already emitted inline and narration clearing is scheduled at once.
fn queue_opening_voice_after_stinger(
    app: &Arc<AppState>,
    clip_name: Option<String>,
    clip_bytes: Option<u64>,
    narration: &str,
    stinger_played: bool,
) {
    let rest = crate::persona::routes::rest_of_narration(narration);
    if !stinger_played {
        app.schedule_dm_narration_clear_with_bytes(clip_name, clip_bytes, rest);
        return;
    }
    let Some(clip) = clip_name else {
        app.schedule_dm_narration_clear_with_bytes(None, None, rest);
        return;
    };
    let delayed_app = Arc::clone(app);
    tokio::spawn(async move {
        tokio::time::sleep(OPENING_STINGER_LEAD_DELAY).await;
        let _ = crate::playground::apply_scene_changes(
            &delayed_app,
            vec![crate::speech::sound_change(&clip)],
        )
        .await;
        delayed_app.schedule_dm_narration_clear_with_bytes(Some(clip), clip_bytes, rest);
    });
}

/// The id rule every plotted story's direction ends with: the storyteller invents the NPC ids.
pub(crate) const NPC_ID_RULE: &str = "Create new plain snake_case NPC ids; never include the \
     player hero id in the story's characters list.";

/// Session Zero and safety guardrails (mirrored from the Game Launcher's `LauncherSettings`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionZeroConstraints {
    /// 0 (none) to 3 (lots).
    pub humour: u8,
    /// e.g. `"Implied"` or `"Plain"`.
    pub violence: String,
    /// Guided prompts for newer players on their first turns.
    pub novice_help: bool,
    /// Content the story must never include.
    pub lines: Vec<String>,
    /// Content that may happen only off-screen.
    pub veils: Vec<String>,
}

/// Typed session-setup inputs handed to [`NarrativeDirector::build_premise`].
#[derive(Debug, Clone, Copy)]
pub struct StoryBrief<'a> {
    pub setting: &'a str,
    pub tone: &'a str,
    pub story_focus: &'a str,
    pub narration_style: &'a str,
    pub narrative_freedom: u8,
    pub exploration_depth: u8,
    pub story_direction: &'a str,
}

/// Adventure soundtrack music table filename in the playground assets directory (`ALPHA-037`).
pub const ADVENTURE_MUSIC_TABLE_FILE: &str = "adventure.music.json";
/// Optional environment variable overriding the adventure music table file path at runtime.
pub const ADVENTURE_MUSIC_TABLE_ENV: &str = "DF_ADVENTURE_MUSIC_TABLE";
/// Optional environment variable toggling background `adventure.music.json` track preparation
/// (default `true`; `"false"` or `"0"` skips auto-prepare in offline/headless runs; `ALPHA-052`).
pub const ADVENTURE_MUSIC_PREPARE_ENV: &str = "DF_ADVENTURE_MUSIC_PREPARE";
/// Container fallback path for the adventure music table when `/var/lib/.../playground` lacks one.
const DOCKER_ADVENTURE_MUSIC_TABLE_PATH: &str =
    "/opt/dungeonflux/assets/playground/adventure.music.json";
/// Embedded default adventure music table compiled into the binary as a last-resort fallback.
const EMBEDDED_ADVENTURE_MUSIC_TABLE: &str =
    include_str!("../../../assets/playground/adventure.music.json");

/// Closed musical mood vocabulary returned by the Storyteller on each gameplay turn (`ALPHA-037`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MusicMood {
    Calm,
    Exploration,
    Mystery,
    Tension,
    Danger,
    CombatStart,
    Victory,
}

impl MusicMood {
    pub const ALL: [Self; 7] = [
        Self::Calm,
        Self::Exploration,
        Self::Mystery,
        Self::Tension,
        Self::Danger,
        Self::CombatStart,
        Self::Victory,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Calm => "calm",
            Self::Exploration => "exploration",
            Self::Mystery => "mystery",
            Self::Tension => "tension",
            Self::Danger => "danger",
            Self::CombatStart => "combat_start",
            Self::Victory => "victory",
        }
    }
}

/// Typed musical impulses emitted by the narrative engine into [`crate::tempo::TempoDirector`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NarrativeSignal {
    OpeningScene,
    SceneAdvance,
    Mood(MusicMood),
}

impl NarrativeSignal {
    pub const fn kind(self) -> &'static str {
        match self {
            Self::OpeningScene | Self::SceneAdvance => "scene_change",
            Self::Mood(mood) => mood.key(),
        }
    }
}

impl TempoSignal for NarrativeSignal {
    fn into_impulse(self) -> ImpulseRequest {
        let note = match self {
            Self::OpeningScene => "narrative:opening_scene",
            Self::SceneAdvance => "narrative:scene_advance",
            Self::Mood(MusicMood::Calm) => "narrative:mood_calm",
            Self::Mood(MusicMood::Exploration) => "narrative:mood_exploration",
            Self::Mood(MusicMood::Mystery) => "narrative:mood_mystery",
            Self::Mood(MusicMood::Tension) => "narrative:mood_tension",
            Self::Mood(MusicMood::Danger) => "narrative:mood_danger",
            Self::Mood(MusicMood::CombatStart) => "narrative:mood_combat_start",
            Self::Mood(MusicMood::Victory) => "narrative:mood_victory",
        };
        ImpulseRequest {
            kind: self.kind().to_owned(),
            intensity: None,
            note: Some(note.to_owned()),
        }
    }
}

/// Parses `DF_ADVENTURE_MUSIC_PREPARE` (default `true`; `"false"` or `"0"` disables auto-prepare).
pub(crate) fn parse_adventure_music_prepare(raw: Option<&str>) -> bool {
    scene_plate::parse_bool_env(raw, true)
}

fn adventure_music_prepare_enabled() -> bool {
    parse_adventure_music_prepare(crate::environment::text(ADVENTURE_MUSIC_PREPARE_ENV).as_deref())
}

/// Loads `adventure.music.json` into `tempo` (trying `DF_ADVENTURE_MUSIC_TABLE` first when set,
/// then the playground assets dir, then the Docker `/opt/dungeonflux/assets/playground` path, then
/// the embedded repo default), resets the tempo run to play its base profile, enables TV music
/// playback when creation is not paused, and spawns bounded background track preparation when
/// `DF_ADVENTURE_MUSIC_PREPARE` is enabled and music is configured or cached (`ALPHA-052`).
pub(crate) async fn load_adventure_music_table(app: &Arc<AppState>, tempo: &Arc<TempoDirector>) {
    let _ = load_adventure_music_table_with_restore(app, tempo, false).await;
}

/// Loads `adventure.music.json` into `tempo` and, when `restore_persisted` is `true`, attempts to
/// reload `<players_dir>/tempo-state.json` first (`ALPHA-142`). Returns `true` if persisted tempo
/// state was restored (so callers preserve the restored tension/profile instead of resetting to
/// `OpeningScene`).
async fn load_adventure_music_table_with_restore(
    app: &Arc<AppState>,
    tempo: &Arc<TempoDirector>,
    restore_persisted: bool,
) -> bool {
    let assets_path = app
        .playground()
        .files()
        .assets()
        .join(ADVENTURE_MUSIC_TABLE_FILE);
    let docker_path = Path::new(DOCKER_ADVENTURE_MUSIC_TABLE_PATH);
    let env_override = crate::environment::path(ADVENTURE_MUSIC_TABLE_ENV);
    let (source, bytes): (&'static str, Vec<u8>) = if let Some(ref override_path) = env_override {
        match tokio::fs::read(override_path).await {
            Ok(bytes) => ("env", bytes),
            Err(error) => {
                app.record_line_and_echo(format!(
                    "NARRATIVE tempo_warning action=read_env_table env={ADVENTURE_MUSIC_TABLE_ENV} \
                     error={}",
                    error.kind()
                ));
                read_default_adventure_table(&assets_path, docker_path).await
            }
        }
    } else {
        read_default_adventure_table(&assets_path, docker_path).await
    };
    if let Err(error) = tempo.load_table(&bytes) {
        app.record_line_and_echo(format!(
            "NARRATIVE tempo_warning action=load_table source={source} error={}",
            error.key()
        ));
        return false;
    }
    let restored = if restore_persisted {
        match tempo.restore_persisted().await {
            Ok(restored) => restored,
            Err(error) => {
                app.record_line_and_echo(format!(
                    "NARRATIVE tempo_warning action=restore source={source} error={}",
                    error.key()
                ));
                false
            }
        }
    } else {
        false
    };
    if !restored && let Err(error) = tempo.reset().await {
        app.record_line_and_echo(format!(
            "NARRATIVE tempo_warning action=reset source={source} error={}",
            error.key()
        ));
        return false;
    }
    if !tempo.creation_paused() {
        let _ = app
            .playground()
            .change_all(vec![ControlsChange::Music(true)], &[], 0, |_| {});
    }
    app.record_line(format!(
        "NARRATIVE tempo_loaded table={ADVENTURE_MUSIC_TABLE_FILE} source={source} \
         restored={restored}"
    ));
    maybe_spawn_adventure_music_prepare(app, tempo, bytes, restored);
    restored
}

fn maybe_spawn_adventure_music_prepare(
    app: &Arc<AppState>,
    tempo: &Arc<TempoDirector>,
    table_bytes: Vec<u8>,
    restored: bool,
) {
    if !adventure_music_prepare_enabled() {
        app.record_line("NARRATIVE tempo_prepare_skipped reason=disabled".to_owned());
        return;
    }
    let music_configured = crate::credentials::key(ProviderCapability::Music).is_some();
    let has_cached_tracks = crate::tempo::table::MusicTable::from_json(&table_bytes)
        .ok()
        .is_some_and(|table| {
            table.profiles.iter().any(|profile| {
                crate::music::cache::has_cached(app, &profile.prompt, profile.length_seconds)
            })
        });
    if !music_configured && !has_cached_tracks {
        app.record_line("NARRATIVE tempo_prepare_skipped reason=not_configured".to_owned());
        return;
    }
    let mut guard = app.narrative().lock();
    if guard
        .music_prepare_task
        .as_ref()
        .is_some_and(|handle| !handle.is_finished())
    {
        app.record_line("NARRATIVE tempo_prepare_skipped reason=in_flight".to_owned());
        return;
    }
    let task_app = Arc::clone(app);
    let task_tempo = Arc::clone(tempo);
    let handle = tokio::spawn(async move {
        prepare_adventure_tracks(&task_app, &task_tempo, &table_bytes, restored).await;
    });
    guard.music_prepare_task = Some(handle);
}

#[cfg(feature = "dev-surfaces")]
async fn prepare_adventure_tracks(
    app: &Arc<AppState>,
    tempo: &Arc<TempoDirector>,
    _table_bytes: &[u8],
    restored: bool,
) {
    let paused = tempo.creation_paused();
    match tempo.prepare().await {
        Ok(report) => {
            let reason = if report.failed == 0 {
                "none"
            } else if paused {
                "paused"
            } else {
                "compose_failed"
            };
            app.record_line_and_echo(format!(
                "NARRATIVE tempo_prepared composed={} reused={} failed={} paused={paused} \
                 reason={reason}",
                report.composed, report.reused, report.failed
            ));
            if report.composed + report.reused > 0 {
                let _ =
                    app.playground()
                        .change_all(vec![ControlsChange::Music(true)], &[], 0, |_| {});
                if let Err(error) = tempo.tick().await {
                    app.record_line(format!(
                        "NARRATIVE tempo_warning action=tick error={}",
                        error.key()
                    ));
                }
                if !restored {
                    emit_tempo_signal(app, NarrativeSignal::OpeningScene).await;
                }
            }
        }
        Err(error) => {
            app.record_line_and_echo(format!(
                "NARRATIVE tempo_warning action=prepare paused={paused} error={}",
                error.key()
            ));
        }
    }
}

#[cfg(not(feature = "dev-surfaces"))]
async fn prepare_adventure_tracks(
    app: &Arc<AppState>,
    tempo: &Arc<TempoDirector>,
    table_bytes: &[u8],
    restored: bool,
) {
    let Ok(table) = crate::tempo::table::MusicTable::from_json(table_bytes) else {
        app.record_line_and_echo(
            "NARRATIVE tempo_warning action=prepare error=no_table".to_owned(),
        );
        return;
    };
    let music = crate::music::MusicService::from_environment();
    let paused = tempo.creation_paused();
    let ready = if paused {
        let names: Vec<String> = table
            .profiles
            .iter()
            .map(|profile| profile.track_name(&table.director))
            .collect();
        crate::music::routes::held_files(app, &names)
            .await
            .unwrap_or_else(|_| vec![None; names.len()])
    } else {
        Vec::new()
    };
    let mut composed = 0_usize;
    let mut reused = 0_usize;
    let mut failed = 0_usize;
    let mut first_reason: Option<&'static str> = None;
    for (index, profile) in table.profiles.iter().enumerate() {
        let request = profile.music_request(&table.director);
        if paused
            && ready.get(index).and_then(Option::as_ref).is_none()
            && !crate::music::cache::has_cached(app, &profile.prompt, profile.length_seconds)
        {
            first_reason.get_or_insert("paused");
            failed += 1;
            continue;
        }
        match music.ensure(app, &request).await {
            Ok(ensured) => match (ensured.source, ensured.compose_ms) {
                (crate::music::MusicSource::Composed, Some(_)) => composed += 1,
                _ => reused += 1,
            },
            Err(error) => {
                first_reason.get_or_insert(error.key());
                failed += 1;
            }
        }
    }
    let reason = first_reason.unwrap_or("none");
    app.record_line_and_echo(format!(
        "NARRATIVE tempo_prepared composed={composed} reused={reused} failed={failed} \
         paused={paused} reason={reason}"
    ));
    if composed + reused > 0 {
        let _ = app
            .playground()
            .change_all(vec![ControlsChange::Music(true)], &[], 0, |_| {});
        if !restored {
            emit_tempo_signal(app, NarrativeSignal::OpeningScene).await;
        }
    }
}

async fn read_default_adventure_table(
    assets_path: &Path,
    docker_path: &Path,
) -> (&'static str, Vec<u8>) {
    match tokio::fs::read(assets_path).await {
        Ok(bytes) => ("assets", bytes),
        Err(_) => match tokio::fs::read(docker_path).await {
            Ok(bytes) => ("opt", bytes),
            Err(_) => (
                "embedded",
                EMBEDDED_ADVENTURE_MUSIC_TABLE.as_bytes().to_vec(),
            ),
        },
    }
}

/// Builds the wire [`StoryboardBoard`] pushed to the shared TV: in [`VisualDisplayMode::FullFrame`]
/// the inset list is omitted so the TV renders zero storyboard chrome or inset images.
fn storyboard_board_for(mode: VisualDisplayMode, insets: &[StoryboardInset]) -> StoryboardBoard {
    StoryboardBoard {
        mode,
        insets: if mode.is_collage() {
            insets.to_vec()
        } else {
            Vec::new()
        },
    }
}

/// Pushes the session's current [`StoryboardBoard`] to the shared TV screen immediately.
pub(crate) async fn sync_storyboard_to_tv(app: &AppState) -> StoryboardBoard {
    let board = app.narrative().storyboard_board();
    let _ = crate::playground::apply_scene_changes(
        app,
        vec![SceneChange::Storyboard {
            board: board.clone(),
        }],
    )
    .await;
    board
}

/// Emits a typed [`NarrativeSignal`] to `app.tempo()`, logging a warning if the signal fails
/// instead of discarding the error silently (`ALPHA-037`).
pub(crate) async fn emit_tempo_signal(app: &AppState, signal: NarrativeSignal) {
    let Some(tempo) = app.tempo() else {
        return;
    };
    if let Err(error) = tempo.signal(signal).await {
        app.record_line_and_echo(format!(
            "NARRATIVE tempo_warning action=signal kind={} error={}",
            signal.kind(),
            error.key()
        ));
    }
}

/// Explicit lifecycle state machine for the real-time 6× world clock (`1h game = 10m real`).
/// Prevents the clock or town dossier generation from ever firing on the Start screen or Lobby.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum WorldClockPhase {
    /// Start screen, character creation, or Session Lobby — clock is frozen.
    #[default]
    Idle,
    /// Active roleplay phase — clock ticks at 1 in-game hour per 10 real-time minutes.
    Running { last_real_ms: u64 },
    /// Explicitly paused — resuming re-anchors `last_real_ms` so paused time never jumps.
    #[allow(dead_code)]
    Paused,
}

impl WorldClockPhase {
    #[must_use]
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running { .. } => "running",
            Self::Paused => "paused",
        }
    }

    #[must_use]
    pub(crate) const fn is_running(self) -> bool {
        matches!(self, Self::Running { .. })
    }
}

fn current_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[derive(Debug, Default)]
struct DirectorState {
    status: NarrativePlotStatus,
    draft: Option<StoryDraft>,
    constraints: SessionZeroConstraints,
    active_scene_index: usize,
    dm_session: Option<DmSessionHandle>,
    music_prepare_task: Option<JoinHandle<()>>,
    spine_bootstrap_task: Option<JoinHandle<()>>,
    spine_ready_rx: Option<watch::Receiver<bool>>,
    harvester_task: Option<JoinHandle<()>>,
    world_atlas: Option<crate::world::atlas::WorldAtlas>,
    story_spine: StorySpineState,
    /// Explicit state machine governing when the 6× real-time world clock may tick.
    world_clock_phase: WorldClockPhase,
    /// Guarded background ticker advancing the dilated world clock in real time while `Running`.
    world_clock_ticker_task: Option<JoinHandle<()>>,
    prewarm_scheduler: Option<Arc<prewarm::LocationPrewarmScheduler>>,
    lua_runtime: Option<Arc<lua_runtime::RoleplayLuaRuntime>>,
    v2: Option<engine_v2::NarrativeV2State>,
    due_world_cues: Vec<String>,
    visual_mode: VisualDisplayMode,
    storyboard_insets: Vec<StoryboardInset>,
    next_inset_id: u64,
}

/// Single shared Narrative Engine facade owned by [`AppState`].
#[derive(Debug, Default)]
pub struct NarrativeDirector {
    state: Mutex<DirectorState>,
}

impl NarrativeDirector {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, DirectorState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns a cloned snapshot of this session's canonical [`crate::world::atlas::WorldAtlas`],
    /// if initialized for active play.
    pub(crate) fn atlas_snapshot(&self) -> Option<crate::world::atlas::WorldAtlas> {
        self.lock().world_atlas.clone()
    }

    /// Replaces this session's canonical [`crate::world::atlas::WorldAtlas`].
    pub(crate) fn set_atlas(&self, atlas: crate::world::atlas::WorldAtlas) {
        self.lock().world_atlas = Some(atlas);
    }

    /// Runs `mutate` against this session's [`crate::world::atlas::WorldAtlas`], seeding the
    /// default Free Roam atlas if none has been installed yet.
    pub(crate) fn with_atlas_mut<R>(
        &self,
        mutate: impl FnOnce(&mut crate::world::atlas::WorldAtlas) -> R,
    ) -> R {
        let mut guard = self.lock();
        let atlas = guard
            .world_atlas
            .get_or_insert_with(crate::world::atlas::WorldAtlas::seed_free_roam);
        mutate(atlas)
    }

    /// Returns a cloned snapshot of this session's server-only [`StorySpineState`] (`ALPHA-156`).
    pub(crate) fn spine_snapshot(&self) -> StorySpineState {
        self.lock().story_spine.clone()
    }

    /// Replaces this session's server-only [`StorySpineState`] (`ALPHA-156`).
    /// Transitions the world clock state machine into `Running` (only called on live roleplay
    /// entry or resume). Re-anchors `last_real_ms` so Start/Lobby/Paused time never jumps forward.
    pub(crate) fn start_world_clock(&self) {
        let now_ms = current_epoch_ms();
        let mut inner = self.lock();
        if !inner.world_clock_phase.is_running() {
            inner.world_clock_phase = WorldClockPhase::Running {
                last_real_ms: now_ms,
            };
        }
    }

    /// Resets the world clock state machine to `Idle` (Start screen / Session Lobby).
    #[allow(dead_code, reason = "state machine lifecycle transition")]
    pub(crate) fn reset_world_clock(&self) {
        self.lock().world_clock_phase = WorldClockPhase::Idle;
    }

    /// Returns the current [`WorldClockPhase`] of the world clock state machine.
    #[must_use]
    pub(crate) fn world_clock_phase(&self) -> WorldClockPhase {
        self.lock().world_clock_phase
    }

    /// Advances `story_spine.world_clock` by real-time elapsed since the last tick at
    /// **1 in-game hour per 10 real-time minutes** (10,000 real ms = 1 in-game minute).
    /// Returns `(minutes_advanced, period_changed)`. Strictly no-ops unless [`WorldClockPhase::Running`].
    pub(crate) fn tick_world_clock_realtime(&self) -> (u32, bool) {
        const REAL_MS_PER_GAME_MINUTE: u64 = 10_000;
        let now_ms = current_epoch_ms();
        let mut inner = self.lock();
        let WorldClockPhase::Running { last_real_ms } = inner.world_clock_phase else {
            return (0, false);
        };
        let elapsed_ms = now_ms.saturating_sub(last_real_ms);
        let game_minutes = elapsed_ms / REAL_MS_PER_GAME_MINUTE;
        if game_minutes == 0 {
            return (0, false);
        }
        let clamped = u16::try_from(game_minutes).unwrap_or(u16::MAX);
        inner.world_clock_phase = WorldClockPhase::Running {
            last_real_ms: last_real_ms
                .saturating_add(game_minutes.saturating_mul(REAL_MS_PER_GAME_MINUTE)),
        };
        let period_changed = inner.story_spine.world_clock.advance(clamped, None);
        (u32::from(clamped), period_changed)
    }

    /// Spawns (once) the background real-time world-clock ticker (10s real = 1m game, 6× dilation).
    /// While [`WorldClockPhase::Running`], advances the clock automatically, refreshes the live TV
    /// clock badge, and notifies the Lua director whenever a time-of-day period boundary crosses.
    pub(crate) fn ensure_world_clock_ticker(&self, app: Arc<AppState>) {
        let mut inner = self.lock();
        if inner
            .world_clock_ticker_task
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
        {
            return;
        }
        let handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(10));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                if !app.narrative().world_clock_phase().is_running() {
                    continue;
                }
                let (advanced, period_changed) = app.narrative().tick_world_clock_realtime();
                if advanced > 0 {
                    let clock = app.narrative().spine_snapshot().world_clock;
                    story_spine::set_world_clock_badge(&app, Some(&clock));
                    app.record_line(format!(
                        "NARRATIVE world_clock_tick day={} time={} period={}",
                        clock.day.max(1),
                        clock.clock_display(),
                        clock.period.key(),
                    ));
                    if period_changed {
                        let minute_of_day =
                            u64::from(clock.hour % 24) * 60 + u64::from(clock.minute % 60);
                        app.record_line(format!(
                            "NARRATIVE world_clock_realtime_tick day={} time={} period={} advanced_mins={} period_changed=true",
                            clock.day.max(1),
                            clock.clock_display(),
                            clock.period.key(),
                            advanced,
                        ));
                        let _ = app.narrative().lua_runtime().run_director_hook(
                            Some(app.as_ref()),
                            df_roleplay_script::DirectorHookKind::ClockTick,
                            &df_roleplay_script::DirectorHookInput {
                                location_id: String::new(),
                                pov_id: String::new(),
                                turn_index: 0,
                                world_minute: minute_of_day,
                                payload: serde_json::json!({
                                    "day": clock.day.max(1),
                                    "clock": clock.clock_display(),
                                    "period": clock.period.key(),
                                    "weather": clock.weather,
                                }),
                            },
                        );
                    }
                }
            }
        });
        inner.world_clock_ticker_task = Some(handle);
    }

    pub(crate) fn set_story_spine(&self, spine: StorySpineState) {
        self.lock().story_spine = spine;
    }

    /// Runs `mutate` against this session's server-only [`StorySpineState`] (`ALPHA-156`).
    pub(crate) fn with_spine_mut<R>(&self, mutate: impl FnOnce(&mut StorySpineState) -> R) -> R {
        let mut guard = self.lock();
        mutate(&mut guard.story_spine)
    }

    /// Returns this session's [`prewarm::LocationPrewarmScheduler`], lazily loading
    /// `<players_dir>/prewarm/pov-cache.json` once per session.
    pub(crate) fn prewarm_scheduler(
        &self,
        app: &AppState,
    ) -> Arc<prewarm::LocationPrewarmScheduler> {
        let mut guard = self.lock();
        Arc::clone(guard.prewarm_scheduler.get_or_insert_with(|| {
            prewarm::LocationPrewarmScheduler::load_or_new(app.players_dir())
        }))
    }

    /// Returns this session's server-side [`lua_runtime::RoleplayLuaRuntime`], lazily
    /// initializing it from the environment once per session.
    pub(crate) fn lua_runtime(&self) -> Arc<lua_runtime::RoleplayLuaRuntime> {
        let mut guard = self.lock();
        let runtime = guard
            .lua_runtime
            .get_or_insert_with(|| Arc::new(lua_runtime::RoleplayLuaRuntime::from_environment()));
        Arc::clone(runtime)
    }

    /// Returns the active [`df_narrative::engine::NarrativeEngineConfig`] (loaded from env).
    pub(crate) fn v2_config(&self) -> df_narrative::engine::NarrativeEngineConfig {
        let guard = self.lock();
        guard
            .v2
            .as_ref()
            .map(|state| state.config.clone())
            .unwrap_or_else(df_narrative::engine::NarrativeEngineConfig::from_env)
    }

    /// Reads this session's unified [`engine_v2::NarrativeV2State`], lazily opening it from disk.
    pub(crate) fn with_v2_ref<R>(
        &self,
        app: &AppState,
        read: impl FnOnce(&engine_v2::NarrativeV2State) -> R,
    ) -> R {
        let mut guard = self.lock();
        let v2 = guard.v2.get_or_insert_with(|| {
            engine_v2::NarrativeV2State::load_or_new(app.seats().directory()).unwrap_or_else(|_| {
                engine_v2::NarrativeV2State::empty_in_dir(app.seats().directory())
            })
        });
        read(v2)
    }

    /// Mutates this session's unified [`engine_v2::NarrativeV2State`], lazily opening it from disk.
    pub(crate) fn with_v2_mut<R>(
        &self,
        app: &AppState,
        mutate: impl FnOnce(&mut engine_v2::NarrativeV2State) -> R,
    ) -> R {
        let mut guard = self.lock();
        let v2 = guard.v2.get_or_insert_with(|| {
            engine_v2::NarrativeV2State::load_or_new(app.seats().directory()).unwrap_or_else(|_| {
                engine_v2::NarrativeV2State::empty_in_dir(app.seats().directory())
            })
        });
        mutate(v2)
    }

    /// Resets in-memory and on-disk Narrative Engine v2 state when starting a new adventure.
    pub(crate) fn reset_v2(&self, app: &AppState) {
        let mut guard = self.lock();
        guard.v2 = None;
        guard.due_world_cues.clear();
        engine_v2::NarrativeV2State::clear_files(app.seats().directory());
    }

    /// Reloads Narrative Engine v2 state from disk (called on checkpoint restore / resume).
    pub(crate) fn reload_v2(&self, app: &AppState) {
        let loaded = engine_v2::NarrativeV2State::load_or_new(app.seats().directory()).ok();
        let mut guard = self.lock();
        guard.v2 = loaded;
        guard.due_world_cues.clear();
    }

    /// Writes tactical combat aftermath into both [`engine_v2::NarrativeV2State`] and the live
    /// [`crate::world::atlas::WorldAtlas`] under a single lock acquisition.
    pub(crate) fn apply_battle_aftermath(
        &self,
        app: &AppState,
        aftermath: &engine_v2::BattleAftermathInput,
    ) -> Result<Vec<df_knowledge::memory::FactId>, engine_v2::NarrativeV2Error> {
        let mut guard = self.lock();
        let DirectorState {
            world_atlas, v2, ..
        } = &mut *guard;
        let atlas = world_atlas.get_or_insert_with(crate::world::atlas::WorldAtlas::seed_free_roam);
        let state = v2.get_or_insert_with(|| {
            engine_v2::NarrativeV2State::load_or_new(app.seats().directory()).unwrap_or_else(|_| {
                engine_v2::NarrativeV2State::empty_in_dir(app.seats().directory())
            })
        });
        let created = engine_v2::apply_battle_aftermath(state, atlas, aftermath)?;
        state.save_all()?;
        Ok(created)
    }

    /// Tracks the bounded background Canon Harvester task so `stop_dm_session` aborts it cleanly.
    pub(crate) fn track_harvester(&self, handle: JoinHandle<()>) {
        let mut guard = self.lock();
        if let Some(earlier) = guard.harvester_task.replace(handle) {
            earlier.abort();
        }
    }

    /// Appends fired off-screen world cues (Grim Portents, schedule arrivals) for the next turn.
    pub(crate) fn push_due_world_cues(&self, cues: Vec<String>) {
        if cues.is_empty() {
            return;
        }
        let mut guard = self.lock();
        for cue in cues {
            if !cue.trim().is_empty() && !guard.due_world_cues.contains(&cue) {
                guard.due_world_cues.push(cue);
            }
        }
        if guard.due_world_cues.len() > 16 {
            let excess = guard.due_world_cues.len() - 16;
            guard.due_world_cues.drain(..excess);
        }
    }

    /// Drains queued off-screen world cues to inject into the next Pass-1 Director prompt.
    pub(crate) fn take_due_world_cues(&self) -> Vec<String> {
        let mut guard = self.lock();
        std::mem::take(&mut guard.due_world_cues)
    }

    /// Tracks a bounded background Campaign Spine bootstrap task so `stop_dm_session` aborts it
    /// cleanly and Turn 1 can wait up to [`SPINE_TURN_WAIT_CAP`] without blocking opening play.
    pub(super) fn track_spine_bootstrap(
        &self,
        handle: JoinHandle<()>,
        ready_rx: watch::Receiver<bool>,
    ) {
        let mut guard = self.lock();
        if let Some(earlier) = guard.spine_bootstrap_task.replace(handle) {
            earlier.abort();
        }
        guard.spine_ready_rx = Some(ready_rx);
    }

    /// Waits at most once per session (up to [`SPINE_TURN_WAIT_CAP`]) for an in-flight opening
    /// Campaign Spine bootstrap to finish, proceeding fail-open on timeout so subsequent turns
    /// never pay a repeated 6-second stall (R5 P1-1).
    pub(super) async fn wait_for_initial_spine(&self) {
        let maybe_rx = {
            let mut guard = self.lock();
            if guard.story_spine.spine.is_seeded() {
                guard.spine_ready_rx = None;
                None
            } else {
                guard.spine_ready_rx.take()
            }
        };
        let Some(mut rx) = maybe_rx else {
            return;
        };
        if *rx.borrow() {
            return;
        }
        let _ = tokio::time::timeout(SPINE_TURN_WAIT_CAP, rx.changed()).await;
    }

    /// Returns the active TV visual display mode (default [`VisualDisplayMode::FullFrame`]).
    pub fn visual_mode(&self) -> VisualDisplayMode {
        self.lock().visual_mode
    }

    /// Updates the TV visual display mode and returns the resulting [`StoryboardBoard`] to push
    /// to the shared screen. Keeps the current room's recent insets in memory so toggling back
    /// from `FullFrame` to a collage mode in the same room immediately restores them, while
    /// sending an empty inset list whenever `FullFrame` is active.
    pub fn set_visual_mode(&self, mode: VisualDisplayMode) -> StoryboardBoard {
        let mut guard = self.lock();
        guard.visual_mode = mode;
        storyboard_board_for(guard.visual_mode, &guard.storyboard_insets)
    }

    /// Returns the current room's raw persisted beat insets (independent of active mode).
    pub fn storyboard_insets_snapshot(&self) -> Vec<StoryboardInset> {
        self.lock().storyboard_insets.clone()
    }

    /// Returns the authoritative TV [`StoryboardBoard`] for the current mode and room insets.
    pub fn storyboard_board(&self) -> StoryboardBoard {
        let guard = self.lock();
        storyboard_board_for(guard.visual_mode, &guard.storyboard_insets)
    }

    /// Allocates the next monotonic beat inset id for this session.
    pub(crate) fn next_storyboard_inset_id(&self) -> u64 {
        let mut guard = self.lock();
        guard.next_inset_id = guard.next_inset_id.saturating_add(1);
        guard.next_inset_id
    }

    /// Appends a completed beat inset to the current room's bounded FIFO strip (max
    /// `MAXIMUM_STORYBOARD_INSETS`, deduplicating by media filename) and returns the updated TV
    /// [`StoryboardBoard`].
    pub(crate) fn push_storyboard_inset(&self, inset: StoryboardInset) -> StoryboardBoard {
        let mut guard = self.lock();
        guard
            .storyboard_insets
            .retain(|existing| existing.media != inset.media);
        if inset.id > guard.next_inset_id {
            guard.next_inset_id = inset.id;
        }
        guard.storyboard_insets.push(inset);
        while guard.storyboard_insets.len() > MAXIMUM_STORYBOARD_INSETS {
            guard.storyboard_insets.remove(0);
        }
        storyboard_board_for(guard.visual_mode, &guard.storyboard_insets)
    }

    /// Clears the current room's beat insets (called on location change or new adventure start)
    /// and returns the updated TV [`StoryboardBoard`].
    pub(crate) fn clear_storyboard_insets(&self) -> StoryboardBoard {
        let mut guard = self.lock();
        guard.storyboard_insets.clear();
        storyboard_board_for(guard.visual_mode, &guard.storyboard_insets)
    }

    /// Restores persisted `visual_mode` and surviving room beat insets from `live-state.json`.
    pub(crate) fn restore_storyboard(
        &self,
        mode: VisualDisplayMode,
        mut insets: Vec<StoryboardInset>,
    ) -> StoryboardBoard {
        if insets.len() > MAXIMUM_STORYBOARD_INSETS {
            let drain = insets.len() - MAXIMUM_STORYBOARD_INSETS;
            insets.drain(0..drain);
        }
        let max_id = insets.iter().map(|inset| inset.id).max().unwrap_or(0);
        let mut guard = self.lock();
        guard.visual_mode = mode;
        guard.storyboard_insets = insets;
        if max_id > guard.next_inset_id {
            guard.next_inset_id = max_id;
        }
        storyboard_board_for(guard.visual_mode, &guard.storyboard_insets)
    }

    /// Returns the active TV plate rendering banner label (`"Painting the scene..."` or
    /// `"Updating the scene..."`) while a live scene-plate render is in flight (`ALPHA-066`).
    pub(crate) fn active_plate_indicator(&self) -> Option<&'static str> {
        let guard = self.lock();
        let handle = guard.dm_session.as_ref()?;
        handle.plate_slot().active_indicator()
    }

    /// Current plotting status (`Idle`, `Plotting`, `Ready`, or `Failed`).
    pub fn status(&self) -> NarrativePlotStatus {
        self.lock().status.clone()
    }

    /// Preview draft of the most recently generated story, for the host's Review screen.
    pub fn draft(&self) -> Option<StoryDraft> {
        self.lock().draft.clone()
    }

    /// Sets the plot status, for a story kept without plotting (the host's predefined story) and
    /// for a free-roam adventure that has none.
    pub(crate) fn set_status(&self, status: NarrativePlotStatus) {
        let mut guard = self.lock();
        guard.status = status;
        if !matches!(guard.status, NarrativePlotStatus::Ready { .. }) {
            guard.draft = None;
        }
    }

    /// Updates Session Zero & Lines/Veils constraints from the Game Launcher or Session Setup.
    pub fn set_constraints(&self, constraints: SessionZeroConstraints) {
        self.lock().constraints = constraints;
    }

    /// Returns a copy of the active Session Zero constraints.
    pub fn constraints(&self) -> SessionZeroConstraints {
        self.lock().constraints.clone()
    }

    /// Builds the structured storyteller premise combining setup choices with Session Zero &
    /// Lines/Veils guardrails.
    pub fn build_premise(&self, brief: StoryBrief<'_>) -> String {
        let constraints = self.constraints();
        let mut parts = vec![format!(
            "Setting: {}. Tone: {}. Story focus: {}. Narration style: {}. \
             Narrative freedom: {}%, Exploration depth: {}%.",
            brief.setting,
            brief.tone,
            brief.story_focus,
            brief.narration_style,
            brief.narrative_freedom,
            brief.exploration_depth,
        )];
        let humour_words = match constraints.humour {
            0 => "Humour: none (play it straight).",
            1 => "Humour: a little (an occasional wry line).",
            2 => "Humour: some (light flavour, never undercutting stakes).",
            _ => "Humour: plenty of wit around the story.",
        };
        parts.push(humour_words.to_owned());
        if !constraints.violence.trim().is_empty() {
            parts.push(format!("Violence: {}.", constraints.violence.trim()));
        }
        if constraints.novice_help {
            parts.push("Keep opening choices clear and welcoming for new players.".to_owned());
        }
        if !constraints.lines.is_empty() {
            parts.push(format!(
                "Hard lines (NEVER include): {}.",
                constraints.lines.join("; ")
            ));
        }
        if !constraints.veils.is_empty() {
            parts.push(format!(
                "Veils (keep strictly off-screen): {}.",
                constraints.veils.join("; ")
            ));
        }
        let custom = brief.story_direction.trim();
        if custom.is_empty() {
            parts.push(
                "Begin an unforgettable opening chapter with a clear hook, an intriguing mystery \
                 or threat, and memorable locals the party can immediately engage."
                    .to_owned(),
            );
        } else {
            parts.push(format!(
                "Host story direction and required plot points (honor every plot point across the \
                 scenes, beats, and cast): {custom}"
            ));
        }
        parts.join(" ")
    }

    /// Starts plotting a new 3-scene arc in the background via `persona::story::plot_from_setup`
    /// using [`NARRATIVE_PLOT_MODEL`] (`gpt-6-luna`), from the host's lobby: it sets the status
    /// (`Plotting`, then `Ready` or `Failed`), keeps the plot, logs `NARRATIVE plot_ready` or
    /// `plot_failed` and puts the lobby up again; it never touches the TV's scene. The plot is
    /// kept under its own story lock, not `StoryRoutes`' shared one.
    pub fn plot_in_background(&self, app: &Arc<AppState>, premise: String, fallback_title: String) {
        let Some(text) = app.text() else {
            let reason = "no_text_runtime".to_owned();
            app.record_line(format!("NARRATIVE plot_failed reason={reason}"));
            self.lock().status = NarrativePlotStatus::Failed { reason };
            return;
        };
        {
            let mut guard = self.lock();
            guard.status = NarrativePlotStatus::Plotting;
            guard.draft = None;
        }
        let app_bg = Arc::clone(app);
        let prompt_for_draft = premise.clone();
        let plot_model = crate::environment::text(STORYTELLER_MODEL_VARIABLE)
            .map(|raw| raw.trim().to_owned())
            .filter(|raw| !raw.is_empty())
            .unwrap_or_else(|| NARRATIVE_PLOT_MODEL.to_owned());
        let request = StoryRequest {
            premise,
            cast: Vec::new(),
            scenes: vec![
                "opening".to_owned(),
                "investigation".to_owned(),
                "confrontation".to_owned(),
            ],
            // The lobby's plot is for the seats: their heroes are its players, joined at Start.
            seated: true,
            two_pass: true,
            model: Some(plot_model.clone()),
        };
        tokio::spawn(async move {
            match crate::persona::story::plot_from_setup(Arc::clone(&app_bg), text, request).await {
                Ok(story) => {
                    let title = if story.title.trim().is_empty() {
                        fallback_title
                    } else {
                        story.title.clone()
                    };
                    let scenes = story.scenes.len();
                    let characters = story.characters.len();
                    let draft = StoryDraft {
                        prompt: prompt_for_draft,
                        title: title.clone(),
                        hook: story.hook.clone(),
                        scenes: story
                            .scenes
                            .iter()
                            .map(|scene| scene.place.clone())
                            .collect(),
                        plot_points: story
                            .beats
                            .iter()
                            .map(|beat| beat.turns_on.clone())
                            .collect(),
                        cast: story
                            .characters
                            .iter()
                            .filter(|character| !character.is_player())
                            .map(|character| format!("{} ({})", character.name, character.role))
                            .collect(),
                    };
                    {
                        let mut guard = app_bg.narrative().lock();
                        guard.status = NarrativePlotStatus::Ready {
                            title: title.clone(),
                            hook: story.hook.clone(),
                            scenes,
                            characters,
                        };
                        guard.draft = Some(draft);
                    }
                    app_bg.record_line(format!(
                        "NARRATIVE plot_ready model={plot_model} title={title} \
                         scenes={scenes} characters={characters}"
                    ));
                }
                Err(reason) => {
                    app_bg.narrative().lock().status = NarrativePlotStatus::Failed {
                        reason: reason.clone(),
                    };
                    app_bg.record_line(format!("NARRATIVE plot_failed reason={reason}"));
                }
            }
            if !crate::seat::adventure::reviewing(&app_bg) {
                let _ = crate::seat::lobby::show(&app_bg).await;
            }
        });
    }

    /// Kicks off the story transition from the lobby: clears Home/Lobby/Loading overlays on `/tv`,
    /// paints the clean intro backdrop, plays the opening story stinger (`sting-reveal.mp3`) on
    /// `/tv`, shows and voices the Dungeon Master's opening intro immediately (via ElevenLabs TTS
    /// on `Target::Tv` when started) and signals [`crate::tempo::TempoDirector`]. The intro is the
    /// stored story's hook for a story adventure and the built-in market-road intro for free roam;
    /// the story was written in the lobby (`seat::adventure`), so nothing is plotted here.
    pub async fn kickoff_story_and_intro(&self, app: &Arc<AppState>, story_adventure: bool) {
        let stored_hook = if story_adventure {
            self.load_story(app)
                .map(|story| story.hook)
                .filter(|hook| !hook.trim().is_empty())
        } else {
            None
        };
        let opening_intro = stored_hook.unwrap_or_else(|| {
            "Morning mist clings to the cobblestones beyond the walled town gate. \
                 Somewhere behind those stone towers, a quiet reckoning is already underway \
                 as you step onto the market road and the first bells ring."
                .to_owned()
        });

        let voiced = match app.speech_if_audible() {
            Some(speech) => speech.narrate(&opening_intro).await,
            None => None,
        };

        // Switch to the clean scene fixture BEFORE placing the DM intro narration so the scenario
        // runner does not need to switch fixtures and wipe the DM box while the intro is speaking.
        let _ = crate::playground::go_fixture(app, "painters_day.json").await;

        let mut changes = vec![
            SceneChange::Home {
                edit: df_playground::home::change::HomeEdit::Clear {},
            },
            SceneChange::Screen {
                edit: df_playground::lobby::change::ScreenEdit::LobbyClear {},
            },
            SceneChange::Screen {
                edit: df_playground::lobby::change::ScreenEdit::LoadingClear {},
            },
            SceneChange::Narration {
                text: Some(opening_intro.clone()),
                speaker: Edit::Set("Storyteller".to_owned()),
                badge: Edit::Set(Glyph::Star),
                continue_label: Edit::Keep,
                voice: None,
                placement: None,
                progress: Edit::Keep,
            },
        ];
        let stinger_path = crate::media_library::media_directory(app.playground().files())
            .join(STORY_STINGER_MEDIA);
        let has_stinger = stinger_path.is_file();
        if has_stinger {
            changes.push(SceneChange::Sound {
                media: STORY_STINGER_MEDIA.to_owned(),
                target: df_playground::scene::Target::Tv,
                volume_percent: STORY_STINGER_VOLUME,
            });
        }
        let (intro_clip, intro_clip_bytes) = match &voiced {
            Some(crate::speech::Voiced::Played { clip, bytes, .. }) => {
                (Some(clip.clone()), Some(*bytes))
            }
            _ => (None, None),
        };
        if !has_stinger && let Some(clip) = &intro_clip {
            changes.push(crate::speech::sound_change(clip));
        }
        let stinger_played = crate::playground::apply_scene_changes(app, changes)
            .await
            .is_ok()
            && has_stinger;
        queue_opening_voice_after_stinger(
            app,
            intro_clip,
            intro_clip_bytes,
            &opening_intro,
            stinger_played,
        );

        app.seats().talk().hear(None, &opening_intro);

        emit_tempo_signal(app, NarrativeSignal::OpeningScene).await;

        app.record_line(format!(
            "NARRATIVE kickoff model={NARRATIVE_PLOT_MODEL} stinger={} played={stinger_played} \
             intro_voiced={}",
            STORY_STINGER_MEDIA,
            matches!(voiced, Some(crate::speech::Voiced::Played { .. }))
        ));
    }

    /// Reads the currently stored plotted story from disk, if one exists.
    pub fn load_story(&self, app: &AppState) -> Option<Story> {
        let path = crate::persona::story::story_path(app);
        crate::persona::story::read_story(&path).ok()
    }

    /// Stops any active autonomous Storyteller loop, background spine bootstrap, and scene-plate
    /// render owned by this session.
    pub fn stop_dm_session(&self) {
        let (existing, spine_task, harvester_task, prewarm_scheduler) = {
            let mut guard = self.lock();
            guard.spine_ready_rx = None;
            (
                guard.dm_session.take(),
                guard.spine_bootstrap_task.take(),
                guard.harvester_task.take(),
                guard.prewarm_scheduler.as_ref().map(Arc::clone),
            )
        };
        if let Some(scheduler) = prewarm_scheduler {
            scheduler.cancel_all();
        }
        if let Some(handle) = spine_task {
            handle.abort();
        }
        if let Some(handle) = harvester_task {
            handle.abort();
        }
        if let Some(handle) = existing {
            handle.stop();
        }
    }

    /// Unified production opening transition from the lobby into live play (`ALPHA-017`,
    /// `ALPHA-019`, `ALPHA-020`):
    /// - Emits ONE unified opening narration + optional TTS clip + stinger + Tempo signal (never
    ///   double-voicing or leaking `story.json` into Free Roam).
    /// - Binds every seated hero to its persona, records the opening beat on Story, and posts the
    ///   first party Ask to `/play`.
    /// - Starts the bounded autonomous Storyteller turn loop and kicks off live 16:9 opening
    ///   scene-plate generation.
    pub(crate) async fn open_opening_scene(&self, app: &Arc<AppState>, mode: AdventureMode) {
        self.stop_dm_session();

        let (seat_ids, hero_names) = bind_seated_personas(app).await;
        clear_story_spine(app);
        crate::seat::live_state::clear_clues_state(app);
        let _ = crate::playground::apply_scene_change(
            app,
            df_playground::scene::SceneChange::ClearClues {},
        )
        .await;
        self.reset_v2(app);
        let party_snapshots = turn_loop::collect_party_snapshot(app).await;
        let v2_heroes: Vec<engine_v2::HeroSnapshot> = party_snapshots
            .iter()
            .map(turn_loop::PartyHeroSnapshot::to_v2_hero_snapshot)
            .collect();
        let v2_config = self.v2_config();
        // On Codex CLI, open immediately from the grounded Free Roam starter instead of blocking
        // 25-90s on a synchronous world-forge; `campaign_spine_bootstrap` enriches the world in the background.
        let live_text_available = app.text().is_some_and(|text| {
            let p = text.status().profile;
            !p.starts_with("scripted") && !p.starts_with("codex")
        });
        let (opening, atlas, initial_spine) = match &mode {
            AdventureMode::FreeRoam => {
                if live_text_available {
                    let constraints = self.constraints();
                    let (forged, forged_atlas) = engine_v2::forge_world_for_free_roam(
                        app,
                        None,
                        &constraints,
                        &v2_heroes,
                        &v2_config,
                        None,
                    )
                    .await;
                    let opening_place_id = forged_atlas.party_location.clone();
                    let opening_place_name = forged_atlas
                        .current_node()
                        .map(|n| n.name.clone())
                        .unwrap_or_else(|| forged.blueprint.charter.region_name.clone());
                    let opening_beat = forged_world_opening(&forged, &opening_place_name);
                    let mut graph = df_knowledge::memory::InMemoryFactGraph::new();
                    let runtime = df_narrative::engine::StoryRuntimeState::from_forged_world(
                        forged.blueprint,
                        opening_place_id,
                        &mut graph,
                        0,
                    );
                    self.with_v2_mut(app, |v2| {
                        let _ = v2.replace_state(runtime, graph);
                    });
                    (opening_beat, forged_atlas, StorySpineState::default())
                } else {
                    let fallback_atlas = WorldAtlas::seed_free_roam();
                    let opening_place_id = fallback_atlas.party_location.clone();
                    let mut graph = df_knowledge::memory::InMemoryFactGraph::new();
                    for hero in &v2_heroes {
                        graph.upsert_entity(engine_v2::entity_card_from_hero_snapshot(
                            hero,
                            &opening_place_id,
                        ));
                    }
                    let runtime = df_narrative::engine::StoryRuntimeState {
                        current_place_id: opening_place_id,
                        ..Default::default()
                    };
                    self.with_v2_mut(app, |v2| {
                        let _ = v2.replace_state(runtime, graph);
                    });
                    (
                        free_roam_opening(&hero_names),
                        fallback_atlas,
                        StorySpineState::default(),
                    )
                }
            }
            AdventureMode::Story | AdventureMode::Resume(_) => {
                let story = self.load_story(app);
                let atlas = story
                    .as_ref()
                    .map(atlas_from_story)
                    .unwrap_or_else(WorldAtlas::seed_free_roam);
                let spine = story
                    .as_ref()
                    .map(StorySpineState::from_plotted_story)
                    .unwrap_or_default();
                if let Some(plotted) = story.as_ref() {
                    let (runtime, graph) = engine_v2::seed_v2_from_plotted_story(
                        plotted, &atlas, &v2_heroes, &v2_config,
                    );
                    self.with_v2_mut(app, |v2| {
                        let _ = v2.replace_state(runtime, graph);
                    });
                }
                (story_mode_opening(story), atlas, spine)
            }
        };

        self.set_atlas(atlas.clone());
        let opening_clock = initial_spine.world_clock.clone();
        self.set_story_spine(initial_spine.clone());
        self.start_world_clock();
        self.ensure_world_clock_ticker(Arc::clone(app));
        story_spine::set_world_clock_badge(app, Some(&opening_clock));
        save_story_spine(app, &initial_spine);
        let initial_board = self.clear_storyboard_insets();
        self.lock().active_scene_index = 0;

        if matches!(mode, AdventureMode::FreeRoam)
            && app
                .text()
                .is_some_and(|text| !text.status().profile.starts_with("scripted"))
        {
            let (ready_tx, ready_rx) = watch::channel(false);
            let boot_app = Arc::clone(app);
            let boot_heroes = hero_names.clone();
            let boot_constraints = self.constraints();
            let boot_atlas = atlas.clone();
            let boot_opening_clock = opening_clock.clone();
            let handle = tokio::spawn(async move {
                set_world_updating_badge(&boot_app, true, None);
                match bootstrap_campaign_spine(
                    &boot_app,
                    &boot_heroes,
                    &boot_constraints,
                    &boot_atlas,
                    Some(boot_opening_clock.clone()),
                    1,
                    None,
                )
                .await
                {
                    Ok(bootstrapped) => {
                        let established_v2_npcs: Vec<(
                            String,
                            String,
                            Option<String>,
                            story_spine::NpcDisposition,
                        )> = boot_app.narrative().with_v2_ref(&boot_app, |v2| {
                            v2.memory
                                .graph()
                                .entities()
                                .filter(|card| {
                                    card.kind == df_knowledge::memory::EntityKind::Npc
                                        && (card.created_turn > 0
                                            || card.updated_turn > 0
                                            || card.emotional_state.last_shift_turn > 0
                                            || card.rapport != 0
                                            || card.attitude
                                                != df_knowledge::memory::Attitude::Neutral)
                                })
                                .map(|card| {
                                    (
                                        card.display_name.clone(),
                                        card.summary.clone(),
                                        card.location_id.clone(),
                                        story_spine::NpcDisposition::from_v2_attitude(
                                            card.attitude,
                                            card.rapport,
                                        ),
                                    )
                                })
                                .collect()
                        });
                        let mut added_npcs: Vec<(String, String, String)> = Vec::new();
                        let merged = boot_app.narrative().with_spine_mut(|current| {
                            let has_committed_play = !current.action_chronicle.is_empty()
                                || current.world_clock != boot_opening_clock;
                            if !current.spine.is_seeded() {
                                let preserved_phase = current.spine.act_phase;
                                current.spine = bootstrapped.spine;
                                current.spine.act_phase =
                                    preserved_phase.max_phase(current.spine.act_phase);
                                // Never jump the live world clock mid-scene once turns or realtime ticks have progressed.
                                if !has_committed_play {
                                    current.world_clock = bootstrapped.world_clock;
                                }
                                for mut npc in bootstrapped.characters.npcs {
                                    if let Some((
                                        _,
                                        established_summary,
                                        established_loc,
                                        established_attitude,
                                    )) = established_v2_npcs
                                        .iter()
                                        .find(|(name, _, _, _)| npc.matches_name(name))
                                    {
                                        if !established_summary.trim().is_empty() {
                                            npc.role = established_summary.clone();
                                        }
                                        if let Some(loc) = established_loc
                                            .as_deref()
                                            .map(str::trim)
                                            .filter(|id| !id.is_empty())
                                        {
                                            npc.last_seen_place_id = loc.to_owned();
                                        }
                                        npc.attitude_toward_party = *established_attitude;
                                    }
                                    if !current
                                        .characters
                                        .npcs
                                        .iter()
                                        .any(|existing| existing.matches_name(&npc.name))
                                    {
                                        added_npcs.push((
                                            npc.name.clone(),
                                            npc.role.clone(),
                                            npc.last_seen_place_id.clone(),
                                        ));
                                        current.characters.npcs.push(npc);
                                    }
                                }
                                // Never inject synthetic T00 opening chronicle entries after real turns have been played
                                // (e.g., a late bootstrap completing after morning turns).
                                if current.action_chronicle.is_empty() {
                                    for action in bootstrapped.action_chronicle {
                                        story_spine::push_action_record(
                                            &mut current.action_chronicle,
                                            action,
                                        );
                                    }
                                }
                            }
                            // Keep already-met NPCs' spine attitude synchronized with live v2.memory.
                            for existing in &mut current.characters.npcs {
                                if let Some((_, _, _, established_attitude)) = established_v2_npcs
                                    .iter()
                                    .find(|(name, _, _, _)| existing.matches_name(name))
                                {
                                    existing.attitude_toward_party = *established_attitude;
                                }
                            }
                            let _ = current.merge_town_dossier(
                                bootstrapped.location_plans,
                                bootstrapped.cast_schedule,
                            );
                            current.clone()
                        });
                        if !added_npcs.is_empty() {
                            boot_app.narrative().with_v2_mut(&boot_app, |v2| {
                                for (name, role, place_id) in &added_npcs {
                                    let loc =
                                        (!place_id.trim().is_empty()).then_some(place_id.as_str());
                                    engine_v2::ensure_npc_entity(&mut v2.memory, name, role, loc);
                                }
                            });
                        }
                        save_story_spine(&boot_app, &merged);
                    }
                    Err(reason) => {
                        boot_app.record_line(format!(
                            "NARRATIVE spine_bootstrap_failed reason={reason}"
                        ));
                    }
                }
                set_world_updating_badge(&boot_app, false, None);
                let _ = ready_tx.send(true);
            });
            self.track_spine_bootstrap(handle, ready_rx);
        }

        // Synthesize ONE Storyteller TTS clip before swapping the fixture and TV scene.
        let voiced = match app.speech_if_audible() {
            Some(speech) => speech.narrate(&opening.narration).await,
            None => None,
        };
        let (clip_name, clip_bytes) = match &voiced {
            Some(crate::speech::Voiced::Played { clip, bytes, .. }) => {
                (Some(clip.clone()), Some(*bytes))
            }
            _ => (None, None),
        };

        // Switch to the clean scene fixture BEFORE placing the narration and backdrop so the
        // scene transition clears the lobby cleanly without wiping the narration box.
        let _ = crate::playground::go_fixture(app, "painters_day.json").await;

        let media_dir = crate::media_library::media_directory(app.playground().files());
        let cached_opening_backdrop = scene_plate::find_cached_opening_plate(
            &media_dir,
            &atlas,
            &atlas.party_location,
            &opening.place,
        );
        let backdrop_change = match cached_opening_backdrop {
            Some(cached_media) => SceneChange::Image {
                slot: ImageSlot::TvBackdrop,
                media: cached_media,
                caption: None,
                rotation_degrees: 0,
                slide: None,
                layout: None,
                plate: PlateKind::Room,
            },
            // Never leave `tv-lobby-hall.png` (moonlit indoor hall) visible while narrating a
            // fresh opening location; clear to a neutral atmospheric transition backdrop until
            // the opening plate finishes painting (`#15`).
            None => SceneChange::ClearImage {
                slot: ImageSlot::TvBackdrop,
            },
        };

        let mut changes = vec![
            SceneChange::Home {
                edit: df_playground::home::change::HomeEdit::Clear {},
            },
            SceneChange::Screen {
                edit: df_playground::lobby::change::ScreenEdit::LobbyClear {},
            },
            SceneChange::Screen {
                edit: df_playground::lobby::change::ScreenEdit::LoadingClear {},
            },
            backdrop_change,
            SceneChange::Story {
                mark: StoryMark {
                    title: opening.title.clone(),
                    progress: Some(Progress {
                        index: 1,
                        total: opening.total_scenes,
                        title: Some(clean_phrase(&opening.place)),
                    }),
                },
            },
            SceneChange::Narration {
                text: Some(opening.narration.clone()),
                speaker: Edit::Set("Storyteller".to_owned()),
                badge: Edit::Set(Glyph::Star),
                continue_label: Edit::Keep,
                voice: None,
                placement: None,
                progress: Edit::Keep,
            },
        ];
        if initial_board.mode.is_collage() {
            changes.push(SceneChange::Storyboard {
                board: initial_board,
            });
        }
        let stinger_path = crate::media_library::media_directory(app.playground().files())
            .join(STORY_STINGER_MEDIA);
        let has_stinger = stinger_path.is_file();
        if has_stinger {
            changes.push(SceneChange::Sound {
                media: STORY_STINGER_MEDIA.to_owned(),
                target: df_playground::scene::Target::Tv,
                volume_percent: STORY_STINGER_VOLUME,
            });
        }
        if !has_stinger && let Some(clip) = &clip_name {
            changes.push(crate::speech::sound_change(clip));
        }
        let stinger_played = crate::playground::apply_scene_changes(app, changes)
            .await
            .is_ok()
            && has_stinger;
        queue_opening_voice_after_stinger(
            app,
            clip_name,
            clip_bytes,
            &opening.narration,
            stinger_played,
        );

        let opening_cards = opening.asking.cards.clone();
        let ask_id = {
            let mut talk = app.seats().talk();
            talk.hear(None, &opening.narration);
            if seat_ids.is_empty() {
                0
            } else {
                talk.ask(&seat_ids, opening.asking)
            }
        };

        if let Some(tempo) = app.tempo() {
            load_adventure_music_table(app, tempo).await;
        }
        emit_tempo_signal(app, NarrativeSignal::OpeningScene).await;

        let opening_place_id = atlas.party_location.clone();
        let opening_scene_npcs: Vec<turn_loop::SceneNpc> = atlas
            .current_node()
            .map(|node| {
                node.npcs
                    .iter()
                    .map(|npc| turn_loop::SceneNpc {
                        name: npc.name.clone(),
                        look: npc.look.clone(),
                        voice_gender: npc
                            .voice_gender
                            .as_deref()
                            .and_then(crate::speech::VoiceGender::from_key)
                            .unwrap_or_default(),
                        voice_age: npc
                            .voice_age
                            .as_deref()
                            .and_then(crate::speech::VoiceAge::from_key)
                            .unwrap_or_default(),
                        stage_layer: turn_loop::StageLayer::Foreground,
                        damage_state: turn_loop::DamageState::None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let opening_npc_names: Vec<String> = opening_scene_npcs
            .iter()
            .map(|npc| npc.name.clone())
            .collect();
        let mut opening_witness_ids: Vec<String> =
            v2_heroes.iter().map(|hero| hero.id.clone()).collect();
        opening_witness_ids.extend(opening_npc_names.iter().cloned());
        self.with_v2_mut(app, |v2| {
            engine_v2::record_v2_witnessed_beat(
                v2,
                &engine_v2::WitnessedBeatInput {
                    place_id: &opening_place_id,
                    turn: 0,
                    turn_seq: 0,
                    speaker_id: "storyteller",
                    speaker_name: "Storyteller",
                    text: &opening.narration,
                    present_entity_ids: &opening_witness_ids,
                },
            );
        });
        let opening_witnessed = vec![WitnessedBeat {
            place_id: opening_place_id.clone(),
            turn: 0,
            speaker: None,
            text: opening.narration.clone(),
            present_npcs: opening_npc_names,
        }];
        let opening_shot = CameraShot::EstablishingWide;

        let seed = DmSessionSeed {
            adventure_title: opening.title.clone(),
            adventure_mode: mode.clone(),
            current_location: clean_phrase(&opening.place),
            total_scenes: opening.total_scenes,
            scene_index: 1,
            turn_number: 0,
            turns_since_last_plate: 0,
            recent_rolls: Vec::new(),
            scene_npcs: opening_scene_npcs.clone(),
            witnessed_beats: opening_witnessed.clone(),
            story_leads: Vec::new(),
            last_camera_shot: Some(opening_shot),
            hero_visual_conditions: BTreeMap::new(),
            npc_voice_aliases: BTreeMap::new(),
        };
        let handle = spawn_dm_loop(Arc::clone(app), seed);
        let plate_slot = handle.plate_slot();
        self.lock().dm_session = Some(handle);

        let mut initial_checkpoint = crate::seat::live_state::snapshot_from_state(app, mode.key());
        initial_checkpoint.adventure_title = opening.title.clone();
        initial_checkpoint.current_location = clean_phrase(&opening.place);
        initial_checkpoint.active_cards = opening_cards;
        initial_checkpoint.witnessed_beats = opening_witnessed;
        initial_checkpoint.last_camera_shot = Some(opening_shot.key().to_owned());
        crate::seat::live_state::save_checkpoint(app, &initial_checkpoint);

        let visual_strategy = scene_visual_strategy_from_env();
        let current_room = atlas
            .current_node()
            .and_then(|node| node.room_blueprint.as_ref().zip(node.room_state.as_ref()));
        if visual_strategy.is_composition() {
            let lighting_band = lighting_band_from_clock(Some(&opening_clock));
            let stage_location_id = if opening_place_id.is_empty() {
                clean_phrase(&opening.place)
            } else {
                opening_place_id.clone()
            };
            let location_key = if opening_place_id.is_empty() {
                opening.place.as_str()
            } else {
                opening_place_id.as_str()
            };
            let cache_key = background_plate_cache_key(location_key, None, Some(&lighting_band));
            let (blueprint, room_state) = match current_room {
                Some((bp, rs)) => (Some(bp), Some(rs)),
                None => (None, None),
            };
            let lua_plate_direction = resolve_lua_scene_plate_direction(
                app,
                location_key,
                &opening.place,
                Some(&opening_clock),
                false,
            );
            let plate_prompt = build_composition_background_prompt_with_direction(
                BackgroundPlatePromptInput {
                    location: &opening.place,
                    atmosphere: &opening.plate_atmosphere,
                    blueprint,
                    room_state,
                    camera_shot: opening_shot,
                    world_clock: Some(&opening_clock),
                    pov_id: None,
                    style_anchor: None,
                },
                lua_plate_direction.as_deref(),
            );
            spawn_scene_plate_render_for_strategy(
                Arc::clone(app),
                plate_slot,
                PlateRenderSpec {
                    kind: "opening",
                    title_indicator: PAINTING_SCENE_TITLE,
                    place_id: opening_place_id,
                    turn_number: 0,
                    location: clean_phrase(&opening.place),
                    prompt: plate_prompt,
                    heroes: Vec::new(),
                    scene_npcs: Vec::new(),
                    continuity_base: None,
                },
                None,
                visual_strategy,
                Some(BackgroundPlateOptions {
                    pov_id: None,
                    style_anchor: None,
                    cache_key,
                }),
            );
            self.activate_live_stage(
                app,
                &stage_location_id,
                opening_shot.key(),
                &opening_scene_npcs,
                0,
            )
            .await;
        } else {
            let heroes = collect_seated_hero_visuals(app).await;
            let cast_sheet_tags = resolve_cast_sheet_tags(app, &heroes, &[], false);
            let empty_conditions = BTreeMap::new();
            let plate_prompt = match current_room {
                Some((blueprint, room_state)) => build_room_plate_prompt_with_context(
                    RoomPlatePromptInput {
                        place_name: &opening.place,
                        blueprint,
                        room_state,
                        visual_beat: &opening.plate_atmosphere,
                        heroes: &heroes,
                        npc_conditions: &empty_conditions,
                        editing_base: false,
                        camera_shot: opening_shot,
                    },
                    Some(&opening_clock),
                    (!cast_sheet_tags.is_empty()).then_some(&cast_sheet_tags),
                ),
                None => build_opening_plate_prompt_with_clock(
                    &opening.place,
                    &opening.plate_atmosphere,
                    &heroes,
                    Some(&opening_clock),
                ),
            };
            spawn_scene_plate_render(
                Arc::clone(app),
                plate_slot,
                PlateRenderSpec {
                    kind: "opening",
                    title_indicator: PAINTING_SCENE_TITLE,
                    place_id: opening_place_id,
                    turn_number: 0,
                    location: clean_phrase(&opening.place),
                    prompt: plate_prompt,
                    heroes,
                    scene_npcs: opening_scene_npcs,
                    continuity_base: None,
                },
            );
        }

        app.record_line_and_echo(format!(
            "NARRATIVE opening_scene mode={} title={:?} place={:?} seats={} ask={ask_id} \
             stinger_played={stinger_played} voiced={}",
            mode.key(),
            opening.title,
            opening.place,
            seat_ids.len(),
            matches!(voiced, Some(crate::speech::Voiced::Played { .. }))
        ));
    }

    /// Resumes the autonomous Storyteller loop, adventure music, and cached scene plate / SAM3
    /// layout from a restored [`crate::seat::live_state::LiveSessionCheckpoint`] (`ALPHA-058`).
    pub(crate) async fn resume_from_checkpoint(
        &self,
        app: &Arc<AppState>,
        checkpoint: &crate::seat::live_state::LiveSessionCheckpoint,
    ) {
        self.stop_dm_session();
        let mode = match checkpoint.adventure_mode.as_str() {
            "story" => AdventureMode::Story,
            _ => AdventureMode::FreeRoam,
        };
        let restored_atlas = checkpoint.world_atlas.clone().unwrap_or_else(|| {
            if matches!(mode, AdventureMode::Story) {
                self.load_story(app)
                    .as_ref()
                    .map(atlas_from_story)
                    .unwrap_or_else(WorldAtlas::seed_free_roam)
            } else {
                WorldAtlas::seed_free_roam()
            }
        });
        self.set_atlas(restored_atlas.clone());
        self.reload_v2(app);
        if matches!(mode, AdventureMode::Story) {
            let needs_story_seed = self.with_v2_ref(app, |v2| {
                v2.runtime.charter.region_name.trim().is_empty()
                    && v2.graph().entities().next().is_none()
            });
            if needs_story_seed && let Some(plotted) = self.load_story(app) {
                let v2_config = self.v2_config();
                let party_snapshots = turn_loop::collect_party_snapshot(app).await;
                let v2_heroes: Vec<engine_v2::HeroSnapshot> = party_snapshots
                    .iter()
                    .map(turn_loop::PartyHeroSnapshot::to_v2_hero_snapshot)
                    .collect();
                let (runtime, graph) = engine_v2::seed_v2_from_plotted_story(
                    &plotted,
                    &restored_atlas,
                    &v2_heroes,
                    &v2_config,
                );
                self.with_v2_mut(app, |v2| {
                    let _ = v2.replace_state(runtime, graph);
                });
            }
        }
        self.start_world_clock();
        self.ensure_world_clock_ticker(Arc::clone(app));
        if let Some(loaded_spine) = load_story_spine(app) {
            story_spine::set_world_clock_badge(app, Some(&loaded_spine.world_clock));
            self.set_story_spine(loaded_spine);
        } else if matches!(mode, AdventureMode::Story) {
            let adapted = self
                .load_story(app)
                .as_ref()
                .map(StorySpineState::from_plotted_story)
                .unwrap_or_default();
            story_spine::set_world_clock_badge(app, Some(&adapted.world_clock));
            self.set_story_spine(adapted.clone());
            save_story_spine(app, &adapted);
        } else {
            let baseline = StorySpineState::default();
            story_spine::set_world_clock_badge(app, Some(&baseline.world_clock));
            self.set_story_spine(baseline.clone());
            save_story_spine(app, &baseline);
            if checkpoint.turn_number > 0
                && app
                    .text()
                    .is_some_and(|text| !text.status().profile.starts_with("scripted"))
            {
                let (ready_tx, ready_rx) = watch::channel(false);
                let boot_app = Arc::clone(app);
                let boot_constraints = self.constraints();
                let boot_atlas = restored_atlas;
                let boot_transcript: Vec<String> = checkpoint
                    .heard
                    .iter()
                    .map(|line| match &line.speaker {
                        Some(speaker) => format!("{speaker}: {}", line.text),
                        None => line.text.clone(),
                    })
                    .collect();
                let boot_leads = checkpoint.story_leads.clone();
                let boot_npcs: Vec<String> = checkpoint
                    .scene_npcs
                    .iter()
                    .map(|npc| npc.name.clone())
                    .collect();
                let handle = tokio::spawn(async move {
                    let heroes: Vec<String> = turn_loop::collect_party_snapshot(&boot_app)
                        .await
                        .into_iter()
                        .map(|h| format!("{} ({} {})", h.name, h.species, h.class))
                        .collect();
                    match bootstrap_retroactive_spine(
                        &boot_app,
                        &heroes,
                        &boot_constraints,
                        &boot_atlas,
                        &boot_transcript,
                        &boot_leads,
                        &boot_npcs,
                    )
                    .await
                    {
                        Ok(bootstrapped) => {
                            let merged = boot_app.narrative().with_spine_mut(|current| {
                                if !current.spine.is_seeded() {
                                    current.spine = bootstrapped.spine;
                                    if current.action_chronicle.is_empty() {
                                        current.world_clock = bootstrapped.world_clock;
                                        for action in bootstrapped.action_chronicle {
                                            story_spine::push_action_record(
                                                &mut current.action_chronicle,
                                                action,
                                            );
                                        }
                                    }
                                    for npc in bootstrapped.characters.npcs {
                                        if !current
                                            .characters
                                            .npcs
                                            .iter()
                                            .any(|existing| existing.matches_name(&npc.name))
                                        {
                                            current.characters.npcs.push(npc);
                                        }
                                    }
                                }
                                let _ = current.merge_town_dossier(
                                    bootstrapped.location_plans,
                                    bootstrapped.cast_schedule,
                                );
                                current.clone()
                            });
                            save_story_spine(&boot_app, &merged);
                        }
                        Err(reason) => {
                            boot_app.record_line(format!(
                                "NARRATIVE spine_bootstrap_failed reason={reason}"
                            ));
                        }
                    }
                    let _ = ready_tx.send(true);
                });
                self.track_spine_bootstrap(handle, ready_rx);
            }
        }
        let title = if checkpoint.adventure_title.trim().is_empty() {
            "Free Roam".to_owned()
        } else {
            checkpoint.adventure_title.clone()
        };
        let location = if checkpoint.current_location.trim().is_empty() {
            "Lantern Crossroads".to_owned()
        } else {
            clean_phrase(&checkpoint.current_location)
        };
        let scene_npcs: Vec<turn_loop::SceneNpc> = checkpoint
            .scene_npcs
            .iter()
            .filter(|npc| !npc.name.trim().is_empty())
            .map(|npc| turn_loop::SceneNpc {
                name: npc.name.clone(),
                look: npc.look.clone(),
                voice_gender: crate::speech::VoiceGender::from_key(&npc.voice_gender)
                    .unwrap_or_default(),
                voice_age: crate::speech::VoiceAge::from_key(&npc.voice_age).unwrap_or_default(),
                stage_layer: turn_loop::StageLayer::Foreground,
                damage_state: turn_loop::DamageState::None,
            })
            .collect();

        let tempo_restored = if let Some(tempo) = app.tempo() {
            load_adventure_music_table_with_restore(app, tempo, true).await
        } else {
            false
        };
        if !tempo_restored {
            emit_tempo_signal(app, NarrativeSignal::OpeningScene).await;
        }

        let restored_npcs = scene_npcs.clone();
        let resume_shot_key = checkpoint
            .last_camera_shot
            .as_deref()
            .and_then(CameraShot::from_key)
            .unwrap_or(CameraShot::EstablishingWide)
            .key();
        let stage_location_id = self
            .atlas_snapshot()
            .map(|atlas| atlas.party_location.clone())
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| {
                location
                    .to_ascii_lowercase()
                    .replace(|c: char| !c.is_ascii_alphanumeric(), "_")
            });
        let seed = DmSessionSeed {
            adventure_title: title.clone(),
            adventure_mode: mode.clone(),
            current_location: location.clone(),
            total_scenes: 1,
            scene_index: 1,
            turn_number: checkpoint.turn_number,
            turns_since_last_plate: checkpoint.turns_since_last_plate,
            recent_rolls: checkpoint.recent_rolls.clone(),
            scene_npcs,
            witnessed_beats: checkpoint.witnessed_beats.clone(),
            story_leads: checkpoint.story_leads.clone(),
            last_camera_shot: checkpoint
                .last_camera_shot
                .as_deref()
                .and_then(CameraShot::from_key),
            hero_visual_conditions: checkpoint.hero_visual_conditions.clone(),
            npc_voice_aliases: checkpoint.npc_voice_aliases.clone(),
        };
        let handle = spawn_dm_loop(Arc::clone(app), seed);
        let plate_slot = handle.plate_slot();
        if let Some(media) = checkpoint
            .active_plate_media
            .as_deref()
            .filter(|name| !name.trim().is_empty())
        {
            let files = app.playground().files();
            let media_dir = crate::media_library::media_directory(files);
            let layouts_dir = files.assets().join(crate::locate::LAYOUT_DIRECTORY);
            let media_owned = media.to_owned();
            let layout = tokio::task::spawn_blocking(move || {
                crate::seat::live_state::load_plate_layout(&media_dir, &layouts_dir, &media_owned)
            })
            .await
            .ok()
            .flatten();
            plate_slot.seed_restored(location.clone(), media.to_owned(), layout);
        }
        self.lock().dm_session = Some(handle);
        if !checkpoint.story_leads.is_empty() {
            turn_loop::sync_clue_board(app, &checkpoint.story_leads).await;
        }
        self.activate_live_stage(
            app,
            &stage_location_id,
            resume_shot_key,
            &restored_npcs,
            usize::try_from(checkpoint.turn_number).unwrap_or(0),
        )
        .await;
        app.record_line_and_echo(format!(
            "NARRATIVE resumed_from_checkpoint mode={} title={:?} place={:?} turn={} plate={}",
            mode.key(),
            title,
            location,
            checkpoint.turn_number,
            checkpoint.active_plate_media.as_deref().unwrap_or("-")
        ));
    }

    /// Single shared activation surface for entering live play (used by BOTH New Adventure and
    /// Continue/checkpoint resume): guarantees the real-time world clock, clock badge, live
    /// storybook figures, and SAM silhouette masks always initialize identically with zero drift.
    pub(in crate::narrative) async fn activate_live_stage(
        &self,
        app: &Arc<AppState>,
        location_id: &str,
        shot_key: &str,
        scene_npcs: &[turn_loop::SceneNpc],
        speech_beat: usize,
    ) {
        self.start_world_clock();
        self.ensure_world_clock_ticker(Arc::clone(app));
        let clock = self.spine_snapshot().world_clock;
        story_spine::set_world_clock_badge(app, Some(&clock));
        self.with_v2_mut(app, |v2| {
            let loc = (!location_id.trim().is_empty()).then_some(location_id);
            if let Some(pid) = loc {
                engine_v2::sync_hero_entities_location(&mut v2.memory, pid, 0);
            }
            for npc in scene_npcs {
                engine_v2::ensure_npc_entity_from_scene(
                    &mut v2.memory,
                    &npc.name,
                    &npc.look,
                    loc,
                    Some(npc.voice_gender.key()),
                    Some(npc.voice_age.key()),
                );
            }
        });
        storybook_stage::sync_live_storybook_stage(
            app,
            location_id,
            shot_key,
            scene_npcs,
            None,
            speech_beat,
        )
        .await;
    }
}

struct OpeningBeat {
    title: String,
    place: String,
    total_scenes: u16,
    narration: String,
    plate_atmosphere: String,
    asking: Asking,
}

fn sanitize_atlas_id(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.trim().chars() {
        if out.len() >= MAXIMUM_ATLAS_ID_LEN {
            break;
        }
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() || lower == '-' {
            out.push(lower);
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
    }
    let trimmed = out.trim_matches('_').to_owned();
    if is_valid_atlas_id(&trimmed) {
        trimmed
    } else {
        fallback.to_owned()
    }
}

fn atlas_from_story(story: &Story) -> WorldAtlas {
    if story.scenes.is_empty() {
        return WorldAtlas::seed_free_roam();
    }
    let region_title = if story.title.trim().is_empty() {
        "Adventure".to_owned()
    } else {
        story.title.trim().to_owned()
    };
    let region_id = sanitize_atlas_id(&region_title, "story_region");

    let mut scene_ids = Vec::with_capacity(story.scenes.len());
    let mut scene_names = Vec::with_capacity(story.scenes.len());
    for (index, scene) in story.scenes.iter().enumerate() {
        let fallback_id = format!("scene_{}", index + 1);
        let base_id = sanitize_atlas_id(&scene.id, &fallback_id);
        let id = if scene_ids.contains(&base_id) {
            format!("{}_{}", &base_id[..base_id.len().min(54)], index + 1)
        } else {
            base_id
        };
        let name = {
            let cleaned = clean_phrase(&scene.place);
            if cleaned.is_empty() {
                format!("Scene {}", index + 1)
            } else {
                cleaned
            }
        };
        scene_ids.push(id);
        scene_names.push(name);
    }

    let id_for_raw = |raw: &str| -> Option<(String, String)> {
        story
            .scenes
            .iter()
            .enumerate()
            .find(|(_, scene)| scene.id == raw)
            .map(|(idx, _)| (scene_ids[idx].clone(), scene_names[idx].clone()))
    };

    let mut places = Vec::with_capacity(story.scenes.len());
    for (index, scene) in story.scenes.iter().enumerate() {
        let mut links = Vec::new();
        let mut stage_summaries: Vec<String> = Vec::new();
        for way in &story.ways {
            if way.from == scene.id
                && let Some((to_id, to_name)) = id_for_raw(&way.to)
                && to_id != scene_ids[index]
            {
                let travel_minutes = u32::try_from(way.stages.len().saturating_mul(10))
                    .unwrap_or(15)
                    .max(10);
                for stage in &way.stages {
                    if !stage.sight.trim().is_empty() {
                        stage_summaries.push(stage.sight.trim().to_owned());
                    }
                    if let Some(worth) = stage
                        .worth_a_look
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        stage_summaries.push(format!("Along the way: {worth}"));
                    }
                }
                links.push(SeedLink {
                    to: to_id,
                    label: format!("Route to {to_name}"),
                    kind: EdgeKind::Road,
                    compass: None,
                    bidirectional: true,
                    state: EdgeState::Open,
                    lock_reason: None,
                    travel_minutes,
                });
            }
        }
        if links.is_empty() && index + 1 < story.scenes.len() {
            links.push(SeedLink {
                to: scene_ids[index + 1].clone(),
                label: format!("Route to {}", scene_names[index + 1]),
                kind: EdgeKind::Road,
                compass: None,
                bidirectional: true,
                state: EdgeState::Open,
                lock_reason: None,
                travel_minutes: 15,
            });
        }
        let (kind, scale) = match index {
            0 => (PlaceKind::Street, PlaceScale::Settlement),
            idx if idx + 1 == story.scenes.len() => (PlaceKind::Landmark, PlaceScale::Site),
            _ => (PlaceKind::Room, PlaceScale::Site),
        };
        let mut summary = scene.dressing.join(", ");
        if let Some(first_stage) = stage_summaries.first() {
            if !summary.is_empty() {
                summary.push_str(". ");
            }
            summary.push_str(first_stage);
        }
        places.push(SeedPlace {
            id: scene_ids[index].clone(),
            name: scene_names[index].clone(),
            kind,
            scale,
            summary,
            parent_id: None,
            visibility: None,
            links,
            battle_level: None,
        });
    }

    let mut atlas = WorldAtlas::seed_from_named_places(
        region_id,
        region_title,
        scene_ids[0].clone(),
        scene_names[0].clone(),
        &places,
    )
    .unwrap_or_else(|_| WorldAtlas::seed_free_roam());

    if let Some(region) = atlas.active_region_mut() {
        let look = if !story.hook.trim().is_empty() {
            story.hook.trim().to_owned()
        } else {
            story
                .scenes
                .first()
                .map(|s| s.dressing.join(", "))
                .unwrap_or_default()
        };
        region.look = look;

        // Populate way stage hooks onto their source places.
        for way in &story.ways {
            let from_id = engine_v2::story_scene_atlas_id(story, &way.from);
            if let Some(node) = region.nodes.get_mut(&from_id) {
                for stage in &way.stages {
                    if let Some(worth) = stage
                        .worth_a_look
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        && !node.open_hooks.iter().any(|h| h == worth)
                    {
                        node.open_hooks.push(worth.to_owned());
                    }
                }
            }
        }

        // Place each non-player StoryCharacter in their TRUE inferred scene place_id.
        for character in story.characters.iter().filter(|c| !c.is_player()) {
            let raw_scene = engine_v2::infer_character_scene_id(story, &character.id);
            let target_id = engine_v2::story_scene_atlas_id(story, &raw_scene);
            if let Some(node) = region.nodes.get_mut(&target_id)
                && !node
                    .npcs
                    .iter()
                    .any(|existing| existing.name.eq_ignore_ascii_case(&character.name))
            {
                node.npcs.push(crate::world::atlas::AtlasNpc {
                    name: character.name.trim().to_owned(),
                    look: character.look.trim().to_owned(),
                    voice_gender: None,
                    voice_age: None,
                    portrait_media: None,
                    visual_condition: None,
                });
            }
        }
    }

    atlas
}

async fn bind_seated_personas(app: &AppState) -> (Vec<u64>, Vec<String>) {
    let mut seat_ids = Vec::new();
    let mut hero_names = Vec::new();
    if let Ok(mut open) = app.seats().open().await {
        let mut records = open.books().records().to_vec();
        records.sort_by_key(|record| record.seat);
        let bindings: Vec<(u64, String, String)> = records
            .iter()
            .map(|record| {
                let persona = record.persona.clone().unwrap_or_else(|| {
                    record.hero.map_or_else(
                        || format!("seat-{}", record.seat),
                        |hero_id| format!("hero-{hero_id}"),
                    )
                });
                let display_name = record
                    .hero
                    .and_then(|hero_id| open.books().hero(hero_id))
                    .map(|hero| hero.name.clone())
                    .unwrap_or_else(|| record.name.clone());
                (record.seat, persona, display_name)
            })
            .collect();
        for (seat, persona, name) in bindings {
            let _ = open.books().bind_persona(seat, Some(&persona));
            seat_ids.push(seat);
            if !name.trim().is_empty() {
                hero_names.push(name);
            }
        }
        let _ = open.save(Book::Seats).await;
    }
    (seat_ids, hero_names)
}

fn forged_world_opening(
    forged: &engine_v2::ForgedWorldOutput,
    opening_place_name: &str,
) -> OpeningBeat {
    let title = if forged.blueprint.charter.region_name.trim().is_empty() {
        "Free Roam".to_owned()
    } else {
        forged.blueprint.charter.region_name.trim().to_owned()
    };
    let place = clean_phrase(opening_place_name);
    let narration = if forged.opening_narration.trim().is_empty() {
        format!(
            "You arrive at {place} in {title}. {}",
            forged.blueprint.charter.unmistakable_wonder.trim()
        )
    } else {
        forged.opening_narration.trim().to_owned()
    };
    let plate_atmosphere = if forged.region_look.trim().is_empty() {
        forged.blueprint.charter.unmistakable_wonder.clone()
    } else {
        forged.region_look.clone()
    };
    let mut cards = Vec::with_capacity(3);
    if let Some(first_npc) = forged.blueprint.cast.iter().find(|c| {
        c.kind == df_knowledge::memory::EntityKind::Npc
            && c.location_id.as_deref() == Some(forged.opening_place_id.as_str())
    }) {
        cards.push(SuggestedLine {
            label: format!("Speak with {}", first_npc.display_name),
            line: format!(
                "I step over to {} and ask what is stirring trouble here today.",
                first_npc.display_name
            ),
            thing: None,
        });
    }
    if let Some(first_exit) = forged
        .places
        .first()
        .and_then(|place_spec| place_spec.exits.first())
    {
        cards.push(SuggestedLine {
            label: clean_phrase(&first_exit.label),
            line: format!(
                "I head along {} to see who is active there.",
                lowercase_leading_article(&first_exit.label)
            ),
            thing: None,
        });
    }
    while cards.len() < 3 {
        let fallback = match cards.len() {
            0 => SuggestedLine {
                label: "Survey the surroundings".to_owned(),
                line: format!("I take in the sights, exits, and wary faces around {place}."),
                thing: None,
            },
            1 => SuggestedLine {
                label: "Ask about local news".to_owned(),
                line: "I approach the nearest local worker and ask what has the district on edge."
                    .to_owned(),
                thing: None,
            },
            _ => SuggestedLine {
                label: "Check the local notices".to_owned(),
                line: "I look over any posted notices, faction marks, or signs of trouble nearby."
                    .to_owned(),
                thing: None,
            },
        };
        cards.push(fallback);
    }
    let asking = Asking {
        kind: AskKind::Line,
        prompt: format!("{place} stirs around you. Where do you begin?"),
        cards,
        note: (!forged.blueprint.charter.active_tension.trim().is_empty())
            .then(|| forged.blueprint.charter.active_tension.clone()),
    };
    OpeningBeat {
        title,
        place,
        total_scenes: u16::try_from(forged.places.len().max(1)).unwrap_or(1),
        narration,
        plate_atmosphere,
        asking,
    }
}

fn free_roam_opening(hero_names: &[String]) -> OpeningBeat {
    let title = "Free Roam".to_owned();
    let place = "Lantern Crossroads".to_owned();
    let party_intro = match hero_names {
        [] => "You stand together".to_owned(),
        [solo] => format!("{solo} stands"),
        many => format!("{} gather", join_prose_list(many)),
    };
    let narration = format!(
        "Amber lanternlight cuts through the cool morning mist at Lantern Crossroads, where \
         merchants unlatch canvas stalls beside the warm stone doorway of the Wayfarer's Rest. \
         {party_intro} near the weathered timber charter board as town bells chime the hour and \
         the cobbled road winds onward toward the hills."
    );
    let plate_atmosphere = "Morning mist curling over wet cobblestones of a lively walled \
        medieval market crossroads at dawn, warm amber street lanterns glowing beside a stone \
        tavern doorway, timber notice board, canvas market stalls, distant hills beyond a stone \
        gate."
        .to_owned();
    let asking = Asking {
        kind: AskKind::Line,
        prompt: "Lantern Crossroads wakes around you. Where do you begin?".to_owned(),
        cards: vec![
            SuggestedLine {
                label: "Step into the Wayfarer's Rest".to_owned(),
                line: "I push open the tavern door and listen for local rumours over a warm mug."
                    .to_owned(),
                thing: None,
            },
            SuggestedLine {
                label: "Inspect the charter board".to_owned(),
                line: "I walk over to the timber charter board to read the newest postings and \
                       bounties."
                    .to_owned(),
                thing: None,
            },
            SuggestedLine {
                label: "Stroll the market lane".to_owned(),
                line: "I weave through the waking market stalls and ask a merchant what news \
                       arrived with the dawn caravans."
                    .to_owned(),
                thing: None,
            },
        ],
        note: None,
    };
    OpeningBeat {
        title,
        place,
        total_scenes: 1,
        narration,
        plate_atmosphere,
        asking,
    }
}

fn story_mode_opening(story: Option<Story>) -> OpeningBeat {
    match story {
        Some(plotted) => {
            let title = if plotted.title.trim().is_empty() {
                "New Adventure".to_owned()
            } else {
                plotted.title.clone()
            };
            let total_scenes = u16::try_from(plotted.scenes.len().max(1)).unwrap_or(1);
            let first_scene = plotted.scenes.first();
            let place = first_scene
                .map(|scene| scene.place.clone())
                .unwrap_or_else(|| "Opening Scene".to_owned());
            let narration = compose_opening_narration(&plotted, first_scene);
            let plate_atmosphere = first_scene
                .map(|scene| {
                    if scene.dressing.is_empty() {
                        plotted.hook.clone()
                    } else {
                        format!(
                            "Key details visible in the scene: {}.",
                            scene.dressing.join(", ")
                        )
                    }
                })
                .unwrap_or_else(|| plotted.hook.clone());
            let asking = opening_ask_for_story(&plotted, first_scene);
            OpeningBeat {
                title,
                place,
                total_scenes,
                narration,
                plate_atmosphere,
                asking,
            }
        }
        None => {
            let title = "New Adventure".to_owned();
            let place = "Opening Scene".to_owned();
            let narration = "Morning mist clings to the cobblestones beyond the walled town \
                gate as your party steps into the square and the first bells ring."
                .to_owned();
            let plate_atmosphere = "Atmospheric walled fantasy town square at dawn, lantern \
                glow, cobblestones, stone archways and market roofs."
                .to_owned();
            let asking = fallback_opening_ask(&title);
            OpeningBeat {
                title,
                place,
                total_scenes: 1,
                narration,
                plate_atmosphere,
                asking,
            }
        }
    }
}

fn clean_phrase(raw: &str) -> String {
    raw.trim()
        .trim_end_matches(['.', '!', '?', ',', ';', ':'])
        .trim()
        .to_owned()
}

fn lowercase_leading_article(raw: &str) -> String {
    let cleaned = clean_phrase(raw);
    for (prefix, replacement) in [("The ", "the "), ("An ", "an "), ("A ", "a ")] {
        if let Some(rest) = cleaned.strip_prefix(prefix) {
            return format!("{replacement}{rest}");
        }
    }
    cleaned
}

fn with_definite_article(raw: &str) -> String {
    let cleaned = clean_phrase(raw);
    let lower = cleaned.to_ascii_lowercase();
    if lower.starts_with("the ") || lower.starts_with("a ") || lower.starts_with("an ") {
        lowercase_leading_article(&cleaned)
    } else if lower.starts_with("your ") || lower.starts_with("our ") || lower.starts_with("my ") {
        cleaned
    } else {
        format!("the {cleaned}")
    }
}

fn strip_leading_article(raw: &str) -> String {
    let cleaned = clean_phrase(raw);
    for prefix in ["The ", "the ", "An ", "an ", "A ", "a "] {
        if let Some(rest) = cleaned.strip_prefix(prefix) {
            return rest.trim_start().to_owned();
        }
    }
    cleaned
}

fn join_prose_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [first, second] => format!("{first} and {second}"),
        [head @ .., last] => format!("{}, and {last}", head.join(", ")),
    }
}

fn compose_opening_narration(story: &Story, first_scene: Option<&StoryScene>) -> String {
    let mut lines = Vec::new();
    if let Some(scene) = first_scene {
        let place = with_definite_article(&scene.place);
        if scene.dressing.is_empty() {
            lines.push(format!("You arrive at {place}."));
        } else {
            let props: Vec<String> = scene
                .dressing
                .iter()
                .take(3)
                .map(|prop| lowercase_leading_article(prop))
                .collect();
            let prop_list = join_prose_list(&props);
            lines.push(format!("At {place}, you take in {prop_list}."));
        }
    }
    if !story.hook.trim().is_empty() {
        lines.push(story.hook.trim().to_owned());
    }
    lines.join(" ")
}

fn opening_ask_for_story(story: &Story, first_scene: Option<&StoryScene>) -> Asking {
    let place = first_scene
        .map(|scene| with_definite_article(&scene.place))
        .unwrap_or_else(|| "the square".to_owned());
    let first_prop_noun = first_scene
        .and_then(|scene| scene.dressing.first())
        .map(|prop| strip_leading_article(prop));
    let lead_npc = story.characters.first();

    let mut cards = Vec::with_capacity(3);
    if let Some(npc) = lead_npc {
        cards.push(SuggestedLine {
            label: format!("Speak with {}", npc.name),
            line: format!(
                "I step up to {} and ask what really happened here.",
                npc.name
            ),
            thing: None,
        });
    }
    let (inspect_label, inspect_line) = match first_prop_noun {
        Some(noun) if !noun.is_empty() => (
            format!("Inspect the {noun}"),
            format!("I move closer to examine the {noun} for anything out of place."),
        ),
        _ => (
            "Inspect your surroundings".to_owned(),
            "I move closer to examine my surroundings for anything out of place.".to_owned(),
        ),
    };
    cards.push(SuggestedLine {
        label: inspect_label,
        line: inspect_line,
        thing: None,
    });
    cards.push(SuggestedLine {
        label: "Scan the crowd for trouble".to_owned(),
        line: format!(
            "I hang back at the edge of {place} and watch who seems too eager or too quiet."
        ),
        thing: None,
    });

    Asking {
        kind: AskKind::Line,
        prompt: format!("You stand in {place}. What do you do first?"),
        cards,
        note: first_scene.map(|scene| scene.danger.clone()),
    }
}

fn fallback_opening_ask(title: &str) -> Asking {
    Asking {
        kind: AskKind::Line,
        prompt: format!("{title} begins. What do you do first?"),
        cards: vec![
            SuggestedLine {
                label: "Survey the scene".to_owned(),
                line: "I take a careful look around and note the nearest exits and faces."
                    .to_owned(),
                thing: None,
            },
            SuggestedLine {
                label: "Ask a local what's happening".to_owned(),
                line: "I approach the nearest bystander and ask what has everyone on edge."
                    .to_owned(),
                thing: None,
            },
            SuggestedLine {
                label: "Keep watch".to_owned(),
                line: "I keep a hand near my gear and watch the shadows for trouble.".to_owned(),
                thing: None,
            },
        ],
        note: None,
    }
}

#[cfg(test)]
mod narrative_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_premise_embeds_session_zero_and_lines_veils() {
        let director = NarrativeDirector::new();
        director.set_constraints(SessionZeroConstraints {
            humour: 1,
            violence: "Implied".to_owned(),
            novice_help: true,
            lines: vec!["spiders".to_owned()],
            veils: vec!["torture".to_owned()],
        });
        let premise = director.build_premise(StoryBrief {
            setting: "Medieval Fantasy",
            tone: "Heroic",
            story_focus: "Mystery & Intrigue",
            narration_style: "Cinematic",
            narrative_freedom: 80,
            exploration_depth: 75,
            story_direction: "Find the missing floodgate key.",
        });
        assert!(premise.contains("Medieval Fantasy"));
        assert!(premise.contains("Humour: a little"));
        assert!(premise.contains("Violence: Implied."));
        assert!(premise.contains("Hard lines (NEVER include): spiders."));
        assert!(premise.contains("Veils (keep strictly off-screen): torture."));
        assert!(premise.contains("Find the missing floodgate key."));
    }

    #[test]
    fn fallback_opening_ask_offers_three_cards() {
        let ask = fallback_opening_ask("The Key Beneath the Current");
        assert_eq!(ask.kind, AskKind::Line);
        assert_eq!(ask.cards.len(), 3);
        assert!(ask.prompt.contains("The Key Beneath the Current"));
    }
}
