//! What every route shares: the canvas under its lock, the event sink and log, the terminal echo
//! and the places the host reads files from.
//!
//! It owns the lock discipline in one place. A route takes the canvas lock briefly and never across
//! an `.await`, and queues new audit lines for the terminal only after the lock is released (the
//! echo never waits for the terminal). It also owns what is shared between readers: the frame,
//! built once for each change (the canvas half, off the runtime threads) and handed to every page
//! as the same bytes, and the signal that wakes the host's clock when something starts to move. It
//! decides nothing about requests: `server` and `playground` own their routes.

use std::collections::{BTreeMap, BTreeSet, HashMap};
#[cfg(feature = "dev-surfaces")]
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::http::{HeaderMap, header};
use tokio::sync::{Notify, Semaphore, watch};

use df_playground::controls::ControlsReply;
use df_playground::frame::{FrameCanvas, player_controls};
use df_playground::overlay::Edit;
use df_table::canvas::Canvas;
use df_table::element::ElementId;
use df_table::event::{EffectKind, RejectionCause, TableEvent};
use df_table::ports::EventSink;
use df_types::saturating_millis;

use crate::cast::routes::SpeakerRest;
use crate::creation::HeroSheetSummary;
use crate::engine::EngineHandle;
use crate::engine::report::EngineError;
use crate::engine::setup::EngineStartError;
use crate::event_log::EventLog;
use crate::limits::{TICK_INTERVAL, TURN_SETTLE};
use crate::observe::HostEventSink;
use crate::playground::{FileError, PlaygroundFiles, PlaygroundState};
use crate::seat::{PLAYERS_DIRECTORY, SeatDesk};
use crate::server::request::{ClockStatus, HostStatus, LogStatus};
use crate::sink::LineEcho;
use crate::view::{ViewError, frame_canvas};

/// Optional environment variable configuring the shared TV display bearer token (`>= 16` bytes).
pub const DISPLAY_TOKEN_ENV: &str = "DF_DISPLAY_TOKEN";
/// HTTP / gRPC metadata header carrying the shared TV display token.
pub const DISPLAY_TOKEN_HEADER: &str = "x-dungeonflux-display-token";
/// Cookie carrying the shared TV display token on browser requests.
pub const DISPLAY_TOKEN_COOKIE: &str = "df_display_token";
/// Alternative HTTP / gRPC metadata header carrying a phone's seat key.
pub const SEAT_KEY_ALT_HEADER: &str = "x-dungeonflux-seat-key";
/// Cookie carrying a phone's seat key on browser WebSocket/HTTP requests.
pub const SEAT_KEY_COOKIE: &str = "df_seat_key";
const MIN_DISPLAY_TOKEN_BYTES: usize = 16;

/// Constant-time byte-slice equality check for bearer tokens and MAC signatures.
pub(crate) fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right.iter())
        .fold(0_u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

/// Bounds concurrent live WebSocket tunnels per principal or peer IP key, releasing on drop.
#[derive(Debug)]
pub(crate) struct PrincipalTunnelLimiter {
    max_per_key: usize,
    counts: Mutex<HashMap<String, usize>>,
}

/// RAII slot guard held for the lifetime of a WebSocket tunnel under [`PrincipalTunnelLimiter`].
#[derive(Debug)]
pub(crate) struct PrincipalTunnelGuard {
    limiter: Arc<PrincipalTunnelLimiter>,
    key: String,
}

impl PrincipalTunnelLimiter {
    pub(crate) fn new(max_per_key: usize) -> Self {
        Self {
            max_per_key,
            counts: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn try_acquire(self: &Arc<Self>, key: String) -> Option<PrincipalTunnelGuard> {
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = counts.entry(key.clone()).or_insert(0);
        if *entry >= self.max_per_key {
            return None;
        }
        *entry += 1;
        Some(PrincipalTunnelGuard {
            limiter: Arc::clone(self),
            key,
        })
    }
}

impl Drop for PrincipalTunnelGuard {
    fn drop(&mut self) {
        let mut counts = self
            .limiter
            .counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = counts.get_mut(&self.key) {
            if *count <= 1 {
                counts.remove(&self.key);
            } else {
                *count -= 1;
            }
        }
    }
}

/// Extracts the trimmed value of cookie `name` from any `Cookie` header in `headers`.
pub(crate) fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    for raw in headers.get_all(header::COOKIE) {
        let Ok(text) = raw.to_str() else {
            continue;
        };
        for pair in text.split(';') {
            if let Some((cookie_name, value)) = pair.split_once('=')
                && cookie_name.trim() == name
            {
                let trimmed = value.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed);
                }
            }
        }
    }
    None
}

/// Extracts a seat key from `x-df-seat-key`, `x-dungeonflux-seat-key`, or `df_seat_key` cookie.
pub(crate) fn seat_key_from_headers(headers: &HeaderMap) -> Option<&str> {
    for name in [df_playground::path::SEAT_KEY_HEADER, SEAT_KEY_ALT_HEADER] {
        if let Some(value) = headers.get(name).and_then(|v| v.to_str().ok()) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    cookie_value(headers, SEAT_KEY_COOKIE)
}

fn resolve_display_token() -> String {
    if let Some(configured) = crate::environment::text(DISPLAY_TOKEN_ENV)
        && configured.len() >= MIN_DISPLAY_TOKEN_BYTES
    {
        return configured;
    }
    random_display_token()
}

fn random_display_token() -> String {
    df_campaign::secrets::random_bytes::<32>()
        .map(|bytes| df_campaign::secrets::hex(&bytes))
        .unwrap_or_default()
}

/// Extracts a raw display token from `X-DungeonFlux-Display-Token`, `x-df-display`, or the
/// `df_display_token` cookie.
pub(crate) fn display_token_from_headers(headers: &HeaderMap) -> Option<&str> {
    for name in [DISPLAY_TOKEN_HEADER, df_playground::path::DISPLAY_HEADER] {
        if let Some(value) = headers.get(name).and_then(|v| v.to_str().ok()) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    cookie_value(headers, DISPLAY_TOKEN_COOKIE)
}

/// A frame as the pieces of its JSON: the canvas half is built once for a change count and shared
/// by every reader of it; the head (the count) and the tail (what the playground shows, with each
/// move's age as of now) are made for each reader, because a move's age grows while the canvas
/// does not change.
#[derive(Debug, Clone)]
pub(crate) struct BuiltFrame {
    pub(crate) canvas: Arc<[u8]>,
    count: u64,
    head: Vec<u8>,
    tail: Vec<u8>,
}

impl BuiltFrame {
    /// The change count the frame was built at (its `frame` value).
    pub(crate) fn count(&self) -> u64 {
        self.count
    }

    /// The JSON of the whole frame as the pieces in order, without copying the canvas.
    pub(crate) fn chunks(&self) -> [Bytes; 3] {
        [
            Bytes::copy_from_slice(&self.head),
            Bytes::from_owner(Arc::clone(&self.canvas)),
            Bytes::copy_from_slice(&self.tail),
        ]
    }

    /// The JSON of the whole frame in one piece, for a test.
    #[cfg(all(test, feature = "dev-surfaces"))]
    pub(crate) fn to_vec(&self) -> Vec<u8> {
        [self.head.as_slice(), &self.canvas, self.tail.as_slice()].concat()
    }
}

/// The sheets of the party strip's heroes, read at one change count.
#[derive(Debug)]
struct PartySheets {
    count: u64,
    sheets: BTreeMap<String, PartyHero>,
}

/// The characters the party's cards name.
fn party_characters(party: &[df_playground::fixture::PartyMember]) -> BTreeSet<String> {
    party
        .iter()
        .filter_map(|member| member.character.clone())
        .collect()
}

/// What a party card's hero has: its sheet's numbers and its pack's headshot, each once made.
#[derive(Debug, Clone, PartialEq)]
struct PartyHero {
    sheet: Option<HeroSheetSummary>,
    headshot: Option<String>,
}

/// Who a frame is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameAudience {
    /// The shared screen and the developer's pages: all of it.
    Shared,
    /// A phone on the player listener: what a phone draws, nothing of another seat's.
    Player,
}

/// The canvas half of the frame for one change count.
#[derive(Debug, Clone)]
struct CachedCanvas {
    count: u64,
    json: Arc<[u8]>,
}

/// Why a frame could not be built.
#[derive(Debug)]
pub(crate) enum FrameError {
    View(ViewError),
    Json(serde_json::Error),
    /// The thread that builds the canvas half did not finish.
    Task(tokio::task::JoinError),
    /// The playground's files could not be read for their revision.
    Files(FileError),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::View(error) => write!(formatter, "{error}"),
            Self::Json(error) => write!(formatter, "the frame could not be written: {error}"),
            Self::Task(error) => write!(formatter, "the frame could not be built: {error}"),
            Self::Files(error) => write!(formatter, "the playground's files: {error}"),
        }
    }
}

