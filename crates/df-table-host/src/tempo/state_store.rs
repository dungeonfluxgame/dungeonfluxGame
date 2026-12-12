//! Atomic persistence for the host's Tempo engine (`ALPHA-142`).
//!
//! Saves `<players_dir>/tempo-state.json` via temp-file + rename (`crate::atomic_file`) so a
//! container restart or reconnect mid-scene restores the active musical profile/mood, intensity,
//! inertia, momentum, fatigue, recent impulses, and active TV track without resetting to calm.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::request::{Momentum, PhaseKey};

/// Persisted Tempo state filename inside `<players_dir>/`.
pub const TEMPO_STATE_FILE: &str = "tempo-state.json";

/// Schema version written into `<players_dir>/tempo-state.json`.
pub const TEMPO_STATE_VERSION: u32 = 1;

/// One recent impulse preserved across restart with its age relative to `saved_at_ms`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedRecentImpulse {
    pub kind: String,
    pub intensity: u16,
    /// Milliseconds elapsed between the impulse and `saved_at_ms`.
    #[serde(default)]
    pub age_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Atomic JSON snapshot of the active Tempo engine state (`<players_dir>/tempo-state.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedTempoState {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mood: Option<String>,
    pub phase: PhaseKey,
    pub intensity: u16,
    pub inertia: i16,
    pub momentum: Momentum,
    pub target: u16,
    pub fatigue: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_media: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent: Vec<PersistedRecentImpulse>,
    /// Wall-clock timestamp when this snapshot was saved (Unix milliseconds).
    pub saved_at_ms: u64,
}

/// Path to `<players_dir>/tempo-state.json`.
pub(crate) fn state_path(directory: &Path) -> PathBuf {
    directory.join(TEMPO_STATE_FILE)
}

/// Atomically writes `state` to `<directory>/tempo-state.json`.
pub(crate) fn save_to_dir(
    directory: &Path,
    state: &PersistedTempoState,
) -> Result<(), &'static str> {
    let bytes = serde_json::to_vec_pretty(state).map_err(|_| "serialize")?;
    crate::atomic_file::write_atomically(directory, TEMPO_STATE_FILE, &bytes).map_err(|_| "io")
}

/// Loads `<directory>/tempo-state.json` if present. Returns `Ok(None)` when absent and
/// `Err("corrupt" | "io" | "unsupported_version")` when unreadable or malformed.
pub(crate) fn load_from_dir(directory: &Path) -> Result<Option<PersistedTempoState>, &'static str> {
    let path = state_path(directory);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("io"),
    };
    let parsed: PersistedTempoState = serde_json::from_slice(&bytes).map_err(|_| "corrupt")?;
    if parsed.version != TEMPO_STATE_VERSION {
        return Err("unsupported_version");
    }
    Ok(Some(parsed))
}

/// Removes `<directory>/tempo-state.json` if present (called when a session is explicitly closed).
pub(crate) fn clear_in_dir(directory: &Path) {
    let path = state_path(directory);
    if let Err(error) = std::fs::remove_file(&path)
        && error.kind() != ErrorKind::NotFound
    {
        // Best-effort cleanup on explicit session close; missing file is normal.
        let _ = error;
    }
}
