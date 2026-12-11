//! The `/dev/engine/*` routes: the owner actor's developer API.
//!
//! They sit behind the same guard as every route of the host (loopback host names, JSON for any
//! change, no foreign origin), because they are merged into the one router before its layers.
//! A read is a GET and a change is a POST of JSON; every answer is an `EngineReply` (the host's
//! one envelope), `done` with the value or `rejected` with a typed `EngineError`, whose `status()`
//! is the answer's status. A body is read with `dev_http::read_body` and a query with
//! `dev_http::read_query`, so a malformed one is a typed `invalid_body` or `invalid_query` refusal
//! and never a bare 400; a body over the host's limit (`too_large`, a 413) or one that broke off
//! (`truncated`) is an `invalid_body` with that cause, not the extractor's own answer. The routes
//! hold no state of their own beyond the handle to the owner thread, which they start with the
//! router.
//!
//! What they record: the owner audits every call it answers, and the routes write one
//! `ENGINE refused verb=<verb> error=<key> duration_ms=<n>` line for every refusal, whoever
//! refused (the body, the query, an owner that never started, the owner itself). Starting the
//! router writes `ENGINE started` or `ENGINE start_failed`. The host's middleware echoes the lines
//! of a request.

mod observe;
pub(crate) mod play;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod reach;

use std::sync::Arc;

#[cfg(feature = "dev-surfaces")]
use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, QueryRejection};
use axum::extract::{Query, State};
use axum::response::Response;
#[cfg(feature = "dev-surfaces")]
use axum::routing::{get, post};
use serde::Serialize;
use tokio::time::Instant;

use super::adapters::{
    Adapters, BrokerSide, ChaosInterpreter, DevClock, DevControls, DevKnowledge, DevNarrator,
};
use super::broker_fields::SinkBrokerAudit;
use super::commit::MemoryCommitStore;
#[cfg(feature = "dev-surfaces")]
use super::commit::{ScriptControl, ScriptedCommitStore};
use super::committer::OpenedStore;
use super::extras::Extras;
use super::handle::EngineHandle;
use super::jev::JevInterpreter;
use super::limits::{COMMAND_MAILBOX_CAPACITY, STORE_OPEN_DEADLINE_MS};
use super::report::EngineError;
use super::request::{
    AudienceQuery, BrokerRequest, ChaosRequest, ClockControl, DiceControl, DumpQuery, FenceRequest,
    ForceRequest, InputRequest, QueueControl, ViableQuery,
};
use super::setup::{EngineConfig, EngineStartError, machines_for};
use crate::adapters::{RulesBackend, story_ports};
#[cfg(feature = "dev-surfaces")]
use crate::adapters::{RulesCheckKit, dev_route};
use crate::dev_http::{read_body, read_query, reply};
use crate::locate::text_runtime;
use crate::state::AppState;

