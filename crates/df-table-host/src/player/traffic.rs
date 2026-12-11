//! What the player listener sends phones, and the answers a phone already has.
//!
//! A JSON answer to a `GET` that succeeds carries an entity tag of its bytes, `Cache-Control:
//! private, no-cache` and `Vary` on the seat key header, so the phone's browser keeps it and asks
//! with `If-None-Match` next time; an answer whose bytes have not changed is a bodiless 304 that
//! keeps every other header (the signed media links among them). A phone that polls its seat's
//! view, its pages and the controls on a poor connection then costs a short answer a poll until
//! something changes. Nothing on the phone changes: the browser revalidates by itself.
//!
//! It counts every answer that passed the guard: how many, how many were 304, and the body bytes
//! sent (a streamed file counts its `Content-Length`; a stream of unknown length counts none). The
//! listener's watch writes them every `PLAYER_TRAFFIC_WINDOW` as `PLAYER traffic window_s=
//! requests= not_modified= bytes_out=` when there were any.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::body::{Body, HttpBody, to_bytes};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, ETAG, HeaderValue, IF_NONE_MATCH, VARY,
};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tokio::sync::Semaphore;

use df_playground::limits::{FRAME_REQUEST_TIMEOUT_MS, WORK_REQUEST_TIMEOUT_MS};
use df_playground::path::{
    LINK_HEADER, PLAY_CREATION_BACKSTORY_GENERATE, PLAY_LOOK, PLAY_SEAT_ACTION, PLAY_SEAT_ROLL,
    PLAY_SEAT_TRANSCRIBE, SEAT_KEY_HEADER, session_id_of_path, strip_session_prefix,
};
use df_table::ports::Clock as _;

use crate::limits::{MAXIMUM_PLAYER_REQUESTS, MAXIMUM_RESPONSE_BYTES};
use crate::observe::WallClock;
use crate::sessions::SessionRegistry;
use crate::state::{
    AppState, PrincipalTunnelLimiter, constant_time_eq, display_token_from_headers,
};

/// Maximum concurrent unauthenticated requests allowed on the player listener out of
/// [`MAXIMUM_PLAYER_REQUESTS`], reserving at least 48 slots for seated players and TV displays.
pub(crate) const MAX_UNAUTHENTICATED_PLAYER_REQUESTS: usize = 16;
/// Maximum concurrent unauthenticated requests allowed per client IP address.
pub(crate) const MAX_UNAUTHENTICATED_REQUESTS_PER_IP: usize = 4;

/// The answers the player listener sent since they were last taken, and the requests it turned
/// away: too many at once (`busy`) or too long (`timed_out`).
#[derive(Debug)]
pub(crate) struct PlayerTraffic {
    requests: AtomicU64,
    not_modified: AtomicU64,
    bytes_out: AtomicU64,
    busy: AtomicU64,
    timed_out: AtomicU64,
    /// The requests the listener may be answering at once (`MAXIMUM_PLAYER_REQUESTS`).
    slots: Arc<Semaphore>,
    /// Bounded sub-pool for unauthenticated requests (`MAX_UNAUTHENTICATED_PLAYER_REQUESTS`),
    /// ensuring unauthenticated long-polls can never starve seated players or TV displays.
    unauth_slots: Arc<Semaphore>,
    /// Per-client-IP concurrency cap for unauthenticated requests.
    unauth_per_ip: Arc<PrincipalTunnelLimiter>,
}

impl Default for PlayerTraffic {
    fn default() -> Self {
        Self {
            requests: AtomicU64::default(),
            not_modified: AtomicU64::default(),
            bytes_out: AtomicU64::default(),
            busy: AtomicU64::default(),
            timed_out: AtomicU64::default(),
            slots: Arc::new(Semaphore::new(MAXIMUM_PLAYER_REQUESTS)),
            unauth_slots: Arc::new(Semaphore::new(MAX_UNAUTHENTICATED_PLAYER_REQUESTS)),
            unauth_per_ip: Arc::new(PrincipalTunnelLimiter::new(
                MAX_UNAUTHENTICATED_REQUESTS_PER_IP,
            )),
        }
    }
}

