//! The names given to people in this campaign (F2, `planning/explore.md`: a resident's name is
//! never one already given).
//!
//! They are kept in the world document of the campaign (`world::document`), which the commit
//! protocol checkpoints with the table, so a name given in one campaign is not taken in another
//! (#1938) and a name given is whole or absent for every reader. The check that a new name fits
//! stays the persona generator's; this keeps the set it is checked against.
//!
//! `GET /dev/world/names` answers the names given, in order; `POST /dev/world/names` with a
//! `NameGiven` adds one (a name already given is given) and answers it as kept.

use serde::{Deserialize, Serialize};

use super::request::WorldError;
use crate::world::book::WorldBook;
use crate::world::document::WorldDelta;

/// The names given, in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamesGiven {
    pub names: Vec<String>,
}

/// A name to add to the names given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameGiven {
    pub name: String,
}

/// The names given, from the last committed snapshot.
pub(super) fn given(book: &WorldBook) -> NamesGiven {
    NamesGiven {
        names: book.snapshot().names.iter().cloned().collect(),
    }
}

/// Gives `name` (trimmed, on one line): committed before it answers the name as kept.
pub(super) fn give(book: &WorldBook, name: &str) -> Result<NameGiven, WorldError> {
    let kept = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if kept.is_empty() {
        return Err(WorldError::EmptyName);
    }
    book.commit(WorldDelta::name(&kept))
        .map_err(|cause| WorldError::NotSaved { cause })?;
    Ok(NameGiven { name: kept })
}
