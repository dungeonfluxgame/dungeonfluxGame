use std::net::IpAddr;
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::battle_session::{
    BATTLE_ROLE_DISPLAY, BATTLE_ROLE_HOST, BATTLE_ROLE_SEAT, BATTLE_SEAT_GRANT_HEADER,
};
use crate::seat::key::KeyHash;
use crate::state::AppState;

use super::auth::{
    authorize_battle_ws, enforce_battle_read_auth, enforce_hand_unscoped_auth,
    enforce_seat_hero_ownership, enforce_seat_hero_ownership_for, enforce_seated_battle_post,
    enforce_telemetry_log_auth, hand_view_hero_query, has_dot_dot_segment,
    is_battle_ws_still_authorized, is_gauntlet_action_path, is_hand_action_path,
    is_telemetry_log_path, precheck_seat_battle_hero, resolve_seated_battle_hero,
    ws_origin_allowed, ws_origin_allowed_for,
};
use super::http::{
    MAX_REQUEST_BODY_BYTES, build_upstream_http_head, forward_http, parse_upstream_response,
    pop_idle_upstream, return_idle_upstream,
};
use super::ws::{build_upstream_ws_head, proxy_grpc_websocket};
use super::{MAX_BATTLE_WS_PER_PRINCIPAL, MAX_WS_PROXY_CONNECTIONS, rewrite_target};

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

    let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n";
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
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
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
    let wrong_hero = enforce_seat_hero_ownership(&state, &seat_headers, br#"{"hero":"hero-2"}"#)
        .await
        .unwrap_err();
    assert_eq!(wrong_hero.status(), StatusCode::FORBIDDEN);

    // Read-only GET /battle/hand/{level}?hero=<id> refuses unauthenticated
    // and cross-seat reads.
    let unauth_hand = enforce_seat_hero_ownership_for(&state, &HeaderMap::new(), Some("hero-1"))
        .await
        .unwrap_err();
    assert_eq!(unauth_hand.status(), StatusCode::FORBIDDEN);
    let cross_seat_hand = enforce_seat_hero_ownership_for(&state, &seat_headers, Some("hero-2"))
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
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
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
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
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
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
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
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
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
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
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
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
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
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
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
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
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
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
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
    let files =
        crate::playground::PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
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
