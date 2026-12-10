//! The `df-battle` command line.
use std::fmt;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;

/// The usage of `df-battle`.
pub const BATTLE_USAGE: &str = "usage: df-battle serve [--bind IP] [--port N] [--levels DIR] \
[--package DIR] [--assets DIR] [--seed N] [--tick-ms N] [--party PATH] [--preset NAME] \
[--replays DIR] [--prod]

Serves the development battlefield on 127.0.0.1 (default port 7890): the page and its package
(--package, default artifacts/battle/pkg), the levels of the CounterSplat catalog in --levels
(default: DF_BATTLE_LEVELS_DIR) and, on each level the page shows, a battle run by the Lua scripts
in --assets (default: DF_BATTLE_ASSETS_DIR) with seeded dice (--seed, default 1), one action every
--tick-ms milliseconds (default: DF_BATTLE_TICK_MS, else 1200). The heroes are the game's hero
sheets in --party (default: DF_BATTLE_PARTY): a sheet file, or a folder's sheet-*.json files,
read at start and again on each restart; without one the scripts' own heroes fight. --preset
NAME picks the monster group from the PRESETS in scripts/encounter.lua (default: the script's own);
an unknown name shows as the battle's script error. Every battle is recorded as a replay in \
--replays (default: DF_BATTLE_REPLAYS_DIR, else artifacts/battle/replays).";

/// The port `df-battle serve` listens on when `--port` is not given.
pub const DEFAULT_PORT: u16 = 7890;
/// The page's package directory when `--package` is not given.
pub const DEFAULT_PACKAGE_DIRECTORY: &str = "artifacts/battle/pkg";
/// The replay folder when neither `--replays` nor `DF_BATTLE_REPLAYS_DIR` is given.
pub const DEFAULT_REPLAYS_DIRECTORY: &str = "artifacts/battle/replays";
/// The dice seed when `--seed` is not given.
pub const DEFAULT_SEED: u64 = 1;
/// Milliseconds between paced battle ticks when neither `--tick-ms` nor `DF_BATTLE_TICK_MS` is
/// given: one action at a pace a person can follow.
pub const DEFAULT_TICK_MS: u32 = 1200;
/// The environment variable naming the levels directory when `--levels` is not given.
pub const LEVELS_DIRECTORY_VARIABLE: &str = "DF_BATTLE_LEVELS_DIR";
/// The environment variable naming the battle assets folder when `--assets` is not given.
pub const ASSETS_DIRECTORY_VARIABLE: &str = "DF_BATTLE_ASSETS_DIR";
/// The environment variable giving the tick pace when `--tick-ms` is not given.
pub const TICK_MS_VARIABLE: &str = "DF_BATTLE_TICK_MS";
/// The environment variable naming the party's hero sheets when `--party` is not given.
pub const PARTY_VARIABLE: &str = "DF_BATTLE_PARTY";
/// The environment variable naming the replay folder when `--replays` is not given.
pub const REPLAYS_DIRECTORY_VARIABLE: &str = "DF_BATTLE_REPLAYS_DIR";
/// Set to `1` or `true` (or pass `--prod`) to disable `/dev/battle/*` and `/mcp` routes.
pub const PRODUCTION_VARIABLE: &str = "DF_BATTLE_PRODUCTION";

/// What `df-battle serve` is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServeOptions {
    pub bind: IpAddr,
    pub port: u16,
    pub levels_directory: PathBuf,
    pub package_directory: PathBuf,
    /// The battle assets folder: `rules/`, `data/`, `scripts/` and `scenes/`.
    pub assets_directory: PathBuf,
    pub seed: u64,
    pub tick_ms: u32,
    /// The game's hero sheets: a sheet file or a folder of `sheet-*.json`.
    pub party: Option<PathBuf>,
    /// The encounter preset new battles use (a name in `scripts/encounter.lua`'s `PRESETS`).
    pub preset: Option<String>,
    /// Where every battle's replay is written and saved replays are read from.
    pub replays_directory: PathBuf,
    /// When true, mounts only player-safe battle routes (no `/dev/battle/*` or `/mcp`).
    pub production: bool,
}

/// The settings the binary read from the environment, the defaults of their flags.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EnvironmentDefaults {
    pub levels_directory: Option<PathBuf>,
    pub assets_directory: Option<PathBuf>,
    /// `DF_BATTLE_TICK_MS` as set, checked like `--tick-ms`.
    pub tick_ms: Option<String>,
    pub party: Option<PathBuf>,
    pub replays_directory: Option<PathBuf>,
    /// True when `DF_BATTLE_PRODUCTION` is set to `1` or `true`.
    pub production: bool,
}

