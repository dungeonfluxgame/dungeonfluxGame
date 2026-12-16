//! The creation machine on the dev host (`planning/phone-and-creation.md` P2, P3): each seated
//! seat builds its hero from the species and class its look-studio hero was started with, the
//! rules (`df_rules::hero`) derive every number, the seat's Ready in the lobby is its submitted
//! build, and starting play hands one sheet per hero on, in the shape the check judge reads.
//!
//! Reading order: `rules` (the machine's rules port over `df-rules`, and the check profile of a
//! sheet), `srd` (the SRD content files the rules are installed from at startup), `request`
//! (the typed refusal and the dev routes' values), `store` (the saved record),
//! `view` (what a phone is shown), `desk` (the steps and the `CREATION` lines), `vitals` (a built
//! hero's live state), `cast` (a hero casting a spell), `routes` (a seat's routes on both
//! listeners and the loopback dev routes), `format` and `cli` (the `creation` verbs). Every step
//! writes `CREATION` lines: `transition`, `derived`, `started`, `refused`. A line names seats, hero
//! ids, states, slots and counts, never a name.
mod cast;
#[cfg(feature = "dev-surfaces")]
pub mod cli;
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) mod cli;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod desk;
pub mod expressions;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod format;
pub mod model_3d;
pub mod narrative_magic;
pub mod request;
pub mod rig_fit;
#[cfg(feature = "dev-surfaces")]
pub mod routes;
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) mod routes;
pub mod rules;
pub mod srd;
mod store;
mod view;
mod vitals;

pub use self::cast::{CastError, CastOutcome};
pub(crate) use self::cast::{cast_spell_from, require_cast_consumer};
#[cfg(feature = "dev-surfaces")]
pub use self::cli::{CREATION_USAGE, CreationCliError, CreationCommand, parse, run};
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) use self::cli::{CREATION_USAGE, CreationCliError, CreationCommand, parse, run};
#[cfg(feature = "dev-surfaces")]
pub(crate) use self::desk::seed_starter_build;
pub use self::desk::{HeroSheetSummary, hero_summaries, hero_summary};
pub(crate) use self::desk::{
    StartClaim, claim_start, end_launch, hero_sheet, intent_party, mark_committed, party_matches,
    picker, ready_bound, ready_waits, reconcile_lobby, release_seat, release_start,
    reopen_after_unready, seat_error, sheet_file, start_claimed, start_committed,
    start_intent_stale, start_play,
};
pub use self::expressions::{
    EXPRESSION_TALKING_KEY, ExpressionManifest, ExpressionSetEntry, ExpressionSetStatus,
    ExpressionTriggerOutcome, HeroExpressionPipeline, TIER_1_KEYS, TIER_2_KEYS,
    actor_expressions_dir, actor_expressions_manifest_path, fallback_mood_key, hero_actor_key,
    load_expression_manifest, save_expression_manifest, variation_cues_for,
};
pub use self::model_3d::{
    BattleModelCause, BattleModelError, BattleModelPort, FakeBattleModelAdapter,
    FalBattleModelAdapter, HeroModelPipeline, HeroModelStatus, HeroModelStatusRecord,
    TriggerOutcome, hero_glb_path, hero_model_status, hero_status_path, hero_tpose_paths,
};
pub use self::narrative_magic::{
    HeroFeatureSnapshot, HeroMagicSnapshot, HeroPreparedSpellSnapshot, HeroSpellSlotSnapshot,
    LAY_ON_HANDS, NarrativeMagicAction, NarrativeMagicOutcome, collect_hero_magic_facts,
    collect_hero_magic_snapshot, execute_narrative_magic_action, narrative_magic_action_schema,
    parse_spell_duration_minutes, resolve_phone_cast_healing, timed_spell_duration_minutes,
};
pub use self::rig_fit::{
    FakeRigFitAdvisor, RigAdvisorCause, RigAdvisorError, RigAdvisorRequest, RigFitAdvisor,
    RigFitAdvisorKind, RigFitLimits, RigFitState, RigFitSummary, TextRigFitAdvisor, fit_hero_rig,
    hero_model_plays_rigged, hero_rig_fit, hero_rig_fit_path, rig_fit_advisor_from_environment,
    rig_fit_advisor_from_settings,
};
pub use self::rules::{HeroRules, hero_profile};
pub use self::view::sheet_view;
pub(crate) use self::vitals::{
    KitOutcome, give_kit_again, hydrate_document_from_hero_states, hydrate_missing_hero_inventory,
    restore_vitals,
};
pub use self::vitals::{apply_vitals, hero_gear, hero_vitals};

#[cfg(all(test, feature = "dev-surfaces"))]
mod cast_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod creation_tests;
#[cfg(test)]
mod expressions_tests;
#[cfg(test)]
mod model_3d_tests;
#[cfg(test)]
mod narrative_magic_tests;
#[cfg(test)]
mod rig_fit_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod vitals_tests;