/// One window's counts, taken from `PlayerTraffic`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TrafficCounts {
    pub(crate) requests: u64,
    pub(crate) not_modified: u64,
    pub(crate) bytes_out: u64,
    pub(crate) busy: u64,
    pub(crate) timed_out: u64,
}

impl PlayerTraffic {
    fn count(&self, not_modified: bool, bytes: u64) {
        self.requests.fetch_add(1, Ordering::Relaxed);
        if not_modified {
            self.not_modified.fetch_add(1, Ordering::Relaxed);
        }
        self.bytes_out.fetch_add(bytes, Ordering::Relaxed);
    }

    /// The counts so far, starting the next window at zero.
    pub(crate) fn take(&self) -> TrafficCounts {
        TrafficCounts {
            requests: self.requests.swap(0, Ordering::Relaxed),
            not_modified: self.not_modified.swap(0, Ordering::Relaxed),
            bytes_out: self.bytes_out.swap(0, Ordering::Relaxed),
            busy: self.busy.swap(0, Ordering::Relaxed),
            timed_out: self.timed_out.swap(0, Ordering::Relaxed),
        }
    }
}

impl TrafficCounts {
    /// The `PLAYER traffic` line of a window `window_s` seconds long, or none when nothing was
    /// sent in it.
    pub(crate) fn line(self, window_s: u64) -> Option<String> {
        (self.requests > 0 || self.busy > 0 || self.timed_out > 0).then(|| {
            format!(
                "PLAYER traffic window_s={window_s} requests={} not_modified={} bytes_out={} \
                 busy={} timed_out={}",
                self.requests, self.not_modified, self.bytes_out, self.busy, self.timed_out
            )
        })
    }
}

/// How long the player listener gives a request to be answered: a request that waits on work
/// (a recording written down, a look made, a roll, backstory generation, or a lobby/turn action)
/// gets the phone's own `WORK_REQUEST_TIMEOUT_MS`; any other gets `FRAME_REQUEST_TIMEOUT_MS`,
/// which covers the frame's long wait. The phone gives up at the same bounds, so the two ends
/// agree. Strips any `/s/<session_id>` prefix before matching so session-scoped work routes get
/// the full work deadline too.
fn deadline_of(method: &Method, path: &str) -> Duration {
    let inner = strip_session_prefix(path);
    let work = method == Method::POST
        && (inner.starts_with(PLAY_LOOK)
            || inner == PLAY_SEAT_TRANSCRIBE
            || inner == PLAY_SEAT_ACTION
            || inner == PLAY_SEAT_ROLL
            || inner == PLAY_CREATION_BACKSTORY_GENERATE);
    Duration::from_millis(if work {
        WORK_REQUEST_TIMEOUT_MS
    } else {
        FRAME_REQUEST_TIMEOUT_MS
    })
}

/// Whether the request carries a valid seat key, display token, or session-scoped signed grant
/// (header or cookie).
///
/// Verifies credentials against `AppState` (and signed session grants when `path` is scoped under
/// `/s/<session_id>/...`) so forged headers can never bypass unauthenticated pool isolation.
async fn is_authenticated_request(state: &AppState, path: &str, headers: &HeaderMap) -> bool {
    if state.has_valid_display_token(headers) {
        return true;
    }
    if crate::state::seat_key_from_headers(headers).is_some()
        && state.seat_of_headers(headers).await.is_some()
    {
        return true;
    }
    if let (Some(session_id), Some(secret)) = (session_id_of_path(path), state.account_secret()) {
        let now_ms = WallClock.now_ms();
        if let Some(display_token) = display_token_from_headers(headers)
            && df_campaign::account_grant::verify_display(
                &secret,
                display_token,
                session_id,
                now_ms,
            )
            .is_ok()
        {
            return true;
        }
        if let Some(link_token) = headers
            .get(LINK_HEADER)
            .and_then(|value| value.to_str().ok())
            && let Ok(claims) = df_campaign::account_grant::verify(&secret, link_token, now_ms)
            && claims
                .table_id
                .as_deref()
                .is_some_and(|tid| constant_time_eq(tid.as_bytes(), session_id.as_bytes()))
        {
            return true;
        }
    }
    false
}

