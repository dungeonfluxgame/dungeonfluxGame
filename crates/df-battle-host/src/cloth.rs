//! Serves the converted NeDO WebGPU cloth weight library (`assets/battle/cloth/manifest.json` and
//! `nedo-2026-12-08.bin`) using the same strict manifest allowlisting and ETag caching as
//! `environments.rs`.

use std::collections::BTreeMap;
use std::path::{Path as FilePath, PathBuf};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use df_battlefield::wire::CLOTH_MANIFEST_FILE;

use crate::routes::{BattleHost, CachePolicy, sanitize_log_token, send_file_cached};

/// The cloth assets folder inside `assets/battle/`.
pub const CLOTH_DIRECTORY: &str = "cloth";

#[derive(Debug, Clone, Deserialize)]
pub struct ClothWeightEntry {
    pub file: String,
    pub width: u32,
    pub depth: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ClothManifest {
    pub version: u32,
    pub default_weights: String,
    pub weights: BTreeMap<String, ClothWeightEntry>,
}

impl ClothManifest {
    #[must_use]
    pub fn files(&self) -> Vec<&str> {
        std::iter::once(CLOTH_MANIFEST_FILE)
            .chain(self.weights.values().map(|entry| entry.file.as_str()))
            .collect()
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err(format!(
                "unsupported cloth manifest version {}",
                self.version
            ));
        }
        for (id, entry) in &self.weights {
            if entry.file.is_empty()
                || entry.file.contains('/')
                || entry.file.contains('\\')
                || entry.file.contains("..")
            {
                return Err(format!(
                    "cloth weights '{id}' has invalid file '{}'",
                    entry.file
                ));
            }
            if entry.width == 0 || entry.depth == 0 {
                return Err(format!("cloth weights '{id}' has invalid architecture"));
            }
        }
        Ok(())
    }
}

pub fn read_manifest(assets_directory: &FilePath) -> Result<ClothManifest, String> {
    let path = assets_directory
        .join(CLOTH_DIRECTORY)
        .join(CLOTH_MANIFEST_FILE);
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let manifest: ClothManifest =
        serde_json::from_slice(&bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    manifest.validate()?;
    Ok(manifest)
}

/// GET `wire::path::CLOTH_FILE`: serves allowlisted cloth manifests and packed NeDO `.bin` weights.
pub async fn file(
    State(host): State<Arc<BattleHost>>,
    Path(file): Path<String>,
    headers: HeaderMap,
) -> Response {
    let assets = host.assets_directory().to_owned();
    let requested = file.clone();
    let listed = tokio::task::spawn_blocking(move || {
        let manifest_path = assets.join(CLOTH_DIRECTORY).join(CLOTH_MANIFEST_FILE);
        if !manifest_path.is_file() {
            return Ok(None);
        }
        read_manifest(&assets).map(|manifest| Some(manifest.files().contains(&requested.as_str())))
    })
    .await;
    let allowed = match listed {
        Ok(Ok(Some(allowed))) => allowed,
        Ok(Ok(None)) => return StatusCode::NOT_FOUND.into_response(),
        Ok(Err(error)) => {
            df_observe::record_audit_line(
                "BATTLE",
                format!("BATTLE cloth manifest_unreadable error={error}"),
            );
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    if !allowed {
        df_observe::record_audit_line(
            "BATTLE",
            format!(
                "BATTLE cloth file_refused file={}",
                sanitize_log_token(&file)
            ),
        );
        return StatusCode::NOT_FOUND.into_response();
    }
    let policy = CachePolicy::Revalidate;
    let root = host.assets_directory().join(CLOTH_DIRECTORY);
    let path: PathBuf = root.join(&file);
    send_file_cached(root, path, &file, policy, &headers).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloth_manifest_validates_and_nedo_weights_exist() {
        let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle");
        let manifest = read_manifest(&assets).expect("valid cloth manifest");
        let weights_path = assets.join(CLOTH_DIRECTORY).join(&manifest.default_weights);
        assert!(weights_path.is_file(), "missing {}", weights_path.display());
    }
}
