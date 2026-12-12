//! Serves the built account app bundle at `/app/`. The shell (`index.html`) answers `/app`,
//! `/app/` and every unknown `/app/<path>` directly with status 200 and no redirect of any
//! kind: a URL fragment (an emailed token, an invitation) survives a redirect, so a redirect
//! could carry it somewhere else. Assets are plain files with strict types; nothing outside the
//! bundle directory is ever read.

use std::{
    ffi::OsString,
    fmt::Write as _,
    io::Read,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use axum::{
    Router,
    extract::{Path as UrlPath, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use sha2::{Digest, Sha256};

use df_account_app::wire::ErrorCode;

use super::guard::ApiFailure;

const CONTENT_SECURITY_POLICY: &str = concat!(
    "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; ",
    "style-src 'self'; font-src 'self'; ",
    "img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; ",
    "form-action 'self' https://accounts.google.com"
);
const INDEX_FILE: &str = "index.html";
const ASSETS_PREFIX: &str = "assets/";
const API_PREFIX: &str = "api";
const SHELL_CACHE_CONTROL: &str = "no-cache";
const ASSET_CACHE_CONTROL: &str = "public, max-age=3600";
/// A bundle file larger than this is not served; the wasm module is far below it.
pub(crate) const MAXIMUM_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// The content type of a bundle file, by extension; `None` for anything the bundle never holds.
fn content_type(path: &str) -> Option<&'static str> {
    let (_, extension) = path.rsplit_once('.')?;
    Some(match extension {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "css" => "text/css; charset=utf-8",
        "webp" => "image/webp",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "woff2" => "font/woff2",
        "json" => "application/json",
        "ico" => "image/x-icon",
        _ => return None,
    })
}

/// A relative path made only of ordinary names: no `..`, no root, no drive, no backslash, no NUL.
fn is_safe_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', '\0', ':'])
        && Path::new(path)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
        && path.split('/').all(|segment| !segment.is_empty())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContentEncoding {
    Brotli,
    Gzip,
}

impl ContentEncoding {
    const fn header_value(self) -> &'static str {
        match self {
            Self::Brotli => "br",
            Self::Gzip => "gzip",
        }
    }

    const fn extension(self) -> &'static str {
        match self {
            Self::Brotli => "br",
            Self::Gzip => "gz",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PreferredEncodings {
    items: [ContentEncoding; 2],
    len: usize,
}

impl PreferredEncodings {
    const EMPTY: Self = Self {
        items: [ContentEncoding::Brotli, ContentEncoding::Gzip],
        len: 0,
    };

    fn iter(&self) -> std::iter::Copied<std::slice::Iter<'_, ContentEncoding>> {
        self.items[..self.len].iter().copied()
    }
}

/// Parses RFC 9110 §12.5.3 `Accept-Encoding` headers, preferring `br` over `gzip` on equal
/// quality and failing closed on explicit `q=0` refusals.
fn preferred_encodings_from_headers(headers: &HeaderMap) -> PreferredEncodings {
    let mut brotli_permille: Option<u16> = None;
    let mut gzip_permille: Option<u16> = None;
    let mut wildcard_permille: Option<u16> = None;

    for raw in headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
    {
        for item in raw.split(',') {
            let trimmed = item.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Some((coding, quality_permille)) = parse_encoding_entry(trimmed) else {
                continue;
            };
            if coding.eq_ignore_ascii_case("br") {
                record_quality(&mut brotli_permille, quality_permille);
            } else if coding.eq_ignore_ascii_case("gzip") || coding.eq_ignore_ascii_case("x-gzip") {
                record_quality(&mut gzip_permille, quality_permille);
            } else if coding == "*" {
                record_quality(&mut wildcard_permille, quality_permille);
            }
        }
    }

    let br_q = brotli_permille.or(wildcard_permille).unwrap_or(0);
    let gz_q = gzip_permille.or(wildcard_permille).unwrap_or(0);
    match (br_q > 0, gz_q > 0) {
        (false, false) => PreferredEncodings::EMPTY,
        (true, false) => PreferredEncodings {
            items: [ContentEncoding::Brotli, ContentEncoding::Gzip],
            len: 1,
        },
        (false, true) => PreferredEncodings {
            items: [ContentEncoding::Gzip, ContentEncoding::Brotli],
            len: 1,
        },
        (true, true) if br_q >= gz_q => PreferredEncodings {
            items: [ContentEncoding::Brotli, ContentEncoding::Gzip],
            len: 2,
        },
        (true, true) => PreferredEncodings {
            items: [ContentEncoding::Gzip, ContentEncoding::Brotli],
            len: 2,
        },
    }
}

fn record_quality(slot: &mut Option<u16>, quality_permille: u16) {
    *slot = Some(match *slot {
        Some(0) => 0,
        _ if quality_permille == 0 => 0,
        Some(existing) => existing.max(quality_permille),
        None => quality_permille,
    });
}

fn parse_encoding_entry(entry: &str) -> Option<(&str, u16)> {
    let mut parts = entry.split(';');
    let coding = parts.next()?.trim();
    if coding.is_empty() {
        return None;
    }
    let mut quality_permille: u16 = 1_000;
    for parameter in parts {
        let param = parameter.trim();
        if param.is_empty() {
            continue;
        }
        let (key, value) = param.split_once('=')?;
        if key.trim().eq_ignore_ascii_case("q") {
            quality_permille = parse_qvalue_permille(value.trim())?;
        }
    }
    Some((coding, quality_permille))
}

fn parse_qvalue_permille(raw: &str) -> Option<u16> {
    if raw.is_empty() {
        return None;
    }
    if let Some((whole, frac)) = raw.split_once('.') {
        if frac.len() > 3 || !frac.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        match whole {
            "1" if frac.bytes().all(|byte| byte == b'0') => Some(1_000),
            "0" => {
                let mut value: u16 = 0;
                let mut scale: u16 = 100;
                for byte in frac.bytes() {
                    value += u16::from(byte - b'0') * scale;
                    scale /= 10;
                }
                Some(value)
            }
            _ => None,
        }
    } else {
        match raw {
            "0" => Some(0),
            "1" => Some(1_000),
            _ => None,
        }
    }
}

fn is_compressible_extension(path: &str) -> bool {
    matches!(
        path.rsplit_once('.').map(|(_, extension)| extension),
        Some("html" | "js" | "mjs" | "wasm" | "css" | "svg" | "json")
    )
}

fn sibling_path(path: &Path, encoding: ContentEncoding) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(".");
    name.push(encoding.extension());
    PathBuf::from(name)
}

fn cache_control_for(path: &str) -> &'static str {
    if path.ends_with(".html") {
        SHELL_CACHE_CONTROL
    } else {
        ASSET_CACHE_CONTROL
    }
}

