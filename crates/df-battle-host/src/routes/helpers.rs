//! Shared HTTP helpers, authorization checks, JSON error replies, audit-token sanitization, and
//! security middleware for battle-host routes.
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;

use crate::arena::ArenaError;
use crate::replay::ReplayError;

use super::host::{BattleHost, BattleHostError};

/// Maximum request body size accepted by battle host HTTP routes.
pub(super) const BATTLE_ROUTE_BODY_LIMIT_BYTES: usize = 64 * 1024;

/// Maximum character length of one untrusted token interpolated into a `BATTLE` audit line.
const MAX_LOG_TOKEN_CHARS: usize = 96;

/// Sanitizes an untrusted token for single-line key=value `BATTLE` audit logs: replaces
/// whitespace, `=`, quotes, and control characters with `_` and caps length so callers cannot
/// inject newlines or spoof correlation fields (`op=`, `seat=`, `ms=`).
pub(crate) fn sanitize_log_token(text: &str) -> String {
    text.chars()
        .take(MAX_LOG_TOKEN_CHARS)
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || "_:/.-".contains(ch) {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

pub(super) fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// Default battle Content-Security-Policy for HTTPS and non-loopback public origins: forbids
/// cleartext `ws:` WebSocket upgrades.
pub(crate) const BATTLE_CSP: &str = "default-src 'self'; \
    script-src 'self' 'wasm-unsafe-eval' \
        'sha256-D0S5OrSeg91xqnAji9DP6ztOGFPRryFnosR4LQ1G1gY=' \
        'sha256-a3dxUD/ty+3+4xCV42frOCC1pZVHObX0OT/WbZXZFDc='; \
    style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; \
    font-src 'self' https://fonts.gstatic.com data:; \
    img-src 'self' data: blob:; \
    media-src 'self' data: blob:; \
    connect-src 'self' wss:; \
    frame-src 'self'; \
    frame-ancestors 'self'; \
    object-src 'none'; \
    base-uri 'self'";

/// Loopback plaintext development battle CSP permitting local `ws:` alongside `wss:`.
pub(crate) const BATTLE_CSP_LOCAL_HTTP: &str = "default-src 'self'; \
    script-src 'self' 'wasm-unsafe-eval' \
        'sha256-D0S5OrSeg91xqnAji9DP6ztOGFPRryFnosR4LQ1G1gY=' \
        'sha256-a3dxUD/ty+3+4xCV42frOCC1pZVHObX0OT/WbZXZFDc='; \
    style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; \
    font-src 'self' https://fonts.gstatic.com data:; \
    img-src 'self' data: blob:; \
    media-src 'self' data: blob:; \
    connect-src 'self' ws: wss:; \
    frame-src 'self'; \
    frame-ancestors 'self'; \
    object-src 'none'; \
    base-uri 'self'";

fn is_loopback_host_header(host: &str) -> bool {
    let trimmed = host.trim();
    if !crate::grpc::is_valid_host_authority(trimmed) {
        return false;
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((addr, after)) = rest.split_once(']') else {
            return false;
        };
        if addr != "::1" {
            return false;
        }
        return after.is_empty()
            || after
                .strip_prefix(':')
                .is_some_and(|p| p.parse::<u16>().is_ok_and(|port| port > 0));
    }
    let (name, port_opt) = match trimmed.rsplit_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (trimmed, None),
    };
    if !(name.eq_ignore_ascii_case("localhost") || name == "127.0.0.1") {
        return false;
    }
    port_opt.is_none_or(|p| p.parse::<u16>().is_ok_and(|port| port > 0))
}

fn battle_is_production_env() -> bool {
    let is_prod_value = |var: &str| {
        std::env::var(var).ok().is_some_and(|raw| {
            let v = raw.trim();
            v.eq_ignore_ascii_case("production")
                || v.eq_ignore_ascii_case("prod")
                || v.eq_ignore_ascii_case("staging")
        })
    };
    is_prod_value("DF_PROFILE") || is_prod_value("DF_ENV")
}

/// Selects the battle CSP for a request: fails closed to `wss:`-only [`BATTLE_CSP`] whenever
/// production/staging mode is active, `X-Forwarded-Proto` is `https` (or malformed), or `Host`
/// is missing, duplicated, or non-loopback.
pub(crate) fn battle_csp_for_request(headers: &HeaderMap, is_production: bool) -> &'static str {
    if is_production {
        return BATTLE_CSP;
    }
    let forwarded_https = match crate::grpc::rightmost_forwarded_proto(headers) {
        Ok(Some(true)) | Err(()) => true,
        Ok(Some(false) | None) => false,
    };
    if forwarded_https {
        return BATTLE_CSP;
    }
    let mut host_values = headers.get_all(header::HOST).iter();
    let Some(first_host) = host_values.next() else {
        return BATTLE_CSP;
    };
    if host_values.next().is_some() {
        return BATTLE_CSP;
    }
    let is_loopback = first_host.to_str().is_ok_and(is_loopback_host_header);
    if is_loopback {
        BATTLE_CSP_LOCAL_HTTP
    } else {
        BATTLE_CSP
    }
}

