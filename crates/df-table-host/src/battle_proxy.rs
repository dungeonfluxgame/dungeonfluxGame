//! Same-origin reverse proxy for `df-battle` HTTP and WebSocket (`/battle/grpc`) traffic.
//!
//! Real phones on LAN or behind an HTTPS tunnel connect to `df-table`'s player listener (one
//! origin, one port). Mounting this proxy on both the dev and player listeners lets the TV
//! (`/battle?level=...`) and every player phone (`/hand?level=...&hero=...`) load the 3D
//! battlefield, its WASM package (`/pkg/*`), assets (`/battle/*`), and live gRPC-over-WebSocket
//! stream (`/battle/grpc`) without ever reaching out to `127.0.0.1:7892`.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::watch;

use crate::battle_session::{
    BATTLE_ROLE_DISPLAY, BATTLE_ROLE_HOST, BATTLE_ROLE_SEAT, BATTLE_SEAT_GRANT_HEADER,
    parse_http_host_port,
};
use crate::seat::key::KeyHash;
use crate::state::{AppState, seat_key_from_headers};

const PROXY_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REQUEST_BODY_BYTES: usize = 256 * 1024;
const MAX_CHUNKED_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_RESPONSE_BODY_BYTES: usize = 64 * 1024 * 1024;
const MAX_UPGRADE_HEAD_BYTES: usize = 16 * 1024;
const MAX_IDLE_UPSTREAM_CONNS: usize = 16;
const MAX_UPSTREAM_POOL_HOSTS: usize = 8;
const UPSTREAM_IDLE_TTL: Duration = Duration::from_secs(30);
const STREAM_CHUNK_BYTES: usize = 32 * 1024;
pub(crate) const MAX_WS_PROXY_CONNECTIONS: usize = 64;
pub(crate) const MAX_BATTLE_WS_PER_PRINCIPAL: usize = 4;
const HTTP_SEAT_GRANT_TTL_MS: u64 = 5 * 60 * 1_000;
const WS_SEAT_GRANT_TTL_MS: u64 = 2 * 60 * 60 * 1_000;
const BATTLE_WS_MAX_LIFETIME: Duration = Duration::from_millis(WS_SEAT_GRANT_TTL_MS);
const BATTLE_WS_IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const BATTLE_WS_REVOCATION_POLL: Duration = Duration::from_secs(5);

type UpstreamHttpPool = HashMap<String, Vec<(TcpStream, Instant)>>;

static UPSTREAM_HTTP_POOL: OnceLock<Mutex<UpstreamHttpPool>> = OnceLock::new();

fn pop_idle_upstream(addr: &str) -> Option<TcpStream> {
    let pool = UPSTREAM_HTTP_POOL.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = pool.lock().unwrap_or_else(PoisonError::into_inner);
    let entries = guard.get_mut(addr)?;
    let now = Instant::now();
    entries.retain(|(_, stored)| now.saturating_duration_since(*stored) < UPSTREAM_IDLE_TTL);
    while let Some((stream, _)) = entries.pop() {
        let mut probe = [0_u8; 1];
        match stream.try_read(&mut probe) {
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Some(stream),
            // Discard half-closed (`Ok(0)`), unexpected buffered bytes, or errored sockets.
            _ => continue,
        }
    }
    None
}

fn return_idle_upstream(addr: &str, stream: TcpStream) {
    let pool = UPSTREAM_HTTP_POOL.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = pool.lock().unwrap_or_else(PoisonError::into_inner);
    let now = Instant::now();
    if guard.len() >= MAX_UPSTREAM_POOL_HOSTS && !guard.contains_key(addr) {
        guard.retain(|_, entries| {
            entries
                .retain(|(_, stored)| now.saturating_duration_since(*stored) < UPSTREAM_IDLE_TTL);
            !entries.is_empty()
        });
        if guard.len() >= MAX_UPSTREAM_POOL_HOSTS {
            return;
        }
    }
    let entries = guard.entry(addr.to_owned()).or_default();
    entries.retain(|(_, stored)| now.saturating_duration_since(*stored) < UPSTREAM_IDLE_TTL);
    if entries.len() < MAX_IDLE_UPSTREAM_CONNS {
        entries.push((stream, now));
    }
}

fn response_allows_keep_alive(headers: &HeaderMap) -> bool {
    !headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| {
            v.split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("close"))
        })
}

/// Routes mounted on both the dev and player listeners to proxy `df-battle` on the same origin.
pub(crate) fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/battle", get(proxy_battle_root))
        .route("/battle/", get(proxy_battle_root))
        .route("/hand", get(proxy_passthrough))
        .route("/pkg/{*file}", get(proxy_passthrough))
        .route("/battle/grpc", get(proxy_grpc_websocket))
        .route("/battle/{*rest}", any(proxy_passthrough))
        .with_state(state)
}

async fn proxy_battle_root(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let target = rewrite_target(request.uri().path(), request.uri().query(), true);
    forward_http(&state, request, target).await
}

async fn proxy_passthrough(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let target = rewrite_target(request.uri().path(), request.uri().query(), false);
    forward_http(&state, request, target).await
}

pub(crate) fn rewrite_target(path: &str, query: Option<&str>, map_root: bool) -> String {
    let mapped = if map_root { "/" } else { path };
    match query {
        Some(q) if !q.is_empty() => format!("{mapped}?{q}"),
        _ => mapped.to_owned(),
    }
}

#[cfg(test)]
pub(crate) fn ws_origin_allowed(headers: &HeaderMap) -> bool {
    ws_origin_allowed_for(headers, false, None)
}

fn single_header(
    headers: &HeaderMap,
    name: impl axum::http::header::AsHeaderName,
) -> Result<Option<&HeaderValue>, ()> {
    let mut values = headers.get_all(name).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(());
    }
    Ok(Some(first))
}

/// Validates WebSocket `Origin`, `Host`, `Sec-Fetch-Site`, and `X-Forwarded-Proto` headers.
///
/// Fails closed on duplicate or non-ASCII `Host`/`Origin`/`Sec-Fetch-Site`/`X-Forwarded-Proto`,
/// rejects path/query/fragment/userinfo in `Origin` or `Host`, reads only the rightmost
/// `X-Forwarded-Proto` entry when behind a trusted reverse proxy or loopback peer, and enforces
/// `https://` Origins whenever `require_https` is true (even if `X-Forwarded-Proto` is absent).
pub(crate) fn ws_origin_allowed_for(
    headers: &HeaderMap,
    require_https: bool,
    peer_ip: Option<IpAddr>,
) -> bool {
    // Reject duplicate Host, Origin, or Sec-Fetch-Site headers outright (fail closed).
    let Ok(host_opt) = single_header(headers, header::HOST) else {
        return false;
    };
    let Ok(site_opt) = single_header(headers, "sec-fetch-site") else {
        return false;
    };
    let Ok(origin_opt) = single_header(headers, header::ORIGIN) else {
        return false;
    };
    // Enforce Sec-Fetch-Site when sent by browsers: only same-origin or direct navigation (none).
    if let Some(site_header) = site_opt {
        let Ok(site) = site_header.to_str() else {
            return false;
        };
        if !matches!(site.trim(), "same-origin" | "none") {
            return false;
        }
    }
    let trust_forwarded = require_https || peer_ip.is_none_or(|ip| ip.is_loopback());
    let forwarded_https = if trust_forwarded {
        match crate::guard::rightmost_forwarded_proto_https(headers) {
            Ok(proto) => proto,
            Err(()) => return false,
        }
    } else {
        None
    };
    let expected_https = if require_https {
        Some(true)
    } else {
        forwarded_https
    };
    let Some(origin_header) = origin_opt else {
        return true;
    };
    let Ok(origin) = origin_header.to_str() else {
        return false;
    };
    let Some((scheme, rest)) = origin.trim().split_once("://") else {
        return false;
    };
    let origin_https = if scheme.eq_ignore_ascii_case("https") {
        true
    } else if scheme.eq_ignore_ascii_case("http") {
        false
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
    if let Some(request_https) = expected_https
        && origin_https != request_https
    {
        return false;
    }
    let origin_default_port = if origin_https { 443_u16 } else { 80_u16 };
    let Some(host_header) = host_opt else {
        return false;
    };
    let Ok(host_raw) = host_header.to_str() else {
        return false;
    };
    let host = host_raw.trim();
    if host.is_empty()
        || host
            .chars()
            .any(|ch| matches!(ch, '/' | '?' | '#' | '@') || ch.is_whitespace() || ch.is_control())
    {
        return false;
    }
    same_authority(rest, host, origin_default_port, expected_https)
}

fn same_authority(
    origin: &str,
    host: &str,
    origin_default_port: u16,
    forwarded_https: Option<bool>,
) -> bool {
    let Some((o_host, o_port_opt)) = split_authority_opt(origin) else {
        return false;
    };
    let Some((h_host, h_port_opt)) = split_authority_opt(host) else {
        return false;
    };
    if !o_host.eq_ignore_ascii_case(h_host) {
        return false;
    }
    let o_port = o_port_opt.unwrap_or(origin_default_port);
    match forwarded_https {
        Some(request_https) => {
            let h_default = if request_https { 443_u16 } else { 80_u16 };
            o_port == h_port_opt.unwrap_or(h_default)
        }
        None => match h_port_opt {
            Some(h_port) => o_port == h_port,
            // When Host omits an explicit port and no X-Forwarded-Proto was supplied, only the
            // Origin scheme's own default port matches (preventing http://host:443 vs host).
            None => o_port == origin_default_port,
        },
    }
}

fn split_authority_opt(authority: &str) -> Option<(&str, Option<u16>)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (addr, after) = rest.split_once(']')?;
        if addr.is_empty() {
            return None;
        }
        let port = match after {
            "" => None,
            _ => Some(after.strip_prefix(':')?.parse::<u16>().ok()?),
        };
        return Some((addr, port));
    }
    if let Some((host, port_str)) = authority.rsplit_once(':') {
        if host.is_empty() {
            return None;
        }
        let port = port_str.parse::<u16>().ok()?;
        Some((host, Some(port)))
    } else if !authority.is_empty() {
        Some((authority, None))
    } else {
        None
    }
}

fn build_upstream_ws_head(
    target: &str,
    addr: &str,
    headers: &HeaderMap,
    seat_grant: Option<&str>,
) -> String {
    let mut req_head =
        format!("GET {target} HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\n");
    for name in [
        header::CONNECTION,
        header::UPGRADE,
        header::SEC_WEBSOCKET_KEY,
        header::SEC_WEBSOCKET_VERSION,
        header::SEC_WEBSOCKET_PROTOCOL,
        header::SEC_WEBSOCKET_EXTENSIONS,
    ] {
        if let Some(value) = headers.get(&name)
            && let Ok(text) = value.to_str()
        {
            req_head.push_str(name.as_str());
            req_head.push_str(": ");
            req_head.push_str(text);
            req_head.push_str("\r\n");
        }
    }
    // Never forward raw seat keys, display tokens, cookies, or client-supplied battle grants
    // upstream; inject only the freshly server-minted short-lived battle seat grant.
    if let Some(grant) = seat_grant {
        req_head.push_str(BATTLE_SEAT_GRANT_HEADER);
        req_head.push_str(": ");
        req_head.push_str(grant);
        req_head.push_str("\r\n");
    }
    req_head.push_str("\r\n");
    req_head
}

fn build_upstream_http_head(
    method: &Method,
    target: &str,
    addr: &str,
    body_len: usize,
    headers: &HeaderMap,
    seat_grant: Option<&str>,
) -> String {
    let mut head =
        format!("{method} {target} HTTP/1.1\r\nHost: {addr}\r\nConnection: keep-alive\r\n");
    if *method == Method::POST {
        head.push_str(&format!("Content-Length: {body_len}\r\n"));
    }
    for name in [
        header::CONTENT_TYPE,
        header::ACCEPT,
        header::ACCEPT_ENCODING,
        header::RANGE,
        header::IF_NONE_MATCH,
    ] {
        if let Some(value) = headers.get(&name)
            && let Ok(text) = value.to_str()
        {
            head.push_str(name.as_str());
            head.push_str(": ");
            head.push_str(text);
            head.push_str("\r\n");
        }
    }
    // Never forward raw seat keys, display tokens, cookies, or client-supplied battle grants
    // upstream; inject only the freshly server-minted short-lived battle seat grant.
    if let Some(grant) = seat_grant {
        head.push_str(BATTLE_SEAT_GRANT_HEADER);
        req_push_value(&mut head, grant);
    }
    head.push_str("\r\n");
    head
}

fn req_push_value(head: &mut String, value: &str) {
    head.push_str(": ");
    head.push_str(value);
    head.push_str("\r\n");
}

async fn is_seat_withheld(state: &AppState, seat: u64) -> bool {
    let Ok(engine) = state.engine() else {
        return false;
    };
    crate::seat::table::withheld_gate(engine, seat, false)
        .await
        .is_err()
}

