//! The media library: the pictures, sounds and videos an agent can put on the screens.
//!
//! Files live in `media/` under the playground's assets, are added and removed through the dev
//! API (so a command line on the same machine and a script can fill it), and are served to the
//! page by name, with `Range` answers so a video can start and seek. It owns the checks that
//! keep the library safe to serve: only plain names of known picture, sound and video types, no
//! SVG, size and count limits (`media_ingest`), and a content type that the browser may not
//! guess at. It does not decide what is shown or played: the scene does.
//!
//! A file is never held whole: an answer opens the file once, takes its length and entity tag from
//! that handle and streams the bytes from it in `SERVE_CHUNK_BYTES` chunks (a `HEAD` reads none),
//! and an add is decoded to a staged file as the request arrives (`media_upload`, `media_store`).
//!
//! Its audit lines carry a name only when it is a plain media name: `media_add` (with its kind,
//! size and duration), `media_remove`, `media_refused verb=add|remove cause=..` for every refused
//! add or remove, `media_missing` for a file a page asked for that is not there, and
//! `media_unreadable` for one that could not be read.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
#[cfg(feature = "dev-surfaces")]
use axum::routing::{get, post};
#[cfg(feature = "dev-surfaces")]
use axum::{Json, Router};
use base64::Engine;
use futures_util::Stream;
#[cfg(feature = "dev-surfaces")]
use futures_util::StreamExt;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc::Sender;
use tokio::task::JoinHandle;

use df_playground::media::{MediaEntry, MediaKind, content_type, media_kind};
use df_playground::scene::SceneChange;
#[cfg(feature = "dev-surfaces")]
use df_table::event::RejectionCause;
#[cfg(feature = "dev-surfaces")]
use df_types::saturating_millis;

use crate::blocking::run_blocking;
#[cfg(feature = "dev-surfaces")]
use crate::dev_http::parse_body;
use crate::limits::{SERVE_CHUNK_BYTES, UPLOAD_PIECE_BYTES, UPLOAD_QUEUE_PIECES};
#[cfg(feature = "dev-surfaces")]
use crate::media_ingest::IngestError;
use crate::media_ingest::MediaLimits;
pub use crate::media_ingest::{
    MAXIMUM_MEDIA_BYTES, MAXIMUM_MEDIA_FILES, MAXIMUM_UPLOAD_BODY_BYTES, MAXIMUM_VIDEO_DURATION,
    video_limits_text,
};
use crate::media_range::{ByteSpan, RangeRequest, parse_range};
use crate::media_store::{AddError, Added, ingest_upload};
use crate::playground::{FileError, PlaygroundFiles, playground_line, refuse_file};
#[cfg(feature = "dev-surfaces")]
use crate::playground::{PlaygroundChangeError, answer_change, reject_change_body};
use crate::state::AppState;
use crate::wire::MediaAdd;
#[cfg(feature = "dev-surfaces")]
use crate::wire::{MediaRemove, path};

const MEDIA_DIRECTORY: &str = "media";
const WEBP_CACHE_DIRECTORY: &str = ".webp-cache";
const WEBP_SCENE_QUALITY: f32 = 82.0;
const WEBP_THUMBNAIL_QUALITY: f32 = 80.0;
const IMMUTABLE_MEDIA_CACHE_CONTROL: &str = "private, max-age=3600, immutable";
const MUTABLE_MEDIA_CACHE_CONTROL: &str = "no-cache";
const IMMUTABLE_MEDIA_PREFIXES: [&str; 12] = [
    "plate-",
    "voice-",
    "head-",
    "ref-",
    "clue-",
    "inset-",
    "cast-",
    "story-",
    "item-",
    "explore-",
    "portrait-",
    "look-",
];
const PORTRAIT_MEDIA_PREFIXES: [&str; 6] =
    ["head-", "portrait-", "ref-", "cast-", "clue-", "inset-"];
static WEBP_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Optional query parameters on media fetches: bounded downscale width (`256`, `512`, or `1024`)
/// and `fmt=raw` to bypass WebP negotiation.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct MediaQuery {
    #[serde(default)]
    pub(crate) w: Option<String>,
    #[serde(default)]
    pub(crate) fmt: Option<String>,
}

