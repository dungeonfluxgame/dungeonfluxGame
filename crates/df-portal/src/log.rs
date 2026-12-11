//! Structured stdout/stderr operational logging for the portal and account app API.
//!
//! Owns single-line, UTC-timestamped operational logs (`<iso8601> PORTAL <verb> key=value ...`)
//! written to stdout for startup and healthy traffic and to stderr for 4xx/5xx responses and
//! auth/session errors, so container logs (`docker logs`) are always populated alongside OTEL
//! telemetry.
//!
//! Privacy invariant: never logs query strings, headers, cookies, CSRF tokens, passwords, emails,
//! API keys, or bearer/grant tokens. Routes use matched Axum templates (or `"unmatched"`), HTTP
//! methods use a closed list, and failure causes use closed snake_case keys.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::io::Write;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use axum::{
    extract::{MatchedPath, Request},
    http::{Method, StatusCode},
    middleware::Next,
    response::Response,
};

#[cfg(test)]
use std::sync::{Mutex, OnceLock};

/// Output stream for one portal log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stream {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    const fn key(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }

    const fn stream(self) -> Stream {
        match self {
            Self::Info => Stream::Stdout,
            Self::Warn | Self::Error => Stream::Stderr,
        }
    }
}

/// Maps an HTTP method to a closed static label so untrusted method text never enters logs.
pub(crate) fn safe_method(method: &Method) -> &'static str {
    match method.as_str() {
        "GET" => "GET",
        "POST" => "POST",
        "PUT" => "PUT",
        "PATCH" => "PATCH",
        "DELETE" => "DELETE",
        "HEAD" => "HEAD",
        "OPTIONS" => "OPTIONS",
        _ => "OTHER",
    }
}

/// Replaces control characters and whitespace so a field stays within one `key=value` token and
/// cannot inject a second log line.
pub(crate) fn sanitize_field(value: &str) -> Cow<'_, str> {
    let needs_escape =
        |ch: char| ch.is_control() || ch.is_whitespace() || matches!(ch, '\u{2028}' | '\u{2029}');
    if !value.chars().any(needs_escape) {
        return Cow::Borrowed(value);
    }
    let mut sanitized = String::with_capacity(value.len());
    for ch in value.chars() {
        if needs_escape(ch) {
            sanitized.push('_');
        } else {
            sanitized.push(ch);
        }
    }
    Cow::Owned(sanitized)
}

/// Formats `time` as `YYYY-MM-DDTHH:MM:SS.mmmZ` in UTC without external crate dependencies.
pub(crate) fn format_iso8601_utc(time: SystemTime) -> String {
    let since_epoch = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let total_seconds = since_epoch.as_secs();
    let millis = since_epoch.subsec_millis();
    let days = i64::try_from(total_seconds / 86_400).unwrap_or(0);
    let seconds_of_day = total_seconds % 86_400;
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    let (year, month, day) = civil_from_days(days);
    let mut out = String::with_capacity(24);
    let _infallible = write!(
        out,
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z"
    );
    out
}

/// Converts days since 1970-01-01 to proleptic Gregorian `(year, month, day)`.
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let shifted = days_since_epoch + 719_468;
    let era = if shifted >= 0 {
        shifted / 146_097
    } else {
        (shifted - 146_096) / 146_097
    };
    let day_of_era = u64::try_from(shifted - era * 146_097).unwrap_or(0);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = i64::try_from(year_of_era).unwrap_or(0) + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * march_month + 2) / 5 + 1;
    let month = if march_month < 10 {
        march_month + 3
    } else {
        march_month - 9
    };
    let adjusted_year = year + i64::from(month <= 2);
    (
        adjusted_year,
        u32::try_from(month).unwrap_or(1),
        u32::try_from(day).unwrap_or(1),
    )
}

fn format_line(time: SystemTime, body: &str) -> String {
    let timestamp = format_iso8601_utc(time);
    format!("{timestamp} {body}")
}

