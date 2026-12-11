//! The world book: how host code reads the committed world and asks the owner to change it (F2).
//!
//! A reader takes `snapshot()`, an `Arc` of the last committed document; it never waits on a
//! write, and it never sees a change that is not durable, because the owner publishes a document
//! only after the store answered `Committed` for the checkpoint that holds it. A writer plans its
//! change over a snapshot as a `WorldDelta` and hands it to `commit`, which answers once the
//! change is durable (or says why it is not). A change planned from a snapshot that has since
//! been replaced is `Conflict`, and the plan is made again from the new one.
//!
//! A book is durable only when an owner has taken it: an engine that starts with the book
//! (`Extras::with_world`) attaches it, and from then on every change is a command to that owner,
//! which groups the changes that wait together into one commit and carries each change's fence
//! claim (`claimed`) to the commit boundary. A book no owner has taken (`WorldBook::new`, the
//! production host before it starts one) refuses every change `Unavailable`: it never answers `Ok`
//! for a change that no store holds. The in-memory book of the unit tests (`in_memory`) is the one
//! that applies a change to its own document, and exists only in test builds.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::document::{
    SavedWorld, WorldDecodeError, WorldDelta, WorldDocument, WorldPart, WorldRefusal,
};
use crate::engine::WorldLink;
use crate::engine::fence::FenceClaim;
use crate::event_log::EventLog;

/// Snapshot filename inside `<players_dir>/` holding the standalone session's world document
/// (`ALPHA-108`).
pub(crate) const WORLD_STATE_FILE: &str = "world-state.json";

/// The longest a writer waits for the owner's answer: the owner's fault deadline
/// (`DEFAULT_COMMIT_FAULT_MS`) and a margin. The owner always answers a command it took, or drops
/// the reply when it ends, so the wait is an upper bound, not a poll.
pub(crate) const WORLD_CHANGE_WAIT: Duration = Duration::from_secs(150);

/// Why a change of the world was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "refusal", rename_all = "snake_case")]
pub enum WorldCommitError {
    /// The document is not what the plan read: plan again from a new snapshot.
    Conflict { part: WorldPart },
    /// The part is at its bound (the names, the gallery sheets).
    Full { part: WorldPart },
    /// The world's segments already take the checkpoint's share of the world.
    TooLarge,
    /// The seat the change was made for is held, revoked or the table is paused: the commit
    /// boundary refused it, and nothing was changed.
    Withheld,
    /// The owner is waiting on a slow write or backing off from a failed one: retry later.
    Busy,
    /// The store did not take the write and the head never moved: the change was not made.
    NotCommitted,
    /// The store will never take this checkpoint.
    Rejected,
    /// The change was handed to the owner and its answer never came (the owner or its store
    /// faulted, or the wait ran out): it may or may not be in the durable head. A caller does not
    /// call it undone; it sends the same operation id again after the owner is back, which resolves
    /// it.
    Unconfirmed,
    /// There is no owner to take the change (none started, or it stopped or faulted), the lane is
    /// full.
    Unavailable,
}

impl From<WorldRefusal> for WorldCommitError {
    fn from(refusal: WorldRefusal) -> Self {
        match refusal {
            WorldRefusal::Conflict { part } => Self::Conflict { part },
            WorldRefusal::Full { part } => Self::Full { part },
        }
    }
}

impl std::fmt::Display for WorldCommitError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Conflict { .. } => "the world changed since the change was planned",
            Self::Full { .. } => "the campaign keeps no more of these",
            Self::TooLarge => "the campaign's world is too large to change",
            Self::Withheld => "the table is paused or the seat is held",
            Self::Unconfirmed => "the table could not confirm whether the change was saved",
            Self::Busy => "the table is busy saving; try again",
            Self::NotCommitted => "the store did not take the change",
            Self::Rejected => "the store will never take the change",
            Self::Unavailable => "the table isn't ready: it is not taking changes",
        })
    }
}

