//! On-disk hero 3D model paths, status sidecar types, GLB orientation normalization, and
//! cross-session account GLB mirroring.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use df_playground::look::wire::{HeroModelFit, HeroModelStage};
use df_rig::{
    DEFAULT_FACING_TURN_DEGREES, GlbCause, RigError, RigProfile, RiggedModel,
    rotate_glb_root_nodes_y, turn_glb_y,
};
use df_table::ports::Clock;

use crate::atomic_file::write_atomically;
use crate::creation::rig_fit::{RigFitSummary, battle_conventions};
use crate::observe::WallClock;
use crate::seat::book::{playground_root_from_players_dir, sanitize_account_id};

/// Subdirectory under `<players_dir>` where hero `.glb` models and status sidecars are stored.
pub const MODELS_DIRECTORY: &str = "models";

const ACCOUNTS_DIRECTORY: &str = "accounts";
const TPOSE_EXTENSIONS: [&str; 3] = ["png", "webp", "jpg"];

/// Target world height in metres for a closed SRD species key used during Mixamo rigging.
#[must_use]
pub fn species_height_meters(species: &str) -> f32 {
    match species.trim().to_ascii_lowercase().as_str() {
        "halfling" | "gnome" => 1.05,
        "dwarf" => 1.30,
        "goliath" | "dragonborn" | "orc" => 1.95,
        _ => 1.70,
    }
}

/// Directory storing hero `.glb` models and status sidecars under `players_dir`.
#[must_use]
pub fn hero_models_dir(players_dir: &Path) -> PathBuf {
    players_dir.join(MODELS_DIRECTORY)
}

/// Canonical file name of a hero's normalized `.glb` model.
#[must_use]
pub fn hero_glb_file_name(hero_id: u64) -> String {
    format!("hero-{hero_id}.glb")
}

/// Canonical on-disk path of a hero's normalized `.glb` model
/// (`<players_dir>/models/hero-<id>.glb`).
#[must_use]
pub fn hero_glb_path(players_dir: &Path, hero_id: u64) -> PathBuf {
    hero_models_dir(players_dir).join(hero_glb_file_name(hero_id))
}

/// Canonical on-disk path of a hero's 3D pipeline status sidecar JSON.
#[must_use]
pub fn hero_status_path(players_dir: &Path, hero_id: u64) -> PathBuf {
    hero_models_dir(players_dir).join(hero_status_file_name(hero_id))
}

fn hero_status_file_name(hero_id: u64) -> String {
    format!("hero-{hero_id}.status.json")
}

/// Media-library stem for a hero's Stage 1 front T-pose render.
#[must_use]
pub fn hero_tpose_front_name(hero_id: u64) -> String {
    format!("tpose-front-{hero_id}")
}

/// Media-library stem for a hero's Stage 1 back T-pose render.
#[must_use]
pub fn hero_tpose_back_name(hero_id: u64) -> String {
    format!("tpose-back-{hero_id}")
}

