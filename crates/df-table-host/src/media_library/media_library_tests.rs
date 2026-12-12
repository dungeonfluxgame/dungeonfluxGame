//! Answering a request from one open file: consistency under replacement, `HEAD` and streaming.

use std::fs::{File, OpenOptions};
use std::io::Write;

use tempfile::TempDir;

use super::{Conditions, Payload, Served, entity_tag, serve_file};
use crate::limits::SERVE_CHUNK_BYTES;
use crate::media_ingest::MediaLimits;
use crate::playground::FileError;

const CHUNK_BYTES: usize = SERVE_CHUNK_BYTES as usize;

fn write_file(directory: &TempDir, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = directory.path().join(name);
    std::fs::write(&path, bytes).expect("writes");
    path
}

/// What a new add does: a new file takes the old one's name.
fn replace_file(directory: &TempDir, name: &str, bytes: &[u8]) {
    let staged = write_file(directory, ".staged.tmp", bytes);
    std::fs::rename(staged, directory.path().join(name)).expect("replaces");
}

fn range(text: &str) -> Conditions {
    Conditions {
        range: Some(text.to_owned()),
        ..Conditions::default()
    }
}

async fn body_of(payload: Payload) -> std::io::Result<Vec<u8>> {
    let response = payload.into_response(axum::http::StatusCode::OK);
    axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(std::io::Error::other)
}

fn expect_part(served: Result<Served, FileError>) -> (Payload, String, u64, u64, u64) {
    match served.expect("is served") {
        Served::Part {
            payload,
            tag,
            span,
            file_bytes,
        } => (payload, tag, span.start, span.end_inclusive, file_bytes),
        _ => panic!("expected a partial answer"),
    }
}

#[tokio::test]
async fn a_file_replaced_after_it_was_opened_is_answered_wholly_from_the_version_opened() {
    let directory = TempDir::new().expect("makes a directory");
    let path = write_file(&directory, "a.mp4", &[b'o'; 40]);
    let opened = File::open(&path).expect("opens");
    let opened_tag = entity_tag(&opened.metadata().expect("measures")).expect("a tag");
    replace_file(&directory, "a.mp4", &[b'n'; 5]);

    let served = serve_file(opened, &range("bytes=30-"), false, &MediaLimits::DEFAULT);
    let (payload, tag, start, end, file_bytes) = expect_part(served);
    assert_eq!((start, end, file_bytes), (30, 39, 40));
    assert_eq!(tag, opened_tag);
    assert_eq!(body_of(payload).await.expect("reads"), vec![b'o'; 10]);

    let fresh = serve_file(
        File::open(&path).expect("opens"),
        &range("bytes=0-"),
        false,
        &MediaLimits::DEFAULT,
    );
    let (payload, fresh_tag, start, end, file_bytes) = expect_part(fresh);
    assert_eq!((start, end, file_bytes), (0, 4, 5));
    assert_ne!(fresh_tag, opened_tag);
    assert_eq!(body_of(payload).await.expect("reads"), vec![b'n'; 5]);
}

#[test]
fn a_head_reads_no_bytes_it_needs_only_the_metadata() {
    let directory = TempDir::new().expect("makes a directory");
    let path = directory.path().join("big.mp4");
    let file = File::create(&path).expect("creates");
    file.set_len(40 * 1024 * 1024).expect("sizes");
    drop(file);
    // A handle that cannot be read from: any read would fail.
    let write_only = OpenOptions::new().write(true).open(&path).expect("opens");
    let served = serve_file(
        write_only,
        &Conditions::default(),
        true,
        &MediaLimits::DEFAULT,
    );
    match served.expect("is served") {
        Served::File {
            payload: Payload::Withheld { length },
            ..
        } => assert_eq!(length, 40 * 1024 * 1024),
        _ => panic!("expected the length of the whole file, withheld"),
    }
}

