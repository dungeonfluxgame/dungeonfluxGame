//! The player listener: an opt-in second listener (`serve --players N`) on every network address,
//! so a phone on the home network loads the phone page, stays live and comes back by itself.
//!
//! It owns that listener: its router, its guard, the watch over the open pages and the address it
//! announces. The router serves an explicit allow-list of handlers the dev router also serves (one
//! handler each, never a copy): the phone page at `df_playground::path::PLAY`, its files, the frame
//! long poll, the media and dice files, what the playground shows, what the host offers a page
//! (`path::PLAYGROUND_CAPABILITIES`, the player listener's own answer: no speech routes), the
//! page's own report (only with `dev-surfaces`), and the
//! player routes of the seats (`seat::routes`), the seat's live pages (`seat_pages`) and the look
//! studio (`look::routes`). Anything else answers 404, so no `/dev/` route but that report is
//! reachable from the network, and the production host (without `dev-surfaces`) has no `/dev/`
//! route at all and serves its client files and fixtures only from the verified release package
//! (`playground::package`). A phone changes only what its own seat key holds: it joins or
//! leaves a seat, chooses a hero and makes its look (the look's refines are paid image calls), says
//! ready or not ready, starts the game (which runs the table's scenario, when it has one), says its
//! hero's lines when the table asks, keeps notes in its own notebook and (on a development host)
//! sends its page's report.
//! It never changes the shown scene directly. The guard (`guard::Audience::Players`) accepts only
//! this machine's own addresses (and loopback) on the player port and refuses a cross-site change;
//! the dev API's guard middleware (`server::guard_requests`) runs it as a route layer, so refusals
//! are written alike and an address no route has answers 404. It accepts the connections itself
//! (`connections`), so shutdown can end every one of them at its deadline.
//!
//! At startup it finds the address this machine reaches the network from, with no packet sent, and
//! writes `HOST player_listener url=http://<address>:<port>/play port=<port>` (or, when there is
//! none, `url=http://127.0.0.1:<port>/play port=<port> lan=none reason=..`). While it serves, its
//! watch writes the `CLIENT link state=quiet` line of a phone gone quiet and the `CLIENT gone` line
//! of a page gone, even when nothing else asks, and the `PLAYER traffic` line of what it sent.
//! Beside its seat's view, the phone still sees the same dev-mode phone view as the playground's
//! phone pane, which is not a private per-seat view.
//!
//! With `dev-surfaces`, the loopback dev listener also serves `path::PHONE_LINK`, the phone page's
//! address in large
//! text and as a QR code with the friends waiting for approval (`phone_link`), so the owner can
//! scan it from the PC's screen, and the seat routes and their dev routes.

mod connections;
#[cfg(feature = "dev-surfaces")]
mod phone_link;
mod traffic;

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::routing::{any, get, post};
use axum::{Router, middleware};
use tokio::net::{TcpListener, UdpSocket};

use crate::guard::Audience;
use crate::limits::{
    CLIENT_WATCH_INTERVAL, MAXIMUM_CONTROL_CONNECTIONS, MAXIMUM_PLAYER_CONNECTIONS,
    MAXIMUM_PLAYER_REQUEST_BYTES, PLAYER_HEADER_READ_TIMEOUT, PLAYER_TRAFFIC_WINDOW,
    PLAYER_WRITE_STALL_TIMEOUT,
};
use crate::server::{ListenerGuard, guard_requests};
use crate::state::AppState;
use crate::wire::route;

pub use self::connections::StopSignals;
pub(crate) use self::traffic::PlayerTraffic;

/// The addresses of the player routes the dev listener serves.
#[cfg(feature = "dev-surfaces")]
pub mod path {
    /// The phone page's address in large text and as a QR code (GET, loopback dev listener only).
    pub const PHONE_LINK: &str = "/playground/phone-link";
}

/// A documentation address (RFC 5737) a socket is pointed at to learn which local address the
/// network route leaves from. Pointing a UDP socket sends nothing.
const ROUTE_PROBE: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 9);