async fn reject_if_seat_withheld(state: &AppState, seat: u64) -> Result<(), Box<Response>> {
    if is_seat_withheld(state, seat).await {
        return Err(Box::new(battle_reject(
            "seat_withheld",
            "This seat is currently held or revoked.".to_owned(),
        )));
    }
    Ok(())
}

async fn resolve_seated_battle_hero(
    state: &AppState,
    headers: &HeaderMap,
) -> Option<(u64, String)> {
    let seat = state.seat_of_headers(headers).await?;
    if is_seat_withheld(state, seat).await {
        return None;
    }
    let status = state.battle_session().status();
    if !status.active {
        return None;
    }
    let hero = status.seat_actors.get(&seat)?.clone();
    Some((seat, hero))
}

async fn seat_and_hash_of_headers(state: &AppState, headers: &HeaderMap) -> Option<(u64, KeyHash)> {
    let raw_key = seat_key_from_headers(headers)?;
    if !df_playground::seat::wire::is_seat_key(raw_key) {
        return None;
    }
    let hash = KeyHash::of(raw_key);
    let mut open = state.seats().open().await.ok()?;
    let seat = open.books().seat_of(&hash).map(|record| record.seat)?;
    Some((seat, hash))
}

#[derive(Debug, Clone)]
enum BattleWsAuth {
    Display {
        level: String,
    },
    Seat {
        seat: u64,
        key_hash: KeyHash,
        mapped_hero: Option<String>,
        level: String,
    },
}

async fn authorize_battle_ws(
    state: &AppState,
    headers: &HeaderMap,
    peer_ip: Option<IpAddr>,
) -> Result<(BattleWsAuth, (u64, String), String), Box<Response>> {
    let status = state.battle_session().status();
    if state.has_valid_display_token(headers) {
        let Some(active_level) = status.battle.as_ref().map(|b| b.level.clone()) else {
            return Err(Box::new(
                (StatusCode::CONFLICT, "no active battle session is running").into_response(),
            ));
        };
        let ip = crate::guard::client_ip_for_peer(peer_ip, headers)
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "local".to_owned());
        return Ok((
            BattleWsAuth::Display {
                level: active_level,
            },
            (0, BATTLE_ROLE_DISPLAY.to_owned()),
            format!("display:{ip}"),
        ));
    }
    if let Some((seat, key_hash)) = seat_and_hash_of_headers(state, headers).await {
        if is_seat_withheld(state, seat).await {
            return Err(Box::new(
                (
                    StatusCode::FORBIDDEN,
                    "seat is currently held or revoked for battle websocket",
                )
                    .into_response(),
            ));
        }
        let Some(active_level) = status.battle.as_ref().map(|b| b.level.clone()) else {
            return Err(Box::new(
                (StatusCode::CONFLICT, "no active battle session is running").into_response(),
            ));
        };
        let mapped_hero = status.seat_actors.get(&seat).cloned();
        let role = mapped_hero
            .clone()
            .unwrap_or_else(|| BATTLE_ROLE_SEAT.to_owned());
        return Ok((
            BattleWsAuth::Seat {
                seat,
                key_hash,
                mapped_hero,
                level: active_level,
            },
            (seat, role),
            format!("seat:{seat}"),
        ));
    }
    Err(Box::new(
        (
            StatusCode::FORBIDDEN,
            "valid seat key or display token required for battle websocket",
        )
            .into_response(),
    ))
}

async fn is_battle_ws_still_authorized(state: &AppState, auth: &BattleWsAuth) -> bool {
    let status = state.battle_session().status();
    let Some(active_level) = status.battle.as_ref().map(|b| b.level.as_str()) else {
        return false;
    };
    match auth {
        BattleWsAuth::Display { level } => active_level == level.as_str(),
        BattleWsAuth::Seat {
            seat,
            key_hash,
            mapped_hero,
            level,
        } => {
            if active_level != level.as_str() {
                return false;
            }
            let Ok(mut open) = state.seats().open().await else {
                return false;
            };
            if open.books().seat_of(key_hash).map(|r| r.seat) != Some(*seat) {
                return false;
            }
            if is_seat_withheld(state, *seat).await {
                return false;
            }
            if let Some(expected_hero) = mapped_hero {
                return status.seat_actors.get(seat) == Some(expected_hero);
            }
            true
        }
    }
}

async fn watch_battle_ws_revocation(
    state: Arc<AppState>,
    auth: BattleWsAuth,
    mut changes_rx: watch::Receiver<u64>,
) {
    loop {
        if !is_battle_ws_still_authorized(&state, &auth).await {
            break;
        }
        tokio::select! {
            changed = changes_rx.changed() => {
                if changed.is_err() {
                    break;
                }
                let _ = *changes_rx.borrow_and_update();
            }
            () = tokio::time::sleep(BATTLE_WS_REVOCATION_POLL) => {}
        }
    }
}

async fn copy_bidirectional_with_idle<A, B>(a: &mut A, b: &mut B, idle_timeout: Duration)
where
    A: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    B: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut a_buf = [0_u8; 8192];
    let mut b_buf = [0_u8; 8192];
    let idle = tokio::time::sleep(idle_timeout);
    tokio::pin!(idle);
    loop {
        tokio::select! {
            () = &mut idle => break,
            res = a.read(&mut a_buf) => match res {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    idle.as_mut().reset(tokio::time::Instant::now() + idle_timeout);
                    if !matches!(
                        tokio::time::timeout(PROXY_TIMEOUT, b.write_all(&a_buf[..n])).await,
                        Ok(Ok(()))
                    ) {
                        break;
                    }
                }
            },
            res = b.read(&mut b_buf) => match res {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    idle.as_mut().reset(tokio::time::Instant::now() + idle_timeout);
                    if !matches!(
                        tokio::time::timeout(PROXY_TIMEOUT, a.write_all(&b_buf[..n])).await,
                        Ok(Ok(()))
                    ) {
                        break;
                    }
                }
            },
        }
    }
    let _ = a.shutdown().await;
    let _ = b.shutdown().await;
}

async fn proxy_grpc_websocket(
    State(state): State<Arc<AppState>>,
    mut request: Request,
) -> Response {
    let peer_ip = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| addr.ip());
    // Strip any client-supplied battle seat grant header before further processing.
    request.headers_mut().remove(BATTLE_SEAT_GRANT_HEADER);
    if !ws_origin_allowed_for(request.headers(), state.audience_is_https(), peer_ip) {
        state
            .record_line("BATTLE proxy_refused route=grpc cause=cross_origin_websocket".to_owned());
        return (
            StatusCode::FORBIDDEN,
            "cross-origin websocket upgrade refused",
        )
            .into_response();
    }
    // Require valid seat key or display token BEFORE acquiring any tunnel concurrency slot.
    let (ws_auth, (grant_seat, grant_role), principal_key) =
        match authorize_battle_ws(&state, request.headers(), peer_ip).await {
            Ok(authorized) => authorized,
            Err(response) => {
                state.record_line(
                    "BATTLE proxy_refused route=grpc cause=unauthenticated".to_owned(),
                );
                return *response;
            }
        };
    let Some(principal_guard) = state
        .battle_ws_principal_limiter()
        .try_acquire(principal_key)
    else {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "too many active battle websocket streams for this client",
        )
            .into_response();
    };
    let Ok(permit) = Arc::clone(state.battle_ws_permits()).try_acquire_owned() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "too many active battle websocket streams",
        )
            .into_response();
    };
    let upstream_url = state.battle_session().upstream_url();
    let Ok((host, port)) = parse_http_host_port(&upstream_url) else {
        state.record_line("BATTLE proxy_error route=grpc cause=invalid_upstream_url".to_owned());
        return (StatusCode::BAD_GATEWAY, "battle service unavailable").into_response();
    };
    let addr = format!("{host}:{port}");
    let target = rewrite_target(request.uri().path(), request.uri().query(), false);

    let Some(seat_grant) =
        state
            .battle_session()
            .mint_seat_grant(grant_seat, &grant_role, WS_SEAT_GRANT_TTL_MS)
    else {
        return (StatusCode::CONFLICT, "no active battle session is running").into_response();
    };

    let mut upstream = match tokio::time::timeout(PROXY_TIMEOUT, TcpStream::connect(&addr)).await {
        Ok(Ok(stream)) => stream,
        Ok(Err(error)) => {
            state.record_line(format!(
                "BATTLE proxy_error route=grpc addr={addr} cause=unreachable detail={error}"
            ));
            return (StatusCode::BAD_GATEWAY, "battle service unavailable").into_response();
        }
        Err(_) => {
            state.record_line(format!(
                "BATTLE proxy_error route=grpc addr={addr} cause=connect_timeout"
            ));
            return (StatusCode::GATEWAY_TIMEOUT, "battle service timed out").into_response();
        }
    };

    let req_head = build_upstream_ws_head(&target, &addr, request.headers(), Some(&seat_grant));

    if let Err(error) = upstream.write_all(req_head.as_bytes()).await {
        state.record_line(format!(
            "BATTLE proxy_error route=grpc addr={addr} cause=upgrade_write detail={error}"
        ));
        return (StatusCode::BAD_GATEWAY, "battle service unavailable").into_response();
    }

    let (status, resp_headers, leftover) =
        match tokio::time::timeout(PROXY_TIMEOUT, read_response_head(&mut upstream)).await {
            Ok(Ok(parsed)) => parsed,
            Ok(Err(message)) => {
                state.record_line(format!(
                    "BATTLE proxy_error route=grpc addr={addr} cause=upgrade_read detail={message}"
                ));
                return (StatusCode::BAD_GATEWAY, "battle service unavailable").into_response();
            }
            Err(_) => {
                state.record_line(format!(
                    "BATTLE proxy_error route=grpc addr={addr} cause=upgrade_timeout"
                ));
                return (StatusCode::GATEWAY_TIMEOUT, "battle service timed out").into_response();
            }
        };

    if status != StatusCode::SWITCHING_PROTOCOLS {
        let mut response = Response::builder().status(status);
        for (name, value) in &resp_headers {
            response = response.header(name, value);
        }
        return response
            .body(Body::from(leftover))
            .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response());
    }

    let changes_rx = state.watch_changes();
    let state_for_task = Arc::clone(&state);
    let on_upgrade = hyper::upgrade::on(&mut request);
    tokio::spawn(async move {
        let _permit = permit;
        let _principal_guard = principal_guard;
        let Ok(upgraded) = on_upgrade.await else {
            return;
        };
        let mut client = TokioIo::new(upgraded);
        if !leftover.is_empty() && client.write_all(&leftover).await.is_err() {
            return;
        }
        tokio::select! {
            () = copy_bidirectional_with_idle(
                &mut client,
                &mut upstream,
                BATTLE_WS_IDLE_TIMEOUT,
            ) => {}
            () = tokio::time::sleep(BATTLE_WS_MAX_LIFETIME) => {}
            () = watch_battle_ws_revocation(state_for_task, ws_auth, changes_rx) => {}
        }
        let _ = client.shutdown().await;
        let _ = upstream.shutdown().await;
    });

    let mut builder = Response::builder().status(StatusCode::SWITCHING_PROTOCOLS);
    for (name, value) in &resp_headers {
        builder = builder.header(name, value);
    }
    builder
        .body(Body::empty())
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

