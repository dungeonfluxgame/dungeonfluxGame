//! Atomic server-only disk persistence for `<players_dir>/story-spine.json`.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::state::AppState;

use super::types::StorySpineState;

/// Atomic sidecar filename inside `<players_dir>/` (strictly server-only).
const STORY_SPINE_FILE: &str = "story-spine.json";

/// Path to `<players_dir>/story-spine.json` for `state`.
fn story_spine_path(state: &AppState) -> PathBuf {
    state.seats().directory().join(STORY_SPINE_FILE)
}

/// Loads `<players_dir>/story-spine.json` when present and valid; returns `None` otherwise.
pub(crate) fn load_story_spine(state: &AppState) -> Option<StorySpineState> {
    load_story_spine_from_dir(state.seats().directory())
}

fn load_story_spine_from_dir(directory: &Path) -> Option<StorySpineState> {
    let path = directory.join(STORY_SPINE_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(_) => return None,
    };
    serde_json::from_slice(&bytes).ok()
}

/// Atomically persists `spine` to `<players_dir>/story-spine.json` (best-effort; never panics).
pub(crate) fn save_story_spine(state: &AppState, spine: &StorySpineState) {
    let dir = state.seats().directory();
    if let Err(reason) = save_story_spine_to_dir(dir, spine) {
        state.record_line(format!("NARRATIVE story_spine_save_failed reason={reason}"));
    }
}

fn save_story_spine_to_dir(directory: &Path, spine: &StorySpineState) -> Result<(), &'static str> {
    let bytes = serde_json::to_vec_pretty(spine).map_err(|_| "serialize")?;
    crate::atomic_file::write_atomically(directory, STORY_SPINE_FILE, &bytes).map_err(|_| "io")
}

/// Deletes `<players_dir>/story-spine.json` when ending or resetting a session.
pub(crate) fn clear_story_spine(state: &AppState) {
    let path = story_spine_path(state);
    if let Err(error) = std::fs::remove_file(&path)
        && error.kind() != ErrorKind::NotFound
    {
        state.record_line(format!(
            "NARRATIVE story_spine_clear_failed cause={}",
            error.kind()
        ));
    }
}
