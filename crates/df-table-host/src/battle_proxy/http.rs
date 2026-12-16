//! Keep-alive HTTP/1.1 forwarding, header parsing, and streaming body proxying for `df-battle`.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes, to_bytes};
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::battle_session::{BATTLE_ROLE_HOST, BATTLE_SEAT_GRANT_HEADER};
use crate::state::AppState;

use super::auth::{
    battle_reject, enforce_battle_read_auth, enforce_hand_unscoped_auth,
    enforce_seat_hero_ownership, enforce_seat_hero_ownership_for, enforce_seated_battle_post,
    enforce_telemetry_log_auth, hand_view_hero_query, has_dot_dot_segment,
    is_battle_state_read_path, is_gauntlet_action_path, is_hand_action_path, is_hand_path,
    is_internal_host_battle_path, is_telemetry_log_path, precheck_seat_battle_hero,
    resolve_seated_battle_hero, seated_hero_or_seat_role,
};
use super::{
    MAX_UPGRADE_HEAD_BYTES, PROXY_TIMEOUT, append_forwarded_headers, bad_gateway_response,
    dev_playground_battle_level, gateway_timeout_response, inactive_battle_response,
    resolve_upstream_addr,
};

pub(super) const MAX_REQUEST_BODY_BYTES: usize = 256 * 1024;
const MAX_CHUNKED_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_RESPONSE_BODY_BYTES: usize = 64 * 1024 * 1024;
const MAX_IDLE_UPSTREAM_CONNS: usize = 16;
const MAX_UPSTREAM_POOL_HOSTS: usize = 8;
const UPSTREAM_IDLE_TTL: Duration = Duration::from_secs(30);
const STREAM_CHUNK_BYTES: usize = 32 * 1024;
const HTTP_SEAT_GRANT_TTL_MS: u64 = 5 * 60 * 1_000;

type UpstreamHttpPool = HashMap<String, Vec<(TcpStream, Instant)>>;

static UPSTREAM_HTTP_POOL: OnceLock<Mutex<UpstreamHttpPool>> = OnceLock::new();

