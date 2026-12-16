//! Display token verification, seat-key header/cookie parsing, and per-principal tunnel limits.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use axum::http::{HeaderMap, header};

use super::app::AppState;

/// Optional environment variable configuring the shared TV display bearer token (`>= 16` bytes).
pub const DISPLAY_TOKEN_ENV: &str = "DF_DISPLAY_TOKEN";
/// HTTP / gRPC metadata header carrying the shared TV display token.
pub const DISPLAY_TOKEN_HEADER: &str = "x-dungeonflux-display-token";
/// Cookie carrying the shared TV display token on browser requests.
pub const DISPLAY_TOKEN_COOKIE: &str = "df_display_token";
/// Alternative HTTP / gRPC metadata header carrying a phone's seat key.
pub const SEAT_KEY_ALT_HEADER: &str = "x-dungeonflux-seat-key";
/// Cookie carrying a phone's seat key on browser WebSocket/HTTP requests.
pub const SEAT_KEY_COOKIE: &str = "df_seat_key";
const MIN_DISPLAY_TOKEN_BYTES: usize = 16;

/// Constant-time byte-slice equality check for bearer tokens and MAC signatures.
pub(crate) fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right.iter())
        .fold(0_u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

/// Bounds concurrent live WebSocket tunnels per principal or peer IP key, releasing on drop.
#[derive(Debug)]
pub(crate) struct PrincipalTunnelLimiter {
    max_per_key: usize,
    counts: Mutex<HashMap<String, usize>>,
}

/// RAII slot guard held for the lifetime of a WebSocket tunnel under [`PrincipalTunnelLimiter`].
#[derive(Debug)]
pub(crate) struct PrincipalTunnelGuard {
    limiter: Arc<PrincipalTunnelLimiter>,
    key: String,
}

impl PrincipalTunnelLimiter {
    pub(crate) fn new(max_per_key: usize) -> Self {
        Self {
            max_per_key,
            counts: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn try_acquire(self: &Arc<Self>, key: String) -> Option<PrincipalTunnelGuard> {
        if self.max_per_key == 0 {
            return None;
        }
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = counts.get_mut(&key) {
            if *count >= self.max_per_key {
                return None;
            }
            *count += 1;
        } else {
            counts.insert(key.clone(), 1);
        }
        Some(PrincipalTunnelGuard {
            limiter: Arc::clone(self),
            key,
        })
    }
}

impl Drop for PrincipalTunnelGuard {
    fn drop(&mut self) {
        let mut counts = self
            .limiter
            .counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = counts.get_mut(&self.key) {
            if *count <= 1 {
                counts.remove(&self.key);
            } else {
                *count -= 1;
            }
        }
    }
}

/// Extracts the trimmed value of cookie `name` from any `Cookie` header in `headers`.
pub(crate) fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    for raw in headers.get_all(header::COOKIE) {
        let Ok(text) = raw.to_str() else {
            continue;
        };
        for pair in text.split(';') {
            if let Some((cookie_name, value)) = pair.split_once('=')
                && cookie_name.trim() == name
            {
                let trimmed = value.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed);
                }
            }
        }
    }
    None
}

/// Extracts a seat key from `x-df-seat-key`, `x-dungeonflux-seat-key`, or `df_seat_key` cookie.
pub(crate) fn seat_key_from_headers(headers: &HeaderMap) -> Option<&str> {
    for name in [df_playground::path::SEAT_KEY_HEADER, SEAT_KEY_ALT_HEADER] {
        if let Some(value) = headers.get(name).and_then(|v| v.to_str().ok()) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    cookie_value(headers, SEAT_KEY_COOKIE)
}

pub(super) fn resolve_display_token() -> String {
    if let Some(configured) = crate::environment::text(DISPLAY_TOKEN_ENV)
        && configured.len() >= MIN_DISPLAY_TOKEN_BYTES
    {
        return configured;
    }
    random_display_token()
}

pub(super) fn random_display_token() -> String {
    df_campaign::secrets::random_bytes::<32>()
        .map(|bytes| df_campaign::secrets::hex(&bytes))
        .unwrap_or_default()
}

/// Extracts a raw display token from `X-DungeonFlux-Display-Token`, `x-df-display`, or the
/// `df_display_token` cookie.
pub(crate) fn display_token_from_headers(headers: &HeaderMap) -> Option<&str> {
    for name in [DISPLAY_TOKEN_HEADER, df_playground::path::DISPLAY_HEADER] {
        if let Some(value) = headers.get(name).and_then(|v| v.to_str().ok()) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    cookie_value(headers, DISPLAY_TOKEN_COOKIE)
}

impl AppState {
    /// Constant-time verification of a candidate display token against this host's own random
    /// display token or (for session-scoped states) a signed `DFDISP1:` display grant bound to
    /// this exact `session_id`.
    pub(crate) fn matches_display_token(&self, candidate: &str) -> bool {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            return false;
        }
        if !self.display_token.is_empty()
            && constant_time_eq(trimmed.as_bytes(), self.display_token.as_bytes())
        {
            return true;
        }
        if let (Some(session_id), Some(secret)) =
            (self.session_id.as_deref(), self.account_secret())
        {
            use df_table::ports::Clock as _;
            let now_ms = crate::observe::WallClock.now_ms();
            return df_campaign::account_grant::verify_display(
                &secret, trimmed, session_id, now_ms,
            )
            .is_ok();
        }
        false
    }

    /// Whether `headers` carry a valid display token via `X-DungeonFlux-Display-Token`,
    /// `x-df-display`, or `df_display_token` cookie.
    pub(crate) fn has_valid_display_token(&self, headers: &HeaderMap) -> bool {
        for name in [DISPLAY_TOKEN_HEADER, df_playground::path::DISPLAY_HEADER] {
            if let Some(value) = headers.get(name).and_then(|v| v.to_str().ok())
                && self.matches_display_token(value)
            {
                return true;
            }
        }
        cookie_value(headers, DISPLAY_TOKEN_COOKIE)
            .is_some_and(|token| self.matches_display_token(token))
    }

    /// Resolves the seated seat number authenticated by `headers` (header or cookie), if any.
    pub(crate) async fn seat_of_headers(&self, headers: &HeaderMap) -> Option<u64> {
        let raw_key = seat_key_from_headers(headers)?;
        if !df_playground::seat::wire::is_seat_key(raw_key) {
            return None;
        }
        let hash = crate::seat::key::KeyHash::of(raw_key);
        let mut open = self.seats().open().await.ok()?;
        open.books().seat_of(&hash).map(|record| record.seat)
    }

    /// Whether `headers` authorize reading the shared TV frame stream (`FrameAudience::Shared`)
    /// on the player listener: either a valid display token or the seated host's non-withheld seat
    /// key.
    pub(crate) async fn is_shared_display_authorized(&self, headers: &HeaderMap) -> bool {
        if self.has_valid_display_token(headers) {
            return true;
        }
        let Some(host_seat) = self.seats().host_seat() else {
            return false;
        };
        if self.seat_of_headers(headers).await != Some(host_seat) {
            return false;
        }
        if let Ok(engine) = self.engine()
            && crate::seat::table::withheld_gate(engine, host_seat, false)
                .await
                .is_err()
        {
            return false;
        }
        true
    }
}