async fn forward_http(state: &AppState, request: Request, target: String) -> Response {
    let upstream_url = state.battle_session().upstream_url();
    let Ok((host, port)) = parse_http_host_port(&upstream_url) else {
        state.record_line("BATTLE proxy_error route=http cause=invalid_upstream_url".to_owned());
        return (StatusCode::BAD_GATEWAY, "battle service unavailable").into_response();
    };
    let addr = format!("{host}:{port}");
    let method = request.method().clone();
    if !matches!(method, Method::GET | Method::POST | Method::HEAD) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    if has_dot_dot_segment(&target) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if is_internal_host_battle_path(&target) {
        return battle_reject(
            "host_internal_route",
            "Internal host battle routes are not accessible through the proxy.".to_owned(),
        );
    }

    // Strip any client-supplied battle seat grant header before authorization and forwarding.
    let mut headers = request.headers().clone();
    headers.remove(BATTLE_SEAT_GRANT_HEADER);

    let mut authorized_seat_hero: Option<(u64, String)> = None;

    // Authenticate headers BEFORE buffering the request body so unauthenticated callers can never
    // force memory allocation on POST/GET routes.
    if matches!(method, Method::GET | Method::HEAD) {
        if is_hand_path(&target) {
            if let Some(hero_param) = hand_view_hero_query(&target) {
                let requested_hero = match hero_param {
                    Ok(hero) => hero,
                    Err(()) => {
                        return (StatusCode::BAD_REQUEST, "invalid hero query parameter")
                            .into_response();
                    }
                };
                match enforce_seat_hero_ownership_for(state, &headers, Some(&requested_hero)).await
                {
                    Ok(pair) => authorized_seat_hero = Some(pair),
                    Err(response) => return *response,
                }
            } else {
                match enforce_hand_unscoped_auth(state, &headers).await {
                    Ok(pair) => authorized_seat_hero = Some(pair),
                    Err(response) => return *response,
                }
            }
        } else if is_battle_state_read_path(&target) {
            match enforce_battle_read_auth(state, &headers).await {
                Ok(pair) => authorized_seat_hero = Some(pair),
                Err(response) => return *response,
            }
        }
    }

    // Enforce header-level authorization on EVERY mutating battle POST BEFORE buffering body:
    // - hand actions pre-verify a valid seated hero mapping (then verify body hero after read);
    // - battle telemetry logs (`/battle/{vfx,audio,finisher}-log/*`) mint `*display` ONLY for
    //   display-token callers, `*host` for the host seat, and `<hero>` / `*seat` for normal
    //   seated phones (never granting `*display` privilege to phones);
    // - other mutating POSTs (such as gauntlet wave advancement) require a seated player (and
    //   fail closed to the assigned host seat for gauntlet routes).
    let is_hand_post = method == Method::POST && is_hand_action_path(&target);
    if method == Method::POST {
        if is_hand_post {
            if let Err(response) = precheck_seat_battle_hero(state, &headers).await {
                return *response;
            }
        } else if is_telemetry_log_path(&target) {
            match enforce_telemetry_log_auth(state, &headers).await {
                Ok(pair) => authorized_seat_hero = Some(pair),
                Err(response) => return *response,
            }
        } else {
            let is_gauntlet = is_gauntlet_action_path(&target);
            match enforce_seated_battle_post(state, &headers, is_gauntlet).await {
                Ok(seat) => {
                    if is_gauntlet {
                        authorized_seat_hero = Some((seat, BATTLE_ROLE_HOST.to_owned()));
                    } else {
                        let role = seated_hero_or_seat_role(state, seat);
                        authorized_seat_hero = Some((seat, role));
                    }
                }
                Err(response) => return *response,
            }
        }
    }

    if !state.battle_session().status().active {
        return (StatusCode::CONFLICT, "no active battle session is running").into_response();
    }

    let body_bytes = match to_bytes(request.into_body(), MAX_REQUEST_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    };

    if is_hand_post {
        match enforce_seat_hero_ownership(state, &headers, &body_bytes).await {
            Ok(pair) => authorized_seat_hero = Some(pair),
            Err(response) => return *response,
        }
    }

    if authorized_seat_hero.is_none() {
        authorized_seat_hero = resolve_seated_battle_hero(state, &headers).await;
    }
    let seat_grant = if let Some((seat, hero)) = authorized_seat_hero {
        let Some(grant) =
            state
                .battle_session()
                .mint_seat_grant(seat, &hero, HTTP_SEAT_GRANT_TTL_MS)
        else {
            return (StatusCode::CONFLICT, "no active battle session is running").into_response();
        };
        Some(grant)
    } else {
        None
    };

    let head = build_upstream_http_head(
        &method,
        &target,
        &addr,
        body_bytes.len(),
        &headers,
        seat_grant.as_deref(),
    );

    let idempotent_reuse = matches!(method, Method::GET | Method::HEAD);
    let send_and_read_head = async {
        // Reuse a pooled keep-alive connection and fall through to redial ONLY for idempotent
        // GET/HEAD requests; non-idempotent POSTs always dial a fresh socket so a response error
        // after upstream execution can never silently re-execute a mutation.
        if idempotent_reuse && let Some(mut pooled) = pop_idle_upstream(&addr) {
            let sent = async {
                pooled.write_all(head.as_bytes()).await?;
                if !body_bytes.is_empty() {
                    pooled.write_all(&body_bytes).await?;
                }
                Ok::<(), std::io::Error>(())
            }
            .await;
            if sent.is_ok()
                && let Ok((status, resp_headers, leftover)) = read_response_head(&mut pooled).await
            {
                return Ok::<_, String>((pooled, status, resp_headers, leftover));
            }
        }
        let mut stream = TcpStream::connect(&addr)
            .await
            .map_err(|error| format!("df-battle unreachable at {addr}: {error}"))?;
        let _ = stream.set_nodelay(true);
        stream
            .write_all(head.as_bytes())
            .await
            .map_err(|error| error.to_string())?;
        if !body_bytes.is_empty() {
            stream
                .write_all(&body_bytes)
                .await
                .map_err(|error| error.to_string())?;
        }
        let (status, resp_headers, leftover) = read_response_head(&mut stream).await?;
        Ok::<_, String>((stream, status, resp_headers, leftover))
    };

    match tokio::time::timeout(PROXY_TIMEOUT, send_and_read_head).await {
        Ok(Ok((stream, status, resp_headers, leftover))) => {
            let is_chunked = resp_headers
                .get(header::TRANSFER_ENCODING)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
            let content_length = resp_headers
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<usize>().ok());
            let keep_alive = response_allows_keep_alive(&resp_headers);
            if content_length.is_some_and(|len| len > MAX_RESPONSE_BODY_BYTES) {
                state.record_line(format!(
                    "BATTLE proxy_error route=http addr={addr} detail=response_exceeded_limit"
                ));
                return (StatusCode::BAD_GATEWAY, "battle service unavailable").into_response();
            }
            let bodyless = method == Method::HEAD
                || status == StatusCode::NO_CONTENT
                || status == StatusCode::NOT_MODIFIED
                || status.is_informational()
                || (!is_chunked && content_length == Some(0));
            let body = if bodyless {
                if keep_alive && leftover.is_empty() {
                    return_idle_upstream(&addr, stream);
                }
                Body::empty()
            } else if is_chunked {
                stream_chunked_upstream_body(addr.clone(), stream, leftover, keep_alive)
            } else {
                stream_upstream_body(addr.clone(), stream, leftover, content_length, keep_alive)
            };
            let mut builder = Response::builder().status(status);
            for (name, value) in &resp_headers {
                if !is_hop_by_hop(name) {
                    builder = builder.header(name, value);
                }
            }
            let mut response = builder
                .body(body)
                .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response());
            let csp = crate::player::gameplay_csp_for_request(&headers, state.audience_is_https());
            crate::player::enforce_response_csp(response.headers_mut(), csp);
            response
        }
        Ok(Err(message)) => {
            state.record_line(format!(
                "BATTLE proxy_error route=http addr={addr} detail={message}"
            ));
            (StatusCode::BAD_GATEWAY, "battle service unavailable").into_response()
        }
        Err(_) => {
            state.record_line(format!(
                "BATTLE proxy_error route=http addr={addr} cause=timeout"
            ));
            (StatusCode::GATEWAY_TIMEOUT, "battle service timed out").into_response()
        }
    }
}

fn stream_chunked_upstream_body(
    addr: String,
    stream: TcpStream,
    leftover: Vec<u8>,
    keep_alive: bool,
) -> Body {
    enum Phase {
        SizeLine,
        ChunkData { remaining: usize },
        ChunkCrLf,
        Trailers,
        Done,
    }
    struct ChunkState {
        addr: String,
        stream: Option<TcpStream>,
        buf: Vec<u8>,
        scratch: Vec<u8>,
        total_bytes: usize,
        keep_alive: bool,
        phase: Phase,
    }
    let initial = ChunkState {
        addr,
        stream: Some(stream),
        buf: leftover,
        scratch: vec![0_u8; STREAM_CHUNK_BYTES],
        total_bytes: 0,
        keep_alive,
        phase: Phase::SizeLine,
    };
    let byte_stream = futures::stream::unfold(initial, |mut state| async move {
        loop {
            match state.phase {
                Phase::Done => return None,
                Phase::SizeLine => {
                    if let Some(pos) = state.buf.windows(2).position(|w| w == b"\r\n") {
                        let line = match std::str::from_utf8(&state.buf[..pos]) {
                            Ok(s) => s,
                            Err(error) => {
                                state.phase = Phase::Done;
                                return Some((
                                    Err(std::io::Error::new(
                                        std::io::ErrorKind::InvalidData,
                                        error.to_string(),
                                    )),
                                    state,
                                ));
                            }
                        };
                        let size_text = line.split(';').next().unwrap_or("").trim();
                        let size = match usize::from_str_radix(size_text, 16) {
                            Ok(size) => size,
                            Err(_) => {
                                state.phase = Phase::Done;
                                return Some((
                                    Err(std::io::Error::new(
                                        std::io::ErrorKind::InvalidData,
                                        format!("invalid chunk size: {size_text}"),
                                    )),
                                    state,
                                ));
                            }
                        };
                        state.buf.drain(..pos + 2);
                        if size == 0 {
                            state.phase = Phase::Trailers;
                        } else {
                            state.phase = Phase::ChunkData { remaining: size };
                        }
                        continue;
                    }
                    if state.buf.len() > MAX_UPGRADE_HEAD_BYTES {
                        state.phase = Phase::Done;
                        return Some((
                            Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "chunked size line exceeded limit",
                            )),
                            state,
                        ));
                    }
                }
                Phase::ChunkData { remaining } => {
                    if !state.buf.is_empty() {
                        let take = remaining.min(state.buf.len());
                        if state.total_bytes.saturating_add(take) > MAX_CHUNKED_RESPONSE_BYTES {
                            state.phase = Phase::Done;
                            return Some((
                                Err(std::io::Error::other(
                                    "chunked upstream response exceeded proxy limit",
                                )),
                                state,
                            ));
                        }
                        let chunk = Bytes::copy_from_slice(&state.buf[..take]);
                        state.buf.drain(..take);
                        state.total_bytes = state.total_bytes.saturating_add(take);
                        let left = remaining - take;
                        state.phase = if left == 0 {
                            Phase::ChunkCrLf
                        } else {
                            Phase::ChunkData { remaining: left }
                        };
                        return Some((Ok(chunk), state));
                    }
                }
                Phase::ChunkCrLf => {
                    if state.buf.len() >= 2 {
                        if &state.buf[..2] != b"\r\n" {
                            state.phase = Phase::Done;
                            return Some((
                                Err(std::io::Error::new(
                                    std::io::ErrorKind::InvalidData,
                                    "invalid chunk terminator",
                                )),
                                state,
                            ));
                        }
                        state.buf.drain(..2);
                        state.phase = Phase::SizeLine;
                        continue;
                    }
                }
                Phase::Trailers => {
                    let done = if state.buf.starts_with(b"\r\n") {
                        state.buf.drain(..2);
                        true
                    } else if let Some(pos) = state.buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        state.buf.drain(..pos + 4);
                        true
                    } else {
                        false
                    };
                    if done {
                        state.phase = Phase::Done;
                        if state.keep_alive
                            && state.buf.is_empty()
                            && let Some(stream) = state.stream.take()
                        {
                            return_idle_upstream(&state.addr, stream);
                        }
                        return None;
                    }
                    if state.buf.len() > MAX_UPGRADE_HEAD_BYTES {
                        state.phase = Phase::Done;
                        return Some((
                            Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "chunked trailers exceeded limit",
                            )),
                            state,
                        ));
                    }
                }
            }
            let stream = state.stream.as_mut()?;
            match tokio::time::timeout(PROXY_TIMEOUT, stream.read(&mut state.scratch)).await {
                Ok(Ok(0)) => {
                    let was_trailers = matches!(state.phase, Phase::Trailers);
                    state.phase = Phase::Done;
                    if was_trailers {
                        return None;
                    }
                    return Some((
                        Err(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "truncated chunked body from df-battle",
                        )),
                        state,
                    ));
                }
                Ok(Ok(n)) => {
                    if state
                        .total_bytes
                        .saturating_add(state.buf.len())
                        .saturating_add(n)
                        > MAX_CHUNKED_RESPONSE_BYTES.saturating_add(MAX_UPGRADE_HEAD_BYTES)
                    {
                        state.phase = Phase::Done;
                        return Some((
                            Err(std::io::Error::other(
                                "chunked upstream response exceeded proxy limit",
                            )),
                            state,
                        ));
                    }
                    state.buf.extend_from_slice(&state.scratch[..n]);
                }
                Ok(Err(error)) => {
                    state.phase = Phase::Done;
                    return Some((Err(error), state));
                }
                Err(_) => {
                    state.phase = Phase::Done;
                    return Some((
                        Err(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            "upstream response timed out",
                        )),
                        state,
                    ));
                }
            }
        }
    });
    Body::from_stream(byte_stream)
}