/// The player listener, bound and not yet serving, with the addresses it answers to.
#[derive(Debug)]
pub struct PlayerListener {
    listener: TcpListener,
    port: u16,
    addresses: Vec<IpAddr>,
    /// Why no network address was found, when none was.
    missing_address: Option<io::ErrorKind>,
    /// A placed host's public origin: the listener then answers only requests for that origin
    /// and its links are built from it.
    public_origin: Option<String>,
    /// Public origins accepted by a standalone player listener behind a reverse proxy
    /// (`DF_GAMEPLAY_PUBLIC_URL` + `DF_GAMEPLAY_ALLOWED_ORIGINS`).
    public_origins: Vec<String>,
}

impl PlayerListener {
    /// The phone page's address for each network address, or the loopback address when there is
    /// none (the page then opens on this machine only).
    pub fn links(&self) -> Vec<String> {
        if let Some(origin) = &self.public_origin {
            return vec![format!("{origin}{}", df_playground::path::PLAY)];
        }
        if let Some(origin) = self.public_origins.first() {
            return vec![format!("{origin}{}", df_playground::path::PLAY)];
        }
        if self.addresses.is_empty() {
            return vec![phone_page_link(IpAddr::V4(Ipv4Addr::LOCALHOST), self.port)];
        }
        self.addresses
            .iter()
            .map(|address| phone_page_link(*address, self.port))
            .collect()
    }

    /// This listener as the table at `public_origin` (`https://<session>.<table_domain>`): it
    /// answers only requests whose `Host` is that origin's, and every link it announces and the
    /// host writes (the join link and its QR code) is built from the origin, with no path prefix.
    #[must_use]
    pub fn with_public_origin(mut self, public_origin: &str) -> Self {
        self.public_origin = Some(public_origin.to_owned());
        self
    }

    /// Configures public reverse-proxy origins for a standalone multi-session player listener
    /// (first entry is the canonical public origin for announced links).
    #[must_use]
    pub fn with_public_origins(mut self, public_origins: Vec<String>) -> Self {
        self.public_origins = public_origins
            .into_iter()
            .map(|origin| origin.trim().trim_end_matches('/').to_owned())
            .filter(|origin| !origin.is_empty())
            .collect();
        self
    }

    /// The port this listener is bound to (the one asked for, or the free one chosen for port
    /// zero).
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Who this listener answers.
    pub fn audience(&self) -> Audience {
        if let Some(origin) = &self.public_origin {
            return Audience::table(origin);
        }
        if !self.public_origins.is_empty() {
            return Audience::public_players(
                self.addresses.clone(),
                self.port,
                &self.public_origins,
            );
        }
        Audience::Players {
            addresses: self.addresses.clone(),
            port: self.port,
        }
    }

    /// The audit lines that say where the phone page is.
    fn listening_lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = self
            .links()
            .into_iter()
            .map(|link| format!("HOST player_listener url={link} port={}", self.port))
            .collect();
        if let (Some(kind), Some(line)) = (self.missing_address, lines.first_mut()) {
            line.push_str(&format!(" lan=none reason={}", network_cause_key(kind)));
        }
        lines
    }
}

/// A closed word for a socket failure, for an audit line.
fn network_cause_key(kind: io::ErrorKind) -> &'static str {
    match kind {
        io::ErrorKind::NetworkUnreachable | io::ErrorKind::HostUnreachable => "network_unreachable",
        io::ErrorKind::AddrNotAvailable => "no_network_address",
        io::ErrorKind::PermissionDenied => "permission_denied",
        _ => "other",
    }
}

/// The phone page's address at `address` on `port`.
pub fn phone_page_link(address: IpAddr, port: u16) -> String {
    let host = match address {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{v6}]"),
    };
    format!("http://{host}:{port}{}", df_playground::path::PLAY)
}

/// The local address the network route leaves from: a UDP socket pointed at `ROUTE_PROBE` picks
/// it, and sends nothing. A loopback or unspecified answer is no network address.
async fn network_address() -> io::Result<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    socket.connect(ROUTE_PROBE).await?;
    let address = socket.local_addr()?.ip();
    if address.is_loopback() || address.is_unspecified() {
        return Err(io::Error::from(io::ErrorKind::AddrNotAvailable));
    }
    Ok(address)
}

