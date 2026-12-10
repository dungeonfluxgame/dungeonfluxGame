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

use crate::battle_session::parse_http_host_port;
use crate::state::AppState;

const PROXY_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REQUEST_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_RESPONSE_BODY_BYTES: usize = 64 * 1024 * 1024;
const MAX_UPGRADE_HEAD_BYTES: usize = 16 * 1024;
const MAX_WS_PROXY_CONNECTIONS: usize = 64;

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

async fn proxy_grpc_websocket(
    State(state): State<Arc<AppState>>,
    mut request: Request,
) -> Response {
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
        if let Some(value) = request.headers().get(&name)
            && let Ok(text) = value.to_str()
        {
            req_head.push_str(name.as_str());
            req_head.push_str(": ");
            req_head.push_str(text);
            req_head.push_str("\r\n");
        }
    }
    if let Some(seat_key) = request.headers().get(df_playground::path::SEAT_KEY_HEADER)
        && let Ok(text) = seat_key.to_str()
    {
        req_head.push_str(df_playground::path::SEAT_KEY_HEADER);
        req_head.push_str(": ");
        req_head.push_str(text);
        req_head.push_str("\r\n");
    }
    req_head.push_str("\r\n");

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

    let headers = request.headers().clone();
    let body_bytes = match to_bytes(request.into_body(), MAX_REQUEST_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    };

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
        if let Err(response) =
            enforce_seat_hero_ownership_for(state, &headers, Some(&requested_hero)).await
        {
            return response;
        }
    }

    // Enforce seat authorization on every mutating battle POST except client telemetry logs:
    // hand actions verify per-seat hero ownership; other mutating POSTs (such as gauntlet wave
    // advancement) require a seated player (and the host seat when one is assigned).
    if method == Method::POST && !is_telemetry_log_path(&target) {
        let check = if is_hand_action_path(&target) {
            enforce_seat_hero_ownership(state, &headers, &body_bytes).await
        } else {
            enforce_seated_battle_post(state, &headers, is_gauntlet_action_path(&target)).await
        };
        if let Err(response) = check {
            return response;
        }
    }

    let mut head = format!("{method} {target} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    if method == Method::POST {
        head.push_str(&format!("Content-Length: {}\r\n", body_bytes.len()));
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
        head.push_str(": ");
        head.push_str(text);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");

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

async fn enforce_seated_battle_post(
    state: &AppState,
    headers: &HeaderMap,
    require_host: bool,
) -> Result<(), Response> {
    let reject = |code: &str, message: String| -> Response {
        let payload = serde_json::json!({
            "outcome": "rejected",
            "error": code,
            "message": message,
        });
        (StatusCode::FORBIDDEN, axum::Json(payload)).into_response()
    };
    let Ok(key) = crate::seat::key::KeyHash::from_headers(headers) else {
        return Err(reject(
            "seat_required",
            "Join a seat on your phone before changing battle state.".to_owned(),
        ));
    };
    let seat = {
        let Ok(mut open) = state.seats().open().await else {
            return Err(reject(
                "seat_check_failed",
                "Could not verify your seat.".to_owned(),
            ));
        };
        open.books().seat_of(&key).map(|record| record.seat)
    };
    let Some(seat) = seat else {
        return Err(reject(
            "seat_required",
            "Your phone does not hold a seat at this table.".to_owned(),
        ));
    };
    if require_host
        && let Some(host_seat) = state.seats().host_seat()
        && host_seat != seat
    {
        return Err(reject(
            "host_only",
            "Only the host seat can advance the battle gauntlet.".to_owned(),
        ));
    }
    Ok(())
}

async fn enforce_seat_hero_ownership(
    state: &AppState,
    headers: &HeaderMap,
    body_bytes: &[u8],
) -> Result<(), Response> {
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
) -> Result<(), Response> {
    let reject = |code: &str, message: String| -> Response {
        let payload = serde_json::json!({
            "outcome": "rejected",
            "error": code,
            "message": message,
        });
        (StatusCode::FORBIDDEN, axum::Json(payload)).into_response()
    };
    let Ok(key) = crate::seat::key::KeyHash::from_headers(headers) else {
        return Err(reject(
            "seat_required",
            "Join a seat on your phone to control a battle hero.".to_owned(),
        ));
    };
    let seat = {
        let Ok(mut open) = state.seats().open().await else {
            return Err(reject(
                "seat_check_failed",
                "Could not verify your seat.".to_owned(),
            ));
        };
        open.books().seat_of(&key).map(|record| record.seat)
    };
    let Some(seat) = seat else {
        return Err(reject(
            "seat_required",
            "Your phone does not hold a seat at this table.".to_owned(),
        ));
    };
    let status = state.battle_session().status();
    if !status.active {
        return Err(reject(
            "battle_inactive",
            "No active battle session is running.".to_owned(),
        ));
    }
    let Some(expected_hero) = status.seat_actors.get(&seat) else {
        return Err(reject(
            "not_your_hero",
            format!("Seat {seat} does not control a hero in this battle."),
        ));
    };
    if requested_hero != Some(expected_hero.as_str()) {
        let requested = requested_hero.unwrap_or("none");
        return Err(reject(
            "not_your_hero",
            format!("Seat {seat} plays {expected_hero}, not {requested}."),
        ));
    }
    Ok(())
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
}
