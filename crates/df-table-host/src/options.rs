//! The options of `serve` and the port of `dev`, read from the command line.
//!
//! It owns the option grammar and its defaults, and nothing else. The options and the `dev`
//! command line that only the developer API needs (`--port`, `--scenario`, `--scenario-shell`,
//! `dev`) exist with the `dev-surfaces` feature; the production host refuses them with
//! `OptionError::DevOnly`.

use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;

use df_campaign::table_link::descriptor::ExpectedPlacement;
use df_campaign::table_link::{PlacementId, WireIdentity};

use crate::custody::CustodyMode;

/// The loopback port of the developer API and the viewer when `--port` is not given, and of the
/// `dev` verbs when neither `--port` nor `DF_TABLE_PORT` names one.
#[cfg(feature = "dev-surfaces")]
pub const DEFAULT_PORT: u16 = 7878;
/// The kind directory when `--kinds` is not given, relative to where the host is started.
pub const DEFAULT_KIND_DIRECTORY: &str = "assets/canvas/kinds";
/// The playground's page, theme and fixtures when `--playground` is not given.
pub const DEFAULT_PLAYGROUND_DIRECTORY: &str = "assets/playground";
/// The playground's compiled package when `--package` is not given
/// (see `development/playground.sh`).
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
               [--dev-playground | --no-playground] [--moves] [--quiet]
               [--expect-placement ID:GENERATION --bind ADDR --control ADDR [--custody-checks MODE]]

  --port N     loopback port for the viewer and the developer API (default 7878)
  --kinds DIR  directory of kind files (default assets/canvas/kinds, relative to here)
  --playground DIR  the playground's page, theme and fixtures (default assets/playground)
  --dev-playground  mount the /playground dev studio page (default: on in dev builds)
  --no-playground   do not mount /playground (only /tv and /play client pages stay live)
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
  --expect-placement, --bind, --control, --custody-checks  a placed start, which only the
               production host runs (see its usage); this build parses them and refuses to run

