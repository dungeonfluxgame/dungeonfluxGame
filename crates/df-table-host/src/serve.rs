//! Starting the canvas and serving until it is interrupted.
//!
//! It owns startup, the terminal echo and the shutdown: a first interrupt stops accepting and
//! waits a short grace period for open connections, then closes the rest. It never decides what
//! the canvas does.
//!
//! With the `dev-surfaces` feature (on by default) it also serves the developer API on the
//! loopback address and can run a scenario. Without it, which is the shipped host, there is only
//! the player listener, `--players N` is required, and the loopback listener, the developer API
//! and the scenario do not exist.
//!
//! With `--players N` it also starts the player listener (`player`) on every network address and
//! says where the phone page is; the developer API stays on the loopback address. The player
//! listener and its watch stop when serving ends.
//!
//! It also composes the shared diagnostic path when `--telemetry DIR` names a store root: the
//! canvas sink's records then reach the telemetry store too, and `HOST shared_path` says whether
//! they do. The store is drained and stopped when serving ends, a failure to listen included.

use std::fmt;
use std::io::{ErrorKind, Write};
use std::sync::Arc;

#[cfg(feature = "dev-surfaces")]
use tokio::sync::Notify;

use df_table::canvas::Canvas;
use df_table::event::TableEvent;
use df_table::kind::KindRegistry;
use df_table::ports::EventSink;

#[cfg(not(feature = "dev-surfaces"))]
use crate::custody::CustodyPaths;
#[cfg(not(feature = "dev-surfaces"))]
use crate::descriptor::{BindRole, PackSource};
use crate::descriptor::{PlacedError, PlacedStart};
use crate::engine::commit::RestoreError;
#[cfg(feature = "dev-surfaces")]
use crate::engine::commit::{FileCommitStore, RealFs};
#[cfg(feature = "dev-surfaces")]
use crate::engine::committer::OpenedStore;
#[cfg(feature = "dev-surfaces")]
use crate::engine::limits::{FAULT_FLUSH_MS, STORE_OPEN_DEADLINE_MS};
use crate::engine::setup::{EngineStartError, StartCause};
use crate::event_log::{EventLog, install_as_audit_sink, release_audit_sink};
use crate::kind_files::load_kind_files_async;
use crate::limits::{SHUTDOWN_CUT, SHUTDOWN_GRACE};
use crate::observe::{
    ComposedSharedPath, EventLevel, HostEventSink, SharedPathCause, WallClock, compose_shared_path,
    shared_path_line,
};
use crate::options::ServeOptions;
use crate::playground::PlaygroundFiles;
#[cfg(feature = "dev-surfaces")]
use crate::seat::scenario::{Scenario, ShellMissing, find_shell};
use crate::server;
use crate::sink::{LineEcho, TERMINAL_FALLBACK_FILE, TerminalWriter};
use crate::state::AppState;

/// Stops a background task when serving ends by any route, including an early return.
struct StopWhenDropped<T = ()>(tokio::task::JoinHandle<T>);

/// Holds the log as the libraries' audit sink for as long as the host runs, on every way out.
struct AuditSinkHeld(Arc<EventLog>);

impl Drop for AuditSinkHeld {
    fn drop(&mut self) {
        release_audit_sink(&self.0);
    }
}

impl<T> StopWhenDropped<T> {
    /// Aborts the task and waits until it has ended, so nothing it records comes after this.
    async fn stop(&mut self) {
        self.0.abort();
        // The task was cancelled or had ended: either way it is over.
        let _ = (&mut self.0).await;
    }
}

impl<T> Drop for StopWhenDropped<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Why serving stopped with a failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServeError {
    #[cfg(feature = "dev-surfaces")]
    Listen { port: u16, kind: ErrorKind },
    /// The player listener could not listen on every network address at `port`.
    ListenPlayers { port: u16, kind: ErrorKind },
    /// The interrupt handler could not be installed, so the host could not be stopped cleanly.
    Interrupt(ErrorKind),
    /// The listener or a connection failed while serving.
    Serving(ErrorKind),
    /// A scenario is named but no bash to run its runner was found.
    #[cfg(feature = "dev-surfaces")]
    ScenarioShell(ShellMissing),
    /// The environment asks for a fixture host (`DF_FIXTURE_HOST`) that cannot be set up.
    #[cfg(feature = "dev-surfaces")]
    Fixture(crate::fixture_host::FixtureError),
    /// The production host has no developer listener, so with no `--players N` it would listen
    /// nowhere.
    #[cfg(not(feature = "dev-surfaces"))]
    NoPlayerListener,
    /// The production host refuses a client package that is not a release build with a readable
    /// manifest (`playground::package`).
    #[cfg(not(feature = "dev-surfaces"))]
    Package(crate::playground::package::PackageError),
    /// The host could not confirm that every connection and every seat action ended before it
    /// reported that it had stopped.
    TeardownIncomplete,
    /// The production host needs `--telemetry DIR`: without a durable record of what it does it
    /// does not start.
    #[cfg(not(feature = "dev-surfaces"))]
    TelemetryRequired,
    /// The telemetry store under `--telemetry DIR` could not be opened, so nothing was served.
    #[cfg(not(feature = "dev-surfaces"))]
    TelemetryUnavailable,
    /// The telemetry store did not confirm every record before it stopped, or a library audit
    /// line reached no record while the host ran.
    #[cfg(not(feature = "dev-surfaces"))]
    TelemetryNotDrained,
    /// Another df-observe audit sink already takes the libraries' audit lines in this process,
    /// so they would never reach the production host's durable record.
    #[cfg(not(feature = "dev-surfaces"))]
    AuditSinkTaken,
    /// The package carries a different SRD ruleset than the one this process already holds.
    #[cfg(not(feature = "dev-surfaces"))]
    RulesetConflict,
    /// A placed start (`--expect-placement`) did not pass its checks or could not bind: its typed
    /// exit is 64 to 73 (`descriptor`).
    Placed(PlacedError),
    /// The engine would not start over the store it was given, so nothing was served.
    Engine(EngineRefusal),
    /// The store holds a saved world that the content cannot stand under (the manifest or the
    /// bible is missing or invalid, or the world is at a place the content does not supply): the
    /// host does not start and change the world quietly.
    Content(crate::world::content::ContentError),
}

/// Why the engine refused to start: the closed cause, the store's own refusal when that was it,
/// and the sentence for the terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineRefusal {
    pub cause: StartCause,
    pub store: Option<RestoreError>,
    pub detail: String,
}

