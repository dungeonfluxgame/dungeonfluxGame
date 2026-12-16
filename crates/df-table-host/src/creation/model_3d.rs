//! Async two-stage hero 3D model creation pipeline (`ALPHA-154`):
//!
//! 1. **Stage 1 — Front + Back T-Pose Turnaround:** Uses the shared metered
//!    [`ImageGenerator`](crate::imagegen::ImageGenerator) to produce `tpose-front-<hero_id>.png`
//!    and `tpose-back-<hero_id>.png` (`2:3`, neutral studio backdrop, unarmed hands) anchored to
//!    the hero's locked Look Studio reference sheet and headshot.
//! 2. **Stage 2 — Multiview 3D Mesh + Pure-Rust `+X -> +Z` Alignment + Mixamo Auto-Rig:** Calls a
//!    swappable [`BattleModelPort`] (production [`FalBattleModelAdapter`] or deterministic
//!    [`FakeBattleModelAdapter`]), reserves and commits every external call through
//!    [`crate::spend::SessionSpendLedger`] with
//!    [`ModelKind::Model3d`](df_commerce::margin::ModelKind::Model3d), normalizes orientation via
//!    [`df_rig::turn_glb_y`] (falling back to [`df_rig::rotate_glb_root_nodes_y`]), and writes
//!    `<players_dir>/models/hero-<id>.glb` + `hero-<id>.status.json` atomically.
//! 3. **Rig fit:** a rigged model is fitted into the standard skeleton before it is stored
//!    ([`super::rig_fit`]): by its structure, else by a
//!    [`RigFitAdvisor`](super::rig_fit::RigFitAdvisor)'s checked proposal, else it is kept as it
//!    came and the status says the fit fell back.
//!
//! Never blocks Look Studio lock-in or gameplay: disabled ports, pool refusals, or provider
//! failures are logged (`HERO_3D ...`) and recorded in the status sidecar while combat uses the
//! instant cutout standee fallback (`ALPHA-153`).

mod fal;
mod pipeline;
mod port;
mod status;
mod tpose;

pub use self::fal::{FalBattleModelAdapter, FalBattleModelConfig};
pub use self::pipeline::HeroModelPipeline;
pub use self::port::{
    BATTLE_3D_MODELS_ENABLED_VARIABLE, BATTLE_3D_MODELS_VARIABLE, BATTLE_3D_RIGGING_VARIABLE,
    BattleModelCause, BattleModelError, BattleModelFuture, BattleModelPort,
    DisabledBattleModelAdapter, FAL_API_KEY_VARIABLE, FAL_KEY_FALLBACK_VARIABLE,
    FAL_KEY_STANDARD_VARIABLE, FakeBattleModelAdapter, MeshOutput, MeshRequest, RigOutput,
    RigRequest, battle_model_port_from_environment, battle_model_port_from_settings,
    parse_env_toggle,
};
pub use self::status::{
    HeroModelStatus, HeroModelStatusRecord, MODELS_DIRECTORY, TriggerOutcome, hero_glb_file_name,
    hero_glb_path, hero_model_status, hero_models_dir, hero_status_path, hero_tpose_back_name,
    hero_tpose_front_name, hero_tpose_paths, normalize_glb_facing, species_height_meters,
};
pub(super) use self::status::write_status_async;
