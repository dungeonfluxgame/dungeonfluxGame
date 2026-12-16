//! Core `AppState` definition, constructors, and service/configuration accessors.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Instant;

use tokio::sync::{Notify, Semaphore, watch};

use df_table::canvas::Canvas;
use df_table::element::ElementId;

use super::auth::{PrincipalTunnelLimiter, random_display_token, resolve_display_token};
use super::frame::{CachedCanvas, PartySheets};
use super::new_boot_id;
use crate::cast::routes::SpeakerRest;
use crate::engine::EngineHandle;
use crate::engine::report::EngineError;
use crate::engine::setup::EngineStartError;
use crate::observe::HostEventSink;
use crate::playground::{PlaygroundFiles, PlaygroundState};
use crate::seat::{PLAYERS_DIRECTORY, SeatDesk};
use crate::sink::LineEcho;

/// Everything the handlers share.
pub struct AppState {
    pub(super) canvas: Mutex<Canvas>,
    pub(super) sink: Arc<HostEventSink>,
    pub(super) echo: Option<LineEcho>,
    pub(super) kind_directory: PathBuf,
    pub(super) playground: PlaygroundState,
    /// Counts the host's changes. A reader waiting for news waits on this.
    pub(super) changes: watch::Sender<u64>,
    /// The canvas half of the frame last built, for the change count it was built at.
    pub(super) frame: Mutex<Option<CachedCanvas>>,
    /// Held while the canvas half is built, so readers that miss the cache at the same moment wait
    /// for one build instead of each making their own.
    pub(super) building: tokio::sync::Mutex<()>,
    /// When each element's turn last changed, for as long as the page is still gliding it.
    #[cfg_attr(
        not(feature = "dev-surfaces"),
        expect(dead_code, reason = "only the dev effect route turns elements")
    )]
    pub(super) turns: Mutex<BTreeMap<ElementId, Instant>>,
    /// Signalled when an element starts to travel, so the clock can sleep while nothing moves.
    pub(super) motion: Notify,
    /// How many ticks took the canvas lock, so a test can see that an idle clock does not.
    pub(super) ticks: AtomicU64,
    /// The change count of the newest change that was not the clock moving something, so a frame
    /// line is written for what a person changed and not for each step of a travel.
    pub(super) last_content_change: AtomicU64,
    /// One more than the newest `last_content_change` a `FRAME served` line was written for (0:
    /// none), so each change is logged once however many pages read it.
    pub(super) frame_logged: AtomicU64,
    /// The revision of the playground's files (`playground::revision`) the frames carry, once read;
    /// the files watch (`refresh_files_revision`) keeps it current.
    pub(super) files_revision: Mutex<Option<String>>,
    /// The sheets of the party strip's heroes as of a change count (`party_with_sheets`), so
    /// the creation record is read once a change, not once a page and a poll.
    pub(super) party_sheets: tokio::sync::Mutex<Option<PartySheets>>,
    /// The pending pull-back of the camera after the last spoken line (`cast::routes`).
    pub(super) speaker_rest: SpeakerRest,
    /// The pending clearing of the dungeon master's box after its last line (`persona narrate`),
    /// one rest timer like the camera's.
    pub(super) narration_rest: SpeakerRest,
    /// Active DM TTS clip name (e.g. `voice-37.mp3`) while a DM narration box is onscreen, so the
    /// box dwells for [`DM_DONE_DWELL`] (5 s) once the TV reports that clip ended.
    pub(super) dm_voice_clip: Mutex<Option<String>>,
    /// The pending fade of the party strip after the party reached a new place
    /// (`world::routes::show_party_strip`).
    pub(super) party_strip_rest: SpeakerRest,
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
    pub(super) runtime_logs: Arc<crate::mcp::RuntimeLogBuffer>,
    /// Thread-safe registry of built-in and custom runtime toggles exposed via MCP.
    toggles: Arc<crate::mcp::ToggleRegistry>,
    /// Active 3D tactical battle bridge state (TV + phone overlays and watcher).
    battle_session: crate::battle_session::BattleSession,
    /// Per-host CSPRNG (or `DF_DISPLAY_TOKEN` for single-table hosts) bearer token authorizing
    /// shared TV frames.
    pub(super) display_token: String,
    /// Optional session identifier when this state backs one isolated `/s/<session_id>/...` room.
    pub(super) session_id: Option<String>,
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
}
