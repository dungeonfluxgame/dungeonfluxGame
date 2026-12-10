//! gRPC-over-WebSocket streaming for live battle views (`BattleService.WatchBattle`) and phone
//! hand views (`BattleService.WatchHand`) served over `df-rpc-bridge`.
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Weak};

use axum::extract::{State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures::Stream;
use tonic::{Request, Response as RpcResponse, Status};

use df_battle_hand::wire::HandError;
use df_protocol::battle::battle_service_server::{BattleService, BattleServiceServer};
use df_protocol::battle::{
    BattleSnapshotEvent, HandSnapshotEvent, WatchBattleRequest, WatchHandRequest,
};
use df_rpc_bridge::{
    CONCURRENT_STREAMS, ConnectionMetrics, FRAME_BYTES, MESSAGE_BYTES, NativeIncoming,
    RECEIVE_BYTES,
};

use crate::mcp::LogSink;
use crate::routes::{BattleHost, BattleHostError, WatchJsonError};

/// WebSocket upgrade route carrying native HTTP/2 gRPC frames for `BattleService`.
pub const GRPC_PATH: &str = "/battle/grpc";

/// Maximum gRPC message size for battle/hand JSON snapshots (4 MiB; HTTP/2 chunks into
/// `FRAME_BYTES` frames over the WebSocket tunnel).
pub const BATTLE_RPC_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

type BattleStream = Pin<Box<dyn Stream<Item = Result<BattleSnapshotEvent, Status>> + Send>>;
type HandStream = Pin<Box<dyn Stream<Item = Result<HandSnapshotEvent, Status>> + Send>>;

/// Tonic `BattleService` backed by a `Weak<BattleHost>` so the gRPC server task shuts down cleanly
/// when the host and its Axum router are dropped.
#[derive(Clone)]
pub struct BattleGrpcService {
    host: Weak<BattleHost>,
}

impl BattleGrpcService {
    pub fn new(host: Weak<BattleHost>) -> Self {
        Self { host }
    }

    fn upgrade(&self) -> Result<Arc<BattleHost>, Status> {
        self.host
            .upgrade()
            .ok_or_else(|| Status::unavailable("battle host stopped"))
    }
}

fn host_error_status(error: BattleHostError) -> Status {
    match error {
        BattleHostError::UnknownLevel => Status::not_found("unknown battle level"),
        BattleHostError::Battle(inner) => Status::internal(inner.to_string()),
    }
}

fn hand_error_status(error: HandError) -> Status {
    match error {
        HandError::UnknownHero => Status::not_found(error.words()),
        HandError::NotYourHero => Status::permission_denied(error.words()),
        HandError::BattleFailed => Status::internal(error.words()),
        _ => Status::failed_precondition(error.words()),
    }
}

struct StreamDisconnectGuard {
    log_sink: Arc<LogSink>,
    event: &'static str,
    level: String,
    hero: Option<String>,
}

impl Drop for StreamDisconnectGuard {
    fn drop(&mut self) {
        let mut fields = serde_json::Map::new();
        fields.insert("level".to_owned(), serde_json::json!(self.level));
        if let Some(hero) = &self.hero {
            fields.insert("hero".to_owned(), serde_json::json!(hero));
        }
        self.log_sink.record_event(
            "grpc",
            "info",
            self.event,
            format!("{} disconnected on {}", self.event, self.level),
            fields,
        );
    }
}

#[tonic::async_trait]
impl BattleService for BattleGrpcService {
    type WatchBattleStream = BattleStream;
    type WatchHandStream = HandStream;

    async fn watch_battle(
        &self,
        request: Request<WatchBattleRequest>,
    ) -> Result<RpcResponse<Self::WatchBattleStream>, Status> {
        let level = request.into_inner().level;
        if level.is_empty() {
            return Err(Status::invalid_argument("level must not be empty"));
        }
        let host = self.upgrade()?;
        if !host.toggles().is_enabled("grpc_streaming") {
            let mut fields = serde_json::Map::new();
            fields.insert("level".to_owned(), serde_json::json!(level));
            host.log_structured(
                "grpc",
                "warn",
                "watch_battle_rejected",
                format!("watch_battle rejected on {level}: grpc_streaming disabled"),
                fields,
            );
            return Err(Status::failed_precondition(
                "gRPC streaming is disabled via toggle",
            ));
        }
        let initial_view = host
            .build_battle_view(&level)
            .await
            .map_err(host_error_status)?;
        let initial_json = serde_json::to_vec(&initial_view)
            .map_err(|error| Status::internal(format!("serialize battle view: {error}")))?;
        let mut rx = host.subscribe_state_version();
        let initial_version = *rx.borrow_and_update();
        let initial_bytes = initial_json.len();
        let initial_event = BattleSnapshotEvent {
            version: initial_version,
            battle_view_json: initial_json,
        };
        let mut connect_fields = serde_json::Map::new();
        connect_fields.insert("level".to_owned(), serde_json::json!(level));
        connect_fields.insert("version".to_owned(), serde_json::json!(initial_version));
        connect_fields.insert("bytes".to_owned(), serde_json::json!(initial_bytes));
        host.log_structured(
            "grpc",
            "info",
            "watch_battle_connect",
            format!("WatchBattle connected on {level}"),
            connect_fields,
        );
        let disconnect_guard = StreamDisconnectGuard {
            log_sink: Arc::clone(host.log_sink()),
            event: "watch_battle_disconnect",
            level: level.clone(),
            hero: None,
        };
        let weak_host = Arc::downgrade(&host);
        let stream = futures::stream::unfold(
            (Some(initial_event), rx, weak_host, level, disconnect_guard),
            |(initial, mut rx, weak_host, level, guard)| async move {
                if let Some(event) = initial {
                    let mut fields = serde_json::Map::new();
                    fields.insert("level".to_owned(), serde_json::json!(level));
                    fields.insert("version".to_owned(), serde_json::json!(event.version));
                    fields.insert(
                        "bytes".to_owned(),
                        serde_json::json!(event.battle_view_json.len()),
                    );
                    guard.log_sink.record_event(
                        "grpc",
                        "debug",
                        "watch_battle_push",
                        format!("WatchBattle push v{} on {level}", event.version),
                        fields,
                    );
                    return Some((Ok(event), (None, rx, weak_host, level, guard)));
                }
                if rx.changed().await.is_err() {
                    return None;
                }
                let version = *rx.borrow_and_update();
                let host = weak_host.upgrade()?;
                let item = match host.watch_battle_json(&level, version).await {
                    Ok(shared_json) => {
                        let battle_view_json = shared_json.as_ref().clone();
                        let mut fields = serde_json::Map::new();
                        fields.insert("level".to_owned(), serde_json::json!(level));
                        fields.insert("version".to_owned(), serde_json::json!(version));
                        fields.insert(
                            "bytes".to_owned(),
                            serde_json::json!(battle_view_json.len()),
                        );
                        guard.log_sink.record_event(
                            "grpc",
                            "debug",
                            "watch_battle_push",
                            format!("WatchBattle push v{version} on {level}"),
                            fields,
                        );
                        Ok(BattleSnapshotEvent {
                            version,
                            battle_view_json,
                        })
                    }
                    Err(WatchJsonError::Host(error)) => Err(host_error_status(error)),
                    Err(WatchJsonError::Serialize(error)) => {
                        Err(Status::internal(format!("serialize battle view: {error}")))
                    }
                };
                Some((item, (None, rx, weak_host, level, guard)))
            },
        );
        Ok(RpcResponse::new(Box::pin(stream)))
    }

    async fn watch_hand(
        &self,
        request: Request<WatchHandRequest>,
    ) -> Result<RpcResponse<Self::WatchHandStream>, Status> {
        let headers = request.metadata().clone().into_headers();
        let inner = request.into_inner();
        let level = inner.level;
        if level.is_empty() {
            return Err(Status::invalid_argument("level must not be empty"));
        }
        let hero = (!inner.actor_id.is_empty()).then_some(inner.actor_id);
        let host = self.upgrade()?;
        if !host.toggles().is_enabled("grpc_streaming") {
            let mut fields = serde_json::Map::new();
            fields.insert("level".to_owned(), serde_json::json!(level));
            fields.insert("hero".to_owned(), serde_json::json!(hero));
            host.log_structured(
                "grpc",
                "warn",
                "watch_hand_rejected",
                format!("watch_hand rejected on {level}: grpc_streaming disabled"),
                fields,
            );
            return Err(Status::failed_precondition(
                "gRPC streaming is disabled via toggle",
            ));
        }
        if let Some(hero_id) = hero.as_deref() {
            host.seats()
                .check(&headers, &level, hero_id)
                .await
                .map_err(hand_error_status)?;
        }
        let initial_view = host
            .build_hand_view(&level, hero.clone())
            .await
            .map_err(host_error_status)?;
        let initial_json = serde_json::to_vec(&initial_view)
            .map_err(|error| Status::internal(format!("serialize hand view: {error}")))?;
        let mut rx = host.subscribe_state_version();
        let initial_version = *rx.borrow_and_update();
        let initial_bytes = initial_json.len();
        let initial_event = HandSnapshotEvent {
            version: initial_version,
            hand_view_json: initial_json,
        };
        let mut connect_fields = serde_json::Map::new();
        connect_fields.insert("level".to_owned(), serde_json::json!(level));
        connect_fields.insert("hero".to_owned(), serde_json::json!(hero));
        connect_fields.insert("version".to_owned(), serde_json::json!(initial_version));
        connect_fields.insert("bytes".to_owned(), serde_json::json!(initial_bytes));
        host.log_structured(
            "grpc",
            "info",
            "watch_hand_connect",
            format!("WatchHand connected on {level}"),
            connect_fields,
        );
        let disconnect_guard = StreamDisconnectGuard {
            log_sink: Arc::clone(host.log_sink()),
            event: "watch_hand_disconnect",
            level: level.clone(),
            hero: hero.clone(),
        };
        let weak_host = Arc::downgrade(&host);
        let initial_capacity = initial_bytes.max(1024);
        let stream = futures::stream::unfold(
            (
                Some(initial_event),
                initial_capacity,
                rx,
                weak_host,
                level,
                hero,
                disconnect_guard,
            ),
            |(initial, mut last_bytes, mut rx, weak_host, level, hero, guard)| async move {
                if let Some(event) = initial {
                    let mut fields = serde_json::Map::new();
                    fields.insert("level".to_owned(), serde_json::json!(level));
                    fields.insert("hero".to_owned(), serde_json::json!(hero));
                    fields.insert("version".to_owned(), serde_json::json!(event.version));
                    fields.insert(
                        "bytes".to_owned(),
                        serde_json::json!(event.hand_view_json.len()),
                    );
                    guard.log_sink.record_event(
                        "grpc",
                        "debug",
                        "watch_hand_push",
                        format!("WatchHand push v{} on {level}", event.version),
                        fields,
                    );
                    return Some((
                        Ok(event),
                        (None, last_bytes, rx, weak_host, level, hero, guard),
                    ));
                }
                if rx.changed().await.is_err() {
                    return None;
                }
                let version = *rx.borrow_and_update();
                let host = weak_host.upgrade()?;
                let item = match host.build_hand_view(&level, hero.clone()).await {
                    Ok(view) => {
                        let mut hand_view_json = Vec::with_capacity(last_bytes);
                        match serde_json::to_writer(&mut hand_view_json, &view) {
                            Ok(()) => {
                                last_bytes = hand_view_json.len().max(1024);
                                let mut fields = serde_json::Map::new();
                                fields.insert("level".to_owned(), serde_json::json!(level));
                                fields.insert("hero".to_owned(), serde_json::json!(hero));
                                fields.insert("version".to_owned(), serde_json::json!(version));
                                fields.insert(
                                    "bytes".to_owned(),
                                    serde_json::json!(hand_view_json.len()),
                                );
                                guard.log_sink.record_event(
                                    "grpc",
                                    "debug",
                                    "watch_hand_push",
                                    format!("WatchHand push v{version} on {level}"),
                                    fields,
                                );
                                Ok(HandSnapshotEvent {
                                    version,
                                    hand_view_json,
                                })
                            }
                            Err(error) => {
                                Err(Status::internal(format!("serialize hand view: {error}")))
                            }
                        }
                    }
                    Err(error) => Err(host_error_status(error)),
                };
                Some((item, (None, last_bytes, rx, weak_host, level, hero, guard)))
            },
        );
        Ok(RpcResponse::new(Box::pin(stream)))
    }
}

/// Runs the Tonic `BattleService` server over `df-rpc-bridge`'s `NativeIncoming` tunnel stream.
pub fn serve_grpc(
    incoming: NativeIncoming,
    service: BattleGrpcService,
) -> impl Future<Output = Result<(), tonic::transport::Error>> {
    tonic::transport::Server::builder()
        .initial_stream_window_size(MESSAGE_BYTES as u32)
        .initial_connection_window_size(RECEIVE_BYTES as u32)
        .max_frame_size(FRAME_BYTES as u32)
        .http2_max_header_list_size(FRAME_BYTES as u32)
        .max_concurrent_streams(CONCURRENT_STREAMS)
        .add_service(
            BattleServiceServer::new(service)
                .max_decoding_message_size(BATTLE_RPC_MESSAGE_BYTES)
                .max_encoding_message_size(BATTLE_RPC_MESSAGE_BYTES),
        )
        .serve_with_incoming(incoming)
}

/// Validates that a browser WebSocket upgrade's `Origin` header matches the request `Host`
/// (same-origin CSWSH protection). Non-browser clients omitting `Origin` are allowed.
pub(crate) fn ws_origin_allowed(headers: &HeaderMap) -> bool {
    let Some(origin_header) = headers.get(header::ORIGIN) else {
        return true;
    };
    let Ok(origin) = origin_header.to_str() else {
        return false;
    };
    let Some((scheme, rest)) = origin.trim().split_once("://") else {
        return false;
    };
    let default_port = if scheme.eq_ignore_ascii_case("https") {
        443_u16
    } else if scheme.eq_ignore_ascii_case("http") {
        80_u16
    } else {
        return false;
    };
    let origin_authority = rest.split('/').next().unwrap_or("");
    if origin_authority.is_empty() {
        return false;
    }
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    same_authority(origin_authority, host.trim(), default_port)
}

fn same_authority(origin: &str, host: &str, default_port: u16) -> bool {
    let Some((o_host, o_port)) = split_authority(origin, default_port) else {
        return false;
    };
    let Some((h_host, h_port)) = split_authority(host, default_port) else {
        return false;
    };
    o_host.eq_ignore_ascii_case(h_host) && o_port == h_port
}

fn split_authority(authority: &str, default_port: u16) -> Option<(&str, u16)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (addr, after) = rest.split_once(']')?;
        if addr.is_empty() {
            return None;
        }
        let port = match after {
            "" => default_port,
            _ => after.strip_prefix(':')?.parse::<u16>().ok()?,
        };
        return Some((addr, port));
    }
    if let Some((host, port_str)) = authority.rsplit_once(':') {
        if host.is_empty() {
            return None;
        }
        let port = port_str.parse::<u16>().ok()?;
        Some((host, port))
    } else if !authority.is_empty() {
        Some((authority, default_port))
    } else {
        None
    }
}

/// Axum WebSocket upgrade handler for `GET /battle/grpc`.
pub async fn ws_upgrade(
    State(host): State<Arc<BattleHost>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !ws_origin_allowed(&headers) {
        return (
            StatusCode::FORBIDDEN,
            "cross-origin websocket upgrade refused",
        )
            .into_response();
    }
    if let Some(incoming) = host.take_grpc_incoming() {
        let service = BattleGrpcService::new(Arc::downgrade(&host));
        tokio::spawn(async move {
            let _ = serve_grpc(incoming, service).await;
        });
    }
    let permit = match host.grpc_admission().try_reserve() {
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
