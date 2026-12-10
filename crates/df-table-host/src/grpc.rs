//! gRPC-over-WebSocket streaming for live tabletop frames (`PlaygroundService.WatchFrame`) and
//! phone seat views (`PlaygroundService.WatchSeat`) served over `df-rpc-bridge`.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Weak};

use axum::extract::{State, WebSocketUpgrade};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use futures::Stream;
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

use crate::state::{AppState, FrameAudience};

/// WebSocket upgrade route carrying native HTTP/2 gRPC frames for `PlaygroundService`.
pub const GRPC_PATH: &str = "/playground/grpc";

/// Maximum gRPC message size for tabletop frame / seat snapshots (4 MiB).
pub const PLAYGROUND_RPC_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

/// Maximum concurrent live `/playground/grpc` WebSocket tunnels per host.
pub const MAX_PLAYGROUND_GRPC_TUNNELS: usize = 64;

type FrameStream = Pin<Box<dyn Stream<Item = Result<FrameSnapshotEvent, Status>> + Send>>;
type SeatStream = Pin<Box<dyn Stream<Item = Result<SeatSnapshotEvent, Status>> + Send>>;

/// Tonic `PlaygroundService` backed by a `Weak<AppState>` so the gRPC server task shuts down
/// cleanly when the host and its Axum router are dropped.
#[derive(Clone)]
pub struct PlaygroundGrpcService {
    state: Weak<AppState>,
    shared_authorized: bool,
}

impl PlaygroundGrpcService {
    /// Creates a fail-closed service for the player listener: `WatchFrame(audience="shared")`
    /// requires explicit display-token or host-seat authorization in per-RPC metadata.
    pub fn new(state: Weak<AppState>) -> Self {
        Self {
            state,
            shared_authorized: false,
        }
    }

    /// Creates a service whose connection was already authorized for `FrameAudience::Shared`
    /// (loopback dev listener or a WebSocket upgrade carrying a valid display token / host seat).
    pub fn new_shared_authorized(state: Weak<AppState>) -> Self {
        Self {
            state,
            shared_authorized: true,
        }
    }

    fn upgrade(&self) -> Result<Arc<AppState>, Status> {
        self.state
            .upgrade()
            .ok_or_else(|| Status::unavailable("table host stopped"))
    }
}