#[test]
fn a_file_over_the_size_limit_is_refused_from_its_length() {
    let directory = TempDir::new().expect("makes a directory");
    let path = write_file(&directory, "a.mp4", &[0; 100]);
    let limits = MediaLimits {
        maximum_file_bytes: 99,
        ..MediaLimits::DEFAULT
    };
    let served = serve_file(
        File::open(&path).expect("opens"),
        &Conditions::default(),
        false,
        &limits,
    );
    assert!(matches!(served, Err(FileError::TooLarge { .. })));
    let at_limit = MediaLimits {
        maximum_file_bytes: 100,
        ..MediaLimits::DEFAULT
    };
    let served = serve_file(
        File::open(&path).expect("opens"),
        &Conditions::default(),
        false,
        &at_limit,
    );
    assert!(served.is_ok());
}

#[tokio::test]
async fn a_file_larger_than_a_chunk_is_streamed_whole_and_in_order() {
    let directory = TempDir::new().expect("makes a directory");
    let bytes: Vec<u8> = (0..=250_u8).cycle().take(3 * CHUNK_BYTES + 17).collect();
    let path = write_file(&directory, "a.mp4", &bytes);
    let served = serve_file(
        File::open(&path).expect("opens"),
        &Conditions::default(),
        false,
        &MediaLimits::DEFAULT,
    )
    .expect("is served");
    let Served::File { payload, .. } = served else {
        panic!("expected the whole file");
    };
    assert_eq!(body_of(payload).await.expect("reads"), bytes);
}

#[tokio::test]
async fn a_range_inside_a_large_file_streams_only_its_bytes() {
    let directory = TempDir::new().expect("makes a directory");
    let bytes: Vec<u8> = (0..=250_u8).cycle().take(3 * CHUNK_BYTES).collect();
    let path = write_file(&directory, "a.mp4", &bytes);
    let start = CHUNK_BYTES - 5;
    let end = 2 * CHUNK_BYTES + 5;
    let served = serve_file(
        File::open(&path).expect("opens"),
        &range(&format!("bytes={start}-{end}")),
        false,
        &MediaLimits::DEFAULT,
    );
    let (payload, _, first, last, _) = expect_part(served);
    assert_eq!((first, last), (start as u64, end as u64));
    assert_eq!(body_of(payload).await.expect("reads"), bytes[start..=end]);
}

#[tokio::test]
async fn a_file_cut_short_in_place_after_it_was_measured_ends_the_answer_with_an_error() {
    let directory = TempDir::new().expect("makes a directory");
    let path = write_file(&directory, "a.mp4", &vec![1; 2 * CHUNK_BYTES]);
    let served = serve_file(
        File::open(&path).expect("opens"),
        &Conditions::default(),
        false,
        &MediaLimits::DEFAULT,
    )
    .expect("is served");
    let Served::File { payload, .. } = served else {
        panic!("expected the whole file");
    };
    let mut writer = OpenOptions::new().write(true).open(&path).expect("opens");
    writer.set_len(10).expect("cuts");
    writer.flush().expect("flushes");
    assert!(body_of(payload).await.is_err());
}

/// The media lines of the playground, oldest first.
fn media_lines(running: &crate::test_support::Running) -> Vec<String> {
    running
        .state
        .log()
        .newest(100)
        .into_iter()
        .map(|line| line.text)
        .filter(|text| text.starts_with("PLAYGROUND media_"))
        .collect()
}

#[tokio::test]
async fn a_media_file_a_page_asks_for_that_is_not_there_is_recorded_by_checked_name() {
    let running = crate::test_support::start(&crate::test_support::STARTER_FILES).await;
    for path in ["/playground/media/ghost.png", "/playground/media/notes.txt"] {
        let answer = crate::client::get(running.port, path)
            .await
            .expect("answers");
        assert_eq!(answer.status, axum::http::StatusCode::NOT_FOUND, "{path}");
    }
    assert_eq!(
        media_lines(&running),
        vec![
            "PLAYGROUND media_missing name=ghost.png".to_owned(),
            "PLAYGROUND media_missing name=-".to_owned(),
        ]
    );
}