/// Closed allowlist of responsive downscale widths so arbitrary query values cannot bomb the cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AllowedWidth {
    W256,
    W512,
    W1024,
}

impl AllowedWidth {
    fn parse(raw: Option<&str>) -> Option<Self> {
        match raw.map(str::trim) {
            Some("256") => Some(Self::W256),
            Some("512") => Some(Self::W512),
            Some("1024") => Some(Self::W1024),
            _ => None,
        }
    }

    const fn pixels(self) -> u32 {
        match self {
            Self::W256 => 256,
            Self::W512 => 512,
            Self::W1024 => 1024,
        }
    }

    const fn key(self) -> &'static str {
        match self {
            Self::W256 => "256",
            Self::W512 => "512",
            Self::W1024 => "1024",
        }
    }
}

fn is_transcodable_image(name: &str) -> bool {
    matches!(
        name.rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg")
    )
}

fn wants_raw_format(query: &MediaQuery) -> bool {
    query
        .fmt
        .as_deref()
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("raw"))
}

fn cache_control_for(name: &str) -> &'static str {
    if IMMUTABLE_MEDIA_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
    {
        IMMUTABLE_MEDIA_CACHE_CONTROL
    } else {
        MUTABLE_MEDIA_CACHE_CONTROL
    }
}

fn webp_quality_for(name: &str, width: Option<AllowedWidth>) -> f32 {
    if width.is_some()
        || PORTRAIT_MEDIA_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
    {
        WEBP_THUMBNAIL_QUALITY
    } else {
        WEBP_SCENE_QUALITY
    }
}

fn accepts_webp(headers: &HeaderMap) -> bool {
    for raw in headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|value| value.to_str().ok())
    {
        for entry in raw.split(',') {
            let mut parts = entry.split(';');
            let Some(media_type) = parts.next().map(str::trim) else {
                continue;
            };
            if !media_type.eq_ignore_ascii_case("image/webp") {
                continue;
            }
            let mut rejected = false;
            for param in parts {
                let Some((key, value)) = param.split_once('=') else {
                    continue;
                };
                if key.trim().eq_ignore_ascii_case("q") {
                    let trimmed = value.trim();
                    if let Ok(q) = trimmed.parse::<f32>()
                        && q <= 0.0
                    {
                        rejected = true;
                    }
                }
            }
            if !rejected {
                return true;
            }
        }
    }
    false
}

fn etag_matches(if_none_match: &str, current_tag: &str) -> bool {
    let trimmed = if_none_match.trim();
    if trimmed == "*" {
        return true;
    }
    let current_bare = current_tag.strip_prefix("W/").unwrap_or(current_tag);
    trimmed.split(',').any(|candidate| {
        let candidate = candidate.trim();
        let candidate_bare = candidate.strip_prefix("W/").unwrap_or(candidate);
        candidate == current_tag || candidate_bare == current_bare
    })
}

/// Where the library is on disk.
pub fn media_directory(files: &PlaygroundFiles) -> PathBuf {
    files.assets().join(MEDIA_DIRECTORY)
}

/// The files in the library, sorted by name. A missing directory is an empty library.
pub fn media_entries(directory: &Path) -> Result<Vec<MediaEntry>, FileError> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Some(kind) = media_kind(&name) else {
            continue;
        };
        let metadata = entry.metadata()?;
        if metadata.is_file() {
            found.push(MediaEntry {
                name,
                kind,
                bytes: metadata.len(),
            });
        }
    }
    found.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(found)
}

fn available(entries: &[MediaEntry], kind: MediaKind) -> String {
    let names: Vec<&str> = entries
        .iter()
        .filter(|entry| entry.kind == kind)
        .map(|entry| entry.name.as_str())
        .collect();
    if names.is_empty() {
        "none (add one with: media add FILE)".to_owned()
    } else {
        names.join(", ")
    }
}

fn noun(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => "picture",
        MediaKind::Audio => "sound",
        MediaKind::Video => "video",
    }
}

