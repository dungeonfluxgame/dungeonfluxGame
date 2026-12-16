//! Static package, page, catalog, and level-file serving with canonical containment, strong ETags,
//! precompressed sibling support, and `304 Not Modified` handling.
use std::path::{Path as FilePath, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};

use crate::catalog::FileError;
use crate::limits::MAXIMUM_LEVEL_FILE_BYTES;

use super::helpers::{record, sanitize_log_token};
use super::host::BattleHost;

/// The page's file in the package directory.
const PAGE_FILE: &str = "index.html";
/// The Character Creator demo page's file in the package directory.
const CREATOR_PAGE_FILE: &str = "creator.html";

/// Why a file could not be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SendError {
    Missing,
    TooLarge,
}

/// Verifies that `candidate` resolves canonically inside canonicalized `root`, is a regular file,
/// and does not exceed `max_bytes`, returning its canonical path without reading file bytes.
fn canonical_bounded_within(
    root: &FilePath,
    candidate: &FilePath,
    max_bytes: u64,
) -> Result<PathBuf, SendError> {
    let canonical_root = std::fs::canonicalize(root).map_err(|_| SendError::Missing)?;
    let canonical_candidate = std::fs::canonicalize(candidate).map_err(|_| SendError::Missing)?;
    if !canonical_candidate.starts_with(&canonical_root) {
        return Err(SendError::Missing);
    }
    let metadata = std::fs::metadata(&canonical_candidate).map_err(|_| SendError::Missing)?;
    if !metadata.is_file() {
        return Err(SendError::Missing);
    }
    if metadata.len() > max_bytes {
        return Err(SendError::TooLarge);
    }
    Ok(canonical_candidate)
}

/// Reads `candidate` only if its canonicalized path remains inside canonicalized `root`, is a
/// regular file (never following symlinks outside `root`), and does not exceed `max_bytes`.
pub(crate) fn read_bounded_within(
    root: &FilePath,
    candidate: &FilePath,
    max_bytes: u64,
) -> Result<Vec<u8>, SendError> {
    let canonical_candidate = canonical_bounded_within(root, candidate, max_bytes)?;
    std::fs::read(&canonical_candidate).map_err(|_| SendError::Missing)
}

fn content_type(file: &str) -> &'static str {
    match file.rsplit_once('.').map(|(_, extension)| extension) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("json") => "application/json",
        Some("webp") => "image/webp",
        Some("glb") => "model/gltf-binary",
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("wav") => "audio/wav",
        Some("mp4") => "video/mp4",
        _ => "application/octet-stream",
    }
}

/// Cache policy applied to files served by [`send_file_cached`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CachePolicy {
    /// Content-immutable battle assets (normalized starter weapon `.glb` meshes).
    Immutable,
    /// Static battle assets (`/pkg/*`, `.glb`, `.clip.json`, `.webp`, audio, splats).
    StaticAsset,
    /// Manifests and HTML entrypoints that must revalidate via `ETag` (`304 Not Modified`).
    Revalidate,
}

impl CachePolicy {
    fn header_value(self) -> HeaderValue {
        match self {
            Self::Immutable => HeaderValue::from_static("public, max-age=86400, immutable"),
            Self::StaticAsset => HeaderValue::from_static("public, max-age=3600"),
            Self::Revalidate => HeaderValue::from_static("no-cache"),
        }
    }
}

fn etag_for_bytes(bytes: &[u8], suffix: Option<&str>) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(24);
    for byte in digest.iter().take(12) {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    match suffix {
        Some(tag) => format!("\"{hex}-{tag}\""),
        None => format!("\"{hex}\""),
    }
}

fn if_none_match_matches(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|raw| {
            raw.split(',').map(str::trim).any(|candidate| {
                candidate == "*" || candidate == etag || candidate.strip_prefix("W/") == Some(etag)
            })
        })
}

fn send_error_response(error: SendError) -> Response {
    match error {
        SendError::Missing => StatusCode::NOT_FOUND.into_response(),
        SendError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    }
}