impl WorldCommitError {
    /// The status a route answers with: a conflict is the caller's to plan again, a store that did
    /// not take the change or an owner that is busy or gone is retryable, a withheld seat is
    /// locked, a bound is the caller's, a rejection is not.
    pub fn status(self) -> axum::http::StatusCode {
        use axum::http::StatusCode;
        match self {
            Self::Conflict { .. } => StatusCode::CONFLICT,
            Self::Full { .. } | Self::TooLarge => StatusCode::UNPROCESSABLE_ENTITY,
            Self::Withheld => StatusCode::LOCKED,
            Self::Busy | Self::NotCommitted | Self::Unavailable | Self::Unconfirmed => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            Self::Rejected => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    /// The closed key of the refusal, as the log lines write it.
    pub fn key(self) -> &'static str {
        match self {
            Self::Conflict { .. } => "conflict",
            Self::Full { .. } => "full",
            Self::TooLarge => "too_large",
            Self::Withheld => "withheld",
            Self::Unconfirmed => "unconfirmed",
            Self::Busy => "busy",
            Self::NotCommitted => "not_committed",
            Self::Rejected => "rejected",
            Self::Unavailable => "unavailable",
        }
    }
}

/// Why `<players_dir>/world-state.json` could not be loaded on session startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorldStateLoadError {
    Io(ErrorKind),
    Malformed,
    Invalid(WorldDecodeError),
}

impl WorldStateLoadError {
    /// Short stable reason token for structured audit logs.
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::Io(_) => "io",
            Self::Malformed => "malformed",
            Self::Invalid(_) => "invalid",
        }
    }
}

/// Loads and validates `<directory>/world-state.json` when present. Returns `Ok(None)` when no
/// snapshot file exists yet.
pub(crate) fn load_world_state(
    directory: &Path,
) -> Result<Option<WorldDocument>, WorldStateLoadError> {
    let path = directory.join(WORLD_STATE_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(WorldStateLoadError::Io(error.kind())),
    };
    let saved: SavedWorld =
        serde_json::from_slice(&bytes).map_err(|_| WorldStateLoadError::Malformed)?;
    WorldDocument::from_saved(saved)
        .map(Some)
        .map_err(WorldStateLoadError::Invalid)
}

#[derive(Clone)]
struct SnapshotStore {
    directory: PathBuf,
    log: Arc<EventLog>,
    session_tag: Option<String>,
    write_lock: Arc<Mutex<()>>,
}

impl SnapshotStore {
    fn record_line(&self, text: String) {
        let line = match self.session_tag.as_deref() {
            Some(tag) => format!("session={tag} {text}"),
            None => text,
        };
        self.log.push(line);
    }

    fn save(&self, document: &WorldDocument) {
        let saved = document.to_saved();
        let bytes = match serde_json::to_vec_pretty(&saved) {
            Ok(bytes) => bytes,
            Err(_) => {
                self.record_line("WORLD state_save_failed reason=serialize".to_owned());
                return;
            }
        };
        if let Err(error) =
            crate::atomic_file::write_atomically(&self.directory, WORLD_STATE_FILE, &bytes)
        {
            self.record_line(format!(
                "WORLD state_save_failed reason=io cause={}",
                error.kind()
            ));
        }
    }
}

struct Inner {
    current: Arc<WorldDocument>,
    link: Option<WorldLink>,
    /// Whether an unowned book applies a change to its own document (test builds only).
    in_memory: bool,
    /// Optional atomic JSON persistence target (`<players_dir>/world-state.json`) for standalone
    /// sessions backed by an in-memory commit store.
    snapshot_store: Option<SnapshotStore>,
}

/// The committed world of one campaign, and the way to change it.
#[derive(Clone)]
pub(crate) struct WorldBook {
    inner: Arc<Mutex<Inner>>,
    /// What every change made through this handle claims at the commit boundary.
    claim: Option<FenceClaim>,
}

impl Default for WorldBook {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for WorldBook {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("WorldBook")
    }
}

impl WorldBook {
    /// An empty world that no owner has taken: it refuses every change until one does.
    pub(crate) fn new() -> Self {
        Self::holding(WorldDocument::default())
    }

    /// A world that holds `document` and no owner has taken: the owner that takes it starts from
    /// that document.
    pub(crate) fn holding(document: WorldDocument) -> Self {
        Self::built(document, false)
    }