async fn run_bounded_requests(
    state: &AppState,
    traffic: &Arc<PlayerTraffic>,
    request: Request,
    next: Next,
) -> Response {
    let authenticated =
        is_authenticated_request(state, request.uri().path(), request.headers()).await;
    let (_unauth_ip_guard, _unauth_slot) = if authenticated {
        (None, None)
    } else {
        let peer_ip = request
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(addr)| addr.ip());
        let client_key = crate::guard::client_ip_for_peer(peer_ip, request.headers())
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "unknown".to_owned());
        let Some(ip_guard) = traffic.unauth_per_ip.try_acquire(client_key) else {
            traffic.busy.fetch_add(1, Ordering::Relaxed);
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        };
        let Ok(unauth_slot) = Arc::clone(&traffic.unauth_slots).try_acquire_owned() else {
            traffic.busy.fetch_add(1, Ordering::Relaxed);
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        (Some(ip_guard), Some(unauth_slot))
    };
    let Ok(_slot) = Arc::clone(&traffic.slots).try_acquire_owned() else {
        traffic.busy.fetch_add(1, Ordering::Relaxed);
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let deadline = deadline_of(request.method(), request.uri().path());
    match tokio::time::timeout(deadline, next.run(request)).await {
        Ok(response) => response,
        Err(_) => {
            traffic.timed_out.fetch_add(1, Ordering::Relaxed);
            StatusCode::GATEWAY_TIMEOUT.into_response()
        }
    }
}

/// Session-aware player listener bounds: resolves `/s/<session_id>/...` requests against their
/// isolated session [`AppState`] in [`SessionRegistry`] so seated phones and TV displays in
/// multi-session rooms bypass the unauthenticated per-IP/sub-pool cap while preserving the global
/// concurrency (`MAXIMUM_PLAYER_REQUESTS`) and deadline (`deadline_of`) limits.
pub(crate) async fn bounded_requests_for_session(
    State((state, registry, traffic)): State<(Arc<AppState>, SessionRegistry, Arc<PlayerTraffic>)>,
    request: Request,
    next: Next,
) -> Response {
    let session_state = match session_id_of_path(request.uri().path()) {
        Some(session_id) => registry.get_state(session_id).await,
        None => None,
    };
    let effective = session_state.as_deref().unwrap_or(&state);
    run_bounded_requests(effective, &traffic, request, next).await
}

/// The entity tag of an answer's bytes.
fn tag_of(bytes: &[u8]) -> String {
    crate::media_links::json_etag(bytes)
}

/// Strips an optional RFC 9110 weak entity-tag prefix (`W/`).
fn weak_etag_value(tag: &str) -> &str {
    let trimmed = tag.trim();
    trimmed.strip_prefix("W/").unwrap_or(trimmed)
}

/// Splits an HTTP `If-None-Match` header value into entity-tag tokens, ignoring commas inside
/// quoted strings.
fn split_etag_list(raw: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, byte) in raw.bytes().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match byte {
            b'\\' if in_quotes => escaped = true,
            b'"' => in_quotes = !in_quotes,
            b',' if !in_quotes => {
                parts.push(raw[start..idx].trim());
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(raw[start..].trim());
    parts
}

/// Whether any `If-None-Match` header matches `tag` under RFC 9110 §13.1.2 weak comparison
/// (handling `*`, comma-separated lists, multiple header lines, and `W/` weak entity-tags
/// produced when reverse proxies such as Nginx `gzip` or Caddy `encode` compress JSON bodies).
fn if_none_match_matches(held: &[String], tag: &str) -> bool {
    let target = weak_etag_value(tag);
    held.iter().any(|raw| {
        split_etag_list(raw).into_iter().any(|candidate| {
            !candidate.is_empty() && (candidate == "*" || weak_etag_value(candidate) == target)
        })
    })
}

/// The body bytes an answer carries: its `Content-Length`, else its body's exact size, else none
/// counted (a stream of unknown length).
fn declared_length(response: &Response) -> u64 {
    response
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok())
        .or_else(|| response.body().size_hint().exact())
        .unwrap_or(0)
}