impl From<&EngineStartError> for EngineRefusal {
    fn from(error: &EngineStartError) -> Self {
        Self {
            cause: error.cause(),
            store: match error {
                EngineStartError::Store(restore) => Some(*restore),
                _ => None,
            },
            detail: error.to_string(),
        }
    }
}

impl ServeError {
    /// The exit code of the process: 67 a store held by another process, 73 a store that is
    /// unavailable, 69 one that is corrupt or of a format this build does not read, 70 one that
    /// changed under its lock, 66 any other refusal of the engine (a saved table it cannot
    /// rebuild, a configuration), and 1 anything else.
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Engine(refusal) => match refusal.store {
                Some(RestoreError::Locked) => 67,
                Some(RestoreError::Unavailable { .. }) => 73,
                Some(RestoreError::Corrupt { .. } | RestoreError::Unsupported { .. }) => 69,
                Some(RestoreError::AuthorityLost) => 70,
                Some(RestoreError::NotRetained { .. }) | None => 66,
            },
            Self::Content(_) => 66,
            Self::Placed(error) => error.exit_code(),
            _ => 1,
        }
    }
}

impl fmt::Display for ServeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            #[cfg(feature = "dev-surfaces")]
            Self::Listen { port, kind } => {
                write!(formatter, "cannot listen on 127.0.0.1:{port}: {kind}")
            }
            Self::ListenPlayers { port, kind } => {
                write!(
                    formatter,
                    "cannot listen for players on 0.0.0.0:{port}: {kind}"
                )
            }
            Self::Interrupt(kind) => write!(formatter, "cannot watch for Ctrl-C: {kind}"),
            Self::Serving(kind) => write!(formatter, "serving stopped: {kind}"),
            #[cfg(feature = "dev-surfaces")]
            Self::ScenarioShell(missing) => missing.fmt(formatter),
            #[cfg(feature = "dev-surfaces")]
            Self::Fixture(error) => error.fmt(formatter),
            #[cfg(not(feature = "dev-surfaces"))]
            Self::Package(error) => error.fmt(formatter),
            Self::TeardownIncomplete => write!(
                formatter,
                "the host could not confirm that every connection and seat action ended"
            ),
            #[cfg(not(feature = "dev-surfaces"))]
            Self::TelemetryRequired => write!(
                formatter,
                "this host needs --telemetry DIR: it does not run without a durable record"
            ),
            #[cfg(not(feature = "dev-surfaces"))]
            Self::TelemetryUnavailable => {
                write!(formatter, "the telemetry store could not be opened")
            }
            #[cfg(not(feature = "dev-surfaces"))]
            Self::RulesetConflict => write!(
                formatter,
                "this process already holds another SRD ruleset than the package's"
            ),
            #[cfg(not(feature = "dev-surfaces"))]
            Self::TelemetryNotDrained => write!(
                formatter,
                "the telemetry store did not confirm every record before it stopped"
            ),
            #[cfg(not(feature = "dev-surfaces"))]
            Self::AuditSinkTaken => write!(
                formatter,
                "another sink takes the libraries' audit lines in this process"
            ),
            Self::Placed(error) => error.fmt(formatter),
            Self::Engine(refusal) => {
                write!(formatter, "the engine did not start: {}", refusal.detail)
            }
            Self::Content(error) => {
                write!(
                    formatter,
                    "the content cannot stand under the saved world: {error}"
                )
            }
            #[cfg(not(feature = "dev-surfaces"))]
            Self::NoPlayerListener => {
                write!(
                    formatter,
                    "this host needs --players N: it has no other listener"
                )
            }
        }
    }
}

impl std::error::Error for ServeError {}

/// Writes one line to the terminal. A closed terminal drops the line: it must not stop the table.
/// The echo of audit lines does not use this: its `TerminalWriter` records a failed write.
pub fn write_terminal_line(line: &str) {
    let _ = writeln!(std::io::stdout().lock(), "{line}");
}

/// Starts the canvas and serves until interrupted (Ctrl-C). `announce` receives each startup line.
pub async fn run_serve(options: ServeOptions, announce: impl Fn(&str)) -> Result<(), ServeError> {
    run_serve_until(options, announce, stop_signal()).await
}

/// Completes on the first Ctrl-C or, on Unix, `SIGTERM`: both take the one shutdown path.
async fn stop_signal() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            interrupted = tokio::signal::ctrl_c() => interrupted,
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}

