//! The `df-battle` command line.
use std::fmt;
use std::path::PathBuf;

/// The usage of `df-battle`.
pub const BATTLE_USAGE: &str = "usage: df-battle serve [--port N] [--levels DIR] [--package DIR] \
[--srd FILE] [--seed N]

Serves the development battlefield on 127.0.0.1 (default port 7890): the page and its package
(--package, default artifacts/battle/pkg), the levels of the CounterSplat catalog in --levels
(default: DF_BATTLE_LEVELS_DIR) and a fight staged on each level with seeded dice (--seed,
default 1). Heroes are built from the SRD manifest --srd (default: DF_SRD_MANIFEST).";

/// The port `df-battle serve` listens on when `--port` is not given.
pub const DEFAULT_PORT: u16 = 7890;
/// The page's package directory when `--package` is not given.
pub const DEFAULT_PACKAGE_DIRECTORY: &str = "artifacts/battle/pkg";
/// The dice seed when `--seed` is not given.
pub const DEFAULT_SEED: u64 = 1;
/// The environment variable naming the levels directory when `--levels` is not given.
pub const LEVELS_DIRECTORY_VARIABLE: &str = "DF_BATTLE_LEVELS_DIR";
/// The environment variable naming the SRD manifest when `--srd` is not given.
pub const SRD_MANIFEST_VARIABLE: &str = "DF_SRD_MANIFEST";

/// What `df-battle serve` is asked to do.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServeOptions {
    pub port: u16,
    pub levels_directory: PathBuf,
    pub package_directory: PathBuf,
    pub srd_manifest: PathBuf,
    pub seed: u64,
}

/// The settings the binary read from the environment, the defaults of their flags.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct EnvironmentDefaults {
    pub levels_directory: Option<PathBuf>,
    pub srd_manifest: Option<PathBuf>,
}

/// Why the command line was refused.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OptionError {
    /// The first argument is not `serve`.
    UnknownCommand(String),
    /// An argument is not a known flag.
    Unknown(String),
    /// A flag has no value after it.
    MissingValue(String),
    /// `--port` is not a port from 1 to 65535.
    InvalidPort(String),
    /// `--seed` is not an unsigned 64-bit number.
    InvalidSeed(String),
    /// Neither `--levels` nor `DF_BATTLE_LEVELS_DIR` names the levels directory.
    NoLevelsDirectory,
    /// Neither `--srd` nor `DF_SRD_MANIFEST` names the SRD manifest.
    NoSrdManifest,
}

impl fmt::Display for OptionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownCommand(command) => write!(formatter, "unknown command {command:?}"),
            Self::Unknown(argument) => write!(formatter, "unknown argument {argument:?}"),
            Self::MissingValue(flag) => write!(formatter, "{flag} needs a value"),
            Self::InvalidPort(value) => write!(formatter, "{value:?} is not a port"),
            Self::InvalidSeed(value) => write!(formatter, "{value:?} is not a seed"),
            Self::NoLevelsDirectory => write!(
                formatter,
                "name the levels directory with --levels or {LEVELS_DIRECTORY_VARIABLE}"
            ),
            Self::NoSrdManifest => write!(
                formatter,
                "name the SRD manifest with --srd or {SRD_MANIFEST_VARIABLE}"
            ),
        }
    }
}

impl std::error::Error for OptionError {}

/// Parses `serve` and its flags (the arguments after the program name).
pub fn parse(
    arguments: &[String],
    defaults: EnvironmentDefaults,
) -> Result<ServeOptions, OptionError> {
    let Some((command, flags)) = arguments.split_first() else {
        return Err(OptionError::UnknownCommand(String::new()));
    };
    if command != "serve" {
        return Err(OptionError::UnknownCommand(command.clone()));
    }
    let mut port = DEFAULT_PORT;
    let mut levels_directory = defaults.levels_directory;
    let mut package_directory = PathBuf::from(DEFAULT_PACKAGE_DIRECTORY);
    let mut srd_manifest = defaults.srd_manifest;
    let mut seed = DEFAULT_SEED;
    let mut rest = flags.iter();
    while let Some(flag) = rest.next() {
        let mut value = || {
            rest.next()
                .cloned()
                .ok_or_else(|| OptionError::MissingValue(flag.clone()))
        };
        match flag.as_str() {
            "--port" => {
                let text = value()?;
                port = text
                    .parse::<u16>()
                    .ok()
                    .filter(|port| *port != 0)
                    .ok_or(OptionError::InvalidPort(text))?;
            }
            "--levels" => levels_directory = Some(PathBuf::from(value()?)),
            "--package" => package_directory = PathBuf::from(value()?),
            "--srd" => srd_manifest = Some(PathBuf::from(value()?)),
            "--seed" => {
                let text = value()?;
                seed = text.parse().map_err(|_| OptionError::InvalidSeed(text))?;
            }
            _ => return Err(OptionError::Unknown(flag.clone())),
        }
    }
    Ok(ServeOptions {
        port,
        levels_directory: levels_directory.ok_or(OptionError::NoLevelsDirectory)?,
        package_directory,
        srd_manifest: srd_manifest.ok_or(OptionError::NoSrdManifest)?,
        seed,
    })
}