/// Binds every network address on `port` (port zero picks a free port) and finds this machine's
/// network address. A machine with no network still listens, for loopback only.
pub async fn listen(port: u16) -> io::Result<PlayerListener> {
    listen_on(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port)).await
}

/// Binds `address` (a placed host's `--bind`, behind the edge). A specific address is the one the
/// listener answers to and announces; an unspecified one is `listen`'s: every network address,
/// announced as the one this machine reaches the network from.
pub async fn listen_on(address: SocketAddr) -> io::Result<PlayerListener> {
    let listener = TcpListener::bind(address).await?;
    let port = listener.local_addr()?.port();
    let (addresses, missing_address) = if address.ip().is_unspecified() {
        match network_address().await {
            Ok(address) => (vec![address], None),
            Err(error) => (Vec::new(), Some(error.kind())),
        }
    } else {
        (vec![address.ip()], None)
    };
    Ok(PlayerListener {
        listener,
        port,
        addresses,
        missing_address,
        public_origin: None,
        public_origins: Vec::new(),
    })
}

/// Serves the control listener's `routes` the way the player listener serves its own: at most
/// `MAXIMUM_CONTROL_CONNECTIONS` open, a deadline on the head of a request and on an unread
/// answer, every connection a task of this one, and the same two-step stop.
pub(crate) async fn serve_control(
    listener: TcpListener,
    routes: Router,
    stop: StopSignals,
) -> io::Result<()> {
    connections::serve(
        listener,
        routes,
        stop,
        MAXIMUM_CONTROL_CONNECTIONS,
        connections::Timeouts {
            header: PLAYER_HEADER_READ_TIMEOUT,
            write_stall: PLAYER_WRITE_STALL_TIMEOUT,
        },
        |_| {},
    )
    .await
}

/// The player listener's routes: the allow-list, behind its guard. Any other address answers 404.
pub fn router(state: Arc<AppState>, audience: Audience) -> Router {
    routes(state, audience, Arc::default())
}

/// Live Lua-composed UI patch route served on both player and dev listeners.
pub(crate) const PLAY_UI_LUA_PATH: &str = "/play/ui/lua";

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub(crate) struct PlayUiQuery {
    pub(crate) surface: Option<String>,
    pub(crate) screen: Option<String>,
}

fn parse_ui_surface(raw: Option<&str>) -> df_roleplay_script::UiSurface {
    match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("tv") => df_roleplay_script::UiSurface::Tv,
        Some("phone") => df_roleplay_script::UiSurface::Phone,
        _ => df_roleplay_script::UiSurface::Both,
    }
}

/// Composes the live Lua UI patch document (plus any runtime CRUD overlay) for the requested
/// surface (`?surface=tv|phone|both&screen=...`), hydrating live `StorySpineState::world_clock`
/// and active location lighting context so `ui.lua` receives real world state.
pub(crate) async fn play_ui_lua(
    axum::extract::State(state): axum::extract::State<Arc<AppState>>,
    query: Result<axum::extract::Query<PlayUiQuery>, axum::extract::rejection::QueryRejection>,
) -> axum::Json<df_roleplay_script::UiPatchDocument> {
    let query = query.map(|q| q.0).unwrap_or_default();
    let spine = state.narrative().spine_snapshot();
    let clock = &spine.world_clock;
    let location_id = state
        .narrative()
        .atlas_snapshot()
        .and_then(|atlas| atlas.current_node().map(|node| node.id.clone()));
    let period_key = clock.period.key().to_owned();
    let is_indoor_fixed = location_id.as_deref().is_some_and(|loc_id| {
        spine
            .location_plan(loc_id)
            .is_some_and(|plan| plan.lighting_mode.key() == "indoor_fixed")
    });
    let lighting_band = if is_indoor_fixed {
        "indoor_fixed".to_owned()
    } else {
        period_key.clone()
    };
    let weather = {
        let trimmed = clock.weather.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    };
    let clock_active = !matches!(
        state.narrative().world_clock_phase(),
        crate::narrative::WorldClockPhase::Idle
    );
    let input = df_roleplay_script::UiContextInput {
        surface: parse_ui_surface(query.surface.as_deref()),
        screen: query.screen.unwrap_or_default(),
        location_id,
        clock_day: clock_active.then_some(clock.day.max(1)),
        clock_hour: clock_active.then_some(clock.hour % 24),
        clock_minute: clock_active.then_some(clock.minute % 60),
        clock_period: Some(period_key),
        lighting_band: Some(lighting_band),
        weather,
        ..df_roleplay_script::UiContextInput::default()
    };
    let doc = state
        .narrative()
        .lua_runtime()
        .compose_ui(Some(state.as_ref()), &input);
    axum::Json(doc)
}

