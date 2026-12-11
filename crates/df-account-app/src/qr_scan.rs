//! Pure-Rust QR payload validation and scanner state for the `/app/join` room-code screen.
//!
//! Validates scanned QR payloads against the browser's current origin before any navigation or
//! automatic lookup. Cross-origin URLs, protocol-relative URLs, non-HTTP(S) schemes, and
//! unrelated same-origin paths are rejected to prevent open-redirect attacks.

use df_campaign_wire::room_code;

/// DOM id of the inline `<video>` element rendered while the camera QR scanner is active.
pub const QR_VIDEO_ID: &str = "df-qr-scanner-video";

const MIN_SESSION_ID_LEN: usize = 16;
const MAX_SESSION_ID_LEN: usize = 64;

/// What a scanned QR code resolved to, validated against the browser's current origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScannedQr {
    /// Same-origin DungeonFlux join destination as a safe relative path (plus query/fragment).
    Navigate(String),
    /// Normalized 6-character room code to populate and submit automatically.
    RoomCode(String),
}

/// Closed reason why QR scanning could not proceed or rejected a scanned code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QrScanProblem {
    /// The browser does not expose `BarcodeDetector` for QR decoding.
    NoDetector,
    /// Camera access was denied, unavailable, or unsupported in this browser context.
    NoCamera,
    /// The scanned QR payload points to another origin or uses an unsafe URL form.
    CrossOrigin,
    /// The scanned QR payload is not a DungeonFlux join link or room code.
    Unrecognized,
}

/// UI state of the inline camera QR scanner on `/app/join`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QrScanState {
    #[default]
    Closed,
    /// Inline live camera viewfinder is open and scanning.
    Scanning { problem: Option<QrScanProblem> },
    /// Browser/device lacks `BarcodeDetector` or camera access; shows fallback guidance.
    Unavailable(QrScanProblem),
}

/// Outcome reported from the browser camera scanner back to the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QrScanOutcome {
    Scanned(ScannedQr),
    /// A non-DungeonFlux or cross-origin QR was seen; keep scanning and warn the user.
    Problem(QrScanProblem),
    /// Camera or detector cannot run on this browser/device; close viewfinder and show fallback.
    Unavailable(QrScanProblem),
}

/// Parses and validates a raw QR code payload `raw` against `current_origin` (such as
/// `"https://dungeonfluxdnd.com"`).
pub fn parse_qr_payload(raw: &str, current_origin: &str) -> Result<ScannedQr, QrScanProblem> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|ch| ch.is_control() || ch == '\\') {
        return Err(QrScanProblem::Unrecognized);
    }
    if let Some(code) = room_code(trimmed) {
        return Ok(ScannedQr::RoomCode(code));
    }
    if trimmed.starts_with("//") {
        return Err(QrScanProblem::CrossOrigin);
    }
    if trimmed.starts_with('?') || trimmed.starts_with('#') {
        let (search, hash) = split_query_and_hash(trimmed);
        return param_value(search, hash, "code")
            .and_then(room_code)
            .map(ScannedQr::RoomCode)
            .ok_or(QrScanProblem::Unrecognized);
    }
    let relative = extract_same_origin_relative(trimmed, current_origin)?;
    if relative.chars().any(char::is_whitespace) || relative.starts_with("//") {
        return Err(QrScanProblem::CrossOrigin);
    }
    let (path, search, hash) = split_relative_url(relative);
    if is_live_play_join_path(path) {
        return Ok(ScannedQr::Navigate(relative.to_owned()));
    }
    if is_portal_join_path(path) {
        let has_token =
            param_value(search, hash, "token").is_some_and(|token| !token.trim().is_empty());
        if !has_token && let Some(code) = param_value(search, hash, "code").and_then(room_code) {
            return Ok(ScannedQr::RoomCode(code));
        }
        return Ok(ScannedQr::Navigate(relative.to_owned()));
    }
    if let Some(code) = param_value(search, hash, "code").and_then(room_code) {
        return Ok(ScannedQr::RoomCode(code));
    }
    Err(QrScanProblem::Unrecognized)
}

/// Splits a validated relative URL (`/path?query#fragment`) into `(path, query, fragment)` without
/// leading `?` or `#`.
pub fn split_relative_parts(relative: &str) -> (&str, &str, &str) {
    let (path, search, hash) = split_relative_url(relative);
    (
        path,
        search.trim_start_matches('?'),
        hash.trim_start_matches('#'),
    )
}

fn extract_same_origin_relative<'a>(
    trimmed: &'a str,
    current_origin: &str,
) -> Result<&'a str, QrScanProblem> {
    if trimmed.starts_with('/') {
        return Ok(trimmed);
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        let prefix = trimmed.split(['/', '?', '#']).next().unwrap_or(trimmed);
        if prefix.contains(':') {
            return Err(QrScanProblem::CrossOrigin);
        }
        return Err(QrScanProblem::Unrecognized);
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Err(QrScanProblem::CrossOrigin);
    }
    let split_at = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(split_at);
    if authority.is_empty() || authority.contains('@') || authority.chars().any(char::is_whitespace)
    {
        return Err(QrScanProblem::CrossOrigin);
    }
    let candidate = format!(
        "{}://{}",
        scheme.to_ascii_lowercase(),
        authority.to_ascii_lowercase()
    );
    let expected = current_origin
        .trim()
        .trim_end_matches('/')
        .to_ascii_lowercase();
    if expected.is_empty() || candidate != expected {
        return Err(QrScanProblem::CrossOrigin);
    }
    if tail.is_empty() || !tail.starts_with('/') {
        return Err(QrScanProblem::Unrecognized);
    }
    Ok(tail)
}

fn split_query_and_hash(tail: &str) -> (&str, &str) {
    match tail.split_once('#') {
        Some((before, hash)) => (before, hash),
        None => (tail, ""),
    }
}

fn split_relative_url(relative: &str) -> (&str, &str, &str) {
    let (before_hash, hash) = match relative.split_once('#') {
        Some((before, hash)) => (before, hash),
        None => (relative, ""),
    };
    let (path, search) = match before_hash.split_once('?') {
        Some((path, search)) => (path, search),
        None => (before_hash, ""),
    };
    (path, search, hash)
}

fn query_value<'a>(raw: &'a str, key: &str) -> Option<&'a str> {
    raw.trim_start_matches(['?', '#'])
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(name, _)| *name == key)
        .map(|(_, value)| value)
}

fn param_value<'a>(search: &'a str, hash: &'a str, key: &str) -> Option<&'a str> {
    query_value(hash, key).or_else(|| query_value(search, key))
}

fn is_valid_session_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    (MIN_SESSION_ID_LEN..=MAX_SESSION_ID_LEN).contains(&bytes.len())
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn is_live_play_join_path(path: &str) -> bool {
    if matches!(path, "/play" | "/play/") {
        return true;
    }
    let Some(rest) = path.strip_prefix("/s/") else {
        return false;
    };
    let Some((session_id, tail)) = rest.split_once('/') else {
        return false;
    };
    is_valid_session_id(session_id) && matches!(tail, "play" | "play/")
}

fn is_portal_join_path(path: &str) -> bool {
    matches!(path, "/app/join" | "/app/join/")
}
