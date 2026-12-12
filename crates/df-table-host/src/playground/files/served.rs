//! The production host's file routes: the page, the stylesheet, the dice, the fixtures and the
//! client files, each answered from the verified release package held in memory
//! (`playground::package`). A name the package does not list is a 404; nothing is read from disk.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;

use super::{
    DICE_CACHE_CONTROL, FileError, ServedFileKind, checked_by_tag, content_type, held_tag,
    not_modified, respond,
};
use crate::playground::encoding::{
    ContentEncoding, encoding_etag, is_compressible_extension, preferred_encodings_from_headers,
};
use crate::playground::package::VerifiedFile;
use crate::state::AppState;

/// The verified file `name` of the package, found by `find`.
fn found(
    state: &AppState,
    find: impl FnOnce(&crate::playground::package::VerifiedPackage) -> Option<VerifiedFile>,
) -> Option<VerifiedFile> {
    state
        .playground()
        .files()
        .served
        .as_ref()
        .and_then(|served| find(served))
}

/// The file name the package gives a role of the page (empty when no package is held).
fn found_name(
    state: &AppState,
    find: impl FnOnce(&crate::playground::package::VerifiedPackage) -> String,
) -> String {
    state
        .playground()
        .files()
        .served
        .as_ref()
        .map(|served| find(served))
        .unwrap_or_default()
}

/// Picks the best available pre-compressed variant for `file` given `Accept-Encoding`.
fn select_variant(
    file: &VerifiedFile,
    headers: &HeaderMap,
) -> (Option<ContentEncoding>, Arc<[u8]>) {
    for encoding in preferred_encodings_from_headers(headers).iter() {
        let candidate = match encoding {
            ContentEncoding::Brotli => file.brotli.as_ref(),
            ContentEncoding::Gzip => file.gzip.as_ref(),
        };
        if let Some(bytes) = candidate {
            return (Some(encoding), Arc::clone(bytes));
        }
    }
    (None, Arc::clone(&file.bytes))
}

/// Builds the HTTP response for one verified file, negotiating pre-compressed `.br`/`.gz`
/// variants and encoding-scoped ETags.
fn response_for_verified(name: &str, file: VerifiedFile, headers: &HeaderMap) -> Response {
    let compressible = is_compressible_extension(name);
    let (encoding, bytes) = if compressible {
        select_variant(&file, headers)
    } else {
        (None, Arc::clone(&file.bytes))
    };
    let base_tag = format!("\"{}\"", file.sha256);
    let tag = encoding_etag(&base_tag, encoding);
    if held_tag(headers).as_deref() == Some(tag.as_str()) {
        let mut response = not_modified(&tag);
        if compressible {
            response
                .headers_mut()
                .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        }
        return response;
    }
    let mut response = Response::new(Body::from(Bytes::from_owner(bytes)));
    let response_headers = response.headers_mut();
    response_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(name)),
    );
    if let Some(encoding) = encoding {
        response_headers.insert(
            header::CONTENT_ENCODING,
            HeaderValue::from_static(encoding.header_value()),
        );
    }
    if compressible {
        response_headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    checked_by_tag(&mut response, &tag);
    response
}

/// The answer for a verified file: its bytes, its type and its digest as entity tag (a bodiless
/// 304 when the page holds it), or a 404 when the package lists no such file.
fn answer(
    state: &AppState,
    kind: ServedFileKind,
    name: &str,
    file: Option<VerifiedFile>,
    headers: &HeaderMap,
) -> Response {
    let Some(file) = file else {
        return respond(state, kind, Some(name), Err(FileError::NotFound));
    };
    response_for_verified(name, file, headers)
}

pub(in crate::playground) async fn page(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    let name = found_name(&state, |served| served.roles.page.clone());
    let file = found(&state, |served| {
        served.pages.get(&served.roles.page).cloned()
    });
    answer(&state, ServedFileKind::Asset, &name, file, &headers)
}

/// The boot module, the one script of the page: the verified file of the `boot` role.
pub(in crate::playground) async fn boot(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    let name = found_name(&state, |served| served.roles.boot.clone());
    let file = found(&state, |served| {
        served.client.get(&served.roles.boot).cloned()
    });
    answer(&state, ServedFileKind::Asset, &name, file, &headers)
}

pub(in crate::playground) async fn theme(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    let name = found_name(&state, |served| served.roles.theme.clone());
    let file = found(&state, |served| {
        served.pages.get(&served.roles.theme).cloned()
    });
    answer(&state, ServedFileKind::Theme, &name, file, &headers)
}

