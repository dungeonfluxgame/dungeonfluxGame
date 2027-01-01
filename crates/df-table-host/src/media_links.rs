//! Signed links to media for phones on the player listener (owner, 2026-11-16).
//!
//! A phone sees only the media the host's answers to it name in their picture fields: its own
//! hero's pack, the plates and close-ups shown to the table, the pictures and sounds of its pages
//! and its frame. Every JSON answer of a phone's own routes (`/play/..` and its frame) carries, in
//! the `path::MEDIA_LINKS_HEADER` header, a short-lived signed link for each library file a
//! picture field of the answer names (`MEDIA_FIELDS`: what the host put there, never a player's
//! words: a note or a name that spells a file name gets no link), and the player listener serves a
//! media file only with a link that is signed for it and not expired (`path::MEDIA_LINK_PARAM`).
//! A fixture and the other files of the page are signed for nothing. A link is
//! `<expiry, unix seconds>.<HMAC-SHA256 of the name and expiry, hex>` under a secret the host
//! draws at start, so links die with the host. The loopback dev listener serves media unsigned.
//!
//! Lines: `HOST media_refused reason=unsigned|bad_signature|expired file=<name>`.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{Path as UrlPath, Query, Request, State};
use axum::http::header::{CONTENT_TYPE, HeaderValue};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Visitor};
#[cfg(test)]
use serde_json::Value;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use df_playground::media::{is_plain_file_name, media_kind};
use df_playground::path::{MEDIA_LINKS_HEADER, PLAY};
use df_playground::seat::wire::hex_digits;
use df_table::ports::Clock;

use crate::limits::{MAXIMUM_RESPONSE_BYTES, MEDIA_LINK_LIFETIME};
use crate::media_library::media_directory;
use crate::observe::WallClock;
use crate::state::AppState;
use crate::wire::route;

/// The entity tag of a collected JSON answer's bytes.
pub(crate) fn json_etag(bytes: &[u8]) -> String {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    format!("\"{:x}-{:016x}\"", bytes.len(), hasher.finish())
}

/// Response extension attached by [`sign_answers`] so
/// [`crate::player::traffic::conditional_answers`] reuses the already-collected body bytes and
/// ETag without a second `to_bytes` copy or hash.
#[derive(Clone)]
pub(crate) struct CollectedJsonBody {
    pub(crate) bytes: Bytes,
    pub(crate) etag: String,
}

/// Domain tag for deriving a non-secret cache key fingerprint from a `MediaLinks` secret.
const CACHE_ID_TAG: &str = "df-table media link cache id";
const MAX_MEDIA_NAME_CACHE_ENTRIES: usize = 256;
const MAX_SIGNED_LINK_CACHE_ENTRIES: usize = 512;
const MAX_MEDIA_DIR_CACHE_ENTRIES: usize = 32;
const MEDIA_DIR_FAST_TTL: Duration = Duration::from_millis(250);

struct CachedMediaDir {
    mtime: Option<SystemTime>,
    refreshed_at: Instant,
    files: Arc<HashSet<String>>,
}

type MediaNameCache = HashMap<[u8; 32], Arc<[String]>>;
type SignedLinkCache = HashMap<([u8; 16], String), (u64, String)>;

static MEDIA_NAME_CACHE: OnceLock<Mutex<MediaNameCache>> = OnceLock::new();
static SIGNED_LINK_CACHE: OnceLock<Mutex<SignedLinkCache>> = OnceLock::new();
static MEDIA_DIR_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedMediaDir>>> = OnceLock::new();

/// The fields of an answer that hold a media library file the host chose: a picture, clue
/// pictures, a plate, a portrait, a reference sheet, a pack item's picture, expression frames, a
/// campaign card art plate, a sound or an image's media. Any other string, a player's own words
/// among them, is never signed.
const MEDIA_FIELDS: [&str; 8] = [
    "picture", "pictures", "plate", "portrait", "sheet", "media", "art", "frames",
];

/// The domain tag of a media link's signature.
const LINK_TAG: &str = "df-table media link";

/// The host's signer of media links: a secret drawn at start and zeroized on drop. Without one
/// (the system gave no randomness) no link is signed and the player listener serves no media.
pub(crate) struct MediaLinks {
    secret: Option<Zeroizing<[u8; 32]>>,
}

impl fmt::Debug for MediaLinks {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MediaLinks")
            .field("key", &"[REDACTED]")
            .field("configured", &self.secret.is_some())
            .finish()
    }
}

