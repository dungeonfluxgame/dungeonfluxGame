//! Persistent content-addressed cache for composed music tracks.
//!
//! Tracks are keyed by a stable SHA-256 hash of `(length_seconds, normalized_prompt)` with no
//! timestamps, run IDs, or track names, so repeated runs or different track names asking for the
//! same mood/style/prompt reuse the cached MP3 bytes instead of calling the paid music provider.
//!
//! Cache directory: `DF_MUSIC_CACHE_DIR` when set, otherwise `<playground-assets>/music-cache`.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::limits::COMPOSED_EXTENSION;
use crate::atomic_file::write_atomically;
use crate::state::AppState;

/// Environment variable overriding the persistent music cache directory.
pub const MUSIC_CACHE_DIR_VARIABLE: &str = "DF_MUSIC_CACHE_DIR";
/// Default subdirectory inside the playground assets directory.
pub const DEFAULT_CACHE_DIRECTORY: &str = "music-cache";

/// Resolves the directory where composed music tracks are cached on disk.
pub(crate) fn cache_directory(app: &AppState) -> PathBuf {
    crate::environment::path(MUSIC_CACHE_DIR_VARIABLE).unwrap_or_else(|| {
        app.playground()
            .files()
            .assets()
            .join(DEFAULT_CACHE_DIRECTORY)
    })
}

/// Computes a stable cache key for `(prompt, length_seconds)` by normalizing ASCII whitespace
/// and hashing with SHA-256 (first 32 lowercase hex characters).
pub(crate) fn cache_key(prompt: &str, length_seconds: u32) -> String {
    let mut normalized = String::with_capacity(prompt.len());
    for word in prompt.split_whitespace() {
        if !normalized.is_empty() {
            normalized.push(' ');
        }
        normalized.push_str(word);
    }
    let mut hasher = Sha256::new();
    hasher.update(b"df-music-v1\n");
    hasher.update(length_seconds.to_le_bytes());
    hasher.update(b"\n");
    hasher.update(normalized.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(32);
    for byte in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

fn cache_file_name(key: &str) -> String {
    format!("{key}.{COMPOSED_EXTENSION}")
}

/// Whether the persistent music cache already holds a track for `(prompt, length_seconds)`.
pub(crate) fn has_cached(app: &AppState, prompt: &str, length_seconds: u32) -> bool {
    let key = cache_key(prompt, length_seconds);
    cache_directory(app).join(cache_file_name(&key)).is_file()
}

/// Reads cached MP3 bytes for `(prompt, length_seconds)` from `directory` if present, returning
/// `(cache_key, bytes)`. Safe to run inside `spawn_blocking`.
pub(crate) fn lookup_in_dir(
    directory: &Path,
    prompt: &str,
    length_seconds: u32,
) -> Option<(String, Vec<u8>)> {
    let key = cache_key(prompt, length_seconds);
    let path = directory.join(cache_file_name(&key));
    let bytes = std::fs::read(&path).ok()?;
    if bytes.is_empty() {
        return None;
    }
    Some((key, bytes))
}

/// Atomically stores composed MP3 `audio` bytes in `directory` under the stable key for
/// `(prompt, length_seconds)`. Safe to run inside `spawn_blocking`.
pub(crate) fn store_in_dir(
    directory: &Path,
    prompt: &str,
    length_seconds: u32,
    audio: &[u8],
) -> std::io::Result<String> {
    let key = cache_key(prompt, length_seconds);
    write_atomically(directory, &cache_file_name(&key), audio)?;
    Ok(key)
}
