//! Where the memories live: the world document of the campaign (`world::document`), which the
//! commit protocol checkpoints with the table. One [`MemoryBook`] for each owner, the list of
//! owners with how many memories each keeps, of which kinds, and the next `seq` (worked out from
//! the books when it is asked for), and the sidecar of each gallery sheet composed (the members of
//! the sheet). A call reads the last committed snapshot, so it never waits on a write and never
//! sees a change that is not durable.
//!
//! A change of one owner is one transaction: the book is read from a snapshot, `change` answers
//! what it becomes, and that goes to the owner as one delta, applied and committed whole or not at
//! all. The delta says what the plan read; the write lock below, which every change of a memory
//! takes, keeps two changes of this host from planning from one snapshot.

use crate::blocking::WriteLock;
use crate::state::AppState;
use crate::world::book::WorldBook;
use crate::world::book::WorldCommitError;
use crate::world::document::{GallerySidecar, OperationKey, Replay, WorldDelta, WorldPart};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::request::{MemoryError, OwnerSummary};
use super::{MemoryBook, check_owner};

/// Held around every transaction, so two changes never plan from the same snapshot.
static MEMORY_WRITES: WriteLock = WriteLock::new();

/// The world the host's memories live in.
pub(super) fn memory_book(app: &AppState) -> WorldBook {
    app.world_book().clone()
}

/// The owners in the index, in id order; none when there is none.
pub(super) fn read_index(book: &WorldBook) -> Result<Vec<OwnerSummary>, MemoryError> {
    Ok(book
        .snapshot()
        .memory
        .values()
        .map(MemoryBook::summary)
        .collect())
}

/// The book of `owner`, or none when it keeps none.
fn read_optional(book: &WorldBook, owner: &str) -> Result<Option<MemoryBook>, MemoryError> {
    check_owner(owner)?;
    Ok(book.snapshot().memory.get(owner).cloned())
}

/// The book of `owner`.
pub(super) fn read_book(book: &WorldBook, owner: &str) -> Result<MemoryBook, MemoryError> {
    read_optional(book, owner)?.ok_or_else(|| MemoryError::UnknownOwner {
        owner: owner.to_owned(),
    })
}

/// One transaction over the book of `owner` (none when it keeps none yet): it goes to `change`,
/// which answers the book to store and a value; the book is committed and the value answered once
/// it is durable. Nothing is changed when `change` refuses.
pub(super) fn transact<T>(
    book: &WorldBook,
    owner: &str,
    change: impl FnOnce(Option<MemoryBook>) -> Result<(MemoryBook, T), MemoryError>,
) -> Result<T, MemoryError> {
    let _writing = MEMORY_WRITES.lock();
    let stored = read_optional(book, owner)?;
    let (updated, value) = change(stored.clone())?;
    book.commit(WorldDelta::memory(owner, stored, updated))
        .map_err(|cause| MemoryError::NotSaved { cause })?;
    Ok(value)
}

/// `transact` for a change the caller may send again: `operation` names it. An id the world has
/// applied (for this request) answers its first result and changes nothing; another request under
/// the same id is `OperationReused`; a new one is recorded in the same committed change as what it
/// did. Answers whether the change was a repeat (answered from its receipt, so nothing changed now).
pub(super) fn transact_once<T: Serialize + DeserializeOwned>(
    book: &WorldBook,
    operation: &OperationKey,
    owner: &str,
    change: impl FnOnce(Option<MemoryBook>) -> Result<(MemoryBook, T), MemoryError>,
) -> Result<(T, bool), MemoryError> {
    let _writing = MEMORY_WRITES.lock();
    match book.snapshot().replay(operation) {
        Replay::Done(result) => {
            return serde_json::from_value(result.clone())
                .map(|value| (value, true))
                .map_err(|_| MemoryError::NotSaved {
                    cause: WorldCommitError::Rejected,
                });
        }
        Replay::Reused => return Err(MemoryError::OperationReused),
        Replay::Expired => return Err(MemoryError::OperationExpired),
        Replay::New => {}
    }
    let stored = read_optional(book, owner)?;
    let (updated, value) = change(stored.clone())?;
    let result = serde_json::to_value(&value).map_err(|_| MemoryError::NotSaved {
        cause: WorldCommitError::Rejected,
    })?;
    let delta = WorldDelta::memory(owner, stored, updated)
        .then(WorldDelta::operation(operation, result));
    book.commit(delta)
        .map_err(|cause| MemoryError::NotSaved { cause })?;
    Ok((value, false))
}

/// What the world answered the request named `key` when it applied it, none when it has not (and
/// `OperationReused` for an id used for another request): read from its receipt, whatever else
/// has changed since.
pub(super) fn recorded<T: DeserializeOwned>(
    book: &WorldBook,
    key: &OperationKey,
) -> Result<Option<T>, MemoryError> {
    match book.snapshot().replay(key) {
        Replay::Done(result) => serde_json::from_value(result.clone())
            .map(Some)
            .map_err(|_| MemoryError::NotSaved {
                cause: WorldCommitError::Rejected,
            }),
        Replay::Reused => Err(MemoryError::OperationReused),
        Replay::Expired => Err(MemoryError::OperationExpired),
        Replay::New => Ok(None),
    }
}

/// Keeps the gallery sheet `name` of `owner` once its picture is stored: the sidecar, and (for a
/// sheet named by its number) the owner's counter, as ONE change. The sidecar replaces
/// `sidecar_before`, the one that held the name when the sheet was planned, and the number must
/// still be the owner's next: a sheet made meanwhile under the name or the number is a conflict,
/// and nothing is kept.
pub(super) fn keep_gallery(
    book: &WorldBook,
    (owner, name): (&str, &str),
    auto_number: Option<u64>,
    sidecar_before: Option<GallerySidecar>,
    sidecar: GallerySidecar,
    (operation, scope): (Option<(&OperationKey, serde_json::Value)>, Option<&str>),
) -> Result<(), MemoryError> {
    let _writing = MEMORY_WRITES.lock();
    let mut delta = WorldDelta::sidecar(name, sidecar_before, sidecar);
    if let Some(scope) = scope {
        delta = delta.then(WorldDelta::gallery_scope(scope));
    }
    if let Some((key, result)) = operation {
        delta = delta.then(WorldDelta::operation(key, result));
    }
    if let Some(number) = auto_number {
        let current = read_book(book, owner)?;
        if current.galleries.saturating_add(1) != number {
            return Err(MemoryError::NotSaved {
                cause: WorldCommitError::Conflict {
                    part: WorldPart::Galleries,
                },
            });
        }
        let after = MemoryBook {
            galleries: number,
            ..current.clone()
        };
        delta = WorldDelta::memory(owner, Some(current), after).then(delta);
    }
    book.commit(delta)
        .map_err(|cause| MemoryError::NotSaved { cause })
}

#[cfg(test)]
mod store_tests;