/// Unix seconds now, from the host's wall clock (read at the edge).
fn now_seconds() -> u64 {
    WallClock.now_ms() / 1_000
}

impl MediaLinks {
    pub(crate) fn new() -> Self {
        Self {
            secret: df_campaign::secrets::random_bytes::<32>()
                .ok()
                .map(Zeroizing::new),
        }
    }

    fn signature(&self, name: &str, expires: u64) -> Option<String> {
        let secret = self.secret.as_deref()?;
        let signed = format!("{name}\n{expires}");
        Some(hex_digits(&df_campaign::secrets::keyed_digest(
            secret,
            LINK_TAG,
            signed.as_bytes(),
        )))
    }

    /// A link to `name` that holds for `MEDIA_LINK_LIFETIME` from `now` (unix seconds).
    pub(crate) fn link(&self, name: &str, now: u64) -> Option<String> {
        let expires = now.saturating_add(MEDIA_LINK_LIFETIME.as_secs());
        Some(format!("{expires}.{}", self.signature(name, expires)?))
    }

    /// Cached link signing for repeated hot-path responses: reuses a previously signed link while
    /// at least half of `MEDIA_LINK_LIFETIME` remains so polls avoid redundant HMAC-SHA256 work.
    fn cached_link(&self, name: &str, now: u64) -> Option<String> {
        let secret = self.secret.as_deref()?;
        let digest = df_campaign::secrets::keyed_digest(secret, CACHE_ID_TAG, b"");
        let mut fingerprint = [0_u8; 16];
        fingerprint.copy_from_slice(&digest[..16]);
        let min_expires = now.saturating_add(MEDIA_LINK_LIFETIME.as_secs() / 2);
        let cache = SIGNED_LINK_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        let key = (fingerprint, name.to_owned());
        {
            let guard = cache.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((expires, link)) = guard.get(&key)
                && *expires >= min_expires
            {
                return Some(link.clone());
            }
        }
        let expires = now.saturating_add(MEDIA_LINK_LIFETIME.as_secs());
        let link = self.link(name, now)?;
        let mut guard = cache.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.len() >= MAX_SIGNED_LINK_CACHE_ENTRIES && !guard.contains_key(&key) {
            guard.retain(|_, (exp, _)| *exp >= min_expires);
            if guard.len() >= MAX_SIGNED_LINK_CACHE_ENTRIES {
                guard.clear();
            }
        }
        guard.insert(key, (expires, link.clone()));
        Some(link)
    }

    /// Whether `link` is signed for `name` and not expired at `now`; why not when it is not.
    pub(crate) fn check(&self, name: &str, link: &str, now: u64) -> Result<(), &'static str> {
        let (expires, given) = link.split_once('.').ok_or("bad_signature")?;
        let expires: u64 = expires.parse().map_err(|_| "bad_signature")?;
        let wanted = self.signature(name, expires).ok_or("bad_signature")?;
        // Compared whole, byte by byte, so the time taken says nothing of where they differ.
        let differ = wanted.len() != given.len()
            || wanted
                .bytes()
                .zip(given.bytes())
                .fold(0u8, |seen, (left, right)| seen | (left ^ right))
                != 0;
        if differ {
            return Err("bad_signature");
        }
        if expires < now {
            return Err("expired");
        }
        Ok(())
    }
}

/// Every media file of the library kind (a picture, a sound, a video) that a picture field of
/// `value` (`MEDIA_FIELDS`, at any depth) names, each once. A string under any other field is
/// never read, however much it looks like a file name.
#[cfg(test)]
pub(crate) fn named_media(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| named_media(item, found)),
        Value::Object(fields) => {
            for (key, field) in fields {
                if MEDIA_FIELDS.contains(&key.as_str()) {
                    field_media(field, found);
                } else {
                    named_media(field, found);
                }
            }
        }
        _ => {}
    }
}

/// The media file a picture field holds: its text, or, for a field holding a picture's details
/// (an image with its caption, a pack item), the picture fields inside it.
#[cfg(test)]
fn field_media(field: &Value, found: &mut Vec<String>) {
    match field {
        Value::String(text) => {
            if is_plain_file_name(text) && media_kind(text).is_some() && !found.contains(text) {
                found.push(text.clone());
            }
        }
        Value::Array(items) => items.iter().for_each(|item| field_media(item, found)),
        other => named_media(other, found),
    }
}

