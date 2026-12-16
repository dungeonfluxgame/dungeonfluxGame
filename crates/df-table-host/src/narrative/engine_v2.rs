//! Narrative Engine v2 integration core for `df-table-host`.
//!
//! Unifies bi-temporal fact/entity/history memory (`df_knowledge::memory`) with the pure narrative
//! runtime (`df_narrative::engine`), providing:
//! - atomic local JSON persistence (`story-memory.json` + `story-runtime-v2.json`) and rewind,
//! - 100% lossless ingestion from plotted [`crate::persona::story::Story`] records and dynamic
//!   Grounded-Wonder World Forge,
//! - prefix-stable, audience-isolated Pass-1 Director and Pass-2 NPC Context Pack builders,
//! - non-blocking async Canon Harvester and rolling Entity Dossier compaction,
//! - targeted fast semantic verification for secret/failed-roll turns, and
//! - structured Battle Aftermath writeback into facts, entities, and `WorldAtlas`.

mod atlas_sync;
mod context;
mod dossier;
mod forge;
mod forge_fallback;
mod forge_schema;
mod harvester;
mod memory_commit;
mod state;
mod story_seed;
mod tts_expression;
mod verifier;

pub use self::atlas_sync::{
    BattleAftermathInput, BattleHeroWound, BattleNpcFate, apply_battle_aftermath,
    build_atlas_from_forged_world, sync_schedule_moves_to_atlas,
};
pub(crate) use self::context::{Pass1ContextInput, build_pass1_v2_facts};
pub use self::context::{
    Pass2NpcContextInput, build_pass2_v2_npc_facts, build_safe_fallback_for_npc,
    sanitize_narration_for_npc,
};
pub use self::dossier::{compact_due_dossiers_deterministic, spawn_dossier_compactor};
#[cfg(test)]
pub(crate) use self::forge::parse_forged_world_output;
pub use self::forge::{
    ForgedExitSpec, ForgedPlaceSpec, ForgedWorldOutput, build_dynamic_world_forge_prompt,
    forge_world_for_free_roam, forge_world_with_route,
};
pub use self::forge_fallback::deterministic_grounded_wonder_world;
pub use self::harvester::{
    AssertionMode, HarvestTurnInput, harvest_turn_canon_with_route, spawn_canon_harvester,
};
pub use self::memory_commit::{
    WitnessedBeatInput, canonical_npc_id, commit_harvested_facts, ensure_npc_entity,
    ensure_npc_entity_from_scene, record_v2_witnessed_beat, sync_hero_entities_location,
};
pub use self::state::{
    HeroSnapshot, NarrativeV2Cause, NarrativeV2Error, NarrativeV2State, STORY_MEMORY_FILE,
    STORY_RUNTIME_V2_FILE,
};
pub use self::story_seed::{
    entity_card_from_hero_snapshot, infer_character_scene_id, seed_v2_from_plotted_story,
    story_scene_atlas_id,
};
pub(crate) use self::tts_expression::{
    is_expressive_tts_enabled, resolve_narration_tts_expression, resolve_npc_tts_expression,
};
pub use self::verifier::{
    SemanticVerdict, VerifyTurnInput, verify_turn_semantics, verify_turn_semantics_with_route,
};