/// The addresses of the dev engine API.
pub mod path {
    pub const INPUT: &str = "/dev/engine/input";
    /// GET; `?machine=table` or `?machine=<name>` dumps that part alone.
    pub const DUMP: &str = "/dev/engine/dump";
    pub const VIABLE: &str = "/dev/engine/viable";
    pub const FORCE: &str = "/dev/engine/force";
    pub const PROJECTION: &str = "/dev/engine/projection";
    pub const QUEUE: &str = "/dev/engine/queue";
    pub const DESCRIBE: &str = "/dev/engine/describe";
    pub const BROKER_QUEUES: &str = "/dev/engine/broker/queues";
    pub const BROKER_LEDGER: &str = "/dev/engine/broker/ledger";
    pub const BROKER_REQUEST: &str = "/dev/engine/broker/request";
    pub const HEALTH: &str = "/dev/engine/health";
    pub const CLOCK: &str = "/dev/engine/clock";
    pub const DICE: &str = "/dev/engine/dice";
    /// GET reads the faults in force; POST puts one in force.
    pub const CHAOS: &str = "/dev/engine/chaos";
    /// POST: one fence update (`FenceRequest`), applied at once even while a write is out; the
    /// answer is the fence state (`FenceReport`). It has no command-line verb.
    #[cfg(feature = "dev-surfaces")]
    pub const FENCE: &str = "/dev/engine/fence";
    pub const RULES_CHECK: &str = "/dev/engine/rules/check";
    pub const RULES_ROLL: &str = "/dev/engine/rules/roll";
    pub const HISTORY: &str = "/dev/engine/history";
    pub const TRACE: &str = "/dev/engine/trace";
    pub const REPLAY: &str = "/dev/engine/replay";
    pub const CONFIG: &str = "/dev/engine/config";
    /// A TV's or a phone's `MachineView` as the dev report of it (GET `?audience=tv|N`).
    pub const WIRE_VIEW: &str = "/dev/engine/wire/view";
    /// A `MachineIntent` for a seat, answered with the dev report of its receipt (POST).
    pub const WIRE_INTENT: &str = "/dev/engine/wire/intent";
    /// The route of one inspect report (GET `?audience=operator|host|seat:N`); `inspect_path`
    /// fills in the report's name.
    pub const INSPECT: &str = "/dev/engine/inspect/{report}";
    /// The level of the host's event sinks: GET reads it, POST `{"level":"always|verbose"}` sets
    /// it.
    pub const EVENTS_LEVEL: &str = "/dev/engine/events/level";

    /// The address of one inspect report.
    pub fn inspect_path(report: &str) -> String {
        INSPECT.replace("{report}", report)
    }
}

/// The query parameter of `path::VIABLE`: the field of `ViableQuery`.
pub const SEAT_PARAMETER: &str = "seat";
/// The query parameter of `path::PROJECTION`, `path::WIRE_VIEW` and `path::INSPECT`: `tv` or a
/// seat number, and for an inspect report `operator`, `host` or `seat:N`.
pub const AUDIENCE_PARAMETER: &str = "audience";
/// The query parameters of `path::HISTORY`; they are the fields of `HistoryRequest`.
pub const LIMIT_PARAMETER: &str = "limit";
pub const AREA_PARAMETER: &str = "area";
pub const CLASS_PARAMETER: &str = "class";
/// The query parameter of `path::TRACE`: a number or 32 hexadecimal digits.
pub const OPERATION_PARAMETER: &str = "operation";
/// The query parameter of `path::DUMP`: `table` or a machine's name.
pub const MACHINE_PARAMETER: &str = "machine";

#[derive(Clone)]
struct EngineRoutes {
    app: Arc<AppState>,
    engine: Arc<Result<EngineHandle, EngineStartError>>,
}

/// A started engine, with what its start line says about it.
#[cfg(feature = "dev-surfaces")]
pub(crate) struct Started {
    /// The owner, shared with `AppState` once installed.
    engine: Arc<Result<EngineHandle, EngineStartError>>,
    check_kit: Option<Arc<RulesCheckKit>>,
    machines: usize,
    spooled: bool,
}

#[cfg(feature = "dev-surfaces")]
impl Started {
    /// The running engine.
    pub(crate) fn handle(&self) -> Option<&EngineHandle> {
        self.engine.as_ref().as_ref().ok()
    }

    /// The engine as `AppState` shares it, to install before any listener binds.
    pub(crate) fn shared(&self) -> Arc<Result<EngineHandle, EngineStartError>> {
        Arc::clone(&self.engine)
    }
}

