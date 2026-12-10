//! gRPC-over-WebSocket streaming for live battle views (`BattleService.WatchBattle`) and phone
//! hand views (`BattleService.WatchHand`) served over `df-rpc-bridge`.
use std::future::Future;
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::{Arc, Weak};

use axum::extract::{State, WebSocketUpgrade};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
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

use crate::hand::seats::BATTLE_SEAT_GRANT_HEADER;
use crate::mcp::LogSink;
use crate::routes::{BattleHost, BattleHostError, WatchJsonError};

/// WebSocket upgrade route carrying native HTTP/2 gRPC frames for `BattleService`.
pub const GRPC_PATH: &str = "/battle/grpc";

/// Maximum concurrent live gRPC-over-WebSocket tunnels per [`BattleHost`].
pub const MAX_ACTIVE_GRPC_TUNNELS: usize = 64;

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
    upgrade_seat_grant: Option<HeaderValue>,
}

impl BattleGrpcService {
    pub fn new(host: Weak<BattleHost>) -> Self {
        Self {
            host,
            upgrade_seat_grant: None,
        }
    }

    pub fn with_upgrade_seat_grant(
        host: Weak<BattleHost>,
        upgrade_seat_grant: Option<HeaderValue>,
    ) -> Self {
        Self {
            host,
            upgrade_seat_grant,
        }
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
        let mut headers = request.metadata().clone().into_headers();
        if let Some(grant) = &self.upgrade_seat_grant {
            headers.insert(
                HeaderName::from_static(BATTLE_SEAT_GRANT_HEADER),
                grant.clone(),
            );
        }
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
        host.seats()
            .check(&headers, &level, hero.as_deref().unwrap_or(""))
            .await
            .map_err(hand_error_status)?;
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

/// Validates `Sec-Fetch-Site` when present: allows `"same-origin"` (returning `Ok(true)`) and
/// `"none"` (returning `Ok(false)`), refusing `"cross-site"` / `"same-site"` / invalid values.
pub(crate) fn sec_fetch_site_allowed(headers: &HeaderMap) -> Result<bool, &'static str> {
    let Some(raw) = headers.get("sec-fetch-site") else {
        return Ok(false);
    };
    let Ok(site) = raw.to_str() else {
        return Err("invalid Sec-Fetch-Site header");
    };
    let site = site.trim();
    if site.eq_ignore_ascii_case("same-origin") {
        Ok(true)
    } else if site.eq_ignore_ascii_case("none") {
        Ok(false)
    } else {
        Err("cross-site request refused")
    }
}

/// Returns whether `host` is a syntactically valid HTTP `Host` authority.
pub(crate) fn is_valid_host_authority(host: &str) -> bool {
    let trimmed = host.trim();
    !trimmed.is_empty()
        && !trimmed
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
        && split_authority(trimmed, 80).is_some()
}

/// Validates that a present `Origin` header matches the request `Host` authority and scheme
/// (enforcing scheme parity with `X-Forwarded-Proto` when present).
pub(crate) fn origin_matches_host(headers: &HeaderMap) -> bool {
    let Some(origin_header) = headers.get(header::ORIGIN) else {
        return false;
    };
    let Ok(origin) = origin_header.to_str() else {
        return false;
    };
    let Some((scheme, rest)) = origin.trim().split_once("://") else {
        return false;
    };
    let (origin_is_https, origin_default_port) = if scheme.eq_ignore_ascii_case("https") {
        (true, 443_u16)
    } else if scheme.eq_ignore_ascii_case("http") {
        (false, 80_u16)
    } else {
        return false;
    };
    let (origin_authority, trailing) = match rest.split_once('/') {
        Some((authority, tail)) => (authority, tail),
        None => (rest, ""),
    };
    if origin_authority.is_empty()
        || !trailing.is_empty()
        || origin_authority
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return false;
    }
    let request_is_https = match headers.get("x-forwarded-proto") {
        None => None,
        Some(raw) => {
            let Ok(text) = raw.to_str() else {
                return false;
            };
            let proto = text.split(',').next().unwrap_or("").trim();
            if proto.eq_ignore_ascii_case("https") {
                Some(true)
            } else if proto.eq_ignore_ascii_case("http") {
                Some(false)
            } else {
                return false;
            }
        }
    };
    if let Some(expected_https) = request_is_https
        && expected_https != origin_is_https
    {
        return false;
    }
    let host_default_port = match request_is_https {
        Some(true) => 443_u16,
        Some(false) => 80_u16,
        None => origin_default_port,
    };
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let host = host.trim();
    if host.is_empty() || host.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return false;
    }
    same_authority_with_ports(
        origin_authority,
        origin_default_port,
        host,
        host_default_port,
    )
}

/// Validates that a browser WebSocket upgrade's `Sec-Fetch-Site` and `Origin` headers match the
/// request `Host` and scheme (same-origin CSWSH protection). Non-browser clients omitting
/// `Origin` and `Sec-Fetch-Site` are allowed.
pub(crate) fn ws_origin_allowed(headers: &HeaderMap) -> bool {
    if sec_fetch_site_allowed(headers).is_err() {
        return false;
    }
    if !headers.contains_key(header::ORIGIN) {
        return true;
    }
    origin_matches_host(headers)
}

fn same_authority_with_ports(
    origin: &str,
    origin_default_port: u16,
    host: &str,
    host_default_port: u16,
) -> bool {
    let Some((o_host, o_port)) = split_authority(origin, origin_default_port) else {
        return false;
    };
    let Some((h_host, h_port)) = split_authority(host, host_default_port) else {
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
    let Some(tunnel_permit) = host.try_acquire_grpc_tunnel() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "active gRPC tunnel limit reached",
        )
            .into_response();
    };
    let upgrade_seat_grant = headers.get(BATTLE_SEAT_GRANT_HEADER).cloned();
    upgrade
        .read_buffer_size(FRAME_BYTES)
        .write_buffer_size(FRAME_BYTES)
        .max_write_buffer_size(MESSAGE_BYTES)
        .max_message_size(MESSAGE_BYTES)
        .max_frame_size(MESSAGE_BYTES)
        .on_upgrade(move |socket| async move {
            let _tunnel_permit = tunnel_permit;
            let Ok((admission, incoming)) =
                NativeIncoming::bounded(NonZeroUsize::new(1).expect("non-zero capacity"))
            else {
                return;
            };
            let Ok(conn_permit) = admission.try_reserve() else {
                return;
            };
            drop(admission);
            let service = BattleGrpcService::with_upgrade_seat_grant(
                Arc::downgrade(&host),
                upgrade_seat_grant,
            );
            let server_task = tokio::spawn(async move {
                let _ = serve_grpc(incoming, service).await;
            });
            let _ = conn_permit
                .accept_websocket_measured(socket, Arc::new(ConnectionMetrics::new(false)))
                .await;
            server_task.abort();
            let _ = server_task.await;
        })
}