/// Why the command line was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionError {
    /// The first argument is not `serve`.
    UnknownCommand(String),
    /// An argument is not a known flag.
    Unknown(String),
    /// A flag has no value after it.
    MissingValue(String),
    /// `--bind` is not an IP address.
    InvalidBind(String),
    /// `--port` is not a port from 1 to 65535.
    InvalidPort(String),
    /// `--seed` is not an unsigned 64-bit number.
    InvalidSeed(String),
    /// `--tick-ms` is not a whole number of milliseconds from 1.
    InvalidTick(String),
    /// Neither `--levels` nor `DF_BATTLE_LEVELS_DIR` names the levels directory.
    NoLevelsDirectory,
    /// Neither `--assets` nor `DF_BATTLE_ASSETS_DIR` names the battle assets folder.
    NoAssetsDirectory,
}

impl fmt::Display for OptionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownCommand(command) => write!(formatter, "unknown command {command:?}"),
            Self::Unknown(argument) => write!(formatter, "unknown argument {argument:?}"),
            Self::MissingValue(flag) => write!(formatter, "{flag} needs a value"),
            Self::InvalidBind(value) => write!(formatter, "{value:?} is not an IP address"),
            Self::InvalidPort(value) => write!(formatter, "{value:?} is not a port"),
            Self::InvalidSeed(value) => write!(formatter, "{value:?} is not a seed"),
            Self::InvalidTick(value) => {
                write!(formatter, "{value:?} is not a tick pace in milliseconds")
            }
            Self::NoLevelsDirectory => write!(
                formatter,
                "name the levels directory with --levels or {LEVELS_DIRECTORY_VARIABLE}"
            ),
            Self::NoAssetsDirectory => write!(
                formatter,
                "name the battle assets folder with --assets or {ASSETS_DIRECTORY_VARIABLE}"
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
    let mut bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let mut port = DEFAULT_PORT;
    let mut levels_directory = defaults.levels_directory;
    let mut package_directory = PathBuf::from(DEFAULT_PACKAGE_DIRECTORY);
    let mut assets_directory = defaults.assets_directory;
    let mut seed = DEFAULT_SEED;
    let mut party = defaults.party;
    let mut preset = None;
    let mut production = defaults.production;
    let mut replays_directory = defaults
        .replays_directory
        .unwrap_or_else(|| PathBuf::from(DEFAULT_REPLAYS_DIRECTORY));
    let mut tick_ms = match defaults.tick_ms {
        Some(text) => tick_pace(text)?,
        None => DEFAULT_TICK_MS,
    };
    let mut rest = flags.iter();
    while let Some(flag) = rest.next() {
        let mut value = || {
            rest.next()
                .cloned()
                .ok_or_else(|| OptionError::MissingValue(flag.clone()))
        };
        match flag.as_str() {
            "--bind" => {
                let text = value()?;
                bind = text
                    .parse::<IpAddr>()
                    .map_err(|_| OptionError::InvalidBind(text))?;
            }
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
            "--assets" => assets_directory = Some(PathBuf::from(value()?)),
            "--seed" => {
                let text = value()?;
                seed = text.parse().map_err(|_| OptionError::InvalidSeed(text))?;
            }
            "--tick-ms" => tick_ms = tick_pace(value()?)?,
            "--party" => party = Some(PathBuf::from(value()?)),
            "--preset" => preset = Some(value()?),
            "--replays" => replays_directory = PathBuf::from(value()?),
            "--prod" => production = true,
            _ => return Err(OptionError::Unknown(flag.clone())),
        }
    }
    Ok(ServeOptions {
        bind,
        port,
        levels_directory: levels_directory.ok_or(OptionError::NoLevelsDirectory)?,
        package_directory,
        assets_directory: assets_directory.ok_or(OptionError::NoAssetsDirectory)?,
        seed,
        tick_ms,
        party,
        preset,
        replays_directory,
        production,
    })
}

fn tick_pace(text: String) -> Result<u32, OptionError> {
    text.parse::<u32>()
        .ok()
        .filter(|milliseconds| *milliseconds > 0)
        .ok_or(OptionError::InvalidTick(text))
}