fn content_etag(bytes: &[u8], encoding: Option<ContentEncoding>) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    match encoding {
        Some(ContentEncoding::Brotli) => format!("\"{hex}-br\""),
        Some(ContentEncoding::Gzip) => format!("\"{hex}-gz\""),
        None => format!("\"{hex}\""),
    }
}

fn if_none_match_hits(headers: &HeaderMap, current_tag: &str) -> bool {
    let current_bare = current_tag.strip_prefix("W/").unwrap_or(current_tag);
    for raw in headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
    {
        let trimmed = raw.trim();
        if trimmed == "*" {
            return true;
        }
        if trimmed.split(',').any(|candidate| {
            let candidate = candidate.trim();
            let candidate_bare = candidate.strip_prefix("W/").unwrap_or(candidate);
            candidate == current_tag || candidate_bare == current_bare
        }) {
            return true;
        }
    }
    false
}

fn apply_common_headers(
    headers: &mut HeaderMap,
    cache_control: &'static str,
    encoding: Option<ContentEncoding>,
    compressible: bool,
    etag: Option<&str>,
) {
    if let Some(encoding) = encoding {
        headers.insert(
            header::CONTENT_ENCODING,
            HeaderValue::from_static(encoding.header_value()),
        );
    }
    if compressible {
        headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    if let Some(tag) = etag
        && let Ok(value) = HeaderValue::from_str(tag)
    {
        headers.insert(header::ETAG, value);
    }
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CONTENT_SECURITY_POLICY),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("strict-origin"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
}

fn cached_file_response(
    request_headers: &HeaderMap,
    content_type: &'static str,
    cache_control: &'static str,
    bytes: Vec<u8>,
    encoding: Option<ContentEncoding>,
    compressible: bool,
) -> Response {
    let etag = content_etag(&bytes, encoding);
    if if_none_match_hits(request_headers, &etag) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        apply_common_headers(
            response.headers_mut(),
            cache_control,
            encoding,
            compressible,
            Some(&etag),
        );
        return response;
    }
    let mut response = (StatusCode::OK, bytes).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    apply_common_headers(
        response.headers_mut(),
        cache_control,
        encoding,
        compressible,
        Some(&etag),
    );
    response
}

fn plain(status: StatusCode, text: &'static str) -> Response {
    let mut response = (status, text.as_bytes().to_vec()).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    apply_common_headers(
        response.headers_mut(),
        SHELL_CACHE_CONTROL,
        None,
        false,
        None,
    );
    response
}

