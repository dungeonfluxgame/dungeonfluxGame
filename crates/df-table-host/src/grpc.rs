//! gRPC-over-WebSocket streaming for live tabletop frames (`PlaygroundService.WatchFrame`) and
//! phone seat views (`PlaygroundService.WatchSeat`) served over `df-rpc-bridge`.

use std::future::Future;
use std::net::SocketAddr;
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use axum::Extension;
use axum::extract::{ConnectInfo, State, WebSocketUpgrade};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use futures::Stream;
use tokio::sync::OwnedSemaphorePermit;
use tonic::{Request, Response as RpcResponse, Status};

use df_playground::path::SEAT_KEY_HEADER;
use df_protocol::playground::playground_service_server::{
    PlaygroundService, PlaygroundServiceServer,
};
use df_protocol::playground::{
    FrameSnapshotEvent, SeatSnapshotEvent, WatchFrameRequest, WatchSeatRequest,
};
use df_rpc_bridge::{
    CONCURRENT_STREAMS, ConnectionMetrics, FRAME_BYTES, MESSAGE_BYTES, NativeIncoming,
    RECEIVE_BYTES,
};

use crate::state::{
    AppState, DISPLAY_TOKEN_COOKIE, DISPLAY_TOKEN_HEADER, FrameAudience, PrincipalTunnelGuard,
    SEAT_KEY_ALT_HEADER, SEAT_KEY_COOKIE, cookie_value,
};

/// WebSocket upgrade route carrying native HTTP/2 gRPC frames for `PlaygroundService`.
pub const GRPC_PATH: &str = "/playground/grpc";

/// Maximum gRPC message size for tabletop frame / seat snapshots (4 MiB).
pub const PLAYGROUND_RPC_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

/// Maximum concurrent live `/playground/grpc` WebSocket tunnels per host.
pub const MAX_PLAYGROUND_GRPC_TUNNELS: usize = 64;

/// Maximum concurrent unauthenticated `/playground/grpc` tunnels out of
/// [`MAX_PLAYGROUND_GRPC_TUNNELS`], reserving the remaining 48 slots for seated players and TV
/// displays so unauthenticated callers can never starve active sessions.
pub const MAX_UNAUTHENTICATED_GRPC_TUNNELS: usize = 16;

/// Maximum concurrent live `/playground/grpc` tunnels per peer IP or authenticated principal.
/// Each seated phone tab opens two concurrent tunnels (`WatchFrame` and `WatchSeat`), so a cap of
/// 12 accommodates multiple tabs, rapid mobile reconnects while prior sockets await idle eviction,
/// and players sharing a home Wi-Fi IP without triggering spurious 429s.
pub const MAX_GRPC_TUNNELS_PER_PRINCIPAL: usize = 12;

/// Hard maximum lifetime for one `/playground/grpc` WebSocket tunnel (2 hours).
const GRPC_WS_MAX_LIFETIME: Duration = Duration::from_secs(2 * 60 * 60);

/// Maximum idle period with zero traffic before closing a `/playground/grpc` tunnel (10 minutes).
const GRPC_WS_IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Interval between idle traffic checks for live `/playground/grpc` tunnels.
const GRPC_WS_IDLE_POLL: Duration = Duration::from_secs(30);

type FrameStream = Pin<Box<dyn Stream<Item = Result<FrameSnapshotEvent, Status>> + Send>>;
type SeatStream = Pin<Box<dyn Stream<Item = Result<SeatSnapshotEvent, Status>> + Send>>;

#[derive(Clone, Debug)]
enum UpgradeSharedAuth {
    /// Loopback developer listener: always authorized for `FrameAudience::Shared`.
    Always,
    /// Player listener: captured credential headers/cookies re-verified on every `WatchFrame`
    /// start and before pushing every subsequent shared frame (never permanently latched).
    Credentials(Arc<HeaderMap>),
}

/// Tonic `PlaygroundService` backed by a `Weak<AppState>` so the gRPC server task shuts down
/// cleanly when the host and its Axum router are dropped.
#[derive(Clone)]
pub struct PlaygroundGrpcService {
    state: Weak<AppState>,
    upgrade_auth: UpgradeSharedAuth,
}

impl PlaygroundGrpcService {
    /// Creates a fail-closed service for the player listener: `WatchFrame(audience="shared")`
    /// requires explicit display-token or host-seat authorization in per-RPC metadata.
    pub fn new(state: Weak<AppState>) -> Self {
        Self {
            state,
            upgrade_auth: UpgradeSharedAuth::Credentials(Arc::new(HeaderMap::new())),
        }
    }

    /// Creates a service whose connection is always authorized for `FrameAudience::Shared`
    /// (loopback dev listener).
    pub fn new_shared_authorized(state: Weak<AppState>) -> Self {
        Self {
            state,
            upgrade_auth: UpgradeSharedAuth::Always,
        }
    }

    /// Creates a per-connection service for the player listener that captures only the upgrade
    /// credential headers/cookies and re-verifies them against live host state on every RPC and
    /// every pushed shared frame.
    pub(crate) fn with_upgrade_headers(state: Weak<AppState>, headers: &HeaderMap) -> Self {
        Self {
            state,
            upgrade_auth: UpgradeSharedAuth::Credentials(Arc::new(extract_upgrade_credentials(
                headers,
            ))),
        }
    }

    fn upgrade(&self) -> Result<Arc<AppState>, Status> {
        self.state
            .upgrade()
            .ok_or_else(|| Status::unavailable("table host stopped"))
    }
}

fn extract_upgrade_credentials(headers: &HeaderMap) -> HeaderMap {
    let mut creds = HeaderMap::new();
    for name in [
        DISPLAY_TOKEN_HEADER,
        df_playground::path::DISPLAY_HEADER,
        SEAT_KEY_HEADER,
        SEAT_KEY_ALT_HEADER,
    ] {
        if let Some(value) = headers.get(name)
            && let Ok(header_name) = HeaderName::from_bytes(name.as_bytes())
        {
            creds.insert(header_name, value.clone());
        }
    }
    if !creds.contains_key(DISPLAY_TOKEN_HEADER)
        && let Some(token) = cookie_value(headers, DISPLAY_TOKEN_COOKIE)
        && let Ok(value) = HeaderValue::from_str(token)
    {
        creds.insert(HeaderName::from_static(DISPLAY_TOKEN_HEADER), value);
    }
    if !creds.contains_key(SEAT_KEY_HEADER)
        && let Some(seat_key) = cookie_value(headers, SEAT_KEY_COOKIE)
        && let Ok(value) = HeaderValue::from_str(seat_key)
    {
        creds.insert(HeaderName::from_static(SEAT_KEY_HEADER), value);
    }
    creds
}

