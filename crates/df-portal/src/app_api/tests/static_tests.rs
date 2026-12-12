use axum::http::{Method, StatusCode, header};

use super::fixtures::{Harness, Reply, Req};

const SHELL_MARKER: &str = "<div id=\"app\">";
const EXPECTED_CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; \
    style-src 'self'; font-src 'self'; \
    img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; \
    form-action 'self' https://accounts.google.com";

async fn fetch(harness: &Harness, path: &str) -> Reply {
    harness.browser().get(path).await
}

fn assert_hardened(reply: &Reply, path: &str) {
    let headers = &reply.headers;
    assert_eq!(
        headers[header::CONTENT_SECURITY_POLICY],
        EXPECTED_CSP,
        "{path}"
    );
    assert_eq!(headers[header::REFERRER_POLICY], "strict-origin", "{path}");
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff", "{path}");
    assert_eq!(headers[header::X_FRAME_OPTIONS], "DENY", "{path}");
    assert_eq!(headers[header::CACHE_CONTROL], "no-cache", "{path}");
}

#[tokio::test]
async fn the_shell_answers_every_app_page_directly_with_no_redirect_of_any_kind() {
    let harness = Harness::new().await;
    for path in [
        "/app",
        "/app/",
        "/app/join",
        "/app/join/",
        "/app/sign-in",
        "/app/verify-email",
        "/app/reset-password",
        "/app/campaigns/abc/def",
        "/app/dashboard",
        "/app/anything.else",
    ] {
        let reply = fetch(&harness, path).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert!(reply.headers.get(header::LOCATION).is_none(), "{path}");
        assert!(reply.body.contains(SHELL_MARKER), "{path}");
        assert_eq!(
            reply.headers[header::CONTENT_TYPE],
            "text/html; charset=utf-8",
            "{path}"
        );
        assert_hardened(&reply, path);
    }
}

#[tokio::test]
async fn assets_are_served_with_their_types_and_the_same_hardening() {
    let harness = Harness::new().await;
    for (path, content_type) in [
        (
            "/app/assets/account_app.js",
            "text/javascript; charset=utf-8",
        ),
        ("/app/assets/account_app_bg.wasm", "application/wasm"),
        ("/app/assets/app.css", "text/css; charset=utf-8"),
        ("/app/assets/hero.webp", "image/webp"),
    ] {
        let reply = fetch(&harness, path).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert_eq!(reply.headers[header::CONTENT_TYPE], content_type, "{path}");
        assert_hardened(&reply, path);
    }
}

#[tokio::test]
async fn a_missing_asset_is_not_found_and_never_the_shell() {
    let harness = Harness::new().await;
    for path in [
        "/app/assets/missing.js",
        "/app/assets/",
        "/app/assets/nothing",
        "/app/missing.wasm",
    ] {
        let reply = fetch(&harness, path).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
        assert!(!reply.body.contains(SHELL_MARKER), "{path}");
    }
}

#[tokio::test]
async fn paths_that_leave_the_bundle_are_never_read() {
    let harness = Harness::new().await;
    for path in [
        "/app/assets/../secret.txt",
        "/app/assets/..%2fsecret.txt",
        "/app/assets/%2e%2e/secret.txt",
        "/app/assets/..%5csecret.txt",
        "/app/assets/a%00b.js",
        "/app/..%2fsecret.txt",
        "/app//etc/passwd",
        "/app/assets//absolute.js",
        "/app/C:/windows/win.ini",
        "/app/assets/%2fetc%2fpasswd",
    ] {
        let reply = fetch(&harness, path).await;
        assert_ne!(reply.status, StatusCode::OK, "{path}");
        assert!(!reply.body.contains("outside the assets"), "{path}");
    }
    let sibling = fetch(&harness, "/app/secret.txt").await;
    assert!(!sibling.body.contains("outside the assets"));
}

#[tokio::test]
async fn an_unknown_api_path_is_a_json_not_found_and_never_the_shell() {
    let harness = Harness::new().await;
    for path in [
        "/app/api/nothing",
        "/app/api",
        "/app/api/credit/unknown/deep",
    ] {
        let reply = fetch(&harness, path).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(reply.code(), "not_found", "{path}");
    }
}