/// Writes one newline-terminated line to `writer` and flushes it.
pub(crate) fn write_to(writer: &mut impl Write, line: &str) -> std::io::Result<()> {
    writer.write_all(line.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

#[cfg(not(test))]
fn write_stream(stream: Stream, line: &str) {
    // Best-effort diagnostic output: a broken pipe or closed console never fails a request.
    let _ignored = match stream {
        Stream::Stdout => write_to(&mut std::io::stdout().lock(), line),
        Stream::Stderr => write_to(&mut std::io::stderr().lock(), line),
    };
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CapturedLine {
    pub(crate) stream: Stream,
    pub(crate) text: String,
}

#[cfg(test)]
pub(crate) fn captured_lines() -> &'static Mutex<Vec<CapturedLine>> {
    static LINES: OnceLock<Mutex<Vec<CapturedLine>>> = OnceLock::new();
    LINES.get_or_init(|| Mutex::new(Vec::new()))
}

fn emit(level: Level, body: &str) {
    let line = format_line(SystemTime::now(), body);
    let stream = level.stream();
    #[cfg(test)]
    {
        if let Ok(mut lines) = captured_lines().lock() {
            lines.push(CapturedLine { stream, text: line });
        }
    }
    #[cfg(not(test))]
    {
        write_stream(stream, &line);
    }
}

/// Records account app API router startup on stdout.
pub(crate) fn startup_app_api(
    origin: &str,
    table_origin_configured: bool,
    live_session_available: bool,
    dev_auth: bool,
) {
    let origin = sanitize_field(origin);
    let version = env!("CARGO_PKG_VERSION");
    emit(
        Level::Info,
        &format!(
            "PORTAL startup level=info surface=app_api version={version} origin={origin} \
             table_origin_configured={table_origin_configured} \
             live_session_available={live_session_available} dev_auth={dev_auth}"
        ),
    );
}

/// Records server-rendered portal router startup on stdout.
pub(crate) fn startup_portal(origin: &str) {
    let origin = sanitize_field(origin);
    let version = env!("CARGO_PKG_VERSION");
    emit(
        Level::Info,
        &format!("PORTAL startup level=info surface=portal version={version} origin={origin}"),
    );
}

/// Records one completed HTTP request with method, matched route template, status, and latency.
pub(crate) fn http_request(method: &Method, route: &str, status: StatusCode, latency_ms: u64) {
    let level = if status.is_server_error() {
        Level::Error
    } else if status.is_client_error() {
        Level::Warn
    } else {
        Level::Info
    };
    let method = safe_method(method);
    let route = sanitize_field(route);
    let code = status.as_u16();
    emit(
        level,
        &format!(
            "PORTAL request level={} method={method} route={route} status={code} \
             latency_ms={latency_ms}",
            level.key()
        ),
    );
}

/// Records an authentication or CSRF failure on stderr with closed keys only.
pub(crate) fn auth_error(action: &'static str, reason: &'static str, status: StatusCode) {
    let level = if status.is_server_error() {
        Level::Error
    } else {
        Level::Warn
    };
    let code = status.as_u16();
    emit(
        level,
        &format!(
            "PORTAL auth_error level={} action={action} reason={reason} status={code}",
            level.key()
        ),
    );
}

/// Records a session, token-minting, or backend-availability failure on stderr with closed keys.
pub(crate) fn session_error(action: &'static str, reason: &'static str, status: StatusCode) {
    let level = if status.is_server_error() {
        Level::Error
    } else {
        Level::Warn
    };
    let code = status.as_u16();
    emit(
        level,
        &format!(
            "PORTAL session_error level={} action={action} reason={reason} status={code}",
            level.key()
        ),
    );
}

/// Axum middleware that emits one structured stdout/stderr line per handled request.
///
/// Uses `MatchedPath` (or `"unmatched"`) and never inspects query strings, cookies, or bodies.
pub(crate) async fn request_logging(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "unmatched".to_owned(), |path| path.as_str().to_owned());
    let started = Instant::now();
    let response = next.run(request).await;
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    http_request(&method, &route, response.status(), latency_ms);
    response
}