impl std::error::Error for FrameError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::View(_) => None,
            Self::Json(error) => Some(error),
            Self::Task(error) => Some(error),
            Self::Files(error) => Some(error),
        }
    }
}

/// A name for this run of the host: the time it started and the process, so two runs never share
/// one and a page can tell a restarted host from the same one and an older run from a newer. A
/// clock before 1970 reads as zero,
/// and the process number still tells the runs apart.
pub(crate) fn new_boot_id() -> String {
    let nanoseconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    static STARTED_IN_THIS_PROCESS: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    let ordinal = STARTED_IN_THIS_PROCESS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // Fixed width, so ids sort in the order the runs started and a page can tell an older run.
    format!(
        "{nanoseconds:032x}-{:08x}-{ordinal:08x}",
        std::process::id()
    )
}

/// Everything the handlers share.
pub struct AppState {
    canvas: Mutex<Canvas>,
    sink: Arc<HostEventSink>,
    echo: Option<LineEcho>,
    kind_directory: PathBuf,
    playground: PlaygroundState,
    /// Counts the host's changes. A reader waiting for news waits on this.
    changes: watch::Sender<u64>,
    /// The canvas half of the frame last built, for the change count it was built at.
    frame: Mutex<Option<CachedCanvas>>,
    /// Held while the canvas half is built, so readers that miss the cache at the same moment wait
    /// for one build instead of each making their own.
    building: tokio::sync::Mutex<()>,
    /// When each element's turn last changed, for as long as the page is still gliding it.
    #[cfg_attr(
        not(feature = "dev-surfaces"),
        expect(dead_code, reason = "only the dev effect route turns elements")
    )]
    turns: Mutex<BTreeMap<ElementId, Instant>>,
    /// Signalled when an element starts to travel, so the clock can sleep while nothing moves.
    motion: Notify,
    /// How many ticks took the canvas lock, so a test can see that an idle clock does not.
    ticks: AtomicU64,
    /// The change count of the newest change that was not the clock moving something, so a frame
    /// line is written for what a person changed and not for each step of a travel.
    last_content_change: AtomicU64,
    /// One more than the newest `last_content_change` a `FRAME served` line was written for (0:
    /// none), so each change is logged once however many pages read it.
    frame_logged: AtomicU64,
    /// The revision of the playground's files (`playground::revision`) the frames carry, once read;
    /// the files watch (`refresh_files_revision`) keeps it current.
    files_revision: Mutex<Option<String>>,
    /// The sheets of the party strip's heroes as of a change count (`party_with_sheets`), so
    /// the creation record is read once a change, not once a page and a poll.
    party_sheets: tokio::sync::Mutex<Option<PartySheets>>,
    /// The pending pull-back of the camera after the last spoken line (`cast::routes`).
    speaker_rest: SpeakerRest,
    /// The pending clearing of the dungeon master's box after its last line (`persona narrate`),
    /// one rest timer like the camera's.
    narration_rest: SpeakerRest,
    /// Active DM TTS clip name (e.g. `voice-37.mp3`) while a DM narration box is onscreen, so the
    /// box dwells for [`DM_DONE_DWELL`] (5 s) once the TV reports that clip ended.
    dm_voice_clip: Mutex<Option<String>>,
    /// The pending fade of the party strip after the party reached a new place
    /// (`world::routes::show_party_strip`).
    party_strip_rest: SpeakerRest,
    /// The phone page's addresses on the player listener, set once when it listens; unset while
    /// the host serves no players.
    player_links: OnceLock<Vec<String>>,
    /// The table's engine, set once when its routes start, so the phone's seat routes on either
    /// listener reach the same owner.
    engine: OnceLock<SharedEngine>,
    /// The world of the campaign (the place, inventories, memories, persona states and names): the
    /// committed document the readers take and the writers change through the owner (F2).
    world: crate::world::book::WorldBook,
    /// The engine the host started before it listened (over a file store), waiting for the
    /// developer routes to take it; `None` when the routes start the engine themselves.
    #[cfg(feature = "dev-surfaces")]
    prestarted: Mutex<Option<Result<crate::engine::routes::Started, EngineStartError>>>,
    /// The players books: who holds which seat, the friend profiles and the heroes.
    seats: SeatDesk,
    /// The deals open between characters, until accepted, turned down or left behind.
    deals: crate::world::OpenDeals,
    /// The signer of the media links phones are given.
    media_links: crate::media_links::MediaLinks,
    /// The speech service, once the routes are built: a seat's own recordings are written down
    /// through it.
    speech: OnceLock<crate::speech::Speech>,
    /// The look studio, set once when the services start, so the phone's look routes on either
    /// listener reach the same picture generator and text service.
    look: OnceLock<Arc<crate::look::LookStudio>>,
    /// The shared scene-plate image generator, lazily initialized from environment or injected
    /// in tests.
    image_generator: OnceLock<Arc<crate::imagegen::ImageGenerator>>,
    /// The check runner the persona routes started, so a seat's roll on either listener reaches
    /// the same judge, dice and table.
    check_rolls: OnceLock<Arc<crate::persona::check::CheckRoutes>>,
    /// The tempo engine and music director, once mounted, so the lobby and play phases can post
    /// context-relevant musical impulses through the single shared conductor.
    tempo: OnceLock<Arc<crate::tempo::TempoDirector>>,
    /// The shared text runtime, once services mount, so Session Setup can invoke the narrative
    /// engine plotter when launching into the lobby.
    text: OnceLock<Arc<crate::text::TextRuntime>>,
    /// Single shared Narrative Engine director.
    narrative: crate::narrative::NarrativeDirector,
    /// Persistent daily cost ledger for TTS and music generation (with daily TTS budget cap).
    audio_cost: Arc<crate::audio_cost::AudioCostLedger>,
    /// Unified persistent session spend & pool ledger (all model calls + dynamic profit margin).
    spend: Arc<crate::spend::SessionSpendLedger>,
    /// Bounded ring buffer of structured runtime log events for live inspection via MCP.
    runtime_logs: Arc<crate::mcp::RuntimeLogBuffer>,
    /// Thread-safe registry of built-in and custom runtime toggles exposed via MCP.
    toggles: Arc<crate::mcp::ToggleRegistry>,
    /// Active 3D tactical battle bridge state (TV + phone overlays and watcher).
    battle_session: crate::battle_session::BattleSession,
    /// Per-host CSPRNG (or `DF_DISPLAY_TOKEN` for single-table hosts) bearer token authorizing
    /// shared TV frames.
    display_token: String,
    /// Optional session identifier when this state backs one isolated `/s/<session_id>/...` room.
    session_id: Option<String>,
    /// Optional short session tag prefixed onto audit lines (`session=<tag> ...`) for concurrent
    /// multi-session log readability.
    session_tag: OnceLock<String>,
    /// Per-session (or single-table) players storage directory (`seats.json`, `heroes.json`,
    /// `creation.json`, `looks/`, `session-pool.json`).
    players_dir: PathBuf,
    /// Public origin (`https://...`) used for TV QR codes and player join links.
    public_origin: Mutex<Option<String>>,
    /// Optional explicit HMAC secret override for `DFACCT1:` / `DFDISP1:` verification in tests;
    /// falls back to `DF_TABLE_ACCOUNT_SECRET` when `None`.
    account_secret: Mutex<Option<Vec<u8>>>,
    /// Whether bare `/tv` and `/tv/frame` are refused on this host's player listener.
    refuse_bare_tv: AtomicBool,
    /// Whether live play requires an active image generator before hero lock-in or game start.
    require_imagegen: AtomicBool,
    /// Whether the player listener serves an HTTPS public table audience (`Audience::Table`).
    audience_https: AtomicBool,
    /// Bounded live concurrency semaphore for `/playground/grpc` WebSocket tunnels.
    grpc_live_permits: Arc<Semaphore>,
    /// Bounded sub-pool capping unauthenticated `/playground/grpc` tunnels so seated players
    /// and TV displays can never be starved.
    grpc_unauth_permits: Arc<Semaphore>,
    /// Per-principal/IP cap for concurrent live `/playground/grpc` WebSocket tunnels.
    grpc_principal_limiter: Arc<PrincipalTunnelLimiter>,
    /// Bounded live concurrency semaphore for `/battle/grpc` WebSocket proxy tunnels.
    battle_ws_permits: Arc<Semaphore>,
    /// Per-principal/IP cap for concurrent live `/battle/grpc` WebSocket proxy tunnels.
    battle_ws_principal_limiter: Arc<PrincipalTunnelLimiter>,
    /// The seat actions' work, on tasks of their own that shutdown waits for.
    owned: crate::blocking::OwnedWork,
}

