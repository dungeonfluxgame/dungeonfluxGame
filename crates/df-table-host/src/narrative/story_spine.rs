//! Server-only Campaign Spine, authoritative `WorldClock`, persistent `CharacterLedger`,
//! append-only `ActionChronicle`, and anti-stalling `PacingGuard` (`ALPHA-156`, `ALPHA-111`).
//!
//! Persists atomically to `<players_dir>/story-spine.json`. Hidden Storyteller secrets
//! (`CampaignSpine` premise, antagonist, central mystery, stakes, unreached milestones,
//! multi-POV `location_plans`, and temporal `cast_schedule`) are strictly server-only: they are
//! injected ONLY into Pass-1 Storyteller facts / server-side pre-warming and NEVER into
//! `live-state.json`, player views, Clue Board notes, or Pass-2 NPC epistemic prompts.
//!
//! Public environmental truth (`WorldClock`) flows to Pass-1 Storyteller, Pass-2 NPCs,
//! `scene_plate.rs` lighting cues, and 3D battle lighting hints. NPC-witnessed memory hints for
//! Pass-2 include ONLY `ActionRecord`s where that exact NPC participated.

use std::sync::atomic::AtomicU64;

mod badges;
mod bootstrap;
mod clock;
mod dossier;
mod pacing;
mod persistence;
mod schedule;
mod schemas;
mod selectors;
pub(crate) mod text_util;
mod turn_updates;
mod types;

const SPINE_SCOPE: &str = "narrative_spine";
static NEXT_SPINE_OPERATION: AtomicU64 = AtomicU64::new(1);

pub(crate) use self::badges::{
    set_pool_empty_badge, set_world_clock_badge, set_world_updating_badge,
};
pub(super) use self::bootstrap::{
    SPINE_TURN_WAIT_CAP, bootstrap_campaign_spine, bootstrap_retroactive_spine, session_zero_json,
};
pub(crate) use self::bootstrap::{
    STORYTELLER_MODEL_VARIABLE, storyteller_route, storyteller_route_with_override,
};
pub(crate) use self::clock::{
    DayPeriod, MAXIMUM_TIME_ADVANCE_MINUTES, MAXIMUM_WEATHER_CHARS, WorldClock, WorldTimestamp,
};
pub(crate) use self::dossier::generate_location_town_dossier;
#[cfg(test)]
pub(super) use self::pacing::PacingGuard;
pub(crate) use self::pacing::{PacingAdvance, PacingDirective};
pub(crate) use self::persistence::{clear_story_spine, load_story_spine, save_story_spine};
#[cfg(test)]
pub(super) use self::schedule::{
    CastScheduleEntry, CastScheduleRole, MAXIMUM_CAST_SCHEDULE_ENTRIES, MAXIMUM_PLANNED_LOCATIONS,
    MAXIMUM_POVS_PER_LOCATION,
};
pub(crate) use self::schedule::{
    LocationLightingMode, LocationPlan, LocationPov, PREWARM_LOOKAHEAD_MINUTES, PrewarmPlan,
};
#[cfg(test)]
pub(super) use self::schemas::campaign_spine_bootstrap_schema;
pub(crate) use self::schemas::spine_delta_schema;
pub(crate) use self::selectors::{
    MAXIMUM_NPC_MEMORY_ACTIONS, MAXIMUM_PROMPT_HERO_DEEDS, build_action_history_lines,
    build_character_ledger_json, select_npc_participated_actions,
};
#[cfg(test)]
pub(super) use self::selectors::{select_relevant_actions, select_relevant_npcs};
pub(super) use self::text_util::{non_empty_or, trimmed_non_empty};
pub(crate) use self::text_util::{normalize_obstacle_key, truncate_chars};
#[cfg(test)]
pub(super) use self::turn_updates::MAXIMUM_ACTION_CHRONICLE;
pub(crate) use self::turn_updates::{apply_spine_turn_updates, push_action_record};
pub(crate) use self::types::{
    ActPhase, ActionRecord, CampaignSpineDelta, MilestoneStatus, NpcCanonEntry, NpcCanonStatus,
    NpcDisposition, StorySpineState,
};
#[cfg(test)]
pub(super) use self::types::{
    ActionOutcome, ActionTag, AntagonistProfile, CampaignMilestone, CampaignSpine,
    HeroLedgerUpdate, NpcCanonUpdate,
};