/// Builds the per-table player routes for a single `AppState` (used both at the root and inside
/// each isolated `/s/<session_id>/...` session router).
pub(crate) fn session_routes(state: Arc<AppState>, traffic: Arc<PlayerTraffic>) -> Router {
    let reads = Router::new()
        // A phone is sent the frame as a phone draws it, never the shared screen's whole frame.
        .route(
            route::PLAYGROUND_FRAME,
            get(crate::server::player_frame_json),
        )
        // The TV display reads the shared screen's frame stream (display token or host seat).
        .route(
            df_playground::path::DISPLAY_FRAME,
            get(crate::server::player_display_frame_json),
        )
        // Exchanges a verified TV display token header for a session-scoped HttpOnly cookie so
        // browser WebSocket gRPC upgrades carry display authorization without query secrets.
        .route(
            df_playground::path::TV_AUTH,
            post(crate::server::player_display_auth),
        )
        // A phone is served only the media its answers gave it signed links to.
        .route(
            route::PLAYGROUND_MEDIA_FILE,
            get(crate::media_links::signed_media_file),
        )
        // Live Lua-composed UI patch document (plus runtime CRUD overlay) for TV/Phone clients.
        .route(PLAY_UI_LUA_PATH, get(play_ui_lua))
        .with_state(Arc::clone(&state));
    let grpc = Router::new()
        .route(crate::grpc::GRPC_PATH, get(crate::grpc::ws_upgrade))
        .with_state(Arc::clone(&state));
    crate::playground::player_router(Arc::clone(&state))
        .merge(crate::seat::routes::player_router(Arc::clone(&state)))
        .merge(crate::seat_pages::player_router(Arc::clone(&state)))
        .merge(crate::look::routes::player_router(Arc::clone(&state)))
        .merge(reads)
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            crate::media_links::sign_answers,
        ))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&traffic),
            traffic::conditional_answers,
        ))
        .merge(grpc)
        .merge(crate::battle_proxy::router(Arc::clone(&state)))
        // A phone's own change (a line, a note, a lobby action) wakes the pages waiting for a
        // frame, as a change sent to the dev API does.
        .layer(middleware::from_fn_with_state(
            state,
            crate::server::announce_changes,
        ))
        .layer(DefaultBodyLimit::max(MAXIMUM_PLAYER_REQUEST_BYTES))
}