/// Starts the engine over the host's log and the commit store `store`, which is already open:
/// the first playable path (the lobby, the story scene and the conversation) and the real queue
/// and pipeline, over the dev adapters. `commit` is the scripted store's control, which the
/// `chaos commit` verb drives; a file store has none, and the verb is refused for it. With
/// `host_sink` the engine records through the host's own sink (the one `--telemetry` composes),
/// so its fatal lines reach the shared path; otherwise it has the sink of the environment's spool.
#[cfg(feature = "dev-surfaces")]
pub(crate) fn start_dev_engine(
    app: &Arc<AppState>,
    store: OpenedStore,
    commit: Option<Arc<ScriptControl>>,
    host_sink: bool,
) -> Result<Started, EngineStartError> {
    let config = EngineConfig::first_playable();
    let log = Arc::clone(app.log());
    let clock = Arc::new(DevClock::starting_now());
    let interpreter = Arc::new(ChaosInterpreter::new(Arc::new(JevInterpreter::new(
        text_runtime(app),
    ))));
    let machines = machines_for(&config)?;
    let ports = story_ports(
        RulesBackend::from_environment()?,
        &machines.check,
        machines.urge.as_ref(),
        DEV_DICE_SEED,
    )?;
    let extras = if host_sink {
        Extras::new(
            app.shared_sink(),
            Arc::new(crate::engine::replay::PendingReplay),
        )
    } else {
        Extras::from_environment(log)?
    }
    .with_world(app.world_book().clone());
    let spooled = extras.spooled;
    let adapters = Adapters {
        broker: BrokerSide::dev(
            clock.clone(),
            Arc::new(SinkBrokerAudit::new(Arc::clone(&extras.sink))),
        )?,
        rules: ports.rules,
        interpreter: interpreter.clone(),
        narrator: Arc::new(DevNarrator),
        dice: ports.dice,
        knowledge: Arc::new(DevKnowledge),
        controls: DevControls {
            clock: Some(clock.clone()),
            dice: ports.dice_control,
            interpreter: Some(interpreter),
            commit,
        },
        clock,
    };
    let engine =
        EngineHandle::start_with_extras(config, adapters, store, extras, COMMAND_MAILBOX_CAPACITY)?;
    Ok(Started {
        engine: Arc::new(Ok(engine)),
        check_kit: ports.check_kit,
        machines: machines.registry.report().machines.len(),
        spooled,
    })
}

/// Starts the engine over the scripted memory store, as a host without `--engine-store` has it.
#[cfg(feature = "dev-surfaces")]
fn start_scripted_engine(app: &Arc<AppState>) -> Result<Started, EngineStartError> {
    let control = ScriptControl::new();
    let store = OpenedStore::open(
        Box::new(ScriptedCommitStore::new(Arc::clone(&control))),
        std::time::Duration::from_millis(STORE_OPEN_DEADLINE_MS),
    )?;
    start_dev_engine(app, store, Some(control), false)
}

