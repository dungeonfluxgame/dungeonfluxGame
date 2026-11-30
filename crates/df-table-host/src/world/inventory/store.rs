//! Where the inventories live: the world document of the campaign (`world::document`), which the
//! commit protocol checkpoints with the table. One inventory for each owner, and the list of
//! owners with their kind and how many items and units each holds, which is worked out from the
//! inventories when it is asked for. A call reads the last committed snapshot, so it never waits
//! on a write and never sees a change that is not durable.
//!
//! A change of one or two owners is one transaction: the inventories are read from a snapshot,
//! `change` answers what they become, and that goes to the owner as one delta that is applied and
//! committed whole or not at all, so both sides of a transfer change or neither. The delta says
//! what the plan read; if another change got there first the owner refuses it and the write lock
//! below, which every change of an inventory takes, is what keeps that from happening between two
//! changes of this host.

use crate::blocking::WriteLock;
use crate::engine::fence::FenceClaim;
use crate::state::AppState;
use crate::world::book::WorldBook;
use crate::world::document::WorldDelta;

use super::request::{InventoryError, OwnerSummary};
use super::{Inventory, check_owner};

/// Held around every transaction, so two changes never plan from the same snapshot.
static INVENTORY_WRITES: WriteLock = WriteLock::new();

/// The lock every change of an inventory holds while it plans and commits.
pub(super) fn writing() -> std::sync::MutexGuard<'static, ()> {
    INVENTORY_WRITES.lock()
}

/// The world the host's inventories live in.
pub(super) fn inventory_book(app: &AppState) -> WorldBook {
    app.world_book().clone()
}

/// The world the host's inventories live in, as seen by a seat whose claim the commit boundary
/// checks (a held, revoked or paused seat's change is refused there, `Withheld`).
pub(super) fn inventory_book_claimed(app: &AppState, claim: Option<FenceClaim>) -> WorldBook {
    match claim {
        Some(claim) => app.world_book().claimed(claim),
        None => app.world_book().clone(),
    }
}

/// The owners in the index, in id order; none when there is none.
pub(super) fn read_index(book: &WorldBook) -> Result<Vec<OwnerSummary>, InventoryError> {
    Ok(book
        .snapshot()
        .inventories
        .values()
        .map(Inventory::summary)
        .collect())
}

/// The inventory of `owner`, or none when it has none.
fn read_optional(book: &WorldBook, owner: &str) -> Result<Option<Inventory>, InventoryError> {
    check_owner(owner)?;
    Ok(book.snapshot().inventories.get(owner).cloned())
}

/// The inventory of `owner`.
pub(super) fn read_inventory(book: &WorldBook, owner: &str) -> Result<Inventory, InventoryError> {
    read_optional(book, owner)?.ok_or_else(|| InventoryError::UnknownOwner {
        owner: owner.to_owned(),
    })
}

/// One transaction over `owners` (one or two, distinct): their inventories as stored (none for an
/// owner without one) go to `change`, which answers the inventories to store and a value; they
/// are committed together and the value is answered once they are durable. Nothing is changed
/// when `change` refuses.
pub(super) fn transact<T>(
    book: &WorldBook,
    owners: &[&str],
    change: impl FnOnce(Vec<Option<Inventory>>) -> Result<(Vec<Inventory>, T), InventoryError>,
) -> Result<T, InventoryError> {
    let _writing = INVENTORY_WRITES.lock();
    let snapshot = book.snapshot();
    let stored = owners
        .iter()
        .map(|owner| {
            check_owner(owner)?;
            Ok(snapshot.inventories.get(*owner).cloned())
        })
        .collect::<Result<Vec<_>, InventoryError>>()?;
    let expect = owners
        .iter()
        .map(|owner| (*owner).to_owned())
        .zip(stored.iter().cloned())
        .collect();
    let (updated, value) = change(stored)?;
    book.commit(WorldDelta::inventories(expect, updated))
        .map_err(|cause| InventoryError::NotSaved { cause })?;
    Ok(value)
}
