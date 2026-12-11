//! Live Tabletop -> 3D Battle -> Tabletop session bridge.
//!
//! Launches a preset encounter on the running `df-battle` host (`DF_BATTLE_URL`, defaulting to
//! `http://127.0.0.1:7892`), overlays the 3D Gaussian-splat WebGPU battlefield on the shared TV
//! (`SceneChange::ActiveBattle`) and `df-battle-hand` on every seated player's phone
//! (`SeatView::active_battle`), polls the battle until `phase == "ended"`, records the outcome
//! back into `persona/story.json`, and tears down the overlays so tabletop play resumes seamlessly.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::task::AbortHandle;
use zeroize::Zeroizing;

use df_battle_script::HeroBattleState;
use df_commerce::margin::ModelKind;
use df_playground::overlay::{ActiveBattle, Edit, Glyph};
use df_playground::scene::SceneChange;

use crate::battle_bridge::{
    BagSyncResources, TabletopHeroSync, extract_bag_resources, hero_state_from_tabletop,
    inventory_consumptions_from_battle, vitals_changes_from_battle,
};
use crate::spend::SpendCharge;
use crate::state::AppState;
use crate::world::inventory::{InventoryChange, InventoryError};

/// Default base URL for the local `df-battle` server when `DF_BATTLE_URL` is unset.
pub const DEFAULT_BATTLE_URL: &str = "http://127.0.0.1:7892";
/// Shared HMAC secret env var used to sign per-seat battle grants between `df-table-host` and
/// `df-battle-host` (64-char hex of 32 CSPRNG bytes if unset).
pub const BATTLE_SEAT_SECRET_ENV: &str = "DF_BATTLE_SEAT_SECRET";
/// Header carrying a server-minted HMAC-SHA256 battle seat grant to upstream `df-battle-host`.
pub const BATTLE_SEAT_GRANT_HEADER: &str = "x-dungeonflux-battle-seat-grant";
/// Role marker in the `<hero>` slot authorizing host-only routes (such as gauntlet wave advance)
/// and telemetry routes on `df-battle-host`, never hero hand control.
pub const BATTLE_ROLE_HOST: &str = "*host";
/// Role marker in the `<hero>` slot authorizing TV display routes (telemetry logs, battle reads,
/// and `/battle/grpc` `WatchBattle`) on `df-battle-host`, never host routes or hero hand control.
pub const BATTLE_ROLE_DISPLAY: &str = "*display";
/// Role marker in the `<hero>` slot authorizing seated phones without an active hero mapping on
/// telemetry logs and battle read routes (never `*display` privilege to cancel TV opening holds).
pub const BATTLE_ROLE_SEAT: &str = "*seat";
/// Wildcard level marker permitted only for role grants (`*host`, `*display`, `*seat`) when no
/// specific battle level is active; player hero grants must always bind an exact level id.
pub const BATTLE_LEVEL_WILDCARD: &str = "*";
const BATTLE_SEAT_GRANT_TAG: &str = "DFBATTLEG2";
const MIN_BATTLE_SEAT_SECRET_LEN: usize = 16;
/// Route to launch a 3D tactical battle from the tabletop.
pub const BATTLE_LAUNCH_PATH: &str = "/dev/battle/launch";
/// Route to inspect the active or most recently completed battle.
pub const BATTLE_STATUS_PATH: &str = "/dev/battle/status";
/// Route to manually close/abort an active battle overlay and return to the tabletop.
pub const BATTLE_FINISH_PATH: &str = "/dev/battle/finish";
/// Default 3D battlefield level id for the Church arena (`"church"`).
pub const CHURCH_LEVEL_ID: &str = "34eb266d";
/// 3D battlefield level id for the Barn arena (`"barn"`).
pub const BARN_LEVEL_ID: &str = "58d333ae";
/// Default encounter preset key forwarded to `df-battle-host` when none is supplied.
pub const DEFAULT_BATTLE_PRESET: &str = "bandit_captain";
/// Default banner title for an instant tactical skirmish.
pub const DEFAULT_BATTLE_TITLE: &str = "Tactical Skirmish";

const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
const WATCH_POLL_INTERVAL: Duration = Duration::from_millis(500);
const MAX_HTTP_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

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
struct ActiveSession {
    battle: ActiveBattle,
    upstream_url: String,
    seat_actors: BTreeMap<u64, String>,
    billed_spend_ids: Arc<Mutex<BTreeSet<u64>>>,
}

#[derive(Default)]
struct Inner {
    active: Option<ActiveSession>,
    launching: bool,
    #[cfg(test)]
    test_upstream_url: Option<String>,
    last_result: Option<BattleSummary>,
    watcher: Option<AbortHandle>,
    spend_drainer: Option<AbortHandle>,
}

/// Shared battle-bridge state owned by [`AppState`]. Aborts any running watcher on drop.
pub struct BattleSession {
    inner: Mutex<Inner>,
    seat_secret: Zeroizing<String>,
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

fn is_valid_battle_hero(hero: &str) -> bool {
    !hero.is_empty()
        && !hero
            .chars()
            .any(|ch| ch == '.' || ch == '\0' || ch.is_whitespace() || ch.is_control())
}

fn is_valid_battle_level(level: &str) -> bool {
    !level.is_empty()
        && !level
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
        || !is_valid_battle_hero(hero)
        || !is_valid_battle_level(level)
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
        || !is_valid_battle_hero(hero)
        || !is_valid_battle_level(level)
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
        }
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
        let exp_ms = now_epoch_ms().saturating_add(ttl_ms);
        mint_battle_seat_grant(self.seat_secret.as_str(), seat, hero, &level, exp_ms)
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
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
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
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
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
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.active.is_some() || guard.launching
    }

    /// Configures a mock loopback `df-battle` base URL for unit tests without mutating env vars.
    #[cfg(test)]
    pub(crate) fn set_test_upstream_url(&self, url: String) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.test_upstream_url = Some(url);
    }

    #[cfg(test)]
    fn test_upstream_url(&self) -> Option<String> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.test_upstream_url.clone()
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
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.active = Some(ActiveSession {
            battle: ActiveBattle {
                level: level.to_owned(),
                title: level.to_owned(),
                battle_url: String::new(),
                actor_id: None,
                encounter_id: None,
            },
            upstream_url,
            seat_actors,
            billed_spend_ids: Arc::new(Mutex::new(BTreeSet::new())),
        });
    }

    /// Clears any active test battle session for unit tests.
    #[cfg(test)]
    pub(crate) fn clear_test_active(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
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

#[derive(Debug, Clone)]
struct TrackedHeroSync {
    hero_num: u64,
    hero_id: String,
    bag_before: Option<BagSyncResources>,
}

fn parse_hero_numeric_id(hero_id: &str) -> Option<u64> {
    hero_id.strip_prefix("hero-")?.parse::<u64>().ok()
}

/// Hydrates live tabletop [`HeroVitals`] and [`BagView`] for `hero_id` into a [`HeroBattleState`]
/// payload plus tracking metadata for post-battle write-back.
async fn hydrate_hero_sync(
    app: &AppState,
    hero_id: &str,
) -> Option<(HeroBattleState, TrackedHeroSync)> {
    let hero_num = parse_hero_numeric_id(hero_id)?;
    let vitals = crate::creation::hero_vitals(app, hero_num)
        .await
        .ok()
        .flatten()?;
    let bag_before = match crate::world::inventory::bag_view(app, hero_id).await {
        Ok(bag) => {
            let items = crate::world::inventory::inventory_of(app, hero_id);
            Some(extract_bag_resources(&bag, &items))
        }
        Err(_) => None,
    };
    let (ammunition, material_components) = match &bag_before {
        Some(res) => (
            res.ammunition.clone(),
            Some(res.material_components.clone()),
        ),
        None => (BTreeMap::new(), Some(BTreeMap::new())),
    };
    let sync = TabletopHeroSync {
        hero_id: hero_id.to_owned(),
        vitals,
        ammunition,
        material_components,
    };
    let state = hero_state_from_tabletop(&sync);
    Some((
        state,
        TrackedHeroSync {
            hero_num,
            hero_id: hero_id.to_owned(),
            bag_before,
        },
    ))
}

/// Applies post-battle [`HeroBattleState`] deltas (HP, Temporary HP, spell/Pact slots, Exhaustion,
/// Concentration, ammunition, and consumed costly materials) back to tabletop vitals and
/// inventories via `creation::apply_vitals` and `world::inventory`.
async fn sync_battle_results_to_tabletop(
    app: &AppState,
    tracked: &[TrackedHeroSync],
    final_states: &[HeroBattleState],
) {
    for hero in tracked {
        let Some(after) = final_states.iter().find(|s| s.hero_id == hero.hero_id) else {
            continue;
        };
        if let Ok(Some(before_vitals)) = crate::creation::hero_vitals(app, hero.hero_num).await {
            for change in vitals_changes_from_battle(&before_vitals, after) {
                let _ = crate::creation::apply_vitals(app, hero.hero_num, change).await;
            }
        }
        if let Some(bag_before) = &hero.bag_before {
            let consumptions = inventory_consumptions_from_battle(bag_before, after);
            for (item, count) in consumptions {
                let consume = InventoryChange::Consume {
                    item: item.clone(),
                    count,
                    why: "expended in tactical battle".to_owned(),
                };
                if let Err(InventoryError::KeptItem { .. }) =
                    crate::world::inventory::change_own(app, &hero.hero_id, consume, (None, None))
                {
                    let remove = InventoryChange::Remove {
                        item,
                        count,
                        why: "expended in tactical battle".to_owned(),
                    };
                    let _ = crate::world::inventory::change_own(
                        app,
                        &hero.hero_id,
                        remove,
                        (None, None),
                    );
                }
            }
        }
    }
}

fn host_grant_header(app: &AppState, level: &str) -> Option<String> {
    mint_battle_seat_grant(
        app.battle_session().seat_secret(),
        1,
        BATTLE_ROLE_HOST,
        level,
        now_epoch_ms().saturating_add(30_000),
    )
}

fn format_battle_chronicle_beat(summary: &BattleSummary) -> String {
    let headline = match summary.winner.as_deref() {
        Some("heroes") => "Victory!",
        Some("enemies") => "Defeat",
        _ => "Draw",
    };
    let round_word = if summary.rounds == 1 {
        "round"
    } else {
        "rounds"
    };
    if summary.hero_hp.is_empty() {
        format!(
            "Battle ended ({headline}) after {} {round_word}.",
            summary.rounds
        )
    } else {
        let hp_list = summary
            .hero_hp
            .iter()
            .map(|hero| format!("{} {}/{} HP", hero.name, hero.hit_points, hero.maximum))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "Battle ended ({headline}) after {} {round_word} — {hp_list}.",
            summary.rounds
        )
    }
}

