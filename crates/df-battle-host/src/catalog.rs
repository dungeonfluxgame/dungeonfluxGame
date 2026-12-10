//! The level catalog: CounterSplat's `catalog.json` in the levels directory the host is given, and
//! each level's folder beside it (`<levels>/<id>/`). Levels are found by id, never by a path in
//! code; a level file is addressed by its path inside its level's folder.
use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use df_battlefield::wire::{LevelEntry, LevelFormat, LevelList};

use crate::level::{LevelError, LevelFacts};
use crate::limits::MAXIMUM_FILE_SEGMENTS;

/// The catalog's file name in the levels directory.
pub const CATALOG_FILE: &str = "catalog.json";

/// The levels of a catalog that the host can serve, with what their manifests say.
#[derive(Debug, Clone)]
pub struct LevelCatalog {
    directory: PathBuf,
    levels: Vec<CatalogLevel>,
    skipped: Vec<SkippedLevel>,
}

/// One served level.
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogLevel {
    pub entry: LevelEntry,
    pub facts: LevelFacts,
}

/// A catalog entry the host does not serve, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedLevel {
    pub id: String,
    pub cause: SkipCause,
}

/// Why a catalog entry is not served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipCause {
    /// The id is not eight lowercase hexadecimal characters, or repeats an earlier entry.
    InvalidId,
    /// The format is neither `single_sog` nor `streamed_sog`.
    UnknownFormat,
    /// The level's manifest could not be read.
    ManifestUnreadable,
    /// The level's manifest was refused.
    Manifest(LevelError),
}

impl SkipCause {
    /// The stable key of this cause, for log lines.
    pub fn key(self) -> &'static str {
        match self {
            Self::InvalidId => "invalid_id",
            Self::UnknownFormat => "unknown_format",
            Self::ManifestUnreadable => "manifest_unreadable",
            Self::Manifest(LevelError::InvalidManifest) => "invalid_manifest",
            Self::Manifest(LevelError::EmptyLevel) => "empty_level",
        }
    }
}

/// Why the catalog could not be read at all.
#[derive(Debug)]
pub enum CatalogError {
    /// `catalog.json` could not be read.
    Unreadable { path: PathBuf, kind: ErrorKind },
    /// `catalog.json` is not a version 1 level catalog.
    InvalidCatalog,
}

impl fmt::Display for CatalogError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable { path, kind } => {
                write!(formatter, "cannot read {}: {kind}", path.display())
            }
            Self::InvalidCatalog => formatter.write_str("the level catalog is invalid"),
        }
    }
}

impl std::error::Error for CatalogError {}

/// Why a level file address was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileError {
    /// No served level has this id.
    UnknownLevel,
    /// The path is empty, too deep, or has a segment other than letters, digits, `_`, `-` and
    /// inner `.` (so never `..`).
    InvalidPath,
}

/// The parts of a CounterSplat catalog the host reads; other fields are the CounterSplat host's.
#[derive(Deserialize)]
struct CatalogFile {
    version: u32,
    levels: Vec<CatalogRecord>,
}

#[derive(Deserialize)]
struct CatalogRecord {
    id: String,
    name: String,
    #[serde(default)]
    creator: String,
    format: String,
    #[serde(default)]
    rotate_z_180: Option<bool>,
}

impl LevelCatalog {
    /// Reads `<directory>/catalog.json` and each listed level's manifest. A level whose entry or
    /// manifest is refused is skipped (see [`LevelCatalog::skipped`]); the rest are served.
    pub fn load(directory: &Path) -> Result<Self, CatalogError> {
        let path = directory.join(CATALOG_FILE);
        let bytes = std::fs::read(&path).map_err(|error| CatalogError::Unreadable {
            path: path.clone(),
            kind: error.kind(),
        })?;
        let file: CatalogFile =
            serde_json::from_slice(&bytes).map_err(|_| CatalogError::InvalidCatalog)?;
        if file.version != 1 {
            return Err(CatalogError::InvalidCatalog);
        }
        let mut catalog = Self {
            directory: directory.to_owned(),
            levels: Vec::new(),
            skipped: Vec::new(),
        };
        for record in file.levels {
            match catalog.admit(&record) {
                Ok(level) => catalog.levels.push(level),
                Err(cause) => catalog.skipped.push(SkippedLevel {
                    id: record.id,
                    cause,
                }),
            }
        }
        Ok(catalog)
    }

    fn admit(&self, record: &CatalogRecord) -> Result<CatalogLevel, SkipCause> {
        let valid_id = record.id.len() == 8
            && record
                .id
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        if !valid_id || self.level(&record.id).is_some() {
            return Err(SkipCause::InvalidId);
        }
        let format = LevelFormat::from_key(&record.format).ok_or(SkipCause::UnknownFormat)?;
        let rotate_z_180 = record.rotate_z_180.unwrap_or(true);
        let manifest = std::fs::read(self.directory.join(&record.id).join(format.manifest_file()))
            .map_err(|_| SkipCause::ManifestUnreadable)?;
        let facts =
            LevelFacts::read(format, &manifest, rotate_z_180).map_err(SkipCause::Manifest)?;
        Ok(CatalogLevel {
            entry: LevelEntry {
                id: record.id.clone(),
                name: record.name.clone(),
                creator: record.creator.clone(),
                format,
                splats: facts.splats,
                rotate_z_180,
                drape_cm: Vec::new(),
            },
            facts,
        })
    }

    pub fn levels(&self) -> &[CatalogLevel] {
        &self.levels
    }

    pub fn skipped(&self) -> &[SkippedLevel] {
        &self.skipped
    }

    pub fn level(&self, id: &str) -> Option<&CatalogLevel> {
        self.levels.iter().find(|level| level.entry.id == id)
    }

    /// The folder on disk containing served level `id`'s files.
    pub fn level_directory(&self, id: &str) -> Option<PathBuf> {
        self.level(id)
            .map(|level| self.directory.join(&level.entry.id))
    }

    /// The level list the page is sent.
    pub fn list(&self) -> LevelList {
        LevelList {
            levels: self
                .levels
                .iter()
                .map(|level| level.entry.clone())
                .collect(),
        }
    }

    /// The file at `file` (a `/`-separated path) inside served level `id`'s folder.
    pub fn file_path(&self, id: &str, file: &str) -> Result<PathBuf, FileError> {
        let level = self.level(id).ok_or(FileError::UnknownLevel)?;
        let segments: Vec<&str> = file.split('/').collect();
        let valid_segment = |segment: &&str| {
            !segment.is_empty()
                && !segment.starts_with('.')
                && !segment.ends_with('.')
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
                && !segment.contains("..")
        };
        if segments.len() > MAXIMUM_FILE_SEGMENTS || !segments.iter().all(valid_segment) {
            return Err(FileError::InvalidPath);
        }
        let mut path = self.directory.join(&level.entry.id);
        path.extend(segments);
        Ok(path)
    }
}
