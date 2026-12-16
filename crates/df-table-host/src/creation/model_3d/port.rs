//! Swappable [`BattleModelPort`] contract, typed errors, deterministic fake/disabled adapters,
//! and environment-driven provider resolution.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use df_commerce::margin::{DEFAULT_MODEL_3D_MESH_MICRO_USD, DEFAULT_MODEL_3D_RIG_MICRO_USD};

use super::fal::{FalBattleModelAdapter, FalBattleModelConfig};

/// Primary environment variable holding the fal.ai API key for 3D hero generation.
pub const FAL_API_KEY_VARIABLE: &str = "DF_FAL_API_KEY";
/// Alternate DungeonFlux fal.ai key variable shared with battle scripts.
pub const FAL_KEY_FALLBACK_VARIABLE: &str = "DF_FAL_KEY";
/// Standard fal.ai SDK key variable fallback.
pub const FAL_KEY_STANDARD_VARIABLE: &str = "FAL_KEY";
/// Environment toggle enabling or disabling async 3D hero model generation (`true`/`false`).
pub const BATTLE_3D_MODELS_VARIABLE: &str = "DF_BATTLE_3D_MODELS";
/// Alternate toggle name accepted alongside [`BATTLE_3D_MODELS_VARIABLE`].
pub const BATTLE_3D_MODELS_ENABLED_VARIABLE: &str = "DF_BATTLE_3D_MODELS_ENABLED";
/// Environment toggle controlling optional Mixamo auto-rigging after mesh orientation (`true`).
pub const BATTLE_3D_RIGGING_VARIABLE: &str = "DF_BATTLE_3D_RIGGING";

pub(super) const TRIPO_MULTIVIEW_ENDPOINT: &str = "tripo3d/h3.5/multiview-to-3d";
pub(super) const TRIPO_SINGLE_ENDPOINT: &str = "tripo3d/h3.5/image-to-3d";
pub(super) const MESHY_RIG_ENDPOINT: &str = "fal-ai/meshy/rigging";

/// Input passed to [`BattleModelPort::generate_mesh`].
#[derive(Debug, Clone)]
pub struct MeshRequest {
    pub hero_id: u64,
    pub front_image_bytes: Vec<u8>,
    pub front_mime: String,
    pub back_image_bytes: Option<Vec<u8>>,
    pub back_mime: Option<String>,
}

/// Raw unrigged mesh returned by [`BattleModelPort::generate_mesh`].
#[derive(Debug, Clone)]
pub struct MeshOutput {
    pub glb_bytes: Vec<u8>,
    pub provider: String,
    pub model: String,
    pub supplier_micro_usd: u64,
}

/// Input passed to [`BattleModelPort::rig_character`].
#[derive(Debug, Clone)]
pub struct RigRequest {
    pub hero_id: u64,
    pub turned_glb_bytes: Vec<u8>,
    pub height_meters: f32,
}

/// Rigged GLB returned by [`BattleModelPort::rig_character`].
#[derive(Debug, Clone)]
pub struct RigOutput {
    pub glb_bytes: Vec<u8>,
    pub provider: String,
    pub model: String,
    pub supplier_micro_usd: u64,
}

/// Closed failure classification for [`BattleModelPort`] calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BattleModelCause {
    Disabled,
    InvalidConfig,
    InvalidInput,
    InsufficientPool,
    Deadline,
    Cancelled,
    ProviderStatus(u16),
    ProviderFailed,
    InvalidOutput,
    Transport,
}

impl BattleModelCause {
    /// Stable lowercase key used in audit lines and persisted failure reasons.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::InvalidConfig => "invalid_config",
            Self::InvalidInput => "invalid_input",
            Self::InsufficientPool => "insufficient_pool",
            Self::Deadline => "deadline",
            Self::Cancelled => "cancelled",
            Self::ProviderStatus(_) => "provider_status",
            Self::ProviderFailed => "provider_failed",
            Self::InvalidOutput => "invalid_output",
            Self::Transport => "transport",
        }
    }
}

/// Typed error returned by [`BattleModelPort`] adapters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BattleModelError {
    pub cause: BattleModelCause,
    pub detail: String,
}

impl BattleModelError {
    #[must_use]
    pub fn new(cause: BattleModelCause, detail: impl Into<String>) -> Self {
        Self {
            cause,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for BattleModelError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "battle 3d model generation failed ({}): {}",
            self.cause.key(),
            self.detail
        )
    }
}

impl std::error::Error for BattleModelError {}

/// Boxed future returned by [`BattleModelPort`] methods.
pub type BattleModelFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, BattleModelError>> + Send + 'a>>;

