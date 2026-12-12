//! Custom per-hero Mixamo-rigged 3D `.glb` upload, validation, and serving (`ALPHA-154`).
//!
//! Stores validated rigged `.glb` bytes in a bounded in-memory [`CustomModelStore`] keyed by
//! `(level, combatant_id)` alongside [`crate::standee::StandeeStore`]. Served at
//! `GET /battle/model/{level}/{combatant}.glb` with `model/gltf-binary` and cleared when the
//! battle stops.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path as FilePath;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use df_battlefield::animator::{footing, hip_height_m};
use df_battlefield::figures::heights;
use df_battlefield::wire::{CreatureSize, custom_model_address};
use df_rig::{Conventions, RigProfile, RiggedModel};

use crate::models::MODELS_DIRECTORY;
use crate::routes::{BattleHost, sanitize_log_token};

/// Maximum custom rigged `.glb` payload accepted on upload (24 MiB).
pub const MAXIMUM_CUSTOM_MODEL_BYTES: usize = 24 * 1024 * 1024;
/// Maximum cached custom `.glb` models retained across all active levels in memory.
const MAXIMUM_CACHED_MODELS: usize = 32;
/// Binary glTF 2.0 header magic (`"glTF"`).
const GLB_MAGIC: &[u8; 4] = b"glTF";
/// Bone convention key required for custom hero rigs.
const MIXAMO_CONVENTION: &str = "mixamo";
/// Skeleton conventions file inside `assets/battle/models/`.
const SKELETONS_FILE: &str = "skeletons.json";

/// Why a custom hero `.glb` upload was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomModelError {
    EmptyInput,
    TooLarge,
    InvalidGlbHeader,
    InvalidGlb(String),
    MissingConvention(String),
    InvalidRig(String),
}

impl fmt::Display for CustomModelError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyInput => formatter.write_str("custom 3d model payload is empty"),
            Self::TooLarge => formatter.write_str("custom 3d model exceeds 24 MiB size limit"),
            Self::InvalidGlbHeader => {
                formatter.write_str("custom 3d model does not start with a glTF 2.0 header")
            }
            Self::InvalidGlb(cause) => {
                write!(formatter, "custom 3d model failed to parse: {cause}")
            }
            Self::MissingConvention(cause) => {
                write!(
                    formatter,
                    "mixamo skeleton conventions unavailable: {cause}"
                )
            }
            Self::InvalidRig(cause) => {
                write!(
                    formatter,
                    "custom 3d model is not a valid Mixamo rig: {cause}"
                )
            }
        }
    }
}

impl std::error::Error for CustomModelError {}

/// A validated Mixamo-rigged custom hero `.glb` stored in memory.
#[derive(Debug, Clone)]
pub struct StoredCustomModel {
    pub glb_bytes: Arc<Vec<u8>>,
    pub matched_bones: usize,
    /// Unscaled mesh height in the model's own units (`footing.height`).
    pub raw_height: f32,
    /// Unscaled hip height in the model's own units (`profile.hip_height_m()`).
    pub raw_hip_height: f32,
}

impl StoredCustomModel {
    /// Battlefield hip height in metres when scaled to `species_id` / `size`.
    #[must_use]
    pub fn hip_height_for(&self, species_id: Option<&str>, size: CreatureSize) -> f32 {
        let target_height_m = species_id
            .and_then(|species| heights().species_m(species, size))
            .unwrap_or_else(|| heights().size_m(size));
        self.raw_hip_height * target_height_m / self.raw_height.max(1e-3)
    }
}

/// Validates a raw `.glb` binary against glTF 2.0 magic, `MAXIMUM_CUSTOM_MODEL_BYTES`,
/// [`RiggedModel::from_glb`], and the Mixamo [`RigProfile`] from `assets_directory`.
pub fn validate_custom_glb(
    raw: &[u8],
    assets_directory: &FilePath,
) -> Result<StoredCustomModel, CustomModelError> {
    if raw.is_empty() {
        return Err(CustomModelError::EmptyInput);
    }
    if raw.len() > MAXIMUM_CUSTOM_MODEL_BYTES {
        return Err(CustomModelError::TooLarge);
    }
    if raw.get(0..4) != Some(GLB_MAGIC.as_slice()) {
        return Err(CustomModelError::InvalidGlbHeader);
    }
    let model = RiggedModel::from_glb(raw)
        .map_err(|error| CustomModelError::InvalidGlb(error.to_string()))?;
    let skeletons_path = assets_directory.join(MODELS_DIRECTORY).join(SKELETONS_FILE);
    let skeletons_bytes = std::fs::read(&skeletons_path)
        .map_err(|error| CustomModelError::MissingConvention(error.to_string()))?;
    let conventions = Conventions::from_json(&skeletons_bytes)
        .map_err(|error| CustomModelError::MissingConvention(error.to_string()))?;
    let mixamo = conventions
        .get(MIXAMO_CONVENTION)
        .map_err(|error| CustomModelError::MissingConvention(error.to_string()))?;
    let profile = RigProfile::new(&model.rig, mixamo)
        .map_err(|error| CustomModelError::InvalidRig(error.to_string()))?;
    let model_footing = footing(&model, &profile);
    let unit_hip = hip_height_m(&profile, &model_footing, model_footing.height.max(1e-3));
    Ok(StoredCustomModel {
        glb_bytes: Arc::new(raw.to_vec()),
        matched_bones: profile.matched_bones(),
        raw_height: model_footing.height,
        raw_hip_height: unit_hip,
    })
}