/// Starts an isolated in-memory engine + world owner for a standalone session (works in both
/// development and production `--no-default-features` builds when standalone multi-session mode
/// is enabled). Restores `<players_dir>/world-state.json` when present, hydrates any missing hero
/// inventories from `hero-states.json`, and persists subsequent committed world updates atomically.
pub(crate) fn start_standalone_engine(
    app: &Arc<AppState>,
) -> Result<crate::state::SharedEngine, EngineStartError> {
    let players_dir = app.seats().directory().to_path_buf();
    let mut doc = match crate::world::book::load_world_state(&players_dir) {
        Ok(Some(loaded)) => {
            app.record_line(format!(
                "WORLD state_loaded inventories={}",
                loaded.inventories.len()
            ));
            loaded
        }
        Ok(None) => (*app.world_book().snapshot()).clone(),
        Err(error) => {
            app.record_line(format!("WORLD state_load_failed reason={}", error.reason()));
            (*app.world_book().snapshot()).clone()
        }
    };
    let healed = crate::creation::hydrate_document_from_hero_states(app, &mut doc);
    app.world_book().seed_document(Arc::new(doc));
    app.world_book().enable_snapshot_persistence(
        players_dir,
        Arc::clone(app.log()),
        app.session_tag().map(str::to_owned),
    );
    if healed > 0 {
        app.world_book().persist_snapshot();
    }

    let store = OpenedStore::open(
        Box::new(MemoryCommitStore::default()),
        std::time::Duration::from_millis(STORE_OPEN_DEADLINE_MS),
    )?;
    let config = EngineConfig::first_playable();
    let clock = Arc::new(DevClock::starting_now());
    let interpreter = Arc::new(ChaosInterpreter::new(Arc::new(JevInterpreter::new(
        text_runtime(app),
    ))));
    let machines = machines_for(&config)?;
    let dice_seed = standalone_dice_seed()?;
    let ports = story_ports(
        RulesBackend::from_environment()?,
        &machines.check,
        machines.urge.as_ref(),
        dice_seed,
    )?;
    let extras = Extras::new(
        app.shared_sink(),
        Arc::new(crate::engine::replay::PendingReplay),
    )
    .with_world(app.world_book().clone());
    let adapters = Adapters {
        broker: BrokerSide::dev(
            clock.clone(),
            Arc::new(SinkBrokerAudit::new(Arc::clone(&extras.sink))),
        )?,
        rules: ports.rules,
        interpreter: interpreter.clone(),
        narrator: Arc::new(DevNarrator),
        dice: ports.dice,
        knowledge: Arc::new(DevKnowledge),
        controls: DevControls {
            clock: Some(clock.clone()),
            dice: ports.dice_control,
            interpreter: Some(interpreter),
            commit: None,
        },
        clock,
    };
    let engine =
        EngineHandle::start_with_extras(config, adapters, store, extras, COMMAND_MAILBOX_CAPACITY)?;
    let shared: crate::state::SharedEngine = Arc::new(Ok(engine));
    app.set_engine(Arc::clone(&shared));
    Ok(shared)
}

/// Draws a fresh OS CSPRNG dice seed so every standalone live session rolls independent dice.
pub(super) fn standalone_dice_seed() -> Result<u64, EngineStartError> {
    let bytes =
        df_campaign::secrets::random_bytes::<8>().map_err(|_| EngineStartError::Config {
            detail: "os randomness unavailable for dice seed",
        })?;
    Ok(u64::from_le_bytes(bytes))
}

/// The seed of the dev engine's dice, so a run is reproducible.
#[cfg(feature = "dev-surfaces")]
const DEV_DICE_SEED: u64 = 20_261_102;

/// The line that says how the engine started, or why it did not.
#[cfg(feature = "dev-surfaces")]
fn start_line(started: &Result<Started, EngineStartError>) -> String {
    match started {
        Ok(started) => format!(
            "ENGINE started machines={} spool={} level={}",
            started.machines,
            if started.spooled { "on" } else { "off" },
            started
                .handle()
                .map_or("none", |engine| engine.event_level().key())
        ),
        Err(error) => format!("ENGINE start_failed cause={}", error.cause().key()),
    }
}

/// The owner, or why the routes have none.
fn engine(routes: &EngineRoutes) -> Result<&EngineHandle, EngineError> {
    routes
        .engine
        .as_ref()
        .as_ref()
        .map_err(|error| EngineError::NotStarted {
            cause: error.cause(),
            detail: error.to_string(),
        })
}

/// Answers a call of `verb`, writing its refusal line when it was refused.
fn answer<T: Serialize>(
    routes: &EngineRoutes,
    verb: &str,
    started: Instant,
    result: Result<T, EngineError>,
) -> Response {
    if let Err(error) = &result {
        routes.app.record_line(format!(
            "ENGINE refused verb={verb} error={} duration_ms={}",
            error.key(),
            started.elapsed().as_millis()
        ));
    }
    reply(result)
}

async fn input(
    State(routes): State<EngineRoutes>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let started = Instant::now();
    let result = async {
        let request: InputRequest = read_body(bytes)?;
        engine(&routes)?.submit(request).await
    }
    .await;
    answer(&routes, "input", started, result)
}

