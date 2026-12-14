//! The battle's HDRI skybox library (`assets/battle/environments/manifest.json` and the `.hdr`
//! panoramas it allowlists). Every level gets a backup HDRI skybox behind its Gaussian splats so
//! scan edges and occlusion cutaways never expose a bare black void.

use std::collections::BTreeMap;
use std::path::{Path as FilePath, PathBuf};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use df_battlefield::wire::ENVIRONMENT_MANIFEST_FILE;

use crate::routes::{BattleHost, CachePolicy, sanitize_log_token, send_file_cached};

/// The environments' folder inside the battle assets folder.
pub const ENVIRONMENTS_DIRECTORY: &str = "environments";

/// One HDRI skybox entry in `assets/battle/environments/manifest.json`.
#[derive(Debug, Clone, Deserialize)]
pub struct SkyboxEntry {
    pub file: String,
    #[serde(default)]
    pub rotation_deg: f32,
    #[serde(default = "default_exposure")]
    pub exposure: f32,
    #[serde(default)]
    pub credit: String,
}

fn default_exposure() -> f32 {
    1.0
}

/// The skybox manifest in `assets/battle/environments/manifest.json`.
#[derive(Debug, Clone, Deserialize)]
pub struct EnvironmentManifest {
    pub version: u32,
    pub default: String,
    pub skyboxes: BTreeMap<String, SkyboxEntry>,
    #[serde(default)]
    pub levels: BTreeMap<String, String>,
}

impl EnvironmentManifest {
    /// Every file inside the environments folder that this manifest allowlists.
    #[must_use]
    pub fn files(&self) -> Vec<&str> {
        std::iter::once(ENVIRONMENT_MANIFEST_FILE)
            .chain(self.skyboxes.values().map(|entry| entry.file.as_str()))
            .collect()
    }

    /// Validates that the default skybox and every level override exist and use clean relative
    /// `.hdr` filenames.
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err(format!(
                "unsupported environment manifest version {}",
                self.version
            ));
        }
        if !self.skyboxes.contains_key(&self.default) {
            return Err(format!("default skybox '{}' is not listed", self.default));
        }
        for (id, entry) in &self.skyboxes {
            if entry.file.is_empty()
                || entry.file.contains('/')
                || entry.file.contains('\\')
                || entry.file.contains("..")
            {
                return Err(format!(
                    "skybox '{id}' has an invalid file path '{}'",
                    entry.file
                ));
            }
            if !entry.exposure.is_finite() || entry.exposure <= 0.0 {
                return Err(format!("skybox '{id}' has an invalid exposure"));
            }
        }
        for (level, skybox_id) in &self.levels {
            if !self.skyboxes.contains_key(skybox_id) {
                return Err(format!(
                    "level '{level}' references unknown skybox '{skybox_id}'"
                ));
            }
        }
        Ok(())
    }
}

/// Reads and validates `assets/battle/environments/manifest.json`.
pub fn read_manifest(assets_directory: &FilePath) -> Result<EnvironmentManifest, String> {
    let path = assets_directory
        .join(ENVIRONMENTS_DIRECTORY)
        .join(ENVIRONMENT_MANIFEST_FILE);
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let manifest: EnvironmentManifest =
        serde_json::from_slice(&bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    manifest.validate()?;
    Ok(manifest)
}

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// GET `wire::path::ENVIRONMENT_FILE`: serves `manifest.json` (`no-cache` + `ETag`) or an
/// allowlisted `.hdr` skybox (`public, max-age=86400, immutable` + `ETag` / `304`).
pub async fn file(
    State(host): State<Arc<BattleHost>>,
    Path(file): Path<String>,
    headers: HeaderMap,
) -> Response {
    let assets = host.assets_directory().to_owned();
    let requested = file.clone();
    let listed = tokio::task::spawn_blocking(move || {
        let manifest_path = assets
            .join(ENVIRONMENTS_DIRECTORY)
            .join(ENVIRONMENT_MANIFEST_FILE);
        if !manifest_path.is_file() {
            return Ok(None);
        }
        read_manifest(&assets).map(|manifest| {
            let allowed = manifest.files().contains(&requested.as_str());
            Some((manifest.skyboxes.len(), allowed))
        })
    })
    .await;
    let (skyboxes, allowed) = match listed {
        Ok(Ok(Some(read))) => read,
        Ok(Ok(None)) => return StatusCode::NOT_FOUND.into_response(),
        Ok(Err(error)) => {
            record(format!(
                "BATTLE environments manifest_unreadable error={error}"
            ));
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    if !allowed {
        record(format!(
            "BATTLE environments file_refused file={}",
            sanitize_log_token(&file)
        ));
        return StatusCode::NOT_FOUND.into_response();
    }
    if file == ENVIRONMENT_MANIFEST_FILE {
        record(format!(
            "BATTLE environments manifest served skyboxes={skyboxes}"
        ));
    }
    let policy = if file == ENVIRONMENT_MANIFEST_FILE {
        CachePolicy::Revalidate
    } else {
        CachePolicy::Immutable
    };
    let root = host.assets_directory().join(ENVIRONMENTS_DIRECTORY);
    let path: PathBuf = root.join(&file);
    send_file_cached(root, path, &file, policy, &headers).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_hdri_manifest_validates_and_files_exist() {
        let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle");
        let manifest = read_manifest(&assets).expect("valid environments manifest");
        let default_entry = manifest
            .skyboxes
            .get(&manifest.default)
            .expect("default skybox");
        let hdr_path = assets
            .join(ENVIRONMENTS_DIRECTORY)
            .join(&default_entry.file);
        assert!(hdr_path.is_file(), "missing {}", hdr_path.display());
        for level in ["34eb266d", "58d333ae", "942c5f7e", "fb3b5ed5", "b0ff3cb9"] {
            let id = manifest
                .levels
                .get(level)
                .map_or(manifest.default.as_str(), String::as_str);
            assert!(manifest.skyboxes.contains_key(id), "level {level} skybox");
        }
    }
}