/// Launches a live 3D battle on `df-battle`, switches TV and all seated phones into battle mode,
/// and spawns a bounded watcher that returns the party to the tabletop when combat ends.
pub async fn launch_battle(
    app: &Arc<AppState>,
    request: LaunchBattleRequest,
) -> Result<BattleStatusReply, BattleSessionError> {
    let level = request.level.trim().to_owned();
    if level.is_empty() {
        return Err(BattleSessionError::EmptyLevel);
    }
    let battle_url = match request.battle_url.as_deref() {
        Some(override_url) if !override_url.is_empty() => {
            parse_http_host_port(override_url)?;
            override_url.trim_end_matches('/').to_owned()
        }
        _ => {
            #[cfg(test)]
            let test_override = app.battle_session().test_upstream_url();
            #[cfg(not(test))]
            let test_override: Option<String> = None;
            let resolved = resolve_battle_url(test_override.as_deref());
            parse_http_host_port(&resolved)?;
            resolved
        }
    };
    let title = request
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| humanize_level(&level));

    // Resolve a CounterSplat level id on df-battle (either an exact level id or the default level).
    let (levels_status, levels_body) =
        http_request(&battle_url, "GET", "/battle/levels.json").await?;
    if !(200..300).contains(&levels_status) {
        return Err(BattleSessionError::HttpStatus {
            status: levels_status,
            detail: levels_body,
        });
    }
    let catalog: LevelsCatalog = serde_json::from_str(&levels_body)
        .map_err(|error| BattleSessionError::BadPayload(error.to_string()))?;
    let resolved_level = if catalog.levels.iter().any(|entry| entry.id == level) {
        level.clone()
    } else {
        catalog
            .levels
            .first()
            .map(|entry| entry.id.clone())
            .ok_or_else(|| BattleSessionError::BadPayload("df-battle has no levels".to_owned()))?
    };

    // Gather live seated tabletop heroes (1-6) so df-battle spawns the real party with exact
    // stats, classes, weapons, spells, and live tabletop vitals/inventory resources.
    let mut party_sheets: Vec<serde_json::Value> = Vec::new();
    let mut seated_hero_ids: BTreeMap<u64, String> = BTreeMap::new();
    let mut initial_hero_states: Vec<HeroBattleState> = Vec::new();
    let mut tracked_heroes: Vec<TrackedHeroSync> = Vec::new();
    for seat in 1..=6_u64 {
        if let Ok(sheet) = crate::creation::sheet_file(app, seat).await {
            if let Some(hero_id) = sheet.get("id").and_then(serde_json::Value::as_str) {
                seated_hero_ids.insert(seat, hero_id.to_owned());
                if let Some((battle_state, tracked)) = hydrate_hero_sync(app, hero_id).await {
                    initial_hero_states.push(battle_state);
                    tracked_heroes.push(tracked);
                }
            }
            party_sheets.push(sheet);
        }
    }
    let mut claimed_heroes: Vec<String> = Vec::new();
    for hero_id in seated_hero_ids.values() {
        if !claimed_heroes.contains(hero_id) {
            claimed_heroes.push(hero_id.clone());
        }
    }
    let preset_override = request
        .preset
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| (resolved_level != level).then(|| level.clone()));

    // Launch/reset the level on df-battle with a signed `*host` grant so combat always starts
    // fresh at Round 1 with the live party, hydrated HeroBattleState resources (HP, spell slots,
    // ammo, Exhaustion, Concentration, and costly materials), and pre-claimed seated heroes. Falls
    // back to legacy `/dev/battle/reset` when talking to an older dev host or mock server.
    let reset_payload = if !party_sheets.is_empty()
        || preset_override.is_some()
        || !initial_hero_states.is_empty()
        || !claimed_heroes.is_empty()
    {
        let mut body = serde_json::Map::new();
        if let Some(preset) = preset_override {
            body.insert("preset".to_owned(), serde_json::Value::String(preset));
        }
        if !party_sheets.is_empty() {
            body.insert("party".to_owned(), serde_json::Value::Array(party_sheets));
        }
        if !initial_hero_states.is_empty()
            && let Ok(states_val) = serde_json::to_value(&initial_hero_states)
        {
            body.insert("hero_states".to_owned(), states_val);
        }
        if !claimed_heroes.is_empty() {
            body.insert(
                "claimed_heroes".to_owned(),
                serde_json::Value::Array(
                    claimed_heroes
                        .iter()
                        .cloned()
                        .map(serde_json::Value::String)
                        .collect(),
                ),
            );
        }
        Some(serde_json::to_vec(&serde_json::Value::Object(body)).unwrap_or_default())
    } else {
        None
    };
    let host_grant = host_grant_header(app, &resolved_level);
    let grant_header = host_grant
        .as_deref()
        .map(|token| (BATTLE_SEAT_GRANT_HEADER, token));
    let launch_path = format!("/battle/launch/{resolved_level}");
    let (mut launch_status, mut launch_body) = http_exchange(
        &battle_url,
        "POST",
        &launch_path,
        reset_payload.as_deref(),
        grant_header,
    )
    .await?;
    if matches!(launch_status, 404 | 405) {
        let reset_path = format!("/dev/battle/reset?level={resolved_level}");
        (launch_status, launch_body) = http_exchange(
            &battle_url,
            "POST",
            &reset_path,
            reset_payload.as_deref(),
            grant_header,
        )
        .await?;
    }
    if !(200..300).contains(&launch_status) {
        return Err(BattleSessionError::HttpStatus {
            status: launch_status,
            detail: launch_body,
        });
    }

    // Fetch initial BattleView to discover hero actor ids for seated players.
    let state_path = format!("/battle/state/{resolved_level}");
    let (state_status, state_body) =
        http_exchange(&battle_url, "GET", &state_path, None, grant_header).await?;
    if !(200..300).contains(&state_status) {
        return Err(BattleSessionError::HttpStatus {
            status: state_status,
            detail: state_body,
        });
    }
    let snapshot: BattleSnapshot = serde_json::from_str(&state_body)
        .map_err(|error| BattleSessionError::BadPayload(error.to_string()))?;

    let hero_actors: Vec<String> = snapshot
        .combatants
        .iter()
        .filter(|c| c.side == "heroes")
        .map(|c| c.id.clone())
        .collect();
    let seat_actors = if !seated_hero_ids.is_empty() {
        let mut mapped = BTreeMap::new();
        for (seat, hero_id) in &seated_hero_ids {
            if hero_actors.iter().any(|actor| actor == hero_id) {
                mapped.insert(*seat, hero_id.clone());
            }
        }
        if mapped.is_empty() {
            let seat_numbers: Vec<u64> = seated_hero_ids.keys().copied().collect();
            assign_seat_actors(&seat_numbers, &hero_actors)
        } else {
            mapped
        }
    } else {
        let seat_numbers: Vec<u64> = (1..=6).collect();
        assign_seat_actors(&seat_numbers, &hero_actors)
    };

    let tv_battle = ActiveBattle {
        level: resolved_level.clone(),
        title: title.clone(),
        // Empty URL instructs TV and phones to use same-origin proxied `/battle` and `/hand`
        // routes on `df-table`, so real LAN and HTTPS tunnel phones never reach `127.0.0.1:7892`.
        battle_url: String::new(),
        actor_id: None,
        encounter_id: request.encounter_id.clone(),
    };

    crate::playground::apply_scene_changes(
        app,
        vec![SceneChange::ActiveBattle {
            battle: tv_battle.clone(),
        }],
    )
    .await
    .map_err(|error| BattleSessionError::Scene(format!("{error:?}")))?;

    // Push the live session pool budget, enforcement state, and dynamic profit margin to
    // df-battle-host before combat starts so paid finisher/narration/music calls enforce the pool.
    push_battle_pool_budget(app, &battle_url, &resolved_level, None).await;

    let billed_spend_ids = Arc::new(Mutex::new(BTreeSet::new()));
    let app_for_watch = Arc::clone(app);
    let level_for_watch = resolved_level.clone();
    let url_for_watch = battle_url.clone();
    let encounter_for_watch = request.encounter_id.clone();
    let billed_for_watch = Arc::clone(&billed_spend_ids);
    let watch_handle = tokio::spawn(async move {
        watch_battle_until_end(
            app_for_watch,
            url_for_watch,
            level_for_watch,
            encounter_for_watch,
            tracked_heroes,
            billed_for_watch,
        )
        .await;
    })
    .abort_handle();

    {
        let mut guard = app
            .battle_session()
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(previous) = guard.watcher.take() {
            previous.abort();
        }
        guard.active = Some(ActiveSession {
            battle: tv_battle,
            upstream_url: battle_url.clone(),
            seat_actors: seat_actors.clone(),
            billed_spend_ids,
        });
        guard.watcher = Some(watch_handle);
    }

    app.announce_change();
    let claimed_label = if claimed_heroes.is_empty() {
        "-".to_owned()
    } else {
        claimed_heroes.join(",")
    };
    app.record_line_and_echo(format!(
        "BATTLE launched level={level} encounter={} url={battle_url} seats={} \
         claimed={claimed_label}",
        request.encounter_id.as_deref().unwrap_or("-"),
        seat_actors.len()
    ));

    Ok(app.battle_session().status())
}

