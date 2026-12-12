use std::fs;

use axum::http::{HeaderMap, HeaderValue, header};
use tempfile::TempDir;

use super::{
    ContentEncoding, encoding_etag, is_compressible_extension, negotiate_encoding,
    open_precompressed_file, preferred_encodings, preferred_encodings_from_headers,
};

#[test]
fn missing_or_empty_accept_encoding_returns_none() {
    assert_eq!(negotiate_encoding(None), None);
    assert_eq!(negotiate_encoding(Some("")), None);
    assert_eq!(negotiate_encoding(Some("   ")), None);
    assert_eq!(negotiate_encoding(Some("identity")), None);
    assert!(preferred_encodings(None).is_empty());
}

#[test]
fn brotli_is_preferred_over_gzip_when_both_are_accepted() {
    assert_eq!(
        preferred_encodings(Some("gzip, deflate, br")).as_slice(),
        &[ContentEncoding::Brotli, ContentEncoding::Gzip]
    );
    assert_eq!(
        preferred_encodings(Some("br, gzip")).as_slice(),
        &[ContentEncoding::Brotli, ContentEncoding::Gzip]
    );
    assert_eq!(
        negotiate_encoding(Some("gzip, deflate, br, zstd")),
        Some(ContentEncoding::Brotli)
    );
}

#[test]
fn gzip_and_x_gzip_are_accepted_when_brotli_is_absent() {
    assert_eq!(
        preferred_encodings(Some("gzip")).as_slice(),
        &[ContentEncoding::Gzip]
    );
    assert_eq!(
        preferred_encodings(Some("x-gzip")).as_slice(),
        &[ContentEncoding::Gzip]
    );
    assert_eq!(
        negotiate_encoding(Some("deflate, gzip")),
        Some(ContentEncoding::Gzip)
    );
}

#[test]
fn explicit_zero_quality_refuses_brotli_even_with_wildcard() {
    assert_eq!(
        preferred_encodings(Some("br;q=0, gzip")).as_slice(),
        &[ContentEncoding::Gzip]
    );
    assert_eq!(
        preferred_encodings(Some("br;q=0.000, gzip")).as_slice(),
        &[ContentEncoding::Gzip]
    );
    assert_eq!(
        preferred_encodings(Some("br;q=0, *")).as_slice(),
        &[ContentEncoding::Gzip]
    );
    assert!(preferred_encodings(Some("br;q=0, gzip;q=0, *")).is_empty());
    assert!(preferred_encodings(Some("*;q=0")).is_empty());
}

#[test]
fn wildcard_accepts_brotli_then_gzip() {
    assert_eq!(
        preferred_encodings(Some("*")).as_slice(),
        &[ContentEncoding::Brotli, ContentEncoding::Gzip]
    );
    assert_eq!(
        negotiate_encoding(Some("*;q=0.5")),
        Some(ContentEncoding::Brotli)
    );
}

#[test]
fn higher_explicit_quality_beats_default_preference() {
    assert_eq!(
        preferred_encodings(Some("br;q=0.5, gzip;q=0.9")).as_slice(),
        &[ContentEncoding::Gzip, ContentEncoding::Brotli]
    );
    assert_eq!(
        preferred_encodings(Some("BR ; Q=0.8 , GZip ; q = 0.8")).as_slice(),
        &[ContentEncoding::Brotli, ContentEncoding::Gzip]
    );
    assert_eq!(
        preferred_encodings(Some("br;q=1.000, gzip;q=0.001")).as_slice(),
        &[ContentEncoding::Brotli, ContentEncoding::Gzip]
    );
}

#[test]
fn invalid_quality_values_are_ignored_without_panicking() {
    assert_eq!(
        preferred_encodings(Some("br;q=1.5, gzip")).as_slice(),
        &[ContentEncoding::Gzip]
    );
    assert_eq!(
        preferred_encodings(Some("br;q=1.0000, gzip")).as_slice(),
        &[ContentEncoding::Gzip]
    );
    assert_eq!(
        preferred_encodings(Some("br;q=abc, gzip")).as_slice(),
        &[ContentEncoding::Gzip]
    );
    assert_eq!(
        preferred_encodings(Some("br;q=-0.1, gzip")).as_slice(),
        &[ContentEncoding::Gzip]
    );
}

#[test]
fn multiple_accept_encoding_headers_combine_and_respect_refusal() {
    let mut headers = HeaderMap::new();
    headers.append(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
    headers.append(header::ACCEPT_ENCODING, HeaderValue::from_static("br"));
    assert_eq!(
        preferred_encodings_from_headers(&headers).as_slice(),
        &[ContentEncoding::Brotli, ContentEncoding::Gzip]
    );

    let mut refused = HeaderMap::new();
    refused.append(header::ACCEPT_ENCODING, HeaderValue::from_static("*"));
    refused.append(header::ACCEPT_ENCODING, HeaderValue::from_static("br;q=0"));
    assert_eq!(
        preferred_encodings_from_headers(&refused).as_slice(),
        &[ContentEncoding::Gzip]
    );
}

#[test]
fn encoding_etag_differs_per_encoding_variant() {
    assert_eq!(encoding_etag("\"abc123\"", None), "\"abc123\"");
    assert_eq!(
        encoding_etag("\"abc123\"", Some(ContentEncoding::Brotli)),
        "\"abc123-br\""
    );
    assert_eq!(
        encoding_etag("\"abc123\"", Some(ContentEncoding::Gzip)),
        "\"abc123-gz\""
    );
    assert_eq!(
        encoding_etag("W/\"abc123\"", Some(ContentEncoding::Brotli)),
        "W/\"abc123-br\""
    );
}

#[test]
fn compressible_extension_matches_text_and_wasm_only() {
    for compressible in [
        "df_playground_bg.wasm",
        "df_playground.js",
        "boot.mjs",
        "theme.css",
        "index.html",
        "scene.json",
        "icon.svg",
    ] {
        assert!(is_compressible_extension(compressible), "{compressible}");
    }
    for incompressible in [
        "d20.png",
        "hero.webp",
        "track.ogg",
        "clip.mp4",
        "font.woff2",
    ] {
        assert!(
            !is_compressible_extension(incompressible),
            "{incompressible}"
        );
    }
}

#[test]
fn open_precompressed_file_enforces_containment_and_non_empty_bounds() {
    let outer = TempDir::new().expect("temp dir");
    let root = outer.path().join("pkg");
    fs::create_dir_all(&root).expect("pkg dir");
    let base = root.join("app_bg.wasm");
    fs::write(&base, b"\0asm").expect("base wasm");
    fs::write(root.join("app_bg.wasm.br"), b"compressed-br").expect("br sibling");
    fs::write(root.join("app_bg.wasm.gz"), b"").expect("empty gz sibling");
    fs::write(outer.path().join("secret.wasm.br"), b"outside").expect("outside file");

    let (_, br_meta) =
        open_precompressed_file(&root, &base, ContentEncoding::Brotli, 1024).expect("opens br");
    assert_eq!(br_meta.len(), 13);

    assert!(
        open_precompressed_file(&root, &base, ContentEncoding::Gzip, 1024).is_none(),
        "empty sibling must be ignored"
    );
    assert!(
        open_precompressed_file(&root, &base, ContentEncoding::Brotli, 4).is_none(),
        "oversized sibling must be ignored"
    );
    assert!(
        open_precompressed_file(
            &root,
            &root.join("../secret.wasm"),
            ContentEncoding::Brotli,
            1024
        )
        .is_none(),
        "path escaping root must be refused"
    );
}
