//! Live bridge wiring `df-world` and `df-experience` into `df-table-host` story turns.
//!
//! Translates a [`Story`](super::story::Story)'s persisted [`WorldExperienceState`] into a
//! validated canonical `df_model::checkpoint::Checkpoint`, evaluates:
//! - `df_world::select_due_events` for scheduled world events due at the target logical tick,
//! - `df_world::stage_schedule_advancement` for off-screen NPC location movements,
//! - `df_world::stage_environmental_delta` for scene environmental condition transitions,
//! - `df_experience::window::ActivityWindow`, `df_experience::cooldown::RefusalMemory`, and
//!   `df_experience::spotlight::recommend` for voluntary seat spotlight fairness, and
//! - `df_experience::pacing::recommend` for macro story pacing suggestions.
//!
//! Everything here is pure and deterministic: no wall-clock reads, no I/O, and no string or
//! keyword gameplay matching.

mod checkpoint;
mod eval;
mod types;

#[cfg(test)]
mod tests;

pub use self::types::WorldExperienceState;
#[cfg(test)]
pub use self::types::{StoryEnvDelta, StoryWorldEvent};

pub(crate) use self::eval::{
    WorldExperienceToggles, advance_world_experience_with_toggles, prompt_cue_json,
    prompt_cue_json_for_state, set_macro_pacing_enabled, set_spotlight_fairness_enabled,
    set_world_experience_ticks_enabled,
};
pub(crate) use self::types::BEAT_DURATION_TICKS;