fn build_cached_file_response(
    file: &str,
    bytes: Vec<u8>,
    etag: &str,
    policy: CachePolicy,
    content_encoding: Option<&'static str>,
    vary_accept_encoding: bool,
    headers: &HeaderMap,
) -> Response {
    let cache_control = policy.header_value();
    if if_none_match_matches(headers, etag) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        let resp_headers = response.headers_mut();
        resp_headers.insert(header::CACHE_CONTROL, cache_control);
        if let Ok(value) = HeaderValue::from_str(etag) {
            resp_headers.insert(header::ETAG, value);
        }
        if vary_accept_encoding {
            resp_headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        }
        return response;
    }
    let mut response = ([(header::CONTENT_TYPE, content_type(file))], bytes).into_response();
    let resp_headers = response.headers_mut();
    resp_headers.insert(header::CACHE_CONTROL, cache_control);
    if let Ok(value) = HeaderValue::from_str(etag) {
        resp_headers.insert(header::ETAG, value);
    }
    if vary_accept_encoding {
        resp_headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    if let Some(encoding) = content_encoding {
        resp_headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
    }
    response
}

/// Sends the file at `candidate` after verifying canonical containment inside `root` (named `file`
/// for its Content-Type), emitting a strong `ETag`, answering `304 Not Modified` on
/// `If-None-Match`, and applying `policy`.
pub(crate) async fn send_file_cached(
    root: PathBuf,
    candidate: PathBuf,
    file: &str,
    policy: CachePolicy,
    headers: &HeaderMap,
) -> Response {
    let read = tokio::task::spawn_blocking(move || {
        read_bounded_within(&root, &candidate, MAXIMUM_LEVEL_FILE_BYTES).map(|bytes| {
            let etag = etag_for_bytes(&bytes, None);
            (bytes, etag)
        })
    })
    .await;
    match read {
        Ok(Ok((bytes, etag))) => {
            build_cached_file_response(file, bytes, &etag, policy, None, false, headers)
        }
        Ok(Err(error)) => send_error_response(error),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub(super) async fn page(State(host): State<Arc<BattleHost>>, headers: HeaderMap) -> Response {
    send_file_cached(
        host.package_directory.clone(),
        host.package_directory.join(PAGE_FILE),
        PAGE_FILE,
        CachePolicy::Revalidate,
        &headers,
    )
    .await
}

pub(super) async fn creator_page(
    State(host): State<Arc<BattleHost>>,
    headers: HeaderMap,
) -> Response {
    send_file_cached(
        host.package_directory.clone(),
        host.package_directory.join(CREATOR_PAGE_FILE),
        CREATOR_PAGE_FILE,
        CachePolicy::Revalidate,
        &headers,
    )
    .await
}

fn sorted_catalog_list(host: &BattleHost) -> df_battlefield::wire::LevelList {
    let mut list = host.catalog.list();
    if let Some(default) = host.active_level() {
        list.levels.sort_by_key(|level| level.id != default);
    }
    list
}

/// Lightweight splat stage metadata for the Character Creator (no gameplay arena started).
pub(super) async fn creator_stage(State(host): State<Arc<BattleHost>>) -> Response {
    let list = sorted_catalog_list(&host);
    let mut stages = Vec::with_capacity(list.levels.len());
    for mut level in list.levels {
        let stage_point = if let Some(floor) = host.floors.get(&level.id) {
            level.drape_cm = floor.drape_cm();
            let grid = floor.view();
            let mid_col = f32::from(grid.cols) * 0.5;
            let mid_row = f32::from(grid.rows) * 0.5;
            // Centre the preview on an open floor square.
            let best = floor
                .open_squares()
                .into_iter()
                .min_by(|&(c1, r1), &(c2, r2)| {
                    let d1 = (f32::from(c1) - mid_col).hypot(f32::from(r1) - mid_row);
                    let d2 = (f32::from(c2) - mid_col).hypot(f32::from(r2) - mid_row);
                    d1.total_cmp(&d2)
                });
            if let Some((col, row)) = best {
                let y = floor.floor_height(col, row).unwrap_or(grid.origin_m[1]);
                [
                    grid.origin_m[0] + (f32::from(col) + 0.5) * grid.square_m,
                    y,
                    grid.origin_m[2] + (f32::from(row) + 0.5) * grid.square_m,
                ]
            } else {
                [
                    grid.origin_m[0] + mid_col * grid.square_m,
                    grid.origin_m[1],
                    grid.origin_m[2] + mid_row * grid.square_m,
                ]
            }
        } else {
            [0.0, 0.0, 0.0]
        };
        let (scene_view, _) = host.scene(&level.id).await;
        let grade = scene_view
            .as_ref()
            .and_then(|s| s.grade)
            .unwrap_or_default();
        let patina = scene_view
            .as_ref()
            .and_then(|s| s.patina)
            .unwrap_or_default();
        stages.push(df_battlefield::wire::CreatorStageEntry {
            level,
            stage_point,
            grade,
            patina,
        });
    }
    Json(df_battlefield::wire::CreatorStageList { stages }).into_response()
}

pub(super) async fn package_file(
    State(host): State<Arc<BattleHost>>,
    Path(file): Path<String>,
    headers: HeaderMap,
) -> Response {
    let valid = !file.starts_with('.')
        && file
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'));
    if !valid {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let root = host.package_directory.clone();
    let path = root.join(&file);
    let compressible = df_table_host::playground::encoding::is_compressible_extension(&file);
    let preferred = if compressible {
        df_table_host::playground::encoding::preferred_encodings_from_headers(&headers)
    } else {
        df_table_host::playground::encoding::PreferredEncodings::default()
    };
    let read = tokio::task::spawn_blocking(move || {
        use std::io::Read as _;
        let canonical_base = canonical_bounded_within(&root, &path, MAXIMUM_LEVEL_FILE_BYTES)?;
        for encoding in preferred.iter() {
            if let Some((sibling, metadata)) =
                df_table_host::playground::encoding::open_precompressed_file(
                    &root,
                    &path,
                    encoding,
                    MAXIMUM_LEVEL_FILE_BYTES,
                )
            {
                let capacity = usize::try_from(metadata.len()).unwrap_or(0);
                let mut compressed = Vec::with_capacity(capacity);
                if sibling
                    .take(MAXIMUM_LEVEL_FILE_BYTES.saturating_add(1))
                    .read_to_end(&mut compressed)
                    .is_ok()
                    && !compressed.is_empty()
                    && u64::try_from(compressed.len()).unwrap_or(u64::MAX)
                        <= MAXIMUM_LEVEL_FILE_BYTES
                {
                    let etag = etag_for_bytes(&compressed, Some(encoding.header_value()));
                    return Ok((compressed, Some(encoding), etag));
                }
            }
        }
        let base_bytes = std::fs::read(&canonical_base).map_err(|_| SendError::Missing)?;
        if u64::try_from(base_bytes.len()).unwrap_or(u64::MAX) > MAXIMUM_LEVEL_FILE_BYTES {
            return Err(SendError::TooLarge);
        }
        let etag = etag_for_bytes(&base_bytes, None);
        Ok((base_bytes, None, etag))
    })
    .await;
    match read {
        Ok(Ok((bytes, encoding, etag))) => {
            let policy = if file.ends_with(".html") {
                CachePolicy::Revalidate
            } else {
                CachePolicy::StaticAsset
            };
            build_cached_file_response(
                &file,
                bytes,
                &etag,
                policy,
                encoding.map(|enc| enc.header_value()),
                compressible,
                &headers,
            )
        }
        Ok(Err(error)) => send_error_response(error),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// The served levels, the default level first: the pages show the first when asked for none.
pub(super) async fn levels(State(host): State<Arc<BattleHost>>) -> Response {
    let mut list = sorted_catalog_list(&host);
    for level in &mut list.levels {
        if let Some(floor) = host.floors.get(&level.id) {
            level.drape_cm = floor.drape_cm();
        }
    }
    Json(list).into_response()
}

pub(super) async fn level_file(
    State(host): State<Arc<BattleHost>>,
    Path((level, file)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match host.catalog.file_path(&level, &file) {
        Ok(path) => {
            let Some(root) = host.catalog.level_directory(&level) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            send_file_cached(root, path, &file, CachePolicy::StaticAsset, &headers).await
        }
        Err(error) => {
            let reason = match error {
                FileError::UnknownLevel => "unknown_level",
                FileError::InvalidPath => "invalid_path",
            };
            record(format!(
                "BATTLE file_refused level={} reason={reason}",
                sanitize_log_token(&level)
            ));
            match error {
                FileError::UnknownLevel => StatusCode::NOT_FOUND.into_response(),
                FileError::InvalidPath => StatusCode::BAD_REQUEST.into_response(),
            }
        }
    }
}