/// Resolves an optional caller-supplied scene alias (`"church"`, `"barn"`, or a concrete level
/// id), encounter preset key, and banner title into a [`LaunchBattleRequest`].
///
/// Uses clean explicit defaults ([`CHURCH_LEVEL_ID`], [`DEFAULT_BATTLE_PRESET`],
/// [`DEFAULT_BATTLE_TITLE`]) with zero keyword/word-list matching on room prose.
pub fn resolve_quick_battle_request(
    scene: Option<&str>,
    preset: Option<&str>,
    title: Option<&str>,
) -> LaunchBattleRequest {
    let level = match scene.map(str::trim).filter(|s| !s.is_empty()) {
        Some("barn") => BARN_LEVEL_ID.to_owned(),
        Some("church") | None => CHURCH_LEVEL_ID.to_owned(),
        Some(other) => other.to_owned(),
    };
    let preset = preset
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_BATTLE_PRESET)
        .to_owned();
    let title = title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_BATTLE_TITLE)
        .to_owned();
    LaunchBattleRequest {
        level,
        title: Some(title),
        encounter_id: None,
        battle_url: None,
        preset: Some(preset),
    }
}

struct LaunchSlot<'a>(&'a BattleSession);

impl Drop for LaunchSlot<'_> {
    fn drop(&mut self) {
        let mut guard = self.0.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.launching = false;
    }
}

/// Launches a live 3D battle via [`resolve_quick_battle_request`] and [`launch_battle`],
/// refusing duplicate launches with [`BattleSessionError::AlreadyActive`] and optionally recording
/// an opening narration/transcript beat once the battle activates.
pub async fn launch_quick_battle(
    app: &Arc<AppState>,
    scene: Option<&str>,
    preset: Option<&str>,
    title: Option<&str>,
    opening_beat: Option<&str>,
) -> Result<BattleStatusReply, BattleSessionError> {
    {
        let mut guard = app
            .battle_session()
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.active.is_some() || guard.launching {
            return Err(BattleSessionError::AlreadyActive);
        }
        guard.launching = true;
    }
    let _slot = LaunchSlot(app.battle_session());
    let request = resolve_quick_battle_request(scene, preset, title);
    let reply = launch_battle(app, request).await?;
    if let Some(beat) = opening_beat.map(str::trim).filter(|s| !s.is_empty()) {
        app.seats().hear(None, beat);
        app.announce_change();
    }
    Ok(reply)
}

/// Ends or aborts any active battle overlay and returns TV + phones to the tabletop scene,
/// flushing completed battle spend and draining any in-flight paid battle jobs (such as a
/// last-foe finisher video) into the session pool ledger.
pub async fn finish_battle(
    app: &Arc<AppState>,
    summary: Option<BattleSummary>,
) -> BattleStatusReply {
    let active_for_spend = {
        let mut guard = app
            .battle_session()
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(handle) = guard.watcher.take() {
            handle.abort();
        }
        let taken = guard.active.take().map(|active| {
            (
                active.upstream_url,
                active.battle.level,
                active.billed_spend_ids,
            )
        });
        if let Some(result) = summary {
            guard.last_result = Some(result);
        }
        taken
    };
    let _ =
        crate::playground::apply_scene_changes(app, vec![SceneChange::ClearActiveBattle {}]).await;
    if let Some((battle_url, level, billed_ids)) = active_for_spend {
        let (_, pending) = sync_battle_spend_shared(app, &battle_url, &level, &billed_ids).await;
        if pending > 0 {
            spawn_post_battle_spend_drainer(app, battle_url, level, billed_ids);
        }
    }
    app.battle_session().status()
}

async fn fetch_final_hero_states(
    app: &AppState,
    battle_url: &str,
    level: &str,
) -> Vec<HeroBattleState> {
    let host_grant = host_grant_header(app, level);
    let grant_header = host_grant
        .as_deref()
        .map(|token| (BATTLE_SEAT_GRANT_HEADER, token));
    for path in [
        format!("/battle/hero-states/{level}"),
        format!("/dev/battle/hero-states/{level}"),
    ] {
        if let Ok((status, body)) =
            http_exchange(battle_url, "GET", &path, None, grant_header).await
            && (200..300).contains(&status)
            && let Ok(parsed) = serde_json::from_str::<BattleHeroStatesPayload>(&body)
        {
            return parsed.hero_states;
        }
    }
    Vec::new()
}

/// Interval between post-battle spend drain polls when a last-foe finisher or narration clip is
/// still in flight after combat ends.
const POST_BATTLE_SPEND_DRAIN_INTERVAL: Duration = Duration::from_secs(2);
/// Maximum post-battle spend drain polls (`90 * 2s = 180s`, covering a full Fal finisher deadline).
const POST_BATTLE_SPEND_DRAIN_TICKS: usize = 90;

/// Pushes the live customer session pool balance, enforcement state, and dynamic profit margin to
/// `df-battle-host` via `POST /battle/pool/{level}` with a signed `*host` grant so battle AI calls
/// refuse pre-call when the pool is exhausted.
pub(crate) async fn push_battle_pool_budget(
    app: &AppState,
    battle_url: &str,
    level: &str,
    synced_through_id: Option<u64>,
) {
    let summary = app.spend().summary();
    let deficit = app.spend().pool_deficit_micro_usd();
    let reserved = app.spend().reserved_micro_usd();
    let available_micro_usd = if deficit > 0 {
        0
    } else {
        summary.pool_balance_micro_usd.saturating_sub(reserved)
    };
    let payload = BattlePoolBudgetPayload {
        enforced: summary.enforced,
        available_micro_usd,
        profit_margin_bps: Some(summary.profit_margin_bps),
        synced_through_id,
    };
    let Ok(body) = serde_json::to_vec(&payload) else {
        return;
    };
    let grant = mint_battle_seat_grant(
        app.battle_session().seat_secret(),
        1,
        BATTLE_ROLE_HOST,
        level,
        now_epoch_ms().saturating_add(30_000),
    );
    let path = format!("/battle/pool/{level}");
    let header = grant
        .as_deref()
        .map(|token| (BATTLE_SEAT_GRANT_HEADER, token));
    let _ = http_exchange(battle_url, "POST", &path, Some(&body), header).await;
}

/// Polls `GET /battle/spend/{level}` on `df-battle-host` with a signed `*host` grant and deducts
/// any newly completed paid battle AI charges (finisher video, narration LLM & TTS, battle music)
/// from the customer session pool ledger.
///
/// Idempotent across repeated calls sharing `billed_ids`: each record `id` is billed at most once
/// at the actual model that executed plus the live profit margin.
#[cfg(test)]
pub(crate) async fn sync_battle_video_spend(
    app: &AppState,
    battle_url: &str,
    level: &str,
    billed_ids: &mut BTreeSet<u64>,
) -> usize {
    sync_battle_spend_with_pending(app, battle_url, level, billed_ids)
        .await
        .0
}

/// Like [`sync_battle_video_spend`], also returning `pending_count` (in-flight paid battle AI
/// jobs still running on `df-battle-host`) and refreshing `df-battle-host`'s synced pool budget.
pub(crate) async fn sync_battle_spend_with_pending(
    app: &AppState,
    battle_url: &str,
    level: &str,
    billed_ids: &mut BTreeSet<u64>,
) -> (usize, usize) {
    let grant = mint_battle_seat_grant(
        app.battle_session().seat_secret(),
        1,
        BATTLE_ROLE_HOST,
        level,
        now_epoch_ms().saturating_add(30_000),
    );
    let path = format!("/battle/spend/{level}");
    let header = grant
        .as_deref()
        .map(|token| (BATTLE_SEAT_GRANT_HEADER, token));
    let Ok((status, body)) = http_exchange(battle_url, "GET", &path, None, header).await else {
        return (0, 0);
    };
    if !(200..300).contains(&status) {
        return (0, 0);
    }
    let Ok(payload) = serde_json::from_str::<BattleSpendPayload>(&body) else {
        return (0, 0);
    };
    let mut billed_count = 0usize;
    let mut highest_seen_id = billed_ids.iter().next_back().copied();
    for item in payload.records {
        highest_seen_id = Some(highest_seen_id.map_or(item.id, |prev| prev.max(item.id)));
        if !billed_ids.insert(item.id) {
            continue;
        }
        if item.supplier_micro_usd == 0 {
            continue;
        }
        let (entry, remaining) = app.spend().record_call(SpendCharge {
            kind: item.kind,
            provider: item.provider,
            model: item.model,
            supplier_micro_usd: item.supplier_micro_usd,
            seat: None,
        });
        billed_count += 1;
        app.record_line_and_echo(format!(
            "BATTLE spend_billed level={level} id={} kind={} tier={} model={} fallback_from={} \
             supplier_micro_usd={} margin_bps={} billed_micro_usd={} pool_balance_micro_usd={}",
            item.id,
            entry.kind.key(),
            item.tier,
            entry.model,
            item.fallback_from.as_deref().unwrap_or("none"),
            entry.supplier_micro_usd,
            entry.margin_bps,
            entry.billed_micro_usd,
            remaining,
        ));
    }
    push_battle_pool_budget(app, battle_url, level, highest_seen_id).await;
    (billed_count, payload.pending_count)
}

async fn sync_battle_spend_shared(
    app: &AppState,
    battle_url: &str,
    level: &str,
    billed_ids: &Arc<Mutex<BTreeSet<u64>>>,
) -> (usize, usize) {
    let mut snapshot_ids = billed_ids.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let result = sync_battle_spend_with_pending(app, battle_url, level, &mut snapshot_ids).await;
    let mut guard = billed_ids.lock().unwrap_or_else(|e| e.into_inner());
    guard.extend(snapshot_ids);
    result
}