type CustomModelMap = BTreeMap<(String, String), StoredCustomModel>;

/// Bounded in-memory cache of validated Mixamo-rigged hero `.glb` models per
/// `(level, combatant_id)`.
#[derive(Default)]
pub struct CustomModelStore {
    entries: Mutex<CustomModelMap>,
}

impl CustomModelStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&self, level: &str, combatant_id: &str, model: StoredCustomModel) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let key = (level.to_owned(), combatant_id.to_owned());
        if !guard.contains_key(&key)
            && guard.len() >= MAXIMUM_CACHED_MODELS
            && let Some(first_key) = guard.keys().next().cloned()
        {
            guard.remove(&first_key);
        }
        guard.insert(key, model);
    }

    #[must_use]
    pub fn get(&self, level: &str, combatant_id: &str) -> Option<StoredCustomModel> {
        let guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .get(&(level.to_owned(), combatant_id.to_owned()))
            .cloned()
    }

    #[must_use]
    pub fn has(&self, level: &str, combatant_id: &str) -> bool {
        let guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.contains_key(&(level.to_owned(), combatant_id.to_owned()))
    }

    #[must_use]
    pub fn hip_height_m(
        &self,
        level: &str,
        combatant_id: &str,
        species_id: Option<&str>,
        size: CreatureSize,
    ) -> Option<f32> {
        self.get(level, combatant_id)
            .map(|stored| stored.hip_height_for(species_id, size))
    }

    pub fn clear_level(&self, level: &str) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.retain(|(entry_level, _), _| entry_level != level);
    }
}

/// Validates a combatant path segment for custom `.glb` storage and serving.
fn clean_model_combatant_id(raw: &str) -> Option<&str> {
    let stripped = raw.strip_suffix(".glb").unwrap_or(raw);
    if stripped.is_empty()
        || stripped.len() > 64
        || !stripped
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    Some(stripped)
}

/// `POST /battle/model/{level}/{combatant}`: validates a Mixamo-rigged glTF 2.0 `.glb` payload
/// and caches it for the active battle. Host-authorized only.
pub(crate) async fn upload_model(
    State(host): State<Arc<BattleHost>>,
    Path((level, combatant)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if host
        .seats()
        .check_host_for_level(&headers, &level)
        .await
        .is_err()
    {
        return (StatusCode::FORBIDDEN, "host authorization required").into_response();
    }
    let Some(combatant_id) = clean_model_combatant_id(&combatant).map(ToOwned::to_owned) else {
        return (StatusCode::BAD_REQUEST, "invalid combatant id").into_response();
    };
    let assets_dir = host.assets_directory().to_owned();
    let raw = body.to_vec();
    let byte_len = raw.len();
    let validated =
        tokio::task::spawn_blocking(move || validate_custom_glb(&raw, &assets_dir)).await;
    match validated {
        Ok(Ok(stored)) => {
            let matched_bones = stored.matched_bones;
            host.custom_models().insert(&level, &combatant_id, stored);
            host.notify_state_changed();
            let url = custom_model_address(&level, &combatant_id);
            df_observe::record_audit_line(
                "BATTLE",
                format!(
                    "BATTLE custom_model_ready level={} combatant={} bones={matched_bones} \
                     bytes={byte_len}",
                    sanitize_log_token(&level),
                    sanitize_log_token(&combatant_id),
                ),
            );
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "model_url": url,
                    "matched_bones": matched_bones,
                })),
            )
                .into_response()
        }
        Ok(Err(error)) => {
            let status = match error {
                CustomModelError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
                CustomModelError::MissingConvention(_) => StatusCode::INTERNAL_SERVER_ERROR,
                _ => StatusCode::BAD_REQUEST,
            };
            (status, error.to_string()).into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// `GET /battle/model/{level}/{combatant}`: serves a cached custom rigged hero `.glb`.
pub(crate) async fn get_model(
    State(host): State<Arc<BattleHost>>,
    Path((level, combatant)): Path<(String, String)>,
) -> Response {
    let Some(combatant_id) = clean_model_combatant_id(&combatant) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some(stored) = host.custom_models().get(&level, combatant_id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut response = (
        [(header::CONTENT_TYPE, "model/gltf-binary")],
        stored.glb_bytes.as_ref().clone(),
    )
        .into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    response
}
