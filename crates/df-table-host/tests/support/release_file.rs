//! The `release.json` a placed host's tests start on, written as the release build writes it.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use df_table_host::release::{EntryId, ReleaseEntry, assets_digest};

/// Writes the `release.json` of the package version directory `version`, as the
/// release build does: the boot module, the loader and the module, each by its digest, and the
/// digest of those entries. Returns its path.
pub fn release_file_for(version: &Path, directory: &Path) -> PathBuf {
    let entries: Vec<ReleaseEntry> = [
        (EntryId::Boot, "boot.js"),
        (EntryId::Pkg, "df_playground.js"),
        (EntryId::Pkg, "df_playground_bg.wasm"),
    ]
    .into_iter()
    .map(|(id, path)| {
        let bytes = std::fs::read(version.join(path)).expect("a package file");
        ReleaseEntry {
            id,
            path: path.to_owned(),
            sha256: Sha256::digest(&bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        }
    })
    .collect();
    let listed: Vec<serde_json::Value> = entries
        .iter()
        .map(|entry| {
            serde_json::json!({"id": entry.id.key(), "path": entry.path, "sha256": entry.sha256})
        })
        .collect();
    let file = directory.join("release.json");
    let release = serde_json::json!({
        "revision": "release-test-1",
        "assets_digest": assets_digest(&entries),
        "catalog_digest": "not-checked-by-the-host",
        "entries": listed,
    });
    std::fs::write(&file, serde_json::to_vec(&release).expect("JSON")).expect("release.json");
    file
}