#[tokio::test]
async fn an_unbuilt_bundle_answers_service_unavailable_not_an_empty_page() {
    let harness = Harness::new().await;
    std::fs::remove_file(harness.bundle.0.join("index.html")).unwrap();
    let reply = fetch(&harness, "/app/join").await;
    assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(reply.headers.get(header::LOCATION).is_none());
}

#[tokio::test]
async fn precompressed_wasm_prefers_brotli_honors_q0_and_falls_back_cleanly() {
    let harness = Harness::new().await;
    let assets = harness.bundle.0.join("assets");
    std::fs::write(assets.join("account_app_bg.wasm.br"), b"br-account-wasm").unwrap();
    std::fs::write(assets.join("account_app_bg.wasm.gz"), b"gz-account-wasm").unwrap();

    let br = harness
        .browser()
        .send(
            Req::new(Method::GET, "/app/assets/account_app_bg.wasm")
                .accept_encoding("gzip, deflate, br"),
        )
        .await;
    assert_eq!(br.status, StatusCode::OK);
    assert_eq!(br.headers[header::CONTENT_TYPE], "application/wasm");
    assert_eq!(br.headers[header::CONTENT_ENCODING], "br");
    assert_eq!(br.headers[header::VARY], "Accept-Encoding");
    assert_eq!(br.raw, b"br-account-wasm");
    assert_hardened(&br, "/app/assets/account_app_bg.wasm (br)");

    let gz = harness
        .browser()
        .send(
            Req::new(Method::GET, "/app/assets/account_app_bg.wasm")
                .accept_encoding("br;q=0, gzip"),
        )
        .await;
    assert_eq!(gz.status, StatusCode::OK);
    assert_eq!(gz.headers[header::CONTENT_TYPE], "application/wasm");
    assert_eq!(gz.headers[header::CONTENT_ENCODING], "gzip");
    assert_eq!(gz.headers[header::VARY], "Accept-Encoding");
    assert_eq!(gz.raw, b"gz-account-wasm");

    let star = harness
        .browser()
        .send(Req::new(Method::GET, "/app/assets/account_app_bg.wasm").accept_encoding("*"))
        .await;
    assert_eq!(star.headers[header::CONTENT_ENCODING], "br");

    let raw = fetch(&harness, "/app/assets/account_app_bg.wasm").await;
    assert_eq!(raw.status, StatusCode::OK);
    assert_eq!(raw.headers[header::CONTENT_TYPE], "application/wasm");
    assert!(raw.headers.get(header::CONTENT_ENCODING).is_none());
    assert_eq!(raw.headers[header::VARY], "Accept-Encoding");
    assert_eq!(raw.raw, b"\0asm\x01\0\0\0");

    std::fs::write(assets.join("account_app_bg.wasm.br"), b"").unwrap();
    let empty_br_fallback = harness
        .browser()
        .send(Req::new(Method::GET, "/app/assets/account_app_bg.wasm").accept_encoding("br, gzip"))
        .await;
    assert_eq!(empty_br_fallback.headers[header::CONTENT_ENCODING], "gzip");
    assert_eq!(empty_br_fallback.raw, b"gz-account-wasm");

    std::fs::remove_file(assets.join("account_app_bg.wasm.br")).unwrap();
    std::fs::remove_file(assets.join("account_app_bg.wasm.gz")).unwrap();
    let missing_fallback = harness
        .browser()
        .send(Req::new(Method::GET, "/app/assets/account_app_bg.wasm").accept_encoding("br, gzip"))
        .await;
    assert_eq!(missing_fallback.status, StatusCode::OK);
    assert_eq!(
        missing_fallback.headers[header::CONTENT_TYPE],
        "application/wasm"
    );
    assert!(
        missing_fallback
            .headers
            .get(header::CONTENT_ENCODING)
            .is_none()
    );
    assert_eq!(missing_fallback.raw, b"\0asm\x01\0\0\0");
}

#[tokio::test]
async fn orphan_precompressed_sibling_without_base_file_is_not_served() {
    let harness = Harness::new().await;
    let assets = harness.bundle.0.join("assets");
    std::fs::write(assets.join("orphan_bg.wasm.br"), b"should-never-serve").unwrap();

    let reply = harness
        .browser()
        .send(Req::new(Method::GET, "/app/assets/orphan_bg.wasm").accept_encoding("br"))
        .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
}