/// The player listener's routes, counting what they send in `traffic`: a JSON answer a phone
/// already has is a bodiless 304 (`traffic`).
pub(crate) fn routes(
    state: Arc<AppState>,
    audience: Audience,
    traffic: Arc<PlayerTraffic>,
) -> Router {
    if matches!(
        audience,
        Audience::Table { https: true, .. } | Audience::PublicPlayers { https: true, .. }
    ) {
        state.set_audience_https(true);
    }
    if matches!(audience, Audience::Table { .. }) {
        state.spend().set_enforced(true);
    }
    let guard = ListenerGuard::new(Arc::clone(&state), audience);
    let registry = crate::sessions::SessionRegistry::new(
        Arc::clone(&state),
        Arc::clone(&traffic),
        crate::sessions::max_sessions_from_env(),
    );
    let registry_for_traffic = registry.clone();
    let scoped = Router::new()
        .route(
            "/s/{session_id}/{*tail}",
            any(crate::sessions::dispatch_session),
        )
        .with_state(registry);
    session_routes(Arc::clone(&state), Arc::clone(&traffic))
        .merge(scoped)
        .layer(DefaultBodyLimit::max(
            crate::speech::limits::MAXIMUM_ADMITTED_AUDIO_BYTES,
        ))
        .layer(middleware::from_fn_with_state(
            (
                Arc::clone(&state),
                registry_for_traffic,
                Arc::clone(&traffic),
            ),
            traffic::bounded_requests_for_session,
        ))
        // A route layer: an address no player route has answers 404, whatever its method and
        // headers, so a developer address is never told apart by the guard's refusal.
        .route_layer(middleware::from_fn_with_state(guard, guard_requests))
        // Health and readiness probes stay reachable by load balancers and container orchestrators
        // without browser Origin/Sec-Fetch headers.
        .route(
            "/healthz",
            get(|| async { axum::Json(serde_json::json!({ "status": "ok" })) }),
        )
        .route("/readyz", get(player_readyz).with_state(Arc::clone(&state)))
        .layer(middleware::from_fn_with_state(state, security_headers))
}

/// Default gameplay Content-Security-Policy for HTTPS and non-loopback public origins: forbids
/// cleartext `ws:` WebSocket upgrades.
pub(crate) const GAMEPLAY_CSP: &str = "default-src 'self'; \
    script-src 'self' 'wasm-unsafe-eval'; \
    style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; \
    font-src 'self' https://fonts.gstatic.com data:; \
    img-src 'self' data: blob:; \
    media-src 'self' data: blob:; \
    connect-src 'self' wss:; \
    frame-src 'self'; \
    frame-ancestors 'self'; \
    object-src 'none'; \
    base-uri 'self'";

/// Loopback HTTP development gameplay CSP allowing local cleartext `ws:` alongside `wss:`.
pub(crate) const GAMEPLAY_CSP_LOCAL_HTTP: &str = "default-src 'self'; \
    script-src 'self' 'wasm-unsafe-eval'; \
    style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; \
    font-src 'self' https://fonts.gstatic.com data:; \
    img-src 'self' data: blob:; \
    media-src 'self' data: blob:; \
    connect-src 'self' ws: wss:; \
    frame-src 'self'; \
    frame-ancestors 'self'; \
    object-src 'none'; \
    base-uri 'self'";

fn is_loopback_host_header(host: &str) -> bool {
    let trimmed = host.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || matches!(ch, '/' | '?' | '#' | '@'))
    {
        return false;
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((addr, after)) = rest.split_once(']') else {
            return false;
        };
        if addr != "::1" {
            return false;
        }
        return after.is_empty()
            || after
                .strip_prefix(':')
                .is_some_and(|p| p.parse::<u16>().is_ok_and(|port| port > 0));
    }
    let (name, port_opt) = match trimmed.rsplit_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (trimmed, None),
    };
    if !(name.eq_ignore_ascii_case("localhost") || name == "127.0.0.1") {
        return false;
    }
    port_opt.is_none_or(|p| p.parse::<u16>().is_ok_and(|port| port > 0))
}

/// Selects the gameplay CSP for a request: forbids cleartext `ws:` whenever served over HTTPS
/// (`audience_is_https` or rightmost `X-Forwarded-Proto: https`) or on any non-loopback / missing
/// `Host` header, permitting `ws:` only for loopback HTTP development.
pub(crate) fn gameplay_csp_for_request(
    headers: &axum::http::HeaderMap,
    audience_is_https: bool,
) -> &'static str {
    if audience_is_https {
        return GAMEPLAY_CSP;
    }
    let forwarded_https = match crate::guard::rightmost_forwarded_proto_https(headers) {
        Ok(Some(true)) | Err(()) => true,
        Ok(Some(false) | None) => false,
    };
    if forwarded_https {
        return GAMEPLAY_CSP;
    }
    let mut host_values = headers.get_all(axum::http::header::HOST).iter();
    let Some(first_host) = host_values.next() else {
        return GAMEPLAY_CSP;
    };
    if host_values.next().is_some() {
        return GAMEPLAY_CSP;
    }
    let is_loopback = first_host.to_str().is_ok_and(is_loopback_host_header);
    if is_loopback {
        GAMEPLAY_CSP_LOCAL_HTTP
    } else {
        GAMEPLAY_CSP
    }
}

