//! The battle's weapon library (`assets/battle/weapons/manifest.json` and the normalized `.glb`
//! weapon meshes it names, `df_battlefield::weapons::WeaponManifest`). The host serves only files
//! allowlisted by the manifest: `manifest.json` revalidates via `ETag`, and normalized `.glb`
//! meshes are served with `Cache-Control: public, max-age=86400, immutable` and `ETag` / `304`.

use std::path::{Path as FilePath, PathBuf};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};

use df_battlefield::weapons::WeaponManifest;
use df_battlefield::wire::WEAPON_MANIFEST_FILE;

use crate::routes::{BattleHost, CachePolicy, sanitize_log_token, send_file_cached};

/// The weapons' folder inside the battle assets folder.
pub const WEAPONS_DIRECTORY: &str = "weapons";

/// Every file inside the weapons folder that `manifest` allowlists: itself and each listed `.glb`.
#[must_use]
pub fn weapon_files(manifest: &WeaponManifest) -> Vec<&str> {
    std::iter::once(WEAPON_MANIFEST_FILE)
        .chain(manifest.files())
        .collect()
}

/// Reads and validates `assets/battle/weapons/manifest.json`.
pub fn read_manifest(assets_directory: &FilePath) -> Result<WeaponManifest, String> {
    let path = assets_directory
        .join(WEAPONS_DIRECTORY)
        .join(WEAPON_MANIFEST_FILE);
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let manifest: WeaponManifest =
        serde_json::from_slice(&bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    manifest.validate().map_err(|error| error.to_string())?;
    Ok(manifest)
}

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// GET `wire::path::WEAPON_FILE`: serves `manifest.json` (`no-cache` + `ETag`) or an allowlisted
/// weapon `.glb` (`public, max-age=86400, immutable` + `ETag` / `304`).
pub async fn file(
    State(host): State<Arc<BattleHost>>,
    Path(file): Path<String>,
    headers: HeaderMap,
) -> Response {
    let assets = host.assets_directory().to_owned();
    let requested = file.clone();
    let listed = tokio::task::spawn_blocking(move || {
        let manifest_path = assets.join(WEAPONS_DIRECTORY).join(WEAPON_MANIFEST_FILE);
        if !manifest_path.is_file() {
            return Ok(None);
        }
        read_manifest(&assets).map(|manifest| {
            let allowed = weapon_files(&manifest).contains(&requested.as_str());
            Some((manifest.meshes.len(), manifest.aliases.len(), allowed))
        })
    })
    .await;
    let (meshes, aliases, allowed) = match listed {
        Ok(Ok(Some(read))) => read,
        Ok(Ok(None)) => return StatusCode::NOT_FOUND.into_response(),
        Ok(Err(error)) => {
            record(format!("BATTLE weapons manifest_unreadable error={error}"));
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    if !allowed {
        record(format!(
            "BATTLE weapons file_refused file={}",
            sanitize_log_token(&file)
        ));
        return StatusCode::NOT_FOUND.into_response();
    }
    if file == WEAPON_MANIFEST_FILE {
        record(format!(
            "BATTLE weapons manifest served meshes={meshes} aliases={aliases}"
        ));
    }
    let policy = if file == WEAPON_MANIFEST_FILE {
        CachePolicy::Revalidate
    } else {
        CachePolicy::Immutable
    };
    let root = host.assets_directory().join(WEAPONS_DIRECTORY);
    let path: PathBuf = root.join(&file);
    send_file_cached(root, path, &file, policy, &headers).await
}