fn check_media(name: &str, wanted: MediaKind, entries: &[MediaEntry]) -> Option<String> {
    let wanted_noun = noun(wanted);
    match entries.iter().find(|entry| entry.name == name) {
        None => Some(format!(
            "there is no {wanted_noun} '{name}'; the {wanted_noun}s are: {}",
            available(entries, wanted)
        )),
        Some(entry) if entry.kind != wanted => Some(format!(
            "'{name}' is a {}, not a {wanted_noun}",
            noun(entry.kind)
        )),
        Some(_) => None,
    }
}

/// Why a scene change cannot be made with the media in the library, or `None` when it can: a
/// picture slot needs a picture and music or a sound needs a sound, both present.
pub fn media_problem(change: &SceneChange, entries: &[MediaEntry]) -> Option<String> {
    match change {
        SceneChange::Image { media, .. } => check_media(media, MediaKind::Image, entries),
        SceneChange::Music { media, .. } | SceneChange::Sound { media, .. } => {
            check_media(media, MediaKind::Audio, entries)
        }
        SceneChange::Clues { notes } => notes
            .iter()
            .filter_map(|note| note.picture.as_deref())
            .find_map(|media| check_media(media, MediaKind::Image, entries)),
        SceneChange::SeatSet { portrait, .. } => portrait
            .set_value()
            .and_then(|media| check_media(media, MediaKind::Image, entries)),
        SceneChange::Screen { edit } => edit
            .media_names()
            .into_iter()
            .find_map(|name| check_media(name, MediaKind::Image, entries)),
        SceneChange::Home { edit } => edit
            .media_names()
            .into_iter()
            .find_map(|name| check_media(name, MediaKind::Image, entries)),
        _ => None,
    }
}

/// A value that changes when the file does, so a page can ask whether it has the current one. A
/// file whose modification time cannot be read has no such value, and the answer says so: a
/// made-up value would let a replaced file of the same size answer 304 with stale bytes.
pub(crate) fn entity_tag(metadata: &std::fs::Metadata) -> Result<String, FileError> {
    let modified = metadata
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| FileError::ModifiedBeforeEpoch)?
        .as_nanos();
    Ok(format!("\"{:x}-{:x}\"", metadata.len(), modified))
}

fn entity_tag_with_suffix(
    metadata: &std::fs::Metadata,
    suffix: Option<&str>,
) -> Result<String, FileError> {
    let base = entity_tag(metadata)?;
    match suffix {
        Some(suffix) => Ok(format!("{}-{suffix}\"", base.trim_end_matches('"'))),
        None => Ok(base),
    }
}