fn metadata_to_credential_headers(metadata: &tonic::metadata::MetadataMap) -> HeaderMap {
    let mut creds = HeaderMap::new();
    for name in [
        DISPLAY_TOKEN_HEADER,
        df_playground::path::DISPLAY_HEADER,
        SEAT_KEY_HEADER,
        SEAT_KEY_ALT_HEADER,
    ] {
        if let Some(value) = metadata.get(name).and_then(|v| v.to_str().ok())
            && let (Ok(header_name), Ok(header_value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(value),
            )
        {
            creds.insert(header_name, header_value);
        }
    }
    creds
}

async fn is_shared_authorized_now(
    state: &AppState,
    upgrade_auth: &UpgradeSharedAuth,
    metadata_creds: &HeaderMap,
) -> bool {
    match upgrade_auth {
        UpgradeSharedAuth::Always => true,
        UpgradeSharedAuth::Credentials(creds) => {
            state.is_shared_display_authorized(creds).await
                || state.is_shared_display_authorized(metadata_creds).await
        }
    }
}

fn sanitize_log_detail(raw: &str) -> String {
    const MAX_LEN: usize = 120;
    let collapsed: String = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('"', "'");
    if collapsed.len() <= MAX_LEN {
        collapsed
    } else {
        let mut end = MAX_LEN;
        while !collapsed.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", &collapsed[..end])
    }
}

struct StreamLogGuard {
    state: Weak<AppState>,
    event: &'static str,
    scope: String,
    started: Instant,
    sent: u64,
    end_reason: Option<(&'static str, Option<String>)>,
}

impl StreamLogGuard {
    fn new(state: Weak<AppState>, event: &'static str, scope: String) -> Self {
        Self {
            state,
            event,
            scope,
            started: Instant::now(),
            sent: 0,
            end_reason: None,
        }
    }

    fn note_sent(&mut self) {
        self.sent = self.sent.saturating_add(1);
    }

    fn set_reason(&mut self, reason: &'static str, detail: Option<String>) {
        if self.end_reason.is_none() {
            self.end_reason = Some((reason, detail));
        }
    }
}

impl Drop for StreamLogGuard {
    fn drop(&mut self) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        let (reason, detail) = self.end_reason.take().unwrap_or(("client_closed", None));
        let duration_ms = self.started.elapsed().as_millis();
        let line = match detail {
            Some(detail) => format!(
                "GRPC {} {} reason={} sent={} duration_ms={} detail=\"{}\"",
                self.event,
                self.scope,
                reason,
                self.sent,
                duration_ms,
                sanitize_log_detail(&detail),
            ),
            None => format!(
                "GRPC {} {} reason={} sent={} duration_ms={}",
                self.event, self.scope, reason, self.sent, duration_ms,
            ),
        };
        state.record_line_and_echo(line);
    }
}

fn audience_label(audience: FrameAudience) -> &'static str {
    match audience {
        FrameAudience::Player => "player",
        FrameAudience::Shared => "shared",
    }
}

fn parse_audience(raw: &str) -> Result<FrameAudience, Status> {
    match raw {
        "player" => Ok(FrameAudience::Player),
        "shared" => Ok(FrameAudience::Shared),
        _ => Err(Status::invalid_argument(
            "audience must be 'player' or 'shared'",
        )),
    }
}

async fn build_frame_bytes(
    state: &Arc<AppState>,
    audience: FrameAudience,
) -> Result<(u64, Vec<u8>), Status> {
    let built = state
        .frame_for(audience)
        .await
        .map_err(|error| Status::internal(error.to_string()))?;
    let chunks = built.chunks();
    let total: usize = chunks.iter().map(axum::body::Bytes::len).sum();
    let mut out = Vec::with_capacity(total);
    for chunk in chunks {
        out.extend_from_slice(&chunk);
    }
    if let Some(links) =
        crate::media_links::sign_json_media_links(state, &out, audience == FrameAudience::Shared)
            .await
    {
        crate::media_links::inject_media_links_field(&mut out, &links);
    }
    Ok((built.count(), out))
}

async fn build_seat_bytes(state: &Arc<AppState>, seat_key: &str) -> Result<Vec<u8>, Status> {
    let mut headers = HeaderMap::new();
    let name = HeaderName::from_bytes(SEAT_KEY_HEADER.as_bytes())
        .map_err(|error| Status::internal(error.to_string()))?;
    let value = HeaderValue::from_str(seat_key)
        .map_err(|_| Status::invalid_argument("invalid seat key header"))?;
    headers.insert(name, value);
    let view = crate::seat::routes::build_seat_view(state, &headers)
        .await
        .map_err(|error| Status::failed_precondition(error.to_string()))?;
    let mut out = serde_json::to_vec(&view).map_err(|error| Status::internal(error.to_string()))?;
    if let Some(links) = crate::media_links::sign_json_media_links(state, &out, false).await {
        crate::media_links::inject_media_links_field(&mut out, &links);
    }
    Ok(out)
}

#[tonic::async_trait]
impl PlaygroundService for PlaygroundGrpcService {
    type WatchFrameStream = FrameStream;
    type WatchSeatStream = SeatStream;