/// Validates that `path` is a non-symlink regular file canonically contained in `canonical_root`
/// and within `MAXIMUM_FILE_BYTES`, returning its canonical path.
fn validate_contained_file(
    canonical_root: &Path,
    path: &Path,
    require_non_empty: bool,
) -> Option<PathBuf> {
    let sym = std::fs::symlink_metadata(path).ok()?;
    if sym.file_type().is_symlink() || !sym.is_file() || sym.len() > MAXIMUM_FILE_BYTES {
        return None;
    }
    if require_non_empty && sym.len() == 0 {
        return None;
    }
    let canonical = std::fs::canonicalize(path).ok()?;
    if !canonical.starts_with(canonical_root) {
        return None;
    }
    Some(canonical)
}

fn read_contained_bytes(
    canonical_root: &Path,
    path: &Path,
    require_non_empty: bool,
) -> Option<Vec<u8>> {
    let canonical = validate_contained_file(canonical_root, path, require_non_empty)?;
    let file = std::fs::File::open(&canonical).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAXIMUM_FILE_BYTES {
        return None;
    }
    if require_non_empty && meta.len() == 0 {
        return None;
    }
    let mut bytes = Vec::with_capacity((meta.len() as usize).min(64 * 1024));
    file.take(MAXIMUM_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if (bytes.len() as u64) > MAXIMUM_FILE_BYTES || (require_non_empty && bytes.is_empty()) {
        return None;
    }
    Some(bytes)
}

/// Reads a regular, non-symlink file inside the bundle off the async threads with a hard byte cap,
/// preferring a valid pre-compressed `.br` or `.gz` sibling when accepted; `None` when missing, a
/// symlink, outside `root`, or larger than `MAXIMUM_FILE_BYTES`.
async fn read_file(
    root: Arc<PathBuf>,
    relative: String,
    preferred: PreferredEncodings,
    compressible: bool,
) -> Option<(Vec<u8>, Option<ContentEncoding>)> {
    tokio::task::spawn_blocking(move || {
        let canonical_root = std::fs::canonicalize(&*root).ok()?;
        let base_path = root.join(relative);
        validate_contained_file(&canonical_root, &base_path, false)?;
        if compressible {
            for encoding in preferred.iter() {
                let sibling = sibling_path(&base_path, encoding);
                if let Some(bytes) = read_contained_bytes(&canonical_root, &sibling, true) {
                    return Some((bytes, Some(encoding)));
                }
            }
        }
        let bytes = read_contained_bytes(&canonical_root, &base_path, false)?;
        Some((bytes, None))
    })
    .await
    .ok()
    .flatten()
}

async fn shell(State(root): State<Arc<PathBuf>>, headers: HeaderMap) -> Response {
    let preferred = preferred_encodings_from_headers(&headers);
    match read_file(root, INDEX_FILE.to_owned(), preferred, true).await {
        Some((bytes, encoding)) => cached_file_response(
            &headers,
            "text/html; charset=utf-8",
            SHELL_CACHE_CONTROL,
            bytes,
            encoding,
            true,
        ),
        None => plain(
            StatusCode::SERVICE_UNAVAILABLE,
            "The account app is not built yet.",
        ),
    }
}

async fn file_or_shell(
    State(root): State<Arc<PathBuf>>,
    UrlPath(path): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    if path == API_PREFIX || path.starts_with("api/") {
        return ApiFailure::of(ErrorCode::NotFound).into_response();
    }
    let is_asset = path.starts_with(ASSETS_PREFIX);
    let path = path.trim_end_matches('/').to_owned();
    if !is_safe_relative(&path) {
        return plain(StatusCode::NOT_FOUND, "Not found.");
    }
    if let Some(kind) = content_type(&path) {
        let compressible = is_compressible_extension(&path);
        let preferred = if compressible {
            preferred_encodings_from_headers(&headers)
        } else {
            PreferredEncodings::EMPTY
        };
        if let Some((bytes, encoding)) =
            read_file(root.clone(), path.clone(), preferred, compressible).await
        {
            return cached_file_response(
                &headers,
                kind,
                cache_control_for(&path),
                bytes,
                encoding,
                compressible,
            );
        }
    }
    if is_asset || content_type(&path).is_some() {
        return plain(StatusCode::NOT_FOUND, "Not found.");
    }
    shell(State(root), headers).await
}

/// The bundle at `/app/`: the shell for every non-asset, non-API path, and the files under it.
pub fn router_for_bundle(directory: impl Into<PathBuf>) -> Router {
    Router::new()
        .route("/app", get(shell))
        .route("/app/", get(shell))
        .route("/app/{*path}", get(file_or_shell))
        .layer(axum::middleware::from_fn(crate::log::request_logging))
        .with_state(Arc::new(directory.into()))
}