fn mtime_hash(metadata: &std::fs::Metadata) -> Result<String, FileError> {
    let modified = metadata
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| FileError::ModifiedBeforeEpoch)?
        .as_nanos();
    let mut hasher = Sha256::new();
    hasher.update(metadata.len().to_le_bytes());
    hasher.update(modified.to_le_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

fn webp_cache_file_name(name: &str, width: Option<AllowedWidth>, hash: &str) -> String {
    let width_label = width.map_or("orig", AllowedWidth::key);
    if name.len() <= 180 {
        format!("{name}-{width_label}-{hash}.webp")
    } else {
        let digest = Sha256::digest(name.as_bytes());
        let mut name_hex = String::with_capacity(16);
        for byte in &digest[..8] {
            let _ = write!(&mut name_hex, "{byte:02x}");
        }
        format!("{name_hex}-{width_label}-{hash}.webp")
    }
}

/// The request headers that decide how a media file is answered.
#[derive(Debug, Default)]
struct Conditions {
    if_none_match: Option<String>,
    range: Option<String>,
    if_range: Option<String>,
    accepts_webp: bool,
}

impl Conditions {
    fn from_headers(headers: &HeaderMap) -> Self {
        let text = |name| {
            headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        Self {
            if_none_match: text(header::IF_NONE_MATCH),
            range: text(header::RANGE),
            if_range: text(header::IF_RANGE),
            accepts_webp: accepts_webp(headers),
        }
    }
}

/// The body of an answer: the bytes of a span of the open file, or only their count when the
/// request was a `HEAD`.
enum Payload {
    Withheld { length: u64 },
    Stream { file: File, length: u64 },
}

impl Payload {
    /// The `length` bytes of `file` from `start`, or just `length` for a `HEAD`. Nothing is read.
    fn of(mut file: File, start: u64, length: u64, head: bool) -> Result<Self, FileError> {
        if head {
            return Ok(Self::Withheld { length });
        }
        file.seek(SeekFrom::Start(start))?;
        Ok(Self::Stream { file, length })
    }

    fn into_response(self, status: StatusCode) -> Response {
        let (mut response, length) = match self {
            Self::Withheld { length } => (status.into_response(), length),
            Self::Stream { file, length } => {
                let mut response = Response::new(Body::from_stream(read_in_chunks(file, length)));
                *response.status_mut() = status;
                (response, length)
            }
        };
        response
            .headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from(length));
        response
    }
}

/// Reads up to one chunk from the file's current position. A file that ends before the length it
/// was measured at (it was cut short in place) is an error, so the answer is cut, never padded.
fn read_chunk(mut file: File, remaining: u64) -> std::io::Result<(File, Vec<u8>)> {
    let mut chunk = Vec::new();
    (&mut file)
        .take(remaining.min(SERVE_CHUNK_BYTES))
        .read_to_end(&mut chunk)?;
    if chunk.is_empty() {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    Ok((file, chunk))
}

/// The next `length` bytes of the file as a stream of chunks, each read on a blocking thread. The
/// stream owns the file; dropping the answer (the page went away) stops the reading.
pub(crate) fn read_in_chunks(
    file: File,
    length: u64,
) -> impl Stream<Item = std::io::Result<Bytes>> + Send + 'static {
    futures_util::stream::unfold(Some((file, length)), |state| async move {
        let (file, remaining) = state?;
        if remaining == 0 {
            return None;
        }
        match tokio::task::spawn_blocking(move || read_chunk(file, remaining)).await {
            Ok(Ok((file, chunk))) => {
                let read = u64::try_from(chunk.len()).unwrap_or(u64::MAX);
                let left = remaining.saturating_sub(read);
                Some((Ok(Bytes::from(chunk)), Some((file, left))))
            }
            Ok(Err(error)) => Some((Err(error), None)),
            Err(error) => Some((Err(std::io::Error::other(error.to_string())), None)),
        }
    })
}

enum Served {
    NotModified(String),
    File {
        payload: Payload,
        tag: String,
    },
    Part {
        payload: Payload,
        tag: String,
        span: ByteSpan,
        file_bytes: u64,
    },
    Unsatisfiable {
        tag: String,
        file_bytes: u64,
    },
}

/// The range to answer: the `Range` header, unless `If-Range` names a version that is not the
/// current one, in which case the page must have the whole file again.
fn requested_range(conditions: &Conditions, tag: &str, file_bytes: u64) -> RangeRequest {
    let Some(range) = conditions.range.as_deref() else {
        return RangeRequest::Whole;
    };
    if conditions
        .if_range
        .as_deref()
        .is_some_and(|version| version != tag)
    {
        return RangeRequest::Whole;
    }
    parse_range(range, file_bytes)
}

/// Answers a request from one open file: the length and the entity tag come from this handle's
/// metadata and the bytes from this handle, so a file replaced meanwhile cannot mix two versions.
/// A `HEAD` reads no bytes.
fn serve_file(
    file: File,
    conditions: &Conditions,
    head: bool,
    limits: &MediaLimits,
) -> Result<Served, FileError> {
    serve_file_with_suffix(file, conditions, head, limits, None)
}

fn serve_file_with_suffix(
    file: File,
    conditions: &Conditions,
    head: bool,
    limits: &MediaLimits,
    tag_suffix: Option<&str>,
) -> Result<Served, FileError> {
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(FileError::NotFound);
    }
    let file_bytes = metadata.len();
    if file_bytes > limits.maximum_file_bytes {
        return Err(FileError::TooLarge {
            maximum_bytes: limits.maximum_file_bytes,
        });
    }
    let tag = entity_tag_with_suffix(&metadata, tag_suffix)?;
    if conditions
        .if_none_match
        .as_deref()
        .is_some_and(|candidate| etag_matches(candidate, &tag))
    {
        return Ok(Served::NotModified(tag));
    }
    match requested_range(conditions, &tag, file_bytes) {
        RangeRequest::Whole => Ok(Served::File {
            payload: Payload::of(file, 0, file_bytes, head)?,
            tag,
        }),
        RangeRequest::Partial(span) => Ok(Served::Part {
            payload: Payload::of(file, span.start, span.length(), head)?,
            tag,
            span,
            file_bytes,
        }),
        RangeRequest::Unsatisfiable => Ok(Served::Unsatisfiable { tag, file_bytes }),
    }
}

