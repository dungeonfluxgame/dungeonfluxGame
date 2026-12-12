//! gRPC-over-WebSocket streaming for live battle views (`BattleService.WatchBattle`) and phone
//! hand views (`BattleService.WatchHand`) served over `df-rpc-bridge`.
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::{Arc, Weak};
use std::time::Duration;

use axum::Extension;
use axum::extract::{ConnectInfo, State, WebSocketUpgrade};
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

/// Maximum concurrent live gRPC-over-WebSocket tunnels per peer IP or seat grant bucket.
pub const MAX_ACTIVE_GRPC_TUNNELS_PER_KEY: usize = 8;

/// Maximum wall-clock lifetime of one live `/battle/grpc` WebSocket tunnel.
pub const MAX_GRPC_TUNNEL_LIFETIME: Duration = Duration::from_secs(3600);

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

    fn merged_headers(&self, metadata: &tonic::metadata::MetadataMap) -> HeaderMap {
        let mut headers = metadata.clone().into_headers();
        if let Some(grant) = &self.upgrade_seat_grant {
            headers.insert(
                HeaderName::from_static(BATTLE_SEAT_GRANT_HEADER),
                grant.clone(),
            );
        }
        headers
    }
}

fn host_error_status(error: BattleHostError) -> Status {
    match error {
        BattleHostError::UnknownLevel => Status::not_found("unknown battle level"),
        BattleHostError::NotStarted => Status::not_found("no active battle for this level"),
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
        let headers = self.merged_headers(request.metadata());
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
        host.seats()
            .check_telemetry_for_level(&headers, &level)
            .await
            .map_err(hand_error_status)?;
        let allow_spawn = host
            .seats()
            .check_host_for_level(&headers, &level)
            .await
            .is_ok();
        let mut rx = host.subscribe_state_version();
        let initial_version = *rx.borrow_and_update();
        let initial_shared = host
            .watch_battle_json(&level, initial_version, allow_spawn)
            .await
            .map_err(|error| match error {
                WatchJsonError::Host(host_err) => host_error_status(host_err),
                WatchJsonError::Serialize(ser_err) => {
                    Status::internal(format!("serialize battle view: {ser_err}"))
                }
            })?;
        let initial_bytes = initial_shared.len();
        let initial_event = BattleSnapshotEvent {
            version: initial_version,
            battle_view_json: initial_shared.as_ref().clone(),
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
            (
                Some(initial_event),
                false,
                rx,
                weak_host,
                level,
                headers,
                disconnect_guard,
            ),
            |(initial, terminated, mut rx, weak_host, level, headers, guard)| async move {
                if terminated {
                    return None;
                }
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
                    return Some((
                        Ok(event),
                        (None, false, rx, weak_host, level, headers, guard),
                    ));
                }
                if rx.changed().await.is_err() {
                    return None;
                }
                let version = *rx.borrow_and_update();
                let host = weak_host.upgrade()?;
                if let Err(error) = host
                    .seats()
                    .check_telemetry_for_level(&headers, &level)
                    .await
                {
                    return Some((
                        Err(hand_error_status(error)),
                        (None, true, rx, weak_host, level, headers, guard),
                    ));
                }
                let allow_spawn = host
                    .seats()
                    .check_host_for_level(&headers, &level)
                    .await
                    .is_ok();
                let item = match host.watch_battle_json(&level, version, allow_spawn).await {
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
                Some((item, (None, false, rx, weak_host, level, headers, guard)))
            },
        );
        Ok(RpcResponse::new(Box::pin(stream)))
    }

    async fn watch_hand(
        &self,
        request: Request<WatchHandRequest>,
    ) -> Result<RpcResponse<Self::WatchHandStream>, Status> {
        let headers = self.merged_headers(request.metadata());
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
        let initial_auth = match hero.as_deref() {
            Some(hero_id) => host.seats().check(&headers, &level, hero_id).await,
            None => {
                host.seats()
                    .check_telemetry_for_level(&headers, &level)
                    .await
            }
        };
        initial_auth.map_err(hand_error_status)?;
        let allow_spawn = host
            .seats()
            .check_host_for_level(&headers, &level)
            .await
            .is_ok();
        let initial_view = host
            .build_hand_view(&level, hero.clone(), allow_spawn)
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
        let initial_sent_json = initial_event.hand_view_json.clone();
        let stream = futures::stream::unfold(
            (
                Some(initial_event),
                false,
                initial_sent_json,
                rx,
                weak_host,
                level,
                hero,
                headers,
                disconnect_guard,
            ),
            |(
                initial,
                terminated,
                mut last_sent_json,
                mut rx,
                weak_host,
                level,
                hero,
                headers,
                guard,
            )| async move {
                if terminated {
                    return None;
                }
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
                        (
                            None,
                            false,
                            last_sent_json,
                            rx,
                            weak_host,
                            level,
                            hero,
                            headers,
                            guard,
                        ),
                    ));
                }
                loop {
                    if rx.changed().await.is_err() {
                        return None;
                    }
                    let version = *rx.borrow_and_update();
                    let host = weak_host.upgrade()?;
                    let auth = match hero.as_deref() {
                        Some(hero_id) => host.seats().check(&headers, &level, hero_id).await,
                        None => {
                            host.seats()
                                .check_telemetry_for_level(&headers, &level)
                                .await
                        }
                    };
                    if let Err(error) = auth {
                        return Some((
                            Err(hand_error_status(error)),
                            (
                                None,
                                true,
                                last_sent_json,
                                rx,
                                weak_host,
                                level,
                                hero,
                                headers,
                                guard,
                            ),
                        ));
                    }
                    let allow_spawn = host
                        .seats()
                        .check_host_for_level(&headers, &level)
                        .await
                        .is_ok();
                    let item = match host
                        .build_hand_view(&level, hero.clone(), allow_spawn)
                        .await
                    {
                        Ok(view) => {
                            let mut hand_view_json =
                                Vec::with_capacity(last_sent_json.len().max(1024));
                            match serde_json::to_writer(&mut hand_view_json, &view) {
                                Ok(()) => {
                                    // Byte deduplication: never resend identical snapshots on
                                    // unrelated ticks or idle levels.
                                    if hand_view_json == last_sent_json {
                                        continue;
                                    }
                                    last_sent_json.clone_from(&hand_view_json);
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
                    return Some((
                        item,
                        (
                            None,
                            false,
                            last_sent_json,
                            rx,
                            weak_host,
                            level,
                            hero,
                            headers,
                            guard,
                        ),
                    ));
                }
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
/// `"none"` (returning `Ok(false)`), refusing `"cross-site"` / `"same-site"`, duplicate headers,
/// non-ASCII bytes, or invalid values.
pub(crate) fn sec_fetch_site_allowed(headers: &HeaderMap) -> Result<bool, &'static str> {
    let mut values = headers.get_all("sec-fetch-site").iter();
    let Some(raw) = values.next() else {
        return Ok(false);
    };
    if values.next().is_some() {
        return Err("duplicate Sec-Fetch-Site header");
    }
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

/// Reads the rightmost `X-Forwarded-Proto` value across all header instances (the proxy-appended
/// edge value, never a client-spoofed leftmost entry). Returns `Err(())` on non-ASCII or unknown
/// protocol values (fail closed).
pub(crate) fn rightmost_forwarded_proto(headers: &HeaderMap) -> Result<Option<bool>, ()> {
    let mut last_proto: Option<&str> = None;
    for raw in headers.get_all("x-forwarded-proto") {
        let text = raw.to_str().map_err(|_| ())?;
        last_proto = Some(text.rsplit(',').next().unwrap_or("").trim());
    }
    let Some(proto) = last_proto else {
        return Ok(None);
    };
    if proto.eq_ignore_ascii_case("https") {
        Ok(Some(true))
    } else if proto.eq_ignore_ascii_case("http") {
        Ok(Some(false))
    } else {
        Err(())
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
/// (enforcing scheme parity with the rightmost `X-Forwarded-Proto` when present).
pub(crate) fn origin_matches_host(headers: &HeaderMap) -> bool {
    let mut origin_values = headers.get_all(header::ORIGIN).iter();
    let Some(origin_header) = origin_values.next() else {
        return false;
    };
    if origin_values.next().is_some() {
        return false;
    }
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
    if rest.is_empty()
        || rest
            .chars()
            .any(|ch| matches!(ch, '/' | '?' | '#' | '@') || ch.is_whitespace() || ch.is_control())
    {
        return false;
    }
    let origin_authority = rest;
    let Ok(request_is_https) = rightmost_forwarded_proto(headers) else {
        return false;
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
    let mut host_values = headers.get_all(header::HOST).iter();
    let Some(host_header) = host_values.next() else {
        return false;
    };
    if host_values.next().is_some() {
        return false;
    }
    let Ok(host) = host_header.to_str() else {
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

fn rightmost_forwarded_ip(headers: &HeaderMap) -> Option<IpAddr> {
    for value in headers.get_all("x-forwarded-for").iter().rev() {
        if let Ok(raw) = value.to_str() {
            for part in raw.split(',').rev() {
                if let Ok(ip) = part.trim().parse::<IpAddr>() {
                    return Some(ip);
                }
            }
        }
    }
    if let Some(raw) = headers
        .get("x-real-ip")
        .and_then(|value| value.to_str().ok())
        && let Ok(ip) = raw.trim().parse::<IpAddr>()
    {
        return Some(ip);
    }
    None
}

fn validated_peer_ip(headers: &HeaderMap, peer: Option<SocketAddr>) -> Option<IpAddr> {
    let peer_ip = peer?.ip();
    if peer_ip.is_loopback()
        && let Some(forwarded) = rightmost_forwarded_ip(headers)
    {
        return Some(forwarded);
    }
    Some(peer_ip)
}

fn tunnel_bucket_key(
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
    grant_verified: bool,
) -> String {
    if grant_verified {
        let mut grants = headers.get_all(BATTLE_SEAT_GRANT_HEADER).iter();
        if let (Some(first), None) = (grants.next(), grants.next())
            && let Ok(token) = first.to_str()
        {
            let mut parts = token.trim().split('.');
            if let (Some(ver), Some(seat), Some(hero)) = (parts.next(), parts.next(), parts.next())
            {
                return format!("grant:{ver}.{seat}.{hero}");
            }
        }
    }
    if let Some(ip) = validated_peer_ip(headers, peer) {
        return format!("ip:{ip}");
    }
    "anonymous".to_owned()
}

async fn authorize_and_bucket_tunnel(
    host: &BattleHost,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
) -> Result<String, ()> {
    if host.seats().check_telemetry(headers).await.is_err() {
        return Err(());
    }
    // Derive a grant-scoped bucket ONLY when `host.seats()` cryptographically enforces grants
    // (rejects empty headers). Unverified client headers (e.g. under `OpenSeats`) must never
    // partition rate-limit/concurrency buckets.
    let grant_verified = host
        .seats()
        .check_telemetry(&HeaderMap::new())
        .await
        .is_err();
    Ok(tunnel_bucket_key(headers, peer, grant_verified))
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
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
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
    let peer_addr = peer.map(|Extension(ConnectInfo(addr))| addr);
    let Ok(bucket_key) = authorize_and_bucket_tunnel(&host, &headers, peer_addr).await else {
        return (
            StatusCode::FORBIDDEN,
            "seat or display authorization required",
        )
            .into_response();
    };
    let Some(tunnel_permit) = host.try_acquire_grpc_tunnel_for(&bucket_key) else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "active gRPC tunnel limit reached",
        )
            .into_response();
    };
    let upgrade_seat_grant = if headers.get_all(BATTLE_SEAT_GRANT_HEADER).iter().count() == 1 {
        headers.get(BATTLE_SEAT_GRANT_HEADER).cloned()
    } else {
        None
    };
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
                if let Err(error) = serve_grpc(incoming, service).await {
                    df_observe::record_audit_line(
                        "BATTLE_GRPC",
                        format!("BATTLE_GRPC serve_ended error={error:?}"),
                    );
                }
            });
            match tokio::time::timeout(
                MAX_GRPC_TUNNEL_LIFETIME,
                conn_permit
                    .accept_websocket_measured(socket, Arc::new(ConnectionMetrics::new(false))),
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    df_observe::record_audit_line(
                        "BATTLE_GRPC",
                        format!("BATTLE_GRPC tunnel_failed error_kind={:?}", error.kind()),
                    );
                }
                Err(_) => {
                    df_observe::record_audit_line(
                        "BATTLE_GRPC",
                        format!(
                            "BATTLE_GRPC tunnel_expired max_lifetime_s={}",
                            MAX_GRPC_TUNNEL_LIFETIME.as_secs()
                        ),
                    );
                }
            }
            server_task.abort();
            // Joining an aborted background server task always yields `Cancelled` or `Ok`.
            let _ = server_task.await;
        })
}

#[cfg(test)]
mod bucket_tests {
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::time::Duration;

    use axum::http::{HeaderMap, HeaderValue};

    use super::{MAX_ACTIVE_GRPC_TUNNELS_PER_KEY, authorize_and_bucket_tunnel, tunnel_bucket_key};
    use crate::catalog::LevelCatalog;
    use crate::hand::seats::{
        BATTLE_SEAT_GRANT_HEADER, HeroSeats, OpenSeats, SignedBattleSeats, sign_battle_seat_grant,
    };
    use crate::routes::{BattleHost, BattleSettings};

    fn empty_host(seats: Arc<dyn HeroSeats>) -> (Arc<BattleHost>, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("catalog.json"),
            r#"{"version":1,"levels":[]}"#,
        )
        .expect("writes catalog");
        let catalog = LevelCatalog::load(dir.path()).expect("loads catalog");
        let settings = BattleSettings {
            assets_directory: dir.path().to_owned(),
            seed: 1,
            tick: Duration::from_secs(60),
            preset: None,
            party: None,
            replays_directory: dir.path().join("replays"),
        };
        let host = Arc::new(BattleHost::new(
            catalog,
            settings,
            dir.path().to_owned(),
            Vec::new(),
            seats,
        ));
        (host, dir)
    }

    #[tokio::test]
    async fn rotating_forged_grants_from_same_peer_cannot_bypass_per_peer_cap() {
        let (open_host, _dir_open) = empty_host(Arc::new(OpenSeats));
        let peer: SocketAddr = "198.51.100.25:44321".parse().expect("addr");

        let mut permits = Vec::new();
        for idx in 0..MAX_ACTIVE_GRPC_TUNNELS_PER_KEY {
            let mut headers = HeaderMap::new();
            headers.insert(
                BATTLE_SEAT_GRANT_HEADER,
                HeaderValue::from_str(&format!("v1.{idx}.forged-{idx}.9999999999.deadbeef"))
                    .expect("header"),
            );
            headers.insert(
                "x-forwarded-for",
                HeaderValue::from_str(&format!("203.0.113.{idx}")).expect("xff"),
            );
            let bucket = authorize_and_bucket_tunnel(&open_host, &headers, Some(peer))
                .await
                .expect("open seats allow");
            assert_eq!(bucket, "ip:198.51.100.25");
            permits.push(
                open_host
                    .try_acquire_grpc_tunnel_for(&bucket)
                    .expect("within per-peer limit"),
            );
        }

        // One more attempt with yet another forged grant and spoofed XFF still hits the same IP.
        let mut overflow = HeaderMap::new();
        overflow.insert(
            BATTLE_SEAT_GRANT_HEADER,
            HeaderValue::from_static("v1.999.forged-overflow.9999999999.deadbeef"),
        );
        overflow.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.200"));
        let bucket = authorize_and_bucket_tunnel(&open_host, &overflow, Some(peer))
            .await
            .expect("open seats allow");
        assert_eq!(bucket, "ip:198.51.100.25");
        assert!(
            open_host.try_acquire_grpc_tunnel_for(&bucket).is_none(),
            "rotating forged grants must not bypass per-IP tunnel cap"
        );
        drop(permits);

        // Under SignedBattleSeats, forged grants fail closed before bucketing, while verified
        // grants derive grant-scoped buckets.
        const SECRET: &str = "0123456789abcdef-grpc-bucket-secret";
        let (signed_host, _dir_signed) = empty_host(Arc::new(SignedBattleSeats::new(Some(SECRET))));
        assert!(
            authorize_and_bucket_tunnel(&signed_host, &overflow, Some(peer))
                .await
                .is_err()
        );
        let valid_grant =
            sign_battle_seat_grant(SECRET, 2, "hero-2", u64::MAX).expect("mints grant");
        let mut authed = HeaderMap::new();
        authed.insert(
            BATTLE_SEAT_GRANT_HEADER,
            HeaderValue::from_str(&valid_grant).expect("header"),
        );
        let verified_bucket = authorize_and_bucket_tunnel(&signed_host, &authed, Some(peer))
            .await
            .expect("verified grant");
        assert_eq!(verified_bucket, "grant:v2.2.hero-2");
    }

    #[test]
    fn tunnel_bucket_key_honors_forwarded_ip_only_for_loopback_peers() {
        let loopback: SocketAddr = "127.0.0.1:50000".parse().expect("addr");
        let mut xff = HeaderMap::new();
        xff.insert(
            "x-forwarded-for",
            HeaderValue::from_static("10.0.0.1, 203.0.113.77"),
        );
        assert_eq!(
            tunnel_bucket_key(&xff, Some(loopback), false),
            "ip:203.0.113.77"
        );
        // Without a peer SocketAddr, forwarded headers are untrusted and ignored.
        assert_eq!(tunnel_bucket_key(&xff, None, false), "anonymous");
    }
}
