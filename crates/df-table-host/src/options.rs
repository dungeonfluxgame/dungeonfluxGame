//! The options of `serve` and the port of `dev`, read from the command line.
//!
//! It owns the option grammar and its defaults, and nothing else. The options and the `dev`
//! command line that only the developer API needs (`--port`, `--scenario`, `--scenario-shell`,
//! `dev`) exist with the `dev-surfaces` feature; the production host refuses them with
//! `OptionError::DevOnly`.

use std::fmt;
use std::path::PathBuf;

/// The loopback port of the developer API and the viewer when `--port` is not given, and of the
/// `dev` verbs when neither `--port` nor `DF_TABLE_PORT` names one.
#[cfg(feature = "dev-surfaces")]
pub const DEFAULT_PORT: u16 = 7878;
/// The kind directory when `--kinds` is not given, relative to where the host is started.
pub const DEFAULT_KIND_DIRECTORY: &str = "assets/canvas/kinds";
/// The playground's page, theme and fixtures when `--playground` is not given.
pub const DEFAULT_PLAYGROUND_DIRECTORY: &str = "assets/playground";
/// The playground's compiled package when `--package` is not given (see `development/playground.sh`).
#[cfg(feature = "dev-surfaces")]
pub const DEFAULT_PACKAGE_DIRECTORY: &str = "artifacts/playground/pkg";
/// The release package when `--package` is not given: `playground.sh build --release` writes it
/// apart from the debug package, so a debug build is never served by the production host.
#[cfg(not(feature = "dev-surfaces"))]
pub const DEFAULT_PACKAGE_DIRECTORY: &str = "artifacts/playground/pkg-release";
/// The environment variable that names the port of `dev` when `--port` is not given.
#[cfg(feature = "dev-surfaces")]
pub const PORT_VARIABLE: &str = "DF_TABLE_PORT";

/// The usage text of `serve` in the development host: every option, the developer API and the exit
/// codes.
#[cfg(feature = "dev-surfaces")]
pub const SERVE_USAGE: &str = "\
df-table serve [--port N] [--kinds DIR] [--playground DIR] [--package DIR] [--telemetry DIR]
               [--players N] [--scenario FILE] [--scenario-shell PATH] [--engine-store DIR]
               [--moves] [--quiet]

  --port N     loopback port for the viewer and the developer API (default 7878)
  --kinds DIR  directory of kind files (default assets/canvas/kinds, relative to here)
  --playground DIR  the playground's page, theme and fixtures (default assets/playground)
  --package DIR     the playground's compiled package (default artifacts/playground/pkg)
  --telemetry DIR   the telemetry store root: the canvas's records also go down the shared
                    diagnostic path to it (default: none, the records stay in this process)
  --players N  also listen on port N of every network address (0.0.0.0) for phones on this
               network: they get only the phone page at /play and the player routes, never
               the developer API (default: off)
  --scenario FILE  the beats file a phone's Start the game plays for its seated hero: the host
                   runs development/market-thread.sh on it in player mode (default: none)
  --scenario-shell PATH  the bash that runs the scenario's runner (default: DF_SCENARIO_SHELL,
                   else Git Bash from the Git install; the host refuses to start without one)
  --engine-store DIR  keep the engine's commits in files under DIR (default: in memory). The host
                   opens the store before it listens and refuses a store that holds a saved
                   table (exit 66), is locked (67), corrupt (69) or unavailable (73); a store
                   fault while serving ends the host (69, or 70 when another owner holds it)
  --moves      also record moves, which are frequent (the log shows gaps without them)
  --quiet      do not echo audit lines to this terminal