/// Whether the answer to `path` is a phone's own (`/play/..` or its frame) or the authenticated
/// TV display's frame (`/tv/frame`), optionally under `/s/<session_id>`, whose pictures it is
/// given links to. A fixture, the theme and the other files of the page are signed for nothing.
fn signs_answers_of(path: &str) -> bool {
    let path = df_playground::path::strip_session_prefix(path);
    path == route::PLAYGROUND_FRAME
        || path == df_playground::path::DISPLAY_FRAME
        || path
            .strip_prefix(PLAY)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Zero-DOM streaming JSON extractor equivalent to [`named_media`]: walks the JSON token stream
/// directly without building an intermediate `serde_json::Value` tree.
pub(crate) fn extract_media_names(bytes: &[u8]) -> Vec<String> {
    struct NestedMedia<'a>(&'a mut Vec<String>);
    struct FieldMedia<'a>(&'a mut Vec<String>);

    impl<'de> DeserializeSeed<'de> for NestedMedia<'_> {
        type Value = ();

        fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
        where
            D: serde::Deserializer<'de>,
        {
            deserializer.deserialize_any(self)
        }
    }

    impl<'de> Visitor<'de> for NestedMedia<'_> {
        type Value = ();

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("any JSON value")
        }

        fn visit_bool<E>(self, _v: bool) -> Result<(), E> {
            Ok(())
        }
        fn visit_i64<E>(self, _v: i64) -> Result<(), E> {
            Ok(())
        }
        fn visit_u64<E>(self, _v: u64) -> Result<(), E> {
            Ok(())
        }
        fn visit_f64<E>(self, _v: f64) -> Result<(), E> {
            Ok(())
        }
        fn visit_str<E>(self, _v: &str) -> Result<(), E> {
            Ok(())
        }
        fn visit_none<E>(self) -> Result<(), E> {
            Ok(())
        }
        fn visit_unit<E>(self) -> Result<(), E> {
            Ok(())
        }
        fn visit_seq<A>(self, mut seq: A) -> Result<(), A::Error>
        where
            A: SeqAccess<'de>,
        {
            while seq.next_element_seed(NestedMedia(self.0))?.is_some() {}
            Ok(())
        }
        fn visit_map<A>(self, mut map: A) -> Result<(), A::Error>
        where
            A: MapAccess<'de>,
        {
            while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                if MEDIA_FIELDS.contains(&key.as_ref()) {
                    map.next_value_seed(FieldMedia(self.0))?;
                } else {
                    map.next_value_seed(NestedMedia(self.0))?;
                }
            }
            Ok(())
        }
    }

    impl<'de> DeserializeSeed<'de> for FieldMedia<'_> {
        type Value = ();

        fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
        where
            D: serde::Deserializer<'de>,
        {
            deserializer.deserialize_any(self)
        }
    }

    impl<'de> Visitor<'de> for FieldMedia<'_> {
        type Value = ();

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("media field value")
        }

        fn visit_bool<E>(self, _v: bool) -> Result<(), E> {
            Ok(())
        }
        fn visit_i64<E>(self, _v: i64) -> Result<(), E> {
            Ok(())
        }
        fn visit_u64<E>(self, _v: u64) -> Result<(), E> {
            Ok(())
        }
        fn visit_f64<E>(self, _v: f64) -> Result<(), E> {
            Ok(())
        }
        fn visit_none<E>(self) -> Result<(), E> {
            Ok(())
        }
        fn visit_unit<E>(self) -> Result<(), E> {
            Ok(())
        }
        fn visit_str<E>(self, text: &str) -> Result<(), E> {
            if is_plain_file_name(text)
                && media_kind(text).is_some()
                && !self.0.iter().any(|existing| existing == text)
            {
                self.0.push(text.to_owned());
            }
            Ok(())
        }
        fn visit_seq<A>(self, mut seq: A) -> Result<(), A::Error>
        where
            A: SeqAccess<'de>,
        {
            while seq.next_element_seed(FieldMedia(self.0))?.is_some() {}
            Ok(())
        }
        fn visit_map<A>(self, map: A) -> Result<(), A::Error>
        where
            A: MapAccess<'de>,
        {
            NestedMedia(self.0).visit_map(map)
        }
    }

    let mut found = Vec::new();
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    if NestedMedia(&mut found)
        .deserialize(&mut deserializer)
        .is_ok()
        && deserializer.end().is_ok()
    {
        return found;
    }
    Vec::new()
}