pub(crate) fn validate_mutating_request_headers(headers: &HeaderMap) -> Result<(), &'static str> {
    let mut host_values = headers.get_all(header::HOST).iter();
    if let Some(raw_host) = host_values.next() {
        if host_values.next().is_some() {
            return Err("invalid Host header");
        }
        let Ok(host) = raw_host.to_str() else {
            return Err("invalid Host header");
        };
        if !crate::grpc::is_valid_host_authority(host) {
            return Err("invalid Host header");
        }
    }
    let sec_fetch_same_origin = crate::grpc::sec_fetch_site_allowed(headers)?;
    let origin_verified = if headers.contains_key(header::ORIGIN) {
        if !crate::grpc::origin_matches_host(headers) {
            return Err("cross-origin request refused");
        }
        true
    } else {
        false
    };
    let mut ct_values = headers.get_all(header::CONTENT_TYPE).iter();
    if let Some(raw_ct) = ct_values.next() {
        if ct_values.next().is_some() {
            return Err("invalid Content-Type header");
        }
        let Ok(ct) = raw_ct.to_str() else {
            return Err("invalid Content-Type header");
        };
        let media_type = ct.split(';').next().unwrap_or("").trim();
        let simple_form = media_type.eq_ignore_ascii_case("application/x-www-form-urlencoded")
            || media_type.eq_ignore_ascii_case("multipart/form-data")
            || media_type.eq_ignore_ascii_case("text/plain");
        if simple_form && !sec_fetch_same_origin && !origin_verified {
            return Err("cross-origin form content-type refused");
        }
    }
    Ok(())
}

pub(super) async fn csrf_guard(request: Request, next: Next) -> Response {
    if !matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    ) && let Err(reason) = validate_mutating_request_headers(request.headers())
    {
        return (StatusCode::FORBIDDEN, reason).into_response();
    }
    next.run(request).await
}

pub(super) async fn security_headers(request: Request, next: Next) -> Response {
    let csp = battle_csp_for_request(request.headers(), battle_is_production_env());
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers
        .entry(header::X_CONTENT_TYPE_OPTIONS)
        .or_insert(HeaderValue::from_static("nosniff"));
    headers
        .entry(header::REFERRER_POLICY)
        .or_insert(HeaderValue::from_static("no-referrer"));
    headers
        .entry(header::X_FRAME_OPTIONS)
        .or_insert(HeaderValue::from_static("SAMEORIGIN"));
    headers
        .entry(header::CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static(csp));
    response
}

/// Verifies seat or display authorization for reading `level`.
pub(super) async fn require_telemetry_for_level(
    host: &BattleHost,
    headers: &HeaderMap,
    level: &str,
) -> Result<(), (StatusCode, &'static str)> {
    if host
        .seats()
        .check_telemetry_for_level(headers, level)
        .await
        .is_err()
    {
        return Err((
            StatusCode::FORBIDDEN,
            "seat or display authorization required",
        ));
    }
    Ok(())
}