#[tokio::test]
async fn every_refused_remove_writes_one_media_refused_line_with_its_cause() {
    let running = crate::test_support::start(&crate::test_support::STARTER_FILES).await;
    let path = "/dev/playground/media/remove";
    for body in [r#"{"name": "ghost.png"}"#, r#"{"name": "notes.txt"}"#, "{"] {
        let answer = crate::client::post_json(running.port, path, body)
            .await
            .expect("answers");
        assert_eq!(answer.status, axum::http::StatusCode::BAD_REQUEST, "{body}");
    }
    assert_eq!(
        media_lines(&running),
        vec![
            "PLAYGROUND media_refused verb=remove name=ghost.png cause=not_found received_bytes=21"
                .to_owned(),
            "PLAYGROUND media_refused verb=remove name=- cause=invalid_media_name \
             received_bytes=21"
                .to_owned(),
            "PLAYGROUND media_refused verb=remove name=- cause=invalid_body received_bytes=1"
                .to_owned(),
        ]
    );
}

#[tokio::test]
async fn an_add_records_its_kind_the_bytes_received_and_its_duration() {
    let running = crate::test_support::start(&crate::test_support::STARTER_FILES).await;
    let body = r#"{"name": "dot.png", "data_base64": "AAAA"}"#;
    let answer = crate::client::post_json(running.port, "/dev/playground/media", body)
        .await
        .expect("answers");
    assert_eq!(answer.status, axum::http::StatusCode::OK, "{}", answer.body);
    let lines = media_lines(&running);
    assert_eq!(lines.len(), 1, "{lines:?}");
    let (head, duration) = lines[0].rsplit_once(" duration_ms=").expect("a duration");
    assert_eq!(
        head,
        format!(
            "PLAYGROUND media_add name=dot.png bytes=3 kind=image received_bytes={}",
            body.len()
        )
    );
    assert!(duration.parse::<u64>().is_ok(), "{lines:?}");
}

#[tokio::test]
async fn a_media_file_a_page_did_not_get_is_recorded_as_missing_or_unreadable() {
    use crate::test_support::{STARTER_FILES, start};
    let running = start(&STARTER_FILES).await;
    super::record_media_refusal(&running.state, "hall.png", FileError::NotFound);
    super::record_media_refusal(
        &running.state,
        "hall.png",
        FileError::Io(std::io::ErrorKind::PermissionDenied),
    );
    super::record_media_refusal(&running.state, "../up.png", FileError::Stopped);
    // A refusal that is neither (a name that is not media is a 404 too) says only `-`.
    super::record_media_refusal(&running.state, "notes.txt", FileError::InvalidName);
    super::record_media_refusal(
        &running.state,
        "hall.png",
        FileError::TooLarge { maximum_bytes: 1 },
    );
    let lines: Vec<String> = running
        .state
        .log()
        .newest(100)
        .into_iter()
        .map(|line| line.text)
        .filter(|text| text.starts_with("PLAYGROUND "))
        .collect();
    assert_eq!(
        lines,
        [
            "PLAYGROUND media_missing name=hall.png",
            "PLAYGROUND media_unreadable name=hall.png reason=io",
            "PLAYGROUND media_unreadable name=- reason=stopped",
            "PLAYGROUND media_missing name=-",
        ]
    );
}

