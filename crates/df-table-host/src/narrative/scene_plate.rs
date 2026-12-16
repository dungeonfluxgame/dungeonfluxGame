//! Live TV scene-plate rendering, continuity, cancellation, and background SAM3 scanning for
//! opening scenes and Storyteller turns (`ALPHA-019`, `ALPHA-036`, `ALPHA-040`, `ALPHA-043`,
//! `ALPHA-045`).
//!
//! Uses DungeonFlux's house photography style (`BriefStyle::default()`), hero visual descriptions
//! from `assets/playground/look/studio.json` (`LookStudio::locked_look`), seated hero reference
//! sheets (`ref-*.png`, falling back to `portrait-*.png`), native OpenAI/Codex landscape framing
//! (`1536x1024`, 3:2), edit-from-previous-plate continuity when staying in the same location,
//! stale-job abort/discard on rapid scene shifts, and non-blocking SAM3 scanning on completion.

mod cache;
mod cast;
mod policy;
mod prompts;
mod render;
mod sam_regions;
mod slot;
#[cfg(test)]
mod tests;

pub use self::policy::{
    SCENE_VISUAL_STRATEGY_VARIABLE, SceneVisualStrategy, scene_visual_strategy_from_env,
    scene_visual_strategy_from_str,
};
pub(crate) use self::policy::{scene_visual_strategy_for_state, set_runtime_composition_stage};

#[cfg(test)]
pub(super) use self::cache::next_plate_media_name;
pub(super) use self::cache::{
    background_plate_cache_key, cached_plate_covers_npcs, find_cached_opening_plate,
    lighting_band_from_clock, restore_cached_plate,
};
#[cfg(test)]
pub(super) use self::cast::{
    SeatedHeroVisual, cast_sheet_position_tags, collect_cast_reference_sources,
    ensure_cast_contact_sheet, should_use_cast_sheet,
};
pub(super) use self::cast::{
    attach_hero_visual_conditions, collect_seated_hero_visuals, resolve_cast_sheet_tags,
    select_beat_inset_refs,
};
pub(super) use self::policy::{
    CameraShot, ContinuityMode, PAINTING_SCENE_TITLE, ScenePlatePolicy, UPDATING_SCENE_TITLE,
    choose_continuity_base, clock_refresh_continuity_mode, is_beat_inset_shot,
    moving_to_scene_title, native_plate_aspect, next_clock_camera_shot, parse_bool_env,
    should_break_continuity_for_action, should_render_beat_inset,
    should_render_clock_plate_for_mode, should_render_composition_plate,
    should_render_turn_plate_for_slot,
};
#[cfg(test)]
pub(super) use self::policy::{
    should_render_clock_plate, should_render_plate_with_elapsed, should_render_turn_plate,
    should_render_turn_plate_with,
};
pub(super) use self::prompts::{
    BackgroundPlatePromptInput, BeatInsetPromptInput, RoomPlatePromptInput, TurnPlatePromptInput,
    build_beat_inset_prompt, build_composition_background_prompt,
    build_composition_background_prompt_with_direction, build_opening_plate_prompt_with_clock,
    build_room_plate_prompt_with_context, build_turn_plate_prompt_with_context,
    concise_inset_caption, resolve_lua_scene_plate_direction,
};
#[cfg(test)]
pub(super) use self::prompts::{
    HOUSE_EYE_LINE_DIRECTION, HOUSE_POSTURE_DIRECTION, MAXIMUM_HERO_INLINE_CHARS,
    MAXIMUM_SCENE_PROMPT_CHARS, build_opening_plate_prompt, build_room_plate_prompt,
    build_room_plate_prompt_with_conditions, build_turn_plate_prompt,
    build_turn_plate_prompt_with_conditions,
};
#[cfg(test)]
pub(super) use self::render::MAXIMUM_NPC_PORTRAITS_PER_TURN;
pub(super) use self::render::{
    BackgroundPlateOptions, BeatInsetRenderSpec, PlateRenderSpec, SCENE_PLATE_TIMEOUT,
    spawn_beat_inset_render, spawn_missing_npc_portraits, spawn_scene_plate_render,
    spawn_scene_plate_render_for_strategy, spawn_scene_plate_render_with_title,
};
#[cfg(test)]
pub(super) use self::sam_regions::build_identify_candidates;
pub(super) use self::sam_regions::{find_speaker_in_backdrop, quiet_anchored_bubbles_changes};
pub(super) use self::slot::PlateSlot;
