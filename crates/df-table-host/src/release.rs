//! `release.json`: the digests a placed host serves its client under
//! (`planning/hosted-placement.md` 4.2 and 13 finding 15; slice note
//! `planning/placement-slices/H2-credentials-boot.md`).
//!
//! There is one verification path for the client files: the package loader
//! (`playground::package`), which reads `manifest.json`, checks every listed file's size and
//! digest and holds only the verified bytes. `release.json` does not replace it. It is the
//! release's own, separate statement of what the served client is, written by the release build
//! and read by the portal as well, and the host checks the package it verified against it before
//! it serves anything: the `boot` and `pkg` entries must be exactly the verified boot module,
//! loader and WebAssembly module, each with the digest the loader computed from the bytes it
//! holds, and the release's `assets_digest` must be the digest of those entries
//! ([`assets_digest`]). A package that differs from its release in any file is refused, so a
//! swapped file is refused even when the package's own manifest was swapped with it.
//!
//! The file is JSON `{"revision": text, "assets_digest": hex, "entries": [{"id": "boot"|"pkg",
//! "path": file name, "sha256": hex}, ...]}`. Fields other readers use (the catalog digest, say)
//! may sit beside these and are ignored here; the entries are read strictly.

use std::io::{ErrorKind, Read};
use std::path::Path;

use serde::Deserialize;
use sha2::{Digest, Sha256};

/// The most bytes `release.json` may have.
pub const MAXIMUM_RELEASE_FILE_BYTES: u64 = 64 * 1024;

/// Which part of the served client an entry is.
#[derive(Debug, Clone, Copy, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub enum EntryId {
    /// The boot module served at `/playground/boot.js`.
    Boot,
    /// A file served under `/playground/pkg/` (the loader and the WebAssembly module).
    Pkg,
}

impl EntryId {
    /// The serde name.
    pub fn key(self) -> &'static str {
        match self {
            Self::Boot => "boot",
            Self::Pkg => "pkg",
        }
    }
}

/// One served file the release names.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReleaseEntry {
    /// Which part of the client it is.
    pub id: EntryId,
    /// Its plain file name in the package.
    pub path: String,
    /// Its SHA-256 digest, lowercase hexadecimal.
    pub sha256: String,
}

/// What a release says its served client is.
#[derive(Debug, Clone, Deserialize)]
pub struct ReleaseFile {
    /// The release's name, which the host reports as its revision.
    pub revision: String,
    /// The digest of `entries` ([`assets_digest`]).
    pub assets_digest: String,
    /// The served files.
    pub entries: Vec<ReleaseEntry>,
}

/// How the package differs from its release.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mismatch {
    /// A file the host serves is not an entry, or its digest is not the entry's.
    ServedFile,
    /// An entry names a file the host does not serve.
    ExtraEntry,
    /// `assets_digest` is not the digest of the entries.
    AssetsDigest,
}

/// Why a release cannot be served on. Never carries a digest or a path.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReleaseError {
    /// There is no `release.json`.
    Missing,
    /// It could not be read.
    Unreadable(ErrorKind),
    /// It is over [`MAXIMUM_RELEASE_FILE_BYTES`].
    TooLarge,
    /// It is not the JSON this module reads.
    Malformed,
    /// The package does not match it.
    Mismatch(Mismatch),
}

impl std::fmt::Display for ReleaseError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => formatter.write_str("the release has no release.json"),
            Self::Unreadable(kind) => write!(formatter, "release.json could not be read: {kind}"),
            Self::TooLarge => formatter.write_str("release.json is too large"),
            Self::Malformed => formatter.write_str("release.json is not a release description"),
            Self::Mismatch(Mismatch::ServedFile) => {
                formatter.write_str("a served file is not the one release.json names")
            }
            Self::Mismatch(Mismatch::ExtraEntry) => {
                formatter.write_str("release.json names a file the host does not serve")
            }
            Self::Mismatch(Mismatch::AssetsDigest) => {
                formatter.write_str("release.json's assets digest is not the digest of its entries")
            }
        }
    }
}

impl std::error::Error for ReleaseError {}

/// What the host reports once the package matched its release.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ReleaseSeal {
    /// The release's name.
    pub revision: String,
    /// The digest of the served client, computed from the verified files.
    pub assets_digest: String,
}

/// The digest of served-file entries: SHA-256 over `<id> NUL <path> NUL <sha256> LF` for each
/// entry, ordered by id then path. The release build and the host compute it the same way.
pub fn assets_digest(entries: &[ReleaseEntry]) -> String {
    let mut sorted: Vec<&ReleaseEntry> = entries.iter().collect();
    sorted.sort_by(|left, right| (left.id, &left.path).cmp(&(right.id, &right.path)));
    let mut hasher = Sha256::new();
    for entry in sorted {
        hasher.update(entry.id.key().as_bytes());
        hasher.update([0]);
        hasher.update(entry.path.as_bytes());
        hasher.update([0]);
        hasher.update(entry.sha256.as_bytes());
        hasher.update([b'\n']);
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Reads `release.json` at `path`. It blocks, so callers run it off the async workers.
pub fn read(path: &Path) -> Result<ReleaseFile, ReleaseError> {
    let file = std::fs::File::open(path).map_err(|error| match error.kind() {
        ErrorKind::NotFound => ReleaseError::Missing,
        kind => ReleaseError::Unreadable(kind),
    })?;
    let mut bytes = Vec::new();
    file.take(MAXIMUM_RELEASE_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| ReleaseError::Unreadable(error.kind()))?;
    if bytes.len() as u64 > MAXIMUM_RELEASE_FILE_BYTES {
        return Err(ReleaseError::TooLarge);
    }
    serde_json::from_slice(&bytes).map_err(|_| ReleaseError::Malformed)
}

#[cfg(not(feature = "dev-surfaces"))]
impl ReleaseFile {
    /// Checks the verified `package` against this release: the files the host serves (the boot
    /// module, the loader, the WebAssembly module), by the digests the loader computed, are
    /// exactly the entries, and the entries make `assets_digest`.
    pub fn verify(
        &self,
        package: &crate::playground::package::VerifiedPackage,
    ) -> Result<ReleaseSeal, ReleaseError> {
        let roles = &package.roles;
        let served: Vec<ReleaseEntry> = [
            (EntryId::Boot, &roles.boot),
            (EntryId::Pkg, &roles.script),
            (EntryId::Pkg, &roles.module),
        ]
        .into_iter()
        .filter_map(|(id, name)| {
            package.client.get(name).map(|file| ReleaseEntry {
                id,
                path: name.clone(),
                sha256: file.sha256.clone(),
            })
        })
        .collect();
        // Every served file is an entry with the same digest; a package that served fewer files
        // than its roles name cannot have loaded.
        if served.len() != 3 || served.iter().any(|entry| !self.entries.contains(entry)) {
            return Err(ReleaseError::Mismatch(Mismatch::ServedFile));
        }
        if self.entries.len() != served.len() {
            return Err(ReleaseError::Mismatch(Mismatch::ExtraEntry));
        }
        let computed = assets_digest(&served);
        if computed != self.assets_digest {
            return Err(ReleaseError::Mismatch(Mismatch::AssetsDigest));
        }
        Ok(ReleaseSeal {
            revision: self.revision.clone(),
            assets_digest: computed,
        })
    }
}
