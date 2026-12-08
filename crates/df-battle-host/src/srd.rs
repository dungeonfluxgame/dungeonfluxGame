//! The SRD content heroes are built from, read at startup from the manifest the launcher names
//! (`DF_SRD_MANIFEST`, as for the table host) and installed for the process.
//!
//! This is the file reading of `df_table_host::creation::srd::load_srd`; the battle host does not
//! depend on the table host, so it reads the same manifest the same way. `df-rules` validates the
//! files together.
use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use df_rules::srd::{ContentKind, Manifest, Ruleset, SrdContentError, SrdTexts};

/// Why the SRD content could not be installed.
#[derive(Debug)]
pub enum SrdLoadError {
    /// A manifest or content file could not be read.
    Unreadable { path: PathBuf, kind: ErrorKind },
    /// The manifest or a content file did not validate.
    Content(SrdContentError),
    /// The process already holds a ruleset.
    AlreadyInstalled,
}

impl fmt::Display for SrdLoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable { path, kind } => {
                write!(formatter, "cannot read {}: {kind}", path.display())
            }
            Self::Content(error) => write!(formatter, "the SRD content is invalid: {error}"),
            Self::AlreadyInstalled => formatter.write_str("the SRD ruleset is already installed"),
        }
    }
}

impl std::error::Error for SrdLoadError {}

fn read(path: &Path) -> Result<String, SrdLoadError> {
    std::fs::read_to_string(path).map_err(|error| SrdLoadError::Unreadable {
        path: path.to_owned(),
        kind: error.kind(),
    })
}

/// Reads the ruleset the manifest at `manifest` names (its files beside it) and installs it.
pub fn install_srd(manifest: &Path) -> Result<(), SrdLoadError> {
    let named = Manifest::parse(&read(manifest)?).map_err(SrdLoadError::Content)?;
    let directory = manifest.parent().unwrap_or_else(|| Path::new("."));
    let file = |kind: ContentKind| read(&directory.join(named.file(kind)));
    let texts = SrdTexts {
        spells: file(ContentKind::Spells)?,
        classes: file(ContentKind::Classes)?,
        kits: file(ContentKind::Kits)?,
        backgrounds: file(ContentKind::Backgrounds)?,
        species: file(ContentKind::Species)?,
    };
    let ruleset = Ruleset::from_texts(&named, &texts).map_err(SrdLoadError::Content)?;
    df_rules::srd::install(ruleset).map_err(|_| SrdLoadError::AlreadyInstalled)
}