The API has no password: any process on this machine can drive it. It stays on the loopback
address. A phone on the player listener can change only what its own seat key holds: join or
leave a seat, choose a hero and make its look (the look's refines are paid image calls), say
ready or not ready, start the game (which runs the scenario, when one is named), say its hero's
lines when the table asks, and its page's own report.";

/// The usage text of `serve` in the production host: `--players N` and `--telemetry DIR` are
/// required, the package is a release package, and there is no developer API.
#[cfg(not(feature = "dev-surfaces"))]
pub const SERVE_USAGE: &str = "\
df-table serve (--players N | PLACED) [--kinds DIR] [--playground DIR] [--package DIR]
               --telemetry DIR [--moves] [--quiet]
  PLACED = --expect-placement ID:GENERATION --bind ADDR --control ADDR --release FILE
           [--custody-checks MODE]

  --players N  listen on port N of every network address (0.0.0.0) for phones: they get only
               the phone page at /play and the player routes (required unless placed)
  --expect-placement ID:GENERATION  a placed start: the 32-digit placement id and the generation
               the frame on stdin must name; the descriptor, its keys included, is read from
               stdin and from nowhere else (a refusal exits 64 to 74)
  --bind ADDR  the placed host's player listener (for the edge), as IP:PORT (placed only)
  --control ADDR  the control listener, `GET /control/status` behind an HMAC, as a loopback
               IP:PORT (placed only)
  --release FILE  the release's release.json: the client package is served only when it matches
               (exit 72 otherwise; placed only)
  --custody-checks MODE  `enforced` (default) refuses a machine that could write keys to disk;
               `preview` relaxes that for a loopback --bind (a local run), and says so
  --kinds DIR  directory of kind files (default assets/canvas/kinds, relative to here)
  --playground DIR  the playground's page, theme and fixtures (default assets/playground)
  --package DIR     the release package, built by `playground.sh build --release` (default
                    artifacts/playground/pkg-release); a debug package is refused
  --telemetry DIR   the telemetry store root: the host's records go down the shared diagnostic
                    path to it, and the host does not start without it (required)
  --moves      also record moves, which are frequent (the log shows gaps without them)
  --quiet      do not echo audit lines to this terminal

This build has no developer API, no loopback listener, no scenario runner and no dev engine:
`--port`, `--scenario`, `--scenario-shell` and `--engine-store` are refused. A placed start
refuses `--players`.";

/// Why an option was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionError {
    Unknown(String),
    MissingValue(&'static str),
    BadPort(String),
    /// A value that is not an `IP:PORT` socket address.
    BadAddress(String),
    /// `--expect-placement` is not `<32 hexadecimal digits>:<generation>`.
    BadPlacement(String),
    /// `--custody-checks` is neither `enforced` nor `preview`.
    BadCustody(String),
    /// A placed start lacks this option, or this option was given without `--expect-placement`.
    PlacedNeeds(&'static str),
    /// A placed start does not take this option.
    PlacedRefuses(&'static str),
    /// This option must name a loopback address.
    NotLoopback(&'static str),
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
            Self::BadAddress(text) => write!(formatter, "'{text}' is not an IP:PORT address"),
            Self::BadPlacement(text) => write!(
                formatter,
                "'{text}' is not <32 hexadecimal digits>:<generation>"
            ),
            Self::BadCustody(text) => write!(
                formatter,
                "'{text}' is not a custody mode: use enforced or preview"
            ),
            Self::PlacedNeeds(option) => write!(
                formatter,
                "{option} belongs to a placed start, \
                 which needs --expect-placement, --bind and --control"
            ),
            Self::PlacedRefuses(option) => {
                write!(formatter, "a placed start does not take {option}")
            }
            Self::NotLoopback(option) => {
                write!(formatter, "{option} must be a loopback address here")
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

/// A placed start (`planning/hosted-placement.md` 2.3): which placement the stdin frame must
/// name, where the host listens and how strictly it checks its machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedOptions {
    expected: ExpectedPlacement,
    bind: SocketAddr,
    control: SocketAddr,
    release: PathBuf,
    custody: CustodyMode,
}

impl PlacedOptions {
    /// The placed options, checked as a whole: the control listener is on a loopback address, and
    /// the relaxed custody mode is only for a loopback `--bind`. The command line and every other
    /// caller get these checks, because there is no other way to make the value.
    pub fn new(
        expected: ExpectedPlacement,
        bind: SocketAddr,
        control: SocketAddr,
        release: PathBuf,
        custody: CustodyMode,
    ) -> Result<Self, OptionError> {
        if !control.ip().is_loopback() {
            return Err(OptionError::NotLoopback("--control"));
        }
        if custody == CustodyMode::Preview && !bind.ip().is_loopback() {
            return Err(OptionError::NotLoopback(
                "--bind with --custody-checks preview",
            ));
        }
        Ok(Self {
            expected,
            bind,
            control,
            release,
            custody,
        })
    }

    /// The placement and generation the frame must name (`--expect-placement`).
    pub fn expected(&self) -> &ExpectedPlacement {
        &self.expected
    }

    /// The player listener's address (`--bind`), behind the edge.
    pub fn bind(&self) -> SocketAddr {
        self.bind
    }

    /// The control listener's loopback address (`--control`).
    pub fn control(&self) -> SocketAddr {
        self.control
    }

    /// The release's `release.json` (`--release`), which the client package is checked against.
    pub fn release(&self) -> &std::path::Path {
        &self.release
    }

    /// Whether the custody checks are enforced or relaxed for a local run (`--custody-checks`).
    pub fn custody(&self) -> CustodyMode {
        self.custody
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
    /// Whether the `/playground` dev studio page is mounted on the loopback listener.
    #[cfg(feature = "dev-surfaces")]
    pub dev_playground: bool,
    /// The world bible file (`--world-bible`), when it is not the playground's own
    /// `world/bible.json`: the one place the bible is configured.
    pub world_bible: Option<PathBuf>,
    /// The placed start (`--expect-placement`, with `--bind` and `--control`), when this host is
    /// started by the placer: its descriptor then comes from stdin.
    pub placement: Option<PlacedOptions>,
    pub records_moves: bool,
    pub echoes_lines: bool,
}

fn parse_address(text: &str) -> Result<SocketAddr, OptionError> {
    text.parse::<SocketAddr>()
        .map_err(|_| OptionError::BadAddress(text.to_owned()))
}

fn parse_expected(text: &str) -> Result<ExpectedPlacement, OptionError> {
    let bad = || OptionError::BadPlacement(text.to_owned());
    let (id, generation) = text.split_once(':').ok_or_else(bad)?;
    Ok(ExpectedPlacement {
        placement_id: PlacementId::from_wire(id).ok_or_else(bad)?,
        generation: generation.parse().map_err(|_| bad())?,
    })
}

/// The placed options the command line gave, checked as a whole.
fn placed_options(
    expected: Option<ExpectedPlacement>,
    bind: Option<SocketAddr>,
    control: Option<SocketAddr>,
    release: Option<PathBuf>,
    custody: Option<CustodyMode>,
    players_port: Option<u16>,
) -> Result<Option<PlacedOptions>, OptionError> {
    let Some(expected) = expected else {
        let stray = [
            (bind.is_some(), "--bind"),
            (control.is_some(), "--control"),
            (release.is_some(), "--release"),
            (custody.is_some(), "--custody-checks"),
        ];
        return match stray.into_iter().find(|(given, _)| *given) {
            Some((_, option)) => Err(OptionError::PlacedNeeds(option)),
            None => Ok(None),
        };
    };
    if players_port.is_some() {
        return Err(OptionError::PlacedRefuses("--players"));
    }
    let bind = bind.ok_or(OptionError::PlacedNeeds("--bind"))?;
    let control = control.ok_or(OptionError::PlacedNeeds("--control"))?;
    let release = release.ok_or(OptionError::PlacedNeeds("--release"))?;
    let custody = custody.unwrap_or(CustodyMode::Enforced);
    PlacedOptions::new(expected, bind, control, release, custody).map(Some)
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
        #[cfg(feature = "dev-surfaces")]
        dev_playground: true,
        world_bible: None,
        placement: None,
        records_moves: false,
        echoes_lines: true,
    };
    let (mut expected, mut bind, mut control, mut release, mut custody) =
        (None, None, None, None, None);
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            #[cfg(not(feature = "dev-surfaces"))]
            "--port" | "--scenario" | "--scenario-shell" | "--engine-store"
            | "--dev-playground" | "--no-playground" => {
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
            "--expect-placement" => {
                let value = arguments
                    .next()
                    .ok_or(OptionError::MissingValue("--expect-placement"))?;
                expected = Some(parse_expected(value)?);
            }
            "--bind" => {
                let value = arguments
                    .next()
                    .ok_or(OptionError::MissingValue("--bind"))?;
                bind = Some(parse_address(value)?);
            }
            "--control" => {
                let value = arguments
                    .next()
                    .ok_or(OptionError::MissingValue("--control"))?;
                control = Some(parse_address(value)?);
            }
            "--release" => {
                let value = arguments
                    .next()
                    .ok_or(OptionError::MissingValue("--release"))?;
                release = Some(PathBuf::from(value));
            }
            "--custody-checks" => {
                let value = arguments
                    .next()
                    .ok_or(OptionError::MissingValue("--custody-checks"))?;
                custody = Some(match value.as_str() {
                    "enforced" => CustodyMode::Enforced,
                    "preview" => CustodyMode::Preview,
                    _ => return Err(OptionError::BadCustody(value.clone())),
                });
            }
            #[cfg(feature = "dev-surfaces")]
            "--dev-playground" => options.dev_playground = true,
            #[cfg(feature = "dev-surfaces")]
            "--no-playground" => options.dev_playground = false,
            "--moves" => options.records_moves = true,
            "--quiet" => options.echoes_lines = false,
            other => return Err(OptionError::Unknown(other.to_owned())),
        }
    }
    options.placement = placed_options(
        expected,
        bind,
        control,
        release,
        custody,
        options.players_port,
    )?;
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