/// The engine the routes started, or why it did not start.
pub(crate) type SharedEngine = Arc<Result<EngineHandle, EngineStartError>>;

impl AppState {
    /// `echo` prints new audit lines to the terminal; `None` keeps the log quiet.
    pub fn new(
        canvas: Canvas,
        sink: HostEventSink,
        echo: Option<LineEcho>,
        kind_directory: PathBuf,
        playground_files: PlaygroundFiles,
    ) -> Self {
        let players_dir = playground_files.assets().join(PLAYERS_DIRECTORY);
        Self::build(
            canvas,
            Arc::new(sink),
            echo,
            kind_directory,
            playground_files,
            players_dir,
            None,
        )
    }

    /// Creates an isolated per-session `AppState` sharing the base host's event sink, kind
    /// directory, and read-only playground assets/package, while isolating its own canvas,
    /// `SeatDesk`, room code, display token, media-link secret, engine, world book, and players
    /// storage under `players_dir`.
    pub(crate) fn new_for_session(base: &Self, session_id: String, players_dir: PathBuf) -> Self {
        let registry = base.canvas().registry().clone();
        let state = Self::build(
            Canvas::new(registry),
            Arc::clone(&base.sink),
            None,
            base.kind_directory.clone(),
            base.playground.files().clone(),
            players_dir,
            Some(session_id),
        );
        if let Some(origin) = base.public_origin() {
            state.set_public_origin(&origin);
        }
        if let Some(secret) = base
            .account_secret
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            state.set_account_secret(secret);
        }
        state.set_audience_https(base.audience_is_https());
        state
            .require_imagegen
            .store(base.imagegen_required(), Ordering::Relaxed);
        state
    }

    fn build(
        canvas: Canvas,
        sink: Arc<HostEventSink>,
        echo: Option<LineEcho>,
        kind_directory: PathBuf,
        playground_files: PlaygroundFiles,
        players_dir: PathBuf,
        session_id: Option<String>,
    ) -> Self {
        let seats = SeatDesk::new(players_dir.clone());
        let audio_cost = Arc::new(crate::audio_cost::AudioCostLedger::from_environment(
            playground_files.assets(),
        ));
        let spend = Arc::new(crate::spend::SessionSpendLedger::from_environment(
            &players_dir,
        ));
        let playground = PlaygroundState::new(playground_files, new_boot_id());
        let runtime_logs = Arc::new(crate::mcp::RuntimeLogBuffer::default());
        if session_id.is_none() {
            sink.log().attach_runtime_logs(Arc::clone(&runtime_logs));
        }
        let toggles = Arc::new(crate::mcp::ToggleRegistry::with_builtin_defaults(
            &playground.snapshot().controls,
            sink.level() == crate::observe::EventLevel::Verbose,
        ));
        let grpc_live_permits = Arc::new(Semaphore::new(crate::grpc::MAX_PLAYGROUND_GRPC_TUNNELS));
        let grpc_unauth_permits = Arc::new(Semaphore::new(
            crate::grpc::MAX_UNAUTHENTICATED_GRPC_TUNNELS,
        ));
        let grpc_principal_limiter = Arc::new(PrincipalTunnelLimiter::new(
            crate::grpc::MAX_GRPC_TUNNELS_PER_PRINCIPAL,
        ));
        let battle_ws_permits = Arc::new(Semaphore::new(
            crate::battle_proxy::MAX_WS_PROXY_CONNECTIONS,
        ));
        let battle_ws_principal_limiter = Arc::new(PrincipalTunnelLimiter::new(
            crate::battle_proxy::MAX_BATTLE_WS_PER_PRINCIPAL,
        ));
        let display_token = if session_id.is_some() {
            random_display_token()
        } else {
            resolve_display_token()
        };
        Self {
            canvas: Mutex::new(canvas),
            sink,
            echo,
            kind_directory,
            playground,
            changes: watch::channel(0).0,
            frame: Mutex::new(None),
            building: tokio::sync::Mutex::new(()),
            turns: Mutex::new(BTreeMap::new()),
            motion: Notify::new(),
            ticks: AtomicU64::new(0),
            last_content_change: AtomicU64::new(0),
            frame_logged: AtomicU64::new(0),
            files_revision: Mutex::new(None),
            party_sheets: tokio::sync::Mutex::new(None),
            speaker_rest: SpeakerRest::default(),
            narration_rest: SpeakerRest::default(),
            dm_voice_clip: Mutex::new(None),
            party_strip_rest: SpeakerRest::default(),
            player_links: OnceLock::new(),
            engine: OnceLock::new(),
            // A host that has not started an owner has no durable world: its changes are refused.
            // The unit tests of the routes run without an owner and use the in-memory book.
            #[cfg(not(test))]
            world: crate::world::book::WorldBook::new(),
            #[cfg(test)]
            world: crate::world::book::WorldBook::in_memory(),
            #[cfg(feature = "dev-surfaces")]
            prestarted: Mutex::new(None),
            seats,
            deals: crate::world::OpenDeals::default(),
            media_links: crate::media_links::MediaLinks::new(),
            speech: OnceLock::new(),
            look: OnceLock::new(),
            image_generator: OnceLock::new(),
            check_rolls: OnceLock::new(),
            tempo: OnceLock::new(),
            text: OnceLock::new(),
            narrative: crate::narrative::NarrativeDirector::new(),
            audio_cost,
            spend,
            runtime_logs,
            toggles,
            battle_session: crate::battle_session::BattleSession::default(),
            display_token,
            session_id,
            session_tag: OnceLock::new(),
            players_dir,
            public_origin: Mutex::new(None),
            account_secret: Mutex::new(None),
            refuse_bare_tv: AtomicBool::new(false),
            require_imagegen: AtomicBool::new(crate::imagegen::imagegen_required()),
            audience_https: AtomicBool::new(false),
            grpc_live_permits,
            grpc_unauth_permits,
            grpc_principal_limiter,
            battle_ws_permits,
            battle_ws_principal_limiter,
            owned: crate::blocking::OwnedWork::default(),
        }
    }

    /// Keeps an engine the host started before it listened, for the developer routes to take.
    #[cfg(feature = "dev-surfaces")]
    pub(crate) fn stash_prestarted_engine(
        &self,
        started: Result<crate::engine::routes::Started, EngineStartError>,
    ) {
        *self
            .prestarted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(started);
    }

    /// The engine the host started before it listened, once.
    #[cfg(feature = "dev-surfaces")]
    pub(crate) fn take_prestarted_engine(
        &self,
    ) -> Option<Result<crate::engine::routes::Started, EngineStartError>> {
        self.prestarted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    /// Remembers the engine its routes started. A second call keeps the first: the host runs one
    /// engine.
    pub(crate) fn set_engine(&self, engine: SharedEngine) {
        // The first call wins; a second router over the same state would start a second engine
        // that no phone should reach.
        let _ = self.engine.set(engine);
    }

    /// The world of the campaign: read its snapshot, change it with a delta (`WorldBook`).
    pub(crate) fn world_book(&self) -> &crate::world::book::WorldBook {
        &self.world
    }

    /// The running engine, or `EngineError` saying why there is none.
    pub(crate) fn engine(&self) -> Result<&EngineHandle, EngineError> {
        match self.engine.get().map(AsRef::as_ref) {
            Some(Ok(engine)) => Ok(engine),
            Some(Err(error)) => Err(EngineError::NotStarted {
                cause: error.cause(),
                detail: error.to_string(),
            }),
            None => Err(EngineError::Stopped),
        }
    }

    /// The players books.
    /// The speech service, once the routes were built.
    pub(crate) fn speech(&self) -> Option<&crate::speech::Speech> {
        self.speech.get()
    }

    /// Returns the speech service ONLY when both `sound` and `tts` are enabled on the table's
    /// live audio controls, so muting Sound never silently wastes TTS provider calls.
    pub(crate) fn speech_if_audible(&self) -> Option<&crate::speech::Speech> {
        let speech = self.speech.get()?;
        let controls = self.playground.snapshot().controls;
        if !controls.audio.sound_on || !controls.tts_on {
            self.record_line(format!(
                "SPEECH skipped reason=muted sound={} tts={}",
                controls.audio.sound_on, controls.tts_on
            ));
            return None;
        }
        Some(speech)
    }

    /// Keeps the speech service the routes were built with; the first one stands.
    pub(crate) fn set_speech(&self, speech: crate::speech::Speech) {
        let _first_stands = self.speech.set(speech);
    }

    pub(crate) fn media_links(&self) -> &crate::media_links::MediaLinks {
        &self.media_links
    }

    pub(crate) fn deals(&self) -> &crate::world::OpenDeals {
        &self.deals
    }

    pub(crate) fn seats(&self) -> &SeatDesk {
        &self.seats
    }

    /// Remembers the look studio the services started. A second call keeps the first: the host
    /// runs one picture generator.
    pub(crate) fn set_look(&self, look: Arc<crate::look::LookStudio>) {
        // The first call wins; a second services router over the same state would start a second
        // studio no phone should reach.
        let _ = self.look.set(look);
    }

    /// The look studio, once the services started it.
    pub(crate) fn look(&self) -> Option<&Arc<crate::look::LookStudio>> {
        self.look.get()
    }

    /// Injects a test image generator for scene-plate rendering.
    #[cfg(test)]
    pub(crate) fn set_image_generator(&self, generator: Arc<crate::imagegen::ImageGenerator>) {
        let _ = self.image_generator.set(generator);
    }

    /// Returns the shared image generator for live scene-plate rendering, lazily initializing from
    /// the process environment on first use.
    pub(crate) fn image_generator(&self) -> Arc<crate::imagegen::ImageGenerator> {
        Arc::clone(
            self.image_generator
                .get_or_init(|| Arc::new(crate::imagegen::ImageGenerator::from_environment(self))),
        )
    }

    /// Remembers the check runner the persona routes started. A second call keeps the first: the
    /// host runs one table of rolls.
    pub(crate) fn set_check_rolls(&self, checks: Arc<crate::persona::check::CheckRoutes>) {
        // The first call wins; a second persona router over the same state would roll on dice no
        // phone should reach.
        let _ = self.check_rolls.set(checks);
    }

    /// The tasks seat actions run on, which shutdown waits for (`blocking::run_tracked`).
    pub(crate) fn owned_work(&self) -> &crate::blocking::OwnedWork {
        &self.owned
    }

    /// The check runner, once the persona routes started it.
    pub(crate) fn check_rolls(&self) -> Option<&Arc<crate::persona::check::CheckRoutes>> {
        self.check_rolls.get()
    }

    /// Remembers the shared tempo music director once mounted. A second call keeps the first.
    pub(crate) fn set_tempo(&self, tempo: Arc<crate::tempo::TempoDirector>) {
        let _ = self.tempo.set(tempo);
    }

    /// Whether live play on this table requires an active image generator.
    pub(crate) fn imagegen_required(&self) -> bool {
        self.require_imagegen.load(Ordering::Relaxed)
    }

    /// Overrides the live image-generation requirement for focused tests without mutating process
    /// environment variables.
    #[cfg(test)]
    pub(crate) fn set_require_imagegen(&self, required: bool) {
        self.require_imagegen.store(required, Ordering::Relaxed);
    }

    /// The shared tempo music director, once mounted.
    pub(crate) fn tempo(&self) -> Option<&Arc<crate::tempo::TempoDirector>> {
        self.tempo.get()
    }

    /// Persistent daily cost ledger for TTS and music generation.
    pub fn audio_cost(&self) -> &Arc<crate::audio_cost::AudioCostLedger> {
        &self.audio_cost
    }

    /// Unified persistent session spend & pool ledger for all model calls.
    pub fn spend(&self) -> &Arc<crate::spend::SessionSpendLedger> {
        &self.spend
    }

    /// Bounded ring buffer of structured runtime log events for live inspection via MCP.
    pub fn runtime_logs(&self) -> &Arc<crate::mcp::RuntimeLogBuffer> {
        &self.runtime_logs
    }

    /// Thread-safe registry of built-in and custom toggles exposed via MCP.
    pub fn toggles(&self) -> &Arc<crate::mcp::ToggleRegistry> {
        &self.toggles
    }

    pub fn battle_session(&self) -> &crate::battle_session::BattleSession {
        &self.battle_session
    }

    /// Per-host bearer token authorizing shared TV frames on the player listener.
    pub fn display_token(&self) -> &str {
        &self.display_token
    }

    /// Optional session identifier when this state serves an isolated `/s/<session_id>/...` room.
    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    /// Sets the short session tag prefixed onto audit lines (`session=<tag> ...`). First call wins.
    pub(crate) fn set_session_tag(&self, tag: String) {
        let trimmed = tag.trim();
        if !trimmed.is_empty() {
            let _ = self.session_tag.set(trimmed.to_owned());
        }
    }

    /// Returns the active short session log tag, if set.
    pub(crate) fn session_tag(&self) -> Option<&str> {
        self.session_tag.get().map(String::as_str)
    }

    /// Per-session (or single-table) players directory (`seats.json`, `heroes.json`,
    /// `creation.json`).
    pub(crate) fn players_dir(&self) -> &std::path::Path {
        &self.players_dir
    }

    /// Public origin (`https://...`) used when generating TV lobby QR codes and join URLs.
    pub fn public_origin(&self) -> Option<String> {
        self.public_origin
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Configures the public origin (`https://...`, trailing slashes trimmed) for join/QR links.
    pub fn set_public_origin(&self, origin: &str) {
        let trimmed = origin.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            *self
                .public_origin
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(trimmed.to_owned());
        }
    }

    /// Configures an explicit HMAC secret for `DFACCT1:` / `DFDISP1:` verification (tests).
    pub fn set_account_secret(&self, secret: Vec<u8>) {
        *self
            .account_secret
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(secret);
    }

    /// Returns the active HMAC secret for `DFACCT1:` / `DFDISP1:` verification (explicit override
    /// first, then `DF_TABLE_ACCOUNT_SECRET` from environment).
    pub(crate) fn account_secret(&self) -> Option<Vec<u8>> {
        if let Some(secret) = self
            .account_secret
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            return Some(secret);
        }
        df_campaign::account_grant::secret_from_env()
    }

    /// Controls whether bare `/tv` and `/tv/frame` are refused on the player listener.
    pub fn set_refuse_bare_tv(&self, refuse: bool) {
        self.refuse_bare_tv.store(refuse, Ordering::Relaxed);
    }

    /// Whether bare `/tv` and `/tv/frame` are refused on the player listener.
    pub fn refuses_bare_tv(&self) -> bool {
        self.refuse_bare_tv.load(Ordering::Relaxed)
    }

    /// Constant-time verification of a candidate display token against this host's own random
    /// display token or (for session-scoped states) a signed `DFDISP1:` display grant bound to
    /// this exact `session_id`.
    pub(crate) fn matches_display_token(&self, candidate: &str) -> bool {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            return false;
        }
        if !self.display_token.is_empty()
            && constant_time_eq(trimmed.as_bytes(), self.display_token.as_bytes())
        {
            return true;
        }
        if let (Some(session_id), Some(secret)) =
            (self.session_id.as_deref(), self.account_secret())
        {
            use df_table::ports::Clock as _;
            let now_ms = crate::observe::WallClock.now_ms();
            return df_campaign::account_grant::verify_display(
                &secret, trimmed, session_id, now_ms,
            )
            .is_ok();
        }
        false
    }

    /// Whether `headers` carry a valid display token via `X-DungeonFlux-Display-Token`,
    /// `x-df-display`, or `df_display_token` cookie.
    pub(crate) fn has_valid_display_token(&self, headers: &HeaderMap) -> bool {
        for name in [DISPLAY_TOKEN_HEADER, df_playground::path::DISPLAY_HEADER] {
            if let Some(value) = headers.get(name).and_then(|v| v.to_str().ok())
                && self.matches_display_token(value)
            {
                return true;
            }
        }
        cookie_value(headers, DISPLAY_TOKEN_COOKIE)
            .is_some_and(|token| self.matches_display_token(token))
    }

    /// Resolves the seated seat number authenticated by `headers` (header or cookie), if any.
    pub(crate) async fn seat_of_headers(&self, headers: &HeaderMap) -> Option<u64> {
        let raw_key = seat_key_from_headers(headers)?;
        if !df_playground::seat::wire::is_seat_key(raw_key) {
            return None;
        }
        let hash = crate::seat::key::KeyHash::of(raw_key);
        let mut open = self.seats().open().await.ok()?;
        open.books().seat_of(&hash).map(|record| record.seat)
    }

    /// Whether `headers` authorize reading the shared TV frame stream (`FrameAudience::Shared`)
    /// on the player listener: either a valid display token or the seated host's non-withheld seat
    /// key.
    pub(crate) async fn is_shared_display_authorized(&self, headers: &HeaderMap) -> bool {
        if self.has_valid_display_token(headers) {
            return true;
        }
        let Some(host_seat) = self.seats().host_seat() else {
            return false;
        };
        if self.seat_of_headers(headers).await != Some(host_seat) {
            return false;
        }
        if let Ok(engine) = self.engine()
            && crate::seat::table::withheld_gate(engine, host_seat, false)
                .await
                .is_err()
        {
            return false;
        }
        true
    }

    pub(crate) fn set_audience_https(&self, https: bool) {
        self.audience_https.store(https, Ordering::Relaxed);
    }

    pub(crate) fn audience_is_https(&self) -> bool {
        self.audience_https.load(Ordering::Relaxed)
    }

    pub(crate) fn grpc_live_permits(&self) -> &Arc<Semaphore> {
        &self.grpc_live_permits
    }

    pub(crate) fn grpc_unauth_permits(&self) -> &Arc<Semaphore> {
        &self.grpc_unauth_permits
    }

    pub(crate) fn grpc_principal_limiter(&self) -> &Arc<PrincipalTunnelLimiter> {
        &self.grpc_principal_limiter
    }

    pub(crate) fn battle_ws_permits(&self) -> &Arc<Semaphore> {
        &self.battle_ws_permits
    }

    pub(crate) fn battle_ws_principal_limiter(&self) -> &Arc<PrincipalTunnelLimiter> {
        &self.battle_ws_principal_limiter
    }

    /// Records a structured runtime log event into the bounded ring buffer and emits it to
    /// `df_observe::record_audit_line` for telemetry/audit delivery without duplicating it in the
    /// ring buffer.
    pub fn emit_structured_log(
        &self,
        level: &str,
        subsystem: &'static str,
        message: &str,
        fields: BTreeMap<String, String>,
    ) {
        let mut line = format!("{subsystem} {message}");
        for (key, value) in &fields {
            line.push(' ');
            line.push_str(key);
            line.push('=');
            line.push_str(value);
        }
        self.runtime_logs.record(level, subsystem, message, fields);
        crate::event_log::with_runtime_log_mirror_suppressed(|| {
            df_observe::record_audit_line(subsystem, line);
        });
    }

    /// Remembers the phone page's addresses once the player listener listens. A second call keeps
    /// the first addresses: the host has one player listener.
    pub(crate) fn set_player_links(&self, links: Vec<String>) {
        // The first call wins; there is no second listener whose links could be lost.
        let _ = self.player_links.set(links);
    }

    /// The phone page's addresses on the player listener; empty while the host serves no players.
    pub(crate) fn player_links(&self) -> &[String] {
        self.player_links.get().map_or(&[], Vec::as_slice)
    }

    /// The pending pull-back of the camera after the last spoken line.
    pub(crate) fn speaker_rest(&self) -> &SpeakerRest {
        &self.speaker_rest
    }

    /// The pending clearing of the dungeon master's box after its last line.
    pub(crate) fn narration_rest(&self) -> &SpeakerRest {
        &self.narration_rest
    }

    /// How long the DM narration box dwells after the DM finishes speaking (5 s).
    pub(crate) const DM_DONE_DWELL: Duration = Duration::from_secs(5);
    /// How long the DM narration box dwells when another character starts speaking (2 s).
    pub(crate) const DM_SPEAKER_DWELL: Duration = Duration::from_secs(2);
    /// Encoded bitrate of `SpeechOutputFormat::Mp3At22050Hz32Kbps` in bytes per second.
    pub(crate) const VOICE_CLIP_BYTES_PER_SEC: u64 = 4_000;

    /// Estimates spoken MP3 duration from `clip_bytes` at 32 kbps (`4_000` bytes/sec).
    pub(crate) fn estimated_audio_duration(clip_bytes: u64) -> Duration {
        let millis = clip_bytes
            .saturating_mul(1_000)
            .div_ceil(Self::VOICE_CLIP_BYTES_PER_SEC);
        Duration::from_millis(millis)
    }

    /// Scales a 1.0x narration reading/dwell duration when TTS runs faster than 1.0x
    /// (`DF_TTS_SPEED > 1.0`), leaving durations unchanged for `<= 1.0` or non-finite speeds.
    pub(crate) fn scale_duration_for_tts_speed(duration: Duration, speed: f32) -> Duration {
        if !speed.is_finite() || speed <= 1.0 {
            return duration;
        }
        let scale = (f64::from(speed) * 1_000.0).round() / 1_000.0;
        if !scale.is_finite() || scale <= 1.0 {
            return duration;
        }
        duration.div_f64(scale)
    }

    /// Computes the DM narration fallback dwell floor: at least `fallback` (reading time), and
    /// when a voice clip of `clip_bytes` is attached, at least `estimated_audio_duration +
    /// DM_DONE_DWELL` so TV subtitles remain visible for the full spoken clip.
    pub(crate) fn narration_dwell_for_clip(
        fallback: Duration,
        clip_bytes: Option<u64>,
    ) -> Duration {
        match clip_bytes {
            Some(bytes) if bytes > 0 => fallback
                .max(Self::estimated_audio_duration(bytes).saturating_add(Self::DM_DONE_DWELL)),
            _ => fallback,
        }
    }

    /// Computes the DM narration dwell floor for a voiced clip generated at `tts_speed`, scaling
    /// the 1.0x reading-time `fallback` down when `tts_speed > 1.0` while preserving the encoded
    /// MP3 audio duration floor (`estimated_audio_duration + DM_DONE_DWELL`).
    pub(crate) fn scaled_narration_dwell_for_clip(
        fallback: Duration,
        clip_bytes: Option<u64>,
        tts_speed: f32,
    ) -> Duration {
        let scaled_fallback = Self::scale_duration_for_tts_speed(fallback, tts_speed);
        Self::narration_dwell_for_clip(scaled_fallback, clip_bytes)
    }

    /// Schedules clearing the DM narration box after `fallback` (reading-time ceiling) and tracks
    /// `clip` so [`Self::on_dm_clip_ended`] switches to [`Self::DM_DONE_DWELL`] (5 s) as soon as
    /// the DM's TTS clip finishes playing on `/tv`. When `clip` names a stored media file, its
    /// byte length extends the fallback ceiling to cover the entire spoken audio clip.
    pub(crate) fn schedule_dm_narration_clear(
        self: &Arc<Self>,
        clip: Option<String>,
        fallback: Duration,
    ) {
        let clip_bytes = clip.as_deref().and_then(|name| {
            let path = crate::media_library::media_directory(self.playground().files()).join(name);
            std::fs::metadata(path).ok().map(|meta| meta.len())
        });
        self.schedule_dm_narration_clear_with_bytes(clip, clip_bytes, fallback);
    }

    /// Schedules clearing the DM narration box using an explicit `clip_bytes` length (avoiding a
    /// filesystem stat when the caller already has `Voiced::Played { bytes, .. }`), cancelling any
    /// prior clear timer first.
    pub(crate) fn schedule_dm_narration_clear_with_bytes(
        self: &Arc<Self>,
        clip: Option<String>,
        clip_bytes: Option<u64>,
        fallback: Duration,
    ) {
        self.narration_rest.cancel();
        let dwell = if clip.is_some() {
            let speed = df_providers::NativeSpeechProvider::configured_tts_speed();
            Self::scaled_narration_dwell_for_clip(fallback, clip_bytes, speed)
        } else {
            Self::narration_dwell_for_clip(fallback, clip_bytes)
        };
        *self
            .dm_voice_clip
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = clip;
        self.arm_narration_clear(dwell);
    }

    /// Called when `/tv` reports that `media` finished playing. If it matches the active DM voice
    /// clip, dwells the DM narration box for [`Self::DM_DONE_DWELL`] (5 s) and then clears it.
    pub(crate) fn on_dm_clip_ended(self: &Arc<Self>, media: &str) {
        let matched = {
            let mut active = self
                .dm_voice_clip
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if active.as_deref() == Some(media) {
                *active = None;
                true
            } else {
                false
            }
        };
        if matched {
            self.record_line(format!(
                "PERSONA narration_dwell media={media} dwell_ms={} reason=dm_done",
                Self::DM_DONE_DWELL.as_millis()
            ));
            self.arm_narration_clear(Self::DM_DONE_DWELL);
        }
    }

    /// Called when another character speaks: if the DM narration box is currently onscreen,
    /// shortens its remaining dwell to [`Self::DM_SPEAKER_DWELL`] (2 s).
    pub(crate) fn on_character_speaking(self: &Arc<Self>) {
        if !matches!(
            self.playground().snapshot().scene.narration,
            df_playground::overlay::Edit::Set(_)
        ) {
            return;
        }
        *self
            .dm_voice_clip
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        self.record_line(format!(
            "PERSONA narration_dwell dwell_ms={} reason=character_speaking",
            Self::DM_SPEAKER_DWELL.as_millis()
        ));
        self.arm_narration_clear(Self::DM_SPEAKER_DWELL);
    }

    fn arm_narration_clear(self: &Arc<Self>, dwell: Duration) {
        let armed_narration = self.playground().snapshot().scene.narration.clone();
        let app = Arc::downgrade(self);
        self.narration_rest.keep(tokio::spawn(async move {
            tokio::time::sleep(dwell).await;
            if let Some(app) = app.upgrade() {
                // Only clear if the narration box still holds the exact line that armed this timer;
                // never wipe a newer player or NPC caption that arrived in the meantime.
                if app.playground().snapshot().scene.narration == armed_narration {
                    let _ = crate::playground::apply_scene_changes(
                        &app,
                        vec![df_playground::scene::SceneChange::ClearNarration {}],
                    )
                    .await;
                }
            }
        }));
    }

    pub(crate) fn party_strip_rest(&self) -> &SpeakerRest {
        &self.party_strip_rest
    }

    /// Says that something a reader could see has changed. A reader waiting on `changes` wakes.
    pub(crate) fn announce_change(&self) {
        self.changes.send_modify(|count| {
            *count += 1;
            // Stored under the channel's lock, so it never goes back past a later change.
            self.last_content_change.store(*count, Ordering::Release);
        });
    }

    /// Says that the clock moved something: readers wake as for any change, but no frame line is
    /// written for it (a travel steps every tick).
    fn announce_motion(&self) {
        self.changes.send_modify(|count| *count += 1);
    }

    #[cfg(test)]
    pub(crate) fn announce_motion_for_test(&self) {
        self.announce_motion();
    }

    /// The count of changes so far.
    pub(crate) fn change_count(&self) -> u64 {
        *self.changes.borrow()
    }

    /// The change count of the newest non-motion change (`announce_change`), read lock-free.
    /// Untouched by clock motion ticks (`announce_motion`).
    pub(crate) fn last_content_change(&self) -> u64 {
        self.last_content_change.load(Ordering::Acquire)
    }

    /// A receiver that sees every later announcement.
    pub(crate) fn watch_changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    #[cfg(feature = "dev-surfaces")]
    /// Wakes the clock. Call it after an effect that may have started a travel; a signal with
    /// nothing waiting is kept, so one made before the clock parks is not lost.
    pub(crate) fn wake_clock(&self) {
        self.motion.notify_one();
    }

    /// Waits until the clock is woken.
    pub(crate) async fn clock_woken(&self) {
        self.motion.notified().await;
    }

    #[cfg(feature = "dev-surfaces")]
    /// Says that the turn of `element` just changed, so the page is gliding it for `TURN_SETTLE`.
    /// Elements whose glide is over are forgotten, so this holds only the ones turned lately.
    pub(crate) fn note_turn(&self, element: ElementId) {
        let now = Instant::now();
        let mut turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        turns.retain(|_, turned| now.saturating_duration_since(*turned) < TURN_SETTLE);
        turns.insert(element, now);
    }

    #[cfg(feature = "dev-surfaces")]
    /// How much longer the page is gliding the turn of `element`, or `None` when it is not.
    pub(crate) fn turn_settling(&self, element: &ElementId) -> Option<Duration> {
        let turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        let turned = turns.get(element)?;
        TURN_SETTLE.checked_sub(Instant::now().saturating_duration_since(*turned))
    }

    #[cfg(feature = "dev-surfaces")]
    /// Forgets the turns of `elements` that no longer exist.
    pub(crate) fn forget_turns(&self, elements: &[String]) {
        self.turns
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|element, _| !elements.iter().any(|gone| gone == element.as_str()));
    }

    /// Whether any element is travelling.
    pub(crate) fn is_moving(&self) -> bool {
        self.canvas().is_moving()
    }

    /// How many ticks have taken the canvas lock.
    pub fn tick_count(&self) -> u64 {
        self.ticks.load(Ordering::Relaxed)
    }

    /// Single shared Narrative Engine director.
    pub fn narrative(&self) -> &crate::narrative::NarrativeDirector {
        &self.narrative
    }

    /// Stores the shared text runtime once services mount.
    pub(crate) fn set_text(&self, text: Arc<crate::text::TextRuntime>) {
        let _ = self.text.set(text);
    }

    /// Returns the shared text runtime if mounted.
    pub(crate) fn text(&self) -> Option<Arc<crate::text::TextRuntime>> {
        self.text.get().cloned()
    }

    /// How many elements are travelling. It copies the elements under the canvas lock, so it is
    /// for the clock's wake-up line and the status, not for every tick.
    pub(crate) fn moving_count(&self) -> usize {
        self.canvas()
            .elements()
            .filter(|element| element.motion.is_some())
            .count()
    }

    /// `true` the first time a frame of change count `count` that holds the newest change that was
    /// not the clock's is served, so the caller writes its `FRAME served` line once per such
    /// change. Frames that differ only by the clock's steps of a travel are not logged.
    pub(crate) fn first_to_serve_frame(&self, count: u64) -> bool {
        let change = self.last_content_change.load(Ordering::Relaxed);
        if count < change {
            return false;
        }
        let marker = change.saturating_add(1);
        self.frame_logged.fetch_max(marker, Ordering::Relaxed) < marker
    }

    fn cached_canvas(&self, count: u64) -> Option<Arc<[u8]>> {
        self.frame
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|cached| cached.count == count)
            .map(|cached| Arc::clone(&cached.json))
    }

    /// The canvas half of the frame as JSON: every element is copied once under the canvas lock,
    /// and written after the lock is released. Blocking work: call it off the runtime threads.
    fn build_canvas_json(&self) -> Result<Arc<[u8]>, FrameError> {
        let canvas = frame_canvas(&self.canvas()).map_err(FrameError::View)?;
        let json = serde_json::to_vec(&canvas).map_err(FrameError::Json)?;
        Ok(json.into())
    }

    /// The shared screen's frame for the current change count (`frame_for`), for a test.
    #[cfg(all(test, feature = "dev-surfaces"))]
    pub(crate) async fn frame(self: &Arc<Self>) -> Result<BuiltFrame, FrameError> {
        self.frame_for(FrameAudience::Shared).await
    }

    /// The frame for the current change count, as `audience` is sent it. The shared screen's
    /// canvas half is built once per count, on the blocking pool, and every reader of that count
    /// shares the same bytes; the playground half is made for each reader, so a move's
    /// `elapsed_ms` is its age now and a late reader continues from where the move is. A phone's
    /// frame leaves out what a phone does not draw (`df_playground::frame::Frame::for_player`).
    pub(crate) async fn frame_for(
        self: &Arc<Self>,
        audience: FrameAudience,
    ) -> Result<BuiltFrame, FrameError> {
        if audience == FrameAudience::Player {
            return self.player_frame().await;
        }
        let mut count = self.change_count();
        let canvas = match self.cached_canvas(count) {
            Some(canvas) => canvas,
            None => {
                let _building = self.building.lock().await;
                // Another reader may have built it while this one waited.
                count = self.change_count();
                match self.cached_canvas(count) {
                    Some(canvas) => canvas,
                    None => {
                        let builder = Arc::clone(self);
                        let json = tokio::task::spawn_blocking(move || builder.build_canvas_json())
                            .await
                            .map_err(FrameError::Task)??;
                        *self.frame.lock().unwrap_or_else(PoisonError::into_inner) =
                            Some(CachedCanvas {
                                count,
                                json: Arc::clone(&json),
                            });
                        json
                    }
                }
            }
        };
        let controls = self.party_with_sheets(self.playground.snapshot()).await;
        self.assemble_frame(count, canvas, &controls).await
    }

    /// A phone's frame: the canvas's revision without its elements, and the controls a phone
    /// draws (`df_playground::frame::player_controls`). Small, so it is made for each reader.
    async fn player_frame(&self) -> Result<BuiltFrame, FrameError> {
        let count = self.change_count();
        let canvas = FrameCanvas {
            revision: self.canvas().revision(),
            elements: Vec::new(),
        };
        let canvas = serde_json::to_vec(&canvas).map_err(FrameError::Json)?;
        let mut controls =
            player_controls(self.party_with_sheets(self.playground.snapshot()).await);
        // Defense-in-depth: never expose room join code or join link on player frames.
        controls.scene.lobby = Edit::Keep;
        self.assemble_frame(count, canvas.into(), &controls).await
    }

    /// The frame's JSON pieces around its canvas half: its count, its controls and the revision of
    /// the playground's files.
    async fn assemble_frame(
        &self,
        count: u64,
        canvas: Arc<[u8]>,
        controls: &ControlsReply,
    ) -> Result<BuiltFrame, FrameError> {
        let controls = serde_json::to_vec(controls).map_err(FrameError::Json)?;
        let files = serde_json::to_vec(&self.files_revision().await?).map_err(FrameError::Json)?;
        let head = format!("{{\"frame\":{count},\"canvas\":").into_bytes();
        let tail = [
            b",\"controls\":".as_slice(),
            controls.as_slice(),
            b",\"asset_revision\":",
            files.as_slice(),
            b"}",
        ]
        .concat();
        Ok(BuiltFrame {
            canvas,
            count,
            head,
            tail,
        })
    }

    /// The controls with the party strip's heroes' numbers from their sheets: a card that names
    /// its character (`PartyMember::character`) shows the hit points and Armor Class of that
    /// hero's sheet, and none until the hero has one (never a sample), and the headshot of the
    /// hero's pack as its picture once it is made. A card that names no character keeps what it
    /// was given.
    pub(crate) async fn party_with_sheets(&self, mut reply: ControlsReply) -> ControlsReply {
        let Edit::Set(party) = &mut reply.scene.party else {
            return reply;
        };
        let characters = party_characters(party);
        if characters.is_empty() {
            return reply;
        }
        let sheets = self.party_sheets(characters).await;
        for member in party.iter_mut() {
            let Some(character) = &member.character else {
                continue;
            };
            let Some(hero) = sheets.get(character) else {
                continue;
            };
            let sheet = hero.sheet;
            member.hit_points = sheet.map(|sheet| sheet.current_hp);
            member.maximum_hit_points = sheet.map(|sheet| sheet.max_hp);
            member.armor_class = sheet.map(|sheet| sheet.armor_class);
            if hero.headshot.is_some() {
                member.portrait.clone_from(&hero.headshot);
            }
        }
        reply
    }

    /// The sheets of `characters`, read from the creation record when the change count moved
    /// since they were last read (a sheet is made or changed through a change). A record that
    /// cannot be read gives no sheet and writes `PARTY sheet_unreadable character= error=`.
    async fn party_sheets(&self, characters: BTreeSet<String>) -> BTreeMap<String, PartyHero> {
        let count = self.change_count();
        let mut kept = self.party_sheets.lock().await;
        if let Some(sheets) = kept.as_ref().filter(|sheets| {
            sheets.count == count
                && characters
                    .iter()
                    .all(|character| sheets.sheets.contains_key(character))
        }) {
            return sheets.sheets.clone();
        }
        let sheets = self.read_party_heroes(characters).await;
        *kept = Some(PartySheets {
            count,
            sheets: sheets.clone(),
        });
        sheets
    }

    /// The party strip's heroes now: what the cards name, read again. A hero's headshot is made
    /// in the background and a sheet can change with no change of the table, so the files watch
    /// asks this: a difference is kept and announced as a change, and the cards follow within its
    /// interval. Whether it changed.
    pub(crate) async fn refresh_party_heroes(&self) -> bool {
        let reply = self.playground.snapshot();
        let Edit::Set(party) = &reply.scene.party else {
            return false;
        };
        let characters = party_characters(party);
        if characters.is_empty() {
            return false;
        }
        let fresh = self.read_party_heroes(characters).await;
        let unchanged = self
            .party_sheets
            .lock()
            .await
            .as_ref()
            .is_some_and(|kept| kept.sheets == fresh);
        if unchanged {
            return false;
        }
        self.announce_change();
        *self.party_sheets.lock().await = Some(PartySheets {
            count: self.change_count(),
            sheets: fresh,
        });
        true
    }

    /// Reads the sheet and the headshot of each of `characters`.
    async fn read_party_heroes(&self, characters: BTreeSet<String>) -> BTreeMap<String, PartyHero> {
        let mut sheets = BTreeMap::new();
        for character in characters {
            let sheet = match crate::creation::hero_summary(self, &character).await {
                Ok(sheet) => sheet,
                Err(error) => {
                    self.record_line(format!(
                        "PARTY sheet_unreadable character={character} error={}",
                        error.key()
                    ));
                    None
                }
            };
            let headshot = self.headshot_of(&character).await;
            sheets.insert(character, PartyHero { sheet, headshot });
        }
        sheets
    }

    /// The headshot of the pack of the hero whose character is `character` (a seat's hero, as its
    /// persona names it), once it is made.
    async fn headshot_of(&self, character: &str) -> Option<String> {
        let mut open = self.seats().open().await.ok()?;
        let books = open.books();
        let hero = books
            .records()
            .iter()
            .filter_map(|record| record.hero)
            .find(|hero| crate::seat::scenario::persona_of(*hero) == character)?;
        books.hero(hero)?.pack.headshot.picture().map(str::to_owned)
    }

    /// The revision of the playground's files the frames carry: the one kept, or the files read
    /// now (off the runtime threads) when none is kept yet.
    async fn files_revision(&self) -> Result<String, FrameError> {
        let kept = self
            .files_revision
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match kept {
            Some(revision) => Ok(revision),
            None => {
                let revision = self
                    .read_files_revision()
                    .await
                    .map_err(FrameError::Files)?;
                *self
                    .files_revision
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = Some(revision.clone());
                Ok(revision)
            }
        }
    }

    async fn read_files_revision(&self) -> Result<String, FileError> {
        let files = self.playground.files().clone();
        crate::blocking::run_blocking(
            move || crate::playground::revision(&files),
            FileError::Stopped,
        )
        .await
    }

    /// Reads the playground's files again: a revision other than the one kept is kept and
    /// announced as a change, so every page learns of a new theme, fixture or package from its
    /// next frame. The new revision, when it changed. One read serves every page, however many
    /// follow the host.
    pub(crate) async fn refresh_files_revision(&self) -> Result<Option<String>, FileError> {
        let revision = self.read_files_revision().await?;
        let changed = {
            let mut kept = self
                .files_revision
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let changed = kept.as_ref().is_some_and(|kept| *kept != revision);
            *kept = Some(revision.clone());
            changed
        };
        if !changed {
            return Ok(None);
        }
        self.announce_change();
        Ok(Some(revision))
    }

    /// Advances every travelling element by `seconds` of the host's clock. Idle, it takes the lock
    /// and returns. A tick that moved something is announced, and an arrival is echoed.
    pub fn tick(&self, seconds: f32) {
        self.ticks.fetch_add(1, Ordering::Relaxed);
        let report = {
            let mut canvas = self.canvas();
            if !canvas.is_moving() {
                return;
            }
            canvas.tick(seconds, &*self.sink)
        };
        if report.moved > 0 || !report.arrived.is_empty() {
            self.announce_motion();
        }
        if !report.arrived.is_empty() {
            self.echo_new_lines();
        }
    }

    pub(crate) fn canvas(&self) -> MutexGuard<'_, Canvas> {
        self.canvas.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The host's sink as a shared handle, for the engine to record through (its fatal lines
    /// then reach the shared diagnostic path the host composed).
    pub(crate) fn shared_sink(&self) -> Arc<HostEventSink> {
        Arc::clone(&self.sink)
    }

    pub(crate) fn sink(&self) -> &HostEventSink {
        &self.sink
    }

    pub(crate) fn log(&self) -> &Arc<EventLog> {
        self.sink.log()
    }

    #[cfg(feature = "dev-surfaces")]
    pub(crate) fn kind_directory(&self) -> &Path {
        &self.kind_directory
    }

    pub(crate) fn playground(&self) -> &PlaygroundState {
        &self.playground
    }

    /// Records a rejection that happened before a request became an effect.
    pub(crate) fn record_rejection(
        &self,
        effect: Option<EffectKind>,
        element: Option<ElementId>,
        cause: RejectionCause,
    ) {
        self.sink.record(&TableEvent::EffectRejected {
            effect,
            element,
            cause,
        });
    }

    /// Records one audit line that is not a table event, such as a playground change. Inside a
    /// request this is all a route does: the `guard_requests` middleware echoes the request's lines
    /// once it has been answered. It takes no lock but the log's, so it may run under the canvas
    /// lock.
    pub(crate) fn record_line(&self, text: String) {
        let line = match self.session_tag() {
            Some(tag) => format!("session={tag} {text}"),
            None => text,
        };
        self.log().push(line);
    }

    /// Records one audit line and queues it for the terminal at once, for work that goes on after
    /// its request was answered (a background job), which no middleware echoes. Call it with no
    /// lock held.
    pub(crate) fn record_line_and_echo(&self, text: String) {
        self.record_line(text);
        self.echo_new_lines();
    }

    /// Waits up to `patience` for the terminal echo to print what is queued, and stops it taking
    /// more. `true` when it did (or there is no echo).
    pub fn finish_echo(&self, patience: Duration) -> bool {
        self.echo.as_ref().is_none_or(|echo| echo.finish(patience))
    }

    /// The log and its echo, as `host status` shows them.
    pub(crate) fn log_status(&self) -> LogStatus {
        let counts = self.log().counts();
        LogStatus {
            latest: counts.latest,
            kept: counts.kept,
            bytes: counts.bytes,
            forgotten: counts.forgotten,
            echo_pending: self.echo.as_ref().map_or(0, LineEcho::pending_bytes),
            echo_dropped: self.echo.as_ref().map_or(0, LineEcho::dropped_lines),
            echo_writer_gone: self.echo.as_ref().is_some_and(LineEcho::writer_gone),
            undelivered_audit_lines: df_observe::undelivered_audit_lines(),
        }
    }

    /// What `GET /dev/host/status` answers.
    pub(crate) fn host_status(&self) -> HostStatus {
        HostStatus {
            log: self.log_status(),
            sink: self.sink.health(),
            clock: ClockStatus {
                ticks: self.tick_count(),
                moving: self.moving_count(),
                tick_ms: saturating_millis(TICK_INTERVAL),
            },
            engine_sink: None,
            player_links: self.player_links().to_vec(),
        }
    }

    /// Prints new audit lines. Call it with no lock held.
    pub(crate) fn echo_new_lines(&self) {
        if let Some(echo) = &self.echo {
            echo.echo_new(self.log());
        }
    }
}