The API has no password: any process on this machine can drive it. It stays on the loopback
address. A phone on the player listener can change only what its own seat key holds: join or
leave a seat, choose a hero and make its look (the look's refines are paid image calls), say
ready or not ready, start the game (which runs the scenario, when one is named), say its hero's
lines when the table asks, and its page's own report.";

/// The usage text of `serve` in the production host: `--players N` and `--telemetry DIR` are
/// required, the package is a release package, and there is no developer API.
#[cfg(not(feature = "dev-surfaces"))]
pub const SERVE_USAGE: &str = "\
df-table serve --players N [--kinds DIR] [--playground DIR] [--package DIR] --telemetry DIR
               [--moves] [--quiet]

  --players N  listen on port N of every network address (0.0.0.0) for phones: they get only
               the phone page at /play and the player routes (required)
  --kinds DIR  directory of kind files (default assets/canvas/kinds, relative to here)
  --playground DIR  the playground's page, theme and fixtures (default assets/playground)
  --package DIR     the release package, built by `playground.sh build --release` (default
                    artifacts/playground/pkg-release); a debug package is refused
  --telemetry DIR   the telemetry store root: the host's records go down the shared diagnostic
                    path to it, and the host does not start without it (required)
  --moves      also record moves, which are frequent (the log shows gaps without them)
  --quiet      do not echo audit lines to this terminal

This build has no developer API, no loopback listener, no scenario runner and no dev engine:
`--port`, `--scenario`, `--scenario-shell` and `--engine-store` are refused.";

/// Why an option was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionError {
    Unknown(String),
    MissingValue(&'static str),
    BadPort(String),
    /// An option that only the developer API needs, in a build without it.
    #[cfg(not(feature = "dev-surfaces"))]
    DevOnly(String),
}

impl fmt::Display for OptionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(option) => write!(formatter, "unknown option '{option}'\n{SERVE_USAGE}"),
            Self::MissingValue(option) => write!(formatter, "{option} needs a value"),
            #[cfg(not(feature = "dev-surfaces"))]
            Self::DevOnly(option) => {
                write!(
                    formatter,
                    "'{option}' belongs to the developer API, which this build does not have"
                )
            }
            Self::BadPort(text) => {
                write!(
                    formatter,
                    "a port is a number from 0 to 65535, not '{text}'"
                )
            }
        }
    }
}

/// What `df-table serve` was asked to do: where its files are, which listeners it opens and what
/// it records. `parse_serve_options` reads it from the command line. With `dev-surfaces` it also
/// names the loopback port of the developer API (`port`) and the scenario a phone's Start plays
/// (`scenario`, `scenario_shell`) and the directory of the dev engine's file store
/// (`engine_store`); the production host has none of these four fields, and
/// `parse_serve_options` refuses their options with `OptionError::DevOnly`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServeOptions {
    /// The loopback port of the developer API and the viewer (port zero picks a free one).
    #[cfg(feature = "dev-surfaces")]
    pub port: u16,
    pub kind_directory: PathBuf,
    pub playground_directory: PathBuf,
    pub package_directory: PathBuf,
    /// The telemetry store root the shared diagnostic path writes to, when one is given.
    pub telemetry_root: Option<PathBuf>,
    /// The port of the player listener on every network address, when phones may join.
    pub players_port: Option<u16>,
    /// The beats file the table plays when a phone starts the game, when one is named.
    #[cfg(feature = "dev-surfaces")]
    pub scenario: Option<PathBuf>,
    /// The bash that runs the scenario's runner, when one is named.
    #[cfg(feature = "dev-surfaces")]
    pub scenario_shell: Option<PathBuf>,
    /// The directory the dev engine keeps its commits in, when it is not to keep them in memory.
    #[cfg(feature = "dev-surfaces")]
    pub engine_store: Option<PathBuf>,
    /// The world bible file (`--world-bible`), when it is not the playground's own
    /// `world/bible.json`: the one place the bible is configured.
    pub world_bible: Option<PathBuf>,
    pub records_moves: bool,
    pub echoes_lines: bool,
}

fn parse_port(text: &str) -> Result<u16, OptionError> {
    text.parse::<u16>()
        .map_err(|_| OptionError::BadPort(text.to_owned()))
}