/// Strips any cleartext `ws:` or `ws://...` source tokens from a Content-Security-Policy string
/// while preserving battle-specific directives (such as inline script SHA-256 hashes).
fn strip_cleartext_ws_from_csp(raw: &str) -> Option<axum::http::HeaderValue> {
    let mut directives = Vec::new();
    let mut saw_connect_src = false;
    for directive in raw.split(';') {
        let trimmed = directive.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut tokens = trimmed.split_whitespace();
        let Some(name) = tokens.next() else {
            continue;
        };
        if name.eq_ignore_ascii_case("connect-src") {
            saw_connect_src = true;
            let kept: Vec<&str> = tokens
                .filter(|token| {
                    let lower = token.to_ascii_lowercase();
                    lower != "ws:" && !lower.starts_with("ws://")
                })
                .collect();
            if kept.is_empty() {
                directives.push("connect-src 'self' wss:".to_owned());
            } else {
                directives.push(format!("connect-src {}", kept.join(" ")));
            }
        } else {
            let kept: Vec<&str> = tokens
                .filter(|token| {
                    let lower = token.to_ascii_lowercase();
                    lower != "ws:" && !lower.starts_with("ws://")
                })
                .collect();
            if kept.is_empty() {
                directives.push(name.to_owned());
            } else {
                directives.push(format!("{name} {}", kept.join(" ")));
            }
        }
    }
    if !saw_connect_src {
        return None;
    }
    axum::http::HeaderValue::from_str(&directives.join("; ")).ok()
}

/// Enforces `csp` on `headers`: whenever `csp` forbids cleartext `ws:` (`csp == GAMEPLAY_CSP`),
/// overwrites any upstream `Content-Security-Policy` header (such as a proxied `df-battle-host`
/// response) so cleartext `ws:` can never leak onto HTTPS or public responses.
pub(crate) fn enforce_response_csp(headers: &mut axum::http::HeaderMap, csp: &'static str) {
    if csp == GAMEPLAY_CSP {
        let mut existing = headers
            .get_all(axum::http::header::CONTENT_SECURITY_POLICY)
            .iter();
        let replacement = match (existing.next(), existing.next()) {
            (Some(single), None) => single
                .to_str()
                .ok()
                .and_then(strip_cleartext_ws_from_csp)
                .unwrap_or_else(|| axum::http::HeaderValue::from_static(csp)),
            _ => axum::http::HeaderValue::from_static(csp),
        };
        headers.insert(axum::http::header::CONTENT_SECURITY_POLICY, replacement);
    } else {
        headers
            .entry(axum::http::header::CONTENT_SECURITY_POLICY)
            .or_insert(axum::http::HeaderValue::from_static(csp));
    }
}

async fn security_headers(
    axum::extract::State(state): axum::extract::State<Arc<AppState>>,
    request: axum::extract::Request,
    next: middleware::Next,
) -> axum::response::Response {
    let csp = gameplay_csp_for_request(request.headers(), state.audience_is_https());
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers
        .entry(axum::http::header::X_CONTENT_TYPE_OPTIONS)
        .or_insert(axum::http::HeaderValue::from_static("nosniff"));
    headers
        .entry(axum::http::header::REFERRER_POLICY)
        .or_insert(axum::http::HeaderValue::from_static("no-referrer"));
    headers
        .entry(axum::http::header::X_FRAME_OPTIONS)
        .or_insert(axum::http::HeaderValue::from_static("SAMEORIGIN"));
    enforce_response_csp(headers, csp);
    response
}