#[cfg(test)]
mod shared_display_auth_tests {
    use axum::http::{HeaderMap, HeaderName, HeaderValue};
    use df_playground::path::SEAT_KEY_HEADER;
    use df_playground::seat::wire::hex_digits;
    use df_table::identity::SeatId;

    use crate::engine::fence::{FenceUpdate, HoldKey};
    use crate::seat::book::{Book, Holder};
    use crate::seat::key::KeyHash;
    use crate::state::DISPLAY_TOKEN_HEADER;
    use crate::test_support::{STARTER_FILES, start};

    #[tokio::test]
    async fn held_host_seat_cannot_authorize_shared_display_stream() {
        let running = start(&STARTER_FILES).await;
        let state = &running.state;
        let host_phone = hex_digits(&[213_u8; 32]);
        let host_key = KeyHash::of(&host_phone);
        {
            let mut open = state.seats().open().await.expect("opens book");
            open.books().seat(&host_key, 1, Holder::Guest, "Host", 1);
            open.save(Book::Seats).await.expect("saves seats");
        }
        let _ = state.seats().take_host(1);

        let mut host_headers = HeaderMap::new();
        host_headers.insert(
            HeaderName::from_static(SEAT_KEY_HEADER),
            HeaderValue::from_str(&host_phone).expect("header"),
        );
        assert!(
            state.is_shared_display_authorized(&host_headers).await,
            "unheld host seat authorizes shared display"
        );

        let engine = state.engine().expect("dev engine runs");
        let hold = HoldKey::SeatHeld {
            seat: SeatId::new(1),
        };
        engine
            .fence(FenceUpdate::Hold { hold })
            .await
            .expect("holds host seat");
        assert!(
            !state.is_shared_display_authorized(&host_headers).await,
            "held host seat must NOT authorize shared display"
        );

        // Display token remains independent of seat holds.
        let mut display_headers = HeaderMap::new();
        display_headers.insert(
            HeaderName::from_static(DISPLAY_TOKEN_HEADER),
            HeaderValue::from_str(state.display_token()).expect("header"),
        );
        assert!(state.is_shared_display_authorized(&display_headers).await);

        engine
            .fence(FenceUpdate::Clear { hold })
            .await
            .expect("clears hold");
        assert!(
            state.is_shared_display_authorized(&host_headers).await,
            "unheld host seat regains shared display authorization"
        );
    }

