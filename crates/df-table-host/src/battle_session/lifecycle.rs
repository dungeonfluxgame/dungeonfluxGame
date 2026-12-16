//! Battle session state, HMAC seat-grant minting/verification, error/reply contracts, and dev
//! HTTP routes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tokio::task::AbortHandle;
use zeroize::Zeroizing;

use df_playground::overlay::ActiveBattle;

use crate::state::AppState;

use super::aftermath::finish_battle;
use super::http::parse_http_host_port;
use super::launch::launch_battle;
use super::sync::MAX_SPEND_WATERMARK_LEVELS;
use super::{
    BATTLE_FINISH_PATH, BATTLE_LAUNCH_PATH, BATTLE_LEVEL_WILDCARD, BATTLE_ROLE_DISPLAY,
    BATTLE_ROLE_HOST, BATTLE_SEAT_SECRET_ENV, BATTLE_STATUS_PATH, DEFAULT_BATTLE_URL,
};

const BATTLE_SEAT_GRANT_TAG: &str = "DFBATTLEG2";
pub(super) const MIN_BATTLE_SEAT_SECRET_LEN: usize = 16;

static NEXT_ENCOUNTER_OPERATION: AtomicU64 = AtomicU64::new(1);

pub(super) fn next_operation_id() -> u64 {
    NEXT_ENCOUNTER_OPERATION.fetch_add(1, Ordering::Relaxed)
}

/// Request payload for `POST /dev/battle/launch` and `POST /play/seat/host/battle`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchBattleRequest {
    /// Preset or scene level id on `df-battle` (e.g. `34eb266d` or `bell_before_dusk_gate`).
    pub level: String,
    /// Optional human-readable banner title (defaults to humanized level name).
    #[serde(default)]
    pub title: Option<String>,
    /// Optional Story encounter id to mark triggered on completion (e.g. `enc_gate_dusk_tide`).
    #[serde(default)]
    pub encounter_id: Option<String>,
    /// Optional override for the `df-battle` base URL.
    #[serde(default)]
    pub battle_url: Option<String>,
    /// Optional encounter preset key forwarded to `df-battle-host` (e.g. `bandit_captain`).
    #[serde(default)]
    pub preset: Option<String>,
}

/// Final HP snapshot for one hero combatant at battle end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeroBattleHp {
    pub id: String,
    pub name: String,
    pub hit_points: i64,
    pub maximum: i64,
}

/// Summary of a completed 3D tactical battle returned to the tabletop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattleSummary {
    pub level: String,
    pub encounter_id: Option<String>,
    pub outcome: String,
    pub winner: Option<String>,
    pub rounds: u32,
    pub hero_hp: Vec<HeroBattleHp>,
    pub finished_at_ms: u64,
}

/// Status reply for `GET /dev/battle/status` and `POST /dev/battle/launch|finish`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattleStatusReply {
    pub active: bool,
    pub battle: Option<ActiveBattle>,
    pub seat_actors: BTreeMap<u64, String>,
    pub last_result: Option<BattleSummary>,
}

/// Why launching a live 3D battle failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BattleSessionError {
    EmptyLevel,
    AlreadyActive,
    InvalidUrl(String),
    Unreachable(String),
    HttpStatus { status: u16, detail: String },
    BadPayload(String),
    Scene(String),
}

impl fmt::Display for BattleSessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyLevel => f.write_str("battle level id must not be empty"),
            Self::AlreadyActive => f.write_str("a 3D tactical battle is already active"),
            Self::InvalidUrl(url) => write!(f, "invalid DF_BATTLE_URL: {url}"),
            Self::Unreachable(detail) => write!(f, "df-battle host unreachable: {detail}"),
            Self::HttpStatus { status, detail } => {
                write!(f, "df-battle answered HTTP {status}: {detail}")
            }
            Self::BadPayload(detail) => write!(f, "unreadable df-battle payload: {detail}"),
            Self::Scene(detail) => write!(f, "could not apply battle overlay: {detail}"),
        }
    }
}

impl std::error::Error for BattleSessionError {}