pub(super) fn pop_idle_upstream(addr: &str) -> Option<TcpStream> {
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

pub(super) fn return_idle_upstream(addr: &str, stream: TcpStream) {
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

pub(super) fn build_upstream_http_head(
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
    append_forwarded_headers(
        &mut head,
        headers,
        &[
            header::CONTENT_TYPE,
            header::ACCEPT,
            header::ACCEPT_ENCODING,
            header::RANGE,
            header::IF_NONE_MATCH,
        ],
        seat_grant,
    );
    head
}

async fn write_http_request(
    stream: &mut TcpStream,
    head: &str,
    body_bytes: &[u8],
) -> std::io::Result<()> {
    stream.write_all(head.as_bytes()).await?;
    if !body_bytes.is_empty() {
        stream.write_all(body_bytes).await?;
    }
    Ok(())
}

/// Forwards loopback developer battle-scene configuration routes (`/dev/battle/replays/load`,
/// `/dev/battle/timeline/*`, `/dev/battle/pause`, `/dev/battle/step`, `/dev/battle/reset`,
/// `/dev/battle/config`, `/dev/battle/control`, `/dev/battle/finisher`, `/dev/battle/audio-mix/*`)
/// to `df-battle` when an active battle session or Playground battle preview is open.
#[cfg(feature = "dev-surfaces")]
pub(super) async fn forward_dev_control_http(
    state: &AppState,
    request: Request,
    target: String,
) -> Response {
    let addr = match resolve_upstream_addr(state, "dev_control") {
        Ok(addr) => addr,
        Err(response) => return response,
    };
    let method = request.method().clone();
    if !matches!(method, Method::GET | Method::POST | Method::HEAD) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    if has_dot_dot_segment(&target) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let session_active = state.battle_session().status().active;
    let preview_level = if session_active {
        None
    } else {
        dev_playground_battle_level(state)
    };
    if !session_active && preview_level.is_none() {
        return inactive_battle_response();
    }
    let mut headers = request.headers().clone();
    headers.remove(BATTLE_SEAT_GRANT_HEADER);
    let body_bytes = match to_bytes(request.into_body(), MAX_REQUEST_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    };
    let seat_grant = state
        .battle_session()
        .mint_seat_grant(1, BATTLE_ROLE_HOST, HTTP_SEAT_GRANT_TTL_MS)
        .or_else(|| {
            let level = preview_level.as_deref()?;
            state.battle_session().mint_seat_grant_for_level(
                1,
                BATTLE_ROLE_HOST,
                level,
                HTTP_SEAT_GRANT_TTL_MS,
            )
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
        let _ = stream.set_nodelay(true);
        write_http_request(&mut stream, &head, &body_bytes)
            .await
            .map_err(|error| error.to_string())?;
        let (status, resp_headers, leftover) = read_response_head(&mut stream).await?;
        Ok::<_, String>((stream, status, resp_headers, leftover))
    };
    match tokio::time::timeout(PROXY_TIMEOUT, exchange).await {
        Ok(Ok((mut stream, status, resp_headers, mut body))) => {
            let mut buf = [0_u8; 8192];
            while body.len() < MAX_CHUNKED_RESPONSE_BYTES {
                match stream.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => body.extend_from_slice(&buf[..n]),
                }
            }
            let mut builder = Response::builder().status(status);
            for (name, value) in &resp_headers {
                if !matches!(
                    *name,
                    header::TRANSFER_ENCODING | header::CONTENT_LENGTH | header::CONNECTION
                ) {
                    builder = builder.header(name, value);
                }
            }
            builder
                .body(Body::from(body))
                .unwrap_or_else(|_| bad_gateway_response())
        }
        Ok(Err(detail)) => {
            state.record_line(format!(
                "BATTLE proxy_error route=dev_control addr={addr} detail={detail}"
            ));
            bad_gateway_response()
        }
        Err(_) => gateway_timeout_response(),
    }
}

pub(super) async fn forward_http(state: &AppState, request: Request, target: String) -> Response {
    let addr = match resolve_upstream_addr(state, "http") {
        Ok(addr) => addr,
        Err(response) => return response,
    };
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

    let session_active = state.battle_session().status().active;
    let preview_level = if session_active {
        None
    } else {
        dev_playground_battle_level(state)
    };
    if !session_active && preview_level.is_none() {
        return inactive_battle_response();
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
        let grant = state
            .battle_session()
            .mint_seat_grant(seat, &hero, HTTP_SEAT_GRANT_TTL_MS)
            .or_else(|| {
                let level = preview_level.as_deref()?;
                state.battle_session().mint_seat_grant_for_level(
                    seat,
                    &hero,
                    level,
                    HTTP_SEAT_GRANT_TTL_MS,
                )
            });
        let Some(grant) = grant else {
            return inactive_battle_response();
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
            if write_http_request(&mut pooled, &head, &body_bytes)
                .await
                .is_ok()
                && let Ok((status, resp_headers, leftover)) = read_response_head(&mut pooled).await
            {
                return Ok::<_, String>((pooled, status, resp_headers, leftover));
            }
        }
        let mut stream = TcpStream::connect(&addr)
            .await
            .map_err(|error| format!("df-battle unreachable at {addr}: {error}"))?;
        let _ = stream.set_nodelay(true);
        write_http_request(&mut stream, &head, &body_bytes)
            .await
            .map_err(|error| error.to_string())?;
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
                return bad_gateway_response();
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
            bad_gateway_response()
        }
        Err(_) => {
            state.record_line(format!(
                "BATTLE proxy_error route=http addr={addr} cause=timeout"
            ));
            gateway_timeout_response()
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

pub(super) async fn read_response_head(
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
pub(super) fn parse_upstream_response(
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