pub(in crate::playground) async fn dice(
    State(state): State<Arc<AppState>>,
    UrlPath(name): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    let file = found(&state, |served| served.dice.get(&name).cloned());
    let mut response = answer(&state, ServedFileKind::Dice, &name, file, &headers);
    if response.status() == StatusCode::OK {
        // The dice art is large and changes rarely: a card draws it from the browser's memory
        // after the page's first read, so the first roll does not wait for it.
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(DICE_CACHE_CONTROL),
        );
    }
    response
}

/// A fixture exactly as verified: its bytes are not composed with anything else. The JSON answer's
/// entity tag is the one the player listener makes from the body (`player::traffic`).
pub(in crate::playground) async fn fixture(
    State(state): State<Arc<AppState>>,
    UrlPath(name): UrlPath<String>,
) -> Response {
    let file = found(&state, |served| served.fixtures.get(&name).cloned());
    let Some(file) = file else {
        return respond(
            &state,
            ServedFileKind::Fixture,
            Some(&name),
            Err(FileError::NotFound),
        );
    };
    let mut response = Response::new(Body::from(Bytes::from_owner(file.bytes)));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(&name)),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

pub(in crate::playground) async fn package_file(
    State(state): State<Arc<AppState>>,
    UrlPath(name): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    let file = found(&state, |served| served.client.get(&name).cloned());
    answer(&state, ServedFileKind::Package, &name, file, &headers)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::body::to_bytes;
    use axum::http::{HeaderMap, HeaderValue, StatusCode, header};

    use super::response_for_verified;
    use crate::playground::package::VerifiedFile;

    fn sample_wasm(with_br: bool, with_gz: bool) -> VerifiedFile {
        VerifiedFile {
            bytes: Arc::from(&b"\0asm-raw"[..]),
            sha256: "deadbeef".to_owned(),
            brotli: with_br.then(|| Arc::from(&b"br-data"[..])),
            gzip: with_gz.then(|| Arc::from(&b"gz-data"[..])),
        }
    }

    #[tokio::test]
    async fn production_wasm_serves_brotli_with_wasm_type_and_encoding_etag() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("gzip, br"),
        );
        let response = response_for_verified("app_bg.wasm", sample_wasm(true, true), &headers);
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/wasm");
        assert_eq!(response.headers()[header::CONTENT_ENCODING], "br");
        assert_eq!(response.headers()[header::VARY], "Accept-Encoding");
        assert_eq!(response.headers()[header::ETAG], "\"deadbeef-br\"");
        let body = to_bytes(response.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"br-data");
    }

    #[tokio::test]
    async fn production_wasm_respects_q0_refusal_and_conditional_304_per_variant() {
        let mut gz_headers = HeaderMap::new();
        gz_headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("br;q=0, gzip"),
        );
        let response = response_for_verified("app_bg.wasm", sample_wasm(true, true), &gz_headers);
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_ENCODING], "gzip");
        assert_eq!(response.headers()[header::ETAG], "\"deadbeef-gz\"");

        gz_headers.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_static("\"deadbeef-gz\""),
        );
        let cached = response_for_verified("app_bg.wasm", sample_wasm(true, true), &gz_headers);
        assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(cached.headers()[header::ETAG], "\"deadbeef-gz\"");
        assert_eq!(cached.headers()[header::VARY], "Accept-Encoding");

        gz_headers.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_static("\"deadbeef-br\""),
        );
        let mismatch = response_for_verified("app_bg.wasm", sample_wasm(true, true), &gz_headers);
        assert_eq!(mismatch.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn production_wasm_falls_back_cleanly_when_precompressed_variants_are_absent() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("br, gzip"),
        );
        let gz = response_for_verified("app_bg.wasm", sample_wasm(false, true), &headers);
        assert_eq!(gz.headers()[header::CONTENT_ENCODING], "gzip");

        let raw = response_for_verified("app_bg.wasm", sample_wasm(false, false), &headers);
        assert_eq!(raw.status(), StatusCode::OK);
        assert_eq!(raw.headers()[header::CONTENT_TYPE], "application/wasm");
        assert!(raw.headers().get(header::CONTENT_ENCODING).is_none());
        assert_eq!(raw.headers()[header::VARY], "Accept-Encoding");
        assert_eq!(raw.headers()[header::ETAG], "\"deadbeef\"");
        let body = to_bytes(raw.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"\0asm-raw");
    }
}
