//! Atomic live-session checkpointing and restart recovery (`ALPHA-058`).
//!
//! Persists an active standalone session's live play snapshot to `<players_dir>/live-state.json`
//! so a container restart restores the host seat, seated players, TV scene plate (with its stored
//! SAM3 layout if present), Story tab transcript, active player prompt, and engine play stage
//! without dropping the table back to an empty lobby.

mod checkpoint;
mod clues;
mod reconcile;
mod restore;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use self::checkpoint::PersistedHeardLine;
pub(crate) use self::checkpoint::{
    LIVE_STATE_FILE, LiveSessionCheckpoint, PersistedSceneNpc, WitnessedBeat, clear_checkpoint,
    load_checkpoint, load_plate_layout, save_checkpoint, snapshot_from_state,
};
pub(crate) use self::clues::{
    CLUES_STATE_FILE, MAXIMUM_CLUE_DETAIL_CHARS, MAXIMUM_CLUE_TITLE_CHARS, PersistedCluesState,
    attach_media_to_note, clear_clues_state, load_clues_state, merge_clue_detail,
    merge_clue_detail_with_policy, normalize_clue_key, save_clues_state, truncate_clue_text,
};
pub(crate) use self::restore::restore_and_resume_live_session;