    async fn watch_frame(
        &self,
        request: Request<WatchFrameRequest>,
    ) -> Result<RpcResponse<Self::WatchFrameStream>, Status> {
        let state = self.upgrade()?;
        let (metadata, _extensions, body) = request.into_parts();
        let audience = match parse_audience(&body.audience) {
            Ok(audience) => audience,
            Err(status) => {
                state.record_line_and_echo(
                    "GRPC watch_frame_denied cause=invalid_audience".to_owned(),
                );
                return Err(status);
            }
        };
        let audience_key = audience_label(audience);
        let metadata_creds = Arc::new(metadata_to_credential_headers(&metadata));
        if audience == FrameAudience::Shared
            && !is_shared_authorized_now(&state, &self.upgrade_auth, &metadata_creds).await
        {
            state.record_line_and_echo(
                "GRPC watch_frame_denied audience=shared cause=unauthorized".to_owned(),
            );
            return Err(Status::permission_denied(
                "shared frame requires display token or host seat authorization",
            ));
        }
        let rx = state.watch_changes();
        let (initial_version, initial_bytes) = match build_frame_bytes(&state, audience).await {
            Ok(built) => built,
            Err(status) => {
                state.record_line_and_echo(format!(
                    "GRPC watch_frame_ended audience={audience_key} reason=initial_build_error sent=0 duration_ms=0 detail=\"{}\"",
                    sanitize_log_detail(status.message()),
                ));
                return Err(status);
            }
        };
        let initial = FrameSnapshotEvent {
            version: initial_version,
            frame_json: initial_bytes,
        };
        let weak_state = Arc::downgrade(&state);
        let guard = StreamLogGuard::new(
            Weak::clone(&weak_state),
            "watch_frame_ended",
            format!("audience={audience_key}"),
        );
        let upgrade_auth = self.upgrade_auth.clone();
        let stream = futures::stream::unfold(
            (
                Some(initial),
                rx,
                weak_state,
                audience,
                upgrade_auth,
                metadata_creds,
                false,
                guard,
            ),
            |ctx| async move {
                let (
                    pending,
                    mut rx,
                    weak_state,
                    audience,
                    upgrade_auth,
                    metadata_creds,
                    terminated,
                    mut guard,
                ) = ctx;
                if terminated {
                    return None;
                }
                if let Some(first) = pending {
                    guard.note_sent();
                    return Some((
                        Ok(first),
                        (
                            None,
                            rx,
                            weak_state,
                            audience,
                            upgrade_auth,
                            metadata_creds,
                            false,
                            guard,
                        ),
                    ));
                }
                if rx.changed().await.is_err() {
                    guard.set_reason("changes_closed", None);
                    return None;
                }
                let _ = *rx.borrow_and_update();
                let Some(state) = weak_state.upgrade() else {
                    guard.set_reason("host_stopped", None);
                    return None;
                };
                if audience == FrameAudience::Shared
                    && !is_shared_authorized_now(&state, &upgrade_auth, &metadata_creds).await
                {
                    guard.set_reason("auth_revoked", None);
                    return Some((
                        Err(Status::permission_denied(
                            "shared frame authorization revoked",
                        )),
                        (
                            None,
                            rx,
                            weak_state,
                            audience,
                            upgrade_auth,
                            metadata_creds,
                            true,
                            guard,
                        ),
                    ));
                }
                let item = match build_frame_bytes(&state, audience).await {
                    Ok((version, frame_json)) => {
                        guard.note_sent();
                        Ok(FrameSnapshotEvent {
                            version,
                            frame_json,
                        })
                    }
                    Err(status) => {
                        guard.set_reason("build_error", Some(status.message().to_owned()));
                        Err(status)
                    }
                };
                Some((
                    item,
                    (
                        None,
                        rx,
                        weak_state,
                        audience,
                        upgrade_auth,
                        metadata_creds,
                        false,
                        guard,
                    ),
                ))
            },
        );
        Ok(RpcResponse::new(Box::pin(stream)))
    }

    async fn watch_seat(
        &self,
        request: Request<WatchSeatRequest>,
    ) -> Result<RpcResponse<Self::WatchSeatStream>, Status> {
        let state = self.upgrade()?;
        let seat_key = request.into_inner().seat_key;
        if seat_key.trim().is_empty() {
            state.record_line_and_echo("GRPC watch_seat_denied cause=empty_seat_key".to_owned());
            return Err(Status::invalid_argument("seat_key must not be empty"));
        }
        let seat_label = {
            let mut headers = HeaderMap::new();
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(SEAT_KEY_HEADER.as_bytes()),
                HeaderValue::from_str(&seat_key),
            ) {
                headers.insert(name, value);
                state
                    .seat_of_headers(&headers)
                    .await
                    .map_or_else(|| "unknown".to_owned(), |seat| seat.to_string())
            } else {
                "invalid".to_owned()
            }
        };
        let rx = state.watch_changes();
        let initial_version = state.change_count();
        let initial_content_change = state.last_content_change();
        let initial_bytes = match build_seat_bytes(&state, &seat_key).await {
            Ok(bytes) => bytes,
            Err(status) => {
                state.record_line_and_echo(format!(
                    "GRPC watch_seat_denied seat={seat_label} cause=initial_build_error detail=\"{}\"",
                    sanitize_log_detail(status.message()),
                ));
                return Err(status);
            }
        };
        let initial = SeatSnapshotEvent {
            version: initial_version,
            seat_view_json: initial_bytes.clone(),
        };
        let weak_state = Arc::downgrade(&state);
        let guard = StreamLogGuard::new(
            Weak::clone(&weak_state),
            "watch_seat_ended",
            format!("seat={seat_label}"),
        );
        let stream = futures::stream::unfold(
            (
                Some(initial),
                rx,
                weak_state,
                seat_key,
                initial_bytes,
                initial_content_change,
                guard,
            ),
            |(pending, mut rx, weak_state, seat_key, last_bytes, mut last_change, mut guard)| async move {
                if let Some(first) = pending {
                    guard.note_sent();
                    return Some((
                        Ok(first),
                        (
                            None,
                            rx,
                            weak_state,
                            seat_key,
                            last_bytes,
                            last_change,
                            guard,
                        ),
                    ));
                }
                loop {
                    if rx.changed().await.is_err() {
                        guard.set_reason("changes_closed", None);
                        return None;
                    }
                    let version = *rx.borrow_and_update();
                    let Some(state) = weak_state.upgrade() else {
                        guard.set_reason("host_stopped", None);
                        return None;
                    };
                    let content_change = state.last_content_change();
                    // SeatView never reads the TV canvas; clock motion ticks advance only
                    // `changes` (`announce_motion`) and leave `last_content_change` untouched.
                    if content_change == last_change {
                        continue;
                    }
                    last_change = content_change;
                    match build_seat_bytes(&state, &seat_key).await {
                        Ok(seat_view_json) => {
                            if seat_view_json == last_bytes {
                                continue;
                            }
                            let next_last = seat_view_json.clone();
                            guard.note_sent();
                            return Some((
                                Ok(SeatSnapshotEvent {
                                    version,
                                    seat_view_json,
                                }),
                                (
                                    None,
                                    rx,
                                    weak_state,
                                    seat_key,
                                    next_last,
                                    last_change,
                                    guard,
                                ),
                            ));
                        }
                        Err(status) => {
                            guard.set_reason("build_error", Some(status.message().to_owned()));
                            return Some((
                                Err(status),
                                (
                                    None,
                                    rx,
                                    weak_state,
                                    seat_key,
                                    last_bytes,
                                    last_change,
                                    guard,
                                ),
                            ));
                        }
                    }
                }
            },
        );
        Ok(RpcResponse::new(Box::pin(stream)))
    }
}