fn cached_media_names(bytes: &[u8]) -> Arc<[String]> {
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    let cache = MEDIA_NAME_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    {
        let guard = cache.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(names) = guard.get(&digest) {
            return Arc::clone(names);
        }
    }
    let extracted: Arc<[String]> = extract_media_names(bytes).into();
    let mut guard = cache.lock().unwrap_or_else(PoisonError::into_inner);
    if guard.len() >= MAX_MEDIA_NAME_CACHE_ENTRIES && !guard.contains_key(&digest) {
        guard.clear();
    }
    guard.insert(digest, Arc::clone(&extracted));
    extracted
}

fn scan_media_files(directory: &Path) -> (Option<SystemTime>, HashSet<String>) {
    let mtime = std::fs::metadata(directory)
        .and_then(|meta| meta.modified())
        .ok();
    let mut files = HashSet::new();
    if let Ok(entries) = std::fs::read_dir(directory) {
        for entry in entries.flatten() {
            if let Ok(file_type) = entry.file_type()
                && file_type.is_file()
                && let Some(name) = entry.file_name().to_str()
            {
                files.insert(name.to_owned());
            }
        }
    }
    (mtime, files)
}

/// Returns the set of regular files in `directory` using a short-TTL / directory-mtime cache
/// refreshed on Tokio's blocking pool so Tokio workers never execute per-file `is_file()` stats.
async fn media_file_set(directory: PathBuf, needed: &[String]) -> Arc<HashSet<String>> {
    let cache = MEDIA_DIR_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let cached_mtime = {
        let guard = cache.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = guard.get(&directory) {
            if entry.refreshed_at.elapsed() < MEDIA_DIR_FAST_TTL
                && needed.iter().all(|name| entry.files.contains(name))
            {
                return Arc::clone(&entry.files);
            }
            Some((entry.mtime, Arc::clone(&entry.files)))
        } else {
            None
        }
    };
    let dir_for_io = directory.clone();
    let needed_names = needed.to_vec();
    let refreshed = crate::blocking::run_blocking(
        move || {
            let current_mtime = std::fs::metadata(&dir_for_io)
                .and_then(|meta| meta.modified())
                .ok();
            // Do not skip rescanning when a requested file is missing from the cached set: on
            // coarse-mtime filesystems a brand-new generated image (`ref-*.png`) can land within
            // the same directory mtime tick as the previous scan.
            if let Some((prev_mtime, files)) = cached_mtime
                && prev_mtime.is_some()
                && prev_mtime == current_mtime
                && needed_names.iter().all(|name| files.contains(name))
            {
                return Ok::<_, ()>((current_mtime, files));
            }
            let (mtime, files) = scan_media_files(&dir_for_io);
            Ok((mtime, Arc::new(files)))
        },
        (),
    )
    .await
    .unwrap_or_else(|()| (None, Arc::new(HashSet::new())));
    let (mtime, files) = refreshed;
    let mut guard = cache.lock().unwrap_or_else(PoisonError::into_inner);
    if guard.len() >= MAX_MEDIA_DIR_CACHE_ENTRIES && !guard.contains_key(&directory) {
        guard.clear();
    }
    guard.insert(
        directory,
        CachedMediaDir {
            mtime,
            refreshed_at: Instant::now(),
            files: Arc::clone(&files),
        },
    );
    files
}

/// Returns the bytes of the host's currently selected fixture when one is active, so an
/// authenticated shared TV frame can sign the static UI chrome artwork (e.g. `ui_home.json`'s
/// hall backdrop and campaign card art) without signing arbitrary fixture routes.
async fn active_fixture_bytes(state: &AppState) -> Option<Vec<u8>> {
    let fixture_name = state.playground().snapshot().controls.fixture?;
    if !is_plain_file_name(&fixture_name) {
        return None;
    }
    #[cfg(not(feature = "dev-surfaces"))]
    {
        state
            .playground()
            .files()
            .verified_fixture(&fixture_name)
            .map(|bytes| bytes.to_vec())
    }
    #[cfg(feature = "dev-surfaces")]
    {
        let path = state
            .playground()
            .files()
            .assets()
            .join("fixtures")
            .join(&fixture_name);
        crate::blocking::run_blocking(move || Ok::<_, ()>(std::fs::read(path).ok()), ())
            .await
            .ok()
            .flatten()
    }
}