struct OpenedMedia {
    served: Served,
    content_type: &'static str,
    cache_control: &'static str,
    vary_accept: bool,
}

fn read_source_bytes(file: &mut File, limit_bytes: u64) -> Result<Vec<u8>, FileError> {
    file.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    file.take(limit_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if (bytes.len() as u64) > limit_bytes {
        return Err(FileError::TooLarge {
            maximum_bytes: limit_bytes,
        });
    }
    Ok(bytes)
}

fn open_or_build_webp_cache(
    directory: &Path,
    name: &str,
    source_file: &mut File,
    source_metadata: &std::fs::Metadata,
    width: Option<AllowedWidth>,
) -> Option<File> {
    let hash = mtime_hash(source_metadata).ok()?;
    let cache_dir = directory.join(WEBP_CACHE_DIRECTORY);
    let cache_path = cache_dir.join(webp_cache_file_name(name, width, &hash));
    if let Ok(cached) = File::open(&cache_path) {
        return Some(cached);
    }
    let source_bytes =
        read_source_bytes(source_file, MediaLimits::DEFAULT.maximum_file_bytes).ok()?;
    let quality = webp_quality_for(name, width);
    let encoded = df_imagery::transcode_image_to_webp(
        &source_bytes,
        width.map(AllowedWidth::pixels),
        quality,
    )
    .ok()?;
    if std::fs::create_dir_all(&cache_dir).is_err() {
        return None;
    }
    let counter = WEBP_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp_path = cache_dir.join(format!(".tmp-{}-{counter}.webp", std::process::id()));
    let write_ok = File::create(&temp_path).and_then(|mut out| {
        out.write_all(&encoded)?;
        out.flush()
    });
    if write_ok.is_err() {
        let _ = std::fs::remove_file(&temp_path);
        return None;
    }
    if std::fs::rename(&temp_path, &cache_path).is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    File::open(&cache_path).ok()
}

fn open_media(
    directory: &Path,
    name: &str,
    query: &MediaQuery,
    conditions: &Conditions,
    head: bool,
) -> Result<OpenedMedia, FileError> {
    if media_kind(name).is_none() {
        return Err(FileError::InvalidName);
    }
    let mut file = File::open(directory.join(name))?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(FileError::NotFound);
    }
    if metadata.len() > MediaLimits::DEFAULT.maximum_file_bytes {
        return Err(FileError::TooLarge {
            maximum_bytes: MediaLimits::DEFAULT.maximum_file_bytes,
        });
    }
    let cache_control = cache_control_for(name);
    let transcodable = is_transcodable_image(name) && !wants_raw_format(query);
    if transcodable && conditions.accepts_webp {
        let width = AllowedWidth::parse(query.w.as_deref());
        if let Some(cached) = open_or_build_webp_cache(directory, name, &mut file, &metadata, width)
        {
            let suffix = match width {
                Some(width) => format!("webp-{}", width.key()),
                None => "webp-orig".to_owned(),
            };
            let served = serve_file_with_suffix(
                cached,
                conditions,
                head,
                &MediaLimits::DEFAULT,
                Some(&suffix),
            )?;
            return Ok(OpenedMedia {
                served,
                content_type: "image/webp",
                cache_control,
                vary_accept: true,
            });
        }
    }
    let served = serve_file(file, conditions, head, &MediaLimits::DEFAULT)?;
    Ok(OpenedMedia {
        served,
        content_type: content_type(name),
        cache_control,
        vary_accept: transcodable,
    })
}