/// `dump`, or with `?machine=` the table or one machine alone.
#[cfg(feature = "dev-surfaces")]
async fn dump(
    State(routes): State<EngineRoutes>,
    dump_query: Result<Query<DumpQuery>, QueryRejection>,
) -> Response {
    let started = Instant::now();
    let named = match read_query(dump_query) {
        Ok(DumpQuery { machine }) => machine,
        Err(error) => return answer::<()>(&routes, "dump", started, Err(error.into())),
    };
    match named {
        None => {
            let result = async { engine(&routes)?.dump().await }.await;
            answer(&routes, "dump", started, result)
        }
        Some(target) => {
            let result = async { engine(&routes)?.dump_named(target).await }.await;
            answer(&routes, "dump", started, result)
        }
    }
}

#[cfg(feature = "dev-surfaces")]
async fn viable(
    State(routes): State<EngineRoutes>,
    viable_query: Result<Query<ViableQuery>, QueryRejection>,
) -> Response {
    let started = Instant::now();
    let result = async {
        let ViableQuery { seat } = read_query(viable_query)?;
        engine(&routes)?.viable(seat).await
    }
    .await;
    answer(&routes, "viable", started, result)
}

async fn force(
    State(routes): State<EngineRoutes>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let started = Instant::now();
    let result = async {
        let request: ForceRequest = read_body(bytes)?;
        engine(&routes)?.force(request).await
    }
    .await;
    answer(&routes, "force", started, result)
}

async fn projection(
    State(routes): State<EngineRoutes>,
    audience_query: Result<Query<AudienceQuery>, QueryRejection>,
) -> Response {
    let started = Instant::now();
    let result = async {
        let AudienceQuery { audience } = read_query(audience_query)?;
        engine(&routes)?.projection(audience.0).await
    }
    .await;
    answer(&routes, "projection", started, result)
}

#[cfg(feature = "dev-surfaces")]
async fn queue_show(State(routes): State<EngineRoutes>) -> Response {
    let started = Instant::now();
    let result = async { engine(&routes)?.queue_show().await }.await;
    answer(&routes, "queue", started, result)
}

#[cfg(feature = "dev-surfaces")]
async fn queue_control(
    State(routes): State<EngineRoutes>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let started = Instant::now();
    let result = async {
        let control: QueueControl = read_body(bytes)?;
        engine(&routes)?.queue_control(control).await
    }
    .await;
    answer(&routes, "queue", started, result)
}

#[cfg(feature = "dev-surfaces")]
async fn describe(State(routes): State<EngineRoutes>) -> Response {
    let started = Instant::now();
    let result = async { engine(&routes)?.describe().await }.await;
    answer(&routes, "describe", started, result)
}

#[cfg(feature = "dev-surfaces")]
async fn health(State(routes): State<EngineRoutes>) -> Response {
    let started = Instant::now();
    let result = async { engine(&routes)?.health().await }.await;
    answer(&routes, "health", started, result)
}

async fn clock(
    State(routes): State<EngineRoutes>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let started = Instant::now();
    let result = async {
        let control: ClockControl = read_body(bytes)?;
        engine(&routes)?.clock(control).await
    }
    .await;
    answer(&routes, "clock", started, result)
}

async fn dice(
    State(routes): State<EngineRoutes>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let started = Instant::now();
    let result = async {
        let control: DiceControl = read_body(bytes)?;
        engine(&routes)?.dice(control).await
    }
    .await;
    answer(&routes, "dice", started, result)
}

#[cfg(feature = "dev-surfaces")]
async fn chaos_show(State(routes): State<EngineRoutes>) -> Response {
    let started = Instant::now();
    let result = async { engine(&routes)?.chaos_show().await }.await;
    answer(&routes, "chaos", started, result)
}

async fn chaos(
    State(routes): State<EngineRoutes>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let started = Instant::now();
    let result = async {
        let request: ChaosRequest = read_body(bytes)?;
        engine(&routes)?.chaos(request).await
    }
    .await;
    answer(&routes, "chaos", started, result)
}