/// Reads the options after `serve`.
pub fn parse_serve_options(arguments: &[String]) -> Result<ServeOptions, OptionError> {
    let mut options = ServeOptions {
        #[cfg(feature = "dev-surfaces")]
        port: DEFAULT_PORT,
        kind_directory: PathBuf::from(DEFAULT_KIND_DIRECTORY),
        playground_directory: PathBuf::from(DEFAULT_PLAYGROUND_DIRECTORY),
        package_directory: PathBuf::from(DEFAULT_PACKAGE_DIRECTORY),
        telemetry_root: None,
        players_port: None,
        #[cfg(feature = "dev-surfaces")]
        scenario: None,
        #[cfg(feature = "dev-surfaces")]
        scenario_shell: None,
        #[cfg(feature = "dev-surfaces")]
        engine_store: None,
        world_bible: None,
        records_moves: false,
        echoes_lines: true,
    };
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            #[cfg(not(feature = "dev-surfaces"))]
            "--port" | "--scenario" | "--scenario-shell" | "--engine-store" => {
                return Err(OptionError::DevOnly(argument.clone()));
            }
            #[cfg(feature = "dev-surfaces")]
            "--port" => {
                let value = arguments
                    .next()
                    .ok_or(OptionError::MissingValue("--port"))?;
                options.port = parse_port(value)?;
            }
            "--kinds" => {
                let value = arguments
                    .next()
                    .ok_or(OptionError::MissingValue("--kinds"))?;
                options.kind_directory = PathBuf::from(value);
            }
            "--playground" => {
                let value = arguments
                    .next()
                    .ok_or(OptionError::MissingValue("--playground"))?;
                options.playground_directory = PathBuf::from(value);
            }
            "--package" => {
                let value = arguments
                    .next()
                    .ok_or(OptionError::MissingValue("--package"))?;
                options.package_directory = PathBuf::from(value);
            }
            "--telemetry" => {
                let value = arguments
                    .next()
                    .ok_or(OptionError::MissingValue("--telemetry"))?;
                options.telemetry_root = Some(PathBuf::from(value));
            }
            "--players" => {
                let value = arguments
                    .next()
                    .ok_or(OptionError::MissingValue("--players"))?;
                options.players_port = Some(parse_port(value)?);
            }
            #[cfg(feature = "dev-surfaces")]
            "--scenario" => {
                let value = arguments
                    .next()
                    .ok_or(OptionError::MissingValue("--scenario"))?;
                options.scenario = Some(PathBuf::from(value));
            }
            #[cfg(feature = "dev-surfaces")]
            "--scenario-shell" => {
                let value = arguments
                    .next()
                    .ok_or(OptionError::MissingValue("--scenario-shell"))?;
                options.scenario_shell = Some(PathBuf::from(value));
            }
            #[cfg(feature = "dev-surfaces")]
            "--engine-store" => {
                let value = arguments
                    .next()
                    .ok_or(OptionError::MissingValue("--engine-store"))?;
                options.engine_store = Some(PathBuf::from(value));
            }
            "--world-bible" => {
                let value = arguments
                    .next()
                    .ok_or(OptionError::MissingValue("--world-bible"))?;
                options.world_bible = Some(PathBuf::from(value));
            }
            "--moves" => options.records_moves = true,
            "--quiet" => options.echoes_lines = false,
            other => return Err(OptionError::Unknown(other.to_owned())),
        }
    }
    Ok(options)
}

#[cfg(feature = "dev-surfaces")]
/// Reads `--port N` from the front of a `dev` command line, or takes the environment's port, and
/// returns the port and the words of the command.
pub fn parse_dev_arguments(
    arguments: &[String],
    environment_port: Option<&str>,
) -> Result<(u16, Vec<String>), OptionError> {
    match arguments {
        [flag, value, rest @ ..] if flag == "--port" => Ok((parse_port(value)?, rest.to_vec())),
        [flag] if flag == "--port" => Err(OptionError::MissingValue("--port")),
        _ => {
            let port = environment_port.map_or(Ok(DEFAULT_PORT), parse_port)?;
            Ok((port, arguments.to_vec()))
        }
    }
}