fn stream_upstream_body(
    addr: String,
    stream: TcpStream,
    leftover: Vec<u8>,
    content_length: Option<usize>,
    keep_alive: bool,
) -> Body {
    struct StreamState {
        addr: String,
        stream: Option<TcpStream>,
        leftover: Option<Vec<u8>>,
        scratch: Vec<u8>,
        sent: usize,
        limit: usize,
        known_len: bool,
        keep_alive: bool,
        done: bool,
    }
    let limit = content_length.map_or(MAX_RESPONSE_BODY_BYTES, |len| {
        len.min(MAX_RESPONSE_BODY_BYTES)
    });
    let initial = StreamState {
        addr,
        stream: Some(stream),
        leftover: if leftover.is_empty() {
            None
        } else {
            Some(leftover)
        },
        scratch: vec![0_u8; STREAM_CHUNK_BYTES],
        sent: 0,
        limit,
        known_len: content_length.is_some(),
        keep_alive: keep_alive && content_length.is_some(),
        done: false,
    };
    let byte_stream = futures::stream::unfold(initial, |mut state| async move {
        if state.done {
            return None;
        }
        if let Some(mut chunk) = state.leftover.take() {
            let extra_bytes = chunk.len() > state.limit;
            if extra_bytes {
                if state.known_len {
                    chunk.truncate(state.limit);
                    state.keep_alive = false;
                } else {
                    state.done = true;
                    return Some((
                        Err(std::io::Error::other(
                            "upstream response exceeded proxy limit",
                        )),
                        state,
                    ));
                }
            }
            state.sent = state.sent.saturating_add(chunk.len());
            if state.known_len && state.sent >= state.limit {
                state.done = true;
                if state.keep_alive
                    && let Some(stream) = state.stream.take()
                {
                    return_idle_upstream(&state.addr, stream);
                }
            }
            return Some((Ok(Bytes::from(chunk)), state));
        }
        if state.known_len && state.sent >= state.limit {
            state.done = true;
            if state.keep_alive
                && let Some(stream) = state.stream.take()
            {
                return_idle_upstream(&state.addr, stream);
            }
            return None;
        }
        let remaining = state.limit.saturating_sub(state.sent);
        let stream = state.stream.as_mut()?;
        if remaining == 0 {
            let mut probe = [0_u8; 1];
            state.done = true;
            return match tokio::time::timeout(PROXY_TIMEOUT, stream.read(&mut probe)).await {
                Ok(Ok(0)) => None,
                Ok(Ok(_)) => Some((
                    Err(std::io::Error::other(
                        "upstream response exceeded proxy limit",
                    )),
                    state,
                )),
                Ok(Err(error)) => Some((Err(error), state)),
                Err(_) => Some((
                    Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "upstream response timed out",
                    )),
                    state,
                )),
            };
        }
        let to_read = state.scratch.len().min(remaining);
        match tokio::time::timeout(PROXY_TIMEOUT, stream.read(&mut state.scratch[..to_read])).await
        {
            Ok(Ok(0)) => None,
            Ok(Ok(n)) => {
                let bytes = Bytes::copy_from_slice(&state.scratch[..n]);
                state.sent = state.sent.saturating_add(n);
                if state.known_len && state.sent >= state.limit {
                    state.done = true;
                    if state.keep_alive
                        && let Some(stream) = state.stream.take()
                    {
                        return_idle_upstream(&state.addr, stream);
                    }
                }
                Some((Ok(bytes), state))
            }
            Ok(Err(error)) => {
                state.done = true;
                Some((Err(error), state))
            }
            Err(_) => {
                state.done = true;
                Some((
                    Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "upstream response timed out",
                    )),
                    state,
                ))
            }
        }
    });
    Body::from_stream(byte_stream)
}

async fn read_response_head(
    stream: &mut TcpStream,
) -> Result<(StatusCode, HeaderMap, Vec<u8>), String> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0_u8; 1024];
    loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let (status, headers) = parse_head_bytes(&buf[..pos])?;
            let leftover = buf[pos + 4..].to_vec();
            return Ok((status, headers, leftover));
        }
        if buf.len() >= MAX_UPGRADE_HEAD_BYTES {
            return Err("upstream upgrade headers exceeded limit".to_owned());
        }
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|error| error.to_string())?;
        if read == 0 {
            return Err("upstream closed before completing HTTP headers".to_owned());
        }
        buf.extend_from_slice(&chunk[..read]);
    }
}

#[cfg(test)]
fn parse_upstream_response(
    raw: &[u8],
    is_head: bool,
) -> Result<(StatusCode, HeaderMap, Vec<u8>), String> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "missing HTTP header terminator from df-battle".to_owned())?;
    let (status, headers) = parse_head_bytes(&raw[..split])?;
    if is_head {
        return Ok((status, headers, Vec::new()));
    }
    let body_bytes = &raw[split + 4..];
    let is_chunked = headers
        .get(header::TRANSFER_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let body = if is_chunked {
        decode_chunked_bytes(body_bytes)?
    } else {
        body_bytes.to_vec()
    };
    Ok((status, headers, body))
}

fn parse_head_bytes(head: &[u8]) -> Result<(StatusCode, HeaderMap), String> {
    let text = std::str::from_utf8(head).map_err(|error| error.to_string())?;
    let mut lines = text.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| "empty status line from df-battle".to_owned())?;
    let code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|part| part.parse::<u16>().ok())
        .ok_or_else(|| format!("invalid status line: {status_line}"))?;
    let status = StatusCode::from_u16(code).map_err(|_| format!("invalid status code: {code}"))?;
    let mut headers = HeaderMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':')
            && let (Ok(header_name), Ok(header_value)) = (
                HeaderName::from_bytes(name.trim().as_bytes()),
                HeaderValue::from_str(value.trim()),
            )
        {
            headers.append(header_name, header_value);
        }
    }
    Ok((status, headers))
}

#[cfg(test)]
fn decode_chunked_bytes(mut data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let Some(end) = data.windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_text = std::str::from_utf8(&data[..end])
            .map_err(|error| error.to_string())?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let size = usize::from_str_radix(size_text, 16)
            .map_err(|_| format!("invalid chunk size: {size_text}"))?;
        data = &data[end + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size {
            return Err("truncated chunked body from df-battle".to_owned());
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size..];
        if data.starts_with(b"\r\n") {
            data = &data[2..];
        }
    }
    Ok(out)
}

fn has_dot_dot_segment(target: &str) -> bool {
    let path = target.split('?').next().unwrap_or(target);
    if path.contains('\\') || path.contains("//") {
        return true;
    }
    let lower = path.to_ascii_lowercase();
    if lower.contains("%5c") {
        return true;
    }
    lower.split('/').any(|segment| {
        let decoded = segment.replace("%2e", ".");
        decoded == ".." || decoded == "."
    })
}

fn is_internal_host_battle_path(target: &str) -> bool {
    let path = target.split('?').next().unwrap_or(target);
    matches!(path, "/battle/launch" | "/battle/pool" | "/battle/spend")
        || path.starts_with("/battle/launch/")
        || path.starts_with("/battle/pool/")
        || path.starts_with("/battle/spend/")
}

fn is_hand_path(target: &str) -> bool {
    let path = target.split('?').next().unwrap_or(target);
    path == "/battle/hand" || path.starts_with("/battle/hand/")
}

fn is_hand_action_path(target: &str) -> bool {
    let path = target.split('?').next().unwrap_or(target);
    path.starts_with("/battle/hand/")
        && (path.ends_with("/claim")
            || path.ends_with("/release")
            || path.ends_with("/act")
            || path.ends_with("/roll"))
}

fn is_hand_view_path(target: &str) -> bool {
    let path = target.split('?').next().unwrap_or(target);
    let Some(rest) = path.strip_prefix("/battle/hand/") else {
        return false;
    };
    let trimmed = rest.trim_end_matches('/');
    !trimmed.is_empty() && !trimmed.contains('/')
}

fn percent_decode_query_component(raw: &str) -> Result<String, ()> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' => {
                if index + 2 >= bytes.len() {
                    return Err(());
                }
                let hi = (bytes[index + 1] as char).to_digit(16).ok_or(())?;
                let lo = (bytes[index + 2] as char).to_digit(16).ok_or(())?;
                out.push(((hi << 4) | lo) as u8);
                index += 3;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| ())
}

/// Extracts the single non-empty `hero` query value from a `GET /battle/hand/{level}` target.
///
/// Returns `None` when the path is not a hand view or no non-empty `hero` parameter is present,
/// `Some(Ok(hero))` for a single decoded `hero`, and `Some(Err(()))` on malformed percent-encoding
/// or duplicate `hero` parameters (parameter pollution).
fn hand_view_hero_query(target: &str) -> Option<Result<String, ()>> {
    if !is_hand_view_path(target) {
        return None;
    }
    let query = target.split_once('?')?.1;
    let mut found: Option<String> = None;
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_key, raw_value) = pair.split_once('=').unwrap_or((pair, ""));
        let Ok(key) = percent_decode_query_component(raw_key) else {
            return Some(Err(()));
        };
        if key != "hero" {
            continue;
        }
        let Ok(value) = percent_decode_query_component(raw_value) else {
            return Some(Err(()));
        };
        if value.is_empty() {
            continue;
        }
        if found.is_some() {
            return Some(Err(()));
        }
        found = Some(value);
    }
    found.map(Ok)
}

fn is_telemetry_log_path(target: &str) -> bool {
    let path = target.split('?').next().unwrap_or(target);
    path.starts_with("/battle/vfx-log/")
        || path.starts_with("/battle/audio-log/")
        || path.starts_with("/battle/finisher-log/")
}

fn is_battle_state_read_path(target: &str) -> bool {
    let path = target.split('?').next().unwrap_or(target);
    path.starts_with("/battle/state/")
        || path.starts_with("/battle/inspect/")
        || path.starts_with("/battle/timeline/")
        || path.starts_with("/battle/gauntlet/")
        || path.starts_with("/battle/finisher/")
}

fn is_gauntlet_action_path(target: &str) -> bool {
    let path = target.split('?').next().unwrap_or(target);
    path.starts_with("/battle/gauntlet/")
}

fn seated_hero_or_seat_role(state: &AppState, seat: u64) -> String {
    let status = state.battle_session().status();
    if status.active
        && let Some(hero) = status.seat_actors.get(&seat)
    {
        return hero.clone();
    }
    BATTLE_ROLE_SEAT.to_owned()
}

fn battle_reject(code: &str, message: String) -> Response {
    let payload = serde_json::json!({
        "outcome": "rejected",
        "error": code,
        "message": message,
    });
    (StatusCode::FORBIDDEN, axum::Json(payload)).into_response()
}

