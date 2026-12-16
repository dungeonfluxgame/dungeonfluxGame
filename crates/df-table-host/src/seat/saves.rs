//! Durable saved adventures (`saves/<id>.json` beside the players book): pausing, auto-saving,
//! listing, deleting and resuming a story with its complete state and history intact.
//!
//! One [`SavedAdventure`] captures the full [`Story`](crate::persona::story::Story) (including
//! clues found, examined items, DM narration, struck/served places, revealable secrets, current
//! play phase and companions), the phone Story tab's transcript
//! ([`SavedLine`](super::talk::SavedLine)), the runner's turn/history state
//! ([`RunnerResumeState`]), the party roster ([`SavedHero`]), and a complete snapshot of the
//! campaign's [`WorldDocument`](crate::world::document::WorldDocument) (persona emotions,
//! relationships, known names, inventories, memory books, quests and visited places).
//!
//! Every write goes through [`crate::atomic_file::write_atomically`] and prunes oldest saves
//! beyond [`MAXIMUM_SAVED_ADVENTURES`]. Audit lines:
//! `SEAT adventure_saved id=.. scene=.. clues=.. lines=..`,
//! `SEAT adventure_resumed id=.. scene=.. clues=.. lines=..`,
//! `SEAT adventure_deleted id=..`.

mod live;
mod storage;
#[cfg(test)]
mod tests;
mod types;

pub(crate) use self::live::{capture_live, restore_live};
#[cfg(test)]
pub(crate) use self::storage::is_valid_save_id;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(unused_imports, reason = "dev-only rewind")
)]
pub(crate) use self::storage::{list_rewind_points, rewind_save};
pub(crate) use self::storage::{
    delete_save, list_summaries, new_save_id, read_save, saves_directory, write_save,
};
pub use self::types::RewindTarget;
pub(crate) use self::types::{
    MAXIMUM_REWIND_STEPS, MAXIMUM_SAVED_ADVENTURES, RewindPoint, RunnerResumeState,
    SAVED_ADVENTURE_SCHEMA, SavedAdventure, SavedArtifactRef, SavedArtifacts, SavedHero,
    SessionStats,
};