fn spawn_post_battle_spend_drainer(
    app: &Arc<AppState>,
    battle_url: String,
    level: String,
    billed_ids: Arc<Mutex<BTreeSet<u64>>>,
) {
    let app_drain = Arc::clone(app);
    let handle = tokio::spawn(async move {
        for _ in 0..POST_BATTLE_SPEND_DRAIN_TICKS {
            tokio::time::sleep(POST_BATTLE_SPEND_DRAIN_INTERVAL).await;
            let (_, pending) =
                sync_battle_spend_shared(&app_drain, &battle_url, &level, &billed_ids).await;
            if pending == 0 {
                break;
            }
        }
    })
    .abort_handle();
    let mut guard = app
        .battle_session()
        .inner
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(previous) = guard.spend_drainer.replace(handle) {
        previous.abort();
    }
}

async fn watch_battle_until_end(
    app: Arc<AppState>,
    battle_url: String,
    level: String,
    encounter_id: Option<String>,
    tracked_heroes: Vec<TrackedHeroSync>,
    billed_ids: Arc<Mutex<BTreeSet<u64>>>,
) {
    let state_path = format!("/battle/state/{level}");
    let mut poll_ticks = 0u64;
    loop {
        tokio::time::sleep(WATCH_POLL_INTERVAL).await;
        poll_ticks = poll_ticks.saturating_add(1);
        if poll_ticks.is_multiple_of(4) {
            let _ = sync_battle_spend_shared(&app, &battle_url, &level, &billed_ids).await;
        }
        let poll_grant = host_grant_header(&app, &level);
        let poll_header = poll_grant
            .as_deref()
            .map(|token| (BATTLE_SEAT_GRANT_HEADER, token));
        let Ok((status, body)) =
            http_exchange(&battle_url, "GET", &state_path, None, poll_header).await
        else {
            continue;
        };
        if !(200..300).contains(&status) {
            continue;
        }
        let Ok(snapshot) = serde_json::from_str::<BattleSnapshot>(&body) else {
            continue;
        };
        if snapshot.phase != "ended" {
            continue;
        }
        let (_, pending_at_end) =
            sync_battle_spend_shared(&app, &battle_url, &level, &billed_ids).await;
        if !tracked_heroes.is_empty() {
            let final_states = fetch_final_hero_states(&app, &battle_url, &level).await;
            if !final_states.is_empty() {
                sync_battle_results_to_tabletop(&app, &tracked_heroes, &final_states).await;
            }
        }
        let outcome = match snapshot.winner.as_deref() {
            Some("heroes") => "won".to_owned(),
            Some("enemies") => "lost".to_owned(),
            Some(other) => other.to_owned(),
            None => "ended".to_owned(),
        };
        let hero_hp: Vec<HeroBattleHp> = snapshot
            .combatants
            .into_iter()
            .filter(|c| c.side == "heroes")
            .map(|c| HeroBattleHp {
                id: c.id,
                name: c.name,
                hit_points: c.hit_points,
                maximum: c.maximum,
            })
            .collect();
        let summary = BattleSummary {
            level: level.clone(),
            encounter_id: encounter_id.clone(),
            outcome: outcome.clone(),
            winner: snapshot.winner,
            rounds: snapshot.round,
            hero_hp,
            finished_at_ms: now_epoch_ms(),
        };
        let chronicle_beat = format_battle_chronicle_beat(&summary);

        // Mark encounter triggered in the stored story so it does not re-trigger.
        if let Some(enc_id) = encounter_id.as_deref() {
            let story_file = crate::persona::story::story_path(&app);
            let enc = enc_id.to_owned();
            let _ = crate::blocking::run_blocking(
                move || {
                    if let Ok(mut story) = crate::persona::story::read_story(&story_file) {
                        story.steering.mark_encounter_triggered(&enc);
                        let _ = crate::persona::story::write_story(&story_file, &story);
                    }
                    Ok::<_, ()>(())
                },
                (),
            )
            .await;
        }

        // Clear the active battle overlay on TV and phones and append the outcome chronicle beat
        // so both the Storyteller and players see the result on return to tabletop.
        {
            let mut guard = app
                .battle_session()
                .inner
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.watcher = None;
            guard.active = None;
            guard.last_result = Some(summary);
        }
        app.seats().hear(None, &chronicle_beat);
        let _ = crate::playground::apply_scene_changes(
            &app,
            vec![
                SceneChange::ClearActiveBattle {},
                SceneChange::Narration {
                    text: Some(chronicle_beat.clone()),
                    speaker: Edit::Set("Storyteller".to_owned()),
                    badge: Edit::Set(Glyph::Star),
                    continue_label: Edit::Keep,
                    voice: None,
                    placement: None,
                    progress: Edit::Keep,
                },
            ],
        )
        .await;
        app.schedule_dm_narration_clear_with_bytes(
            None,
            None,
            crate::persona::routes::rest_of_narration(&chronicle_beat),
        );
        app.record_line_and_echo(format!(
            "BATTLE finished level={level} encounter={} outcome={outcome} rounds={}",
            encounter_id.as_deref().unwrap_or("-"),
            snapshot.round
        ));
        if pending_at_end > 0 {
            spawn_post_battle_spend_drainer(&app, battle_url, level, billed_ids);
        }
        break;
    }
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

#[derive(Deserialize)]
struct LevelsCatalog {
    #[serde(default)]
    levels: Vec<LevelEntry>,
}

#[derive(Deserialize)]
struct LevelEntry {
    id: String,
}

#[derive(Deserialize)]
struct BattleSnapshot {
    #[serde(default)]
    round: u32,
    #[serde(default)]
    phase: String,
    #[serde(default)]
    winner: Option<String>,
    #[serde(default)]
    combatants: Vec<BattleCombatant>,
}

#[derive(Deserialize)]
struct BattleHeroStatesPayload {
    #[serde(default)]
    hero_states: Vec<HeroBattleState>,
}

#[derive(Serialize)]
struct BattlePoolBudgetPayload {
    enforced: bool,
    available_micro_usd: u64,
    profit_margin_bps: Option<u32>,
    synced_through_id: Option<u64>,
}

fn default_battle_spend_kind() -> ModelKind {
    ModelKind::Video
}

#[derive(Deserialize)]
struct BattleSpendPayload {
    #[serde(default)]
    records: Vec<BattleVideoSpendItem>,
    #[serde(default)]
    pending_count: usize,
}

#[derive(Deserialize)]
struct BattleVideoSpendItem {
    id: u64,
    #[serde(default = "default_battle_spend_kind")]
    kind: ModelKind,
    #[serde(default)]
    tier: String,
    #[serde(default)]
    provider: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    fallback_from: Option<String>,
    #[serde(default)]
    supplier_micro_usd: u64,
}

#[derive(Deserialize)]
struct BattleCombatant {
    id: String,
    name: String,
    side: String,
    #[serde(default)]
    hit_points: i64,
    #[serde(default)]
    maximum: i64,
}

fn assign_seat_actors(seats: &[u64], hero_actors: &[String]) -> BTreeMap<u64, String> {
    let mut map = BTreeMap::new();
    for (index, &seat) in seats.iter().enumerate() {
        if let Some(actor) = hero_actors.get(index).or_else(|| hero_actors.first()) {
            map.insert(seat, actor.clone());
        }
    }
    map
}

fn humanize_level(level: &str) -> String {
    let mut out = String::with_capacity(level.len());
    for (index, word) in level
        .split(['_', '-'])
        .filter(|w| !w.is_empty())
        .enumerate()
    {
        if index > 0 {
            out.push(' ');
        }
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    if out.is_empty() {
        "Tactical Battle".to_owned()
    } else {
        out
    }
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn is_loopback_host(host: &str) -> bool {
    host == "127.0.0.1"
        || host.eq_ignore_ascii_case("localhost")
        || host == "::1"
        || host == "[::1]"
}

pub(crate) fn parse_http_host_port(base_url: &str) -> Result<(String, u16), BattleSessionError> {
    let invalid = || BattleSessionError::InvalidUrl(base_url.to_owned());
    if base_url
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(invalid());
    }
    let rest = base_url.strip_prefix("http://").ok_or_else(invalid)?;
    let authority = rest.trim_end_matches('/');
    if authority.is_empty() || authority.contains(['/', '?', '#', '@']) {
        return Err(invalid());
    }
    if let Some(after_open) = authority.strip_prefix('[') {
        let (bracketed, after_close) = after_open.split_once(']').ok_or_else(invalid)?;
        if bracketed != "::1" {
            return Err(invalid());
        }
        let port = match after_close {
            "" => 80_u16,
            _ => after_close
                .strip_prefix(':')
                .and_then(|port_str| port_str.parse::<u16>().ok())
                .filter(|&port| port > 0)
                .ok_or_else(invalid)?,
        };
        return Ok(("[::1]".to_owned(), port));
    }
    if authority == "::1" {
        return Ok(("[::1]".to_owned(), 80));
    }
    let (host, port) = if let Some((host, port_str)) = authority.rsplit_once(':') {
        let port = port_str
            .parse::<u16>()
            .ok()
            .filter(|&port| port > 0)
            .ok_or_else(invalid)?;
        (host, port)
    } else {
        (authority, 80_u16)
    };
    if !is_loopback_host(host) {
        return Err(invalid());
    }
    Ok((host.to_ascii_lowercase(), port))
}

async fn http_request(
    base_url: &str,
    method: &str,
    path: &str,
) -> Result<(u16, String), BattleSessionError> {
    http_exchange(base_url, method, path, None, None).await
}

#[cfg(test)]
async fn http_post_json(
    base_url: &str,
    path: &str,
    body: &[u8],
) -> Result<(u16, String), BattleSessionError> {
    http_exchange(base_url, "POST", path, Some(body), None).await
}

async fn http_exchange(
    base_url: &str,
    method: &str,
    path: &str,
    json_body: Option<&[u8]>,
    extra_header: Option<(&str, &str)>,
) -> Result<(u16, String), BattleSessionError> {
    let (host, port) = parse_http_host_port(base_url)?;
    let addr = format!("{host}:{port}");
    let body_len = json_body.map_or(0, <[u8]>::len);
    let content_type = if json_body.is_some() {
        "Content-Type: application/json\r\n"
    } else {
        ""
    };
    let extra = match extra_header {
        Some((name, value)) => format!("{name}: {value}\r\n"),
        None => String::new(),
    };
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
         {extra}{content_type}Content-Length: {body_len}\r\n\r\n"
    );
    let fut = async {
        let mut stream = TcpStream::connect(&addr)
            .await
            .map_err(|error| BattleSessionError::Unreachable(format!("{addr}: {error}")))?;
        stream
            .write_all(request.as_bytes())
            .await
            .map_err(|error| BattleSessionError::Unreachable(error.to_string()))?;
        if let Some(bytes) = json_body
            && !bytes.is_empty()
        {
            stream
                .write_all(bytes)
                .await
                .map_err(|error| BattleSessionError::Unreachable(error.to_string()))?;
        }
        let mut raw = Vec::with_capacity(8192);
        let mut chunk = [0_u8; 4096];
        loop {
            let n = stream
                .read(&mut chunk)
                .await
                .map_err(|error| BattleSessionError::Unreachable(error.to_string()))?;
            if n == 0 {
                break;
            }
            if raw.len().saturating_add(n) > MAX_HTTP_RESPONSE_BYTES {
                return Err(BattleSessionError::BadPayload(
                    "response exceeded maximum size".to_owned(),
                ));
            }
            raw.extend_from_slice(&chunk[..n]);
        }
        parse_http_response(&raw)
    };
    tokio::time::timeout(HTTP_TIMEOUT, fut)
        .await
        .map_err(|_| BattleSessionError::Unreachable(format!("{addr}: timed out")))?
}

fn parse_http_response(raw: &[u8]) -> Result<(u16, String), BattleSessionError> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| BattleSessionError::BadPayload("missing HTTP header terminator".into()))?;
    let head = std::str::from_utf8(&raw[..split])
        .map_err(|error| BattleSessionError::BadPayload(error.to_string()))?;
    let status_line = head
        .lines()
        .next()
        .ok_or_else(|| BattleSessionError::BadPayload("empty HTTP status line".into()))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| BattleSessionError::BadPayload(format!("bad status line: {status_line}")))?;
    let is_chunked = head.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.starts_with("transfer-encoding:") && lower.contains("chunked")
    });
    let body_bytes = &raw[split + 4..];
    let decoded = if is_chunked {
        decode_chunked(body_bytes)?
    } else {
        body_bytes.to_vec()
    };
    let body = String::from_utf8(decoded)
        .map_err(|error| BattleSessionError::BadPayload(error.to_string()))?;
    Ok((status, body))
}