#[derive(Debug, Clone)]
pub(super) struct ActiveSession {
    pub(super) battle: ActiveBattle,
    pub(super) upstream_url: String,
    pub(super) seat_actors: BTreeMap<u64, String>,
    pub(super) billed_spend_ids: Arc<Mutex<BTreeSet<u64>>>,
}

#[derive(Default)]
pub(super) struct Inner {
    pub(super) active: Option<ActiveSession>,
    pub(super) launching: bool,
    #[cfg(test)]
    pub(super) test_upstream_url: Option<String>,
    pub(super) last_result: Option<BattleSummary>,
    pub(super) watcher: Option<AbortHandle>,
    pub(super) spend_drainer: Option<AbortHandle>,
    pub(super) spend_watermarks: BTreeMap<String, u64>,
    pub(super) spend_watermarks_loaded: bool,
    pub(super) spend_billed_by_level: BTreeMap<String, Arc<Mutex<BTreeSet<u64>>>>,
}

/// Shared battle-bridge state owned by [`AppState`]. Aborts any running watcher on drop.
pub struct BattleSession {
    inner: Mutex<Inner>,
    seat_secret: Zeroizing<String>,
    spend_sync_lock: tokio::sync::Mutex<()>,
}

impl Default for BattleSession {
    fn default() -> Self {
        Self::new()
    }
}

fn resolve_battle_seat_secret() -> Zeroizing<String> {
    if let Some(configured) = crate::environment::text(BATTLE_SEAT_SECRET_ENV)
        && configured.len() >= MIN_BATTLE_SEAT_SECRET_LEN
    {
        return Zeroizing::new(configured);
    }
    let generated = df_campaign::secrets::random_bytes::<32>()
        .map(|bytes| df_campaign::secrets::hex(&bytes))
        .unwrap_or_default();
    Zeroizing::new(generated)
}

fn is_valid_grant_component(value: &str) -> bool {
    !value.is_empty()
        && !value
            .chars()
            .any(|ch| ch == '.' || ch == '\0' || ch.is_whitespace() || ch.is_control())
}

/// Mints a signed battle seat grant token
/// (`v2.<seat>.<hero>.<level>.<exp_ms>.<hex_hmac_sha256>`) using HMAC-SHA256 over
/// `DFBATTLEG2\0{seat}\0{hero}\0{level}\0{exp_ms}` keyed with `secret.trim().as_bytes()`.
///
/// `seat == 0` is permitted only for the unseated display role ([`BATTLE_ROLE_DISPLAY`]).
/// `level == "*"` is permitted only for role markers (`*host`, `*display`, `*seat`); player hero
/// grants must always bind a concrete battle level id.
pub fn mint_battle_seat_grant(
    secret: &str,
    seat: u64,
    hero: &str,
    level: &str,
    exp_ms: u64,
) -> Option<String> {
    let key = secret.trim();
    if key.len() < MIN_BATTLE_SEAT_SECRET_LEN
        || (seat == 0 && hero != BATTLE_ROLE_DISPLAY)
        || !is_valid_grant_component(hero)
        || !is_valid_grant_component(level)
        || (level == BATTLE_LEVEL_WILDCARD && !hero.starts_with('*'))
    {
        return None;
    }
    let payload = format!("{seat}\0{hero}\0{level}\0{exp_ms}");
    let mac = df_campaign::secrets::keyed_digest(
        key.as_bytes(),
        BATTLE_SEAT_GRANT_TAG,
        payload.as_bytes(),
    );
    let sig_hex = df_campaign::secrets::hex(&mac);
    Some(format!("v2.{seat}.{hero}.{level}.{exp_ms}.{sig_hex}"))
}