/// Swappable external-service boundary for 3D character mesh generation and Mixamo rigging.
pub trait BattleModelPort: Send + Sync {
    /// Stable adapter identifier for audit lines.
    fn name(&self) -> &'static str;

    /// Whether this adapter is configured and ready to generate 3D models.
    fn is_enabled(&self) -> bool;

    /// Whether Stage 2 should invoke [`Self::rig_character`] after pure-Rust orientation.
    fn rig_enabled(&self) -> bool {
        true
    }

    /// Estimated supplier cost in micro-USD reserved before [`Self::generate_mesh`].
    fn estimated_mesh_supplier_micro_usd(&self) -> u64 {
        DEFAULT_MODEL_3D_MESH_MICRO_USD
    }

    /// Estimated supplier cost in micro-USD reserved before [`Self::rig_character`].
    fn estimated_rig_supplier_micro_usd(&self) -> u64 {
        DEFAULT_MODEL_3D_RIG_MICRO_USD
    }

    /// Generates an unrigged textured `.glb` mesh from front (and optional back) T-pose PNGs.
    fn generate_mesh<'a>(
        &'a self,
        request: &'a MeshRequest,
        deadline: Duration,
    ) -> BattleModelFuture<'a, MeshOutput>;

    /// Auto-rigs an oriented `+Z`-facing `.glb` onto the Mixamo skeleton without extra clips.
    fn rig_character<'a>(
        &'a self,
        request: &'a RigRequest,
        deadline: Duration,
    ) -> BattleModelFuture<'a, RigOutput>;
}

/// No-op adapter selected when 3D model generation is disabled or unconfigured.
#[derive(Debug, Default)]
pub struct DisabledBattleModelAdapter;

impl BattleModelPort for DisabledBattleModelAdapter {
    fn name(&self) -> &'static str {
        "disabled"
    }

    fn is_enabled(&self) -> bool {
        false
    }

    fn generate_mesh<'a>(
        &'a self,
        _request: &'a MeshRequest,
        _deadline: Duration,
    ) -> BattleModelFuture<'a, MeshOutput> {
        Box::pin(async {
            Err(BattleModelError::new(
                BattleModelCause::Disabled,
                "3d battle model generation is disabled",
            ))
        })
    }

    fn rig_character<'a>(
        &'a self,
        _request: &'a RigRequest,
        _deadline: Duration,
    ) -> BattleModelFuture<'a, RigOutput> {
        Box::pin(async {
            Err(BattleModelError::new(
                BattleModelCause::Disabled,
                "3d battle model rigging is disabled",
            ))
        })
    }
}

/// Faithful deterministic fake [`BattleModelPort`] for unit and integration testing with zero
/// network calls.
pub struct FakeBattleModelAdapter {
    mesh_glb: Vec<u8>,
    rig_glb: Option<Vec<u8>>,
    rig_enabled: bool,
    mesh_error: Option<BattleModelError>,
    rig_error: Option<BattleModelError>,
    mesh_calls: Mutex<Vec<MeshRequest>>,
    rig_calls: Mutex<Vec<RigRequest>>,
}

impl FakeBattleModelAdapter {
    /// Creates a fake returning `mesh_glb` for mesh generation and echoing the oriented GLB back
    /// (or returning `rig_glb` when set) for rigging.
    #[must_use]
    pub fn new(mesh_glb: Vec<u8>) -> Self {
        Self {
            mesh_glb,
            rig_glb: None,
            rig_enabled: true,
            mesh_error: None,
            rig_error: None,
            mesh_calls: Mutex::new(Vec::new()),
            rig_calls: Mutex::new(Vec::new()),
        }
    }

    /// Configures whether Stage 2 rigging is enabled on this fake.
    #[must_use]
    pub fn with_rig_enabled(mut self, enabled: bool) -> Self {
        self.rig_enabled = enabled;
        self
    }

    /// Configures a distinct rigged GLB returned by [`BattleModelPort::rig_character`].
    #[must_use]
    pub fn with_rig_glb(mut self, glb: Vec<u8>) -> Self {
        self.rig_glb = Some(glb);
        self
    }

    /// Makes [`BattleModelPort::generate_mesh`] fail with `error`.
    #[must_use]
    pub fn failing_mesh(mut self, error: BattleModelError) -> Self {
        self.mesh_error = Some(error);
        self
    }

    /// Makes [`BattleModelPort::rig_character`] fail with `error`.
    #[must_use]
    pub fn failing_rig(mut self, error: BattleModelError) -> Self {
        self.rig_error = Some(error);
        self
    }

