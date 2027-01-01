//! Single shared Narrative Engine director (`NarrativeDirector`) for `df-table-host`.
//!
//! Coordinates story plotting (`crate::persona::story::plot_from_setup`), Session Zero + Lines &
//! Veils guardrails from the Game Launcher / Session Setup, opening-scene realization on `/tv`,
//! party persona binding + opening Act asks on `/play`, and typed musical impulses to
//! `crate::tempo::TempoDirector`.

mod clock_ticker;
pub mod engine_v2;
#[cfg(test)]
mod engine_v2_tests;
pub(crate) mod lua_runtime;
#[cfg(test)]
mod lua_runtime_tests;
mod music_table;
mod opening;
mod plotting;
pub(crate) mod prewarm;
#[cfg(test)]
mod prewarm_tests;
mod scene_plate;
mod session_lifecycle;
pub(crate) mod story_spine;
#[cfg(test)]
mod story_spine_tests;
mod storyboard;
pub(crate) mod storybook_stage;
#[cfg(test)]
mod storybook_stage_tests;
mod turn_loop;

#[cfg(test)]
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

#[cfg(test)]
use df_playground::fixture::PlateKind;
#[cfg(test)]
use df_playground::overlay::Glyph;
#[cfg(test)]
use df_playground::scene::{ImageSlot, SceneChange};
use df_playground::scene::{StoryboardInset, VisualDisplayMode};
#[cfg(test)]
use df_playground::seat::wire::AskKind;
use df_playground::seat::wire::StoryDraft;
use tokio::sync::watch;
use tokio::task::JoinHandle;

pub(crate) use self::clock_ticker::WorldClockPhase;
pub(crate) use self::music_table::emit_tempo_signal;
pub use self::music_table::{
    ADVENTURE_MUSIC_PREPARE_ENV, ADVENTURE_MUSIC_TABLE_ENV, ADVENTURE_MUSIC_TABLE_FILE, MusicMood,
    NarrativeSignal,
};
#[cfg(test)]
pub(crate) use self::music_table::{load_adventure_music_table, parse_adventure_music_prepare};
pub use self::opening::STORY_STINGER_MEDIA;
pub(crate) use self::opening::{OPENING_BACKDROP, clean_phrase, sanitize_atlas_id};
#[cfg(test)]
use self::opening::{atlas_from_story, fallback_opening_ask};
pub(crate) use self::plotting::NPC_ID_RULE;
pub use self::plotting::{
    NARRATIVE_PLOT_MODEL, NarrativePlotStatus, SessionZeroConstraints, StoryBrief,
};
#[cfg(test)]
use self::scene_plate::CameraShot;
pub(crate) use self::scene_plate::set_runtime_composition_stage;
pub use self::scene_plate::{
    SCENE_VISUAL_STRATEGY_VARIABLE, SceneVisualStrategy, scene_visual_strategy_from_env,
    scene_visual_strategy_from_str,
};
use self::story_spine::StorySpineState;
pub(crate) use self::story_spine::{clear_story_spine, generate_location_town_dossier};
pub(crate) use self::storyboard::sync_storyboard_to_tv;
use self::turn_loop::DmSessionHandle;
use crate::state::AppState;
#[cfg(test)]
use crate::world::atlas::WorldAtlas;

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
    /// Explicit state machine governing when the dilated real-time world clock may tick.
    world_clock_phase: WorldClockPhase,
    /// Dynamic time-dilation pace mode (`"heavy_interaction"` = 30m/hr, `"high_pace"` = 15m/hr).
    clock_pace_mode: Option<String>,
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
    pool_empty_badge_active: std::sync::atomic::AtomicBool,
}

impl NarrativeDirector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Atomically updates the TV session-pool-empty badge guard and returns `true` only when the
    /// visibility state actually changed so repeated `InsufficientPool` refusals never spam UI
    /// updates.
    pub(crate) fn swap_pool_empty_badge(&self, active: bool) -> bool {
        self.pool_empty_badge_active
            .swap(active, std::sync::atomic::Ordering::AcqRel)
            != active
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

    /// Returns the active TV plate rendering banner label (`"Painting the scene..."` or
    /// `"Updating the scene..."`) while a live scene-plate render is in flight (`ALPHA-066`).
    pub(crate) fn active_plate_indicator(&self) -> Option<&'static str> {
        let guard = self.lock();
        let handle = guard.dm_session.as_ref()?;
        handle.plate_slot().active_indicator()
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