async fn is_metadata_shared_authorized(
    state: &AppState,
    metadata: &tonic::metadata::MetadataMap,
) -> bool {
    for name in [
        crate::state::DISPLAY_TOKEN_HEADER,
        df_playground::path::DISPLAY_HEADER,
    ] {
        if let Some(value) = metadata.get(name).and_then(|v| v.to_str().ok())
            && state.matches_display_token(value)
        {
            return true;
        }
    }
    let Some(host_seat) = state.seats().host_seat() else {
        return false;
    };
    for name in [SEAT_KEY_HEADER, crate::state::SEAT_KEY_ALT_HEADER] {
        if let Some(raw_key) = metadata.get(name).and_then(|v| v.to_str().ok()) {
            let trimmed = raw_key.trim();
            if df_playground::seat::wire::is_seat_key(trimmed) {
                let hash = crate::seat::key::KeyHash::of(trimmed);
                if let Ok(mut open) = state.seats().open().await
                    && open.books().seat_of(&hash).map(|r| r.seat) == Some(host_seat)
                {
                    return true;
                }
            }
        }
    }
    false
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
    serde_json::to_vec(&view).map_err(|error| Status::internal(error.to_string()))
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
        let audience = parse_audience(&body.audience)?;
        if audience == FrameAudience::Shared
            && !self.shared_authorized
            && !is_metadata_shared_authorized(&state, &metadata).await
        {
            return Err(Status::permission_denied(
                "shared frame requires display token or host seat authorization",
            ));
        }
        let rx = state.watch_changes();
        let (initial_version, initial_bytes) = build_frame_bytes(&state, audience).await?;
        let initial = FrameSnapshotEvent {
            version: initial_version,
            frame_json: initial_bytes,
        };
        let weak_state = Arc::downgrade(&state);
        let stream = futures::stream::unfold(
            (Some(initial), rx, weak_state, audience),
            |(pending, mut rx, weak_state, audience)| async move {
                if let Some(first) = pending {
                    return Some((Ok(first), (None, rx, weak_state, audience)));
                }
                if rx.changed().await.is_err() {
                    return None;
                }
                let _ = *rx.borrow_and_update();
                let state = weak_state.upgrade()?;
                let item = match build_frame_bytes(&state, audience).await {
                    Ok((version, frame_json)) => Ok(FrameSnapshotEvent {
                        version,
                        frame_json,
                    }),
                    Err(status) => Err(status),
                };
                Some((item, (None, rx, weak_state, audience)))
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
            return Err(Status::invalid_argument("seat_key must not be empty"));
        }
        let rx = state.watch_changes();
        let initial_version = state.change_count();
        let initial_bytes = build_seat_bytes(&state, &seat_key).await?;
        let initial = SeatSnapshotEvent {
            version: initial_version,
            seat_view_json: initial_bytes.clone(),
        };
        let weak_state = Arc::downgrade(&state);
        let stream = futures::stream::unfold(
            (Some(initial), rx, weak_state, seat_key, initial_bytes),
            |(pending, mut rx, weak_state, seat_key, last_bytes)| async move {
                if let Some(first) = pending {
                    return Some((Ok(first), (None, rx, weak_state, seat_key, last_bytes)));
                }
                loop {
                    if rx.changed().await.is_err() {
                        return None;
                    }
                    let version = *rx.borrow_and_update();
                    let state = weak_state.upgrade()?;
                    match build_seat_bytes(&state, &seat_key).await {
                        Ok(seat_view_json) => {
                            if seat_view_json == last_bytes {
                                continue;
                            }
                            let next_last = seat_view_json.clone();
                            return Some((
                                Ok(SeatSnapshotEvent {
                                    version,
                                    seat_view_json,
                                }),
                                (None, rx, weak_state, seat_key, next_last),
                            ));
                        }
                        Err(status) => {
                            return Some((
                                Err(status),
                                (None, rx, weak_state, seat_key, last_bytes),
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
/// Only upgrades presenting a valid display token (`X-DungeonFlux-Display-Token` /
/// `df_display_token` cookie) or the seated host's seat key are routed to the shared-authorized
/// gRPC service; all other connections must pass per-RPC authorization to watch shared frames.
pub async fn ws_upgrade(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let shared_authorized = state.is_shared_display_authorized(&headers).await;
    ws_upgrade_inner(state, headers, upgrade, shared_authorized).await
}

/// Axum WebSocket upgrade handler for `GET /playground/grpc` on the loopback developer listener.
#[cfg(feature = "dev-surfaces")]
pub async fn dev_ws_upgrade(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    ws_upgrade_inner(state, headers, upgrade, true).await
}

async fn ws_upgrade_inner(
    state: Arc<AppState>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
    shared_authorized: bool,
) -> Response {
    if !crate::battle_proxy::ws_origin_allowed(&headers) {
        return (
            StatusCode::FORBIDDEN,
            "cross-origin websocket upgrade refused",
        )
            .into_response();
    }
    let Ok(live_permit) = Arc::clone(state.grpc_live_permits()).try_acquire_owned() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "too many active playground websocket streams",
        )
            .into_response();
    };
    let admission = if shared_authorized {
        if let Some(incoming) = state.take_grpc_authorized_incoming() {
            let service = PlaygroundGrpcService::new_shared_authorized(Arc::downgrade(&state));
            tokio::spawn(async move {
                let _ = serve_grpc(incoming, service).await;
            });
        }
        state.grpc_authorized_admission()
    } else {
        if let Some(incoming) = state.take_grpc_incoming() {
            let service = PlaygroundGrpcService::new(Arc::downgrade(&state));
            tokio::spawn(async move {
                let _ = serve_grpc(incoming, service).await;
            });
        }
        state.grpc_admission()
    };
    let permit = match admission.try_reserve() {
        Ok(permit) => permit,
        Err(error) => {
            return (StatusCode::SERVICE_UNAVAILABLE, error.to_string()).into_response();
        }
    };
    upgrade
        .read_buffer_size(FRAME_BYTES)
        .write_buffer_size(FRAME_BYTES)
        .max_write_buffer_size(MESSAGE_BYTES)
        .max_message_size(MESSAGE_BYTES)
        .max_frame_size(MESSAGE_BYTES)
        .on_upgrade(move |socket| async move {
            // Keep the live tunnel permit held for the full lifetime of the WebSocket pump.
            let _live_permit = live_permit;
            let _ = permit
                .accept_websocket_measured(socket, Arc::new(ConnectionMetrics::new(false)))
                .await;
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
}