    /// Recorded mesh generation requests in arrival order.
    #[must_use]
    pub fn mesh_calls(&self) -> Vec<MeshRequest> {
        self.mesh_calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Recorded rigging requests in arrival order.
    #[must_use]
    pub fn rig_calls(&self) -> Vec<RigRequest> {
        self.rig_calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl BattleModelPort for FakeBattleModelAdapter {
    fn name(&self) -> &'static str {
        "fake"
    }

    fn is_enabled(&self) -> bool {
        true
    }

    fn rig_enabled(&self) -> bool {
        self.rig_enabled
    }

    fn generate_mesh<'a>(
        &'a self,
        request: &'a MeshRequest,
        _deadline: Duration,
    ) -> BattleModelFuture<'a, MeshOutput> {
        let recorded = request.clone();
        self.mesh_calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(recorded);
        let outcome = match &self.mesh_error {
            Some(error) => Err(error.clone()),
            None => Ok(MeshOutput {
                glb_bytes: self.mesh_glb.clone(),
                provider: "fake".to_owned(),
                model: if request.back_image_bytes.is_some() {
                    TRIPO_MULTIVIEW_ENDPOINT.to_owned()
                } else {
                    TRIPO_SINGLE_ENDPOINT.to_owned()
                },
                supplier_micro_usd: DEFAULT_MODEL_3D_MESH_MICRO_USD,
            }),
        };
        Box::pin(async move { outcome })
    }

    fn rig_character<'a>(
        &'a self,
        request: &'a RigRequest,
        _deadline: Duration,
    ) -> BattleModelFuture<'a, RigOutput> {
        let recorded = request.clone();
        self.rig_calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(recorded);
        let outcome = match &self.rig_error {
            Some(error) => Err(error.clone()),
            None => Ok(RigOutput {
                glb_bytes: self
                    .rig_glb
                    .clone()
                    .unwrap_or_else(|| request.turned_glb_bytes.clone()),
                provider: "fake".to_owned(),
                model: MESHY_RIG_ENDPOINT.to_owned(),
                supplier_micro_usd: DEFAULT_MODEL_3D_RIG_MICRO_USD,
            }),
        };
        Box::pin(async move { outcome })
    }
}

/// Parses an environment toggle (`true|1|on|yes` vs `false|0|off|no`), falling back to `default`.
#[must_use]
pub fn parse_env_toggle(value: Option<&str>, default: bool) -> bool {
    let Some(raw) = value else {
        return default;
    };
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "on" | "yes" => true,
        "false" | "0" | "off" | "no" => false,
        _ => default,
    }
}

/// Resolves the [`BattleModelPort`] from process environment variables (`DF_FAL_API_KEY` /
/// `DF_FAL_KEY` / `FAL_KEY` and `DF_BATTLE_3D_MODELS` / `DF_BATTLE_3D_MODELS_ENABLED`).
#[must_use]
pub fn battle_model_port_from_environment() -> Arc<dyn BattleModelPort> {
    let key = crate::environment::first_text(&[
        FAL_API_KEY_VARIABLE,
        FAL_KEY_FALLBACK_VARIABLE,
        FAL_KEY_STANDARD_VARIABLE,
    ]);
    let toggle = crate::environment::first_text(&[
        BATTLE_3D_MODELS_VARIABLE,
        BATTLE_3D_MODELS_ENABLED_VARIABLE,
    ]);
    let rig_toggle = crate::environment::text(BATTLE_3D_RIGGING_VARIABLE);
    battle_model_port_from_settings(key.as_deref(), toggle.as_deref(), rig_toggle.as_deref())
}

/// Pure resolver mapping explicit configuration strings to the chosen [`BattleModelPort`].
#[must_use]
pub fn battle_model_port_from_settings(
    credential: Option<&str>,
    models_toggle: Option<&str>,
    rig_toggle: Option<&str>,
) -> Arc<dyn BattleModelPort> {
    let Some(raw_key) = credential.map(str::trim).filter(|key| !key.is_empty()) else {
        return Arc::new(DisabledBattleModelAdapter);
    };
    if !parse_env_toggle(models_toggle, true) {
        return Arc::new(DisabledBattleModelAdapter);
    }
    let rig_enabled = parse_env_toggle(rig_toggle, true);
    match FalBattleModelConfig::live(raw_key, rig_enabled) {
        Ok(config) => Arc::new(FalBattleModelAdapter::new(config)),
        Err(_) => Arc::new(DisabledBattleModelAdapter),
    }
}