/// `run_serve` that stops when `interrupt` completes: the shutdown path is the same one an
/// interrupt takes (a `SHUTDOWN_GRACE` for open connections, then the telemetry drain). An
/// `Err` from `interrupt` means the interrupt could not be watched and ends serving with
/// `ServeError::Interrupt`.
pub async fn run_serve_until(
    options: ServeOptions,
    announce: impl Fn(&str),
    interrupt: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<(), ServeError> {
    // A placed start has a frame to read first: it comes in through `run_placed_until`.
    if options.placement.is_some() {
        return Err(ServeError::Placed(PlacedError::PlacedEntry));
    }
    serve_started(options, None, announce, interrupt).await
}

/// Starts the host the placer placed (`--expect-placement`): the descriptor is read from stdin,
/// and nothing is listened on before it, the custody check and its own checks have passed.
/// Serves until interrupted like [`run_serve`].
pub async fn run_placed(options: ServeOptions, announce: impl Fn(&str)) -> Result<(), ServeError> {
    run_placed_until(
        options,
        crate::descriptor::stdin_pipe(),
        announce,
        stop_signal(),
    )
    .await
}

/// [`run_placed`] over any reader of the frame and any interrupt, for tests. A host built with the
/// developer API refuses (`PlacedError::DevelopmentBuild`): the placer only runs production
/// builds, and says which kind a binary is with `df-table build-profile`.
pub async fn run_placed_until(
    options: ServeOptions,
    frame: impl tokio::io::AsyncRead + Unpin,
    announce: impl Fn(&str),
    interrupt: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<(), ServeError> {
    #[cfg(feature = "dev-surfaces")]
    {
        let _ = (options, frame, announce, interrupt);
        Err(ServeError::Placed(PlacedError::DevelopmentBuild))
    }
    #[cfg(not(feature = "dev-surfaces"))]
    {
        let Some(placed) = options.placement.clone() else {
            return Err(ServeError::Placed(PlacedError::PlacedEntry));
        };
        let start = PlacedStart::begin(frame, &placed, CustodyPaths::system())
            .await
            .map_err(ServeError::Placed)?;
        serve_started(options, Some(start), announce, interrupt).await
    }
}

/// The host's whole start and serve, for a plain host (`placed` is `None`) and a placed one.
async fn serve_started(
    options: ServeOptions,
    placed: Option<PlacedStart>,
    announce: impl Fn(&str),
    interrupt: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<(), ServeError> {
    // A development host never has a placed start (`run_placed_until` refuses it first).
    #[cfg(feature = "dev-surfaces")]
    let _ = placed;
    // The fixture host the environment asks for is set up before any provider is composed.
    #[cfg(feature = "dev-surfaces")]
    crate::fixture_host::install().map_err(ServeError::Fixture)?;
    // A scenario that could not run is refused before anything starts.
    #[cfg(feature = "dev-surfaces")]
    let scenario_shell = match &options.scenario {
        Some(_) => Some(
            find_shell(options.scenario_shell.as_deref())
                .await
                .map_err(ServeError::ScenarioShell)?,
        ),
        None => None,
    };
    // A package that is not a release build is refused before anything starts.
    #[cfg(not(feature = "dev-surfaces"))]
    let verified_package = {
        let package = options.package_directory.clone();
        tokio::task::spawn_blocking(move || crate::playground::package::load_package(&package))
            .await
            // A stopped blocking task read nothing the host can serve.
            .unwrap_or(Err(crate::playground::package::PackageError::Unreadable(
                ErrorKind::Interrupted,
            )))
    };
    // A placed host exits 72 for a package it refuses; any other host reports the package error.
    #[cfg(not(feature = "dev-surfaces"))]
    let verified_package = match verified_package {
        Ok(package) => package,
        Err(error) if placed.is_some() => {
            announce(&error.to_string());
            return Err(ServeError::Placed(PlacedError::PackInvalid(
                PackSource::Package,
            )));
        }
        Err(error) => return Err(ServeError::Package(error)),
    };
    // A placed host serves the package only when it is the release `release.json` describes: the
    // boot module, the loader and the module, each by the digest the loader computed.
    #[cfg(not(feature = "dev-surfaces"))]
    let release_seal = match (&placed, &options.placement) {
        (Some(_), Some(placement)) => {
            Some(sealed_release(placement.release(), &verified_package, &announce).await?)
        }
        _ => None,
    };
    // Placed hosts read provider keys strictly from the descriptor frame; standalone hosts may
    // explicitly opt into process environment credentials (`DF_TABLE_ENV_CREDENTIALS=true`).
    #[cfg(not(feature = "dev-surfaces"))]
    let _credentials_held = match placed.as_ref() {
        Some(start) => Some(crate::credentials::install(
            crate::credentials::HostCredentials::from_grant(&start.descriptor.providers),
        )),
        None if crate::credentials::env_credentials_enabled() => Some(crate::credentials::install(
            crate::credentials::HostCredentials::from_environment(),
        )),
        None => None,
    };
    // The production host does not run without a durable telemetry store.
    #[cfg(not(feature = "dev-surfaces"))]
    if options.telemetry_root.is_none() {
        return Err(ServeError::TelemetryRequired);
    }
    // The log becomes the libraries' audit sink only once its durable tap is set and the host is
    // bound (below): a start that fails never takes the lines of a host already running, and a
    // line never reaches a log that cannot deliver it.
    let log = Arc::new(EventLog::default());
    // Moves are verbose events: left out unless asked for, and then counted as filtered.
    let level = if options.records_moves {
        EventLevel::Verbose
    } else {
        EventLevel::Always
    };
    // Opening the telemetry store is disk work, so it runs off the async workers.
    let root = options.telemetry_root.clone();
    let root_set = root.is_some();
    let (shared_path, shared_path_audit) =
        tokio::task::spawn_blocking(move || compose_shared_path(root.as_deref()))
            .await
            // A blocking task that panicked or was cancelled opened nothing the host can use.
            .unwrap_or_else(|_| {
                let cause = Some(SharedPathCause::Unavailable);
                (None, shared_path_line(root_set, cause))
            });
    if shared_path.is_none() && root_set {
        announce("the telemetry store could not be opened; records stay in this process");
        #[cfg(not(feature = "dev-surfaces"))]
        return Err(ServeError::TelemetryUnavailable);
    }
    // The ruleset the host plays by is the package's own, made from its verified bytes here and
    // installed only once everything that can fail has not (the port is bound): a start that
    // fails pins nothing in the process.
    #[cfg(not(feature = "dev-surfaces"))]
    let ruleset = match verified_package.ruleset() {
        Ok(ruleset) => ruleset,
        Err(error) => {
            stop_shared_path(shared_path, &announce).await;
            return Err(ServeError::Package(error));
        }
    };
    // Nothing queries the canvas's history (its lines are read), so it keeps none.
    let sink =
        HostEventSink::without_history(Arc::clone(&log), Arc::new(WallClock)).with_level(level);
    let sink = match &shared_path {
        Some(path) => sink.with_outlet(path.outlet()),
        None => sink,
    };
    let registry = match load_kind_files_async(options.kind_directory.clone()).await {
        Ok(registry) => registry,
        Err(problems) => {
            announce(&format!(
                "the kind files have problems, starting with no kinds:\n{problems}"
            ));
            sink.record(&TableEvent::KindsRejected {
                errors: problems.len(),
            });
            KindRegistry::default()
        }
    };
    let kinds = registry.len();
    let echo = options.echoes_lines.then(|| {
        let mut terminal = TerminalWriter::new(
            Arc::clone(&log),
            options.playground_directory.join(TERMINAL_FALLBACK_FILE),
        );
        LineEcho::starting_after(&log, move |line| terminal.write_line(line))
    });
    let playground_files = PlaygroundFiles::new(
        options.playground_directory.clone(),
        options.package_directory.clone(),
    );
    let playground_files = match options.world_bible.clone() {
        Some(file) => playground_files.with_world_bible(file),
        None => playground_files,
    };
    #[cfg(not(feature = "dev-surfaces"))]
    let playground_files = playground_files.with_package(verified_package);
    let state = Arc::new(AppState::new(
        Canvas::new(registry),
        sink,
        echo,
        options.kind_directory.clone(),
        playground_files,
    ));
    // Every line that reaches the log (the host's own, and the libraries' through df-observe) is
    // also given to the sink's outlets, so the durable store holds it. The tap holds the state
    // weakly: the state owns the log.
    let tapped = Arc::downgrade(&state);
    log.set_tap(move |line| {
        if let Some(state) = tapped.upgrade() {
            state.sink().deliver_line(line);
        }
    });
    state.record_line(shared_path_audit);
    // The production host composes no world owner until the runner does
    // (`planning/in-host-runner.md` A18, S5): it starts and stays not ready
    // (`Readiness::AwaitingRunner`), so no play is admitted, and every change of the world is
    // refused `unavailable` and nothing is kept in memory. Standalone multi-session deployments
    // (`DF_TABLE_STANDALONE_SESSIONS=true`) compose an isolated engine per `/s/<session_id>`
    // table on demand instead of sharing a single root table.
    #[cfg(not(feature = "dev-surfaces"))]
    if placed.is_none() && crate::sessions::standalone_sessions_from_env() {
        state.record_line("SESSION standalone_sessions=enabled mode=per_session_engine".to_owned());
    } else {
        state.record_line(
            "WORLD owner none world_changes=refused reason=no_production_owner".to_owned(),
        );
    }
    // Never serve a shared global `/tv` room on production or multi-session hosts: players and TVs
    // must enter through their isolated `/s/<session_id>/tv` and `/s/<session_id>/play` URLs.
    #[cfg(not(feature = "dev-surfaces"))]
    if placed.is_none() {
        state.set_refuse_bare_tv(true);
    }
    #[cfg(feature = "dev-surfaces")]
    if crate::sessions::standalone_sessions_from_env() {
        state.set_refuse_bare_tv(true);
    }
    state.record_line(state.playground().restore_line());
    // The phone's look and hero routes need the host's one look studio; the development host
    // starts it with its services routes.
    #[cfg(not(feature = "dev-surfaces"))]
    {
        crate::look::routes::start_studio(&state);
        if state.imagegen_required() && !state.look().is_some_and(|look| look.generates()) {
            state.record_line_and_echo(
                "IMAGEGEN startup_warning enabled=false \
                 detail=live_play_blocked_until_imagegen_configured"
                    .to_owned(),
            );
            announce(
                "WARNING: image generation is disabled; live play and hero lock-in are blocked \
                 (set DF_IMAGERY_MODE=live and DF_IMAGERY_BACKEND=openai with DF_OPENAI_API_KEY)",
            );
        }
    }
    // Show a fixture from the first request: the host reconciles what is shown with the files at
    // startup and when a fixture is written or removed, never when a page reads.
    if let Err(problem) = crate::playground::reconcile_fixtures(&state) {
        announce(&format!(
            "the playground's fixtures could not be read: {}",
            problem
        ));
    }
    state.echo_new_lines();
    #[cfg(feature = "dev-surfaces")]
    let engine_watch = match options.engine_store.clone() {
        Some(directory) => match start_file_engine(&state, directory).await {
            Ok(watch) => Some(watch),
            Err(error) => {
                // Nothing listens yet, so the records written so far are drained as at any other
                // end.
                stop_shared_path(shared_path, &announce).await;
                return Err(error);
            }
        },
        None => None,
    };
    let listened = match listen_all(&options).await {
        Ok(listened) => listened,
        Err(error) => {
            // The records written before the failure (the shared path line, rejected kinds) still
            // reach the store: it is drained and stopped as at any other end of serving.
            stop_shared_path(shared_path, &announce).await;
            return Err(error);
        }
    };
    // A placed host answers, and writes every link, as the table's own origin; a standalone host
    // behind a reverse proxy honors `DF_GAMEPLAY_PUBLIC_URL` and `DF_GAMEPLAY_ALLOWED_ORIGINS`.
    #[cfg(not(feature = "dev-surfaces"))]
    let listened = match &placed {
        Some(start) => {
            state.set_public_origin(&start.descriptor.public_origin);
            Listened {
                players: listened
                    .players
                    .with_public_origin(&start.descriptor.public_origin),
                control: listened.control,
            }
        }
        None => {
            let (canonical_origin, allowed_origins) = standalone_public_origins();
            if let Some(origin) = &canonical_origin {
                state.set_public_origin(origin);
            }
            let players = if allowed_origins.is_empty() {
                listened.players
            } else {
                listened.players.with_public_origins(allowed_origins)
            };
            Listened {
                players,
                control: listened.control,
            }
        }
    };
    #[cfg(feature = "dev-surfaces")]
    let listened = {
        let (canonical_origin, allowed_origins) = standalone_public_origins();
        if let Some(origin) = &canonical_origin {
            state.set_public_origin(origin);
        }
        let players = listened.players.map(|players| {
            if allowed_origins.is_empty() {
                players
            } else {
                players.with_public_origins(allowed_origins)
            }
        });
        Listened {
            players,
            dev: listened.dev,
        }
    };
    // Bound: the ruleset is installed now. A process holds one: a package that carries another
    // than is installed is refused, never served under it.
    #[cfg(not(feature = "dev-surfaces"))]
    {
        let wanted = ruleset.identity().clone();
        if df_rules::srd::install(ruleset).is_err()
            && df_rules::srd::ruleset().identity() != &wanted
        {
            drop(listened);
            stop_shared_path(shared_path, &announce).await;
            return Err(ServeError::RulesetConflict);
        }
    }
    // Bound, and the log's tap is set: the libraries' audit lines come here from now on. What
    // they recorded before reached no host of this one's and is counted, and said in the record;
    // a line lost from here on fails the stop (below).
    let lost_before = crate::event_log::lost_audit_lines();
    if !install_as_audit_sink(&log) {
        announce("another sink already takes the libraries' audit lines in this process");
        // The production host's record is durable: lines it would never see are not served.
        #[cfg(not(feature = "dev-surfaces"))]
        {
            drop(listened);
            stop_shared_path(shared_path, &announce).await;
            return Err(ServeError::AuditSinkTaken);
        }
    }
    let audit_sink = AuditSinkHeld(Arc::clone(&log));
    state.record_line(format!("HOST audit_sink lost_before_start={lost_before}"));
    state.emit_structured_log(
        "info",
        "HOST",
        "startup",
        std::collections::BTreeMap::from([
            ("kinds".to_owned(), kinds.to_string()),
            ("build_profile".to_owned(), crate::BUILD_PROFILE.to_owned()),
        ]),
    );
    // Every listener the host owns is announced as it is found bound: a test reads these lines
    // for the host's own listeners.
    #[cfg(feature = "dev-surfaces")]
    {
        announce(&format!(
            "listener role=developer address={}",
            listened.dev.1
        ));
        if let Some(players) = &listened.players {
            announce(&format!("listener role=players port={}", players.port()));
        }
    }
    #[cfg(not(feature = "dev-surfaces"))]
    announce(&format!(
        "listener role=players port={}",
        listened.players.port()
    ));
    #[cfg(not(feature = "dev-surfaces"))]
    if let Some((_, port)) = &listened.control {
        announce(&format!("listener role=control port={port}"));
    }
    #[cfg(feature = "dev-surfaces")]
    let address = listened.dev.1;
    #[cfg(feature = "dev-surfaces")]
    {
        let playground_note = if options.dev_playground {
            format!("playground on http://{address}/playground")
        } else {
            "playground disabled (--no-playground)".to_owned()
        };
        announce(&format!(
            "df-table canvas on http://{address}/ with {kinds} kinds from {}\n\
             tv on http://{address}/tv | phone on http://{address}/play\n\
             {playground_note}",
            options.kind_directory.display()
        ));
    }
    #[cfg(not(feature = "dev-surfaces"))]
    announce(&format!(
        "df-table host with {kinds} kinds from {}",
        options.kind_directory.display()
    ));
    let first_ask = state.seats().talk().first_ask();
    state.record_line(format!("SEAT asks_seeded first={first_ask} reason=boot"));
    #[cfg(feature = "dev-surfaces")]
    if let (Some(beats), Some(shell)) = (&options.scenario, scenario_shell) {
        announce(&format!(
            "scenario for the table: {} (shell {})",
            beats.display(),
            shell.display()
        ));
        state.record_line(format!(
            "SCENARIO configured beats={} shell={}",
            beats.display(),
            shell.display()
        ));
        state
            .seats()
            .set_scenario(Scenario::new(beats.clone(), shell, address.port()));
        // The table starts in the lobby: no seat plays a day left from an earlier host.
        crate::seat::scenario::clear_bindings(&state).await;
    }
    #[cfg(feature = "dev-surfaces")]
    let (listener, dev_player_tasks) = (
        listened.dev.0,
        listened.players.map(|players| {
            start_players(
                players,
                &state,
                &announce,
                address,
                crate::player::StopSignals::never(),
            )
        }),
    );
    #[cfg(not(feature = "dev-surfaces"))]
    let (graceful, graceful_signal) = tokio::sync::watch::channel(false);
    #[cfg(not(feature = "dev-surfaces"))]
    let (cut, cut_signal) = tokio::sync::watch::channel(false);
    #[cfg(not(feature = "dev-surfaces"))]
    let mut control_task = start_control(
        listened.control,
        placed,
        release_seal,
        &state,
        crate::player::StopSignals {
            graceful: graceful_signal.clone(),
            cut: cut_signal.clone(),
        },
    );
    #[cfg(not(feature = "dev-surfaces"))]
    let player_tasks = start_players(
        listened.players,
        &state,
        &announce,
        crate::player::StopSignals {
            graceful: graceful_signal,
            cut: cut_signal,
        },
    );
    // Reconcile creation state and open the pre-lobby TV landing page (`ui_home.json`) in front
    // of the lobby.
    let opening = Arc::clone(&state);
    let mut lobby = StopWhenDropped(tokio::spawn(async move {
        crate::creation::reconcile_lobby(&opening).await;
        if let Err(error) = crate::seat::lobby::show_home(&opening).await {
            opening.record_line(format!("HOST pre_lobby fixture_refused error={error}"));
        }
    }));

    let mut clock = StopWhenDropped(server::spawn_clock(Arc::clone(&state)));
    let mut files = StopWhenDropped(crate::playground::spawn_files_watch(Arc::clone(&state)));
    let echoing = Arc::clone(&state);
    #[cfg(feature = "dev-surfaces")]
    let ended = serve_dev_listener(
        listener,
        state,
        options.dev_playground,
        &announce,
        interrupt,
    )
    .await;
    #[cfg(not(feature = "dev-surfaces"))]
    let ended = serve_players_only(
        player_tasks,
        &graceful,
        &cut,
        &announce,
        &mut control_task,
        interrupt,
    )
    .await;
    // A control listener that stopped under a serving host is on the record.
    #[cfg(not(feature = "dev-surfaces"))]
    if matches!(&ended, Err(ServeError::Placed(PlacedError::ControlLost))) {
        echoing.record_line("PLACEMENT control_lost".to_owned());
    }
    // Every producer of records stops, and is awaited, before the work and the telemetry are
    // settled: the lobby, the clock, the files watch and, in the dev profile, the player listener
    // (which has no stop signal there).
    lobby.stop().await;
    clock.stop().await;
    files.stop().await;
    #[cfg(not(feature = "dev-surfaces"))]
    if let Some(control) = &mut control_task {
        control.stop().await;
    }
    #[cfg(feature = "dev-surfaces")]
    if let Some((mut serving, mut watch)) = dev_player_tasks {
        serving.stop().await;
        watch.stop().await;
    }
    // A request the listener cut leaves its work running: the host is not stopped, and its
    // telemetry is not drained, until that work ends or is aborted and reported.
    let result = match echoing
        .owned_work()
        .finish(SHUTDOWN_GRACE, SHUTDOWN_CUT)
        .await
    {
        Ok(()) => ended,
        Err(unfinished) => {
            announce(&format!(
                "{} seat actions did not finish in time and were stopped",
                unfinished.0
            ));
            ended.and(Err(ServeError::TeardownIncomplete))
        }
    };
    // A write that is answered within the grace finishes; one that is not faults the owner.
    #[cfg(feature = "dev-surfaces")]
    let mut engine_unresolved = false;
    #[cfg(feature = "dev-surfaces")]
    if options.engine_store.is_some()
        && let Ok(engine) = echoing.engine()
        && engine.stop(SHUTDOWN_GRACE).await == crate::engine::handle::Stopped::TimedOut
    {
        announce("the engine's store did not finish its write in time; it was left to the process");
        // The owner is ending the write it gave up on: its own terminal record, not this
        // timeout, says how the host ends, so it is waited for (bounded) before anything else.
        if let Some(watch) = &engine_watch {
            let mut ended = watch.ended.clone();
            let _ = tokio::time::timeout(SHUTDOWN_GRACE, ended.wait_for(Option::is_some)).await;
            // An owner that has still said nothing is not a clean stop: it is reported as one
            // that did not finish, and never as success.
            engine_unresolved = watch.ended.borrow().is_none();
        }
    }
    // A fault or an interrupt may be seen first by either path; the engine's own record of how it
    // ended decides, so the exit code does not depend on which task ran first.
    #[cfg(feature = "dev-surfaces")]
    if let Some(watch) = &engine_watch {
        let reason = *watch.ended.borrow();
        if let Some(reason) = reason {
            end_process(&echoing, reason).await;
        }
    }
    // A day the table was playing stops with the host: its runner is the host's child.
    if let Some(scenario) = echoing.seats().scenario() {
        scenario.stop(&echoing).await;
    }
    // The last audit lines before the stop (a final arrival, a reject) reach the terminal.
    echoing.echo_new_lines();
    if !echoing.finish_echo(SHUTDOWN_GRACE) {
        announce("the terminal did not take the last audit lines in time");
    }
    let drained = stop_shared_path(shared_path, &announce).await;
    drop(audit_sink);
    // A library line that reached no log while this host held the sink (one recorded from inside
    // the sink, or while another start's log had been released) is a gap in the record too.
    let lost = crate::event_log::lost_audit_lines().saturating_sub(lost_before);
    if lost > 0 {
        announce(&format!(
            "{lost} audit lines of the libraries reached no record while the host ran"
        ));
    }
    // The production host's record is durable: a stop that cannot confirm it is not a clean one.
    #[cfg(not(feature = "dev-surfaces"))]
    if !drained || lost > 0 {
        return result.and(Err(ServeError::TelemetryNotDrained));
    }
    #[cfg(feature = "dev-surfaces")]
    let _ = drained;
    #[cfg(feature = "dev-surfaces")]
    if engine_unresolved {
        return result.and(Err(ServeError::TeardownIncomplete));
    }
    result
}

/// Reads `DF_GAMEPLAY_PUBLIC_URL` (canonical public origin for QR/join links) and
/// `DF_GAMEPLAY_ALLOWED_ORIGINS` (comma-separated additional reverse-proxy origins) for
/// standalone multi-session hosts.
fn standalone_public_origins() -> (Option<String>, Vec<String>) {
    let mut origins = Vec::new();
    let canonical = crate::environment::text("DF_GAMEPLAY_PUBLIC_URL")
        .map(|raw| raw.trim().trim_end_matches('/').to_owned())
        .filter(|raw| !raw.is_empty());
    if let Some(origin) = &canonical {
        origins.push(origin.clone());
    }
    if let Some(raw_list) = crate::environment::text("DF_GAMEPLAY_ALLOWED_ORIGINS") {
        for entry in raw_list.split(',') {
            let trimmed = entry.trim().trim_end_matches('/');
            if !trimmed.is_empty() && !origins.iter().any(|existing| existing == trimmed) {
                origins.push(trimmed.to_owned());
            }
        }
    }
    (canonical, origins)
}

/// The listeners the host serves on: the player listener, and with the developer API its
/// loopback listener and address.
struct Listened {
    #[cfg(feature = "dev-surfaces")]
    players: Option<crate::player::PlayerListener>,
    #[cfg(not(feature = "dev-surfaces"))]
    players: crate::player::PlayerListener,
    /// A placed host's control listener and the port it is bound to.
    #[cfg(not(feature = "dev-surfaces"))]
    control: Option<(tokio::net::TcpListener, u16)>,
    #[cfg(feature = "dev-surfaces")]
    dev: (tokio::net::TcpListener, std::net::SocketAddr),
}

/// The player listener's serving task (which ends with the listener's result) and watching task:
/// they stop when it is dropped.
type PlayerTasks = (StopWhenDropped<std::io::Result<()>>, StopWhenDropped);

/// Announces where the phone page is and starts the player listener.
fn start_players(
    players: crate::player::PlayerListener,
    state: &Arc<AppState>,
    announce: &impl Fn(&str),
    #[cfg(feature = "dev-surfaces")] address: std::net::SocketAddr,
    stop: crate::player::StopSignals,
) -> PlayerTasks {
    for link in players.links() {
        announce(&format!("phone page: {link}"));
    }
    #[cfg(feature = "dev-surfaces")]
    announce(&format!(
        "phone page link and QR code: http://{address}{}",
        crate::player::path::PHONE_LINK
    ));
    let tasks = crate::player::start(players, state, stop);
    (StopWhenDropped(tasks.serving), StopWhenDropped(tasks.watch))
}

/// Binds every listener the host serves on.
#[cfg(feature = "dev-surfaces")]
async fn listen_all(options: &ServeOptions) -> Result<Listened, ServeError> {
    let dev = listen(options.port).await?;
    let players = listen_for_players(options.players_port).await?;
    Ok(Listened { players, dev })
}

/// Binds the player listener, and for a placed start the control listener beside it. A listener
/// that cannot bind is `BindFailed` (68) for a placed start.
#[cfg(not(feature = "dev-surfaces"))]
async fn listen_all(options: &ServeOptions) -> Result<Listened, ServeError> {
    let Some(placed) = &options.placement else {
        let players = listen_for_players(options.players_port)
            .await?
            .ok_or(ServeError::NoPlayerListener)?;
        return Ok(Listened {
            players,
            control: None,
        });
    };
    let bind_failed =
        |role, error: std::io::Error| ServeError::Placed(PlacedError::Bind(role, error.kind()));
    let players = crate::player::listen_on(placed.bind())
        .await
        .map_err(|error| bind_failed(BindRole::Players, error))?;
    let control = tokio::net::TcpListener::bind(placed.control())
        .await
        .map_err(|error| bind_failed(BindRole::Control, error))?;
    let port = control
        .local_addr()
        .map_err(|error| bind_failed(BindRole::Control, error))?
        .port();
    Ok(Listened {
        players,
        control: Some((control, port)),
    })
}

/// Reads `release.json` at `path` and checks the verified `package` against it. A refusal is
/// announced (it names no digest) and is exit 72.
#[cfg(not(feature = "dev-surfaces"))]
async fn sealed_release(
    path: &std::path::Path,
    package: &crate::playground::package::VerifiedPackage,
    announce: &impl Fn(&str),
) -> Result<crate::release::ReleaseSeal, ServeError> {
    let path = path.to_owned();
    let read = tokio::task::spawn_blocking(move || crate::release::read(&path))
        .await
        .unwrap_or(Err(crate::release::ReleaseError::Unreadable(
            ErrorKind::Interrupted,
        )));
    read.and_then(|release| release.verify(package))
        .inspect_err(|error| announce(&error.to_string()))
        .map_err(|_| ServeError::Placed(PlacedError::PackInvalid(PackSource::Release)))
}

/// Serves a placed host's control listener (`control`), and records that the host started. A plain
/// host has none.
#[cfg(not(feature = "dev-surfaces"))]
fn start_control(
    listener: Option<(tokio::net::TcpListener, u16)>,
    placed: Option<PlacedStart>,
    seal: Option<crate::release::ReleaseSeal>,
    state: &Arc<AppState>,
    stop: crate::player::StopSignals,
) -> Option<StopWhenDropped<std::io::Result<()>>> {
    use df_campaign::clock::SystemClock;
    use df_campaign::table_link::WireIdentity;
    use df_campaign::table_link::callback::ControlNonceCache;

    use crate::control::{AuditSink, ControlState, PlacedStatus};

    let ((listener, _), start) = listener.zip(placed)?;
    let status = Arc::new(PlacedStatus::new(&start, seal?));
    let descriptor = &start.descriptor;
    let mut span = df_observe::begin(
        &crate::descriptor::start_context(descriptor),
        crate::descriptor::START_SPAN,
    );
    let trace = descriptor
        .trace_parent
        .as_deref()
        .and_then(crate::descriptor::trace_id_of)
        .unwrap_or("none");
    state.record_line(format!(
        "PLACEMENT host_started placement={} generation={} session={} invocation={} custody={} \
         trace={trace} readiness=awaiting_runner",
        descriptor.placement_id.0.to_wire(),
        descriptor.generation,
        descriptor.session.0.to_wire(),
        start.invocation_id,
        start.custody.key(),
    ));
    let recorder = Arc::clone(state);
    let audit: AuditSink = Arc::new(move |line| recorder.record_line(line));
    let control = Arc::new(ControlState::new(
        descriptor.control_key.duplicate(),
        status,
        Arc::new(SystemClock),
        ControlNonceCache::default(),
        audit,
    ));
    span.finish_unmeasured("started");
    Some(StopWhenDropped(tokio::spawn(crate::control::serve(
        listener, control, stop,
    ))))
}

/// Serves the developer API's listener until interrupted, with a short grace for open
/// connections.
#[cfg(feature = "dev-surfaces")]
async fn serve_dev_listener(
    listener: tokio::net::TcpListener,
    state: Arc<AppState>,
    dev_playground: bool,
    announce: &impl Fn(&str),
    interrupt: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<(), ServeError> {
    let stop = Arc::new(Notify::new());
    let stopped = Arc::clone(&stop);
    let serving =
        server::serve_listener_with_playground(listener, state, dev_playground, async move {
            stopped.notified().await;
        });
    tokio::pin!(serving);
    tokio::select! {
        result = &mut serving => result.map_err(|error| ServeError::Serving(error.kind())),
        interrupt = interrupt => match interrupt {
            Err(error) => Err(ServeError::Interrupt(error.kind())),
            Ok(()) => {
                stop.notify_one();
                if let Ok(result) = tokio::time::timeout(SHUTDOWN_GRACE, &mut serving).await {
                    result.map_err(|error| ServeError::Serving(error.kind()))
                } else {
                    // The dev listener's connections are the framework's own tasks, which the
                    // host cannot confirm ended once the grace is over.
                    announce("open connections did not finish in time and were left to end");
                    Err(ServeError::TeardownIncomplete)
                }
            }
        },
    }
}

/// Completes when the control task ends, whatever it ends with (it never ends by itself), and
/// forgets it: it is joined. Never completes for a host that has none.
#[cfg(not(feature = "dev-surfaces"))]
async fn control_ended(control: &mut Option<StopWhenDropped<std::io::Result<()>>>) {
    let Some(task) = control.as_mut() else {
        return std::future::pending().await;
    };
    let _ = (&mut task.0).await;
    control.take();
}

/// Waits until interrupted, until the control listener stops, or until the player listener stops
/// serving. On an interrupt it sets
/// `graceful`, so the listener stops accepting and the requests in flight finish, and waits up to
/// `SHUTDOWN_GRACE` for that. Connections still open then are cut (`cut`) and given
/// `SHUTDOWN_CUT` to end, before the caller drains the telemetry.
#[cfg(not(feature = "dev-surfaces"))]
async fn serve_players_only(
    mut player_tasks: PlayerTasks,
    graceful: &tokio::sync::watch::Sender<bool>,
    cut: &tokio::sync::watch::Sender<bool>,
    announce: &impl Fn(&str),
    control: &mut Option<StopWhenDropped<std::io::Result<()>>>,
    interrupt: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<(), ServeError> {
    // How the listener task ended: its own failure (it records why, `HOST player_listener_stopped`)
    // is the host's whichever path sees it, so a fault met while stopping is never a clean stop.
    let listener_ended = |joined: Result<std::io::Result<()>, tokio::task::JoinError>| match joined
    {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(ServeError::Serving(error.kind())),
        Err(_) => Err(ServeError::TeardownIncomplete),
    };
    let outcome = tokio::select! {
        interrupt = interrupt => {
            let interrupted = interrupt.map_err(|error| ServeError::Interrupt(error.kind()));
            if interrupted.is_err() {
                interrupted
            } else {
            // A closed channel means the listener is already gone, which is what is wanted.
            let _ = graceful.send(true);
            // The listener task ends only when every connection task has: its end is the
            // confirmation that the teardown is complete.
            match tokio::time::timeout(SHUTDOWN_GRACE, &mut player_tasks.0.0).await {
                Ok(joined) => listener_ended(joined),
                Err(_) => {
                    announce("open connections did not finish in time; closing them");
                    let _ = cut.send(true);
                    match tokio::time::timeout(SHUTDOWN_CUT, &mut player_tasks.0.0).await {
                        Ok(joined) => listener_ended(joined),
                        Err(_) => {
                            announce("open connections did not close");
                            // Aborted and joined here, so nothing it owns outlives the drain.
                            player_tasks.0.stop().await;
                            Err(ServeError::TeardownIncomplete)
                        }
                    }
                }
            }
            }
        }
        () = control_ended(control) => {
            // The portal can no longer ask this host its status: it stops serving, at once.
            announce("the control listener stopped; the host stops");
            let _ = graceful.send(true);
            let _ = cut.send(true);
            player_tasks.0.stop().await;
            Err(ServeError::Placed(PlacedError::ControlLost))
        }
        joined = &mut player_tasks.0.0 => match listener_ended(joined) {
            // A listener never ends cleanly unless asked to stop: one that did serves nobody.
            Ok(()) => Err(ServeError::Serving(ErrorKind::Other)),
            failed => failed,
        },
    };
    // The watch is a producer too: it is aborted and joined here, before anything is drained.
    player_tasks.1.stop().await;
    outcome
}

/// The listener on `port` and the address it is bound to.
#[cfg(feature = "dev-surfaces")]
async fn listen(port: u16) -> Result<(tokio::net::TcpListener, std::net::SocketAddr), ServeError> {
    let listener = server::bind(port)
        .await
        .map_err(|error| ServeError::Listen {
            port,
            kind: error.kind(),
        })?;
    let address = listener
        .local_addr()
        .map_err(|error| ServeError::Serving(error.kind()))?;
    Ok((listener, address))
}

/// The player listener on `port`, when one is asked for.
async fn listen_for_players(
    port: Option<u16>,
) -> Result<Option<crate::player::PlayerListener>, ServeError> {
    let Some(port) = port else {
        return Ok(None);
    };
    crate::player::listen(port)
        .await
        .map(Some)
        .map_err(|error| ServeError::ListenPlayers {
            port,
            kind: error.kind(),
        })
}

/// Opens the file store under `directory` and starts the dev engine over it, before the host
/// listens. The open runs off the async workers within `STORE_OPEN_DEADLINE_MS`; a store that has
/// not answered by then ends the process (73) at once, since a teardown could wait on it. A store
/// that holds a saved table, is locked, corrupt or unavailable is a typed refusal and nothing is
/// served. The engine waits in `AppState` for the developer routes to take it, and a watch on its
/// end exits the host (`exit_when_engine_ends`).
#[cfg(feature = "dev-surfaces")]
async fn start_file_engine(
    state: &Arc<AppState>,
    directory: std::path::PathBuf,
) -> Result<EngineWatch, ServeError> {
    let deadline = std::time::Duration::from_millis(STORE_OPEN_DEADLINE_MS);
    let opening = tokio::task::spawn_blocking(move || {
        OpenedStore::open(Box::new(FileCommitStore::new(RealFs, directory)), deadline)
    });
    let opened =
        match tokio::time::timeout(deadline + std::time::Duration::from_secs(1), opening).await {
            Ok(Ok(opened)) => opened,
            // A task that panicked or never answered opened nothing; waiting on it is the
            // teardown this exit avoids.
            Ok(Err(_)) | Err(_) => std::process::exit(73),
        };
    let store = opened.map_err(|error| ServeError::Engine(EngineRefusal::from(&error)))?;
    // A saved world the content cannot supply is refused before the host listens: it is never
    // started over and quietly changed.
    if let crate::engine::commit::OpenOutcome::At(head) = &store.opened().outcome
        && let Ok(world) = crate::world::document::WorldDocument::from_segments(&head.segments)
    {
        // Read off the async workers and within a deadline of its own, as the store's open is.
        let files = state.playground().files().clone();
        let checking =
            tokio::task::spawn_blocking(move || crate::world::content::check(&files, &world));
        let timed_out = || {
            ServeError::Content(crate::world::content::ContentError::ManifestInvalid {
                kind: ErrorKind::TimedOut,
            })
        };
        match tokio::time::timeout(deadline, checking).await {
            Ok(Ok(checked)) => checked.map_err(ServeError::Content)?,
            Ok(Err(_)) | Err(_) => return Err(timed_out()),
        }
    }
    let started = crate::engine::routes::start_dev_engine(state, store, None, true)
        .map_err(|error| ServeError::Engine(EngineRefusal::from(&error)))?;
    let shared = started.shared();
    let ended = started
        .handle()
        .map(crate::engine::handle::EngineHandle::ended)
        .ok_or_else(|| {
            ServeError::Engine(EngineRefusal {
                cause: StartCause::Thread,
                store: None,
                detail: "the engine did not start".to_owned(),
            })
        })?;
    // The engine is installed before any listener binds, so a phone never meets a host whose
    // table is not there yet; the developer router takes the same handle.
    state.set_engine(shared);
    state.stash_prestarted_engine(Ok(started));
    let task = tokio::spawn({
        let (state, mut ended) = (Arc::clone(state), ended.clone());
        async move {
            let Ok(reason) = ended.wait_for(Option::is_some).await.map(|seen| *seen) else {
                return;
            };
            if let Some(reason) = reason {
                end_process(&state, reason).await;
            }
        }
    });
    Ok(EngineWatch {
        _task: StopWhenDropped(task),
        ended,
    })
}

/// The watch on a file-backed engine: the task that ends the process when the engine ends
/// without being asked to (stopped when serving ends, so the host owns it), and the engine's own
/// record of how it ended, which the teardown checks after `stop`.
#[cfg(feature = "dev-surfaces")]
struct EngineWatch {
    _task: StopWhenDropped,
    ended: tokio::sync::watch::Receiver<Option<crate::engine::handle::Ended>>,
}

/// Ends the process because the engine ended without being asked to: a storage fault or a panic
/// is exit 69, a lost fence 70. It records the line through the host's sink (the one the shared
/// path composes), waits at most `FAULT_FLUSH_MS` for that sink to confirm its records (and says
/// so on the terminal when it could not), and exits without joining the committer or tearing
/// anything down: waiters have been answered `StoreFault`, and what a handler still writes is
/// best effort.
#[cfg(feature = "dev-surfaces")]
async fn end_process(state: &AppState, reason: crate::engine::handle::Ended) -> ! {
    // One path ends the process, whichever of the watcher and the teardown reaches it first: the
    // other waits, so the end is recorded once.
    static ENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if ENDING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        std::future::pending::<()>().await;
    }
    let code = reason.exit_code();
    // A structured record through the host's own sink (which the shared path takes), and the
    // line for the terminal and the text log.
    crate::engine::audit_fields::record_engine(
        state.sink(),
        &crate::engine::audit::EngineAudit::HostEngineEnded {
            cause: reason.key(),
            exit: code,
        },
    );
    state.echo_new_lines();
    let patience = std::time::Duration::from_millis(FAULT_FLUSH_MS);
    let started = std::time::Instant::now();
    // Confirmed means the shared path's own outlet has a receipt for everything it took: the
    // aggregate health also counts the in-memory history, which confirms at once and would look
    // clear while the durable record was still in flight, or when there is no durable path.
    let confirmed = |health: &crate::observe::SinkHealth| {
        health
            .shared
            .as_ref()
            .is_some_and(|shared| shared.lag_ms == 0 && shared.exported >= shared.spooled)
    };
    // One tick first: a record offered in this millisecond has not shown as lag yet.
    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    while state.sink().health().shared.is_some()
        && !confirmed(&state.sink().health())
        && started.elapsed() < patience
    {
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let health = state.sink().health();
    if health.shared.is_none() {
        write_terminal_line(
            "the records of the end are in memory only: no durable path is composed",
        );
    } else if !confirmed(&health) || health.degraded {
        write_terminal_line(&format!(
            "the records of the end were not confirmed before exit (lag {} ms, degraded {})",
            health.lag_ms, health.degraded
        ));
    }
    std::process::exit(i32::from(code));
}

/// Drains the shared path's receipts and stops its store, when one was composed, and says whether
/// it confirmed every record (true too when none was composed). It blocks, so it runs off the
/// async workers.
async fn stop_shared_path(
    shared_path: Option<ComposedSharedPath>,
    announce: &impl Fn(&str),
) -> bool {
    let Some(path) = shared_path else {
        return true;
    };
    let stopped = tokio::task::spawn_blocking(move || path.shutdown(SHUTDOWN_GRACE)).await;
    let confirmed = matches!(stopped, Ok(Ok(())));
    if !confirmed {
        announce("the telemetry store did not confirm every record before it stopped");
    }
    confirmed
}

#[cfg(all(test, not(feature = "dev-surfaces")))]
mod serve_tests;
