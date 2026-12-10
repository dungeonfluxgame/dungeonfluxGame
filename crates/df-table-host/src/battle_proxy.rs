//! Same-origin reverse proxy for `df-battle` HTTP and WebSocket (`/battle/grpc`) traffic.
//!
//! Real phones on LAN or behind an HTTPS tunnel connect to `df-table`'s player listener (one
//! origin, one port). Mounting this proxy on both the dev and player listeners lets the TV
//! (`/battle?level=...`) and every player phone (`/hand?level=...&hero=...`) load the 3D
//! battlefield, its WASM package (`/pkg/*`), assets (`/battle/*`), and live gRPC-over-WebSocket
//! stream (`/battle/grpc`) without ever reaching out to `127.0.0.1:7892`.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;

use crate::battle_session::{
    BATTLE_ROLE_DISPLAY, BATTLE_ROLE_HOST, BATTLE_SEAT_GRANT_HEADER, parse_http_host_port,
};
use crate::state::AppState;

const PROXY_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REQUEST_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_RESPONSE_BODY_BYTES: usize = 64 * 1024 * 1024;
const MAX_UPGRADE_HEAD_BYTES: usize = 16 * 1024;
const MAX_WS_PROXY_CONNECTIONS: usize = 64;
const HTTP_SEAT_GRANT_TTL_MS: u64 = 5 * 60 * 1_000;
const WS_SEAT_GRANT_TTL_MS: u64 = 2 * 60 * 60 * 1_000;

static WS_PROXY_PERMITS: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(MAX_WS_PROXY_CONNECTIONS)));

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

