//! The game's heroes for the battle: hero sheet JSON files in the schema the table host writes
//! (for local play, `artifacts/tmp/scenario/sheet-hero-*.json`), passed unchanged to the runtime
//! as `BattleConfig::party`. The rules decide what a sheet means; the host only reads the files.
use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// In a folder, the hero sheets are the JSON files whose names start with this (the table host's
/// `sheet-<hero id>.json`).
const SHEET_FILE_PREFIX: &str = "sheet-";

/// Why the party could not be read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PartyError {
    /// A file or the folder could not be read.
    Unreadable(PathBuf, String),
    /// A file is not a JSON object.
    NotASheet(PathBuf),
    /// The folder holds no hero sheet.
    Empty(PathBuf),
}

impl fmt::Display for PartyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(path, why) => {
                write!(formatter, "cannot read the party {}: {why}", path.display())
            }
            Self::NotASheet(path) => write!(formatter, "{} is not a hero sheet", path.display()),
            Self::Empty(path) => write!(
                formatter,
                "{} holds no hero sheet ({SHEET_FILE_PREFIX}*.json)",
                path.display()
            ),
        }
    }
}

impl std::error::Error for PartyError {}

/// The hero sheets at `path`: the file itself, or a folder's `sheet-*.json` files in name order.
pub fn read_party(path: &Path) -> Result<Vec<Value>, PartyError> {
    let unreadable = |path: &Path, error: std::io::Error| {
        PartyError::Unreadable(path.to_owned(), error.to_string())
    };
    let files = if path.is_dir() {
        let mut files: Vec<PathBuf> = std::fs::read_dir(path)
            .map_err(|error| unreadable(path, error))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|file| {
                let name = file.file_name().map(|name| name.to_string_lossy());
                name.is_some_and(|name| name.starts_with(SHEET_FILE_PREFIX))
                    && file
                        .extension()
                        .is_some_and(|extension| extension == "json")
            })
            .collect();
        files.sort();
        if files.is_empty() {
            return Err(PartyError::Empty(path.to_owned()));
        }
        files
    } else {
        vec![path.to_owned()]
    };
    files
        .iter()
        .map(|file| {
            let bytes = std::fs::read(file).map_err(|error| unreadable(file, error))?;
            let sheet: Value = serde_json::from_slice(&bytes)
                .map_err(|error| PartyError::Unreadable(file.clone(), error.to_string()))?;
            if sheet.is_object() {
                Ok(sheet)
            } else {
                Err(PartyError::NotASheet(file.clone()))
            }
        })
        .collect()
}

/// The heroes' names for the log, `name` (else `id`) of each sheet, without spaces.
pub fn hero_names(sheets: &[Value]) -> Vec<String> {
    sheets
        .iter()
        .map(|sheet| {
            sheet
                .get("name")
                .or_else(|| sheet.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("?")
                .replace(char::is_whitespace, "_")
        })
        .collect()
}
