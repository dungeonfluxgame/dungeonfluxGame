//! Deterministic Storybook Stage composition & expression pose resolver (Phase 4B).
//!
//! Resolves each staged actor's active full-body pose from their persisted [`ExpressionManifest`]
//! (cycling `"talking"` frames across `speech_beat` while speaking, otherwise selecting the
//! server-authoritative `dominant_emotion` with Tier-2 -> Tier-1 fallback, and finally falling
//! back to `fallback_picture`) and computes balanced storybook two-shot / ensemble screen slots
//! with facing, foreground speaker emphasis, and presentational `fields` matching
//! `df-playground/src/figure.rs`.
//!
//! Pure server-side stage composition: never performs string/keyword gameplay decisions and never
//! panics on external or incomplete inputs.

#![allow(
    dead_code,
    reason = "Phase 4B storybook stage resolver for stage-sync and tests"
)]

mod canvas_sync;
mod css_sync;
mod disguise;
mod layout;
mod live_sync;
mod sam_mask;
#[cfg(test)]
mod tests;
mod types;

pub(in crate::narrative) use self::live_sync::sync_live_storybook_stage;
pub(crate) use self::types::{STORYBOOK_SAM_MODEL, npc_actor_key, storybook_element_id};

#[cfg(test)]
pub(crate) use self::canvas_sync::sync_storybook_stage_to_canvas;
#[cfg(test)]
pub(in crate::narrative) use self::css_sync::parse_show_stage_nameplates_lua;
#[cfg(test)]
pub(crate) use self::disguise::{
    is_actor_disguised, set_actor_disguised, visual_condition_indicates_disguise,
};
#[cfg(test)]
pub(crate) use self::layout::{
    has_transparent_corners, resolve_actor_pose_from_manifest, resolve_storybook_stage,
    resolve_storybook_stage_with_lua,
};
#[cfg(test)]
pub(crate) use self::types::{
    HERO_STAGE_MAX_X, HERO_STAGE_MIN_X, LISTENER_STAGE_SCALE, LISTENER_STAGE_Y, NPC_STAGE_MAX_X,
    NPC_STAGE_MIN_X, SINGLE_ACTOR_CENTER_X, SPEAKER_STAGE_SCALE, SPEAKER_STAGE_Y, StageSide,
    StagedActorInput, StagedFigurePlacement, compute_character_scale_pct,
    stage_percent_to_canvas_position,
};