fn synthetic_png(width: u32, height: u32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((width * height * 3) as usize);
    // Smooth continuous-tone lighting with subtle film grain mimics painterly/photographic plates:
    // PNG struggles to compress non-repeating continuous tones while lossy WebP compresses >90%.
    let mut rng: u64 = 0x9e37_79b9_7f4a_7c15;
    for y in 0..height {
        let fy = f64::from(y) / f64::from(height.max(1));
        for x in 0..width {
            let fx = f64::from(x) / f64::from(width.max(1));
            rng = rng
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let grain = ((rng >> 56) as i32 % 9) - 4;
            let wave = ((fx * 6.0).sin() * (fy * 5.0).cos() * 48.0) as i32;
            let r = ((fx * 180.0 + 35.0) as i32 + wave + grain).clamp(0, 255) as u8;
            let g = ((fy * 160.0 + 45.0) as i32 - wave / 2 + grain).clamp(0, 255) as u8;
            let b = (((1.0 - fx) * 170.0 + 40.0) as i32 + grain).clamp(0, 255) as u8;
            pixels.extend_from_slice(&[r, g, b]);
        }
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("writes png header");
    writer.write_image_data(&pixels).expect("writes png pixels");
    drop(writer);
    out
}

async fn call_media(
    running: &crate::test_support::Running,
    name: &str,
    query: super::MediaQuery,
    headers: axum::http::HeaderMap,
) -> (axum::http::StatusCode, axum::http::HeaderMap, Vec<u8>) {
    use axum::extract::{Path as UrlPath, Query, State};
    use axum::http::Method;

    let response = super::media_file(
        State(std::sync::Arc::clone(&running.state)),
        UrlPath(name.to_owned()),
        Query(query),
        Method::GET,
        headers,
    )
    .await;
    let status = response.status();
    let resp_headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("reads body")
        .to_vec();
    (status, resp_headers, bytes)
}

#[tokio::test]
async fn accept_image_webp_serves_cached_webp_below_quarter_of_png_bytes_and_honors_if_none_match()
{
    use axum::http::{HeaderMap, HeaderValue, StatusCode, header};

    let running = crate::test_support::start(&crate::test_support::STARTER_FILES).await;
    let media_dir = super::media_directory(running.state.playground().files());
    std::fs::create_dir_all(&media_dir).expect("creates media dir");
    let png_bytes = synthetic_png(640, 480);
    std::fs::write(media_dir.join("plate-harbor.png"), &png_bytes).expect("writes png");

    let mut webp_headers = HeaderMap::new();
    webp_headers.insert(
        header::ACCEPT,
        HeaderValue::from_static("image/avif,image/webp,image/png,*/*;q=0.8"),
    );
    let (status, headers, webp_bytes) = call_media(
        &running,
        "plate-harbor.png",
        super::MediaQuery::default(),
        webp_headers.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "image/webp");
    assert_eq!(headers[header::VARY], "Accept");
    assert_eq!(
        headers[header::CACHE_CONTROL],
        "private, max-age=3600, immutable"
    );
    assert!(webp_bytes.starts_with(b"RIFF") && &webp_bytes[8..12] == b"WEBP");
    assert!(
        webp_bytes.len() * 4 < png_bytes.len(),
        "expected WebP ({} B) to be <25% of PNG ({} B)",
        webp_bytes.len(),
        png_bytes.len()
    );
    let etag = headers[header::ETAG].to_str().expect("etag").to_owned();

    // Cached rendition lives under .webp-cache and original PNG remains intact on disk.
    let cache_dir = media_dir.join(super::WEBP_CACHE_DIRECTORY);
    assert!(std::fs::read_dir(&cache_dir).expect("cache dir").count() == 1);
    assert_eq!(
        std::fs::read(media_dir.join("plate-harbor.png")).expect("reads png"),
        png_bytes
    );

    // Matching If-None-Match returns 304 Not Modified with empty body.
    let mut conditional = webp_headers.clone();
    conditional.insert(
        header::IF_NONE_MATCH,
        HeaderValue::from_str(&etag).expect("etag header"),
    );
    let (status_304, headers_304, body_304) = call_media(
        &running,
        "plate-harbor.png",
        super::MediaQuery::default(),
        conditional,
    )
    .await;
    assert_eq!(status_304, StatusCode::NOT_MODIFIED);
    assert!(body_304.is_empty());
    assert_eq!(headers_304[header::ETAG], etag.as_str());

    // ?fmt=raw bypasses WebP transcoding and serves the original PNG.
    let (raw_status, raw_headers, raw_bytes) = call_media(
        &running,
        "plate-harbor.png",
        super::MediaQuery {
            w: None,
            fmt: Some("raw".to_owned()),
        },
        webp_headers,
    )
    .await;
    assert_eq!(raw_status, StatusCode::OK);
    assert_eq!(raw_headers[header::CONTENT_TYPE], "image/png");
    assert_eq!(raw_bytes, png_bytes);
}

#[tokio::test]
async fn responsive_width_downscales_cleanly_and_unlisted_widths_are_ignored() {
    use axum::http::{HeaderMap, HeaderValue, StatusCode, header};

    let running = crate::test_support::start(&crate::test_support::STARTER_FILES).await;
    let media_dir = super::media_directory(running.state.playground().files());
    std::fs::create_dir_all(&media_dir).expect("creates media dir");
    let png_bytes = synthetic_png(640, 480);
    std::fs::write(media_dir.join("head-4.png"), &png_bytes).expect("writes png");

    let mut webp_headers = HeaderMap::new();
    webp_headers.insert(header::ACCEPT, HeaderValue::from_static("image/webp"));

    let (status, headers, thumb_bytes) = call_media(
        &running,
        "head-4.png",
        super::MediaQuery {
            w: Some("256".to_owned()),
            fmt: None,
        },
        webp_headers.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "image/webp");
    let thumb_header = df_imagery::source_header(&thumb_bytes).expect("decodes webp header");
    assert_eq!(thumb_header.dimensions.width_px(), 256);
    assert_eq!(thumb_header.dimensions.height_px(), 192);
    assert!(
        thumb_bytes.len() * 10 < png_bytes.len(),
        "expected 256px WebP ({} B) to be <10% of PNG ({} B)",
        thumb_bytes.len(),
        png_bytes.len()
    );

    // Unlisted width (?w=9999) is ignored safely and falls back to original dimensions.
    let (status_unlisted, headers_unlisted, full_bytes) = call_media(
        &running,
        "head-4.png",
        super::MediaQuery {
            w: Some("9999".to_owned()),
            fmt: None,
        },
        webp_headers,
    )
    .await;
    assert_eq!(status_unlisted, StatusCode::OK);
    assert_eq!(headers_unlisted[header::CONTENT_TYPE], "image/webp");
    let full_header = df_imagery::source_header(&full_bytes).expect("decodes webp header");
    assert_eq!(full_header.dimensions.width_px(), 640);
    assert_eq!(full_header.dimensions.height_px(), 480);

    let cache_names: Vec<String> = std::fs::read_dir(media_dir.join(super::WEBP_CACHE_DIRECTORY))
        .expect("cache dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(
        cache_names.iter().all(|name| !name.contains("9999")),
        "unlisted width must never create a cache entry: {cache_names:?}"
    );
}

#[tokio::test]
async fn client_without_webp_accept_receives_original_png_and_appropriate_cache_control() {
    use axum::http::{HeaderMap, HeaderValue, StatusCode, header};

    let running = crate::test_support::start(&crate::test_support::STARTER_FILES).await;
    let media_dir = super::media_directory(running.state.playground().files());
    std::fs::create_dir_all(&media_dir).expect("creates media dir");
    let png_bytes = synthetic_png(320, 240);
    std::fs::write(media_dir.join("tavern.png"), &png_bytes).expect("writes mutable png");
    std::fs::write(media_dir.join("ref-9.png"), &png_bytes).expect("writes immutable png");

    let mut png_only = HeaderMap::new();
    png_only.insert(
        header::ACCEPT,
        HeaderValue::from_static("image/png,*/*;q=0.8"),
    );

    let (status, headers, body) = call_media(
        &running,
        "tavern.png",
        super::MediaQuery::default(),
        png_only.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "image/png");
    assert_eq!(headers[header::CACHE_CONTROL], "no-cache");
    assert_eq!(headers[header::VARY], "Accept");
    assert_eq!(body, png_bytes);

    let (imm_status, imm_headers, imm_body) = call_media(
        &running,
        "ref-9.png",
        super::MediaQuery::default(),
        png_only,
    )
    .await;
    assert_eq!(imm_status, StatusCode::OK);
    assert_eq!(imm_headers[header::CONTENT_TYPE], "image/png");
    assert_eq!(
        imm_headers[header::CACHE_CONTROL],
        "private, max-age=3600, immutable"
    );
    assert_eq!(imm_body, png_bytes);
}