async fn player_readyz(
    axum::extract::State(state): axum::extract::State<Arc<AppState>>,
) -> (axum::http::StatusCode, axum::Json<serde_json::Value>) {
    let seats_ok = state.seats().open().await.is_ok();
    if seats_ok {
        (
            axum::http::StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ready",
                "playground_revision": state.playground().revision(),
            })),
        )
    } else {
        (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(serde_json::json!({
                "status": "not_ready",
            })),
        )
    }
}

#[cfg(feature = "dev-surfaces")]
/// The routes of the player listener the loopback dev listener serves: the phone link page, the
/// phone's seat and live-page routes (so the live phone the playground shows beside the shared
/// screen joins and plays) and the seat dev routes.
pub(crate) fn dev_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route(path::PHONE_LINK, get(phone_link::page))
        .with_state(Arc::clone(&state))
        .merge(crate::seat::routes::player_router(Arc::clone(&state)))
        .merge(crate::seat_pages::player_router(Arc::clone(&state)))
        .merge(crate::seat::routes::dev_router(state))
}

/// The player listener's tasks while it serves: abort both to stop it.
#[derive(Debug)]
pub struct PlayerTasks {
    /// The accept loop and every connection task it owns: it ends only when no connection is
    /// left, so its end confirms the teardown. It ends with the listener's failure when accepting
    /// failed (its open connections are then cut at once).
    pub serving: tokio::task::JoinHandle<std::io::Result<()>>,
    /// The watch over the open pages and the traffic window; it never ends by itself.
    pub watch: tokio::task::JoinHandle<()>,
}

/// Records where the phone page is, remembers its links for the dev routes and starts serving and
/// watching. When `stop.graceful` is set the listener stops accepting and finishes the requests in
/// flight; when `stop.cut` is set every open connection ends (the caller bounds the wait). Each
/// connection's address reaches the routes, so a phone's report says where it came from. A
/// listener that fails while serving writes `HOST player_listener_stopped cause=`.
pub fn start(listener: PlayerListener, state: &Arc<AppState>, stop: StopSignals) -> PlayerTasks {
    for line in listener.listening_lines() {
        state.record_line(line);
    }
    state.set_player_links(listener.links());
    state.echo_new_lines();
    let traffic = Arc::new(PlayerTraffic::default());
    let routes = routes(Arc::clone(state), listener.audience(), Arc::clone(&traffic));
    let serving_state = Arc::clone(state);
    let serving = tokio::spawn(async move {
        let served = connections::serve(
            listener.listener,
            routes,
            stop,
            MAXIMUM_PLAYER_CONNECTIONS,
            connections::Timeouts {
                header: PLAYER_HEADER_READ_TIMEOUT,
                write_stall: PLAYER_WRITE_STALL_TIMEOUT,
            },
            |_| {},
        );
        let served = served.await;
        if let Err(error) = &served {
            serving_state.record_line_and_echo(format!(
                "HOST player_listener_stopped cause={}",
                network_cause_key(error.kind())
            ));
        }
        served
    });
    let watch = spawn_client_watch(Arc::clone(state), traffic);
    PlayerTasks { serving, watch }
}

/// Looks at the open pages every `CLIENT_WATCH_INTERVAL`, so a phone gone quiet and a page gone
/// are written while nothing else asks, and writes what the listener sent (`traffic`) every
/// `PLAYER_TRAFFIC_WINDOW`. It reads tokio's clock for the interval and the window only; the pages'
/// silence is measured on the playground's clock. Abort the handle to stop it.
fn spawn_client_watch(
    state: Arc<AppState>,
    traffic: Arc<PlayerTraffic>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(CLIENT_WATCH_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut window_start = tokio::time::Instant::now();
        loop {
            interval.tick().await;
            crate::playground::sweep_clients(&state);
            let window = window_start.elapsed();
            if window >= PLAYER_TRAFFIC_WINDOW {
                window_start = tokio::time::Instant::now();
                if let Some(line) = traffic.take().line(window.as_secs()) {
                    state.record_line(line);
                }
            }
            state.echo_new_lines();
        }
    })
}

#[cfg(test)]
mod csp_tests {
    use axum::http::{HeaderMap, HeaderValue, header};