/// Runs the Tonic `PlaygroundService` server over `df-rpc-bridge`'s `NativeIncoming` tunnel stream.
pub fn serve_grpc(
    incoming: NativeIncoming,
    service: PlaygroundGrpcService,
) -> impl Future<Output = Result<(), tonic::transport::Error>> {
    tonic::transport::Server::builder()
        .initial_stream_window_size(MESSAGE_BYTES as u32)
        .initial_connection_window_size(RECEIVE_BYTES as u32)
        .max_frame_size(FRAME_BYTES as u32)
        .http2_max_header_list_size(FRAME_BYTES as u32)
        .max_concurrent_streams(CONCURRENT_STREAMS)
        .add_service(
            PlaygroundServiceServer::new(service)
                .max_decoding_message_size(PLAYGROUND_RPC_MESSAGE_BYTES)
                .max_encoding_message_size(PLAYGROUND_RPC_MESSAGE_BYTES),
        )
        .serve_with_incoming(incoming)
}

/// Axum WebSocket upgrade handler for `GET /playground/grpc` on the player listener.
///
/// Enforces same-origin checks, per-principal/IP tunnel caps, unauthenticated tunnel pool
/// isolation (reserving capacity for seated players and TV displays), and live per-RPC /
/// per-frame re-verification of display/host credentials.
pub async fn ws_upgrade(
    State(state): State<Arc<AppState>>,
    connection: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let peer_ip = connection.map(|Extension(ConnectInfo(addr))| addr.ip());
    if !crate::battle_proxy::ws_origin_allowed_for(&headers, state.audience_is_https(), peer_ip) {
        let peer = peer_ip.map_or_else(|| "unknown".to_owned(), |ip| ip.to_string());
        state.record_line(format!(
            "GRPC ws_refused listener=player status=403 cause=cross_origin peer={peer}"
        ));
        return (
            StatusCode::FORBIDDEN,
            "cross-origin websocket upgrade refused",
        )
            .into_response();
    }
    let client_ip = crate::guard::client_ip_for_peer(peer_ip, &headers);
    let has_display = state.has_valid_display_token(&headers);
    let seat_opt = state.seat_of_headers(&headers).await;
    let is_authenticated = has_display || seat_opt.is_some();
    let principal_key = if let Some(seat) = seat_opt {
        format!("seat:{seat}")
    } else if has_display {
        let ip = client_ip
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "local".to_owned());
        format!("display:{ip}")
    } else {
        let ip = client_ip
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "unknown".to_owned());
        format!("ip:{ip}")
    };
    let Some(principal_guard) = state
        .grpc_principal_limiter()
        .try_acquire(principal_key.clone())
    else {
        state.record_line(format!(
            "GRPC ws_refused listener=player status=429 cause=principal_limit principal={principal_key} limit={MAX_GRPC_TUNNELS_PER_PRINCIPAL}"
        ));
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "too many active playground websocket streams for this client",
        )
            .into_response();
    };
    let unauth_permit = if is_authenticated {
        None
    } else {
        match Arc::clone(state.grpc_unauth_permits()).try_acquire_owned() {
            Ok(permit) => Some(permit),
            Err(_) => {
                state.record_line(format!(
                    "GRPC ws_refused listener=player status=503 cause=unauth_pool_full principal={principal_key}"
                ));
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "too many unauthenticated playground websocket streams",
                )
                    .into_response();
            }
        }
    };
    let Ok(live_permit) = Arc::clone(state.grpc_live_permits()).try_acquire_owned() else {
        state.record_line(format!(
            "GRPC ws_refused listener=player status=503 cause=live_pool_full principal={principal_key}"
        ));
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "too many active playground websocket streams",
        )
            .into_response();
    };
    let service = PlaygroundGrpcService::with_upgrade_headers(Arc::downgrade(&state), &headers);
    finish_ws_upgrade(
        state,
        "player",
        principal_key,
        is_authenticated,
        upgrade,
        service,
        live_permit,
        unauth_permit,
        Some(principal_guard),
    )
}

/// Axum WebSocket upgrade handler for `GET /playground/grpc` on the loopback developer listener.
#[cfg(feature = "dev-surfaces")]
pub async fn dev_ws_upgrade(
    State(state): State<Arc<AppState>>,
    connection: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let peer_ip = connection.map(|Extension(ConnectInfo(addr))| addr.ip());
    if !crate::battle_proxy::ws_origin_allowed_for(&headers, false, peer_ip) {
        let peer = peer_ip.map_or_else(|| "unknown".to_owned(), |ip| ip.to_string());
        state.record_line(format!(
            "GRPC ws_refused listener=dev status=403 cause=cross_origin peer={peer}"
        ));
        return (
            StatusCode::FORBIDDEN,
            "cross-origin websocket upgrade refused",
        )
            .into_response();
    }
    let Ok(live_permit) = Arc::clone(state.grpc_live_permits()).try_acquire_owned() else {
        state.record_line(
            "GRPC ws_refused listener=dev status=503 cause=live_pool_full principal=dev".to_owned(),
        );
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "too many active playground websocket streams",
        )
            .into_response();
    };
    let service = PlaygroundGrpcService::new_shared_authorized(Arc::downgrade(&state));
    finish_ws_upgrade(
        state,
        "dev",
        "dev".to_owned(),
        true,
        upgrade,
        service,
        live_permit,
        None,
        None,
    )
}

