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

type FrameStream = Pin<Box<dyn Stream<Item = Result<FrameSnapshotEvent, Status>> + Send>>;
type SeatStream = Pin<Box<dyn Stream<Item = Result<SeatSnapshotEvent, Status>> + Send>>;

/// Tonic `PlaygroundService` backed by a `Weak<AppState>` so the gRPC server task shuts down
/// cleanly when the host and its Axum router are dropped.
#[derive(Clone)]
pub struct PlaygroundGrpcService {
    state: Weak<AppState>,
}

impl PlaygroundGrpcService {
    pub fn new(state: Weak<AppState>) -> Self {
        Self { state }
    }

    fn upgrade(&self) -> Result<Arc<AppState>, Status> {
        self.state
            .upgrade()
            .ok_or_else(|| Status::unavailable("table host stopped"))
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
        let audience = parse_audience(&request.into_inner().audience)?;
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

/// Axum WebSocket upgrade handler for `GET /playground/grpc`.
pub async fn ws_upgrade(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !crate::battle_proxy::ws_origin_allowed(&headers) {
        return (
            StatusCode::FORBIDDEN,
            "cross-origin websocket upgrade refused",
        )
            .into_response();
    }
    if let Some(incoming) = state.take_grpc_incoming() {
        let service = PlaygroundGrpcService::new(Arc::downgrade(&state));
        tokio::spawn(async move {
            let _ = serve_grpc(incoming, service).await;
        });
    }
    let permit = match state.grpc_admission().try_reserve() {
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
            let _ = permit
                .accept_websocket_measured(socket, Arc::new(ConnectionMetrics::new(false)))
                .await;
        })
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderMap, HeaderValue, header};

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
}
