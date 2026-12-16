//! Async two-tier character expression & talking strip pipeline (Phase 3B).
//!
//! Generates up to 14 three-panel full-body strips (42 normalized RGBA pose frames) per character
//! without blocking Look Studio lock-in or gameplay:
//! - **Tier 1 (`6` strips = `18` poses):** `"talking"`, `"joy"`, `"irritation"`, `"fear"`,
//!   `"sadness"`, `"surprise"` — generated immediately after lock-in with high priority, persisting
//!   the manifest atomically after each strip so poses appear live as soon as they finish.
//! - **Tier 2 (`8` strips = `24` poses):** `"trust"`, `"pride"`, `"amusement"`, `"attraction"`,
//!   `"disgust"`, `"embarrassment"`, `"affection"`, `"jealousy"` — generated in the background
//!   while playing unless `tier1_only` is requested.
//!
//! Together, Tier 1 and Tier 2 cover all 13 closed emotions in
//! [`df_content::persona::emotion::DEFAULT_EMOTIONS`] plus `"talking"`. Every image generation
//! call flows through the shared metered [`crate::imagegen::ImageGenerator`] (`SessionSpendLedger` + dev safety).

mod cues;
mod island_filter;
mod manifest;
mod npc_stage;
mod pipeline;
mod strip;

pub use self::cues::{
    EXPRESSION_DAMAGE_HEAVY_KEY, EXPRESSION_DAMAGE_LIGHT_KEY, EXPRESSION_TALKING_KEY, TIER_1_KEYS,
    TIER_2_KEYS, fallback_mood_key, variation_cues_for,
};
pub use self::island_filter::{
    filter_detached_edge_islands_png, remove_detached_edge_islands_rgba,
};
pub use self::manifest::{
    EXPRESSION_MANIFEST_FILE, EXPRESSION_MANIFEST_SCHEMA_VERSION, EXPRESSIONS_DIRECTORY,
    ExpressionManifest, ExpressionSetEntry, ExpressionSetStatus, actor_expressions_dir,
    actor_expressions_manifest_path, expression_frame_file_name, expression_frame_relative_path,
    hero_actor_key, is_valid_actor_key, load_expression_manifest, save_expression_manifest,
};
pub use self::npc_stage::ensure_actor_damage_pose;
pub use self::pipeline::{
    DEFAULT_EXPRESSION_CONCURRENCY, ExpressionTriggerOutcome, HERO_EXPRESSIONS_VARIABLE,
    HeroExpressionPipeline,
};