pub(crate) fn ws_origin_allowed(headers: &HeaderMap) -> bool {
    // Enforce Sec-Fetch-Site when sent by browsers: only same-origin or direct navigation (none).
    if let Some(site_header) = headers.get("sec-fetch-site") {
        let Ok(site) = site_header.to_str() else {
            return false;
        };
        if !matches!(site.trim(), "same-origin" | "none") {
            return false;
        }
    }
    let forwarded_https = match headers.get("x-forwarded-proto") {
        None => None,
        Some(value) => {
            let Ok(text) = value.to_str() else {
                return false;
            };
            let first = text.split(',').next().unwrap_or("").trim();
            if first.eq_ignore_ascii_case("https") {
                Some(true)
            } else if first.eq_ignore_ascii_case("http") {
                Some(false)
            } else {
                return false;
            }
        }
    };
    let Some(origin_header) = headers.get(header::ORIGIN) else {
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
    if let Some(request_https) = forwarded_https
        && origin_https != request_https
    {
        return false;
    }
    let origin_default_port = if origin_https { 443_u16 } else { 80_u16 };
    let origin_authority = rest.split('/').next().unwrap_or("");
    if origin_authority.is_empty() {
        return false;
    }
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    same_authority(
        origin_authority,
        host.trim(),
        origin_default_port,
        forwarded_https,
    )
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
    if let Some(seat_key) = headers.get(df_playground::path::SEAT_KEY_HEADER)
        && let Ok(text) = seat_key.to_str()
    {
        req_head.push_str(df_playground::path::SEAT_KEY_HEADER);
        req_head.push_str(": ");
        req_head.push_str(text);
        req_head.push_str("\r\n");
    }
    // Never forward any client-supplied battle seat grant; inject only a freshly minted grant.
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
    let mut head = format!("{method} {target} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    if *method == Method::POST {
        head.push_str(&format!("Content-Length: {body_len}\r\n"));
    }
    for name in [
        header::CONTENT_TYPE,
        header::ACCEPT,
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
    if let Some(seat_key) = headers.get(df_playground::path::SEAT_KEY_HEADER)
        && let Ok(text) = seat_key.to_str()
    {
        head.push_str(df_playground::path::SEAT_KEY_HEADER);
        req_push_value(&mut head, text);
    }
    // Never forward any client-supplied battle seat grant; inject only a freshly minted grant.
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

async fn resolve_seated_battle_hero(
    state: &AppState,
    headers: &HeaderMap,
) -> Option<(u64, String)> {
    let seat = state.seat_of_headers(headers).await?;
    let status = state.battle_session().status();
    if !status.active {
        return None;
    }
    let hero = status.seat_actors.get(&seat)?.clone();
    Some((seat, hero))
}

async fn proxy_grpc_websocket(
    State(state): State<Arc<AppState>>,
    mut request: Request,
) -> Response {
    // Strip any client-supplied battle seat grant header before further processing.
    request.headers_mut().remove(BATTLE_SEAT_GRANT_HEADER);
    if !ws_origin_allowed(request.headers()) {
        state
            .record_line("BATTLE proxy_refused route=grpc cause=cross_origin_websocket".to_owned());
        return (
            StatusCode::FORBIDDEN,
            "cross-origin websocket upgrade refused",
        )
            .into_response();
    }
    let Ok(permit) = Arc::clone(&*WS_PROXY_PERMITS).try_acquire_owned() else {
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

    // Mint a 2-hour battle seat grant only if the caller holds a valid seat mapped to a hero;
    // unauthenticated / TV callers receive no grant so upstream allows WatchBattle but denies
    // WatchHand.
    let seat_grant = resolve_seated_battle_hero(&state, request.headers())
        .await
        .and_then(|(seat, hero)| {
            state
                .battle_session()
                .mint_seat_grant(seat, &hero, WS_SEAT_GRANT_TTL_MS)
        });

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

    let req_head = build_upstream_ws_head(&target, &addr, request.headers(), seat_grant.as_deref());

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

    let on_upgrade = hyper::upgrade::on(&mut request);
    tokio::spawn(async move {
        let _permit = permit;
        let Ok(upgraded) = on_upgrade.await else {
            return;
        };
        let mut client = TokioIo::new(upgraded);
        if !leftover.is_empty() && client.write_all(&leftover).await.is_err() {
            return;
        }
        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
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

    // Strip any client-supplied battle seat grant header before authorization and forwarding.
    let mut headers = request.headers().clone();
    headers.remove(BATTLE_SEAT_GRANT_HEADER);
    let body_bytes = match to_bytes(request.into_body(), MAX_REQUEST_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    };

    let mut authorized_seat_hero: Option<(u64, String)> = None;

    // Enforce seat-to-hero ownership on read-only hand views when a specific `?hero=<id>` is
    // requested so another seat or unauthenticated caller cannot read a hero's tactical hand.
    if matches!(method, Method::GET | Method::HEAD)
        && let Some(hero_param) = hand_view_hero_query(&target)
    {
        let requested_hero = match hero_param {
            Ok(hero) => hero,
            Err(()) => {
                return (StatusCode::BAD_REQUEST, "invalid hero query parameter").into_response();
            }
        };
        match enforce_seat_hero_ownership_for(state, &headers, Some(&requested_hero)).await {
            Ok(pair) => authorized_seat_hero = Some(pair),
            Err(response) => return response,
        }
    }

    // Enforce authorization on EVERY mutating battle POST:
    // - hand actions verify per-seat hero ownership;
    // - battle telemetry logs (`/battle/{vfx,audio,finisher}-log/*`) require either a valid seat
    //   key or valid display token so unauthenticated callers cannot release intro holds;
    // - other mutating POSTs (such as gauntlet wave advancement) require a seated player (and
    //   fail closed to the assigned host seat for gauntlet routes).
    if method == Method::POST {
        if is_hand_action_path(&target) {
            match enforce_seat_hero_ownership(state, &headers, &body_bytes).await {
                Ok(pair) => authorized_seat_hero = Some(pair),
                Err(response) => return response,
            }
        } else if is_telemetry_log_path(&target) {
            match enforce_seat_or_display_auth(state, &headers).await {
                Ok(pair) => authorized_seat_hero = Some(pair),
                Err(response) => return response,
            }
        } else {
            let is_gauntlet = is_gauntlet_action_path(&target);
            match enforce_seated_battle_post(state, &headers, is_gauntlet).await {
                Ok(seat) => {
                    if is_gauntlet {
                        authorized_seat_hero = Some((seat, BATTLE_ROLE_HOST.to_owned()));
                    }
                }
                Err(response) => return response,
            }
        }
    }

    if authorized_seat_hero.is_none() {
        authorized_seat_hero = resolve_seated_battle_hero(state, &headers).await;
    }
    let seat_grant = authorized_seat_hero.and_then(|(seat, hero)| {
        state
            .battle_session()
            .mint_seat_grant(seat, &hero, HTTP_SEAT_GRANT_TTL_MS)
    });

    let head = build_upstream_http_head(
        &method,
        &target,
        &addr,
        body_bytes.len(),
        &headers,
        seat_grant.as_deref(),
    );

    let exchange = async {
        let mut stream = TcpStream::connect(&addr)
            .await
            .map_err(|error| format!("df-battle unreachable at {addr}: {error}"))?;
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
        let mut raw = Vec::with_capacity(8192);
        let mut chunk = [0_u8; 16 * 1024];
        loop {
            let read = stream
                .read(&mut chunk)
                .await
                .map_err(|error| error.to_string())?;
            if read == 0 {
                break;
            }
            if raw.len().saturating_add(read) > MAX_RESPONSE_BODY_BYTES {
                return Err("upstream response exceeded proxy limit".to_owned());
            }
            raw.extend_from_slice(&chunk[..read]);
        }
        parse_upstream_response(&raw, method == Method::HEAD)
    };

    match tokio::time::timeout(PROXY_TIMEOUT, exchange).await {
        Ok(Ok((status, resp_headers, body))) => {
            let mut builder = Response::builder().status(status);
            for (name, value) in &resp_headers {
                if !is_hop_by_hop(name) {
                    builder = builder.header(name, value);
                }
            }
            builder
                .body(Body::from(body))
                .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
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
    path.split('/').any(|segment| segment == "..")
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

fn is_gauntlet_action_path(target: &str) -> bool {
    let path = target.split('?').next().unwrap_or(target);
    path.starts_with("/battle/gauntlet/")
}

fn battle_reject(code: &str, message: String) -> Response {
    let payload = serde_json::json!({
        "outcome": "rejected",
        "error": code,
        "message": message,
    });
    (StatusCode::FORBIDDEN, axum::Json(payload)).into_response()
}

async fn enforce_seat_or_display_auth(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(u64, String), Response> {
    if let Some(seat) = state.seat_of_headers(headers).await {
        return Ok((seat, BATTLE_ROLE_DISPLAY.to_owned()));
    }
    if state.has_valid_display_token(headers) {
        return Ok((0, BATTLE_ROLE_DISPLAY.to_owned()));
    }
    Err(battle_reject(
        "auth_required",
        "A valid seat key or display token is required for battle telemetry routes.".to_owned(),
    ))
}

async fn enforce_seated_battle_post(
    state: &AppState,
    headers: &HeaderMap,
    require_host: bool,
) -> Result<u64, Response> {
    let Some(seat) = state.seat_of_headers(headers).await else {
        return Err(battle_reject(
            "seat_required",
            "Join a seat on your phone before changing battle state.".to_owned(),
        ));
    };
    if require_host && state.seats().host_seat() != Some(seat) {
        return Err(battle_reject(
            "host_only",
            "Only the host seat can advance the battle gauntlet.".to_owned(),
        ));
    }
    Ok(seat)
}

async fn enforce_seat_hero_ownership(
    state: &AppState,
    headers: &HeaderMap,
    body_bytes: &[u8],
) -> Result<(u64, String), Response> {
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
) -> Result<(u64, String), Response> {
    let Some(seat) = state.seat_of_headers(headers).await else {
        return Err(battle_reject(
            "seat_required",
            "Join a seat on your phone to control a battle hero.".to_owned(),
        ));
    };
    let status = state.battle_session().status();
    if !status.active {
        return Err(battle_reject(
            "battle_inactive",
            "No active battle session is running.".to_owned(),
        ));
    }
    let Some(expected_hero) = status.seat_actors.get(&seat) else {
        return Err(battle_reject(
            "not_your_hero",
            format!("Seat {seat} does not control a hero in this battle."),
        ));
    };
    if requested_hero != Some(expected_hero.as_str()) {
        let requested = requested_hero.unwrap_or("none");
        return Err(battle_reject(
            "not_your_hero",
            format!("Seat {seat} plays {expected_hero}, not {requested}."),
        ));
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
        let minted =
            crate::battle_session::mint_battle_seat_grant(secret, 1, "hero-1", 9_999_999_999_999)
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
            Some((1, "hero-1".to_owned()))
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
        let unauth = enforce_seat_or_display_auth(&state, &HeaderMap::new())
            .await
            .unwrap_err();
        assert_eq!(unauth.status(), StatusCode::FORBIDDEN);

        // Display token header and cookie both authorize telemetry log POSTs.
        let mut display_header = HeaderMap::new();
        display_header.insert(
            HeaderName::from_static(crate::state::DISPLAY_TOKEN_HEADER),
            HeaderValue::from_str(state.display_token()).unwrap(),
        );
        assert!(
            enforce_seat_or_display_auth(&state, &display_header)
                .await
                .is_ok()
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
        assert!(
            enforce_seat_or_display_auth(&state, &display_cookie)
                .await
                .is_ok()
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
        assert!(
            enforce_seat_or_display_auth(&state, &seat1_headers)
                .await
                .is_ok()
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
            Some((1, BATTLE_ROLE_HOST.to_owned()))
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

        // Display-authenticated telemetry POSTs mint `(0, "*display")` for all 3 log routes.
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
                Some((0, BATTLE_ROLE_DISPLAY.to_owned())),
                "path={path}"
            );
        }

        // Seated phone telemetry POST mints `(1, "*display")` (least privilege, not hero grant).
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
            .expect("upstream captured seated telemetry");
        let grant = extract_grant_header(&raw).expect("minted seated display grant header");
        assert_eq!(
            crate::battle_session::verify_battle_seat_grant(&secret, &grant, 1),
            Some((1, BATTLE_ROLE_DISPLAY.to_owned()))
        );

        upstream_task.abort();
    }
}