    /// An empty world that applies a change to its own document, for the unit tests of the typed
    /// modules; nothing of it is durable.
    #[cfg(test)]
    pub(crate) fn in_memory() -> Self {
        Self::built(WorldDocument::default(), true)
    }

    fn built(document: WorldDocument, in_memory: bool) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                current: Arc::new(document),
                link: None,
                in_memory,
                snapshot_store: None,
            })),
            claim: None,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Replaces the initial document before an owner attaches, without writing a snapshot to disk.
    pub(crate) fn seed_document(&self, document: Arc<WorldDocument>) {
        self.lock().current = document;
    }

    /// Enables atomic JSON snapshot persistence into `<directory>/world-state.json` on every
    /// published world commit.
    pub(crate) fn enable_snapshot_persistence(
        &self,
        directory: PathBuf,
        log: Arc<EventLog>,
        session_tag: Option<String>,
    ) {
        self.lock().snapshot_store = Some(SnapshotStore {
            directory,
            log,
            session_tag,
            write_lock: Arc::new(Mutex::new(())),
        });
    }

    /// Atomically persists the current committed snapshot when persistence is enabled.
    pub(crate) fn persist_snapshot(&self) {
        let store = self.lock().snapshot_store.clone();
        if let Some(store) = store {
            self.persist_latest(&store);
        }
    }

    /// Serializes writes through `store.write_lock` and reads the newest committed snapshot under
    /// that lock so concurrent publishes can never overwrite a newer document with an older one.
    fn persist_latest(&self, store: &SnapshotStore) {
        let _writing = store
            .write_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let latest = self.snapshot();
        store.save(&latest);
    }

    /// This book as seen by one caller: every change made through the returned handle claims
    /// `claim` at the owner's commit boundary (a seat's membership and holds), and is refused
    /// `Withheld` there when the claim no longer passes.
    pub(crate) fn claimed(&self, claim: FenceClaim) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
            claim: Some(claim),
        }
    }

    /// The last committed document.
    pub(crate) fn snapshot(&self) -> Arc<WorldDocument> {
        Arc::clone(&self.lock().current)
    }

    /// Hands the book to the owner behind `link` and answers the document it held, which is the
    /// owner's to start from. Changes go to the owner from now on.
    pub(crate) fn attach(&self, link: WorldLink) -> Arc<WorldDocument> {
        let mut inner = self.lock();
        inner.link = Some(link);
        Arc::clone(&inner.current)
    }

    /// Makes `document` the committed one: the owner calls it after the checkpoint that holds it
    /// is durable, and nothing else does.
    pub(crate) fn publish(&self, document: Arc<WorldDocument>) {
        let store = {
            let mut inner = self.lock();
            inner.current = document;
            inner.snapshot_store.clone()
        };
        if let Some(store) = store {
            self.persist_latest(&store);
        }
    }

    /// Makes `delta`, planned over a snapshot, and answers when it is durable.
    pub(crate) fn commit(&self, delta: WorldDelta) -> Result<(), WorldCommitError> {
        let link = {
            let mut inner = self.lock();
            let Some(link) = inner.link.clone() else {
                if !inner.in_memory {
                    return Err(WorldCommitError::Unavailable);
                }
                // The in-memory book of a test: the change is made to the document at once,
                // under the lock that every other change takes.
                let mut next = (*inner.current).clone();
                next.apply(&delta).map_err(WorldCommitError::from)?;
                inner.current = Arc::new(next);
                let store = inner.snapshot_store.clone();
                drop(inner);
                if let Some(store) = store {
                    self.persist_latest(&store);
                }
                return Ok(());
            };
            link
        };
        let (reply, answer) = sync_channel(1);
        link.send(delta, self.claim.clone(), reply)?;
        match answer.recv_timeout(WORLD_CHANGE_WAIT) {
            Ok(result) => result,
            // Sent, and no answer: the change may have been committed.
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                Err(WorldCommitError::Unconfirmed)
            }
        }
    }
}

#[cfg(test)]
#[path = "book_tests.rs"]
mod book_tests;