/// Signs every library media file referenced by `bytes` (and, for authenticated shared TV frames,
/// the host's currently selected UI fixture) into a `name=link;...` header/field value.
pub(crate) async fn sign_json_media_links(
    state: &AppState,
    bytes: &[u8],
    include_active_fixture: bool,
) -> Option<String> {
    let mut names: Vec<String> = cached_media_names(bytes).to_vec();
    if include_active_fixture && let Some(fixture_bytes) = active_fixture_bytes(state).await {
        for name in cached_media_names(&fixture_bytes).iter() {
            if !names.iter().any(|existing| existing == name) {
                names.push(name.clone());
            }
        }
    }
    if names.is_empty() {
        return None;
    }
    let media = media_directory(state.playground().files());
    let existing = media_file_set(media, &names).await;
    let now = now_seconds();
    let links: Vec<String> = names
        .iter()
        .filter(|name| existing.contains(name.as_str()))
        .filter_map(|name| {
            let link = state.media_links().cached_link(name, now)?;
            Some(format!("{name}={link}"))
        })
        .collect();
    if links.is_empty() {
        None
    } else {
        Some(links.join(";"))
    }
}

/// Appends `"media_links":"<links>"` into a serialized JSON object payload for streaming gRPC
/// frames that do not carry per-frame HTTP headers.
pub(crate) fn inject_media_links_field(bytes: &mut Vec<u8>, links: &str) {
    let Some(close_pos) = bytes.iter().rposition(|byte| !byte.is_ascii_whitespace()) else {
        return;
    };
    if bytes[close_pos] != b'}' {
        return;
    }
    let Ok(encoded) = serde_json::to_string(links) else {
        return;
    };
    let is_empty_object = bytes[..close_pos]
        .iter()
        .rev()
        .find(|byte| !byte.is_ascii_whitespace())
        .is_some_and(|byte| *byte == b'{');
    bytes.truncate(close_pos);
    if !is_empty_object {
        bytes.push(b',');
    }
    bytes.extend_from_slice(b"\"media_links\":");
    bytes.extend_from_slice(encoded.as_bytes());
    bytes.push(b'}');
}

/// The player listener's middleware: a JSON answer of a phone's own routes or the shared TV frame
/// gets a signed link for each library file its picture fields name (`MEDIA_LINKS_HEADER`,
/// `name=link;..`). What the host put in those fields is what the client may see.
pub(crate) async fn sign_answers(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Response {
    let stripped = df_playground::path::strip_session_prefix(request.uri().path()).to_owned();
    let signs = signs_answers_of(&stripped);
    let include_active_fixture = stripped == df_playground::path::DISPLAY_FRAME;
    let response = next.run(request).await;
    if !signs {
        return response;
    }
    let json = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"));
    if !json {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = to_bytes(body, MAXIMUM_RESPONSE_BYTES).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if let Some(joined) = sign_json_media_links(&state, &bytes, include_active_fixture).await
        && let Ok(value) = HeaderValue::from_str(&joined)
    {
        parts.headers.insert(MEDIA_LINKS_HEADER, value);
    }
    let etag = json_etag(&bytes);
    parts.extensions.insert(CollectedJsonBody {
        bytes: bytes.clone(),
        etag,
    });
    Response::from_parts(parts, Body::from(bytes))
}

/// The signed link and optional delivery rendition parameters of a media request
/// (`path::MEDIA_LINK_PARAM`, plus closed `?w=` and `?fmt=raw`).
#[derive(Debug, Default, Deserialize)]
pub(crate) struct LinkQuery {
    #[serde(rename = "ml")]
    pub(crate) link: Option<String>,
    #[serde(default)]
    pub(crate) w: Option<String>,
    #[serde(default)]
    pub(crate) fmt: Option<String>,
}

/// `GET path::MEDIA_FILE` on the player listener: the file, only with a link signed for it.
pub(crate) async fn signed_media_file(
    State(state): State<Arc<AppState>>,
    UrlPath(name): UrlPath<String>,
    Query(query): Query<LinkQuery>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let checked = match &query.link {
        Some(link) => state.media_links().check(&name, link, now_seconds()),
        None => Err("unsigned"),
    };
    if let Err(reason) = checked {
        let file = if is_plain_file_name(&name) {
            name.as_str()
        } else {
            "-"
        };
        state.record_line(format!("HOST media_refused reason={reason} file={file}"));
        return StatusCode::NOT_FOUND.into_response();
    }
    crate::media_library::media_file(
        State(state),
        UrlPath(name),
        Query(crate::media_library::MediaQuery {
            w: query.w,
            fmt: query.fmt,
        }),
        method,
        headers,
    )
    .await
}

#[cfg(test)]
mod media_links_tests;