fn decode_chunked(mut data: &[u8]) -> Result<Vec<u8>, BattleSessionError> {
    let mut out = Vec::new();
    while let Some(pos) = data.windows(2).position(|w| w == b"\r\n") {
        let size_str = std::str::from_utf8(&data[..pos])
            .map_err(|e| BattleSessionError::BadPayload(e.to_string()))?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let size = usize::from_str_radix(size_str, 16)
            .map_err(|e| BattleSessionError::BadPayload(format!("bad chunk size: {e}")))?;
        data = &data[pos + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size {
            return Err(BattleSessionError::BadPayload("truncated chunk".into()));
        }
        out.extend_from_slice(&data[..size]);
        data = data.get(size + 2..).unwrap_or(&[]);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_host_port_and_humanizes_level() {
        assert_eq!(
            parse_http_host_port("http://127.0.0.1:7892").unwrap(),
            ("127.0.0.1".to_owned(), 7892)
        );
        assert_eq!(
            parse_http_host_port("http://localhost:7892/").unwrap(),
            ("localhost".to_owned(), 7892)
        );
        assert_eq!(
            parse_http_host_port("http://LOCALHOST").unwrap(),
            ("localhost".to_owned(), 80)
        );
        assert_eq!(
            parse_http_host_port("http://[::1]:7892").unwrap(),
            ("[::1]".to_owned(), 7892)
        );
        assert_eq!(
            parse_http_host_port("http://[::1]").unwrap(),
            ("[::1]".to_owned(), 80)
        );
        assert_eq!(
            parse_http_host_port("http://::1").unwrap(),
            ("[::1]".to_owned(), 80)
        );
        assert_eq!(
            humanize_level("bell_before_dusk_gate"),
            "Bell Before Dusk Gate"
        );
    }

    #[test]
    fn rejects_non_loopback_and_crlf_battle_urls() {
        for bad in [
            "http://169.254.169.254/latest/meta-data/",
            "http://169.254.169.254:80",
            "http://evil.example:7892",
            "http://10.0.0.1:7892",
            "http://0.0.0.0:7892",
            "http://[::2]:7892",
            "http://127.0.0.1@evil.example:7892",
            "http://127.0.0.1:7892\r\nX-Injected: 1",
            "http://127.0.0.1:7892\nGET /admin HTTP/1.1",
            "http://127.0.0.1:7892 /evil",
            " http://127.0.0.1:7892",
            "https://127.0.0.1:7892",
            "http://127.0.0.1:0",
            "http://127.0.0.1:7892/extra",
        ] {
            assert!(
                matches!(
                    parse_http_host_port(bad),
                    Err(BattleSessionError::InvalidUrl(_))
                ),
                "expected InvalidUrl for {bad:?}"
            );
            assert_eq!(
                resolve_battle_url(Some(bad)),
                DEFAULT_BATTLE_URL,
                "resolve_battle_url must ignore {bad:?}"
            );
        }
    }

    #[tokio::test]
    async fn launch_battle_rejects_non_loopback_and_crlf_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
                df_table::testkit::MARKER_KIND,
            ])),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        for bad in [
            "http://169.254.169.254:80",
            "http://127.0.0.1:7892\r\nEvil: 1",
        ] {
            let err = launch_battle(
                &state,
                LaunchBattleRequest {
                    level: "church".to_owned(),
                    title: None,
                    encounter_id: None,
                    battle_url: Some(bad.to_owned()),
                    preset: None,
                },
            )
            .await
            .unwrap_err();
            assert!(
                matches!(err, BattleSessionError::InvalidUrl(_)),
                "expected InvalidUrl for {bad:?}, got {err:?}"
            );
        }
    }

    #[test]
    fn assigns_seats_to_hero_actors_in_order() {
        let actors = vec!["brannoch".to_owned(), "mira".to_owned()];
        let map = assign_seat_actors(&[1, 2, 3], &actors);
        assert_eq!(map.get(&1).map(String::as_str), Some("brannoch"));
        assert_eq!(map.get(&2).map(String::as_str), Some("mira"));
        assert_eq!(map.get(&3).map(String::as_str), Some("brannoch"));
    }

    #[test]
    fn decodes_plain_and_chunked_http_responses() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(parse_http_response(plain).unwrap(), (200, "{}".to_owned()));
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n";
        assert_eq!(
            parse_http_response(chunked).unwrap(),
            (200, "{}".to_owned())
        );
    }

    #[test]
    fn battle_seat_grant_mints_and_verifies_hmac_and_rejects_tamper_or_expiry() {
        let session = BattleSession::new();
        assert!(
            session.seat_secret().len() >= MIN_BATTLE_SEAT_SECRET_LEN,
            "generated or configured secret must be >= 16 bytes"
        );

        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let token = mint_battle_seat_grant(secret, 2, "hero-brannoch", "church", 50_000).unwrap();
        assert!(token.starts_with("v2.2.hero-brannoch.church.50000."));

        // Valid before and at expiration.
        assert_eq!(
            verify_battle_seat_grant(secret, &token, 49_999),
            Some((2, "hero-brannoch".to_owned(), "church".to_owned()))
        );
        assert_eq!(
            verify_battle_seat_grant(secret, &token, 50_000),
            Some((2, "hero-brannoch".to_owned(), "church".to_owned()))
        );
        // Expired after exp_ms.
        assert_eq!(verify_battle_seat_grant(secret, &token, 50_001), None);
        // Wrong secret rejected.
        assert_eq!(
            verify_battle_seat_grant("ffffffffffffffffffffffffffffffff", &token, 40_000),
            None
        );
        // Tampered hero or tampered level rejected.
        let tampered = token.replace("hero-brannoch", "hero-mira");
        assert_eq!(verify_battle_seat_grant(secret, &tampered, 40_000), None);
        let tampered_level = token.replace("church", "crypt");
        assert_eq!(
            verify_battle_seat_grant(secret, &tampered_level, 40_000),
            None
        );
        // Legacy v1 tokens are rejected (no downgrade).
        assert_eq!(
            verify_battle_seat_grant(secret, "v1.2.hero-brannoch.50000.0000", 40_000),
            None
        );
        // Invalid hero/level with dot or wildcard level on player hero rejected at mint.
        assert_eq!(
            mint_battle_seat_grant(secret, 1, "bad.hero", "church", 50_000),
            None
        );
        assert_eq!(
            mint_battle_seat_grant(secret, 1, "hero-1", "bad.level", 50_000),
            None
        );
        assert_eq!(
            mint_battle_seat_grant(secret, 1, "hero-1", BATTLE_LEVEL_WILDCARD, 50_000),
            None
        );
        // Role grants: `*host` requires a real seat (>= 1), `*display` permits seat 0 or seated.
        let host_token =
            mint_battle_seat_grant(secret, 1, BATTLE_ROLE_HOST, BATTLE_LEVEL_WILDCARD, 50_000)
                .unwrap();
        assert_eq!(
            verify_battle_seat_grant(secret, &host_token, 40_000),
            Some((
                1,
                BATTLE_ROLE_HOST.to_owned(),
                BATTLE_LEVEL_WILDCARD.to_owned()
            ))
        );
        assert_eq!(
            mint_battle_seat_grant(secret, 0, BATTLE_ROLE_HOST, "church", 50_000),
            None
        );
        assert_eq!(
            mint_battle_seat_grant(secret, 0, "hero-1", "church", 50_000),
            None
        );

        let display_tv =
            mint_battle_seat_grant(secret, 0, BATTLE_ROLE_DISPLAY, "church", 50_000).unwrap();
        assert_eq!(
            verify_battle_seat_grant(secret, &display_tv, 40_000),
            Some((0, BATTLE_ROLE_DISPLAY.to_owned(), "church".to_owned()))
        );
        let display_seat = mint_battle_seat_grant(
            secret,
            2,
            BATTLE_ROLE_DISPLAY,
            BATTLE_LEVEL_WILDCARD,
            50_000,
        )
        .unwrap();
        assert_eq!(
            verify_battle_seat_grant(secret, &display_seat, 40_000),
            Some((
                2,
                BATTLE_ROLE_DISPLAY.to_owned(),
                BATTLE_LEVEL_WILDCARD.to_owned()
            ))
        );
        let seat_role =
            mint_battle_seat_grant(secret, 2, BATTLE_ROLE_SEAT, "church", 50_000).unwrap();
        assert_eq!(
            verify_battle_seat_grant(secret, &seat_role, 40_000),
            Some((2, BATTLE_ROLE_SEAT.to_owned(), "church".to_owned()))
        );
        assert_eq!(
            mint_battle_seat_grant(secret, 0, BATTLE_ROLE_SEAT, "church", 50_000),
            None
        );

        // BattleSession::mint_seat_grant never mints wildcard grants when idle; once active,
        // every grant is strictly bound to active.battle.level.
        let session = BattleSession::new();
        assert_eq!(
            session.mint_seat_grant(0, BATTLE_ROLE_DISPLAY, 60_000),
            None
        );
        assert_eq!(session.mint_seat_grant(1, BATTLE_ROLE_HOST, 60_000), None);
        assert_eq!(session.mint_seat_grant(2, BATTLE_ROLE_SEAT, 60_000), None);
        assert_eq!(session.mint_seat_grant(2, "hero-1", 60_000), None);

        session.set_test_active_level_url(
            "crypt",
            DEFAULT_BATTLE_URL.to_owned(),
            BTreeMap::from([(2, "hero-1".to_owned())]),
        );
        let minted = session
            .mint_seat_grant(0, BATTLE_ROLE_DISPLAY, 60_000)
            .expect("active session mints display grant");
        let parsed =
            verify_battle_seat_grant(session.seat_secret(), &minted, 0).expect("valid grant");
        assert_eq!(
            parsed,
            (0, BATTLE_ROLE_DISPLAY.to_owned(), "crypt".to_owned())
        );
    }

    #[tokio::test]
    async fn launch_battle_syncs_vitals_and_bag_into_reset_and_writes_post_battle_deltas_back() {
        use axum::routing::{get, post};
        use df_rules::hero::{HeroVitals, SpellSlots};
        use df_rules::roll::DieSize;
        use tokio::net::TcpListener;

        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let app = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
                df_table::testkit::MARKER_KIND,
            ])),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));

        // Seed hero-1 tabletop vitals (24/35 HP, 2/3 L1 slots, Exhaustion 1, concentrating on
        // bless) and tabletop inventory (18 arrows + 1x 300gp diamonds).
        let initial_vitals = HeroVitals {
            max_hp: 35,
            current_hp: 24,
            temp_hp: 4,
            hit_die: DieSize::D8,
            hit_dice_max: 4,
            hit_dice_left: 4,
            constitution: 2,
            features: Vec::new(),
            spell_slots: vec![SpellSlots {
                level: 1,
                left: 2,
                maximum: 3,
            }],
            recovery_levels: 0,
            pact_magic: false,
            concentrating_on: Some("bless".to_owned()),
            exhaustion: 1,
            conditions: Vec::new(),
            last_long_rest_game_secs: None,
        };
        crate::creation::restore_vitals(&app, 1, initial_vitals.clone())
            .await
            .expect("restore vitals");
        crate::world::inventory::routes::reset_owner(
            &app,
            "hero-1",
            crate::world::inventory::OwnerKind::Character,
            |_| true,
        )
        .await
        .expect("create hero-1 inventory");
        crate::world::inventory::change_own(
            &app,
            "hero-1",
            InventoryChange::Add {
                item: "arrows".to_owned(),
                count: 18,
                name: Some("Arrows".to_owned()),
                look: Some("Fletched arrows.".to_owned()),
                usage: Some(crate::world::inventory::ItemUse::Consumed),
                price_cp: Some(5),
                why: "test setup".to_owned(),
            },
            (None, None),
        )
        .expect("add arrows");
        crate::world::inventory::change_own(
            &app,
            "hero-1",
            InventoryChange::Add {
                item: "diamonds-300gp".to_owned(),
                count: 1,
                name: Some("Diamonds".to_owned()),
                look: Some("300 gp diamonds for Revivify.".to_owned()),
                usage: Some(crate::world::inventory::ItemUse::Consumed),
                price_cp: Some(30_000),
                why: "test setup".to_owned(),
            },
            (None, None),
        )
        .expect("add diamonds");

        // Hydrate hero-1 into HeroBattleState and verify all tabletop fields carried in.
        let (hydrated, tracked) = hydrate_hero_sync(&app, "hero-1")
            .await
            .expect("hydrate hero-1");
        assert_eq!(hydrated.hp, 24);
        assert_eq!(hydrated.max_hp, 35);
        assert_eq!(hydrated.temp_hp, 4);
        assert_eq!(hydrated.spell_slots.get(&1), Some(&2));
        assert_eq!(hydrated.ammunition.get("arrow"), Some(&18));
        assert_eq!(hydrated.exhaustion, 1);
        assert_eq!(hydrated.concentration.as_deref(), Some("bless"));
        assert_eq!(
            hydrated
                .material_components
                .as_ref()
                .and_then(|m| m.get("diamonds")),
            Some(&300)
        );

        // Spin up a lightweight loopback mock df-battle server that records POST /dev/battle/reset
        // and immediately reports phase="ended" with post-battle hero_states on GET.
        let captured_reset: Arc<Mutex<Option<serde_json::Value>>> = Arc::new(Mutex::new(None));
        let captured_for_route = Arc::clone(&captured_reset);
        let post_battle_state = HeroBattleState {
            hero_id: "hero-1".to_owned(),
            hp: 11,
            max_hp: 35,
            temp_hp: 0,
            spell_slots: BTreeMap::from([(1, 1)]),
            pact_slots_left: None,
            ammunition: BTreeMap::from([("arrow".to_owned(), 13)]),
            exhaustion: 2,
            concentration: None,
            material_components: Some(BTreeMap::new()),
        };
        let post_for_route = post_battle_state.clone();
        let mock_router = axum::Router::new()
            .route(
                "/battle/levels.json",
                get(|| async { Json(serde_json::json!({ "levels": [{ "id": "church" }] })) }),
            )
            .route(
                "/dev/battle/reset",
                post(move |Json(body): Json<serde_json::Value>| {
                    let slot = Arc::clone(&captured_for_route);
                    async move {
                        *slot.lock().unwrap() = Some(body);
                        Json(serde_json::json!({
                            "levels": ["church"],
                            "paused": false,
                            "errors": []
                        }))
                    }
                }),
            )
            .route(
                "/battle/state/church",
                get(|| async {
                    Json(serde_json::json!({
                        "round": 3,
                        "phase": "ended",
                        "winner": "heroes",
                        "combatants": [{
                            "id": "hero-1",
                            "name": "Hero",
                            "side": "heroes",
                            "hit_points": 11,
                            "maximum": 35
                        }]
                    }))
                }),
            )
            .route(
                "/dev/battle/hero-states/church",
                get(move || {
                    let st = post_for_route.clone();
                    async move {
                        Json(serde_json::json!({
                            "level": "church",
                            "phase": "ended",
                            "winner": "heroes",
                            "round": 3,
                            "hero_states": [st]
                        }))
                    }
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_router).await;
        });
        let base_url = format!("http://{addr}");

        // Verify POST /dev/battle/reset carries hero_states JSON cleanly.
        let reset_bytes = serde_json::to_vec(&serde_json::json!({
            "hero_states": [hydrated]
        }))
        .unwrap();
        let (st, _) = http_post_json(&base_url, "/dev/battle/reset?level=church", &reset_bytes)
            .await
            .unwrap();
        assert_eq!(st, 200);
        let recorded = captured_reset
            .lock()
            .unwrap()
            .clone()
            .expect("reset payload captured");
        assert_eq!(recorded["hero_states"][0]["hp"], 24);
        assert_eq!(recorded["hero_states"][0]["ammunition"]["arrow"], 18);

        // Drive watch_battle_until_end directly with our tracked hero and verify write-back.
        watch_battle_until_end(
            Arc::clone(&app),
            base_url,
            "church".to_owned(),
            None,
            vec![tracked],
            Arc::new(Mutex::new(BTreeSet::new())),
        )
        .await;
        server.abort();

        let after_vitals = crate::creation::hero_vitals(&app, 1)
            .await
            .expect("read vitals")
            .expect("vitals present");
        assert_eq!(after_vitals.current_hp, 11, "post-battle HP written back");
        assert_eq!(after_vitals.temp_hp, 0, "post-battle temp HP written back");
        assert_eq!(
            after_vitals.spell_slots[0].left, 1,
            "post-battle spent spell slot written back"
        );
        assert_eq!(
            after_vitals.exhaustion, 2,
            "post-battle Exhaustion written back"
        );
        assert_eq!(
            after_vitals.concentrating_on, None,
            "post-battle Concentration drop written back"
        );

        let after_items = crate::world::inventory::inventory_of(&app, "hero-1");
        let arrows_left = after_items
            .iter()
            .find(|i| i.id == "arrows")
            .map_or(0, |i| i.count);
        let diamonds_left = after_items
            .iter()
            .find(|i| i.id == "diamonds-300gp")
            .map_or(0, |i| i.count);
        assert_eq!(arrows_left, 13, "5 fired arrows deducted from tabletop bag");
        assert_eq!(
            diamonds_left, 0,
            "consumed 300gp diamonds deducted from tabletop bag"
        );
    }

    #[tokio::test]
    async fn sync_battle_video_spend_bills_primary_and_fallback_video_idempotently() {
        use axum::http::HeaderMap;
        use axum::routing::get;
        use tokio::net::TcpListener;

        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let app = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
                df_table::testkit::MARKER_KIND,
            ])),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        app.spend().set_enforced(true);
        app.spend().set_account_balance("seat-1", 10_000_000);
        app.spend()
            .contribute("seat-1", 500)
            .expect("fund $5.00 session pool");

        let expected_secret = app.battle_session().seat_secret().to_owned();
        let mock_router = axum::Router::new().route(
            "/battle/spend/church",
            get(move |headers: HeaderMap| {
                let secret = expected_secret.clone();
                async move {
                    let token = headers
                        .get(BATTLE_SEAT_GRANT_HEADER)
                        .and_then(|v| v.to_str().ok())
                        .expect("host seat grant header required");
                    let parsed = verify_battle_seat_grant(&secret, token, now_epoch_ms())
                        .expect("valid signed host grant");
                    assert_eq!(parsed.1, BATTLE_ROLE_HOST);
                    assert_eq!(parsed.2, "church");
                    Json(serde_json::json!({
                        "level": "church",
                        "records": [
                            {
                                "id": 1,
                                "level": "church",
                                "clip": "a".repeat(64),
                                "tier": "good",
                                "provider": "fal",
                                "model": "alibaba/happy-wan/reference-to-video",
                                "resolution_height_px": 480,
                                "duration_seconds": 4,
                                "supplier_micro_usd": 200_000,
                                "margin_bps": 2_000,
                                "margin_micro_usd": 40_000,
                                "billed_micro_usd": 240_000,
                                "timestamp_ms": 1_000
                            },
                            {
                                "id": 2,
                                "level": "church",
                                "clip": "b".repeat(64),
                                "tier": "backup",
                                "provider": "fal",
                                "model": "alibaba/wan-3.0/reference-to-video",
                                "fallback_from": "bytedance/seedance-2.5/reference-to-video",
                                "resolution_height_px": 480,
                                "duration_seconds": 4,
                                "supplier_micro_usd": 200_000,
                                "margin_bps": 2_000,
                                "margin_micro_usd": 40_000,
                                "billed_micro_usd": 240_000,
                                "timestamp_ms": 2_000
                            },
                            {
                                "id": 3,
                                "level": "church",
                                "clip": "c".repeat(64),
                                "tier": "good",
                                "provider": "fake",
                                "model": "fixture",
                                "resolution_height_px": 480,
                                "duration_seconds": 4,
                                "supplier_micro_usd": 0,
                                "margin_bps": 2_000,
                                "margin_micro_usd": 0,
                                "billed_micro_usd": 0,
                                "timestamp_ms": 3_000
                            }
                        ]
                    }))
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_router).await;
        });
        let base_url = format!("http://{addr}");

        let mut billed_ids = BTreeSet::new();
        let first = sync_battle_video_spend(&app, &base_url, "church", &mut billed_ids).await;
        assert_eq!(first, 2, "two paid video records billed, zero-cost skipped");
        assert_eq!(app.spend().pool_balance_micro_usd(), 4_520_000);

        let snap = app.spend().snapshot();
        assert_eq!(snap.entries.len(), 2);
        assert_eq!(snap.entries[0].kind, ModelKind::Video);
        assert_eq!(
            snap.entries[0].model,
            "alibaba/happy-wan/reference-to-video"
        );
        assert_eq!(snap.entries[0].billed_micro_usd, 240_000);
        assert_eq!(snap.entries[1].kind, ModelKind::Video);
        assert_eq!(snap.entries[1].model, "alibaba/wan-3.0/reference-to-video");
        assert_eq!(snap.entries[1].billed_micro_usd, 240_000);

        // Second sync with the same billed_ids is strictly idempotent.
        let second = sync_battle_video_spend(&app, &base_url, "church", &mut billed_ids).await;
        assert_eq!(
            second, 0,
            "already-billed video records are never double-charged"
        );
        assert_eq!(app.spend().pool_balance_micro_usd(), 4_520_000);

        server.abort();
    }

    #[tokio::test]
    async fn battle_spend_sync_bills_text_tts_music_video_pushes_pool_and_flushes_on_finish() {
        use axum::http::HeaderMap;
        use axum::routing::{get, post};
        use tokio::net::TcpListener;

        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let app = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
                df_table::testkit::MARKER_KIND,
            ])),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        app.spend().set_enforced(true);
        app.spend().set_profit_margin_bps(2_500).unwrap(); // 25% dynamic margin
        app.spend().set_account_balance("seat-1", 10_000_000);
        app.spend().contribute("seat-1", 500).unwrap(); // $5.00 = 5_000_000 micro-USD

        let pushed_budgets: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
        let pushed_sink = Arc::clone(&pushed_budgets);
        let mock_router = axum::Router::new()
            .route(
                "/battle/spend/church",
                get(|| async {
                    Json(serde_json::json!({
                        "level": "church",
                        "pending_count": 0,
                        "records": [
                            {
                                "id": 10,
                                "kind": "text",
                                "tier": "narration",
                                "provider": "responses",
                                "model": "gpt-6-luna",
                                "supplier_micro_usd": 10_000
                            },
                            {
                                "id": 11,
                                "kind": "tts",
                                "tier": "narration",
                                "provider": "speech",
                                "model": "eleven_flash_v2_5",
                                "supplier_micro_usd": 20_000
                            },
                            {
                                "id": 12,
                                "kind": "music",
                                "tier": "combat",
                                "provider": "elevenlabs",
                                "model": "music_v2",
                                "supplier_micro_usd": 100_000
                            },
                            {
                                "id": 13,
                                "kind": "video",
                                "tier": "good",
                                "provider": "fal",
                                "model": "alibaba/happy-wan/reference-to-video",
                                "supplier_micro_usd": 200_000
                            }
                        ]
                    }))
                }),
            )
            .route(
                "/battle/pool/church",
                post(
                    move |_headers: HeaderMap, Json(body): Json<serde_json::Value>| {
                        let pushed_sink = Arc::clone(&pushed_sink);
                        async move {
                            pushed_sink.lock().unwrap().push(body);
                            StatusCode::NO_CONTENT
                        }
                    },
                ),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_router).await;
        });
        let base_url = format!("http://{addr}");

        // Install an active battle session and call finish_battle -> must flush ALL 4 kinds!
        app.battle_session()
            .set_test_active_level_url("church", base_url, BTreeMap::new());
        let _ = finish_battle(&app, None).await;

        // Total supplier = 330_000; at 25% dynamic margin = 412_500 billed.
        let snap = app.spend().snapshot();
        assert_eq!(snap.entries.len(), 4);
        assert_eq!(snap.entries[0].kind, ModelKind::Text);
        assert_eq!(snap.entries[1].kind, ModelKind::Tts);
        assert_eq!(snap.entries[2].kind, ModelKind::Music);
        assert_eq!(snap.entries[3].kind, ModelKind::Video);
        assert_eq!(snap.total_supplier_micro_usd, 330_000);
        assert_eq!(snap.total_billed_micro_usd, 412_500);
        assert_eq!(snap.pool_balance_micro_usd, 5_000_000 - 412_500);

        // Verify POST /battle/pool/church received updated balance, enforcement, margin & sync id.
        let pushed = pushed_budgets.lock().unwrap();
        assert_eq!(pushed.len(), 1);
        assert_eq!(pushed[0]["enforced"], true);
        assert_eq!(pushed[0]["available_micro_usd"], 5_000_000 - 412_500);
        assert_eq!(pushed[0]["profit_margin_bps"], 2_500);
        assert_eq!(pushed[0]["synced_through_id"], 13);

        server.abort();
    }

    #[tokio::test]
    async fn launch_battle_uses_host_grant_launch_route_with_preset_and_records_chronicle_beat() {
        use axum::http::HeaderMap;
        use axum::routing::{get, post};
        use tokio::net::TcpListener;

        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        let fixtures = assets.join("fixtures");
        std::fs::create_dir_all(&fixtures).unwrap();
        std::fs::write(
            fixtures.join("table.json"),
            concat!(
                r#"{"name":"T","tv":{"place":"P","status":{"kind":"ok"},"elements":[]},"#,
                r#""phone":{"hero":"H","status":{"kind":"ok"}}}"#,
            ),
        )
        .unwrap();
        let files = crate::playground::PlaygroundFiles::new(assets, dir.path().join("pkg"));
        let log = Arc::new(crate::event_log::EventLog::default());
        let app = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
                df_table::testkit::MARKER_KIND,
            ])),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        crate::playground::reconcile_fixtures(&app).expect("reconcile fixtures");

        let secret = app.battle_session().seat_secret().to_owned();
        let launch_secret = secret.clone();
        let state_secret = secret.clone();
        let captured_launch: Arc<Mutex<Option<serde_json::Value>>> = Arc::new(Mutex::new(None));
        let captured_slot = Arc::clone(&captured_launch);

        let mock_router = axum::Router::new()
            .route(
                "/battle/levels.json",
                get(|| async { Json(serde_json::json!({ "levels": [{ "id": "34eb266d" }] })) }),
            )
            .route(
                "/battle/launch/34eb266d",
                post(
                    move |headers: HeaderMap, Json(body): Json<serde_json::Value>| {
                        let secret = launch_secret.clone();
                        let slot = Arc::clone(&captured_slot);
                        async move {
                            let token = headers
                                .get(BATTLE_SEAT_GRANT_HEADER)
                                .and_then(|v| v.to_str().ok())
                                .expect("host grant required on /battle/launch");
                            let parsed = verify_battle_seat_grant(&secret, token, now_epoch_ms())
                                .expect("valid host grant");
                            assert_eq!(parsed.1, BATTLE_ROLE_HOST);
                            assert_eq!(parsed.2, "34eb266d");
                            *slot.lock().unwrap() = Some(body);
                            Json(serde_json::json!({ "ok": true }))
                        }
                    },
                ),
            )
            .route(
                "/battle/state/34eb266d",
                get(move |headers: HeaderMap| {
                    let secret = state_secret.clone();
                    async move {
                        let token = headers
                            .get(BATTLE_SEAT_GRANT_HEADER)
                            .and_then(|v| v.to_str().ok())
                            .expect("host grant required on /battle/state");
                        let parsed = verify_battle_seat_grant(&secret, token, now_epoch_ms())
                            .expect("valid host grant");
                        assert_eq!(parsed.1, BATTLE_ROLE_HOST);
                        assert_eq!(parsed.2, "34eb266d");
                        Json(serde_json::json!({
                            "round": 2,
                            "phase": "ended",
                            "winner": "heroes",
                            "combatants": [{
                                "id": "hero-1",
                                "name": "Brannoch",
                                "side": "heroes",
                                "hit_points": 19,
                                "maximum": 28
                            }]
                        }))
                    }
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_router).await;
        });
        let base_url = format!("http://{addr}");

        let status = launch_battle(
            &app,
            LaunchBattleRequest {
                level: "34eb266d".to_owned(),
                title: Some("Ambush at the Toll House".to_owned()),
                encounter_id: None,
                battle_url: Some(base_url.clone()),
                preset: Some("bandit_captain".to_owned()),
            },
        )
        .await
        .expect("launch_battle succeeds via /battle/launch");
        assert!(status.active);
        let recorded = captured_launch
            .lock()
            .unwrap()
            .clone()
            .expect("launch payload captured");
        assert_eq!(recorded["preset"], "bandit_captain");

        // Wait briefly for watcher to observe phase="ended" and append the chronicle beat.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            if !app.battle_session().status().active {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "watcher did not settle ended battle in time"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let heard = app.seats().talk().snapshot_heard();
        assert!(
            heard.iter().any(|line| {
                line.text.contains("Victory!")
                    && line.text.contains("2 rounds")
                    && line.text.contains("Brannoch 19/28 HP")
            }),
            "expected battle chronicle beat in story transcript, got: {heard:?}"
        );

        server.abort();
    }

    #[test]
    fn resolve_quick_battle_request_maps_scene_aliases_and_defaults_cleanly() {
        let default_req = resolve_quick_battle_request(None, None, None);
        assert_eq!(default_req.level, CHURCH_LEVEL_ID);
        assert_eq!(default_req.preset.as_deref(), Some(DEFAULT_BATTLE_PRESET));
        assert_eq!(default_req.title.as_deref(), Some(DEFAULT_BATTLE_TITLE));

        let barn_req =
            resolve_quick_battle_request(Some("barn"), Some("wolves"), Some("Barn Ambush"));
        assert_eq!(barn_req.level, BARN_LEVEL_ID);
        assert_eq!(barn_req.preset.as_deref(), Some("wolves"));
        assert_eq!(barn_req.title.as_deref(), Some("Barn Ambush"));

        let explicit_req = resolve_quick_battle_request(Some("custom_arena"), Some("  "), None);
        assert_eq!(explicit_req.level, "custom_arena");
        assert_eq!(explicit_req.preset.as_deref(), Some(DEFAULT_BATTLE_PRESET));
        assert_eq!(explicit_req.title.as_deref(), Some(DEFAULT_BATTLE_TITLE));
    }

    #[tokio::test]
    async fn launch_quick_battle_rejects_duplicate_when_active() {
        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let app = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
                df_table::testkit::MARKER_KIND,
            ])),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        app.battle_session().set_test_active(BTreeMap::new());
        assert!(app.battle_session().is_active_or_launching());

        let err = launch_quick_battle(&app, None, None, None, Some("Brannoch rolls Initiative!"))
            .await
            .expect_err("duplicate battle launch must fail");
        assert_eq!(err, BattleSessionError::AlreadyActive);
    }

    #[tokio::test]
    async fn launch_battle_sends_claimed_heroes_for_all_seated_heroes() {
        use axum::routing::{get, post};
        use df_table::creation::{CreationTable, HeroStart};
        use df_table::identity::SeatId;
        use df_table::machine::{CarryItem, Entry};
        use tokio::net::TcpListener;

        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        let fixtures = assets.join("fixtures");
        std::fs::create_dir_all(&fixtures).unwrap();
        std::fs::write(
            fixtures.join("table.json"),
            concat!(
                r#"{"name":"T","tv":{"place":"P","status":{"kind":"ok"},"elements":[]},"#,
                r#""phone":{"hero":"H","status":{"kind":"ok"}}}"#,
            ),
        )
        .unwrap();
        let files = crate::playground::PlaygroundFiles::new(assets, dir.path().join("pkg"));
        let log = Arc::new(crate::event_log::EventLog::default());
        let app = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
                df_table::testkit::MARKER_KIND,
            ])),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        crate::playground::reconcile_fixtures(&app).expect("reconcile fixtures");

        // Seat two players with locked heroes and complete derived sheets.
        let (hero1_id, hero2_id) = {
            let mut open = app.seats().open().await.expect("open seat books");
            let key1 = crate::seat::key::KeyHash::of("seat-1-key");
            let key2 = crate::seat::key::KeyHash::of("seat-2-key");
            let books = open.books();
            books.seat(&key1, 1, crate::seat::book::Holder::Guest, "P1", 100);
            books.seat(&key2, 2, crate::seat::book::Holder::Guest, "P2", 100);
            let h1 = books
                .add_hero(1, "Bram Ironheart", "human", "fighter")
                .expect("add hero 1");
            let h2 = books
                .add_hero(2, "Silvain", "elf", "ranger")
                .expect("add hero 2");
            books.choose_hero(&key1, h1.id).expect("choose hero 1");
            books.choose_hero(&key2, h2.id).expect("choose hero 2");
            books.lock_hero(h1.id, None, None).expect("lock hero 1");
            books.lock_hero(h2.id, None, None).expect("lock hero 2");
            open.save(crate::seat::book::Book::Seats)
                .await
                .expect("save seats");
            open.save(crate::seat::book::Book::Heroes)
                .await
                .expect("save heroes");
            (h1.id, h2.id)
        };
        let mut table = CreationTable::enter(&Entry::carrying(vec![
            CarryItem::Seat(SeatId::new(1)),
            CarryItem::Seat(SeatId::new(2)),
        ]))
        .expect("enter creation");
        let rules = crate::creation::HeroRules;
        table
            .begin(
                SeatId::new(1),
                HeroStart {
                    hero: hero1_id,
                    name: "Bram Ironheart".to_owned(),
                    species: "human".to_owned(),
                    class: "fighter".to_owned(),
                    portrait: None,
                    public_story: Vec::new(),
                },
                &rules,
            )
            .expect("begin seat 1");
        table
            .begin(
                SeatId::new(2),
                HeroStart {
                    hero: hero2_id,
                    name: "Silvain".to_owned(),
                    species: "elf".to_owned(),
                    class: "ranger".to_owned(),
                    portrait: None,
                    public_story: Vec::new(),
                },
                &rules,
            )
            .expect("begin seat 2");
        let mut pick = |count: usize| count.saturating_sub(1).min(0);
        table
            .surprise(SeatId::new(1), &rules, &mut pick)
            .expect("surprise seat 1");
        table
            .surprise(SeatId::new(2), &rules, &mut pick)
            .expect("surprise seat 2");
        table.set_catalog(df_rules::srd::ruleset().identity().to_string());
        std::fs::create_dir_all(app.players_dir()).expect("players dir");
        std::fs::write(
            app.players_dir().join("creation.json"),
            serde_json::to_vec_pretty(&table).expect("serialize creation table"),
        )
        .expect("write creation.json");

        let expected_h1 = format!("hero-{hero1_id}");
        let expected_h2 = format!("hero-{hero2_id}");
        let captured_launch: Arc<Mutex<Option<serde_json::Value>>> = Arc::new(Mutex::new(None));
        let captured_slot = Arc::clone(&captured_launch);
        let state_h1 = expected_h1.clone();
        let state_h2 = expected_h2.clone();

        let mock_router = axum::Router::new()
            .route(
                "/battle/levels.json",
                get(|| async { Json(serde_json::json!({ "levels": [{ "id": "34eb266d" }] })) }),
            )
            .route(
                "/battle/launch/34eb266d",
                post(move |Json(body): Json<serde_json::Value>| {
                    let slot = Arc::clone(&captured_slot);
                    async move {
                        *slot.lock().unwrap() = Some(body);
                        Json(serde_json::json!({ "levels": ["34eb266d"], "errors": [] }))
                    }
                }),
            )
            .route(
                "/battle/state/34eb266d",
                get(move || {
                    let h1 = state_h1.clone();
                    let h2 = state_h2.clone();
                    async move {
                        Json(serde_json::json!({
                            "round": 1,
                            "phase": "running",
                            "combatants": [
                                {
                                    "id": h1,
                                    "name": "Bram Ironheart",
                                    "side": "heroes",
                                    "hit_points": 12,
                                    "maximum": 12
                                },
                                {
                                    "id": h2,
                                    "name": "Silvain",
                                    "side": "heroes",
                                    "hit_points": 11,
                                    "maximum": 11
                                }
                            ]
                        }))
                    }
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_router).await;
        });
        let base_url = format!("http://{addr}");

        let status = launch_battle(
            &app,
            LaunchBattleRequest {
                level: "34eb266d".to_owned(),
                title: Some("Church Skirmish".to_owned()),
                encounter_id: None,
                battle_url: Some(base_url),
                preset: Some("bandit_captain".to_owned()),
            },
        )
        .await
        .expect("launch_battle succeeds");
        assert!(status.active);
        assert_eq!(status.seat_actors.get(&1), Some(&expected_h1));
        assert_eq!(status.seat_actors.get(&2), Some(&expected_h2));

        let recorded = captured_launch
            .lock()
            .unwrap()
            .clone()
            .expect("launch payload captured");
        assert_eq!(
            recorded["claimed_heroes"],
            serde_json::json!([expected_h1, expected_h2]),
            "launch_battle must pre-claim every seated hero id"
        );
        assert_eq!(
            recorded["party"].as_array().map(Vec::len),
            Some(2),
            "launch_battle sends both seated hero sheets"
        );

        let _ = finish_battle(&app, None).await;
        server.abort();
    }
}