#[cfg(feature = "dev-surfaces")]
async fn broker_queues(State(routes): State<EngineRoutes>) -> Response {
    let started = Instant::now();
    let result = async { engine(&routes)?.broker_queues().await }.await;
    answer(&routes, "broker_queues", started, result)
}

#[cfg(feature = "dev-surfaces")]
async fn fence(
    State(routes): State<EngineRoutes>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let started = Instant::now();
    let result = async {
        let FenceRequest(update) = read_body(bytes)?;
        engine(&routes)?.fence(update).await
    }
    .await;
    answer(&routes, "fence", started, result)
}

#[cfg(feature = "dev-surfaces")]
async fn broker_ledger(State(routes): State<EngineRoutes>) -> Response {
    let started = Instant::now();
    let result = async { engine(&routes)?.broker_ledger().await }.await;
    answer(&routes, "broker_ledger", started, result)
}

#[cfg(feature = "dev-surfaces")]
async fn broker_request(
    State(routes): State<EngineRoutes>,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let started = Instant::now();
    let result = async {
        let request: BrokerRequest = read_body(bytes)?;
        engine(&routes)?.broker_request(request.purpose).await
    }
    .await;
    answer(&routes, "broker_request", started, result)
}

/// The routes of the dev engine, with the owner thread they talk to. The guard and the body limit
/// of the host's router apply to them when this is merged into it. Only a development host has
/// them.
#[cfg(feature = "dev-surfaces")]
pub fn router(app: Arc<AppState>) -> Router {
    let started = app
        .take_prestarted_engine()
        .unwrap_or_else(|| start_scripted_engine(&app));
    router_over(app, started)
}

/// The routes over an engine that started or did not, writing the line that says which.
#[cfg(feature = "dev-surfaces")]
fn router_over(app: Arc<AppState>, started: Result<Started, EngineStartError>) -> Router {
    app.record_line_and_echo(start_line(&started));
    let check_kit = started
        .as_ref()
        .ok()
        .and_then(|started| started.check_kit.clone());
    let engine = match started {
        Ok(started) => started.engine,
        Err(error) => Arc::new(Err(error)),
    };
    let rules_check = dev_route::router(Arc::clone(&app), check_kit);
    app.set_engine(Arc::clone(&engine));
    let routes = EngineRoutes { app, engine };
    Router::new()
        .route(path::INPUT, post(input))
        .route(path::DUMP, get(dump))
        .route(path::VIABLE, get(viable))
        .route(path::FORCE, post(force))
        .route(path::PROJECTION, get(projection))
        .route(path::QUEUE, get(queue_show).post(queue_control))
        .route(path::DESCRIBE, get(describe))
        .route(path::BROKER_QUEUES, get(broker_queues))
        .route(path::BROKER_LEDGER, get(broker_ledger))
        .route(path::BROKER_REQUEST, post(broker_request))
        .route(path::HEALTH, get(health))
        .route(path::CLOCK, post(clock))
        .route(path::DICE, post(dice))
        .route(path::CHAOS, get(chaos_show).post(chaos))
        .route(path::FENCE, post(fence))
        .route(path::HISTORY, get(observe::history))
        .route(path::TRACE, get(observe::trace))
        .route(path::REPLAY, post(observe::replay))
        .route(
            path::CONFIG,
            get(observe::config_show).post(observe::config_set),
        )
        .route(path::WIRE_VIEW, get(play::wire_view))
        .route(path::WIRE_INTENT, post(play::wire_intent))
        .route(path::INSPECT, get(reach::inspect))
        .route(
            path::EVENTS_LEVEL,
            get(reach::events_level).post(reach::events_level_set),
        )
        .with_state(routes)
        .merge(rules_check)
}

/// The routes over an engine that did not start, for a test of the refusals that follow.
#[cfg(all(test, feature = "dev-surfaces"))]
pub(super) fn router_not_started(app: Arc<AppState>, error: EngineStartError) -> Router {
    router_over(app, Err(error))
}