/// Existing front and back T-pose turnaround image paths in `media_dir`, if present on disk.
#[must_use]
pub fn hero_tpose_paths(media_dir: &Path, hero_id: u64) -> (Option<PathBuf>, Option<PathBuf>) {
    let find = |stem: String| -> Option<PathBuf> {
        for ext in TPOSE_EXTENSIONS {
            let candidate = media_dir.join(format!("{stem}.{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    };
    (
        find(hero_tpose_front_name(hero_id)),
        find(hero_tpose_back_name(hero_id)),
    )
}

/// Reads the persisted 3D model status sidecar for `hero_id`, returning `None` if absent or
/// unreadable.
#[must_use]
pub fn hero_model_status(players_dir: &Path, hero_id: u64) -> Option<HeroModelStatusRecord> {
    let bytes = std::fs::read(hero_status_path(players_dir, hero_id)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Persisted lifecycle state of one hero's async 3D model generation job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum HeroModelStatus {
    Pending,
    GeneratingTpose,
    GeneratingMesh,
    /// The mesh is made and is being given a skeleton.
    Rigging,
    /// The rigged model has arrived and its skeleton is being fitted into the standard one.
    FittingRig,
    /// The skeleton did not fit by its structure; an advisor is being asked for a mapping.
    AdvisingRigFit,
    Ready {
        glb_file: String,
        tpose_front: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tpose_back: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height_m: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hip_height_m: Option<f32>,
        #[serde(default)]
        rigged: bool,
        /// How the rigged model's skeleton was fitted; `None` for an unrigged model and for one
        /// stored before rigs were fitted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rig_fit: Option<Box<RigFitSummary>>,
    },
    Failed {
        reason: String,
    },
}

impl HeroModelStatus {
    /// The status as the phone is told it (`LookStudioView::model`). A model made without a
    /// skeleton is told as one whose skeleton did not fit: either way the battle shows the
    /// hero's standee.
    #[must_use]
    pub fn stage(&self) -> HeroModelStage {
        match self {
            Self::Pending | Self::GeneratingTpose | Self::GeneratingMesh => {
                HeroModelStage::Generating
            }
            Self::Rigging => HeroModelStage::Rigging,
            Self::FittingRig => HeroModelStage::FittingRig,
            Self::AdvisingRigFit => HeroModelStage::AdvisingRigFit,
            Self::Ready { rigged: false, .. } => HeroModelStage::Ready {
                fit: Some(HeroModelFit::FellBack),
            },
            Self::Ready { rig_fit, .. } => HeroModelStage::Ready {
                fit: rig_fit.as_ref().map(|summary| summary.state.told()),
            },
            Self::Failed { .. } => HeroModelStage::Failed,
        }
    }
}

/// Status sidecar written atomically to `<players_dir>/models/hero-<id>.status.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeroModelStatusRecord {
    pub hero_id: u64,
    pub portrait_revision: String,
    pub updated_ms: u64,
    pub status: HeroModelStatus,
}

/// Outcome of requesting background 3D model generation for a locked hero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerOutcome {
    Disabled,
    AlreadyReady,
    AlreadyInFlight,
    MissingAnchor,
    Spawned,
}

impl TriggerOutcome {
    /// Stable lowercase key for audit lines and JSON replies.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::AlreadyReady => "already_ready",
            Self::AlreadyInFlight => "already_in_flight",
            Self::MissingAnchor => "missing_anchor",
            Self::Spawned => "spawned",
        }
    }
}

pub(in crate::creation) async fn write_status_async(
    players_dir: PathBuf,
    hero_id: u64,
    portrait_revision: &str,
    status: HeroModelStatus,
) -> HeroModelStatusRecord {
    let record = HeroModelStatusRecord {
        hero_id,
        portrait_revision: portrait_revision.to_owned(),
        updated_ms: WallClock.now_ms(),
        status,
    };
    let to_write = record.clone();
    let persisted = tokio::task::spawn_blocking(move || {
        let bytes = serde_json::to_vec_pretty(&to_write)
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "serialize"))?;
        write_atomically(
            &hero_models_dir(&players_dir),
            &hero_status_file_name(hero_id),
            &bytes,
        )
    })
    .await;
    match persisted {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            df_observe::record_audit_line(
                "HERO_3D",
                format!(
                    "HERO_3D status_write_failed hero={hero_id} cause={}",
                    error.kind()
                ),
            );
        }
        Err(_) => {
            df_observe::record_audit_line(
                "HERO_3D",
                format!("HERO_3D status_write_failed hero={hero_id} cause=task_stopped"),
            );
        }
    }
    record
}

/// Normalizes a generated `.glb` from `+X` forward to `+Z` forward (`-90°` about `+Y`), baking
/// float32 vertex buffers first and falling back to root-node rotation for non-float32 meshes.
pub fn normalize_glb_facing(glb: &[u8]) -> Result<Vec<u8>, RigError> {
    match turn_glb_y(glb, DEFAULT_FACING_TURN_DEGREES) {
        Ok(turned) => Ok(turned),
        Err(RigError::InvalidGlb {
            cause: GlbCause::UnsupportedAccessor,
        }) => rotate_glb_root_nodes_y(glb, DEFAULT_FACING_TURN_DEGREES),
        Err(error) => Err(error),
    }
}

pub(super) fn inspect_hip_height(assets_dir: &Path, glb: &[u8]) -> Option<f32> {
    let model = RiggedModel::from_glb(glb).ok()?;
    let conventions = battle_conventions(assets_dir)?;
    let mixamo = conventions.get("mixamo").ok()?;
    let profile = RigProfile::new(&model.rig, mixamo).ok()?;
    Some(profile.hip_height_m())
}

pub(super) fn mirror_account_hero_glb(
    players_dir: &Path,
    account_id: &str,
    glb_name: &str,
    bytes: &[u8],
) {
    let Some(sanitized) = sanitize_account_id(account_id) else {
        return;
    };
    let root = playground_root_from_players_dir(players_dir);
    let dst = root
        .join(ACCOUNTS_DIRECTORY)
        .join(sanitized)
        .join(MODELS_DIRECTORY);
    if let Err(error) = write_atomically(&dst, glb_name, bytes) {
        df_observe::record_audit_line(
            "HERO_3D",
            format!(
                "HERO_3D mirror_glb_failed file={glb_name} cause={}",
                error.kind()
            ),
        );
    }
}