async fn enforce_hand_unscoped_auth(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(u64, String), Box<Response>> {
    let Some(seat) = state.seat_of_headers(headers).await else {
        return Err(Box::new(battle_reject(
            "auth_required",
            "A valid seat key is required to view battle hands.".to_owned(),
        )));
    };
    reject_if_seat_withheld(state, seat).await?;
    if state.seats().host_seat() != Some(seat) {
        return Err(Box::new(battle_reject(
            "hero_required",
            "A non-empty hero query parameter or host seat authorization is required for battle \
             hand routes."
                .to_owned(),
        )));
    }
    Ok((seat, BATTLE_ROLE_HOST.to_owned()))
}

async fn enforce_battle_read_auth(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(u64, String), Box<Response>> {
    if state.has_valid_display_token(headers) {
        return Ok((0, BATTLE_ROLE_DISPLAY.to_owned()));
    }
    if let Some(seat) = state.seat_of_headers(headers).await {
        reject_if_seat_withheld(state, seat).await?;
        return Ok((seat, seated_hero_or_seat_role(state, seat)));
    }
    Err(Box::new(battle_reject(
        "auth_required",
        "A valid seat key or display token is required for battle read routes.".to_owned(),
    )))
}

async fn enforce_telemetry_log_auth(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(u64, String), Box<Response>> {
    if state.has_valid_display_token(headers) {
        return Ok((0, BATTLE_ROLE_DISPLAY.to_owned()));
    }
    if let Some(seat) = state.seat_of_headers(headers).await {
        reject_if_seat_withheld(state, seat).await?;
        if state.seats().host_seat() == Some(seat) {
            return Ok((seat, BATTLE_ROLE_HOST.to_owned()));
        }
        return Ok((seat, seated_hero_or_seat_role(state, seat)));
    }
    Err(Box::new(battle_reject(
        "auth_required",
        "A valid seat key or display token is required for battle telemetry routes.".to_owned(),
    )))
}

async fn precheck_seat_battle_hero(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(u64, String), Box<Response>> {
    let Some(seat) = state.seat_of_headers(headers).await else {
        return Err(Box::new(battle_reject(
            "seat_required",
            "Join a seat on your phone to control a battle hero.".to_owned(),
        )));
    };
    reject_if_seat_withheld(state, seat).await?;
    let status = state.battle_session().status();
    if !status.active {
        return Err(Box::new(battle_reject(
            "battle_inactive",
            "No active battle session is running.".to_owned(),
        )));
    }
    let Some(expected_hero) = status.seat_actors.get(&seat) else {
        return Err(Box::new(battle_reject(
            "not_your_hero",
            format!("Seat {seat} does not control a hero in this battle."),
        )));
    };
    Ok((seat, expected_hero.clone()))
}

async fn enforce_seated_battle_post(
    state: &AppState,
    headers: &HeaderMap,
    require_host: bool,
) -> Result<u64, Box<Response>> {
    let Some(seat) = state.seat_of_headers(headers).await else {
        return Err(Box::new(battle_reject(
            "seat_required",
            "Join a seat on your phone before changing battle state.".to_owned(),
        )));
    };
    reject_if_seat_withheld(state, seat).await?;
    if require_host && state.seats().host_seat() != Some(seat) {
        return Err(Box::new(battle_reject(
            "host_only",
            "Only the host seat can advance the battle gauntlet.".to_owned(),
        )));
    }
    Ok(seat)
}

async fn enforce_seat_hero_ownership(
    state: &AppState,
    headers: &HeaderMap,
    body_bytes: &[u8],
) -> Result<(u64, String), Box<Response>> {
    let requested_hero = serde_json::from_slice::<serde_json::Value>(body_bytes)
        .ok()
        .and_then(|value| {
            value
                .get("hero")
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned)
        });
    enforce_seat_hero_ownership_for(state, headers, requested_hero.as_deref()).await
}

async fn enforce_seat_hero_ownership_for(
    state: &AppState,
    headers: &HeaderMap,
    requested_hero: Option<&str>,
) -> Result<(u64, String), Box<Response>> {
    let Some(seat) = state.seat_of_headers(headers).await else {
        return Err(Box::new(battle_reject(
            "seat_required",
            "Join a seat on your phone to control a battle hero.".to_owned(),
        )));
    };
    reject_if_seat_withheld(state, seat).await?;
    let status = state.battle_session().status();
    if !status.active {
        return Err(Box::new(battle_reject(
            "battle_inactive",
            "No active battle session is running.".to_owned(),
        )));
    }
    let Some(expected_hero) = status.seat_actors.get(&seat) else {
        return Err(Box::new(battle_reject(
            "not_your_hero",
            format!("Seat {seat} does not control a hero in this battle."),
        )));
    };
    if requested_hero != Some(expected_hero.as_str()) {
        let requested = requested_hero.unwrap_or("none");
        return Err(Box::new(battle_reject(
            "not_your_hero",
            format!("Seat {seat} plays {expected_hero}, not {requested}."),
        )));
    }
    Ok((seat, expected_hero.clone()))
}

fn is_hop_by_hop(name: &HeaderName) -> bool {
    matches!(
        *name,
        header::CONNECTION
            | header::TRANSFER_ENCODING
            | header::CONTENT_LENGTH
            | header::UPGRADE
            | header::TE
            | header::TRAILER
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrite_target_maps_battle_root_and_preserves_query() {
        assert_eq!(
            rewrite_target("/battle", Some("level=church&embedded=1"), true),
            "/?level=church&embedded=1"
        );
        assert_eq!(rewrite_target("/battle/", None, true), "/");
        assert_eq!(
            rewrite_target("/hand", Some("level=church&hero=hero-1"), false),
            "/hand?level=church&hero=hero-1"
        );
        assert_eq!(
            rewrite_target("/battle/levels.json", None, false),
            "/battle/levels.json"
        );
    }

    #[test]
    fn parse_upstream_response_handles_chunked_and_plain() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"ok\":true}";
        let (status, headers, body) = parse_upstream_response(plain, false).unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            headers.get(header::CONTENT_TYPE).unwrap(),
            "application/json"
        );
        assert_eq!(body, b"{\"ok\":true}");

        let chunked =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n";
        let (status, _, body) = parse_upstream_response(chunked, false).unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, b"hello");
    }

    #[test]
    fn battle_post_path_classification_gates_mutations() {
        assert!(is_hand_action_path("/battle/hand/church/act"));
        assert!(is_hand_action_path("/battle/hand/church/claim?foo=1"));
        assert!(!is_hand_action_path("/battle/gauntlet/church/next"));
        assert!(is_gauntlet_action_path("/battle/gauntlet/church/next"));
        assert!(is_telemetry_log_path("/battle/vfx-log/church"));
        assert!(is_telemetry_log_path("/battle/audio-log/church"));
        assert!(is_telemetry_log_path("/battle/finisher-log/church"));
        assert!(!is_telemetry_log_path("/battle/gauntlet/church/next"));
        assert!(has_dot_dot_segment(
            "/battle/vfx-log/../gauntlet/church/next"
        ));
        assert!(!has_dot_dot_segment("/battle/hand/church/act"));
    }

    #[test]
    fn ws_origin_guard_rejects_cross_origin_and_allows_same_origin() {
        assert!(ws_origin_allowed(&HeaderMap::new()));

        let mut same = HeaderMap::new();
        same.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7979"));
        same.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:7979"),
        );
        assert!(ws_origin_allowed(&same));

        let mut cross = HeaderMap::new();
        cross.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7979"));
        cross.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://attacker.example"),
        );
        assert!(!ws_origin_allowed(&cross));

        let mut null_origin = HeaderMap::new();
        null_origin.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7979"));
        null_origin.insert(header::ORIGIN, HeaderValue::from_static("null"));
        assert!(!ws_origin_allowed(&null_origin));
    }

    #[test]
    fn hand_view_hero_query_extracts_single_hero_and_rejects_pollution() {
        assert_eq!(
            hand_view_hero_query("/battle/hand/church?hero=hero-1"),
            Some(Ok("hero-1".to_owned()))
        );
        assert_eq!(
            hand_view_hero_query("/battle/hand/church?foo=bar&hero=brannoch%2D1"),
            Some(Ok("brannoch-1".to_owned()))
        );
        assert_eq!(hand_view_hero_query("/battle/hand/church"), None);
        assert_eq!(hand_view_hero_query("/battle/hand/church?hero="), None);
        assert_eq!(
            hand_view_hero_query("/battle/hand/church/act?hero=hero-1"),
            None
        );
        assert_eq!(
            hand_view_hero_query("/battle/hand/church?hero=hero-1&hero=hero-2"),
            Some(Err(()))
        );
    }

    #[tokio::test]
    async fn seat_hero_ownership_fails_closed_when_battle_inactive_or_unmapped() {
        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
                df_table::testkit::MARKER_KIND,
            ])),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        let raw_key = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let mut seat_headers = HeaderMap::new();
        seat_headers.insert(
            df_playground::path::SEAT_KEY_HEADER,
            HeaderValue::from_static(raw_key),
        );
        let key_hash = crate::seat::key::KeyHash::from_headers(&seat_headers).unwrap();
        {
            let mut open = state.seats().open().await.unwrap();
            open.books()
                .seat(&key_hash, 1, crate::seat::book::Holder::Guest, "Alice", 1);
            open.save(crate::seat::book::Book::Seats).await.unwrap();
        }
        let body = br#"{"hero":"hero-1"}"#;

        // Inactive battle must fail closed with 403 Forbidden.
        let inactive = enforce_seat_hero_ownership(&state, &seat_headers, body)
            .await
            .unwrap_err();
        assert_eq!(inactive.status(), StatusCode::FORBIDDEN);

        // Active battle with empty seat_actors must fail closed with 403 Forbidden.
        state
            .battle_session()
            .set_test_active(std::collections::BTreeMap::new());
        let unmapped = enforce_seat_hero_ownership(&state, &seat_headers, body)
            .await
            .unwrap_err();
        assert_eq!(unmapped.status(), StatusCode::FORBIDDEN);

        // Active battle mapping seat 1 -> hero-1 allows hero-1 and refuses hero-2.
        let mut mapping = std::collections::BTreeMap::new();
        mapping.insert(1, "hero-1".to_owned());
        state.battle_session().set_test_active(mapping);
        assert!(
            enforce_seat_hero_ownership(&state, &seat_headers, body)
                .await
                .is_ok()
        );
        let wrong_hero =
            enforce_seat_hero_ownership(&state, &seat_headers, br#"{"hero":"hero-2"}"#)
                .await
                .unwrap_err();
        assert_eq!(wrong_hero.status(), StatusCode::FORBIDDEN);

        // Read-only GET /battle/hand/{level}?hero=<id> refuses unauthenticated
        // and cross-seat reads.
        let unauth_hand =
            enforce_seat_hero_ownership_for(&state, &HeaderMap::new(), Some("hero-1"))
                .await
                .unwrap_err();
        assert_eq!(unauth_hand.status(), StatusCode::FORBIDDEN);
        let cross_seat_hand =
            enforce_seat_hero_ownership_for(&state, &seat_headers, Some("hero-2"))
                .await
                .unwrap_err();
        assert_eq!(cross_seat_hand.status(), StatusCode::FORBIDDEN);
        assert!(
            enforce_seat_hero_ownership_for(&state, &seat_headers, Some("hero-1"))
                .await
                .is_ok()
        );
    }

    #[test]
    fn upstream_builders_strip_spoofed_seat_grants_and_inject_only_minted_grant() {
        let mut inbound = HeaderMap::new();
        inbound.insert(
            HeaderName::from_static(BATTLE_SEAT_GRANT_HEADER),
            HeaderValue::from_static("v1.9.forged-hero.9999999999999.deadbeef"),
        );
        inbound.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );

        // Without a server-minted grant, spoofed inbound headers never appear upstream.
        let http_no_grant = build_upstream_http_head(
            &Method::POST,
            "/battle/hand/church/act",
            "127.0.0.1:7892",
            2,
            &inbound,
            None,
        );
        assert!(!http_no_grant.contains(BATTLE_SEAT_GRANT_HEADER));
        assert!(!http_no_grant.contains("forged-hero"));

        let ws_no_grant = build_upstream_ws_head("/battle/grpc", "127.0.0.1:7892", &inbound, None);
        assert!(!ws_no_grant.contains(BATTLE_SEAT_GRANT_HEADER));
        assert!(!ws_no_grant.contains("forged-hero"));

        // With a freshly minted grant, only the minted token is injected.
        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let minted = crate::battle_session::mint_battle_seat_grant(
            secret,
            1,
            "hero-1",
            "church",
            9_999_999_999_999,
        )
        .unwrap();
        let http_with_grant = build_upstream_http_head(
            &Method::GET,
            "/battle/hand/church?hero=hero-1",
            "127.0.0.1:7892",
            0,
            &inbound,
            Some(&minted),
        );
        assert!(http_with_grant.contains(&format!("{BATTLE_SEAT_GRANT_HEADER}: {minted}\r\n")));
        assert!(!http_with_grant.contains("forged-hero"));

        let ws_with_grant =
            build_upstream_ws_head("/battle/grpc", "127.0.0.1:7892", &inbound, Some(&minted));
        assert!(ws_with_grant.contains(&format!("{BATTLE_SEAT_GRANT_HEADER}: {minted}\r\n")));
        assert!(!ws_with_grant.contains("forged-hero"));
        assert_eq!(
            crate::battle_session::verify_battle_seat_grant(secret, &minted, 1),
            Some((1, "hero-1".to_owned(), "church".to_owned()))
        );
    }

    #[tokio::test]
    async fn telemetry_logs_require_seat_or_display_auth_and_gauntlet_fails_closed_without_host() {
        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));

        // Unauthenticated telemetry log POST must be refused with 403.
        let unauth = enforce_telemetry_log_auth(&state, &HeaderMap::new())
            .await
            .unwrap_err();
        assert_eq!(unauth.status(), StatusCode::FORBIDDEN);

        // Display token header and cookie both authorize telemetry log POSTs with `*display`.
        let mut display_header = HeaderMap::new();
        display_header.insert(
            HeaderName::from_static(crate::state::DISPLAY_TOKEN_HEADER),
            HeaderValue::from_str(state.display_token()).unwrap(),
        );
        assert_eq!(
            enforce_telemetry_log_auth(&state, &display_header)
                .await
                .unwrap(),
            (0, BATTLE_ROLE_DISPLAY.to_owned())
        );

        let mut display_cookie = HeaderMap::new();
        display_cookie.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!(
                "{}={}",
                crate::state::DISPLAY_TOKEN_COOKIE,
                state.display_token()
            ))
            .unwrap(),
        );
        assert_eq!(
            enforce_telemetry_log_auth(&state, &display_cookie)
                .await
                .unwrap(),
            (0, BATTLE_ROLE_DISPLAY.to_owned())
        );

        // Seat 1 joined, but no host seat assigned yet -> gauntlet host check MUST fail closed.
        let seat1_key = "2222222222222222222222222222222222222222222222222222222222222222";
        let mut seat1_headers = HeaderMap::new();
        seat1_headers.insert(
            df_playground::path::SEAT_KEY_HEADER,
            HeaderValue::from_static(seat1_key),
        );
        {
            let mut open = state.seats().open().await.unwrap();
            open.books().seat(
                &crate::seat::key::KeyHash::of(seat1_key),
                1,
                crate::seat::book::Holder::Guest,
                "Alice",
                1,
            );
            open.save(crate::seat::book::Book::Seats).await.unwrap();
        }
        assert_eq!(
            enforce_telemetry_log_auth(&state, &seat1_headers)
                .await
                .unwrap(),
            (1, BATTLE_ROLE_SEAT.to_owned())
        );
        assert_eq!(
            enforce_seated_battle_post(&state, &seat1_headers, true)
                .await
                .unwrap_err()
                .status(),
            StatusCode::FORBIDDEN
        );

        // Assigning host to seat 2 still refuses seat 1; assigning to seat 1 allows seat 1.
        let _ = state.seats().take_host(2);
        assert_eq!(
            enforce_seated_battle_post(&state, &seat1_headers, true)
                .await
                .unwrap_err()
                .status(),
            StatusCode::FORBIDDEN
        );
        state.seats().release_host(2);
        let _ = state.seats().take_host(1);
        assert!(
            enforce_seated_battle_post(&state, &seat1_headers, true)
                .await
                .is_ok()
        );
    }

    #[test]
    fn ws_origin_guard_enforces_scheme_downgrade_port_and_sec_fetch_site() {
        // X-Forwarded-Proto: https rejects http:// Origin downgrade.
        let mut downgrade = HeaderMap::new();
        downgrade.insert(header::HOST, HeaderValue::from_static("table.example"));
        downgrade.insert(
            HeaderName::from_static("x-forwarded-proto"),
            HeaderValue::from_static("https"),
        );
        downgrade.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://table.example"),
        );
        assert!(!ws_origin_allowed(&downgrade));

        // Matching https:// Origin with X-Forwarded-Proto: https is allowed.
        let mut https_ok = HeaderMap::new();
        https_ok.insert(header::HOST, HeaderValue::from_static("table.example"));
        https_ok.insert(
            HeaderName::from_static("x-forwarded-proto"),
            HeaderValue::from_static("https"),
        );
        https_ok.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://table.example"),
        );
        https_ok.insert(
            HeaderName::from_static("sec-fetch-site"),
            HeaderValue::from_static("same-origin"),
        );
        assert!(ws_origin_allowed(&https_ok));

        // Explicit Host port mismatch with Origin scheme default port is rejected.
        let mut port_mismatch = HeaderMap::new();
        port_mismatch.insert(header::HOST, HeaderValue::from_static("table.example:443"));
        port_mismatch.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://table.example"),
        );
        assert!(!ws_origin_allowed(&port_mismatch));

        // Sec-Fetch-Site: cross-site and same-site are rejected even with matching Origin.
        for bad_site in ["cross-site", "same-site"] {
            let mut cross_site = HeaderMap::new();
            cross_site.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7979"));
            cross_site.insert(
                header::ORIGIN,
                HeaderValue::from_static("http://127.0.0.1:7979"),
            );
            cross_site.insert(
                HeaderName::from_static("sec-fetch-site"),
                HeaderValue::from_static(bad_site),
            );
            assert!(
                !ws_origin_allowed(&cross_site),
                "expected Sec-Fetch-Site={bad_site} to be rejected"
            );
        }
    }

    async fn spawn_capture_upstream() -> (
        std::net::SocketAddr,
        tokio::sync::mpsc::Receiver<String>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::mpsc::channel(16);
        let task = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::with_capacity(1024);
                    let mut chunk = [0_u8; 1024];
                    loop {
                        let Ok(n) = socket.read(&mut chunk).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head_str = String::from_utf8_lossy(&buf[..pos]);
                            let content_len = head_str
                                .lines()
                                .find_map(|line| {
                                    let (name, val) = line.split_once(':')?;
                                    name.trim()
                                        .eq_ignore_ascii_case("content-length")
                                        .then(|| val.trim().parse::<usize>().ok())
                                        .flatten()
                                })
                                .unwrap_or(0);
                            if buf.len() >= pos + 4 + content_len {
                                break;
                            }
                        }
                    }
                    let raw = String::from_utf8_lossy(&buf).into_owned();
                    let _ = tx.send(raw).await;
                    let _ = socket
                        .write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n")
                        .await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        (addr, rx, task)
    }

    fn extract_grant_header(raw_http: &str) -> Option<String> {
        let head = raw_http.split("\r\n\r\n").next().unwrap_or(raw_http);
        head.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case(BATTLE_SEAT_GRANT_HEADER)
                .then(|| value.trim().to_owned())
        })
    }

    #[tokio::test]
    async fn proxy_mints_host_grant_for_gauntlet_and_display_grant_for_telemetry_logs() {
        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        let (upstream_addr, mut captured, upstream_task) = spawn_capture_upstream().await;
        let mut mapping = std::collections::BTreeMap::new();
        mapping.insert(1, "hero-1".to_owned());
        state
            .battle_session()
            .set_test_active_url(format!("http://{upstream_addr}"), mapping);

        let host_key = "3333333333333333333333333333333333333333333333333333333333333333";
        let guest_key = "4444444444444444444444444444444444444444444444444444444444444444";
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
        let secret = state.battle_session().seat_secret().to_owned();

        // Host seat advancing gauntlet gets a minted `(1, "*host")` grant; spoofed grant stripped.
        let req = Request::builder()
            .method(Method::POST)
            .uri("/battle/gauntlet/church/next")
            .header(df_playground::path::SEAT_KEY_HEADER, host_key)
            .header(
                BATTLE_SEAT_GRANT_HEADER,
                "v1.9.spoofed.9999999999999.deadbeef",
            )
            .body(Body::empty())
            .unwrap();
        let resp = forward_http(&state, req, "/battle/gauntlet/church/next".to_owned()).await;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        let raw = captured.recv().await.expect("upstream captured gauntlet");
        let grant = extract_grant_header(&raw).expect("minted host grant header");
        assert!(!raw.contains("spoofed"));
        assert_eq!(
            crate::battle_session::verify_battle_seat_grant(&secret, &grant, 1),
            Some((1, BATTLE_ROLE_HOST.to_owned(), "church".to_owned()))
        );

        // Non-host seat advancing gauntlet is rejected with 403 before reaching upstream.
        let req = Request::builder()
            .method(Method::POST)
            .uri("/battle/gauntlet/church/next")
            .header(df_playground::path::SEAT_KEY_HEADER, guest_key)
            .body(Body::empty())
            .unwrap();
        let resp = forward_http(&state, req, "/battle/gauntlet/church/next".to_owned()).await;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // Display-authenticated telemetry POSTs mint `(0, "*display", "church")` for all 3
        // log routes.
        for path in [
            "/battle/vfx-log/church",
            "/battle/audio-log/church",
            "/battle/finisher-log/church",
        ] {
            let req = Request::builder()
                .method(Method::POST)
                .uri(path)
                .header(crate::state::DISPLAY_TOKEN_HEADER, state.display_token())
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"entries":[]}"#))
                .unwrap();
            let resp = forward_http(&state, req, path.to_owned()).await;
            assert_eq!(resp.status(), StatusCode::NO_CONTENT, "path={path}");
            let raw = captured.recv().await.expect("upstream captured telemetry");
            let grant = extract_grant_header(&raw).expect("minted display grant header");
            assert_eq!(
                crate::battle_session::verify_battle_seat_grant(&secret, &grant, 1),
                Some((0, BATTLE_ROLE_DISPLAY.to_owned(), "church".to_owned())),
                "path={path}"
            );
        }

        // Host seat telemetry POST mints `(1, "*host", "church")`, never `*display`.
        let req = Request::builder()
            .method(Method::POST)
            .uri("/battle/vfx-log/church")
            .header(df_playground::path::SEAT_KEY_HEADER, host_key)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"entries":[]}"#))
            .unwrap();
        let resp = forward_http(&state, req, "/battle/vfx-log/church".to_owned()).await;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        let raw = captured
            .recv()
            .await
            .expect("upstream captured host telemetry");
        let grant = extract_grant_header(&raw).expect("minted host telemetry grant header");
        assert_eq!(
            crate::battle_session::verify_battle_seat_grant(&secret, &grant, 1),
            Some((1, BATTLE_ROLE_HOST.to_owned(), "church".to_owned()))
        );
        assert!(
            !raw.contains(host_key),
            "raw seat key must never be forwarded upstream"
        );

        // Non-host seated phone without active hero mints `(2, "*seat", "church")` (never
        // `*display`).
        let req = Request::builder()
            .method(Method::POST)
            .uri("/battle/vfx-log/church")
            .header(df_playground::path::SEAT_KEY_HEADER, guest_key)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"entries":[]}"#))
            .unwrap();
        let resp = forward_http(&state, req, "/battle/vfx-log/church".to_owned()).await;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        let raw = captured
            .recv()
            .await
            .expect("upstream captured guest telemetry");
        let grant = extract_grant_header(&raw).expect("minted guest telemetry grant header");
        assert_eq!(
            crate::battle_session::verify_battle_seat_grant(&secret, &grant, 1),
            Some((2, BATTLE_ROLE_SEAT.to_owned(), "church".to_owned()))
        );

        // Battle state/read routes require display token or seat key and mint matching roles.
        for path in [
            "/battle/state/church",
            "/battle/inspect/church",
            "/battle/timeline/church",
            "/battle/gauntlet/church",
            "/battle/finisher/church",
        ] {
            let unauth_req = Request::builder()
                .method(Method::GET)
                .uri(path)
                .body(Body::empty())
                .unwrap();
            let unauth_resp = forward_http(&state, unauth_req, path.to_owned()).await;
            assert_eq!(unauth_resp.status(), StatusCode::FORBIDDEN, "path={path}");

            let disp_req = Request::builder()
                .method(Method::GET)
                .uri(path)
                .header(crate::state::DISPLAY_TOKEN_HEADER, state.display_token())
                .body(Body::empty())
                .unwrap();
            let disp_resp = forward_http(&state, disp_req, path.to_owned()).await;
            assert_eq!(disp_resp.status(), StatusCode::NO_CONTENT, "path={path}");
            let raw = captured.recv().await.expect("captured display read");
            let grant = extract_grant_header(&raw).expect("display read grant");
            assert_eq!(
                crate::battle_session::verify_battle_seat_grant(&secret, &grant, 1),
                Some((0, BATTLE_ROLE_DISPLAY.to_owned(), "church".to_owned()))
            );
            assert!(
                !raw.contains(state.display_token()),
                "display token must never be forwarded upstream"
            );

            let seat_req = Request::builder()
                .method(Method::GET)
                .uri(path)
                .header(df_playground::path::SEAT_KEY_HEADER, guest_key)
                .body(Body::empty())
                .unwrap();
            let seat_resp = forward_http(&state, seat_req, path.to_owned()).await;
            assert_eq!(seat_resp.status(), StatusCode::NO_CONTENT, "path={path}");
            let raw = captured.recv().await.expect("captured seat read");
            let grant = extract_grant_header(&raw).expect("seat read grant");
            assert_eq!(
                crate::battle_session::verify_battle_seat_grant(&secret, &grant, 1),
                Some((2, BATTLE_ROLE_SEAT.to_owned(), "church".to_owned()))
            );
        }

        upstream_task.abort();
    }

    #[test]
    fn upstream_builders_strip_raw_seat_keys_display_tokens_and_cookies() {
        let mut inbound = HeaderMap::new();
        inbound.insert(
            HeaderName::from_static(df_playground::path::SEAT_KEY_HEADER),
            HeaderValue::from_static(
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            ),
        );
        inbound.insert(
            HeaderName::from_static(crate::state::SEAT_KEY_ALT_HEADER),
            HeaderValue::from_static(
                "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            ),
        );
        inbound.insert(
            HeaderName::from_static(crate::state::DISPLAY_TOKEN_HEADER),
            HeaderValue::from_static("secret-display-token-123456"),
        );
        inbound.insert(
            HeaderName::from_static(df_playground::path::DISPLAY_HEADER),
            HeaderValue::from_static("secret-display-alt-123456"),
        );
        inbound.insert(
            header::COOKIE,
            HeaderValue::from_static("df_seat_key=secretcookie; df_display_token=secretdisp"),
        );

        let http_head = build_upstream_http_head(
            &Method::GET,
            "/battle/state/church",
            "127.0.0.1:7892",
            0,
            &inbound,
            None,
        );
        let ws_head = build_upstream_ws_head("/battle/grpc", "127.0.0.1:7892", &inbound, None);

        for forbidden in [
            df_playground::path::SEAT_KEY_HEADER,
            crate::state::SEAT_KEY_ALT_HEADER,
            crate::state::DISPLAY_TOKEN_HEADER,
            df_playground::path::DISPLAY_HEADER,
            "secretcookie",
            "secretdisp",
            "secret-display-token-123456",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ] {
            assert!(
                !http_head.contains(forbidden),
                "HTTP upstream head leaked {forbidden}: {http_head}"
            );
            assert!(
                !ws_head.contains(forbidden),
                "WS upstream head leaked {forbidden}: {ws_head}"
            );
        }
    }

    #[test]
    fn ws_origin_allowed_for_blocks_non_ascii_paths_spoofed_xfp_and_https_downgrade() {
        // Non-ASCII Origin and Sec-Fetch-Site fail closed.
        let mut non_ascii_origin = HeaderMap::new();
        non_ascii_origin.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7979"));
        non_ascii_origin.insert(
            header::ORIGIN,
            HeaderValue::from_bytes(b"http://127.0.0.1:7979\xff").unwrap(),
        );
        assert!(!ws_origin_allowed_for(&non_ascii_origin, false, None));

        let mut non_ascii_site = HeaderMap::new();
        non_ascii_site.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7979"));
        non_ascii_site.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:7979"),
        );
        non_ascii_site.insert(
            HeaderName::from_static("sec-fetch-site"),
            HeaderValue::from_bytes(b"same\xfforigin").unwrap(),
        );
        assert!(!ws_origin_allowed_for(&non_ascii_site, false, None));

        // Origin containing path/query/fragment/userinfo is rejected.
        for tricky in [
            "http://127.0.0.1:7979/evil",
            "http://127.0.0.1:7979?x=1",
            "http://127.0.0.1:7979#frag",
            "http://127.0.0.1:7979@evil.test",
        ] {
            let mut h = HeaderMap::new();
            h.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7979"));
            h.insert(header::ORIGIN, HeaderValue::from_static(tricky));
            assert!(!ws_origin_allowed_for(&h, false, None), "tricky={tricky}");
        }

        // Rightmost X-Forwarded-Proto (`http, https` -> `https`) rejects `http://` Origin.
        let mut spoofed_xfp = HeaderMap::new();
        spoofed_xfp.insert(header::HOST, HeaderValue::from_static("table.example"));
        spoofed_xfp.insert(
            HeaderName::from_static("x-forwarded-proto"),
            HeaderValue::from_static("http, https"),
        );
        spoofed_xfp.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://table.example"),
        );
        assert!(!ws_origin_allowed_for(
            &spoofed_xfp,
            false,
            Some(IpAddr::from([127, 0, 0, 1]))
        ));

        // HTTPS table audience rejects `http://` Origin even when X-Forwarded-Proto is absent.
        let mut no_xfp_http = HeaderMap::new();
        no_xfp_http.insert(header::HOST, HeaderValue::from_static("table.example"));
        no_xfp_http.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://table.example"),
        );
        assert!(!ws_origin_allowed_for(&no_xfp_http, true, None));

        let mut no_xfp_https = HeaderMap::new();
        no_xfp_https.insert(header::HOST, HeaderValue::from_static("table.example"));
        no_xfp_https.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://table.example"),
        );
        assert!(ws_origin_allowed_for(&no_xfp_https, true, None));
    }

    #[tokio::test]
    async fn pre_auth_rejects_oversized_unauthenticated_posts_before_body_buffering() {
        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        let mut mapping = std::collections::BTreeMap::new();
        mapping.insert(1, "hero-1".to_owned());
        state.battle_session().set_test_active(mapping);

        let oversized = vec![b'x'; MAX_REQUEST_BODY_BYTES + 1024];
        for path in [
            "/battle/hand/church/act",
            "/battle/gauntlet/church/next",
            "/battle/vfx-log/church",
        ] {
            let req = Request::builder()
                .method(Method::POST)
                .uri(path)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(oversized.clone()))
                .unwrap();
            let resp = forward_http(&state, req, path.to_owned()).await;
            assert_eq!(
                resp.status(),
                StatusCode::FORBIDDEN,
                "unauthenticated oversized POST on {path} must fail 403 before 413 body read"
            );
        }

        // Authenticated oversized POST hits the lowered 256 KiB cap with 413 Payload Too Large.
        let req = Request::builder()
            .method(Method::POST)
            .uri("/battle/vfx-log/church")
            .header(crate::state::DISPLAY_TOKEN_HEADER, state.display_token())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(oversized))
            .unwrap();
        let resp = forward_http(&state, req, "/battle/vfx-log/church".to_owned()).await;
        assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn battle_ws_requires_auth_enforces_roles_per_principal_cap_and_live_revocation() {
        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        let mut mapping = std::collections::BTreeMap::new();
        mapping.insert(1, "hero-1".to_owned());
        state.battle_session().set_test_active(mapping);

        let seat1_key = "5555555555555555555555555555555555555555555555555555555555555555";
        let seat2_key = "6666666666666666666666666666666666666666666666666666666666666666";
        {
            let mut open = state.seats().open().await.unwrap();
            open.books().seat(
                &KeyHash::of(seat1_key),
                1,
                crate::seat::book::Holder::Guest,
                "Alice",
                1,
            );
            open.books().seat(
                &KeyHash::of(seat2_key),
                2,
                crate::seat::book::Holder::Guest,
                "Bob",
                2,
            );
            open.save(crate::seat::book::Book::Seats).await.unwrap();
        }

        // Unauthenticated WS upgrade is refused 403 before acquiring any tunnel permit.
        let unauth_req = Request::builder()
            .method(Method::GET)
            .uri("/battle/grpc")
            .body(Body::empty())
            .unwrap();
        let unauth_resp = proxy_grpc_websocket(State(Arc::clone(&state)), unauth_req).await;
        assert_eq!(unauth_resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            state.battle_ws_permits().available_permits(),
            MAX_WS_PROXY_CONNECTIONS
        );

        // Display token authorizes `(0, "*display")`.
        let mut disp_headers = HeaderMap::new();
        disp_headers.insert(
            HeaderName::from_static(crate::state::DISPLAY_TOKEN_HEADER),
            HeaderValue::from_str(state.display_token()).unwrap(),
        );
        let (disp_auth, disp_grant, _) = authorize_battle_ws(&state, &disp_headers, None)
            .await
            .expect("display authorized");
        assert_eq!(disp_grant, (0, BATTLE_ROLE_DISPLAY.to_owned()));
        assert!(is_battle_ws_still_authorized(&state, &disp_auth).await);

        // Mapped seat 1 authorizes `(1, "hero-1")`; unmapped seat 2 authorizes `(2, "*seat")`.
        let mut seat1_headers = HeaderMap::new();
        seat1_headers.insert(
            df_playground::path::SEAT_KEY_HEADER,
            HeaderValue::from_static(seat1_key),
        );
        let (seat1_auth, seat1_grant, seat1_principal) =
            authorize_battle_ws(&state, &seat1_headers, None)
                .await
                .expect("seat 1 authorized");
        assert_eq!(seat1_grant, (1, "hero-1".to_owned()));
        assert!(is_battle_ws_still_authorized(&state, &seat1_auth).await);

        let mut seat2_headers = HeaderMap::new();
        seat2_headers.insert(
            df_playground::path::SEAT_KEY_HEADER,
            HeaderValue::from_static(seat2_key),
        );
        let (seat2_auth, seat2_grant, _) = authorize_battle_ws(&state, &seat2_headers, None)
            .await
            .expect("seat 2 authorized");
        assert_eq!(seat2_grant, (2, BATTLE_ROLE_SEAT.to_owned()));
        assert!(is_battle_ws_still_authorized(&state, &seat2_auth).await);

        // Per-principal cap blocks the 5th concurrent WS tunnel for seat 1 with 429.
        let mut guards = Vec::with_capacity(MAX_BATTLE_WS_PER_PRINCIPAL);
        for _ in 0..MAX_BATTLE_WS_PER_PRINCIPAL {
            guards.push(
                state
                    .battle_ws_principal_limiter()
                    .try_acquire(seat1_principal.clone())
                    .expect("within per-principal cap"),
            );
        }
        let capped_req = Request::builder()
            .method(Method::GET)
            .uri("/battle/grpc")
            .header(df_playground::path::SEAT_KEY_HEADER, seat1_key)
            .body(Body::empty())
            .unwrap();
        let capped_resp = proxy_grpc_websocket(State(Arc::clone(&state)), capped_req).await;
        assert_eq!(capped_resp.status(), StatusCode::TOO_MANY_REQUESTS);
        drop(guards);

        // Live revocation: freeing seat 2 immediately revokes seat 2's tunnel auth.
        {
            let mut open = state.seats().open().await.unwrap();
            open.books().free(2);
            open.save(crate::seat::book::Book::Seats).await.unwrap();
        }
        assert!(!is_battle_ws_still_authorized(&state, &seat2_auth).await);
        assert!(is_battle_ws_still_authorized(&state, &seat1_auth).await);

        // Live revocation: ending the active battle revokes active battle WS tunnels.
        state.battle_session().clear_test_active();
        assert!(!is_battle_ws_still_authorized(&state, &seat1_auth).await);
        assert!(!is_battle_ws_still_authorized(&state, &disp_auth).await);
    }

    #[tokio::test]
    async fn battle_ws_display_principal_uses_forwarded_ip_only_behind_loopback() {
        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        state
            .battle_session()
            .set_test_active(std::collections::BTreeMap::new());

        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        let direct: IpAddr = "198.51.100.77".parse().unwrap();

        let mut headers_a = HeaderMap::new();
        headers_a.insert(
            HeaderName::from_static(crate::state::DISPLAY_TOKEN_HEADER),
            HeaderValue::from_str(state.display_token()).unwrap(),
        );
        headers_a.insert(
            HeaderName::from_static("x-forwarded-for"),
            HeaderValue::from_static("10.0.0.5, 203.0.113.10"),
        );

        let mut headers_b = HeaderMap::new();
        headers_b.insert(
            HeaderName::from_static(crate::state::DISPLAY_TOKEN_HEADER),
            HeaderValue::from_str(state.display_token()).unwrap(),
        );
        headers_b.insert(
            HeaderName::from_static("x-forwarded-for"),
            HeaderValue::from_static("203.0.113.11"),
        );

        let (_, _, key_a) = authorize_battle_ws(&state, &headers_a, Some(loopback))
            .await
            .expect("display A behind loopback");
        let (_, _, key_b) = authorize_battle_ws(&state, &headers_b, Some(loopback))
            .await
            .expect("display B behind loopback");
        assert_eq!(key_a, "display:203.0.113.10");
        assert_eq!(key_b, "display:203.0.113.11");

        // Non-loopback peer cannot spoof X-Forwarded-For.
        let (_, _, key_direct) = authorize_battle_ws(&state, &headers_a, Some(direct))
            .await
            .expect("direct display");
        assert_eq!(key_direct, "display:198.51.100.77");
    }

    #[tokio::test]
    async fn hand_view_without_hero_query_requires_host_auth_before_upstream() {
        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));

        // Reuse the capture upstream listener to prove refused requests never hit upstream.
        let (upstream_addr, mut captured, upstream) = spawn_capture_upstream().await;
        let mut mapping = std::collections::BTreeMap::new();
        mapping.insert(1, "hero-1".to_owned());
        mapping.insert(2, "hero-2".to_owned());
        state
            .battle_session()
            .set_test_active_url(format!("http://{upstream_addr}"), mapping);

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

        // Unauthenticated and non-host requests without a valid `?hero=` MUST be refused before
        // touching upstream.
        for path in [
            "/battle/hand/tavern",
            "/battle/hand/tavern?hero=",
            "/battle/hand/tavern?foo=bar",
            "/battle/hand/tavern/extra",
        ] {
            let unauth_req = Request::builder()
                .method(Method::GET)
                .uri(path)
                .body(Body::empty())
                .unwrap();
            let unauth_resp = forward_http(&state, unauth_req, path.to_owned()).await;
            assert_eq!(unauth_resp.status(), StatusCode::FORBIDDEN, "path={path}");

            let guest_req = Request::builder()
                .method(Method::GET)
                .uri(path)
                .header(df_playground::path::SEAT_KEY_HEADER, guest_key)
                .body(Body::empty())
                .unwrap();
            let guest_resp = forward_http(&state, guest_req, path.to_owned()).await;
            assert_eq!(guest_resp.status(), StatusCode::FORBIDDEN, "path={path}");
        }
        assert!(
            captured.try_recv().is_err(),
            "refused /battle/hand/ requests must never reach upstream"
        );

        // Authorized host seat may query `/battle/hand/tavern` without `?hero=`.
        let host_req = Request::builder()
            .method(Method::GET)
            .uri("/battle/hand/tavern")
            .header(df_playground::path::SEAT_KEY_HEADER, host_key)
            .body(Body::empty())
            .unwrap();
        let host_resp = forward_http(&state, host_req, "/battle/hand/tavern".to_owned()).await;
        assert_eq!(host_resp.status(), StatusCode::NO_CONTENT);
        assert!(captured.recv().await.is_some());

        upstream.abort();
    }

    #[tokio::test]
    async fn held_seat_is_rejected_across_all_battle_proxy_http_and_ws_auth_paths() {
        use crate::engine::fence::{FenceUpdate, HoldKey};
        use df_table::identity::SeatId;

        let running = crate::test_support::start(&crate::test_support::STARTER_FILES).await;
        let state = &running.state;
        let seat_key = df_playground::seat::wire::hex_digits(&[214_u8; 32]);
        {
            let mut open = state.seats().open().await.expect("opens book");
            open.books().seat(
                &crate::seat::key::KeyHash::of(&seat_key),
                1,
                crate::seat::book::Holder::Guest,
                "HeldHost",
                1,
            );
            open.save(crate::seat::book::Book::Seats)
                .await
                .expect("saves seats");
        }
        let _ = state.seats().take_host(1);
        let mut mapping = std::collections::BTreeMap::new();
        mapping.insert(1, "hero-1".to_owned());
        state.battle_session().set_test_active(mapping);

        let mut headers = HeaderMap::new();
        headers.insert(
            df_playground::path::SEAT_KEY_HEADER,
            HeaderValue::from_str(&seat_key).expect("header"),
        );

        // Before holding seat 1, WS auth and HTTP auth succeed.
        let (ws_auth, _, _) = authorize_battle_ws(state, &headers, None)
            .await
            .expect("unheld seat authorizes battle WS");
        assert!(is_battle_ws_still_authorized(state, &ws_auth).await);
        assert!(
            enforce_seat_hero_ownership_for(state, &headers, Some("hero-1"))
                .await
                .is_ok()
        );

        // Hold seat 1 via engine custody fence: EVERY battle proxy auth path must reject it.
        let engine = state.engine().expect("dev engine runs");
        let hold = HoldKey::SeatHeld {
            seat: SeatId::new(1),
        };
        engine
            .fence(FenceUpdate::Hold { hold })
            .await
            .expect("holds seat");

        assert!(
            authorize_battle_ws(state, &headers, None).await.is_err(),
            "held seat must not open battle WS"
        );
        assert!(
            !is_battle_ws_still_authorized(state, &ws_auth).await,
            "held seat must terminate existing battle WS"
        );
        assert!(
            enforce_seat_hero_ownership_for(state, &headers, Some("hero-1"))
                .await
                .is_err()
        );
        assert!(enforce_hand_unscoped_auth(state, &headers).await.is_err());
        assert!(enforce_battle_read_auth(state, &headers).await.is_err());
        assert!(enforce_telemetry_log_auth(state, &headers).await.is_err());
        assert!(
            enforce_seated_battle_post(state, &headers, false)
                .await
                .is_err()
        );
        assert!(
            enforce_seated_battle_post(state, &headers, true)
                .await
                .is_err()
        );
        assert!(precheck_seat_battle_hero(state, &headers).await.is_err());
        assert!(resolve_seated_battle_hero(state, &headers).await.is_none());
    }

    #[tokio::test]
    async fn idle_battle_refuses_ws_and_http_forwarding_and_level_transition_revokes_ws() {
        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        let seat1_key = "7777777777777777777777777777777777777777777777777777777777777777";
        {
            let mut open = state.seats().open().await.unwrap();
            open.books().seat(
                &KeyHash::of(seat1_key),
                1,
                crate::seat::book::Holder::Guest,
                "Alice",
                1,
            );
            open.save(crate::seat::book::Book::Seats).await.unwrap();
        }

        let mut disp_headers = HeaderMap::new();
        disp_headers.insert(
            HeaderName::from_static(crate::state::DISPLAY_TOKEN_HEADER),
            HeaderValue::from_str(state.display_token()).unwrap(),
        );
        let mut seat_headers = HeaderMap::new();
        seat_headers.insert(
            df_playground::path::SEAT_KEY_HEADER,
            HeaderValue::from_static(seat1_key),
        );

        // Idle battle refuses WS upgrades for display and seat with 409 Conflict.
        let disp_idle_err = authorize_battle_ws(&state, &disp_headers, None)
            .await
            .unwrap_err();
        assert_eq!(disp_idle_err.status(), StatusCode::CONFLICT);
        let seat_idle_err = authorize_battle_ws(&state, &seat_headers, None)
            .await
            .unwrap_err();
        assert_eq!(seat_idle_err.status(), StatusCode::CONFLICT);

        // Idle battle refuses HTTP forwarding with 409 Conflict without contacting upstream.
        let idle_http = Request::builder()
            .method(Method::GET)
            .uri("/battle/state/church")
            .header(crate::state::DISPLAY_TOKEN_HEADER, state.display_token())
            .body(Body::empty())
            .unwrap();
        let idle_resp = forward_http(&state, idle_http, "/battle/state/church".to_owned()).await;
        assert_eq!(idle_resp.status(), StatusCode::CONFLICT);

        // Start battle on `church`; authorize display and seat WS tunnels.
        let mut mapping = std::collections::BTreeMap::new();
        mapping.insert(1, "hero-1".to_owned());
        state.battle_session().set_test_active_level_url(
            "church",
            crate::battle_session::DEFAULT_BATTLE_URL.to_owned(),
            mapping.clone(),
        );
        let (disp_auth, _, _) = authorize_battle_ws(&state, &disp_headers, None)
            .await
            .expect("display authorized on church");
        let (seat_auth, _, _) = authorize_battle_ws(&state, &seat_headers, None)
            .await
            .expect("seat authorized on church");
        assert!(is_battle_ws_still_authorized(&state, &disp_auth).await);
        assert!(is_battle_ws_still_authorized(&state, &seat_auth).await);

        // Transitioning active battle from `church` to `crypt` revokes stale `church` WS tunnels.
        state.battle_session().set_test_active_level_url(
            "crypt",
            crate::battle_session::DEFAULT_BATTLE_URL.to_owned(),
            mapping,
        );
        assert!(
            !is_battle_ws_still_authorized(&state, &disp_auth).await,
            "display WS tunnel bound to church must be revoked on transition to crypt"
        );
        assert!(
            !is_battle_ws_still_authorized(&state, &seat_auth).await,
            "seat WS tunnel bound to church must be revoked on transition to crypt"
        );
    }

    #[tokio::test]
    async fn proxied_battle_response_strips_cleartext_ws_csp_on_https_and_public_requests() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0_u8; 2048];
                    let _ = socket.read(&mut buf).await;
                    let resp = concat!(
                        "HTTP/1.1 200 OK\r\n",
                        "Content-Type: text/html\r\n",
                        "Content-Security-Policy: default-src 'self'; \
                         script-src 'self' 'wasm-unsafe-eval'; ",
                        "connect-src 'self' ws: wss:; object-src 'none'\r\n",
                        "Content-Length: 2\r\n\r\nok"
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        state
            .battle_session()
            .set_test_active_url(format!("http://{addr}"), std::collections::BTreeMap::new());

        // Public host request: upstream `ws:` must be stripped from Content-Security-Policy.
        let req = Request::builder()
            .method(Method::GET)
            .uri("/battle/state/church")
            .header(header::HOST, "play.dungeonflux.com")
            .header(crate::state::DISPLAY_TOKEN_HEADER, state.display_token())
            .body(Body::empty())
            .unwrap();
        let resp = forward_http(&state, req, "/battle/state/church".to_owned()).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let csp = resp
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .and_then(|v| v.to_str().ok())
            .expect("CSP present");
        assert!(
            !csp.contains("ws:"),
            "public proxied battle response must never leak cleartext ws:: {csp}"
        );
        assert!(csp.contains("connect-src 'self' wss:"));

        // Loopback host with X-Forwarded-Proto: https also strips `ws:`.
        let req_https = Request::builder()
            .method(Method::GET)
            .uri("/battle/state/church")
            .header(header::HOST, "127.0.0.1:7891")
            .header("x-forwarded-proto", "https")
            .header(crate::state::DISPLAY_TOKEN_HEADER, state.display_token())
            .body(Body::empty())
            .unwrap();
        let resp_https = forward_http(&state, req_https, "/battle/state/church".to_owned()).await;
        assert_eq!(resp_https.status(), StatusCode::OK);
        let csp_https = resp_https
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .and_then(|v| v.to_str().ok())
            .expect("CSP present");
        assert!(
            !csp_https.contains("ws:"),
            "HTTPS proxied battle response must never leak cleartext ws:: {csp_https}"
        );

        server.abort();
    }

    #[test]
    fn ws_origin_allowed_for_rejects_duplicate_host_origin_and_sec_fetch_site() {
        let mut dup_host = HeaderMap::new();
        dup_host.append(header::HOST, HeaderValue::from_static("127.0.0.1:7979"));
        dup_host.append(header::HOST, HeaderValue::from_static("evil.example"));
        dup_host.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:7979"),
        );
        assert!(!ws_origin_allowed_for(&dup_host, false, None));

        let mut dup_origin = HeaderMap::new();
        dup_origin.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7979"));
        dup_origin.append(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:7979"),
        );
        dup_origin.append(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.example"),
        );
        assert!(!ws_origin_allowed_for(&dup_origin, false, None));

        let mut dup_site = HeaderMap::new();
        dup_site.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7979"));
        dup_site.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:7979"),
        );
        dup_site.append("sec-fetch-site", HeaderValue::from_static("same-origin"));
        dup_site.append("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert!(!ws_origin_allowed_for(&dup_site, false, None));
    }

    #[tokio::test]
    async fn post_error_after_upstream_execution_is_not_retried() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let post_hits = Arc::new(AtomicUsize::new(0));
        let post_hits_srv = Arc::clone(&post_hits);

        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let hits = Arc::clone(&post_hits_srv);
                tokio::spawn(async move {
                    let mut buf = [0_u8; 4096];
                    while let Ok(n) = socket.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        if buf[..n].starts_with(b"POST ") {
                            // Upstream runs the mutation, then drops the socket before replying.
                            hits.fetch_add(1, Ordering::SeqCst);
                            let _ = socket.shutdown().await;
                            break;
                        }
                        let resp = concat!(
                            "HTTP/1.1 200 OK\r\nConnection: keep-alive\r\n",
                            "Content-Length: 2\r\n\r\nok"
                        );
                        if socket.write_all(resp.as_bytes()).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        state
            .battle_session()
            .set_test_active_url(format!("http://{addr}"), std::collections::BTreeMap::new());

        // Warm a live keep-alive socket into `UPSTREAM_HTTP_POOL` for this upstream address.
        let get_req = Request::builder()
            .method(Method::GET)
            .uri("/battle/state/church")
            .header(crate::state::DISPLAY_TOKEN_HEADER, state.display_token())
            .body(Body::empty())
            .unwrap();
        let get_resp = forward_http(&state, get_req, "/battle/state/church".to_owned()).await;
        assert_eq!(get_resp.status(), StatusCode::OK);
        let body = to_bytes(get_resp.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"ok");

        // Now send a POST whose upstream executes and closes without replying -> must NOT retry!
        let post_req = Request::builder()
            .method(Method::POST)
            .uri("/battle/vfx-log/church")
            .header(crate::state::DISPLAY_TOKEN_HEADER, state.display_token())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"event":"strike"}"#))
            .unwrap();
        let post_resp = forward_http(&state, post_req, "/battle/vfx-log/church".to_owned()).await;
        assert_eq!(post_resp.status(), StatusCode::BAD_GATEWAY);
        assert_eq!(
            post_hits.load(Ordering::SeqCst),
            1,
            "non-idempotent POST must never be retried after upstream execution"
        );

        server.abort();
    }

    #[tokio::test]
    async fn pop_idle_upstream_discards_half_closed_and_buffered_sockets() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let key = format!("probe-test-{addr}");

        // 1. Clean idle socket (peer stays open and sends nothing -> WouldBlock).
        let (clean_client, clean_server) =
            tokio::try_join!(TcpStream::connect(addr), listener.accept()).unwrap();
        let clean_local = clean_client.local_addr().unwrap();

        // 2. Dirty socket with unexpected buffered bytes from peer (`Ok(1)`).
        let (dirty_client, (mut dirty_server, _)) =
            tokio::try_join!(TcpStream::connect(addr), listener.accept()).unwrap();
        dirty_server.write_all(b"X").await.unwrap();
        dirty_client.readable().await.unwrap();

        // 3. Half-closed socket where peer sent FIN (`Ok(0)`).
        let (closed_client, (closed_server, _)) =
            tokio::try_join!(TcpStream::connect(addr), listener.accept()).unwrap();
        drop(closed_server);
        closed_client.readable().await.unwrap();

        // Push clean first, then dirty, then half-closed so LIFO pops closed -> dirty -> clean.
        return_idle_upstream(&key, clean_client);
        return_idle_upstream(&key, dirty_client);
        return_idle_upstream(&key, closed_client);

        let popped = pop_idle_upstream(&key).expect("must return clean idle socket");
        assert_eq!(
            popped.local_addr().unwrap(),
            clean_local,
            "pop_idle_upstream must skip half-closed and buffered sockets"
        );
        assert!(pop_idle_upstream(&key).is_none());

        drop(clean_server);
        drop(dirty_server);
    }

    #[tokio::test]
    async fn proxy_blocks_internal_host_only_battle_routes_with_403() {
        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        state.battle_session().set_test_active_level_url(
            "34eb266d",
            crate::battle_session::DEFAULT_BATTLE_URL.to_owned(),
            std::collections::BTreeMap::from([(1, "hero-1".to_owned())]),
        );

        for (method, path) in [
            (Method::POST, "/battle/launch/34eb266d"),
            (Method::POST, "/battle/launch"),
            (Method::POST, "/battle/pool/34eb266d"),
            (Method::POST, "/battle/pool"),
            (Method::GET, "/battle/spend/34eb266d"),
            (Method::GET, "/battle/spend"),
        ] {
            let req = Request::builder()
                .method(method)
                .uri(path)
                .header(crate::state::DISPLAY_TOKEN_HEADER, state.display_token())
                .body(Body::empty())
                .unwrap();
            let resp = forward_http(&state, req, path.to_owned()).await;
            assert_eq!(
                resp.status(),
                StatusCode::FORBIDDEN,
                "internal host battle path {path} must be blocked with 403"
            );
        }
    }
}