/// Verifies seat/display authorization for `level` and returns whether the caller also holds host
/// privileges (`allow_spawn`).
pub(super) async fn authorize_level_read(
    host: &BattleHost,
    headers: &HeaderMap,
    level: &str,
) -> Result<bool, (StatusCode, &'static str)> {
    require_telemetry_for_level(host, headers, level).await?;
    Ok(host
        .seats()
        .check_host_for_level(headers, level)
        .await
        .is_ok())
}

/// Verifies host authorization for mutating `level`.
pub(super) async fn require_host_for_level(
    host: &BattleHost,
    headers: &HeaderMap,
    level: &str,
) -> Result<(), (StatusCode, &'static str)> {
    if host
        .seats()
        .check_host_for_level(headers, level)
        .await
        .is_err()
    {
        return Err((StatusCode::FORBIDDEN, "host authorization required"));
    }
    Ok(())
}

pub(super) fn refused(level: &str, refusal: BattleHostError) -> Response {
    let safe_level = sanitize_log_token(level);
    match refusal {
        BattleHostError::UnknownLevel => {
            record(format!(
                "BATTLE state_refused level={safe_level} reason=no_level"
            ));
            StatusCode::NOT_FOUND.into_response()
        }
        BattleHostError::NotStarted => {
            record(format!(
                "BATTLE state_refused level={safe_level} reason=not_started"
            ));
            (StatusCode::NOT_FOUND, "no active battle is running").into_response()
        }
        BattleHostError::Battle(error) => {
            record(format!(
                "BATTLE state_refused level={safe_level} reason=battle error={:?}",
                error.to_string()
            ));
            (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

/// Logs a refused replay request and answers it: 404 for an unknown level or replay, 400 for a bad
/// request, 500 for a battle that failed.
pub(super) fn replay_refused(action: &str, level: &str, refusal: BattleHostError) -> Response {
    let (status, reason) = match &refusal {
        BattleHostError::UnknownLevel => (StatusCode::NOT_FOUND, "no level".to_owned()),
        BattleHostError::NotStarted => (StatusCode::NOT_FOUND, "no active battle".to_owned()),
        BattleHostError::Battle(ArenaError::Replay(
            error @ (ReplayError::Unknown(_) | ReplayError::OtherLevel { .. }),
        )) => (StatusCode::NOT_FOUND, error.to_string()),
        BattleHostError::Battle(ArenaError::Replay(error)) => {
            (StatusCode::BAD_REQUEST, error.to_string())
        }
        BattleHostError::Battle(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()),
    };
    record(format!(
        "BATTLE replay refused action={action} level={} status={} reason={reason:?}",
        sanitize_log_token(level),
        status.as_u16()
    ));
    (status, reason).into_response()
}

/// Parses a required JSON request body, returning `400 Bad Request` with a labeled error on failure.
pub(super) fn parse_json_body<T: DeserializeOwned>(
    body: &[u8],
    label: &str,
) -> Result<T, (StatusCode, String)> {
    serde_json::from_slice(body).map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            format!("invalid {label} JSON body: {error}"),
        )
    })
}

/// Parses an optional JSON request body (returning `T::default()` when empty).
pub(super) fn parse_optional_json_body<T: Default + DeserializeOwned>(
    body: &[u8],
    label: &str,
) -> Result<T, (StatusCode, String)> {
    if body.is_empty() {
        return Ok(T::default());
    }
    parse_json_body(body, label)
}

/// Trims an optional string and discards empty results.
pub(super) fn trimmed_non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(ToOwned::to_owned)
}

/// Applies optional active-level and active-preset updates from a dev request.
/// Returns the newly selected active level when `level` was provided and non-empty.
pub(super) fn apply_active_config(
    host: &BattleHost,
    level: Option<&str>,
    preset: Option<&str>,
) -> Result<Option<String>, (StatusCode, String)> {
    let mut switched_level = None;
    if let Some(raw_level) = level {
        let next = trimmed_non_empty(Some(raw_level));
        if let Err(error) = host.set_active_level(next.clone()) {
            return Err((StatusCode::BAD_REQUEST, error));
        }
        switched_level = next;
    }
    if let Some(raw_preset) = preset {
        host.set_active_preset(trimmed_non_empty(Some(raw_preset)));
    }
    Ok(switched_level)
}