async fn watch_idle_metrics(metrics: Arc<ConnectionMetrics>, idle_timeout: Duration) {
    let mut last_bytes = (0_usize, 0_usize);
    let mut last_activity = Instant::now();
    let mut interval = tokio::time::interval(GRPC_WS_IDLE_POLL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval.tick().await;
    loop {
        interval.tick().await;
        if let Ok(snap) = metrics.snapshot() {
            let current = (snap.received_bytes, snap.sent_bytes);
            if current != last_bytes {
                last_bytes = current;
                last_activity = Instant::now();
            }
        }
        if last_activity.elapsed() >= idle_timeout {
            break;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_ws_upgrade(
    state: Arc<AppState>,
    listener: &'static str,
    principal: String,
    authenticated: bool,
    upgrade: WebSocketUpgrade,
    service: PlaygroundGrpcService,
    live_permit: OwnedSemaphorePermit,
    unauth_permit: Option<OwnedSemaphorePermit>,
    principal_guard: Option<PrincipalTunnelGuard>,
) -> Response {
    let Ok((admission, incoming)) = NativeIncoming::bounded(NonZeroUsize::MIN) else {
        state.record_line(format!(
            "GRPC ws_refused listener={listener} status=503 cause=admission_unavailable principal={principal}"
        ));
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "playground grpc server unavailable",
        )
            .into_response();
    };
    let permit = match admission.try_reserve() {
        Ok(permit) => permit,
        Err(error) => {
            state.record_line(format!(
                "GRPC ws_refused listener={listener} status=503 cause=admission_reserve principal={principal} detail=\"{}\"",
                sanitize_log_detail(&error.to_string()),
            ));
            return (StatusCode::SERVICE_UNAVAILABLE, error.to_string()).into_response();
        }
    };
    drop(admission);
    upgrade
        .read_buffer_size(FRAME_BYTES)
        .write_buffer_size(FRAME_BYTES)
        .max_write_buffer_size(MESSAGE_BYTES)
        .max_message_size(MESSAGE_BYTES)
        .max_frame_size(MESSAGE_BYTES)
        .on_upgrade(move |socket| async move {
            // Keep all concurrency permits held for the full lifetime of the WebSocket pump.
            let _live_permit = live_permit;
            let _unauth_permit = unauth_permit;
            let _principal_guard = principal_guard;
            let started = Instant::now();
            state.record_line_and_echo(format!(
                "GRPC ws_connected listener={listener} principal={principal} auth={authenticated}"
            ));
            let server_task = tokio::spawn(async move {
                let _ = serve_grpc(incoming, service).await;
            });
            let metrics = Arc::new(ConnectionMetrics::new(false));
            let (reason, detail) = tokio::select! {
                res = permit.accept_websocket_measured(socket, Arc::clone(&metrics)) => match res {
                    Ok(()) => ("eof", None),
                    Err(error) => {
                        let reason = match error.kind() {
                            std::io::ErrorKind::TimedOut => "keepalive_timeout",
                            std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset => {
                                "peer_reset"
                            }
                            std::io::ErrorKind::InvalidData => "protocol_error",
                            _ => "transport_error",
                        };
                        (reason, Some(sanitize_log_detail(&error.to_string())))
                    }
                },
                () = tokio::time::sleep(GRPC_WS_MAX_LIFETIME) => ("max_lifetime", None),
                () = watch_idle_metrics(Arc::clone(&metrics), GRPC_WS_IDLE_TIMEOUT) => {
                    ("idle_timeout", None)
                }
            };
            server_task.abort();
            let duration_ms = started.elapsed().as_millis();
            let (rx_bytes, tx_bytes) = metrics
                .snapshot()
                .map_or((0, 0), |snap| (snap.received_bytes, snap.sent_bytes));
            let line = match detail {
                Some(detail) => format!(
                    "GRPC ws_closed listener={listener} principal={principal} reason={reason} duration_ms={duration_ms} rx_bytes={rx_bytes} tx_bytes={tx_bytes} detail=\"{detail}\""
                ),
                None => format!(
                    "GRPC ws_closed listener={listener} principal={principal} reason={reason} duration_ms={duration_ms} rx_bytes={rx_bytes} tx_bytes={tx_bytes}"
                ),
            };
            state.record_line_and_echo(line);
        })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tonic::metadata::MetadataValue;

    use super::*;

    fn test_state() -> (tempfile::TempDir, Arc<AppState>) {
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        let pkg = dir.path().join("pkg");
        std::fs::create_dir_all(&assets).unwrap();
        std::fs::create_dir_all(&pkg).unwrap();
        let files = crate::playground::PlaygroundFiles::new(assets, pkg);
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        (dir, state)
    }

    #[test]
    fn playground_grpc_origin_guard_enforces_same_origin() {
        // Non-browser clients omitting Origin are allowed.
        assert!(crate::battle_proxy::ws_origin_allowed(&HeaderMap::new()));

        // Same-origin (exact, case-insensitive, and default-port normalized) are allowed.
        for (host, origin) in [
            ("127.0.0.1:7979", "http://127.0.0.1:7979"),
            ("Example.COM:80", "http://example.com"),
            ("example.com", "https://EXAMPLE.COM:443"),
            ("[::1]:7979", "http://[::1]:7979"),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, HeaderValue::from_str(host).unwrap());
            headers.insert(header::ORIGIN, HeaderValue::from_str(origin).unwrap());
            assert!(
                crate::battle_proxy::ws_origin_allowed(&headers),
                "expected same-origin allowed for host={host} origin={origin}"
            );
        }

        // Cross-origin, null, malformed, non-HTTP schemes, and missing Host are refused.
        for (host, origin) in [
            (Some("127.0.0.1:7979"), "https://attacker.example"),
            (Some("127.0.0.1:7979"), "http://127.0.0.1:9999"),
            (Some("127.0.0.1:7979"), "null"),
            (Some("127.0.0.1:7979"), "file://127.0.0.1:7979"),
            (Some("127.0.0.1:7979"), "not-a-url"),
            (None, "http://127.0.0.1:7979"),
        ] {
            let mut headers = HeaderMap::new();
            if let Some(host) = host {
                headers.insert(header::HOST, HeaderValue::from_str(host).unwrap());
            }
            headers.insert(header::ORIGIN, HeaderValue::from_str(origin).unwrap());
            assert!(
                !crate::battle_proxy::ws_origin_allowed(&headers),
                "expected refused for host={host:?} origin={origin}"
            );
        }
    }

    #[tokio::test]
    async fn watch_frame_shared_requires_display_token_or_host_seat_on_player_service() {
        let (_dir, state) = test_state();
        let service = PlaygroundGrpcService::new(Arc::downgrade(&state));

        // Player audience is allowed without display token or host seat.
        let player_res = service
            .watch_frame(Request::new(WatchFrameRequest {
                audience: "player".to_owned(),
            }))
            .await;
        assert!(player_res.is_ok(), "player audience should be permitted");

        // Unauthenticated shared audience must be rejected with PermissionDenied.
        let unauth_err = service
            .watch_frame(Request::new(WatchFrameRequest {
                audience: "shared".to_owned(),
            }))
            .await
            .err()
            .expect("unauthenticated shared watch_frame must be denied");
        assert_eq!(unauth_err.code(), tonic::Code::PermissionDenied);

        // Wrong display token is rejected with PermissionDenied.
        let mut wrong_token_req = Request::new(WatchFrameRequest {
            audience: "shared".to_owned(),
        });
        wrong_token_req.metadata_mut().insert(
            crate::state::DISPLAY_TOKEN_HEADER,
            MetadataValue::from_static("wrong-token-value-0000"),
        );
        assert_eq!(
            service
                .watch_frame(wrong_token_req)
                .await
                .err()
                .expect("wrong token denied")
                .code(),
            tonic::Code::PermissionDenied
        );

        // Valid display token in metadata authorizes shared audience.
        let mut token_req = Request::new(WatchFrameRequest {
            audience: "shared".to_owned(),
        });
        token_req.metadata_mut().insert(
            crate::state::DISPLAY_TOKEN_HEADER,
            MetadataValue::try_from(state.display_token()).unwrap(),
        );
        assert!(
            service.watch_frame(token_req).await.is_ok(),
            "valid display token should authorize shared frame"
        );

        // Seat 1 (host) vs Seat 2 (non-host): only the host seat authorizes shared audience.
        let host_key = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let guest_key = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        {
            let mut open = state.seats().open().await.unwrap();
            open.books().seat(
                &crate::seat::key::KeyHash::of(host_key),
                1,
                crate::seat::book::Holder::Guest,
                "Host",
                1,
            );
            open.books().seat(
                &crate::seat::key::KeyHash::of(guest_key),
                2,
                crate::seat::book::Holder::Guest,
                "Guest",
                2,
            );
            open.save(crate::seat::book::Book::Seats).await.unwrap();
        }
        let _ = state.seats().take_host(1);

        let mut guest_req = Request::new(WatchFrameRequest {
            audience: "shared".to_owned(),
        });
        guest_req.metadata_mut().insert(
            crate::state::SEAT_KEY_ALT_HEADER,
            MetadataValue::from_static(guest_key),
        );
        assert_eq!(
            service
                .watch_frame(guest_req)
                .await
                .err()
                .expect("non-host seat denied")
                .code(),
            tonic::Code::PermissionDenied
        );

        let mut host_req = Request::new(WatchFrameRequest {
            audience: "shared".to_owned(),
        });
        host_req.metadata_mut().insert(
            crate::state::SEAT_KEY_ALT_HEADER,
            MetadataValue::from_static(host_key),
        );
        assert!(
            service.watch_frame(host_req).await.is_ok(),
            "host seat should authorize shared frame"
        );
    }

    #[tokio::test]
    async fn live_grpc_tunnel_semaphore_returns_503_when_exhausted_and_releases_on_drop() {
        let (_dir, state) = test_state();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let audience = crate::guard::Audience::Players {
            addresses: Vec::new(),
            port,
        };
        let app = crate::player::router(Arc::clone(&state), audience);
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let mut held = Vec::with_capacity(MAX_PLAYGROUND_GRPC_TUNNELS);
        for _ in 0..MAX_PLAYGROUND_GRPC_TUNNELS {
            held.push(
                Arc::clone(state.grpc_live_permits())
                    .try_acquire_owned()
                    .expect("permit available"),
            );
        }
        assert!(
            Arc::clone(state.grpc_live_permits())
                .try_acquire_owned()
                .is_err()
        );

        let ws_request = format!(
            "GET {GRPC_PATH} HTTP/1.1\r\n\
             Host: 127.0.0.1:{port}\r\n\
             Origin: http://127.0.0.1:{port}\r\n\
             Connection: Upgrade\r\n\
             Upgrade: websocket\r\n\
             Sec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        );

        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        stream.write_all(ws_request.as_bytes()).await.unwrap();
        let mut buf = [0_u8; 512];
        let n = stream.read(&mut buf).await.unwrap();
        let head = std::str::from_utf8(&buf[..n]).unwrap();
        assert!(
            head.starts_with(&format!(
                "HTTP/1.1 {}",
                StatusCode::SERVICE_UNAVAILABLE.as_u16()
            )),
            "expected 503 when live tunnel permits exhausted, got: {head}"
        );
        drop(stream);

        // Dropping one permit frees capacity so the next upgrade succeeds (101).
        drop(held.pop());
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        stream.write_all(ws_request.as_bytes()).await.unwrap();
        let n = stream.read(&mut buf).await.unwrap();
        let head = std::str::from_utf8(&buf[..n]).unwrap();
        assert!(
            head.starts_with("HTTP/1.1 101"),
            "expected 101 Switching Protocols after permit drop, got: {head}"
        );
        drop(stream);
        drop(held);
        server.abort();
    }

    #[tokio::test]
    async fn shared_frame_stream_revokes_when_host_seat_loses_host_role() {
        use futures::StreamExt;

        let (_dir, state) = test_state();
        let host_key = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        {
            let mut open = state.seats().open().await.unwrap();
            open.books().seat(
                &crate::seat::key::KeyHash::of(host_key),
                1,
                crate::seat::book::Holder::Guest,
                "Host",
                1,
            );
            open.save(crate::seat::book::Book::Seats).await.unwrap();
        }
        let _ = state.seats().take_host(1);

        let mut upgrade_headers = HeaderMap::new();
        upgrade_headers.insert(SEAT_KEY_HEADER, HeaderValue::from_static(host_key));
        let service =
            PlaygroundGrpcService::with_upgrade_headers(Arc::downgrade(&state), &upgrade_headers);

        let mut stream = service
            .watch_frame(Request::new(WatchFrameRequest {
                audience: "shared".to_owned(),
            }))
            .await
            .expect("host seat starts shared stream")
            .into_inner();

        let first = stream
            .next()
            .await
            .expect("initial frame")
            .expect("initial ok");
        assert!(!first.frame_json.is_empty());

        // Host role is released and host announces a change -> next item must be PermissionDenied.
        state.seats().release_host(1);
        state.announce_change();

        let revoked = stream
            .next()
            .await
            .expect("revocation status")
            .expect_err("must fail with PermissionDenied");
        assert_eq!(revoked.code(), tonic::Code::PermissionDenied);
        assert!(
            stream.next().await.is_none(),
            "revoked stream must terminate"
        );

        // Subsequent WatchFrame(Shared) on the same connection is also denied.
        let retry = service
            .watch_frame(Request::new(WatchFrameRequest {
                audience: "shared".to_owned(),
            }))
            .await
            .err()
            .expect("subsequent shared RPC denied after host revocation");
        assert_eq!(retry.code(), tonic::Code::PermissionDenied);
    }

    #[tokio::test]
    async fn unauthenticated_grpc_tunnels_are_isolated_and_per_ip_capped() {
        let (_dir, state) = test_state();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let audience = crate::guard::Audience::Players {
            addresses: Vec::new(),
            port,
        };
        let app = crate::player::router(Arc::clone(&state), audience)
            .into_make_service_with_connect_info::<SocketAddr>();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let ws_request = |extra_header: &str| {
            format!(
                "GET {GRPC_PATH} HTTP/1.1\r\n\
                 Host: 127.0.0.1:{port}\r\n\
                 Origin: http://127.0.0.1:{port}\r\n\
                 {extra_header}\
                 Connection: Upgrade\r\n\
                 Upgrade: websocket\r\n\
                 Sec-WebSocket-Version: 13\r\n\
                 Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
            )
        };

        // Drain all unauthenticated permits: unauth caller gets 503 while display still gets 101.
        let mut unauth_held = Vec::with_capacity(MAX_UNAUTHENTICATED_GRPC_TUNNELS);
        for _ in 0..MAX_UNAUTHENTICATED_GRPC_TUNNELS {
            unauth_held.push(
                Arc::clone(state.grpc_unauth_permits())
                    .try_acquire_owned()
                    .expect("unauth permit"),
            );
        }
        let mut s_unauth = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        s_unauth.write_all(ws_request("").as_bytes()).await.unwrap();
        let mut buf = [0_u8; 512];
        let n = s_unauth.read(&mut buf).await.unwrap();
        assert!(
            std::str::from_utf8(&buf[..n])
                .unwrap()
                .starts_with("HTTP/1.1 503"),
            "exhausted unauth pool must return 503"
        );
        drop(s_unauth);

        let display_hdr = format!("{}: {}\r\n", DISPLAY_TOKEN_HEADER, state.display_token());
        let mut s_auth = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        s_auth
            .write_all(ws_request(&display_hdr).as_bytes())
            .await
            .unwrap();
        let n = s_auth.read(&mut buf).await.unwrap();
        assert!(
            std::str::from_utf8(&buf[..n])
                .unwrap()
                .starts_with("HTTP/1.1 101"),
            "authenticated display must still upgrade when unauth pool is full"
        );
        drop(s_auth);
        drop(unauth_held);

        // Per-IP cap: hold MAX_GRPC_TUNNELS_PER_PRINCIPAL slots for 127.0.0.1 -> next gets 429.
        let mut ip_guards = Vec::with_capacity(MAX_GRPC_TUNNELS_PER_PRINCIPAL);
        for _ in 0..MAX_GRPC_TUNNELS_PER_PRINCIPAL {
            ip_guards.push(
                state
                    .grpc_principal_limiter()
                    .try_acquire("ip:127.0.0.1".to_owned())
                    .expect("per-ip slot"),
            );
        }
        let mut s_capped = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        s_capped.write_all(ws_request("").as_bytes()).await.unwrap();
        let n = s_capped.read(&mut buf).await.unwrap();
        assert!(
            std::str::from_utf8(&buf[..n])
                .unwrap()
                .starts_with("HTTP/1.1 429"),
            "exceeding per-IP cap must return 429"
        );
        drop(s_capped);
        drop(ip_guards);
        server.abort();
    }

    #[tokio::test]
    async fn forwarded_clients_behind_loopback_proxy_get_distinct_principal_buckets() {
        let (_dir, state) = test_state();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let audience = crate::guard::Audience::Players {
            addresses: Vec::new(),
            port,
        };
        let app = crate::player::router(Arc::clone(&state), audience)
            .into_make_service_with_connect_info::<SocketAddr>();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let ws_request_for = |xff: &str| {
            format!(
                "GET {GRPC_PATH} HTTP/1.1\r\n\
                 Host: 127.0.0.1:{port}\r\n\
                 Origin: http://127.0.0.1:{port}\r\n\
                 X-Forwarded-For: {xff}\r\n\
                 Connection: Upgrade\r\n\
                 Upgrade: websocket\r\n\
                 Sec-WebSocket-Version: 13\r\n\
                 Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
            )
        };

        // Fill per-principal cap for 203.0.113.10 only.
        let mut guards_a = Vec::with_capacity(MAX_GRPC_TUNNELS_PER_PRINCIPAL);
        for _ in 0..MAX_GRPC_TUNNELS_PER_PRINCIPAL {
            guards_a.push(
                state
                    .grpc_principal_limiter()
                    .try_acquire("ip:203.0.113.10".to_owned())
                    .expect("slot for client A"),
            );
        }

        // Client A (rightmost XFF = 203.0.113.10) is capped at 429.
        let mut s_a = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        s_a.write_all(ws_request_for("198.51.100.1, 203.0.113.10").as_bytes())
            .await
            .unwrap();
        let mut buf = [0_u8; 512];
        let n = s_a.read(&mut buf).await.unwrap();
        assert!(
            std::str::from_utf8(&buf[..n])
                .unwrap()
                .starts_with("HTTP/1.1 429"),
            "client A must hit its own per-IP cap"
        );
        drop(s_a);

        // Client B (203.0.113.11) behind the same loopback proxy still upgrades (101).
        let mut s_b = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        s_b.write_all(ws_request_for("203.0.113.11").as_bytes())
            .await
            .unwrap();
        let n = s_b.read(&mut buf).await.unwrap();
        assert!(
            std::str::from_utf8(&buf[..n])
                .unwrap()
                .starts_with("HTTP/1.1 101"),
            "distinct client B behind loopback proxy must not share client A's bucket"
        );
        drop(s_b);
        drop(guards_a);
        server.abort();
    }

    #[tokio::test]
    async fn watch_seat_skips_motion_ticks_and_delivers_content_changes_lock_free() {
        use futures::StreamExt;

        let running = crate::test_support::start(&crate::test_support::STARTER_FILES).await;
        let state = Arc::clone(&running.state);
        let seat_key = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
        {
            let mut open = state.seats().open().await.unwrap();
            open.books().seat(
                &crate::seat::key::KeyHash::of(seat_key),
                1,
                crate::seat::book::Holder::Guest,
                "Player One",
                1,
            );
            open.save(crate::seat::book::Book::Seats).await.unwrap();
        }

        let service = PlaygroundGrpcService::new(Arc::downgrade(&state));
        let mut stream = service
            .watch_seat(Request::new(WatchSeatRequest {
                seat_key: seat_key.to_owned(),
            }))
            .await
            .expect("watch_seat starts")
            .into_inner();

        let initial = stream
            .next()
            .await
            .expect("initial seat event")
            .expect("initial ok");
        assert!(!initial.seat_view_json.is_empty());

        // Hold the canvas mutex on a dedicated OS thread across BOTH a motion tick and a real
        // content change to prove `watch_seat` never locks `state.canvas()` and never drops
        // content changes even when motion ticks precede them.
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let state_for_lock = Arc::clone(&state);
        let holder = std::thread::spawn(move || {
            let _canvas_guard = state_for_lock.canvas();
            let _ = locked_tx.send(());
            let _ = release_rx.recv();
        });
        locked_rx.recv().unwrap();

        // Motion-only wakeups leave `last_content_change()` unchanged and emit no seat snapshot.
        let before_motion = state.last_content_change();
        state.announce_motion_for_test();
        state.announce_motion_for_test();
        assert_eq!(state.last_content_change(), before_motion);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), stream.next())
                .await
                .is_err(),
            "motion-only ticks must not emit seat snapshots"
        );

        // Mutate seat-visible state (session pool margin) and announce a real content change.
        state.spend().set_profit_margin_bps(3_500).unwrap();
        state.announce_change();
        assert!(state.last_content_change() > before_motion);

        let updated = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .expect("watch_seat must deliver content change while canvas mutex is held")
            .expect("updated seat event")
            .expect("updated ok");
        let _ = release_tx.send(());
        holder.join().unwrap();
        assert_ne!(updated.seat_view_json, initial.seat_view_json);
        let body = std::str::from_utf8(&updated.seat_view_json).unwrap();
        assert!(
            body.contains("3500"),
            "updated seat snapshot must carry new margin: {body}"
        );
    }

    #[tokio::test]
    async fn grpc_logs_refusals_and_stream_lifecycles_without_leaking_secrets() {
        use futures::StreamExt;

        const { assert!(MAX_GRPC_TUNNELS_PER_PRINCIPAL >= 12) };

        let running = crate::test_support::start(&crate::test_support::STARTER_FILES).await;
        let state = Arc::clone(&running.state);
        let secret_seat_key = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
        let secret_display = state.display_token().to_owned();
        {
            let mut open = state.seats().open().await.unwrap();
            open.books().seat(
                &crate::seat::key::KeyHash::of(secret_seat_key),
                1,
                crate::seat::book::Holder::Guest,
                "Player One",
                1,
            );
            open.save(crate::seat::book::Book::Seats).await.unwrap();
        }

        let service = PlaygroundGrpcService::new(Arc::downgrade(&state));

        // Denied shared watch_frame logs watch_frame_denied.
        let _ = service
            .watch_frame(Request::new(WatchFrameRequest {
                audience: "shared".to_owned(),
            }))
            .await;

        // Player watch_frame starts and drops -> logs watch_frame_ended reason=client_closed.
        let mut frame_stream = service
            .watch_frame(Request::new(WatchFrameRequest {
                audience: "player".to_owned(),
            }))
            .await
            .expect("player watch_frame starts")
            .into_inner();
        let _ = frame_stream.next().await;
        drop(frame_stream);

        // Denied watch_seat with unknown key logs watch_seat_denied without raw key.
        let unknown_key = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
        let _ = service
            .watch_seat(Request::new(WatchSeatRequest {
                seat_key: unknown_key.to_owned(),
            }))
            .await;

        // Valid watch_seat starts and drops -> logs watch_seat_ended seat=1 without raw key.
        let mut seat_stream = service
            .watch_seat(Request::new(WatchSeatRequest {
                seat_key: secret_seat_key.to_owned(),
            }))
            .await
            .expect("watch_seat starts")
            .into_inner();
        let _ = seat_stream.next().await;
        drop(seat_stream);

        let lines: Vec<String> = state
            .log()
            .newest(100)
            .into_iter()
            .map(|entry| entry.text)
            .collect();
        assert!(
            lines
                .iter()
                .any(|line| line
                    .contains("GRPC watch_frame_denied audience=shared cause=unauthorized")),
            "expected watch_frame_denied log, got: {lines:?}"
        );
        assert!(
            lines.iter().any(|line| line
                .contains("GRPC watch_frame_ended audience=player reason=client_closed sent=1")),
            "expected watch_frame_ended log, got: {lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains("GRPC watch_seat_denied seat=unknown")),
            "expected watch_seat_denied log, got: {lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line
                    .contains("GRPC watch_seat_ended seat=1 reason=client_closed sent=1")),
            "expected watch_seat_ended log, got: {lines:?}"
        );
        for line in &lines {
            assert!(
                !line.contains(secret_seat_key),
                "raw seat key must never appear in audit logs: {line}"
            );
            assert!(
                !line.contains(unknown_key),
                "unknown seat key must never appear in audit logs: {line}"
            );
            assert!(
                !line.contains(&secret_display),
                "display token must never appear in audit logs: {line}"
            );
        }
    }
}