    use super::{GAMEPLAY_CSP, GAMEPLAY_CSP_LOCAL_HTTP, gameplay_csp_for_request};

    fn connect_src(csp: &str) -> &str {
        csp.split(';')
            .map(str::trim)
            .find(|directive| directive.starts_with("connect-src "))
            .expect("CSP must declare connect-src")
    }

    #[test]
    fn gameplay_csp_forbids_cleartext_ws_for_https_and_public_hosts_and_allows_loopback_http() {
        // Default GAMEPLAY_CSP forbids cleartext `ws:` and permits only `'self' wss:`.
        assert_eq!(connect_src(GAMEPLAY_CSP), "connect-src 'self' wss:");
        assert_eq!(
            connect_src(GAMEPLAY_CSP_LOCAL_HTTP),
            "connect-src 'self' ws: wss:"
        );

        // Missing Host fails closed to HTTPS/public CSP (no `ws:`).
        assert_eq!(
            gameplay_csp_for_request(&HeaderMap::new(), false),
            GAMEPLAY_CSP
        );

        // Loopback HTTP dev allows `ws:` alongside `wss:`.
        for host in [
            "127.0.0.1:7891",
            "localhost:7891",
            "[::1]:7891",
            "localhost",
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, HeaderValue::from_static(host));
            assert_eq!(
                gameplay_csp_for_request(&headers, false),
                GAMEPLAY_CSP_LOCAL_HTTP,
                "loopback HTTP host {host} should allow local ws:"
            );
            // Same loopback host over HTTPS audience MUST forbid cleartext `ws:`.
            assert_eq!(
                gameplay_csp_for_request(&headers, true),
                GAMEPLAY_CSP,
                "HTTPS audience on {host} must forbid ws:"
            );
        }

        // Non-loopback public host forbids cleartext `ws:`.
        for host in ["play.dungeonflux.com", "192.0.2.10:8080"] {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, HeaderValue::from_static(host));
            assert_eq!(
                gameplay_csp_for_request(&headers, false),
                GAMEPLAY_CSP,
                "public host {host} must forbid ws:"
            );
        }

        // Rightmost X-Forwarded-Proto: https forbids `ws:` even on loopback Host.
        let mut proxied = HeaderMap::new();
        proxied.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7891"));
        proxied.insert("x-forwarded-proto", HeaderValue::from_static("http, https"));
        assert_eq!(gameplay_csp_for_request(&proxied, false), GAMEPLAY_CSP);
    }

    #[test]
    fn enforce_response_csp_strips_cleartext_ws_from_proxied_battle_csp_on_https_and_public() {
        let mut resp_headers = HeaderMap::new();
        resp_headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'self'; script-src 'self' 'wasm-unsafe-eval' 'sha256-abc='; \
                 connect-src 'self' ws: wss:; object-src 'none'",
            ),
        );
        super::enforce_response_csp(&mut resp_headers, GAMEPLAY_CSP);
        let enforced = resp_headers
            .get(header::CONTENT_SECURITY_POLICY)
            .and_then(|v| v.to_str().ok())
            .expect("CSP present");
        assert!(
            !enforced.contains("ws:"),
            "proxied battle CSP on HTTPS/public must not contain cleartext ws:: {enforced}"
        );
        assert!(
            enforced.contains("connect-src 'self' wss:"),
            "wss: must remain permitted: {enforced}"
        );
        assert!(
            enforced.contains("'sha256-abc='"),
            "battle script hash should be preserved: {enforced}"
        );

        // Duplicate upstream CSP headers fail closed by overwriting with GAMEPLAY_CSP.
        let mut dup = HeaderMap::new();
        dup.append(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'self'; connect-src 'self' ws: wss:"),
        );
        dup.append(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'self'; connect-src 'self' ws:"),
        );
        super::enforce_response_csp(&mut dup, GAMEPLAY_CSP);
        let values: Vec<_> = dup
            .get_all(header::CONTENT_SECURITY_POLICY)
            .iter()
            .collect();
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].to_str().unwrap(), GAMEPLAY_CSP);
    }
}