/// Verifies a `v2` battle seat grant token against `secret` and `now_ms`, returning
/// `(seat, hero, level)` on success.
pub fn verify_battle_seat_grant(
    secret: &str,
    token: &str,
    now_ms: u64,
) -> Option<(u64, String, String)> {
    let key = secret.trim();
    if key.len() < MIN_BATTLE_SEAT_SECRET_LEN {
        return None;
    }
    let mut parts = token.trim().split('.');
    let version = parts.next()?;
    let seat_str = parts.next()?;
    let hero = parts.next()?;
    let level = parts.next()?;
    let exp_str = parts.next()?;
    let sig_hex = parts.next()?;
    if parts.next().is_some()
        || version != "v2"
        || !is_valid_grant_component(hero)
        || !is_valid_grant_component(level)
        || (level == BATTLE_LEVEL_WILDCARD && !hero.starts_with('*'))
    {
        return None;
    }
    let seat = seat_str
        .parse::<u64>()
        .ok()
        .filter(|&s| s > 0 || hero == BATTLE_ROLE_DISPLAY)?;
    let exp_ms = exp_str.parse::<u64>().ok()?;
    let payload = format!("{seat}\0{hero}\0{level}\0{exp_ms}");
    let expected = df_campaign::secrets::keyed_digest(
        key.as_bytes(),
        BATTLE_SEAT_GRANT_TAG,
        payload.as_bytes(),
    );
    let expected_hex = df_campaign::secrets::hex(&expected);
    if !crate::state::constant_time_eq(expected_hex.as_bytes(), sig_hex.as_bytes()) {
        return None;
    }
    if exp_ms < now_ms {
        return None;
    }
    Some((seat, hero.to_owned(), level.to_owned()))
}

pub(super) fn host_grant_header(app: &AppState, level: &str) -> Option<String> {
    mint_battle_seat_grant(
        app.battle_session().seat_secret(),
        1,
        BATTLE_ROLE_HOST,
        level,
        now_epoch_ms().saturating_add(30_000),
    )
}

impl Drop for BattleSession {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(handle) = guard.watcher.take() {
                handle.abort();
            }
            if let Some(handle) = guard.spend_drainer.take() {
                handle.abort();
            }
        }
    }
}

impl BattleSession {
    /// Creates a new battle session with its HMAC seat-grant secret from `DF_BATTLE_SEAT_SECRET`
    /// (when `>= 16` chars) or 32 fresh CSPRNG bytes hex-encoded.
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            seat_secret: resolve_battle_seat_secret(),
            spend_sync_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub(super) fn lock_inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn spend_sync_lock(&self) -> &tokio::sync::Mutex<()> {
        &self.spend_sync_lock
    }

    pub(super) fn spend_watermark(&self, level: &str) -> u64 {
        let guard = self.lock_inner();
        guard.spend_watermarks.get(level).copied().unwrap_or(0)
    }

    pub(super) fn spend_cursor_for_level(&self, level: &str) -> (Arc<Mutex<BTreeSet<u64>>>, u64) {
        let mut guard = self.lock_inner();
        let high_water = guard.spend_watermarks.get(level).copied().unwrap_or(0);
        if !guard.spend_billed_by_level.contains_key(level)
            && guard.spend_billed_by_level.len() >= MAX_SPEND_WATERMARK_LEVELS
            && let Some(oldest_key) = guard.spend_billed_by_level.keys().next().cloned()
        {
            guard.spend_billed_by_level.remove(&oldest_key);
        }
        let billed = guard
            .spend_billed_by_level
            .entry(level.to_owned())
            .or_insert_with(|| Arc::new(Mutex::new(BTreeSet::new())))
            .clone();
        (billed, high_water)
    }

    pub(super) fn advance_spend_watermark(
        &self,
        level: &str,
        new_id: u64,
    ) -> Option<BTreeMap<String, u64>> {
        let mut guard = self.lock_inner();
        let current = guard.spend_watermarks.get(level).copied().unwrap_or(0);
        if new_id <= current {
            return None;
        }
        if !guard.spend_watermarks.contains_key(level)
            && guard.spend_watermarks.len() >= MAX_SPEND_WATERMARK_LEVELS
            && let Some(oldest_key) = guard.spend_watermarks.keys().next().cloned()
        {
            guard.spend_watermarks.remove(&oldest_key);
        }
        guard.spend_watermarks.insert(level.to_owned(), new_id);
        Some(guard.spend_watermarks.clone())
    }

    /// Returns the active HMAC seat-grant secret shared with `df-battle-host`.
    pub fn seat_secret(&self) -> &str {
        self.seat_secret.as_str()
    }

