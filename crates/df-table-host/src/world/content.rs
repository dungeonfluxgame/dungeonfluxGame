//! The content a saved world stands on, checked when a host starts over it (F2).
//!
//! A saved world names things the content supplies: the active place of the bible (`WorldState`
//! `place`, with no place designed in play to hold it whole). A host that starts over a saved world
//! whose content cannot supply them would quietly change the world (the place stops resolving, the
//! authored stalls and their prices are gone), so it does not start: it refuses, typed, before it
//! listens. An empty bible is acceptable only to a world that names nothing of it.

use std::fmt;

use df_content::world_bible::WorldBible;

use super::document::WorldDocument;
use crate::playground::PlaygroundFiles;

/// Why the content cannot stand under a saved world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentError {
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
pub(crate) fn check(files: &PlaygroundFiles, world: &WorldDocument) -> Result<(), ContentError> {
    let state = &world.place;
    let wants = match (&state.place, &state.designed) {
        (Some(place), None) => Some(place.clone()),
        _ => None,
    };
    let file = files
        .world_bible()
        .map_err(|kind| ContentError::ManifestInvalid { kind })?;
    let Some(file) = file else {
        return match wants {
            Some(place) => Err(ContentError::PlaceMissing { place }),
            None => Ok(()),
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
