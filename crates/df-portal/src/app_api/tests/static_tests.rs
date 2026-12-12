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

fn assert_hardened(reply: &Reply, path: &str, expected_cache_control: &str) {
    let headers = &reply.headers;
    assert_eq!(
        headers[header::CONTENT_SECURITY_POLICY],
        EXPECTED_CSP,
        "{path}"
    );
    assert_eq!(headers[header::REFERRER_POLICY], "strict-origin", "{path}");
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff", "{path}");
    assert_eq!(headers[header::X_FRAME_OPTIONS], "DENY", "{path}");
    assert_eq!(
        headers[header::CACHE_CONTROL],
        expected_cache_control,
        "{path}"
    );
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
        assert_hardened(&reply, path, "no-cache");
        assert!(reply.headers.get(header::ETAG).is_some(), "{path}");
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
        assert_hardened(&reply, path, "public, max-age=3600");
        assert!(reply.headers.get(header::ETAG).is_some(), "{path}");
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
    assert_hardened(
        &br,
        "/app/assets/account_app_bg.wasm (br)",
        "public, max-age=3600",
    );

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

#[tokio::test]
async fn static_assets_and_shell_emit_encoding_scoped_etags_and_answer_304() {
    use std::net::{IpAddr, SocketAddr};

    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::Request;

    let harness = Harness::new().await;
    let assets = harness.bundle.0.join("assets");
    std::fs::write(assets.join("account_app_bg.wasm.br"), b"br-wasm-bytes").unwrap();
    std::fs::write(assets.join("account_app_bg.wasm.gz"), b"gz-wasm-bytes").unwrap();

    let send_with_headers = |path: &str, accept_encoding: Option<&str>, inm: Option<&str>| {
        let mut builder = Request::builder().method(Method::GET).uri(path);
        if let Some(ae) = accept_encoding {
            builder = builder.header(header::ACCEPT_ENCODING, ae);
        }
        if let Some(tag) = inm {
            builder = builder.header(header::IF_NONE_MATCH, tag);
        }
        let mut request = builder.body(Body::empty()).unwrap();
        request.extensions_mut().insert(ConnectInfo(SocketAddr::new(
            IpAddr::from([192, 0, 2, 99]),
            40_000,
        )));
        harness.send(request)
    };

    let br = send_with_headers("/app/assets/account_app_bg.wasm", Some("br"), None).await;
    let gz = send_with_headers("/app/assets/account_app_bg.wasm", Some("gzip"), None).await;
    let raw = send_with_headers("/app/assets/account_app_bg.wasm", None, None).await;

    let br_etag = br.headers[header::ETAG].to_str().unwrap().to_owned();
    let gz_etag = gz.headers[header::ETAG].to_str().unwrap().to_owned();
    let raw_etag = raw.headers[header::ETAG].to_str().unwrap().to_owned();
    assert!(br_etag.ends_with("-br\""), "{br_etag}");
    assert!(gz_etag.ends_with("-gz\""), "{gz_etag}");
    assert!(!raw_etag.contains("-br") && !raw_etag.contains("-gz"));
    assert_ne!(br_etag, gz_etag);
    assert_ne!(br_etag, raw_etag);

    // Matching If-None-Match returns 304 Not Modified with empty body and matching ETag.
    let not_mod = send_with_headers(
        "/app/assets/account_app_bg.wasm",
        Some("br"),
        Some(&br_etag),
    )
    .await;
    assert_eq!(not_mod.status, StatusCode::NOT_MODIFIED);
    assert!(not_mod.raw.is_empty());
    assert_eq!(not_mod.headers[header::ETAG], br_etag.as_str());
    assert_eq!(
        not_mod.headers[header::CACHE_CONTROL],
        "public, max-age=3600"
    );
    assert_eq!(not_mod.headers[header::CONTENT_ENCODING], "br");
    assert_eq!(not_mod.headers[header::VARY], "Accept-Encoding");

    // Cross-encoding ETag does NOT falsely match 304.
    let mismatch = send_with_headers(
        "/app/assets/account_app_bg.wasm",
        Some("gzip"),
        Some(&br_etag),
    )
    .await;
    assert_eq!(mismatch.status, StatusCode::OK);
    assert_eq!(mismatch.raw, b"gz-wasm-bytes");

    // Shell (index.html) stays no-cache + ETag and answers 304 when unchanged.
    let shell = send_with_headers("/app/", None, None).await;
    assert_eq!(shell.status, StatusCode::OK);
    assert_eq!(shell.headers[header::CACHE_CONTROL], "no-cache");
    let shell_etag = shell.headers[header::ETAG].to_str().unwrap().to_owned();
    let shell_304 = send_with_headers("/app/", None, Some(&shell_etag)).await;
    assert_eq!(shell_304.status, StatusCode::NOT_MODIFIED);
    assert!(shell_304.raw.is_empty());
    assert_eq!(shell_304.headers[header::CACHE_CONTROL], "no-cache");
    assert_eq!(shell_304.headers[header::ETAG], shell_etag.as_str());

    // Changing index.html changes its ETag and answers 200.
    std::fs::write(
        harness.bundle.0.join("index.html"),
        "<!doctype html><title>Updated</title><div id=\"app\"></div>",
    )
    .unwrap();
    let shell_updated = send_with_headers("/app/", None, Some(&shell_etag)).await;
    assert_eq!(shell_updated.status, StatusCode::OK);
    assert_ne!(shell_updated.headers[header::ETAG], shell_etag.as_str());
}