    /// Mints a signed `x-dungeonflux-battle-seat-grant` token valid for `ttl_ms` milliseconds,
    /// strictly bound to the active battle's level. Returns `None` when no battle is active.
    pub fn mint_seat_grant(&self, seat: u64, hero: &str, ttl_ms: u64) -> Option<String> {
        let level = {
            let guard = self.inner.lock().ok()?;
            guard.active.as_ref()?.battle.level.clone()
        };
        self.mint_seat_grant_for_level(seat, hero, &level, ttl_ms)
    }

    /// Mints a signed `x-dungeonflux-battle-seat-grant` token valid for `ttl_ms` milliseconds,
    /// bound to an explicit battle `level` (used by active sessions and dev Playground battle
    /// fixture previews).
    pub fn mint_seat_grant_for_level(
        &self,
        seat: u64,
        hero: &str,
        level: &str,
        ttl_ms: u64,
    ) -> Option<String> {
        let exp_ms = now_epoch_ms().saturating_add(ttl_ms);
        mint_battle_seat_grant(self.seat_secret.as_str(), seat, hero, level, exp_ms)
    }

    /// Returns the active battle tailored for `seat` (with its assigned hero `actor_id`), if any.
    pub fn battle_for_seat(&self, seat: u64) -> Option<ActiveBattle> {
        let guard = self.inner.lock().ok()?;
        let active = guard.active.as_ref()?;
        let mut battle = active.battle.clone();
        battle.actor_id = active.seat_actors.get(&seat).cloned();
        Some(battle)
    }

    /// Removes `seat` from the active battle's seat-to-hero mapping, if a battle is active.
    pub fn remove_seat(&self, seat: u64) -> Option<String> {
        let mut guard = self.lock_inner();
        guard.active.as_mut()?.seat_actors.remove(&seat)
    }

    /// Returns the internal upstream `df-battle` URL for server-to-server HTTP/WS proxying.
    pub fn upstream_url(&self) -> String {
        if let Ok(guard) = self.inner.lock()
            && let Some(active) = guard.active.as_ref()
        {
            return active.upstream_url.clone();
        }
        resolve_battle_url(None)
    }

    /// Snapshot of current and last-completed battle state.
    pub fn status(&self) -> BattleStatusReply {
        let guard = self.lock_inner();
        BattleStatusReply {
            active: guard.active.is_some(),
            battle: guard.active.as_ref().map(|a| a.battle.clone()),
            seat_actors: guard
                .active
                .as_ref()
                .map(|a| a.seat_actors.clone())
                .unwrap_or_default(),
            last_result: guard.last_result.clone(),
        }
    }

    /// Whether a 3D tactical battle is already active or currently launching.
    pub fn is_active_or_launching(&self) -> bool {
        let guard = self.lock_inner();
        guard.active.is_some() || guard.launching
    }

    /// Configures a mock loopback `df-battle` base URL for unit tests without mutating env vars.
    #[cfg(test)]
    pub(crate) fn set_test_upstream_url(&self, url: String) {
        let mut guard = self.lock_inner();
        guard.test_upstream_url = Some(url);
    }

    #[cfg(test)]
    pub(super) fn test_upstream_url(&self) -> Option<String> {
        let guard = self.lock_inner();
        guard.test_upstream_url.clone()
    }

    /// Attaches a live view-backed battle session (such as the Playground `battle_scene.json` or
    /// a Lua `battle_view.spawn` call) so every seated player's phone receives `active_battle`,
    /// mounts the `df-battle-hand` controller, and passes per-seat hero ownership checks.
    pub fn attach_view_session(
        &self,
        battle: ActiveBattle,
        upstream_url: String,
        seat_actors: BTreeMap<u64, String>,
    ) {
        let (billed_spend_ids, _) = self.spend_cursor_for_level(&battle.level);
        let mut guard = self.lock_inner();
        guard.active = Some(ActiveSession {
            battle,
            upstream_url,
            seat_actors,
            billed_spend_ids,
        });
    }

    /// Detaches an active view-backed battle session so every connected phone returns cleanly to
    /// tabletop controls. Returns `true` if a session was active.
    pub fn detach_view_session(&self) -> bool {
        let mut guard = self.lock_inner();
        if let Some(handle) = guard.watcher.take() {
            handle.abort();
        }
        guard.active.take().is_some()
    }

