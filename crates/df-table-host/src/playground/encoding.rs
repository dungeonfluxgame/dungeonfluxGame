//! Pre-compressed static asset negotiation (`Accept-Encoding`), encoding-scoped ETags, and
//! containment-checked sibling file lookup (`.br` / `.gz`).
//!
//! This module owns RFC 9110 §12.5.3 content-coding negotiation for zero-runtime-CPU static
//! serving. It never compresses bytes at runtime, never follows symlinks, and never opens a
//! sibling file outside the caller's allowlisted root directory.

use std::ffi::OsString;
use std::fs::{File, Metadata};
use std::path::{Path, PathBuf};

use axum::http::{HeaderMap, header};

/// A pre-compressed HTTP content coding supported by static asset routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentEncoding {
    /// Brotli (`Content-Encoding: br`, `.br` sibling file).
    Brotli,
    /// Gzip (`Content-Encoding: gzip`, `.gz` sibling file).
    Gzip,
}

impl ContentEncoding {
    /// Wire value for the `Content-Encoding` header.
    #[must_use]
    pub const fn header_value(self) -> &'static str {
        match self {
            Self::Brotli => "br",
            Self::Gzip => "gzip",
        }
    }

    /// Suffix appended to the base file name for the pre-compressed sibling file.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Brotli => "br",
            Self::Gzip => "gz",
        }
    }

    /// Distinct ETag suffix per RFC 9110 §8.8.3.3 so caches never mix encoded variants.
    #[must_use]
    pub const fn etag_suffix(self) -> &'static str {
        match self {
            Self::Brotli => "-br",
            Self::Gzip => "-gz",
        }
    }

    /// Closed key for diagnostics and logging.
    #[must_use]
    pub const fn key(self) -> &'static str {
        self.header_value()
    }
}

/// Ordered list of supported encodings accepted by a client, highest preference first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreferredEncodings {
    items: [ContentEncoding; 2],
    len: usize,
}

impl Default for PreferredEncodings {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl PreferredEncodings {
    /// No pre-compressed encodings accepted (serve uncompressed identity bytes).
    pub const EMPTY: Self = Self {
        items: [ContentEncoding::Brotli, ContentEncoding::Gzip],
        len: 0,
    };

    /// The accepted encodings in strict preference order (`br` beats `gzip` on equal quality).
    #[must_use]
    pub fn as_slice(&self) -> &[ContentEncoding] {
        &self.items[..self.len]
    }

    /// The highest-priority accepted encoding, if any.
    #[must_use]
    pub fn first(&self) -> Option<ContentEncoding> {
        self.as_slice().first().copied()
    }

    /// Whether no pre-compressed encoding is accepted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Iterates accepted encodings in preference order.
    pub fn iter(&self) -> std::iter::Copied<std::slice::Iter<'_, ContentEncoding>> {
        self.as_slice().iter().copied()
    }
}

/// Returns the single best supported encoding accepted by `accept_encoding`, preferring `br`
/// over `gzip` when qualities tie and honoring explicit `q=0` refusals.
#[must_use]
pub fn negotiate_encoding(accept_encoding: Option<&str>) -> Option<ContentEncoding> {
    preferred_encodings(accept_encoding).first()
}

/// Parses a single `Accept-Encoding` header value into an ordered preference list.
#[must_use]
pub fn preferred_encodings(accept_encoding: Option<&str>) -> PreferredEncodings {
    let Some(raw) = accept_encoding else {
        return PreferredEncodings::EMPTY;
    };
    preferred_encodings_from_values(std::iter::once(raw))
}

/// Parses every `Accept-Encoding` header line in `headers` into an ordered preference list.
#[must_use]
pub fn preferred_encodings_from_headers(headers: &HeaderMap) -> PreferredEncodings {
    let values = headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok());
    preferred_encodings_from_values(values)
}

fn preferred_encodings_from_values<'a>(
    values: impl IntoIterator<Item = &'a str>,
) -> PreferredEncodings {
    let mut brotli_permille: Option<u16> = None;
    let mut gzip_permille: Option<u16> = None;
    let mut wildcard_permille: Option<u16> = None;

    for header_value in values {
        for item in header_value.split(',') {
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
        // Prefer Brotli over Gzip whenever qualities tie because pre-compressed .br is smaller.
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

/// Fail closed on explicit `q=0` refusals; otherwise retain the highest valid quality seen.
fn record_quality(slot: &mut Option<u16>, quality_permille: u16) {
    *slot = Some(match *slot {
        Some(0) => 0,
        _ if quality_permille == 0 => 0,
        Some(existing) => existing.max(quality_permille),
        None => quality_permille,
    });
}

/// Parses one comma-separated `Accept-Encoding` entry into `(coding, quality_permille)`.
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

/// Parses an RFC 9110 §12.4.2 quality value (`0`..=`1` with up to 3 decimal digits) as permille.
fn parse_qvalue_permille(raw: &str) -> Option<u16> {
    if raw.is_empty() {
        return None;
    }
    if let Some((whole, frac)) = raw.split_once('.') {
        if frac.len() > 3 || !frac.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        match whole {
            "1" => {
                if frac.bytes().all(|byte| byte == b'0') {
                    Some(1_000)
                } else {
                    None
                }
            }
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

/// Returns a distinct ETag for the served content encoding per RFC 9110 §8.8.3.3.
///
/// Uncompressed (`None`) returns `base_etag` unchanged; encoded variants splice `-br` or `-gz`
/// inside the closing quote when `base_etag` is quoted.
#[must_use]
pub fn encoding_etag(base_etag: &str, encoding: Option<ContentEncoding>) -> String {
    let Some(encoding) = encoding else {
        return base_etag.to_owned();
    };
    let suffix = encoding.etag_suffix();
    if let Some(stem) = base_etag.strip_suffix('"') {
        format!("{stem}{suffix}\"")
    } else {
        format!("{base_etag}{suffix}")
    }
}

/// Whether `name` has an extension that benefits from pre-compressed `.br`/`.gz` serving.
#[must_use]
pub fn is_compressible_extension(name: &str) -> bool {
    matches!(
        name.rsplit_once('.').map(|(_, extension)| extension),
        Some("wasm" | "js" | "mjs" | "css" | "html" | "json" | "svg")
    )
}

/// Appends `.br` or `.gz` to `path` without replacing the original file extension.
fn sibling_path(path: &Path, encoding: ContentEncoding) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(".");
    name.push(encoding.extension());
    PathBuf::from(name)
}

/// Opens the pre-compressed sibling file (`<candidate>.br` or `<candidate>.gz`) if it is a
/// non-empty, non-symlink regular file canonically contained within `root` and at most
/// `maximum_bytes` long.
pub fn open_precompressed_file(
    root: &Path,
    candidate: &Path,
    encoding: ContentEncoding,
    maximum_bytes: u64,
) -> Option<(File, Metadata)> {
    let sibling = sibling_path(candidate, encoding);
    let sym = std::fs::symlink_metadata(&sibling).ok()?;
    if sym.file_type().is_symlink() || !sym.is_file() || sym.len() == 0 || sym.len() > maximum_bytes
    {
        return None;
    }
    let canonical_root = std::fs::canonicalize(root).ok()?;
    let canonical_sibling = std::fs::canonicalize(&sibling).ok()?;
    if !canonical_sibling.starts_with(&canonical_root) {
        return None;
    }
    let file = File::open(&canonical_sibling).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > maximum_bytes {
        return None;
    }
    Some((file, metadata))
}

#[cfg(test)]
mod encoding_tests;
