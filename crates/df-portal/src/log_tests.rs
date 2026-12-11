use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{Method, Request, StatusCode, header},
};
use tower::ServiceExt;

use df_customer::{
    BuiltInCommonPasswords, CustomerConfig, CustomerService, FakeClock, HashingParameters,
    HostConfig, IdentitySource, LinkStyle, MailIdentity, PublicOrigin, Tunables,
    contract::START_MS,
    fakes::{MemoryAccountStore, RecordingMail},
};

use crate::{
    PortalOrigin,
    app_api::{AppApiState, TableOrigin, fakes::FakePorts, router},
    log::{Stream, captured_lines, format_iso8601_utc, sanitize_field, write_to},
    security::SESSION_COOKIE,
};

const ORIGIN: &str = "http://127.0.0.1:8099";

#[test]
fn iso8601_utc_formats_epoch_leap_year_and_milliseconds() {
    assert_eq!(format_iso8601_utc(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
    // 2024-02-29T12:34:56.789Z = 19_782 days * 86_400 + 45_296 s + 789 ms.
    let leap =
        UNIX_EPOCH + Duration::from_secs(19_782 * 86_400 + 45_296) + Duration::from_millis(789);
    assert_eq!(format_iso8601_utc(leap), "2024-02-29T12:34:56.789Z");
}

#[test]
fn sanitize_field_replaces_control_characters_and_whitespace() {
    assert_eq!(sanitize_field("/app/api/session"), "/app/api/session");
    assert_eq!(
        sanitize_field("line1\r\nFORGED\tspace\u{2028}end"),
        "line1__FORGED_space_end"
    );
}

#[test]
fn write_to_appends_single_newline_and_flushes() {
    let mut buffer = Vec::new();
    write_to(
        &mut buffer,
        "2026-12-11T00:00:00.000Z PORTAL startup level=info",
    )
    .unwrap();
    assert_eq!(
        buffer,
        b"2026-12-11T00:00:00.000Z PORTAL startup level=info\n"
    );
}

#[tokio::test]
async fn app_api_router_emits_startup_request_and_auth_error_logs_without_leaking_secrets() {
    let bundle_dir =
        std::env::temp_dir().join(format!("df-portal-log-test-bundle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&bundle_dir);
    std::fs::create_dir_all(&bundle_dir).unwrap();
    std::fs::write(
        bundle_dir.join("index.html"),
        "<!doctype html><html></html>",
    )
    .unwrap();

    let mail = RecordingMail::default();
    let clock = FakeClock::at(START_MS);
    let hosts = HostConfig::new(
        PublicOrigin::parse(ORIGIN).unwrap(),
        MailIdentity::new(
            "DungeonFlux",
            "accounts@mail.example.test",
            "support@example.test",
        )
        .unwrap(),
        LinkStyle::App,
    );
    let (service, _tasks) = CustomerService::start(
        CustomerConfig {
            hosts,
            identity: IdentitySource::local_passwords(),
            tunables: Tunables::default(),
            hashing: HashingParameters::TEST,
            maximum_concurrent_hashes: 4,
            hash_permit_wait: Duration::from_secs(5),
            provider_signup_floor: Duration::ZERO,
            dev_allow_local_passwords_on_https: false,
        },
        MemoryAccountStore::default(),
        mail,
        Arc::new(clock.clone()),
        Arc::new(BuiltInCommonPasswords),
    )
    .await
    .unwrap();
    let ports = Arc::new(FakePorts::new(ORIGIN, Arc::new(clock), TableOrigin::none()));
    let state = AppApiState::new(service, PortalOrigin::parse(ORIGIN).unwrap(), ports);

    let before = captured_lines().lock().unwrap().len();
    let app = router(state, &bundle_dir);

    let secret_query = "SECRET_QUERY_TOKEN_9911";
    let secret_cookie = "SECRET_SESSION_COOKIE_8822";
    let secret_password = "SUPER_SECRET_PASSWORD_7733";
    let secret_email = "secret-player-6644@example.test";

    let mut session_req = Request::builder()
        .method(Method::GET)
        .uri(format!("/app/api/session?token={secret_query}"))
        .body(Body::empty())
        .unwrap();
    session_req
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::new(
            IpAddr::from([127, 0, 0, 1]),
            41_000,
        )));
    let session_resp = app.clone().oneshot(session_req).await.unwrap();
    assert_eq!(session_resp.status(), StatusCode::OK);

    let mut overview_req = Request::builder()
        .method(Method::GET)
        .uri("/app/api/overview")
        .header(header::COOKIE, format!("{SESSION_COOKIE}={secret_cookie}"))
        .body(Body::empty())
        .unwrap();
    overview_req
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::new(
            IpAddr::from([127, 0, 0, 1]),
            41_001,
        )));
    let overview_resp = app.clone().oneshot(overview_req).await.unwrap();
    assert_eq!(overview_resp.status(), StatusCode::UNAUTHORIZED);

    let mut bad_csrf_req = Request::builder()
        .method(Method::POST)
        .uri("/app/api/sign-in")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ORIGIN, ORIGIN)
        .header("sec-fetch-site", "same-origin")
        .body(Body::from(format!(
            r#"{{"email":"{secret_email}","password":"{secret_password}"}}"#
        )))
        .unwrap();
    bad_csrf_req
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::new(
            IpAddr::from([127, 0, 0, 1]),
            41_002,
        )));
    let bad_csrf_resp = app.clone().oneshot(bad_csrf_req).await.unwrap();
    assert_eq!(bad_csrf_resp.status(), StatusCode::FORBIDDEN);

    let mut bundle_req = Request::builder()
        .method(Method::GET)
        .uri("/app/dashboard")
        .body(Body::empty())
        .unwrap();
    bundle_req
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::new(
            IpAddr::from([127, 0, 0, 1]),
            41_003,
        )));
    let bundle_resp = app.oneshot(bundle_req).await.unwrap();
    assert_eq!(bundle_resp.status(), StatusCode::OK);

    let emitted: Vec<_> = captured_lines().lock().unwrap()[before..].to_vec();
    let _ = std::fs::remove_dir_all(&bundle_dir);

    assert!(
        emitted.iter().any(|entry| {
            entry.stream == Stream::Stdout
                && entry
                    .text
                    .contains("PORTAL startup level=info surface=app_api")
        }),
        "expected stdout startup log: {emitted:?}"
    );
    assert!(
        emitted.iter().any(|entry| {
            entry.stream == Stream::Stdout
                && entry.text.contains(
                    "PORTAL request level=info method=GET route=/app/api/session \
                     status=200 latency_ms=",
                )
        }),
        "expected stdout 200 request log: {emitted:?}"
    );
    assert!(
        emitted.iter().any(|entry| {
            entry.stream == Stream::Stdout
                && entry.text.contains(
                    "PORTAL request level=info method=GET route=/app/{*path} \
                     status=200 latency_ms=",
                )
        }),
        "expected stdout bundle request log: {emitted:?}"
    );
    assert!(
        emitted.iter().any(|entry| {
            entry.stream == Stream::Stderr
                && entry.text.contains(
                    "PORTAL auth_error level=warn action=session_auth \
                     reason=invalid_or_expired_session status=401",
                )
        }),
        "expected stderr auth_error log for invalid session cookie: {emitted:?}"
    );
    assert!(
        emitted.iter().any(|entry| {
            entry.stream == Stream::Stderr
                && entry.text.contains(
                    "PORTAL request level=warn method=GET route=/app/api/overview \
                     status=401 latency_ms=",
                )
        }),
        "expected stderr 401 request log: {emitted:?}"
    );
    assert!(
        emitted.iter().any(|entry| {
            entry.stream == Stream::Stderr
                && entry.text.contains(
                    "PORTAL auth_error level=warn action=api_csrf reason=token status=403",
                )
        }),
        "expected stderr csrf auth_error log: {emitted:?}"
    );
    for entry in &emitted {
        for forbidden in [
            secret_query,
            secret_cookie,
            secret_password,
            secret_email,
            "token=",
        ] {
            assert!(
                !entry.text.contains(forbidden),
                "log line leaked sensitive text `{forbidden}`: {}",
                entry.text
            );
        }
    }
}