    /// Installs an active battle session with `seat_actors` for unit tests.
    #[cfg(test)]
    pub(crate) fn set_test_active(&self, seat_actors: BTreeMap<u64, String>) {
        self.set_test_active_url(DEFAULT_BATTLE_URL.to_owned(), seat_actors);
    }

    /// Installs an active battle session with a custom loopback `upstream_url` for unit tests.
    #[cfg(test)]
    pub(crate) fn set_test_active_url(
        &self,
        upstream_url: String,
        seat_actors: BTreeMap<u64, String>,
    ) {
        self.set_test_active_level_url("church", upstream_url, seat_actors);
    }

    /// Installs an active battle session on `level` with a custom loopback `upstream_url` for
    /// unit tests.
    #[cfg(test)]
    pub(crate) fn set_test_active_level_url(
        &self,
        level: &str,
        upstream_url: String,
        seat_actors: BTreeMap<u64, String>,
    ) {
        let (billed_spend_ids, _) = self.spend_cursor_for_level(level);
        let mut guard = self.lock_inner();
        guard.active = Some(ActiveSession {
            battle: ActiveBattle {
                level: level.to_owned(),
                title: level.to_owned(),
                battle_url: String::new(),
                actor_id: None,
                encounter_id: None,
                ..ActiveBattle::default()
            },
            upstream_url,
            seat_actors,
            billed_spend_ids,
        });
    }

    /// Clears any active test battle session for unit tests.
    #[cfg(test)]
    pub(crate) fn clear_test_active(&self) {
        let mut guard = self.lock_inner();
        guard.active = None;
    }
}

/// Resolves the `df-battle` base URL from `override_url`, `DF_BATTLE_URL`, or default.
///
/// Only loopback `http://` URLs without whitespace or control characters are accepted; invalid or
/// non-loopback values fall back to [`DEFAULT_BATTLE_URL`].
pub fn resolve_battle_url(override_url: Option<&str>) -> String {
    if let Some(url) = override_url.filter(|s| !s.is_empty()) {
        if parse_http_host_port(url).is_ok() {
            return url.trim_end_matches('/').to_owned();
        }
        return DEFAULT_BATTLE_URL.to_owned();
    }
    std::env::var("DF_BATTLE_URL")
        .ok()
        .filter(|s| !s.is_empty())
        .filter(|s| parse_http_host_port(s).is_ok())
        .map(|s| s.trim_end_matches('/').to_owned())
        .unwrap_or_else(|| DEFAULT_BATTLE_URL.to_owned())
}

pub(super) fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Dev HTTP routes for launching, checking, and closing live 3D battles.
pub fn routes(state: Arc<AppState>) -> Router {
    Router::new()
        .route(BATTLE_LAUNCH_PATH, post(post_launch))
        .route(BATTLE_STATUS_PATH, get(get_status))
        .route(BATTLE_FINISH_PATH, post(post_finish))
        .with_state(state)
}

async fn post_launch(
    State(app): State<Arc<AppState>>,
    Json(request): Json<LaunchBattleRequest>,
) -> Response {
    match launch_battle(&app, request).await {
        Ok(reply) => (StatusCode::OK, Json(reply)).into_response(),
        Err(error) => {
            let status = match &error {
                BattleSessionError::EmptyLevel | BattleSessionError::InvalidUrl(_) => {
                    StatusCode::BAD_REQUEST
                }
                BattleSessionError::AlreadyActive => StatusCode::CONFLICT,
                _ => StatusCode::BAD_GATEWAY,
            };
            (
                status,
                Json(serde_json::json!({ "error": error.to_string() })),
            )
                .into_response()
        }
    }
}

async fn get_status(State(app): State<Arc<AppState>>) -> Response {
    (StatusCode::OK, Json(app.battle_session().status())).into_response()
}

async fn post_finish(State(app): State<Arc<AppState>>) -> Response {
    let reply = finish_battle(&app, None).await;
    (StatusCode::OK, Json(reply)).into_response()
}