    #[test]
    fn tts_speed_scales_voiced_narration_fallback_dwell_cleanly() {
        use std::time::Duration;

        use crate::state::AppState;

        assert_eq!(
            AppState::scale_duration_for_tts_speed(Duration::from_secs(12), 1.2),
            Duration::from_secs(10)
        );
        assert_eq!(
            AppState::scale_duration_for_tts_speed(Duration::from_secs(12), 1.0),
            Duration::from_secs(12)
        );
        assert_eq!(
            AppState::scale_duration_for_tts_speed(Duration::from_secs(12), 0.7),
            Duration::from_secs(12)
        );
        assert_eq!(
            AppState::scale_duration_for_tts_speed(Duration::from_secs(12), f32::NAN),
            Duration::from_secs(12)
        );
        // Short clip (1 s audio + 5 s grace = 6 s): fallback 18 s shrinks to 15 s at 1.2x.
        assert_eq!(
            AppState::scaled_narration_dwell_for_clip(Duration::from_secs(18), Some(4_000), 1.2),
            Duration::from_secs(15)
        );
        // Long clip (20 s audio + 5 s grace = 25 s): audio floor still dominates fallback.
        assert_eq!(
            AppState::scaled_narration_dwell_for_clip(Duration::from_secs(12), Some(80_000), 1.2),
            Duration::from_secs(25)
        );
    }
}