/// The player listener's middleware: tags a successful JSON `GET` answer, answers 304 when the
/// phone already has those bytes, and counts what is sent.
pub(crate) async fn conditional_answers(
    State(traffic): State<Arc<PlayerTraffic>>,
    request: Request,
    next: Next,
) -> Response {
    let is_get = request.method() == Method::GET;
    let held: Vec<String> = request
        .headers()
        .get_all(IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .map(str::to_owned)
        .collect();
    let response = next.run(request).await;
    let json = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"));
    if !is_get || !json || response.status() != StatusCode::OK {
        let not_modified = response.status() == StatusCode::NOT_MODIFIED;
        traffic.count(not_modified, declared_length(&response));
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let (bytes, tag) = if let Some(collected) = parts
        .extensions
        .remove::<crate::media_links::CollectedJsonBody>()
    {
        (collected.bytes, collected.etag)
    } else {
        let Ok(bytes) = to_bytes(body, MAXIMUM_RESPONSE_BYTES).await else {
            traffic.count(false, 0);
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        let tag = tag_of(&bytes);
        (bytes, tag)
    };
    if let Ok(value) = HeaderValue::from_str(&tag) {
        parts.headers.insert(ETAG, value);
    }
    parts
        .headers
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    parts
        .headers
        .append(VARY, HeaderValue::from_static(SEAT_KEY_HEADER));
    if if_none_match_matches(&held, &tag) {
        traffic.count(true, 0);
        parts.status = StatusCode::NOT_MODIFIED;
        parts.headers.remove(CONTENT_LENGTH);
        parts.headers.remove(CONTENT_TYPE);
        return Response::from_parts(parts, Body::empty());
    }
    traffic.count(false, u64::try_from(bytes.len()).unwrap_or(u64::MAX));
    Response::from_parts(parts, Body::from(bytes))
}

#[cfg(all(test, feature = "dev-surfaces"))]
mod traffic_tests;

#[cfg(test)]
mod unauth_isolation_tests {
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    use super::{
        MAX_UNAUTHENTICATED_PLAYER_REQUESTS, MAX_UNAUTHENTICATED_REQUESTS_PER_IP, PlayerTraffic,
    };
    use crate::guard::Audience;
    use crate::seat::book::{Book, Holder};
    use crate::seat::key::KeyHash;
    use crate::state::{AppState, DISPLAY_TOKEN_HEADER};

    async fn read_status_line(stream: &mut TcpStream) -> String {
        let mut buf = [0_u8; 512];
        let n = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut buf))
            .await
            .expect("response arrives promptly")
            .expect("read status");
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }

    async fn wait_unauth_permits(traffic: &PlayerTraffic, expected: usize) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while traffic.unauth_slots.available_permits() != expected {
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for unauth permits={expected}, got={}",
                traffic.unauth_slots.available_permits()
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test]
    async fn unauthenticated_frame_long_polls_cannot_starve_authenticated_requests() {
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

        let seat_key = "3333333333333333333333333333333333333333333333333333333333333333";
        {
            let mut open = state.seats().open().await.unwrap();
            open.books()
                .seat(&KeyHash::of(seat_key), 1, Holder::Guest, "Alice", 1);
            open.save(Book::Seats).await.unwrap();
        }

        let traffic = Arc::new(PlayerTraffic::default());
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let audience = Audience::Players {
            addresses: Vec::new(),
            port,
        };
        let app = crate::player::routes(Arc::clone(&state), audience, Arc::clone(&traffic))
            .into_make_service_with_connect_info::<SocketAddr>();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let frame_poll = |xff: &str, extra: &str| {
            format!(
                "GET /playground/frame?after=0 HTTP/1.1\r\n\
                 Host: 127.0.0.1:{port}\r\n\
                 X-Forwarded-For: {xff}\r\n\
                 {extra}\
                 Connection: close\r\n\r\n"
            )
        };

        // 1. Hold MAX_UNAUTHENTICATED_REQUESTS_PER_IP (4) long-polls from one IP.
        let mut held = Vec::with_capacity(MAX_UNAUTHENTICATED_PLAYER_REQUESTS);
        for _ in 0..MAX_UNAUTHENTICATED_REQUESTS_PER_IP {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            stream
                .write_all(frame_poll("203.0.113.1", "").as_bytes())
                .await
                .unwrap();
            held.push(stream);
        }
        wait_unauth_permits(
            &traffic,
            MAX_UNAUTHENTICATED_PLAYER_REQUESTS - MAX_UNAUTHENTICATED_REQUESTS_PER_IP,
        )
        .await;

        // 5th concurrent unauthenticated poll from the same IP gets 429 immediately.
        let mut per_ip_blocked = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        per_ip_blocked
            .write_all(frame_poll("203.0.113.1", "").as_bytes())
            .await
            .unwrap();
        let head = read_status_line(&mut per_ip_blocked).await;
        assert!(
            head.starts_with("HTTP/1.1 429"),
            "5th unauth poll from same IP must return 429: {head}"
        );
        drop(per_ip_blocked);

        // 2. Fill the remaining unauthenticated sub-pool (up to 16 total) across 3 more IPs.
        for ip_octet in 2..=4_u8 {
            let ip = format!("203.0.113.{ip_octet}");
            for _ in 0..MAX_UNAUTHENTICATED_REQUESTS_PER_IP {
                let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                stream
                    .write_all(frame_poll(&ip, "").as_bytes())
                    .await
                    .unwrap();
                held.push(stream);
            }
        }
        wait_unauth_permits(&traffic, 0).await;

        // 17th unauthenticated long-poll from a brand-new IP gets 503 immediately.
        let mut pool_blocked = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        pool_blocked
            .write_all(frame_poll("203.0.113.5", "").as_bytes())
            .await
            .unwrap();
        let head = read_status_line(&mut pool_blocked).await;
        assert!(
            head.starts_with("HTTP/1.1 503"),
            "17th unauth poll must return 503: {head}"
        );
        drop(pool_blocked);

        // Forged/unknown seat key cannot bypass unauthenticated pool isolation.
        let bogus_hdr = format!(
            "{}: {}\r\n",
            df_playground::path::SEAT_KEY_HEADER,
            "f".repeat(64)
        );
        let mut forged = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        forged
            .write_all(frame_poll("203.0.113.6", &bogus_hdr).as_bytes())
            .await
            .unwrap();
        let head = read_status_line(&mut forged).await;
        assert!(
            head.starts_with("HTTP/1.1 503"),
            "forged seat key must still hit unauth 503 cap: {head}"
        );
        drop(forged);

        // 3. Authenticated seat and TV display requests still succeed immediately (200 OK).
        let seat_req = format!(
            "GET /play/room HTTP/1.1\r\n\
             Host: 127.0.0.1:{port}\r\n\
             {}: {seat_key}\r\n\
             Connection: close\r\n\r\n",
            df_playground::path::SEAT_KEY_HEADER
        );
        let mut seat_stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        seat_stream.write_all(seat_req.as_bytes()).await.unwrap();
        let head = read_status_line(&mut seat_stream).await;
        assert!(
            head.starts_with("HTTP/1.1 200"),
            "authenticated seat request must not be blocked: {head}"
        );
        drop(seat_stream);

        let display_req = format!(
            "GET /tv/frame HTTP/1.1\r\n\
             Host: 127.0.0.1:{port}\r\n\
             {DISPLAY_TOKEN_HEADER}: {}\r\n\
             Connection: close\r\n\r\n",
            state.display_token()
        );
        let mut display_stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        display_stream
            .write_all(display_req.as_bytes())
            .await
            .unwrap();
        let head = read_status_line(&mut display_stream).await;
        assert!(
            head.starts_with("HTTP/1.1 200"),
            "authenticated display request must not be blocked: {head}"
        );
        drop(display_stream);

        // Wake all held long-polls and shut down cleanly.
        state.announce_change();
        drop(held);
        server.abort();
    }

    #[test]
    fn if_none_match_matches_strong_weak_lists_and_wildcard() {
        use super::if_none_match_matches;

        let tag = "\"290a-0123456789abcdef\"";
        assert!(if_none_match_matches(&[tag.to_owned()], tag));
        assert!(if_none_match_matches(&[format!("W/{tag}")], tag));
        assert!(if_none_match_matches(
            &[format!("\"other\", W/{tag}, \"third\"")],
            tag
        ));
        assert!(if_none_match_matches(
            &["\"other\"".to_owned(), format!("W/{tag}")],
            tag
        ));
        assert!(if_none_match_matches(&["*".to_owned()], tag));
        assert!(!if_none_match_matches(&["\"0-0\"".to_owned()], tag));
        assert!(!if_none_match_matches(&["W/\"0-0\"".to_owned()], tag));
        assert!(!if_none_match_matches(&[], tag));
    }

    #[tokio::test]
    async fn seat_view_and_seat_pages_return_304_for_strong_and_weak_etags() {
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
        crate::engine::routes::start_standalone_engine(&state).expect("starts standalone engine");

        let seat_key = "5555555555555555555555555555555555555555555555555555555555555555";
        {
            let mut open = state.seats().open().await.unwrap();
            open.books()
                .seat(&KeyHash::of(seat_key), 1, Holder::Guest, "Alice", 1);
            open.books()
                .bind_persona(1, Some("hero-1"))
                .expect("binds persona");
            open.save(Book::Seats).await.unwrap();
        }

        let traffic = Arc::new(PlayerTraffic::default());
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let audience = Audience::Players {
            addresses: Vec::new(),
            port,
        };
        let app = crate::player::routes(Arc::clone(&state), audience, Arc::clone(&traffic))
            .into_make_service_with_connect_info::<SocketAddr>();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        async fn exchange(port: u16, seat_key: &str, path: &str, inm: Option<&str>) -> String {
            let inm_hdr = inm.map_or_else(String::new, |v| format!("If-None-Match: {v}\r\n"));
            let req = format!(
                "GET {path} HTTP/1.1\r\n\
                 Host: 127.0.0.1:{port}\r\n\
                 {}: {seat_key}\r\n\
                 {inm_hdr}\
                 Connection: close\r\n\r\n",
                df_playground::path::SEAT_KEY_HEADER
            );
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            stream.write_all(req.as_bytes()).await.unwrap();
            let mut raw = Vec::new();
            tokio::time::timeout(Duration::from_secs(3), stream.read_to_end(&mut raw))
                .await
                .expect("response completes")
                .expect("reads response");
            String::from_utf8_lossy(&raw).into_owned()
        }
        let etag_of = |raw: &str| -> String {
            let (head, _) = raw.split_once("\r\n\r\n").expect("HTTP head");
            head.lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.eq_ignore_ascii_case("etag").then(|| v.trim().to_owned())
                })
                .expect("ETag header present")
        };

        for path in [
            df_playground::path::PLAY_SEAT_VIEW,
            df_playground::path::PLAY_SEAT_PAGES,
        ] {
            let first = exchange(port, seat_key, path, None).await;
            assert!(
                first.starts_with("HTTP/1.1 200"),
                "{path} first response: {first}"
            );
            let tag = etag_of(&first);

            // Strong ETag poll -> 304 Not Modified with empty body.
            let strong = exchange(port, seat_key, path, Some(&tag)).await;
            assert!(
                strong.starts_with("HTTP/1.1 304"),
                "{path} strong ETag must 304: {strong}"
            );
            assert_eq!(strong.split_once("\r\n\r\n").unwrap().1, "");

            // Weak ETag (`W/"..."`, rewritten by Nginx gzip / Caddy encode) -> 304 Not Modified.
            let weak_tag = format!("W/{tag}");
            let weak = exchange(port, seat_key, path, Some(&weak_tag)).await;
            assert!(
                weak.starts_with("HTTP/1.1 304"),
                "{path} weak ETag must 304: {weak}"
            );
            assert_eq!(weak.split_once("\r\n\r\n").unwrap().1, "");
        }

        let counts = traffic.take();
        assert_eq!(counts.requests, 6);
        assert_eq!(counts.not_modified, 4);
        server.abort();
    }
}
