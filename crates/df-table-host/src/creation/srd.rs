//! The SRD content the creation rules build heroes from, read at startup: the manifest
//! (`DF_SRD_MANIFEST`, set by the launcher; no path is built into the code) names each content
//! file by a plain file name beside it, the host reads them, `df-rules` checks them together, and
//! the ruleset is installed for the process. A manifest or file that does not validate stops the
//! host from starting with the reason; the host never serves heroes from a half-read ruleset.
use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use df_rules::srd::{ContentKind, Manifest, Ruleset, SrdContentError, SrdTexts};

/// The environment variable that names the SRD manifest the host builds heroes from (required; no
/// path is built into the code).
pub const SRD_MANIFEST_VARIABLE: &str = "DF_SRD_MANIFEST";

/// Why the SRD content could not be installed.
#[derive(Debug)]
pub enum SrdLoadError {
    /// A manifest or content file could not be read.
    Unreadable { path: PathBuf, kind: ErrorKind },
    /// The manifest or a content file did not validate.
    Content(SrdContentError),
    /// The process already holds a ruleset.
    AlreadyInstalled,
    /// `DF_SRD_MANIFEST` names no manifest: the content to build heroes from is configuration.
    NotConfigured,
}

impl fmt::Display for SrdLoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable { path, kind } => {
                write!(formatter, "cannot read {}: {kind}", path.display())
            }
            Self::Content(error) => write!(formatter, "the SRD content is invalid: {error}"),
            Self::AlreadyInstalled => formatter.write_str("the SRD ruleset is already installed"),
            Self::NotConfigured => write!(
                formatter,
                "{SRD_MANIFEST_VARIABLE} is not set: name the SRD manifest the host builds heroes \
                 from"
            ),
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

/// Reads and checks the ruleset the manifest at `manifest` names, installing nothing.
pub fn load_srd(manifest: &Path) -> Result<Ruleset, SrdLoadError> {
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
    Ruleset::from_texts(&named, &texts).map_err(SrdLoadError::Content)
}

/// Reads the ruleset the environment's manifest names and installs it for the process.
pub fn install_srd_from_environment() -> Result<(), SrdLoadError> {
    let manifest = crate::environment::text(SRD_MANIFEST_VARIABLE)
        .map(PathBuf::from)
        .ok_or(SrdLoadError::NotConfigured)?;
    df_rules::srd::install(load_srd(&manifest)?).map_err(|_| SrdLoadError::AlreadyInstalled)
}