fn media_headers(
    response: &mut Response,
    content: &'static str,
    cache_control: &'static str,
    vary_accept: bool,
    tag: &str,
) {
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if vary_accept {
        headers.insert(header::VARY, HeaderValue::from_static("Accept"));
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(value) = HeaderValue::from_str(tag) {
        headers.insert(header::ETAG, value);
    }
}

fn set_content_range(response: &mut Response, text: &str) {
    if let Ok(value) = HeaderValue::from_str(text) {
        response.headers_mut().insert(header::CONTENT_RANGE, value);
    }
}

fn served_response(opened: OpenedMedia) -> Response {
    let OpenedMedia {
        served,
        content_type,
        cache_control,
        vary_accept,
    } = opened;
    let (mut response, tag) = match served {
        Served::NotModified(tag) => (StatusCode::NOT_MODIFIED.into_response(), tag),
        Served::File { payload, tag } => (payload.into_response(StatusCode::OK), tag),
        Served::Part {
            payload,
            tag,
            span,
            file_bytes,
        } => {
            let mut response = payload.into_response(StatusCode::PARTIAL_CONTENT);
            set_content_range(
                &mut response,
                &format!("bytes {}-{}/{file_bytes}", span.start, span.end_inclusive),
            );
            (response, tag)
        }
        Served::Unsatisfiable { tag, file_bytes } => {
            let mut response = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            set_content_range(&mut response, &format!("bytes */{file_bytes}"));
            (response, tag)
        }
    };
    media_headers(
        &mut response,
        content_type,
        cache_control,
        vary_accept,
        &tag,
    );
    response
}

/// `name` when it is a media name the library could hold, otherwise `-`: a name a caller chose
/// is written only once it is known to be plain.
fn checked_media_name(name: &str) -> String {
    if media_kind(name).is_some() {
        name.to_owned()
    } else {
        "-".to_owned()
    }
}

/// Records a media file a page asked for and did not get: `media_missing` for a 404, and
/// `media_unreadable` with the reason for a file that is there and could not be read.
fn record_media_refusal(state: &AppState, name: &str, error: FileError) {
    let status = error.status();
    if status == StatusCode::NOT_FOUND {
        state.record_line(playground_line(
            "media_missing",
            &[("name", checked_media_name(name))],
        ));
    } else if status.is_server_error() {
        state.record_line(playground_line(
            "media_unreadable",
            &[
                ("name", checked_media_name(name)),
                ("reason", error.key().to_owned()),
            ],
        ));
    }
}

pub(crate) async fn media_file(
    State(state): State<Arc<AppState>>,
    UrlPath(name): UrlPath<String>,
    Query(query): Query<MediaQuery>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let directory = media_directory(state.playground().files());
    let conditions = Conditions::from_headers(&headers);
    let head = method == Method::HEAD;
    let served = {
        let name = name.clone();
        run_blocking(
            move || open_media(&directory, &name, &query, &conditions, head),
            FileError::Stopped,
        )
        .await
    };
    match served {
        Ok(opened) => served_response(opened),
        Err(error) => {
            record_media_refusal(&state, &name, error);
            refuse_file(error)
        }
    }
}

#[cfg(feature = "dev-surfaces")]
async fn media_list(State(state): State<Arc<AppState>>) -> Response {
    let directory = media_directory(state.playground().files());
    match run_blocking(move || media_entries(&directory), FileError::Stopped).await {
        Ok(entries) => Json(entries).into_response(),
        Err(error) => {
            state.record_line(playground_line(
                "media_unreadable",
                &[("name", "-".to_owned()), ("reason", error.key().to_owned())],
            ));
            refuse_file(error)
        }
    }
}

/// The length the request declares for its body, if it declares one.
#[cfg(feature = "dev-surfaces")]
fn declared_length(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(header::CONTENT_LENGTH)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

#[cfg(feature = "dev-surfaces")]
fn record_malformed(state: &AppState) {
    state.record_line(playground_line(
        "reject",
        &[("cause", RejectionCause::MalformedRequest.key().to_owned())],
    ));
}

/// Which media command was refused, in the `media_refused` line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(feature = "dev-surfaces")]
enum MediaVerb {
    Add,
    Remove,
}

#[cfg(feature = "dev-surfaces")]
impl MediaVerb {
    fn key(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Remove => "remove",
        }
    }
}

/// Records `PLAYGROUND media_refused verb= name= cause= received_bytes=` for a refused add or
/// remove. `name` is `-` unless it is a plain media name.
#[cfg(feature = "dev-surfaces")]
fn record_media_refused(
    state: &AppState,
    verb: MediaVerb,
    name: Option<&str>,
    cause: &'static str,
    received_bytes: u64,
) {
    state.record_line(playground_line(
        "media_refused",
        &[
            ("verb", verb.key().to_owned()),
            (
                "name",
                name.map_or_else(|| "-".to_owned(), checked_media_name),
            ),
            ("cause", cause.to_owned()),
            ("received_bytes", received_bytes.to_string()),
        ],
    ));
}

/// Records a refused add and gives its refusal. The name of a refused add is not known to be plain
/// until the file is published, so it is never written.
#[cfg(feature = "dev-surfaces")]
fn refuse_add(state: &AppState, error: AddError, received_bytes: u64) -> PlaygroundChangeError {
    if matches!(error, AddError::Ingest(IngestError::InvalidRequest(_))) {
        record_malformed(state);
    }
    record_media_refused(state, MediaVerb::Add, None, error.key(), received_bytes);
    error.into()
}

/// Reads the request body as it arrives and hands it to the thread that stages the file. After
/// the thread gives up (a refusal) the rest of the body is read and dropped, up to the limit, so
/// the page gets its answer rather than a closed connection.
#[cfg(feature = "dev-surfaces")]
async fn add_media(State(state): State<Arc<AppState>>, headers: HeaderMap, body: Body) -> Response {
    let started = tokio::time::Instant::now();
    let limits = MediaLimits::DEFAULT;
    if declared_length(&headers).is_some_and(|length| length > limits.maximum_upload_body_bytes()) {
        let error = AddError::Ingest(IngestError::TooLarge {
            maximum_bytes: limits.maximum_file_bytes,
        });
        return answer_change(&state, Err(refuse_add(&state, error, 0)));
    }
    let directory = media_directory(state.playground().files());
    let (sender, worker) = start_staging(directory, limits);
    let mut pieces = body.into_data_stream();
    let mut received = 0_u64;
    let mut worker_listening = true;
    while let Some(Ok(piece)) = pieces.next().await {
        received = received.saturating_add(u64::try_from(piece.len()).unwrap_or(u64::MAX));
        if received > limits.maximum_upload_body_bytes() {
            break;
        }
        if worker_listening && sender.send(piece).await.is_err() {
            worker_listening = false;
        }
    }
    drop(sender);
    let result = match finish_staging(worker).await {
        Ok(added) => {
            // A published file has a media name, so it has a kind; `-` only keeps this total.
            let kind = media_kind(&added.name).map_or("-", MediaKind::key);
            let duration_ms = saturating_millis(started.elapsed());
            state.record_line(playground_line(
                "media_add",
                &[
                    ("name", added.name),
                    ("bytes", added.file_bytes.to_string()),
                    ("kind", kind.to_owned()),
                    ("received_bytes", received.to_string()),
                    ("duration_ms", duration_ms.to_string()),
                ],
            ));
            Ok(())
        }
        Err(error) => Err(refuse_add(&state, error, received)),
    };
    answer_change(&state, result)
}

/// Starts the thread that stages one add into `directory`; the add request is sent to it in
/// pieces through the returned sender, and dropping the sender ends the request.
fn start_staging(
    directory: PathBuf,
    limits: MediaLimits,
) -> (Sender<Bytes>, JoinHandle<Result<Added, AddError>>) {
    let (sender, receiver) = tokio::sync::mpsc::channel::<Bytes>(UPLOAD_QUEUE_PIECES);
    let worker = tokio::task::spawn_blocking(move || ingest_upload(receiver, &directory, &limits));
    (sender, worker)
}

/// The staging thread's answer; a thread that stopped without one is `FileError::Stopped`.
async fn finish_staging(worker: JoinHandle<Result<Added, AddError>>) -> Result<Added, AddError> {
    worker
        .await
        .unwrap_or(Err(AddError::File(FileError::Stopped)))
}

/// Stores `bytes` as `file_name` in the library at `directory` through the same staged path and
/// add envelope as `media add`, encoded and sent in pieces, so the picture is never held twice.
pub(crate) async fn store_bytes(
    directory: PathBuf,
    file_name: &str,
    bytes: &[u8],
) -> Result<Added, AddError> {
    // A name always writes as a JSON string; the mapping only keeps the path panic-free.
    let (prefix, suffix) = MediaAdd::streamed_ends(file_name)
        .map_err(|_| AddError::File(FileError::Io(std::io::ErrorKind::InvalidData)))?;
    let (sender, worker) = start_staging(directory, MediaLimits::DEFAULT);
    // A send fails once the staging thread has given up (a refusal); its answer says why, so the
    // sending simply stops.
    let mut open = sender.send(Bytes::from(prefix)).await.is_ok();
    for piece in bytes.chunks(UPLOAD_PIECE_BYTES) {
        if !open {
            break;
        }
        let encoded = base64::engine::general_purpose::STANDARD.encode(piece);
        open = sender.send(Bytes::from(encoded)).await.is_ok();
    }
    if open {
        // The result of the last send is read through the worker's answer below.
        let _ = sender.send(Bytes::from_static(suffix.as_bytes())).await;
    }
    drop(sender);
    finish_staging(worker).await
}

#[cfg(feature = "dev-surfaces")]
async fn remove_media(State(state): State<Arc<AppState>>, body: Bytes) -> Response {
    let result = remove_media_body(&state, &body).await;
    answer_change(&state, result)
}

/// Removes the media file a body names.
#[cfg(feature = "dev-surfaces")]
async fn remove_media_body(state: &AppState, body: &[u8]) -> Result<(), PlaygroundChangeError> {
    let received = u64::try_from(body.len()).unwrap_or(u64::MAX);
    let refuse = |name: Option<&str>, cause: &'static str| {
        record_media_refused(state, MediaVerb::Remove, name, cause, received);
    };
    let request: MediaRemove = parse_body(body).map_err(|error| {
        refuse(None, "invalid_body");
        reject_change_body(state, error)
    })?;
    if media_kind(&request.name).is_none() {
        refuse(None, "invalid_media_name");
        return Err(PlaygroundChangeError::InvalidChange {
            detail: format!("'{}' is not a media name", request.name),
        });
    }
    let media_path = media_directory(state.playground().files()).join(&request.name);
    let removed = run_blocking(
        move || std::fs::remove_file(media_path).map_err(FileError::from),
        FileError::Stopped,
    )
    .await;
    match removed {
        Ok(()) => {
            state.record_line(playground_line("media_remove", &[("name", request.name)]));
            Ok(())
        }
        Err(FileError::NotFound) => {
            refuse(Some(&request.name), FileError::NotFound.key());
            Err(PlaygroundChangeError::InvalidChange {
                detail: format!("there is no media '{}'", request.name),
            })
        }
        Err(error) => {
            refuse(Some(&request.name), error.key());
            Err(error.into())
        }
    }
}

/// The media routes: list and fetch (GET and HEAD), add and remove (POST). The add route reads
/// its own body, up to `MAXIMUM_UPLOAD_BODY_BYTES`; the router-wide `MAXIMUM_REQUEST_BYTES` limit
/// does not cover it. Only a development host has them.
#[cfg(feature = "dev-surfaces")]
pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route(path::PLAYGROUND_MEDIA_LIST, get(media_list))
        .route(path::PLAYGROUND_MEDIA_FILE, get(media_file))
        .route(path::DEV_MEDIA_ADD, post(add_media))
        .route(path::DEV_MEDIA_REMOVE, post(remove_media))
        .with_state(state)
}

#[cfg(all(test, feature = "dev-surfaces"))]
mod media_library_tests;
