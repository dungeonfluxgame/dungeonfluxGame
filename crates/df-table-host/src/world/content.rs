//! The content a saved world stands on, checked when a host starts over it (F2).
//!
//! A saved world stands on the content: its place (a place of the bible, or one designed in play
//! over the bible's items and prices), the quests and the region it has been to. A host that
//! starts over a saved world whose content cannot supply them would quietly change the world (the
//! place stops resolving, the authored stalls and their prices are gone), so it does not start: it
//! refuses, typed, before it listens. An empty bible is acceptable only to a world that has no
//! place state at all.

use std::fmt;

use df_content::world_bible::WorldBible;

use super::document::WorldDocument;
use crate::playground::PlaygroundFiles;

/// Why the content cannot stand under a saved world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentError {
    /// The saved world has place state and there is no content manifest naming a bible.
    ManifestMissing,
    /// The content manifest of the assets could not be read or is not one.
    ManifestInvalid { kind: std::io::ErrorKind },
    /// The manifest names a bible file and there is none.
    BibleMissing,
    /// The bible file could not be read.
    BibleUnreadable { kind: std::io::ErrorKind },
    /// The bible file is not a valid bible.
    BibleInvalid,
    /// The saved world is at the bible's place `place` and the content has no such place.
    PlaceMissing { place: String },
}

impl fmt::Display for ContentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ManifestMissing => formatter
                .write_str("the saved world has a place and the content names no world bible"),
            Self::ManifestInvalid { kind } => {
                write!(formatter, "the content manifest cannot be used: {kind}")
            }
            Self::BibleMissing => {
                formatter.write_str("the content manifest names a world bible that is not there")
            }
            Self::BibleUnreadable { kind } => {
                write!(formatter, "the world bible cannot be read: {kind}")
            }
            Self::BibleInvalid => formatter.write_str("the world bible is not a valid bible"),
            Self::PlaceMissing { place } => write!(
                formatter,
                "the saved world is at the place {place:?}, which the content does not supply"
            ),
        }
    }
}

impl std::error::Error for ContentError {}

/// Whether the content `files` name can stand under the saved `world`.
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(
        dead_code,
        reason = "the production host has no saved world to start over yet"
    )
)]
pub(crate) fn check(files: &PlaygroundFiles, world: &WorldDocument) -> Result<(), ContentError> {
    let state = &world.place;
    let wants = match (&state.place, &state.designed) {
        (Some(place), None) => Some(place.clone()),
        _ => None,
    };
    // A world with any place state (a bible place, a designed one, a region, quests) stands on
    // the content, even when it names no bible place of its own.
    let relies = **state != super::document::WorldState::default();
    let file = files
        .world_bible()
        .map_err(|kind| ContentError::ManifestInvalid { kind })?;
    let Some(file) = file else {
        return if relies {
            Err(ContentError::ManifestMissing)
        } else {
            Ok(())
        };
    };
    let text = std::fs::read_to_string(file).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => ContentError::BibleMissing,
        kind => ContentError::BibleUnreadable { kind },
    })?;
    let bible = WorldBible::from_json_str(&text).map_err(|_| ContentError::BibleInvalid)?;
    match wants {
        Some(place) if bible.place(&place).is_none() => Err(ContentError::PlaceMissing { place }),
        _ => Ok(()),
    }
}
