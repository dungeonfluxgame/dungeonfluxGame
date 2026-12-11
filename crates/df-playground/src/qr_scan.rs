//! Pure-Rust QR payload validation and parsing for the phone join screen.
//!
//! Accepts same-origin DungeonFlux join URLs (`/s/<session_id>/play...`, `/play...`, or
//! `/app/join...`) and 6-character room codes (raw or carried in `?code=` / `#code=`). Rejects
//! cross-origin URLs, protocol-relative URLs, non-HTTP(S) schemes, and unrelated paths to
//! prevent open-redirect attacks.

use std::fmt::{self, Display, Formatter};

use crate::lobby::model::room_code;
use crate::path::{PLAY, is_valid_session_id, url_param_value};

/// What a scanned QR code resolved to, validated against the browser's current origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScannedQr {
    /// Same-origin DungeonFlux join destination as a safe relative path (plus query/fragment).
    Navigate(String),
    /// Normalized 6-character room code to populate and submit on the current screen.
    RoomCode(String),
}

/// Why a scanned QR payload was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QrParseError {
    /// The QR payload targets another host or uses a protocol-relative / userinfo-spoofed URL.
    CrossOrigin,
    /// The QR payload uses a non-HTTP(S) scheme (such as `javascript:` or `data:`).
    UnsupportedUrl,
    /// The QR payload is neither a DungeonFlux join URL nor a 6-character room code.
    Unrecognized,
}

impl Display for QrParseError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::CrossOrigin => {
                "that QR code belongs to another site and was ignored; scan the table's screen"
            }
            Self::UnsupportedUrl => {
                "that QR code is not a valid table link; scan the QR code on the table's screen"
            }
            Self::Unrecognized => {
                "that QR code is not a DungeonFlux join code; aim at the QR code on the table's \
                 screen"
            }
        };
        formatter.write_str(text)
    }
}

impl std::error::Error for QrParseError {}

/// Parses and validates a raw QR code payload `raw` against the page's `current_origin` (such as
/// `"https://dungeonfluxdnd.com"`).
pub fn parse_qr_payload(raw: &str, current_origin: &str) -> Result<ScannedQr, QrParseError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|ch| ch.is_control() || ch == '\\') {
        return Err(QrParseError::Unrecognized);
    }
    if let Some(code) = room_code(trimmed) {
        return Ok(ScannedQr::RoomCode(code));
    }
    if trimmed.starts_with("//") {
        return Err(QrParseError::CrossOrigin);
    }
    if trimmed.starts_with('?') || trimmed.starts_with('#') {
        let (search, hash) = split_query_and_hash(trimmed);
        return url_param_value(search, hash, "code")
            .and_then(room_code)
            .map(ScannedQr::RoomCode)
            .ok_or(QrParseError::Unrecognized);
    }
    let relative = extract_same_origin_relative(trimmed, current_origin)?;
    if relative.chars().any(char::is_whitespace) || relative.starts_with("//") {
        return Err(QrParseError::CrossOrigin);
    }
    let (path, search, hash) = split_relative_url(relative);
    if is_live_play_join_path(path) {
        return Ok(ScannedQr::Navigate(relative.to_owned()));
    }
    if is_portal_join_path(path) {
        let has_token =
            url_param_value(search, hash, "token").is_some_and(|token| !token.trim().is_empty());
        if !has_token && let Some(code) = url_param_value(search, hash, "code").and_then(room_code)
        {
            return Ok(ScannedQr::RoomCode(code));
        }
        return Ok(ScannedQr::Navigate(relative.to_owned()));
    }
    if let Some(code) = url_param_value(search, hash, "code").and_then(room_code) {
        return Ok(ScannedQr::RoomCode(code));
    }
    Err(QrParseError::Unrecognized)
}

fn extract_same_origin_relative<'a>(
    trimmed: &'a str,
    current_origin: &str,
) -> Result<&'a str, QrParseError> {
    if trimmed.starts_with('/') {
        return Ok(trimmed);
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        let prefix = trimmed.split(['/', '?', '#']).next().unwrap_or(trimmed);
        if prefix.contains(':') {
            return Err(QrParseError::UnsupportedUrl);
        }
        return Err(QrParseError::Unrecognized);
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Err(QrParseError::UnsupportedUrl);
    }
    let split_at = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(split_at);
    if authority.is_empty() || authority.contains('@') || authority.chars().any(char::is_whitespace)
    {
        return Err(QrParseError::CrossOrigin);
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
        return Err(QrParseError::CrossOrigin);
    }
    if tail.is_empty() || !tail.starts_with('/') {
        return Err(QrParseError::Unrecognized);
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

fn is_live_play_join_path(path: &str) -> bool {
    if path == PLAY || path == "/play/" {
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
