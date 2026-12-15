//! The battle host's routes (`df_battlefield::wire::path`, `df_battle_hand::wire::path`) and the
//! state they read: [`play_router`] is what a table mounts (the pages, the battle's views and the
//! phones' requests), [`dev_router`] the development controls it does not mount (reset, step,
//! pause, seek, resume and loading a replay). [`BattleHost`] is also what the table calls to
//! start, read and stop a battle (planning/battle-integration.md).
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path as FilePath, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use df_battle_hand::wire::{HandReply, path as hand_path};
use df_battle_script::{
    BattleConfig, BattleGrid, BattleSnapshot, FeedEvent, HeroBattleState, extract_hero_states,
};
use df_battlefield::finisher::path as finisher_path;
use df_battlefield::timeline::{self, SeekTarget};
use df_battlefield::wire::{
    CombatantVisual, DevReply, SceneView, custom_model_address, path, standee_address,
};

use crate::arena::{Arena, ArenaError, LaunchInit};
use crate::audio;
use crate::catalog::{CatalogLevel, FileError, LevelCatalog};
use crate::encounter::{
    DynamicEncounter, SrdMonsterCatalog, compile_encounter_for_lua, sanitize_visuals,
};
use crate::environments;
use crate::finisher::{self, FinisherDirector};
use crate::floor::{FloorGrid, GridFit};
use crate::gauntlet::{AdvanceBeginError, GauntletBook};
use crate::hand;
use crate::hand::seats::HeroSeats;
use crate::limits::MAXIMUM_LEVEL_FILE_BYTES;
use crate::mcp::{LogSink, ToggleEntry, ToggleRegistry};
use crate::models;
use crate::party::read_party;
use crate::replay::{ReplayError, ReplaySource, list_replays, read_replay};
use crate::scene::{default_level, grid_fit_for, manifests_fingerprint, scene_for};
use crate::serve::log_party;
use crate::vfx;
use crate::view::{ViewContext, battle_view, inspect_view};
use crate::weapons;

/// The page's file in the package directory.
const PAGE_FILE: &str = "index.html";
/// The Character Creator demo page's file in the package directory.
const CREATOR_PAGE_FILE: &str = "creator.html";
/// `battle.state.phase` once the battle is over.
const ENDED_PHASE: &str = "ended";
/// A level's collision voxel files, beside its manifest.
const VOXEL_METADATA_FILE: &str = "scene.voxel.json";
const VOXEL_TREE_FILE: &str = "scene.voxel.bin";

/// How the battles run: where their scripts are, their dice seed and their pace.
#[derive(Debug, Clone)]
pub struct BattleSettings {
    /// The battle assets folder (`assets/battle/`).
    pub assets_directory: PathBuf,
    pub seed: u64,
    pub tick: Duration,
    /// The encounter preset new battles use (`--preset`); `None` uses the script's default.
    pub preset: Option<String>,
    /// Where the party's hero sheets are read again on a restart, if the battle has the game's
    /// heroes.
    pub party: Option<PathBuf>,
    /// Where every battle's replay is written and saved replays are read from.
    pub replays_directory: PathBuf,
}

/// Cache key for one level's serialized [`BattleView`]: tied to the running arena's unique id,
/// its per-arena revision, host-level config/gauntlet revision, audio toggle, and scene manifest
/// stat fingerprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BattleViewCacheKey {
    arena_id: u64,
    arena_revision: u64,
    host_revision: u64,
    audio_enabled: bool,
    fog_of_war: bool,
    scene_fingerprint: u64,
}

/// Summary fields logged by `GET /battle/state/{level}` without re-parsing the cached JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BattleViewLogSummary {
    pub(crate) phase: String,
    pub(crate) round: u32,
    pub(crate) active: Option<String>,
    pub(crate) combatants: usize,
    pub(crate) feed_seq: u64,
    pub(crate) script_error: bool,
    pub(crate) reload_error: bool,
}

struct CachedBattleView {
    key: BattleViewCacheKey,
    etag: String,
    json: Arc<Vec<u8>>,
    summary: BattleViewLogSummary,
}

type LevelViewCacheSlot = Arc<tokio::sync::Mutex<Option<CachedBattleView>>>;

/// Maximum cached `df-battle-hand` idempotency replies kept per host (FIFO ring eviction).
const MAXIMUM_HAND_IDEMPOTENCY_ENTRIES: usize = 128;

type HandIdempotencyKey = (String, u64, String, String);

/// Bounded FIFO cache mapping `(level, arena_id, hero, client_request_id) -> HandReply` so
/// retried mobile `act`/`roll`/`claim`/`release` requests never double-fire a combat turn.
#[derive(Default)]
struct HandIdempotencyCache {
    order: VecDeque<HandIdempotencyKey>,
    replies: HashMap<HandIdempotencyKey, HandReply>,
}

impl HandIdempotencyCache {
    fn get(&self, key: &HandIdempotencyKey) -> Option<HandReply> {
        self.replies.get(key).cloned()
    }

    fn insert(&mut self, key: HandIdempotencyKey, reply: HandReply) {
        if let Some(existing) = self.replies.get_mut(&key) {
            *existing = reply;
            return;
        }
        while self.order.len() >= MAXIMUM_HAND_IDEMPOTENCY_ENTRIES {
            if let Some(evicted) = self.order.pop_front() {
                self.replies.remove(&evicted);
            }
        }
        self.order.push_back(key.clone());
        self.replies.insert(key, reply);
    }
}

/// What the routes serve: the catalog, each level's floor grid, the battles started on them and
/// the page's package.
pub struct BattleHost {
    catalog: LevelCatalog,
    floors: BTreeMap<String, Arc<FloorGrid>>,
    /// The level the pages show when they ask for none (a scene manifest's `default`), listed
    /// first.
    /// The default level id served first in `GET /levels`; mutable at runtime via dev routes so
    /// switching maps never requires restarting `df-battle`.
    active_level: std::sync::RwLock<Option<String>>,
    /// The active encounter preset for newly launched/restarted battles; mutable at runtime.
    active_preset: std::sync::RwLock<Option<String>>,
    /// One battle per level the page has shown, started on its first state request.
    arenas: tokio::sync::Mutex<BTreeMap<String, Arc<Arena>>>,
    settings: BattleSettings,
    package_directory: PathBuf,
    /// The hero sheets new battles start with.
    party: std::sync::Mutex<Vec<serde_json::Value>>,
    /// Which phone may play which hero.
    seats: Arc<dyn HeroSeats>,
    /// The finishing-move clips, when they are on (`finisher`).
    finisher: Option<Arc<FinisherDirector>>,
    /// Shared spend & session-pool budget ledger for all outbound battle AI calls.
    spend_ledger: Arc<crate::spend::BattleSpendLedger>,
    /// Active multi-wave gauntlets per level (`gauntlet`).
    gauntlets: tokio::sync::Mutex<GauntletBook>,
    /// Monotonic state-version notifier bumped on every battle, hand, or gauntlet mutation.
    state_version: Arc<tokio::sync::watch::Sender<u64>>,
    /// Host-level revision bumped on gauntlet or host-wide state mutations so ticking one level
    /// never invalidates another level's cached `BattleView`.
    host_revision: AtomicU64,
    /// Per-level cached serialized `BattleView` JSON keyed by [`BattleViewCacheKey`]. Each level
    /// owns its own async mutex so concurrent watchers on one level coalesce without blocking
    /// other levels.
    battle_view_cache: std::sync::Mutex<BTreeMap<String, LevelViewCacheSlot>>,
    /// Last `BATTLE state served` summary logged per level so unchanged HTTP polls do not flood
    /// the audit log.
    last_state_served: std::sync::Mutex<BTreeMap<String, BattleViewLogSummary>>,
    /// Active-tunnel permit semaphore capping concurrent live `/battle/grpc` WebSocket sessions.
    grpc_tunnel_slots: Arc<tokio::sync::Semaphore>,
    /// Per-key (peer IP or seat grant bucket) live `/battle/grpc` tunnel counters.
    grpc_tunnels_by_key: Arc<std::sync::Mutex<HashMap<String, usize>>>,
    /// Bounded structured log ring buffer forwarding to `df-observe` and queryable via MCP.
    log_sink: Arc<LogSink>,
    /// Live battle and dynamic custom toggles managed via MCP.
    toggles: Arc<ToggleRegistry>,
    /// Verified SRD 5.2.1 monster ids loaded from `assets/battle/data/monsters/cr_*.lua`.
    srd_monsters: SrdMonsterCatalog,
    /// Bounded cache of `$0` keyed `256x384` RGBA standee PNGs per `(level, combatant_id)`.
    standees: Arc<crate::standee::StandeeStore>,
    /// Bounded cache of validated Mixamo-rigged hero `.glb` models per `(level, combatant_id)`.
    custom_models: Arc<crate::custom_model::CustomModelStore>,
    /// Bounded idempotency reply cache for retried mobile `df-battle-hand` requests.
    hand_idempotency: std::sync::Mutex<HandIdempotencyCache>,
}

/// Owned reservation of one global + per-key `/battle/grpc` WebSocket tunnel slot, released on
/// drop.
pub(crate) struct GrpcTunnelPermit {
    _global: tokio::sync::OwnedSemaphorePermit,
    per_key: Arc<std::sync::Mutex<HashMap<String, usize>>>,
    key: String,
}

impl Drop for GrpcTunnelPermit {
    fn drop(&mut self) {
        let mut counts = self
            .per_key
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(count) = counts.get_mut(&self.key) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                counts.remove(&self.key);
            }
        }
    }
}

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

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// Why a level's battle could not be reached.
#[derive(Debug)]
pub enum BattleHostError {
    /// The catalog has no such level, or it has no floor grid.
    UnknownLevel,
    /// The level exists in the catalog, but no active battle arena has been started for it yet.
    NotStarted,
    Battle(ArenaError),
}

impl std::fmt::Display for BattleHostError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownLevel => formatter.write_str("the level has no battlefield"),
            Self::NotStarted => formatter.write_str("no active battle is running for this level"),
            Self::Battle(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for BattleHostError {}

/// Extracted per-hero SRD battle state returned by `GET /battle/hero-states/{level}` and
/// `GET /dev/battle/hero-states/{level}` so tabletop hosts can write back HP, spell/Pact slots,
/// ammunition, Exhaustion, Concentration, and consumed materials when combat ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattleHeroStatesView {
    pub level: String,
    pub phase: String,
    pub winner: Option<String>,
    pub round: u32,
    pub hero_states: Vec<HeroBattleState>,
}

/// How a battle ended (`battle.state` once its phase is `ended`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BattleOutcome {
    /// `heroes`, `enemies` or `none` (the rules' `rules/outcome.lua`).
    pub winner: String,
    /// The rules' reason, such as `enemies_defeated`.
    pub reason: String,
    /// The round it ended in.
    pub round: u32,
}

impl BattleOutcome {
    /// The outcome `snapshot` shows, when its battle has ended.
    pub(crate) fn of(snapshot: &BattleSnapshot) -> Option<Self> {
        let state = snapshot.state.as_ref()?;
        let text = |key: &str| state.get(key).and_then(serde_json::Value::as_str);
        if text("phase") != Some(ENDED_PHASE) {
            return None;
        }
        Some(Self {
            winner: text("winner").unwrap_or("none").to_owned(),
            reason: text("reason").unwrap_or_default().to_owned(),
            round: snapshot
                .turn
                .as_ref()
                .and_then(|turn| turn.get("round"))
                .and_then(serde_json::Value::as_u64)
                .and_then(|round| u32::try_from(round).ok())
                .unwrap_or(0),
        })
    }
}

impl BattleHost {
    /// Lays a grid on every served level's floor. Battles start later: on demand with `party`'s
    /// heroes, or when [`BattleHost::start`] is called. `seats` decides which phone plays which
    /// hero ([`OpenSeats`](crate::hand::seats::OpenSeats) in development).
    pub fn new(
        catalog: LevelCatalog,
        settings: BattleSettings,
        package_directory: PathBuf,
        party: Vec<serde_json::Value>,
        seats: Arc<dyn HeroSeats>,
    ) -> Self {
        for skipped in catalog.skipped() {
            record(format!(
                "BATTLE level skipped id={} reason={}",
                skipped.id,
                skipped.cause.key()
            ));
        }
        let mut floors = BTreeMap::new();
        for level in catalog.levels() {
            let id = &level.entry.id;
            let (fit, problems) = grid_fit_for(&settings.assets_directory, id);
            for problem in problems {
                record(format!(
                    "BATTLE scene_unreadable id={id} problem={problem:?}"
                ));
            }
            let Some(floor) = floor_of(&catalog, level, &fit) else {
                continue;
            };
            let (cols, rows) = floor.dimensions();
            record(format!(
                "BATTLE level loaded id={id} splats={} open={} blocked={} grid={} cols={cols} \
rows={rows}",
                level.entry.splats,
                floor.open_count(),
                floor.blocked_count(),
                floor.source().key(),
            ));
            let (lowest, highest) = floor.height_range().unwrap_or_default();
            record(format!(
                "BATTLE floor heights id={id} min={lowest:.2} max={highest:.2} levels={} walls={}",
                floor.level_count(),
                floor.wall_count(),
            ));
            floors.insert(id.clone(), Arc::new(floor));
        }
        let default_level =
            default_level(&settings.assets_directory).filter(|level| floors.contains_key(level));
        let active_preset = settings.preset.clone();
        let srd_monsters = SrdMonsterCatalog::load(&settings.assets_directory);
        Self {
            catalog,
            floors,
            active_level: std::sync::RwLock::new(default_level),
            active_preset: std::sync::RwLock::new(active_preset),
            arenas: tokio::sync::Mutex::new(BTreeMap::new()),
            settings,
            package_directory,
            party: std::sync::Mutex::new(party),
            seats,
            finisher: None,
            spend_ledger: Arc::new(crate::spend::BattleSpendLedger::new()),
            gauntlets: tokio::sync::Mutex::new(GauntletBook::default()),
            state_version: Arc::new(tokio::sync::watch::channel(1).0),
            host_revision: AtomicU64::new(1),
            battle_view_cache: std::sync::Mutex::new(BTreeMap::new()),
            last_state_served: std::sync::Mutex::new(BTreeMap::new()),
            grpc_tunnel_slots: Arc::new(tokio::sync::Semaphore::new(
                crate::grpc::MAX_ACTIVE_GRPC_TUNNELS,
            )),
            grpc_tunnels_by_key: Arc::new(std::sync::Mutex::new(HashMap::new())),
            log_sink: Arc::new(LogSink::new()),
            toggles: Arc::new(ToggleRegistry::new()),
            srd_monsters,
            standees: Arc::new(crate::standee::StandeeStore::new()),
            custom_models: Arc::new(crate::custom_model::CustomModelStore::new()),
            hand_idempotency: std::sync::Mutex::new(HandIdempotencyCache::default()),
        }
    }

    /// Attaches a shared [`crate::spend::BattleSpendLedger`] to this host.
    #[must_use]
    pub fn with_spend_ledger(mut self, spend_ledger: Arc<crate::spend::BattleSpendLedger>) -> Self {
        self.spend_ledger = spend_ledger;
        self
    }

    /// Returns the currently active default level id (served first by `GET /levels`).
    pub fn active_level(&self) -> Option<String> {
        self.active_level
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Switches the active default level id at runtime without restarting the host.
    pub fn set_active_level(&self, level: Option<String>) -> Result<(), String> {
        if let Some(id) = level.as_deref()
            && !self.floors.contains_key(id)
        {
            return Err(format!("unknown level {id:?}"));
        }
        *self
            .active_level
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = level;
        self.host_revision.fetch_add(1, Ordering::Release);
        Ok(())
    }

    /// Returns the currently active encounter preset (`None` means the script's default).
    pub fn active_preset(&self) -> Option<String> {
        self.active_preset
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Switches the active encounter preset at runtime without restarting the host.
    pub fn set_active_preset(&self, preset: Option<String>) {
        *self
            .active_preset
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = preset;
        self.host_revision.fetch_add(1, Ordering::Release);
    }

    /// Resolves `level` (or the active default level, or the first catalog level) and returns its
    /// running [`Arena`], starting it if needed.
    pub(crate) async fn ensure_level_arena(
        &self,
        level: Option<&str>,
    ) -> Result<(String, Arc<Arena>), String> {
        let id = level
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| self.active_level())
            .or_else(|| self.catalog.list().levels.into_iter().next().map(|l| l.id))
            .ok_or_else(|| "no levels available".to_owned())?;
        let arena = self
            .arena(&id)
            .await
            .map_err(|error| format!("level {id}: {error:?}"))?;
        Ok((id, arena))
    }

    /// Returns the level ids that currently have a live arena.
    pub(crate) async fn running_level_ids(&self) -> Vec<String> {
        self.arenas.lock().await.keys().cloned().collect()
    }

    /// Directory where battle replays are stored.
    pub(crate) fn replays_directory(&self) -> PathBuf {
        self.settings.replays_directory.clone()
    }

    /// Loads a saved replay `id` onto `level`.
    pub(crate) async fn load_replay_by_id(
        &self,
        level: &str,
        id: &str,
    ) -> Result<Arc<Arena>, String> {
        self.load_replay(level, id)
            .await
            .map_err(|error| format!("{error:?}"))
    }

    /// Restarts `level` (if running) or all currently running arenas.
    pub(crate) async fn restart_running(&self, level: Option<&str>) -> Result<Vec<String>, String> {
        let targets = if let Some(id) = level.map(str::trim).filter(|id| !id.is_empty()) {
            let arena = self.arenas.lock().await.get(id).cloned();
            arena.into_iter().collect::<Vec<_>>()
        } else {
            self.arenas.lock().await.values().cloned().collect()
        };
        let mut restarted = Vec::with_capacity(targets.len());
        for arena in targets {
            let id = arena.level().to_owned();
            self.restart(&arena).await?;
            restarted.push(id);
        }
        Ok(restarted)
    }

    /// Returns the shared spend & session-pool ledger for this host.
    pub fn spend_ledger(&self) -> &Arc<crate::spend::BattleSpendLedger> {
        &self.spend_ledger
    }

    /// Updates the synced session pool budget for `level` across this host's spend ledger and
    /// any independently constructed finisher director.
    pub fn update_pool_budget(&self, level: &str, budget: crate::spend::BattlePoolBudget) {
        self.spend_ledger.update_pool_budget(level, budget);
        if let Some(finisher) = &self.finisher
            && !Arc::ptr_eq(&self.spend_ledger, finisher.spend_ledger())
        {
            finisher.spend_ledger().update_pool_budget(level, budget);
        }
    }

    /// Returns all completed battle spend records (video, narration LLM & TTS, music) and active
    /// in-flight job count for `level`.
    pub fn spend_for_level(&self, level: &str) -> crate::spend::BattleSpendList {
        self.spend_for_level_after(level, None)
    }

    /// Returns completed battle spend records for `level` strictly above `after_id` (or all
    /// records when `after_id` is `None`) plus active in-flight job count.
    pub fn spend_for_level_after(
        &self,
        level: &str,
        after_id: Option<u64>,
    ) -> crate::spend::BattleSpendList {
        let mut combined = self.spend_ledger.records_for_level_after(level, after_id);
        let cutoff = after_id.unwrap_or(0);
        if let Some(finisher) = &self.finisher
            && !Arc::ptr_eq(&self.spend_ledger, finisher.spend_ledger())
        {
            let extra = finisher.spend_for_level(level);
            combined
                .records
                .extend(extra.records.into_iter().filter(|rec| rec.id > cutoff));
            combined.pending_count = combined.pending_count.saturating_add(extra.pending_count);
        }
        combined
    }

    /// Returns the bounded structured log sink shared by this host and its arenas.
    pub fn log_sink(&self) -> &Arc<LogSink> {
        &self.log_sink
    }

    /// Returns the live toggle registry for this host.
    pub fn toggles(&self) -> &Arc<ToggleRegistry> {
        &self.toggles
    }

    /// Returns the bounded in-memory custom standee store for this host.
    pub fn standees(&self) -> &Arc<crate::standee::StandeeStore> {
        &self.standees
    }

    /// Returns the bounded in-memory custom Mixamo-rigged `.glb` model store for this host.
    pub fn custom_models(&self) -> &Arc<crate::custom_model::CustomModelStore> {
        &self.custom_models
    }

    /// Returns the verified SRD 5.2.1 monster catalog loaded from `assets/battle/data/monsters`.
    pub fn srd_monsters(&self) -> &SrdMonsterCatalog {
        &self.srd_monsters
    }

    /// Records a structured battle event into [`LogSink`] and forwards it to `df_observe`.
    pub fn log_structured(
        &self,
        subsystem: &str,
        level: &str,
        event: &str,
        message: impl Into<String>,
        fields: serde_json::Map<String, serde_json::Value>,
    ) {
        self.log_sink
            .record_event(subsystem, level, event, message, fields);
    }

    /// Applies a live toggle mutation to running arenas when applicable, returning how many
    /// arenas were updated.
    pub(crate) async fn apply_live_toggle(&self, toggle: &ToggleEntry) -> usize {
        if toggle.key == "paused" {
            let arenas: Vec<Arc<Arena>> = self.arenas.lock().await.values().cloned().collect();
            for arena in &arenas {
                arena.set_paused(Some(toggle.enabled));
            }
            return arenas.len();
        }
        0
    }

    /// Bumps the monotonic state version, waking all active gRPC stream watchers.
    pub(crate) fn notify_state_changed(&self) {
        self.host_revision.fetch_add(1, Ordering::Release);
        self.state_version.send_modify(|version| {
            *version = version.wrapping_add(1);
        });
    }

    /// Subscribes to monotonic battle state-version changes.
    pub(crate) fn subscribe_state_version(&self) -> tokio::sync::watch::Receiver<u64> {
        self.state_version.subscribe()
    }

    /// Reserves one active `/battle/grpc` WebSocket tunnel slot, released when the permit drops.
    pub(crate) fn try_acquire_grpc_tunnel(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        Arc::clone(&self.grpc_tunnel_slots).try_acquire_owned().ok()
    }

    /// Reserves both a global and per-key `/battle/grpc` WebSocket tunnel slot, capping each peer
    /// or seat grant bucket at [`crate::grpc::MAX_ACTIVE_GRPC_TUNNELS_PER_KEY`].
    pub(crate) fn try_acquire_grpc_tunnel_for(&self, key: &str) -> Option<GrpcTunnelPermit> {
        let mut counts = self
            .grpc_tunnels_by_key
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let active = counts.get(key).copied().unwrap_or(0);
        if active >= crate::grpc::MAX_ACTIVE_GRPC_TUNNELS_PER_KEY {
            return None;
        }
        let global = self.try_acquire_grpc_tunnel()?;
        counts.insert(key.to_owned(), active + 1);
        Some(GrpcTunnelPermit {
            _global: global,
            per_key: Arc::clone(&self.grpc_tunnels_by_key),
            key: key.to_owned(),
        })
    }

    /// The host with `finisher` making clips of its battles' finishing moves.
    #[must_use]
    pub fn with_finisher(mut self, finisher: Option<Arc<FinisherDirector>>) -> Self {
        self.finisher = finisher;
        self
    }

    /// The finisher, when it is on.
    pub(crate) fn finisher(&self) -> Option<&FinisherDirector> {
        self.finisher.as_deref()
    }

    /// Starts `level`'s battle now with an explicit `preset` override and `party`'s hero sheets.
    pub async fn start_preset(
        &self,
        level: &str,
        preset: String,
        party: Vec<serde_json::Value>,
    ) -> Result<(), BattleHostError> {
        self.start_preset_with_states(level, preset, party, Vec::new())
            .await
    }

    /// Starts `level`'s battle with an explicit `preset` override, `party` hero sheets, and
    /// initial [`HeroBattleState`] resources applied before tick 1.
    pub async fn start_preset_with_states(
        &self,
        level: &str,
        preset: String,
        party: Vec<serde_json::Value>,
        hero_states: Vec<HeroBattleState>,
    ) -> Result<(), BattleHostError> {
        self.start_preset_with_states_and_claims(level, preset, party, hero_states, Vec::new())
            .await
            .map(|_| ())
    }

    /// Starts `level`'s battle with an explicit `preset` override, `party` hero sheets, initial
    /// [`HeroBattleState`] resources, and pre-claimed hero ids applied atomically before step 0.
    /// Returns how many spawned player heroes were pre-claimed.
    pub async fn start_preset_with_states_and_claims(
        &self,
        level: &str,
        preset: String,
        party: Vec<serde_json::Value>,
        hero_states: Vec<HeroBattleState>,
        claimed_heroes: Vec<String>,
    ) -> Result<usize, BattleHostError> {
        let init = LaunchInit {
            fresh_seed: true,
            hero_states,
            claimed_heroes,
            ..LaunchInit::default()
        };
        self.start_with_launch_init(level, Some(preset), party, init)
            .await
    }

    /// Starts `level`'s battle with full [`LaunchInit`] options (dynamic encounter roster,
    /// initial hero states, pre-claimed heroes, and custom combatant visuals).
    pub(crate) async fn start_with_launch_init(
        &self,
        level: &str,
        preset: Option<String>,
        party: Vec<serde_json::Value>,
        init: LaunchInit,
    ) -> Result<usize, BattleHostError> {
        let mut arenas = self.arenas.lock().await;
        let replaced = arenas.remove(level);
        let arena = self
            .launch_with_preset_and_init(level, preset, party, init)
            .await?;
        let claimed = arena.initial_claimed_count();
        arenas.insert(level.to_owned(), arena);
        drop(arenas);
        if let Some(replaced) = replaced {
            retire(replaced).await;
        }
        self.notify_state_changed();
        Ok(claimed)
    }

    /// Starts `level`'s battle now with `party`'s hero sheets (the schema the table host writes),
    /// in place of any battle running there, which is stopped. It is recorded and paced like any
    /// other, and its phones play it through [`play_router`].
    pub async fn start(
        &self,
        level: &str,
        party: Vec<serde_json::Value>,
    ) -> Result<(), BattleHostError> {
        self.start_with_states(level, party, Vec::new()).await
    }

    /// Starts `level`'s battle with `party` hero sheets and initial [`HeroBattleState`] resources
    /// applied before tick 1.
    pub async fn start_with_states(
        &self,
        level: &str,
        party: Vec<serde_json::Value>,
        hero_states: Vec<HeroBattleState>,
    ) -> Result<(), BattleHostError> {
        self.start_with_states_and_claims(level, party, hero_states, Vec::new())
            .await
            .map(|_| ())
    }

    /// Starts `level`'s battle with `party` hero sheets, initial [`HeroBattleState`] resources,
    /// and pre-claimed hero ids applied atomically before step 0. Returns how many spawned player
    /// heroes were pre-claimed.
    pub async fn start_with_states_and_claims(
        &self,
        level: &str,
        party: Vec<serde_json::Value>,
        hero_states: Vec<HeroBattleState>,
        claimed_heroes: Vec<String>,
    ) -> Result<usize, BattleHostError> {
        let init = LaunchInit {
            fresh_seed: true,
            hero_states,
            claimed_heroes,
            ..LaunchInit::default()
        };
        self.start_with_launch_init(level, self.active_preset(), party, init)
            .await
    }

    /// Extracts live [`BattleHeroStatesView`] for `level` from its running battle snapshot.
    pub async fn hero_states_view(
        &self,
        level: &str,
        allow_spawn: bool,
    ) -> Result<BattleHeroStatesView, BattleHostError> {
        let arena = self.arena_for_read(level, allow_spawn).await?;
        let snapshot = arena.snapshot().await.map_err(BattleHostError::Battle)?;
        let phase = snapshot
            .state
            .as_ref()
            .and_then(|s| s.get("phase"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("starting")
            .to_owned();
        let winner = snapshot
            .state
            .as_ref()
            .and_then(|s| s.get("winner"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let round = snapshot
            .turn
            .as_ref()
            .and_then(|t| t.get("round"))
            .and_then(serde_json::Value::as_u64)
            .and_then(|r| u32::try_from(r).ok())
            .unwrap_or(0);
        Ok(BattleHeroStatesView {
            level: level.to_owned(),
            phase,
            winner,
            round,
            hero_states: extract_hero_states(&snapshot),
        })
    }

    /// How `level`'s battle ended: `None` while it runs, or when none was started there.
    pub async fn outcome(&self, level: &str) -> Result<Option<BattleOutcome>, BattleHostError> {
        let Some(arena) = self.running(level).await else {
            return Ok(None);
        };
        let snapshot = arena.snapshot().await.map_err(BattleHostError::Battle)?;
        Ok(BattleOutcome::of(&snapshot))
    }

    /// `level`'s battle feed events numbered after `after_seq`, oldest first: only the newest the
    /// runtime keeps (the last 64; the replay file holds every one). Empty when no battle runs
    /// there.
    pub async fn events(
        &self,
        level: &str,
        after_seq: u64,
    ) -> Result<Vec<FeedEvent>, BattleHostError> {
        let Some(arena) = self.running(level).await else {
            return Ok(Vec::new());
        };
        let snapshot = arena.snapshot().await.map_err(BattleHostError::Battle)?;
        Ok(snapshot
            .feed
            .into_iter()
            .filter(|event| event.seq > after_seq)
            .collect())
    }

    /// Stops `level`'s battle (its recording stays on disk); whether one was running.
    pub async fn stop(&self, level: &str) -> bool {
        let stopped = self.arenas.lock().await.remove(level);
        self.standees.clear_level(level);
        self.custom_models.clear_level(level);
        let was_running = stopped.is_some();
        if let Some(arena) = stopped {
            retire(arena).await;
            self.notify_state_changed();
            let mut fields = serde_json::Map::new();
            fields.insert("level".to_owned(), serde_json::json!(level));
            self.log_structured(
                "arena",
                "info",
                "arena_stop",
                format!("battle stopped on {level}"),
                fields,
            );
        }
        was_running
    }

    /// `level`'s battle when one is running; none is started.
    pub(crate) async fn running(&self, level: &str) -> Option<Arc<Arena>> {
        self.arenas.lock().await.get(level).cloned()
    }

    /// Next gauntlet wave offered to the Phone Hand when the heroes have won the current wave.
    pub(crate) async fn next_wave_offer(
        &self,
        level: &str,
        view: &df_battle_hand::wire::HandView,
    ) -> Option<df_battle_hand::wire::NextWaveOffer> {
        if view.phase != df_battle_hand::wire::HandPhase::Ended
            || view.winner.as_deref() != Some("heroes")
        {
            return None;
        }
        let book = self.gauntlets.lock().await;
        let session = book.get(level)?;
        let next = session.waves.get(session.current_wave + 1)?;
        Some(df_battle_hand::wire::NextWaveOffer {
            wave_number: session.current_wave + 2,
            total_waves: session.waves.len(),
            wave_title: next.title.clone(),
            boss_name: next.boss_name.clone(),
        })
    }

    /// Which phone may play which hero.
    pub(crate) fn seats(&self) -> &dyn HeroSeats {
        self.seats.as_ref()
    }

    /// The hero sheets new battles start with.
    fn party(&self) -> Vec<serde_json::Value> {
        self.party
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Reads the party's sheets again (a restart's), logging them when they changed; a sheet that
    /// cannot be read keeps the party as it was and is returned as the problem.
    async fn reread_party(&self) -> Result<(), String> {
        let Some(path) = self.settings.party.clone() else {
            return Ok(());
        };
        let heroes = tokio::task::spawn_blocking(move || read_party(&path))
            .await
            .map_err(|_| "reading the party was interrupted".to_owned())?
            .map_err(|error| error.to_string())?;
        let mut party = self
            .party
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *party != heroes {
            log_party(&heroes);
            *party = heroes;
        }
        Ok(())
    }

    /// Restarts `level`'s battle: a new one when the party changed since it started, else the
    /// running one from its start.
    async fn restart(&self, arena: &Arena) -> Result<(), String> {
        if arena.party() == self.party().as_slice()
            && arena.preset() == self.active_preset().as_deref()
        {
            return arena.reset().await.map_err(|error| error.to_string());
        }
        self.arenas.lock().await.remove(arena.level());
        match self.arena(arena.level()).await {
            Ok(_) => Ok(()),
            Err(BattleHostError::UnknownLevel) => Err("the level is gone".to_owned()),
            Err(BattleHostError::NotStarted) => Err("no active battle is running".to_owned()),
            Err(BattleHostError::Battle(error)) => Err(error.to_string()),
        }
    }

    pub fn catalog(&self) -> &LevelCatalog {
        &self.catalog
    }

    /// The page package directory.
    pub(crate) fn package_directory(&self) -> &FilePath {
        &self.package_directory
    }

    /// `file` of the page package.
    pub(crate) fn package_path(&self, file: &str) -> PathBuf {
        self.package_directory.join(file)
    }

    /// `level`'s battle for a phone; under signed seats, only an already-started arena is returned
    /// (preventing non-host clients from lazily spawning arenas), while open dev seats keep lazy
    /// start. Returns `None` (logged) when the battle is not active or cannot be reached.
    pub(crate) async fn hand_arena(&self, level: &str) -> Option<Arc<Arena>> {
        let allow_spawn = self.seats().check_host(&HeaderMap::new()).await.is_ok();
        match self.arena_for_read(level, allow_spawn).await {
            Ok(arena) => Some(arena),
            Err(refusal) => {
                let reason = match refusal {
                    BattleHostError::UnknownLevel => "no_level".to_owned(),
                    BattleHostError::NotStarted => "not_started".to_owned(),
                    BattleHostError::Battle(error) => format!("{:?}", error.to_string()),
                };
                record(format!(
                    "BATTLE hand refused level={} request=arena error={reason}",
                    sanitize_log_token(level)
                ));
                None
            }
        }
    }

    /// The battle assets folder (`assets/battle/`).
    pub(crate) fn assets_directory(&self) -> &FilePath {
        &self.settings.assets_directory
    }

    /// Returns `level`'s running arena when `allow_spawn` is false (returning
    /// [`BattleHostError::NotStarted`] if the level exists but has not been started), or lazily
    /// starts it when `allow_spawn` is true (host-authorized or open dev seats).
    pub(crate) async fn arena_for_read(
        &self,
        level: &str,
        allow_spawn: bool,
    ) -> Result<Arc<Arena>, BattleHostError> {
        if allow_spawn {
            return self.arena(level).await;
        }
        if let Some(arena) = self.running(level).await {
            return Ok(arena);
        }
        if self.floors.contains_key(level) {
            Err(BattleHostError::NotStarted)
        } else {
            Err(BattleHostError::UnknownLevel)
        }
    }

    /// `level`'s battle, started now with the host's party when it is not running yet.
    pub(crate) async fn arena(&self, level: &str) -> Result<Arc<Arena>, BattleHostError> {
        let mut arenas = self.arenas.lock().await;
        if let Some(arena) = arenas.get(level) {
            return Ok(Arc::clone(arena));
        }
        let arena = self.launch(level, self.party()).await?;
        arenas.insert(level.to_owned(), Arc::clone(&arena));
        Ok(arena)
    }

    /// A new battle on `level` with `party`'s heroes, recorded and paced.
    async fn launch(
        &self,
        level: &str,
        party: Vec<serde_json::Value>,
    ) -> Result<Arc<Arena>, BattleHostError> {
        self.launch_with_preset_and_init(level, self.active_preset(), party, LaunchInit::default())
            .await
    }

    async fn launch_with_preset_and_init(
        &self,
        level: &str,
        preset: Option<String>,
        party: Vec<serde_json::Value>,
        init: LaunchInit,
    ) -> Result<Arc<Arena>, BattleHostError> {
        let floor = self
            .floors
            .get(level)
            .ok_or(BattleHostError::UnknownLevel)?;
        let grid: Arc<dyn BattleGrid> = Arc::clone(floor) as Arc<dyn BattleGrid>;
        let scene_id = self
            .scene(level)
            .await
            .0
            .map_or_else(|| level.to_owned(), |scene| scene.scene_id);
        let source = ReplaySource {
            level: level.to_owned(),
            scene: scene_id,
            // Only draw at launch. Seeks, reconnects and replay loads retain
            // the recorded value. Keep integers exact for JSON and Lua.
            seed: if init.fresh_seed {
                use std::hash::{BuildHasher, RandomState};
                RandomState::new().hash_one((level, self.settings.seed)) & ((1_u64 << 53) - 1)
            } else {
                self.settings.seed
            },
            preset,
            party,
            directory: self.settings.replays_directory.clone(),
        };
        let arena = Arena::start_notifying_with_init(
            self.config(&source, grid),
            source,
            self.settings.tick,
            Arc::clone(&self.state_version),
            Arc::clone(&self.log_sink),
            Arc::clone(&self.toggles),
            LaunchInit {
                custom_models: Some(Arc::clone(&self.custom_models)),
                ..init
            },
        )
        .await
        .map_err(BattleHostError::Battle)?;
        let mut fields = serde_json::Map::new();
        fields.insert("level".to_owned(), serde_json::json!(level));
        fields.insert("seed".to_owned(), serde_json::json!(arena.seed()));
        fields.insert("tick_ms".to_owned(), serde_json::json!(arena.tick_ms()));
        fields.insert("paused".to_owned(), serde_json::json!(arena.paused()));
        fields.insert(
            "claimed".to_owned(),
            serde_json::json!(arena.initial_claimed_count()),
        );
        self.log_structured(
            "arena",
            "info",
            "arena_start",
            format!("battle started on {level}"),
            fields,
        );
        Ok(arena)
    }

    /// The battle `source` describes, on `grid`.
    fn config(&self, source: &ReplaySource, grid: Arc<dyn BattleGrid>) -> BattleConfig {
        BattleConfig {
            assets_root: self.settings.assets_directory.clone(),
            seed: source.seed,
            grid,
            level_id: source.level.clone(),
            scene_id: source.scene.clone(),
            preset: source.preset.clone(),
            party: source.party.clone(),
        }
    }

    /// Replaces `level`'s battle with saved replay `id`, shown from its step 0 and paused. The
    /// battle it replaces was recorded as it went, so nothing of it is lost.
    async fn load_replay(&self, level: &str, id: &str) -> Result<Arc<Arena>, BattleHostError> {
        let floor = self
            .floors
            .get(level)
            .ok_or(BattleHostError::UnknownLevel)?;
        let (directory, wanted) = (self.settings.replays_directory.clone(), id.to_owned());
        let recording = tokio::task::spawn_blocking(move || read_replay(&directory, &wanted))
            .await
            .map_err(|_| BattleHostError::Battle(ArenaError::Interrupted))?
            .map_err(|error| BattleHostError::Battle(ArenaError::Replay(error)))?;
        let header = &recording.header;
        if header.level != level {
            return Err(BattleHostError::Battle(ArenaError::Replay(
                ReplayError::OtherLevel {
                    id: header.id.clone(),
                    level: header.level.clone(),
                },
            )));
        }
        let source = ReplaySource {
            level: level.to_owned(),
            scene: header.scene.clone(),
            seed: header.seed,
            preset: header.preset.clone(),
            party: header.party.clone(),
            directory: self.settings.replays_directory.clone(),
        };
        let grid: Arc<dyn BattleGrid> = Arc::clone(floor) as Arc<dyn BattleGrid>;
        let mut arenas = self.arenas.lock().await;
        let arena = Arena::load_notifying(
            self.config(&source, grid),
            source,
            self.settings.tick,
            recording,
            Arc::clone(&self.state_version),
            Arc::clone(&self.log_sink),
            Arc::clone(&self.toggles),
        )
        .await
        .map_err(BattleHostError::Battle)?;
        arenas.insert(level.to_owned(), Arc::clone(&arena));
        drop(arenas);
        self.notify_state_changed();
        Ok(arena)
    }

    /// The scene manifest naming `level`, and the manifests that could not be read.
    pub(crate) async fn scene(&self, level: &str) -> (Option<SceneView>, Vec<String>) {
        let (assets, level) = (self.settings.assets_directory.clone(), level.to_owned());
        tokio::task::spawn_blocking(move || scene_for(&assets, &level))
            .await
            .unwrap_or_else(|_| {
                (
                    None,
                    vec!["the scene manifests could not be read".to_owned()],
                )
            })
    }

    /// The battles a dev action reaches: `level`'s (started if need be), or every running one.
    async fn targets(&self, level: Option<&str>) -> Result<Vec<Arc<Arena>>, BattleHostError> {
        match level {
            Some(level) => Ok(vec![self.arena(level).await?]),
            None => Ok(self.arenas.lock().await.values().cloned().collect()),
        }
    }
}

/// The level's grid: its voxels' open floor fitted by `fit`, or a flat grid over its bounds when it
/// has no voxel files or they are refused (logged). `None` (logged) when neither can be laid.
fn floor_of(catalog: &LevelCatalog, level: &CatalogLevel, fit: &GridFit) -> Option<FloorGrid> {
    let id = &level.entry.id;
    let level_root = catalog.level_directory(id)?;
    let read = |file: &str| {
        catalog
            .file_path(id, file)
            .ok()
            .and_then(|path| read_bounded_within(&level_root, &path, MAXIMUM_LEVEL_FILE_BYTES).ok())
    };
    if let (Some(json), Some(bin)) = (read(VOXEL_METADATA_FILE), read(VOXEL_TREE_FILE)) {
        match FloorGrid::from_voxels(&json, &bin, fit) {
            Ok(floor) => return Some(floor),
            Err(error) => record(format!(
                "BATTLE grid_fallback id={id} reason={}",
                error.key()
            )),
        }
    }
    match FloorGrid::flat(level.facts.bounds_min_m, level.facts.bounds_max_m) {
        Ok(floor) => Some(floor),
        Err(error) => {
            record(format!(
                "BATTLE level unplayable id={id} reason={}",
                error.key()
            ));
            None
        }
    }
}

/// Drops a battle that was taken out of the host on the blocking pool: the last handle joins its
/// runtime's owner thread, which may be finishing a tick.
async fn retire(arena: Arc<Arena>) {
    // A drop that panicked has nothing left to stop.
    let _ = tokio::task::spawn_blocking(move || drop(arena)).await;
}

/// Maximum request body size accepted by battle host HTTP routes.
const BATTLE_ROUTE_BODY_LIMIT_BYTES: usize = 64 * 1024;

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

async fn csrf_guard(request: Request, next: Next) -> Response {
    if !matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    ) && let Err(reason) = validate_mutating_request_headers(request.headers())
    {
        return (StatusCode::FORBIDDEN, reason).into_response();
    }
    next.run(request).await
}

async fn security_headers(request: Request, next: Next) -> Response {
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

/// The routes a table mounts: the TV page and its package, the levels and their files, the
/// battle's state, a square's inspection, the effects library and its timing log, the timeline
/// view, and the phone page with its view, claim, release and act requests (each checked against
/// the host's [`HeroSeats`]).
pub fn play_router(host: Arc<BattleHost>) -> Router {
    Router::new()
        .route(path::PAGE, get(page))
        .route(path::CREATOR_PAGE, get(creator_page))
        .route(path::CREATOR_STAGE, get(creator_stage))
        .route(path::PACKAGE_FILE, get(package_file))
        .route(path::LEVELS, get(levels))
        .route(path::LEVEL_FILE, get(level_file))
        .route(path::STATE, get(battle_state))
        .route("/battle/launch/{level}", post(host_launch))
        .route("/battle/hero-states/{level}", get(battle_hero_states))
        .route(path::INSPECT, get(inspect))
        .route(path::VFX_FILE, get(vfx::file))
        .route(path::MODEL_FILE, get(models::file))
        .route(path::WEAPON_FILE, get(weapons::file))
        .route(path::ENVIRONMENT_FILE, get(environments::file))
        .route(path::CLOTH_FILE, get(crate::cloth::file))
        .route(
            path::STANDEE,
            get(crate::standee::get_standee)
                .post(crate::standee::upload_standee)
                .layer(DefaultBodyLimit::max(
                    crate::standee::MAXIMUM_STANDEE_SOURCE_BYTES,
                )),
        )
        .route(
            path::CUSTOM_MODEL,
            get(crate::custom_model::get_model)
                .post(crate::custom_model::upload_model)
                .layer(DefaultBodyLimit::max(
                    crate::custom_model::MAXIMUM_CUSTOM_MODEL_BYTES,
                )),
        )
        .route(path::VFX_LOG, post(vfx::log))
        .route(path::AUDIO_FILE, get(audio::file))
        .route(path::AUDIO_LOG, post(audio::log))
        .route(path::MUSIC_FILE, get(crate::tempo::music_file))
        .route(path::NARRATION_FILE, get(crate::narration::clip_file))
        .route(timeline::path::TIMELINE, get(timeline_view))
        .route(hand_path::PAGE, get(hand::routes::page))
        .route(hand_path::VIEW, get(hand::routes::view))
        .route(hand_path::CLAIM, post(hand::routes::claim))
        .route(hand_path::RELEASE, post(hand::routes::release))
        .route(hand_path::ACT, post(hand::routes::act))
        .route(hand_path::ROLL, post(hand::routes::roll))
        .route(finisher_path::LIST, get(finisher::routes::list))
        .route(finisher_path::CLIP, get(finisher::routes::clip))
        .route(finisher_path::LOG, post(finisher::routes::log))
        .route(finisher::routes::SPEND_PATH, get(finisher::routes::spend))
        .route(
            finisher::routes::POOL_PATH,
            post(finisher::routes::update_pool),
        )
        .route("/battle/gauntlet/{level}", get(gauntlet_status))
        .route(hand_path::NEXT_WAVE, post(gauntlet_play_next))
        .route(crate::grpc::GRPC_PATH, get(crate::grpc::ws_upgrade))
        .route(
            "/healthz",
            get(|| async { axum::Json(serde_json::json!({ "status": "ok" })) }),
        )
        .route(
            "/readyz",
            get(|State(host): State<Arc<BattleHost>>| async move {
                axum::Json(serde_json::json!({
                    "status": "ready",
                    "levels": host.catalog().levels().len(),
                }))
            }),
        )
        .layer(DefaultBodyLimit::max(BATTLE_ROUTE_BODY_LIMIT_BYTES))
        .layer(middleware::from_fn(csrf_guard))
        .layer(middleware::from_fn(security_headers))
        .with_state(host)
}

/// The development controls a table does not mount: restart, one turn, pause, the replay list,
/// seeking, resuming, loading a saved replay, and the MCP control endpoint.
pub fn dev_router(host: Arc<BattleHost>) -> Router {
    Router::new()
        .route(crate::mcp::MCP_PATH, post(crate::mcp::handle_mcp))
        .route(path::RESET, post(dev_reset))
        .route(
            "/dev/battle/config",
            get(dev_config_get).post(dev_config_set),
        )
        .route("/dev/battle/combatant/add", post(dev_combatant_add))
        .route("/dev/battle/combatant/remove", post(dev_combatant_remove))
        .route(
            "/dev/battle/hero-states/{level}",
            get(dev_battle_hero_states),
        )
        .route(path::STEP, post(dev_step))
        .route(path::PAUSE, post(dev_pause))
        .route(path::AUDIO_MIX, post(audio::save_mix))
        .route(timeline::path::SEEK, post(timeline_seek))
        .route(timeline::path::RESUME, post(timeline_resume))
        .route(timeline::path::REPLAYS, get(replays))
        .route(timeline::path::LOAD, post(replay_load))
        .route("/dev/battle/gauntlet/{level}/start", post(gauntlet_start))
        .route("/dev/battle/gauntlet/{level}/next", post(gauntlet_next))
        .route(
            finisher_path::DEV,
            get(finisher::routes::dev_view).post(finisher::routes::ask),
        )
        .layer(DefaultBodyLimit::max(BATTLE_ROUTE_BODY_LIMIT_BYTES))
        .layer(middleware::from_fn(csrf_guard))
        .layer(middleware::from_fn(security_headers))
        .with_state(host)
}

/// Why a file could not be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SendError {
    Missing,
    TooLarge,
}

/// Reads `candidate` only if its canonicalized path remains inside canonicalized `root`, is a
/// regular file (never following symlinks outside `root`), and does not exceed `max_bytes`.
pub(crate) fn read_bounded_within(
    root: &FilePath,
    candidate: &FilePath,
    max_bytes: u64,
) -> Result<Vec<u8>, SendError> {
    let canonical_root = std::fs::canonicalize(root).map_err(|_| SendError::Missing)?;
    let canonical_candidate = std::fs::canonicalize(candidate).map_err(|_| SendError::Missing)?;
    if !canonical_candidate.starts_with(&canonical_root) {
        return Err(SendError::Missing);
    }
    let metadata = std::fs::metadata(&canonical_candidate).map_err(|_| SendError::Missing)?;
    if !metadata.is_file() {
        return Err(SendError::Missing);
    }
    if metadata.len() > max_bytes {
        return Err(SendError::TooLarge);
    }
    std::fs::read(&canonical_candidate).map_err(|_| SendError::Missing)
}

fn content_type(file: &str) -> &'static str {
    match file.rsplit_once('.').map(|(_, extension)| extension) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("json") => "application/json",
        Some("webp") => "image/webp",
        Some("glb") => "model/gltf-binary",
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("wav") => "audio/wav",
        Some("mp4") => "video/mp4",
        _ => "application/octet-stream",
    }
}

/// Cache policy applied to files served by [`send_file_cached`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CachePolicy {
    /// Content-immutable battle assets (normalized starter weapon `.glb` meshes).
    Immutable,
    /// Static battle assets (`/pkg/*`, `.glb`, `.clip.json`, `.webp`, audio, splats).
    StaticAsset,
    /// Manifests and HTML entrypoints that must revalidate via `ETag` (`304 Not Modified`).
    Revalidate,
}

impl CachePolicy {
    fn header_value(self) -> HeaderValue {
        match self {
            Self::Immutable => HeaderValue::from_static("public, max-age=86400, immutable"),
            Self::StaticAsset => HeaderValue::from_static("public, max-age=3600"),
            Self::Revalidate => HeaderValue::from_static("no-cache"),
        }
    }
}

fn etag_for_bytes(bytes: &[u8], suffix: Option<&str>) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(24);
    for byte in digest.iter().take(12) {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    match suffix {
        Some(tag) => format!("\"{hex}-{tag}\""),
        None => format!("\"{hex}\""),
    }
}

fn if_none_match_matches(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|raw| {
            raw.split(',').map(str::trim).any(|candidate| {
                candidate == "*" || candidate == etag || candidate.strip_prefix("W/") == Some(etag)
            })
        })
}

/// Sends the file at `candidate` after verifying canonical containment inside `root` (named `file`
/// for its Content-Type), emitting a strong `ETag`, answering `304 Not Modified` on
/// `If-None-Match`, and applying `policy`.
pub(crate) async fn send_file_cached(
    root: PathBuf,
    candidate: PathBuf,
    file: &str,
    policy: CachePolicy,
    headers: &HeaderMap,
) -> Response {
    let read = tokio::task::spawn_blocking(move || {
        read_bounded_within(&root, &candidate, MAXIMUM_LEVEL_FILE_BYTES).map(|bytes| {
            let etag = etag_for_bytes(&bytes, None);
            (bytes, etag)
        })
    })
    .await;
    match read {
        Ok(Ok((bytes, etag))) => {
            let cache_control = policy.header_value();
            if if_none_match_matches(headers, &etag) {
                let mut response = StatusCode::NOT_MODIFIED.into_response();
                let resp_headers = response.headers_mut();
                if let Ok(value) = HeaderValue::from_str(&etag) {
                    resp_headers.insert(header::ETAG, value);
                }
                resp_headers.insert(header::CACHE_CONTROL, cache_control);
                return response;
            }
            let mut response =
                ([(header::CONTENT_TYPE, content_type(file))], bytes).into_response();
            let resp_headers = response.headers_mut();
            resp_headers.insert(header::CACHE_CONTROL, cache_control);
            if let Ok(value) = HeaderValue::from_str(&etag) {
                resp_headers.insert(header::ETAG, value);
            }
            response
        }
        Ok(Err(SendError::Missing)) => StatusCode::NOT_FOUND.into_response(),
        Ok(Err(SendError::TooLarge)) => StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn page(State(host): State<Arc<BattleHost>>, headers: HeaderMap) -> Response {
    send_file_cached(
        host.package_directory.clone(),
        host.package_directory.join(PAGE_FILE),
        PAGE_FILE,
        CachePolicy::Revalidate,
        &headers,
    )
    .await
}

async fn creator_page(State(host): State<Arc<BattleHost>>, headers: HeaderMap) -> Response {
    send_file_cached(
        host.package_directory.clone(),
        host.package_directory.join(CREATOR_PAGE_FILE),
        CREATOR_PAGE_FILE,
        CachePolicy::Revalidate,
        &headers,
    )
    .await
}

/// Lightweight splat stage metadata for the Character Creator (no gameplay arena started).
async fn creator_stage(State(host): State<Arc<BattleHost>>) -> Response {
    let mut list = host.catalog.list();
    if let Some(default) = host.active_level() {
        list.levels.sort_by_key(|level| level.id != default);
    }
    let mut stages = Vec::with_capacity(list.levels.len());
    for mut level in list.levels {
        let stage_point = if let Some(floor) = host.floors.get(&level.id) {
            level.drape_cm = floor.drape_cm();
            let grid = floor.view();
            let mid_col = f32::from(grid.cols) * 0.5;
            let mid_row = f32::from(grid.rows) * 0.5;
            // Centre the preview on an open floor square.
            let best = floor
                .open_squares()
                .into_iter()
                .min_by(|&(c1, r1), &(c2, r2)| {
                    let d1 = (f32::from(c1) - mid_col).hypot(f32::from(r1) - mid_row);
                    let d2 = (f32::from(c2) - mid_col).hypot(f32::from(r2) - mid_row);
                    d1.total_cmp(&d2)
                });
            if let Some((col, row)) = best {
                let y = floor.floor_height(col, row).unwrap_or(grid.origin_m[1]);
                [
                    grid.origin_m[0] + (f32::from(col) + 0.5) * grid.square_m,
                    y,
                    grid.origin_m[2] + (f32::from(row) + 0.5) * grid.square_m,
                ]
            } else {
                [
                    grid.origin_m[0] + mid_col * grid.square_m,
                    grid.origin_m[1],
                    grid.origin_m[2] + mid_row * grid.square_m,
                ]
            }
        } else {
            [0.0, 0.0, 0.0]
        };
        let (scene_view, _) = host.scene(&level.id).await;
        let grade = scene_view
            .as_ref()
            .and_then(|s| s.grade)
            .unwrap_or_default();
        let patina = scene_view
            .as_ref()
            .and_then(|s| s.patina)
            .unwrap_or_default();
        stages.push(df_battlefield::wire::CreatorStageEntry {
            level,
            stage_point,
            grade,
            patina,
        });
    }
    Json(df_battlefield::wire::CreatorStageList { stages }).into_response()
}

async fn package_file(
    State(host): State<Arc<BattleHost>>,
    Path(file): Path<String>,
    headers: HeaderMap,
) -> Response {
    let valid = !file.starts_with('.')
        && file
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'));
    if !valid {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let root = host.package_directory.clone();
    let path = root.join(&file);
    let preferred = if df_table_host::playground::encoding::is_compressible_extension(&file) {
        df_table_host::playground::encoding::preferred_encodings_from_headers(&headers)
    } else {
        df_table_host::playground::encoding::PreferredEncodings::default()
    };
    let read = tokio::task::spawn_blocking(move || {
        use std::io::Read as _;
        let base_bytes = read_bounded_within(&root, &path, MAXIMUM_LEVEL_FILE_BYTES)?;
        for encoding in preferred.iter() {
            if let Some((mut sibling, metadata)) =
                df_table_host::playground::encoding::open_precompressed_file(
                    &root,
                    &path,
                    encoding,
                    MAXIMUM_LEVEL_FILE_BYTES,
                )
            {
                let mut compressed = Vec::with_capacity(metadata.len() as usize);
                if sibling.read_to_end(&mut compressed).is_ok() && !compressed.is_empty() {
                    let etag = etag_for_bytes(&compressed, Some(encoding.header_value()));
                    return Ok((compressed, Some(encoding), etag));
                }
            }
        }
        let etag = etag_for_bytes(&base_bytes, None);
        Ok((base_bytes, None, etag))
    })
    .await;
    match read {
        Ok(Ok((bytes, encoding, etag))) => {
            let policy = if file.ends_with(".html") {
                CachePolicy::Revalidate
            } else {
                CachePolicy::StaticAsset
            };
            let cache_control = policy.header_value();
            if if_none_match_matches(&headers, &etag) {
                let mut response = StatusCode::NOT_MODIFIED.into_response();
                let resp_headers = response.headers_mut();
                resp_headers.insert(header::CACHE_CONTROL, cache_control);
                if let Ok(value) = HeaderValue::from_str(&etag) {
                    resp_headers.insert(header::ETAG, value);
                }
                if df_table_host::playground::encoding::is_compressible_extension(&file) {
                    resp_headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
                }
                return response;
            }
            let mut response =
                ([(header::CONTENT_TYPE, content_type(&file))], bytes).into_response();
            let resp_headers = response.headers_mut();
            resp_headers.insert(header::CACHE_CONTROL, cache_control);
            if let Ok(value) = HeaderValue::from_str(&etag) {
                resp_headers.insert(header::ETAG, value);
            }
            if df_table_host::playground::encoding::is_compressible_extension(&file) {
                resp_headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
            }
            if let Some(encoding) = encoding {
                resp_headers.insert(
                    header::CONTENT_ENCODING,
                    HeaderValue::from_static(encoding.header_value()),
                );
            }
            response
        }
        Ok(Err(SendError::Missing)) => StatusCode::NOT_FOUND.into_response(),
        Ok(Err(SendError::TooLarge)) => StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// The served levels, the default level first: the pages show the first when asked for none.
async fn levels(State(host): State<Arc<BattleHost>>) -> Response {
    let mut list = host.catalog.list();
    if let Some(default) = host.active_level() {
        list.levels.sort_by_key(|level| level.id != default);
    }
    for level in &mut list.levels {
        if let Some(floor) = host.floors.get(&level.id) {
            level.drape_cm = floor.drape_cm();
        }
    }
    Json(list).into_response()
}

async fn level_file(
    State(host): State<Arc<BattleHost>>,
    Path((level, file)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match host.catalog.file_path(&level, &file) {
        Ok(path) => {
            let Some(root) = host.catalog.level_directory(&level) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            send_file_cached(root, path, &file, CachePolicy::StaticAsset, &headers).await
        }
        Err(error) => {
            let reason = match error {
                FileError::UnknownLevel => "unknown_level",
                FileError::InvalidPath => "invalid_path",
            };
            record(format!(
                "BATTLE file_refused level={} reason={reason}",
                sanitize_log_token(&level)
            ));
            match error {
                FileError::UnknownLevel => StatusCode::NOT_FOUND.into_response(),
                FileError::InvalidPath => StatusCode::BAD_REQUEST.into_response(),
            }
        }
    }
}

fn refused(level: &str, refusal: BattleHostError) -> Response {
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

/// Why serializing a shared `WatchBattle` snapshot failed.
#[derive(Debug)]
pub(crate) enum WatchJsonError {
    Host(BattleHostError),
    Serialize(serde_json::Error),
}

impl BattleHost {
    /// Returns the per-level cache slot for `level` without holding the outer map lock across
    /// any `.await`.
    fn level_view_cache_slot(&self, level: &str) -> LevelViewCacheSlot {
        let mut map = self
            .battle_view_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(
            map.entry(level.to_owned())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(None))),
        )
    }

    /// Returns the cached serialized `BattleView` JSON and log summary for `level`, coalescing
    /// concurrent HTTP and gRPC `WatchBattle` readers on the same battle revision into one
    /// snapshot build and JSON serialization without blocking other levels.
    pub(crate) async fn cached_battle_json(
        &self,
        level: &str,
        allow_spawn: bool,
    ) -> Result<(Arc<Vec<u8>>, BattleViewLogSummary), WatchJsonError> {
        let (json, summary, _etag) = self
            .cached_battle_json_with_etag(level, allow_spawn)
            .await?;
        Ok((json, summary))
    }

    async fn cached_battle_json_with_etag(
        &self,
        level: &str,
        allow_spawn: bool,
    ) -> Result<(Arc<Vec<u8>>, BattleViewLogSummary, String), WatchJsonError> {
        let arena = self
            .arena_for_read(level, allow_spawn)
            .await
            .map_err(WatchJsonError::Host)?;
        let key = BattleViewCacheKey {
            arena_id: arena.id(),
            arena_revision: arena.revision(),
            host_revision: self.host_revision.load(Ordering::Acquire),
            audio_enabled: self.toggles.is_enabled("audio_enabled"),
            fog_of_war: self.toggles.is_enabled("fog_of_war"),
            scene_fingerprint: manifests_fingerprint(&self.settings.assets_directory),
        };
        let slot = self.level_view_cache_slot(level);
        let mut cached = slot.lock().await;
        let previous_capacity = match cached.as_ref() {
            Some(entry) if entry.key == key => {
                return Ok((
                    Arc::clone(&entry.json),
                    entry.summary.clone(),
                    entry.etag.clone(),
                ));
            }
            Some(entry) => entry.json.len(),
            None => 4096,
        };
        let view = self
            .build_battle_view_for_arena(level, &arena)
            .await
            .map_err(WatchJsonError::Host)?;
        let summary = BattleViewLogSummary {
            phase: view.phase.clone(),
            round: view.round,
            active: view.active.clone(),
            combatants: view.combatants.len(),
            feed_seq: view.feed.last().map_or(0, |line| line.seq),
            script_error: view.script_error.is_some(),
            reload_error: view.reload.error.is_some(),
        };
        let etag = format!(
            "\"b-{}-{}-{}-{}-{}\"",
            key.arena_id,
            key.arena_revision,
            key.host_revision,
            u8::from(key.audio_enabled),
            u8::from(key.fog_of_war),
        );
        let mut encoded = Vec::with_capacity(previous_capacity);
        serde_json::to_writer(&mut encoded, &view).map_err(WatchJsonError::Serialize)?;
        let shared = Arc::new(encoded);
        *cached = Some(CachedBattleView {
            key,
            etag: etag.clone(),
            json: Arc::clone(&shared),
            summary: summary.clone(),
        });
        Ok((shared, summary, etag))
    }

    fn should_log_state_served(&self, level: &str, summary: &BattleViewLogSummary) -> bool {
        let mut guard = self
            .last_state_served
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.get(level) == Some(summary) {
            return false;
        }
        guard.insert(level.to_owned(), summary.clone());
        true
    }

    /// Returns the serialized `BattleView` JSON for `(level, _version)`, coalescing concurrent
    /// `WatchBattle` fan-out subscribers on the same battle revision into one build and
    /// serialization.
    pub(crate) async fn watch_battle_json(
        &self,
        level: &str,
        _version: u64,
        allow_spawn: bool,
    ) -> Result<Arc<Vec<u8>>, WatchJsonError> {
        self.cached_battle_json(level, allow_spawn)
            .await
            .map(|(json, _)| json)
    }

    async fn build_battle_view_for_arena(
        &self,
        level: &str,
        arena: &Arc<Arena>,
    ) -> Result<df_battlefield::wire::BattleView, BattleHostError> {
        let (snapshot, waiting_on) = arena
            .snapshot_and_waiting()
            .await
            .map_err(BattleHostError::Battle)?;
        let Some(floor) = self.floors.get(level) else {
            return Err(BattleHostError::UnknownLevel);
        };
        let (scene, scene_problems) = self.scene(level).await;
        let mut view = battle_view(
            &snapshot,
            ViewContext {
                level,
                grid: floor.view(),
                floor: Some(floor),
                paused: arena.paused(),
                tick_ms: arena.tick_ms(),
                scene,
                scene_problems,
                data_failures: arena.data_failures(&snapshot),
            },
        );
        view.music = if self.toggles.is_enabled("audio_enabled") {
            arena.music(&snapshot)
        } else {
            None
        };
        if self.toggles.is_enabled("fog_of_war") {
            arena.apply_visibility(floor, &mut view);
        }
        view.waiting_on = waiting_on;
        self.apply_combatant_visuals(level, arena, &mut view.combatants);
        view.dice_rolls = arena.dice_rolls_shared(Arc::clone(&snapshot), &view).await;
        view.opening = arena.opening(&view.dice_rolls);
        view.narration = arena.narration();
        {
            let book = self.gauntlets.lock().await;
            if let Some(session) = book.get(level) {
                let wave = session.wave();
                view.gauntlet = Some(df_battlefield::wire::GauntletHudView {
                    wave_number: session.current_wave + 1,
                    total_waves: session.waves.len(),
                    wave_title: wave.title.clone(),
                    boss_name: wave.boss_name.clone(),
                    tension: session.story.steering.tension,
                });
            }
        }
        if let Some(finisher) = self.finisher() {
            let place = self
                .catalog
                .level(level)
                .map_or(level, |entry| entry.entry.name.as_str());
            finisher.observe(
                level,
                &snapshot,
                &view.combatants,
                view.scene.as_ref(),
                place,
            );
        }
        Ok(view)
    }

    /// Builds the `HandView` for `level` and optional `hero` (reused by both HTTP
    /// `GET /battle/hand/{level}` and gRPC `BattleService.WatchHand`).
    pub(crate) async fn build_hand_view(
        &self,
        level: &str,
        hero: Option<String>,
        allow_spawn: bool,
    ) -> Result<df_battle_hand::wire::HandView, BattleHostError> {
        let arena = self.arena_for_read(level, allow_spawn).await?;
        let mut answer = arena
            .hand(hero, None)
            .await
            .map_err(BattleHostError::Battle)?;
        answer.view.next_wave = self.next_wave_offer(level, &answer.view).await;
        self.apply_hand_visuals(level, &arena, &mut answer.view);
        Ok(answer.view)
    }

    /// Resolves the effective [`CombatantVisual`] for `(level, combatant_id)`, combining launch
    /// visuals with any cached `$0` keyed standee in [`Self::standees`] or custom Mixamo `.glb`
    /// model in [`Self::custom_models`].
    pub(crate) fn resolved_visual(
        &self,
        level: &str,
        arena: &Arena,
        combatant_id: &str,
    ) -> Option<CombatantVisual> {
        let mut visual = arena
            .visuals()
            .get(combatant_id)
            .cloned()
            .unwrap_or_default();
        if visual.standee_url.is_none() && self.standees.has(level, combatant_id) {
            visual.standee_url = Some(standee_address(level, combatant_id));
        }
        if visual.model_url.is_none() && self.custom_models.has(level, combatant_id) {
            visual.model_url = Some(custom_model_address(level, combatant_id));
        }
        if !visual.is_empty() {
            Some(visual)
        } else {
            None
        }
    }

    /// Looks up a previously completed `df-battle-hand` reply for
    /// `(level, arena_id, hero, req_id)`.
    pub(crate) fn hand_idempotent_lookup(
        &self,
        level: &str,
        arena_id: u64,
        hero: &str,
        request_id: &str,
    ) -> Option<HandReply> {
        let key = (
            level.to_owned(),
            arena_id,
            hero.to_owned(),
            request_id.to_owned(),
        );
        self.hand_idempotency
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&key)
    }

    /// Stores a completed `df-battle-hand` reply under `(level, arena_id, hero, req_id)`.
    pub(crate) fn hand_idempotent_store(
        &self,
        level: &str,
        arena_id: u64,
        hero: &str,
        request_id: &str,
        reply: HandReply,
    ) {
        let key = (
            level.to_owned(),
            arena_id,
            hero.to_owned(),
            request_id.to_owned(),
        );
        self.hand_idempotency
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key, reply);
    }

    fn apply_combatant_visuals(
        &self,
        level: &str,
        arena: &Arena,
        combatants: &mut [df_battlefield::wire::CombatantView],
    ) {
        for combatant in combatants {
            let stats_loadout = combatant
                .visual
                .as_mut()
                .and_then(|existing| existing.loadout.take());
            let mut resolved = self.resolved_visual(level, arena, &combatant.id);
            if let Some(loadout) = stats_loadout {
                match &mut resolved {
                    Some(visual) if visual.loadout.is_none() => visual.loadout = Some(loadout),
                    Some(_) => {}
                    None => {
                        resolved = Some(CombatantVisual {
                            loadout: Some(loadout),
                            ..CombatantVisual::default()
                        });
                    }
                }
            }
            combatant.visual = resolved;
        }
    }

    /// Populates custom hero/NPC portrait, standee, 3D model, and animation profile metadata on a
    /// [`df_battle_hand::wire::HandView`].
    pub(crate) fn apply_hand_visuals(
        &self,
        level: &str,
        arena: &Arena,
        view: &mut df_battle_hand::wire::HandView,
    ) {
        let to_hand = |visual: CombatantVisual| df_battle_hand::wire::CombatantVisual {
            portrait_url: visual.portrait_url,
            standee_url: visual.standee_url,
            visual_condition: visual.visual_condition,
            model_url: visual.model_url,
            class_id: visual.class_id,
            species_id: visual.species_id,
            anim_style: visual.anim_style,
            loadout: visual
                .loadout
                .map(|loadout| df_battle_hand::wire::WeaponLoadout {
                    main_hand: loadout.main_hand,
                    off_hand: loadout.off_hand,
                    ranged: loadout.ranged,
                    focus: loadout.focus,
                    versatile_two_handed: loadout.versatile_two_handed,
                }),
        };
        for hero in &mut view.heroes {
            hero.visual = self.resolved_visual(level, arena, &hero.id).map(to_hand);
        }
        for entry in &mut view.turn_order {
            entry.visual = self.resolved_visual(level, arena, &entry.id).map(to_hand);
        }
        if let Some(sheet) = view.sheet.as_mut() {
            sheet.visual = self.resolved_visual(level, arena, &sheet.id).map(to_hand);
            view.visual = sheet.visual.clone();
        }
    }
}

async fn battle_state(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
) -> Response {
    if host
        .seats()
        .check_telemetry_for_level(&headers, &level)
        .await
        .is_err()
    {
        return (
            StatusCode::FORBIDDEN,
            "seat or display authorization required",
        )
            .into_response();
    }
    let allow_spawn = host
        .seats()
        .check_host_for_level(&headers, &level)
        .await
        .is_ok();
    let (json, summary, etag) = match host.cached_battle_json_with_etag(&level, allow_spawn).await {
        Ok(cached) => cached,
        Err(WatchJsonError::Host(refusal)) => return refused(&level, refusal),
        Err(WatchJsonError::Serialize(error)) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("serialize battle view: {error}"),
            )
                .into_response();
        }
    };
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|tag| tag.trim() == etag)
    {
        return (StatusCode::NOT_MODIFIED, [(header::ETAG, etag)]).into_response();
    }
    if host.should_log_state_served(&level, &summary) {
        record(format!(
            "BATTLE state served level={} phase={} round={} active={} combatants={} feed={} \
script_error={} reload_error={}",
            sanitize_log_token(&level),
            summary.phase,
            summary.round,
            summary.active.as_deref().unwrap_or("none"),
            summary.combatants,
            summary.feed_seq,
            summary.script_error,
            summary.reload_error,
        ));
    }
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/json".to_owned()),
            (header::ETAG, etag),
        ],
        json.as_ref().clone(),
    )
        .into_response()
}

/// The square an inspect request asks about.
#[derive(Deserialize)]
struct InspectQuery {
    col: u16,
    row: u16,
}

async fn inspect(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    Query(query): Query<InspectQuery>,
    headers: HeaderMap,
) -> Response {
    if host
        .seats()
        .check_telemetry_for_level(&headers, &level)
        .await
        .is_err()
    {
        return (
            StatusCode::FORBIDDEN,
            "seat or display authorization required",
        )
            .into_response();
    }
    let allow_spawn = host
        .seats()
        .check_host_for_level(&headers, &level)
        .await
        .is_ok();
    let arena = match host.arena_for_read(&level, allow_spawn).await {
        Ok(arena) => arena,
        Err(refusal) => return refused(&level, refusal),
    };
    let snapshot = match arena.snapshot().await {
        Ok(snapshot) => snapshot,
        Err(error) => return refused(&level, BattleHostError::Battle(error)),
    };
    let Some(floor) = host.floors.get(&level) else {
        return refused(&level, BattleHostError::UnknownLevel);
    };
    let view = inspect_view(&snapshot, floor, query.col, query.row);
    record(format!(
        "BATTLE inspect level={} col={} row={} height_m={} from={} cover={} distance_ft={}",
        sanitize_log_token(&level),
        view.col,
        view.row,
        view.height_m
            .map_or_else(|| "none".to_owned(), |height| format!("{height:.2}")),
        view.from.as_deref().unwrap_or("none"),
        view.cover.map_or("none", |cover| cover.key()),
        view.distance_ft
            .map_or_else(|| "none".to_owned(), |distance| distance.to_string()),
    ));
    Json(view).into_response()
}

/// The query of a dev action.
#[derive(Deserialize)]
struct DevQuery {
    level: Option<String>,
    paused: Option<bool>,
}

/// Which dev action a request asks for.
#[derive(Clone, Copy)]
enum DevAction {
    Reset,
    Step,
    Pause,
}

impl DevAction {
    fn key(self) -> &'static str {
        match self {
            Self::Reset => "reset",
            Self::Step => "step",
            Self::Pause => "pause",
        }
    }
}

async fn battle_hero_states(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
) -> Response {
    if host
        .seats()
        .check_telemetry_for_level(&headers, &level)
        .await
        .is_err()
    {
        return (
            StatusCode::FORBIDDEN,
            "seat or display authorization required",
        )
            .into_response();
    }
    let allow_spawn = host
        .seats()
        .check_host_for_level(&headers, &level)
        .await
        .is_ok();
    match host.hero_states_view(&level, allow_spawn).await {
        Ok(view) => Json(view).into_response(),
        Err(refusal) => refused(&level, refusal),
    }
}

async fn dev_battle_hero_states(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
) -> Response {
    match host.hero_states_view(&level, false).await {
        Ok(view) => Json(view).into_response(),
        Err(refusal) => refused(&level, refusal),
    }
}

/// Optional JSON body for `POST /dev/battle/reset` and `POST /battle/launch/{level}` to inject a
/// live tabletop party (1-6 heroes), encounter preset or dynamic SRD encounter roster, live
/// [`HeroBattleState`] resources, hero ids pre-claimed for human phone control, and/or custom
/// combatant portraits and standees without restarting `df-battle`.
#[derive(Default, Deserialize)]
pub struct ResetBody {
    #[serde(default)]
    pub level: Option<String>,
    #[serde(default)]
    pub preset: Option<String>,
    #[serde(default)]
    pub party: Option<Vec<serde_json::Value>>,
    #[serde(default)]
    pub hero_states: Option<Vec<HeroBattleState>>,
    #[serde(default)]
    pub claimed_heroes: Option<Vec<String>>,
    #[serde(default)]
    pub encounter: Option<DynamicEncounter>,
    #[serde(default)]
    pub visuals: BTreeMap<String, CombatantVisual>,
}

fn parse_reset_body(body: &[u8]) -> Result<ResetBody, (StatusCode, String)> {
    if body.is_empty() {
        return Ok(ResetBody::default());
    }
    serde_json::from_slice(body).map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            format!("invalid reset JSON body: {error}"),
        )
    })
}

async fn launch_or_reset_level(
    host: &BattleHost,
    level: &str,
    parsed: ResetBody,
    live_launch: bool,
) -> Response {
    let action = if live_launch {
        "launch"
    } else {
        "dev action=reset"
    };
    let party = match parsed.party {
        Some(heroes) if !heroes.is_empty() => {
            log_party(&heroes);
            let mut guard = host
                .party
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard = heroes.clone();
            heroes
        }
        _ => host.party(),
    };
    let hero_states = parsed.hero_states.unwrap_or_default();
    let synced_count = hero_states.len();
    let claimed_heroes = parsed.claimed_heroes.unwrap_or_default();
    let mut merged_visuals = BTreeMap::new();
    let compiled_encounter = if let Some(encounter) = parsed.encounter {
        merged_visuals.extend(encounter.visuals.clone());
        compile_encounter_for_lua(&encounter, host.srd_monsters(), level)
    } else {
        None
    };
    merged_visuals.extend(parsed.visuals);
    let visuals = sanitize_visuals(merged_visuals);
    let dynamic_encounter = compiled_encounter.is_some();
    let visual_count = visuals.len();
    let preset = parsed
        .preset
        .as_deref()
        .map(str::trim)
        .filter(|preset| !preset.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| host.active_preset());
    let init = LaunchInit {
        fresh_seed: live_launch,
        hero_states,
        claimed_heroes,
        encounter: compiled_encounter,
        visuals,
        custom_models: Some(Arc::clone(&host.custom_models)),
    };
    let outcome = host
        .start_with_launch_init(level, preset, party, init)
        .await;
    let mut reply = DevReply {
        levels: vec![level.to_owned()],
        paused: host.toggles.is_enabled("paused"),
        errors: Vec::new(),
    };
    let claimed_count = match outcome {
        Ok(claimed) => claimed,
        Err(error) => {
            reply.errors.push(format!("{level}: {error}"));
            0
        }
    };
    record(format!(
        "BATTLE {action} level={} ok={} dynamic_party=true dynamic_encounter={dynamic_encounter} \
         hero_states={} claimed={} visuals={visual_count} paused={}",
        sanitize_log_token(level),
        reply.errors.is_empty(),
        synced_count,
        claimed_count,
        reply.paused
    ));
    Json(reply).into_response()
}

async fn host_launch(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if host
        .seats()
        .check_host_for_level(&headers, &level)
        .await
        .is_err()
    {
        return (StatusCode::FORBIDDEN, "host authorization required").into_response();
    }
    let parsed = match parse_reset_body(&body) {
        Ok(parsed) => parsed,
        Err(error) => return error.into_response(),
    };
    launch_or_reset_level(&host, &level, parsed, true).await
}

async fn dev_reset(
    State(host): State<Arc<BattleHost>>,
    Query(query): Query<DevQuery>,
    body: axum::body::Bytes,
) -> Response {
    let parsed = match parse_reset_body(&body) {
        Ok(parsed) => parsed,
        Err(error) => return error.into_response(),
    };
    if let Some(raw_level) = parsed.level.as_deref() {
        let trimmed = raw_level.trim();
        let next = (!trimmed.is_empty()).then(|| trimmed.to_owned());
        if let Err(error) = host.set_active_level(next) {
            return (StatusCode::BAD_REQUEST, error).into_response();
        }
    }
    if let Some(raw_preset) = parsed.preset.as_deref() {
        let trimmed = raw_preset.trim();
        host.set_active_preset((!trimmed.is_empty()).then(|| trimmed.to_owned()));
    }
    let body_level = parsed
        .level
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(ToOwned::to_owned);
    let target_level = query.level.as_deref().or(body_level.as_deref());
    if let Some(level) = target_level
        && (parsed.party.is_some()
            || parsed.preset.is_some()
            || parsed.level.is_some()
            || parsed.hero_states.is_some()
            || parsed.claimed_heroes.is_some()
            || parsed.encounter.is_some()
            || !parsed.visuals.is_empty())
    {
        return launch_or_reset_level(&host, level, parsed, false).await;
    }
    dev_action(State(host), Query(query), DevAction::Reset).await
}

#[derive(Serialize)]
struct DevConfigReply {
    level: Option<String>,
    preset: Option<String>,
}

#[derive(Default, Deserialize)]
struct DevConfigRequest {
    #[serde(default)]
    level: Option<String>,
    #[serde(default)]
    preset: Option<String>,
}

async fn dev_config_get(State(host): State<Arc<BattleHost>>) -> Response {
    Json(DevConfigReply {
        level: host.active_level(),
        preset: host.active_preset(),
    })
    .into_response()
}

async fn dev_config_set(State(host): State<Arc<BattleHost>>, body: axum::body::Bytes) -> Response {
    let req: DevConfigRequest = if body.is_empty() {
        DevConfigRequest::default()
    } else {
        match serde_json::from_slice(&body) {
            Ok(req) => req,
            Err(error) => {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("invalid config JSON body: {error}"),
                )
                    .into_response();
            }
        }
    };
    let mut switched_level = None;
    if let Some(raw_level) = req.level.as_deref() {
        let trimmed = raw_level.trim();
        let next = (!trimmed.is_empty()).then(|| trimmed.to_owned());
        if let Err(error) = host.set_active_level(next.clone()) {
            return (StatusCode::BAD_REQUEST, error).into_response();
        }
        switched_level = next;
    }
    if let Some(raw_preset) = req.preset.as_deref() {
        let trimmed = raw_preset.trim();
        host.set_active_preset((!trimmed.is_empty()).then(|| trimmed.to_owned()));
    }
    if let Some(level) = switched_level {
        let arena = host.arenas.lock().await.get(&level).cloned();
        if let Some(arena) = arena {
            let _ = host.restart(&arena).await;
        }
    } else if req.preset.is_some() {
        let running: Vec<Arc<Arena>> = host.arenas.lock().await.values().cloned().collect();
        for arena in running {
            let _ = host.restart(&arena).await;
        }
    }
    Json(DevConfigReply {
        level: host.active_level(),
        preset: host.active_preset(),
    })
    .into_response()
}

#[derive(Deserialize)]
struct DevCombatantAddRequest {
    #[serde(default = "default_hero_side")]
    side: String,
    #[serde(flatten)]
    entry: serde_json::Map<String, serde_json::Value>,
}

fn default_hero_side() -> String {
    "heroes".to_owned()
}

#[derive(Deserialize)]
struct DevCombatantRemoveRequest {
    id: String,
}

async fn dev_combatant_add(
    State(host): State<Arc<BattleHost>>,
    Query(query): Query<DevQuery>,
    body: axum::body::Bytes,
) -> Response {
    let req: DevCombatantAddRequest = match serde_json::from_slice(&body) {
        Ok(req) => req,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                format!("invalid combatant JSON body: {error}"),
            )
                .into_response();
        }
    };
    let (level, arena) = match host.ensure_level_arena(query.level.as_deref()).await {
        Ok(pair) => pair,
        Err(error) => return (StatusCode::BAD_REQUEST, error).into_response(),
    };
    match arena
        .add_combatant(serde_json::Value::Object(req.entry), req.side)
        .await
    {
        Ok(added) => {
            host.notify_state_changed();
            Json(serde_json::json!({ "level": level, "combatant": added })).into_response()
        }
        Err(error) => (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    }
}

async fn dev_combatant_remove(
    State(host): State<Arc<BattleHost>>,
    Query(query): Query<DevQuery>,
    body: axum::body::Bytes,
) -> Response {
    let req: DevCombatantRemoveRequest = match serde_json::from_slice(&body) {
        Ok(req) => req,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                format!("invalid combatant remove JSON body: {error}"),
            )
                .into_response();
        }
    };
    let (level, arena) = match host.ensure_level_arena(query.level.as_deref()).await {
        Ok(pair) => pair,
        Err(error) => return (StatusCode::BAD_REQUEST, error).into_response(),
    };
    match arena.remove_combatant(req.id).await {
        Ok(removed) => {
            host.notify_state_changed();
            Json(serde_json::json!({ "level": level, "removed": removed })).into_response()
        }
        Err(error) => (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    }
}

async fn dev_step(host: State<Arc<BattleHost>>, query: Query<DevQuery>) -> Response {
    dev_action(host, query, DevAction::Step).await
}

async fn dev_pause(host: State<Arc<BattleHost>>, query: Query<DevQuery>) -> Response {
    dev_action(host, query, DevAction::Pause).await
}

async fn dev_action(
    State(host): State<Arc<BattleHost>>,
    Query(query): Query<DevQuery>,
    action: DevAction,
) -> Response {
    let level = query.level.as_deref();
    let arenas = match host.targets(level).await {
        Ok(arenas) => arenas,
        Err(refusal) => return refused(level.unwrap_or("all"), refusal),
    };
    let mut reply = DevReply {
        levels: Vec::new(),
        paused: false,
        errors: Vec::new(),
    };
    if let (DevAction::Reset, Err(error)) = (action, host.reread_party().await) {
        record(format!("BATTLE party unreadable error={error}"));
        reply.errors.push(format!("party: {error}"));
    }
    for arena in arenas {
        let outcome = match action {
            DevAction::Reset => host.restart(&arena).await,
            DevAction::Step => arena.step().await.map_err(|error| error.to_string()),
            DevAction::Pause => {
                let now_paused = arena.set_paused(query.paused);
                if level.is_none() {
                    host.toggles.set_enabled_if_present("paused", now_paused);
                }
                Ok(())
            }
        };
        reply.paused = arena.paused();
        record(format!(
            "BATTLE dev action={} level={} ok={} paused={}",
            action.key(),
            arena.level(),
            outcome.is_ok(),
            reply.paused
        ));
        if let Err(error) = outcome {
            reply.errors.push(format!("{}: {error}", arena.level()));
        }
        reply.levels.push(arena.level().to_owned());
    }
    Json(reply).into_response()
}

/// Logs a refused replay request and answers it: 404 for an unknown level or replay, 400 for a bad
/// request, 500 for a battle that failed.
fn replay_refused(action: &str, level: &str, refusal: BattleHostError) -> Response {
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

async fn timeline_view(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
) -> Response {
    if host
        .seats()
        .check_telemetry_for_level(&headers, &level)
        .await
        .is_err()
    {
        return (
            StatusCode::FORBIDDEN,
            "seat or display authorization required",
        )
            .into_response();
    }
    let allow_spawn = host
        .seats()
        .check_host_for_level(&headers, &level)
        .await
        .is_ok();
    let arena = match host.arena_for_read(&level, allow_spawn).await {
        Ok(arena) => arena,
        Err(refusal) => return replay_refused("timeline", &level, refusal),
    };
    match arena.timeline().await {
        Ok(view) => Json(view).into_response(),
        Err(error) => replay_refused("timeline", &level, BattleHostError::Battle(error)),
    }
}

/// Where a seek request goes: exactly one of the fields.
#[derive(Deserialize)]
struct SeekQuery {
    level: String,
    step: Option<u32>,
    event: Option<u64>,
    steps: Option<i32>,
    turns: Option<i32>,
    end: Option<bool>,
}

impl SeekQuery {
    fn target(&self) -> Option<SeekTarget> {
        let targets = [
            self.step.map(SeekTarget::Step),
            self.event.map(SeekTarget::Event),
            self.steps.map(SeekTarget::Steps),
            self.turns.map(SeekTarget::Turns),
            self.end.filter(|end| *end).map(|_| SeekTarget::End),
        ];
        let mut given = targets.into_iter().flatten();
        match (given.next(), given.next()) {
            (Some(target), None) => Some(target),
            _ => None,
        }
    }
}

async fn timeline_seek(
    State(host): State<Arc<BattleHost>>,
    Query(query): Query<SeekQuery>,
) -> Response {
    let Some(target) = query.target() else {
        record(format!(
            "BATTLE replay refused action=seek level={} status=400 reason=\"one target needed\"",
            sanitize_log_token(&query.level)
        ));
        return (
            StatusCode::BAD_REQUEST,
            "give one of step, event, steps, turns or end=true",
        )
            .into_response();
    };
    let arena = match host.arena(&query.level).await {
        Ok(arena) => arena,
        Err(refusal) => return replay_refused("seek", &query.level, refusal),
    };
    match arena.seek(target).await {
        Ok(view) => Json(view).into_response(),
        Err(error) => replay_refused("seek", &query.level, BattleHostError::Battle(error)),
    }
}

/// The level a timeline request is about.
#[derive(Deserialize)]
struct LevelQuery {
    level: String,
}

async fn timeline_resume(
    State(host): State<Arc<BattleHost>>,
    Query(query): Query<LevelQuery>,
) -> Response {
    let arena = match host.arena(&query.level).await {
        Ok(arena) => arena,
        Err(refusal) => return replay_refused("resume", &query.level, refusal),
    };
    match arena.resume().await {
        Ok(view) => Json(view).into_response(),
        Err(error) => replay_refused("resume", &query.level, BattleHostError::Battle(error)),
    }
}

/// The level whose saved replays are listed; every level's without one.
#[derive(Deserialize)]
struct ReplaysQuery {
    level: Option<String>,
}

async fn replays(
    State(host): State<Arc<BattleHost>>,
    Query(query): Query<ReplaysQuery>,
) -> Response {
    let directory = host.settings.replays_directory.clone();
    let listed =
        tokio::task::spawn_blocking(move || list_replays(&directory, query.level.as_deref())).await;
    match listed {
        Ok(list) => Json(list).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// The replay to load and the level it is shown on.
#[derive(Deserialize)]
struct LoadQuery {
    level: String,
    id: String,
}

async fn replay_load(
    State(host): State<Arc<BattleHost>>,
    Query(query): Query<LoadQuery>,
) -> Response {
    let arena = match host.load_replay(&query.level, &query.id).await {
        Ok(arena) => arena,
        Err(refusal) => return replay_refused("load", &query.level, refusal),
    };
    match arena.timeline().await {
        Ok(view) => Json(view).into_response(),
        Err(error) => replay_refused("load", &query.level, BattleHostError::Battle(error)),
    }
}

async fn gauntlet_start(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
) -> Response {
    if !host.floors.contains_key(&level) {
        return refused(&level, BattleHostError::UnknownLevel);
    }
    let session = crate::gauntlet::GauntletSession::start_ashen_crown();
    let preset = session.wave().preset_id.clone();
    if let Err(error) = host
        .start_preset(&level, preset.clone(), host.party())
        .await
    {
        return refused(&level, error);
    }
    host.gauntlets.lock().await.insert(&level, session);
    host.notify_state_changed();
    let mut fields = serde_json::Map::new();
    fields.insert("level".to_owned(), serde_json::json!(level));
    fields.insert("wave".to_owned(), serde_json::json!(1));
    fields.insert("preset".to_owned(), serde_json::json!(preset));
    host.log_structured(
        "gauntlet",
        "info",
        "gauntlet_start",
        format!("gauntlet started on {level} wave 1"),
        fields,
    );
    gauntlet_status_reply(host, level).await
}

async fn gauntlet_status(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
) -> Response {
    if host
        .seats()
        .check_telemetry_for_level(&headers, &level)
        .await
        .is_err()
    {
        return (
            StatusCode::FORBIDDEN,
            "seat or display authorization required",
        )
            .into_response();
    }
    gauntlet_status_reply(host, level).await
}

async fn gauntlet_status_reply(host: Arc<BattleHost>, level: String) -> Response {
    if !host.gauntlets.lock().await.contains(&level) {
        return (StatusCode::NOT_FOUND, "no gauntlet active on this level").into_response();
    }
    let Some(arena) = host.running(&level).await else {
        return (StatusCode::NOT_FOUND, "no battle running for this gauntlet").into_response();
    };
    let snapshot = match arena.snapshot().await {
        Ok(snap) => snap,
        Err(error) => {
            return (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
        }
    };
    let mut book = host.gauntlets.lock().await;
    let Some(session) = book.get_mut(&level) else {
        return (StatusCode::NOT_FOUND, "no gauntlet active on this level").into_response();
    };
    Json(session.observe(&snapshot)).into_response()
}

/// RAII guard clearing `GauntletSession::advancing` if an advance request is cancelled mid-flight.
struct AdvanceGuard {
    host: Arc<BattleHost>,
    level: String,
    armed: bool,
}

impl Drop for AdvanceGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Ok(mut book) = self.host.gauntlets.try_lock() {
            if let Some(session) = book.get_mut(&self.level) {
                session.cancel_advance();
            }
            return;
        }
        let host = Arc::clone(&self.host);
        let level = std::mem::take(&mut self.level);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let mut book = host.gauntlets.lock().await;
                if let Some(session) = book.get_mut(&level) {
                    session.cancel_advance();
                }
            });
        }
    }
}

/// Player-facing wave advance: only allows advancing once the current wave has ended with a
/// hero victory (`winner == "heroes"`), preventing mid-fight skips.
async fn gauntlet_play_next(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
) -> Response {
    if host
        .seats()
        .check_host_for_level(&headers, &level)
        .await
        .is_err()
    {
        return (StatusCode::FORBIDDEN, "host authorization required").into_response();
    }
    gauntlet_advance(host, level, true).await
}

async fn gauntlet_next(State(host): State<Arc<BattleHost>>, Path(level): Path<String>) -> Response {
    gauntlet_advance(host, level, false).await
}

async fn gauntlet_advance(
    host: Arc<BattleHost>,
    level: String,
    require_hero_victory: bool,
) -> Response {
    let pre_snapshot = if require_hero_victory {
        let Some(arena) = host.running(&level).await else {
            return (StatusCode::NOT_FOUND, "no battle running for this gauntlet").into_response();
        };
        let snapshot = match arena.snapshot().await {
            Ok(snap) => snap,
            Err(error) => {
                return (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
            }
        };
        let won = BattleOutcome::of(&snapshot).is_some_and(|outcome| outcome.winner == "heroes");
        if !won {
            return (
                StatusCode::CONFLICT,
                "the current wave must be won before advancing",
            )
                .into_response();
        }
        Some(snapshot)
    } else {
        match host.running(&level).await {
            Some(arena) => arena.snapshot().await.ok(),
            None => None,
        }
    };
    let (expected_wave, preset, short_rest_after) = {
        let mut book = host.gauntlets.lock().await;
        let Some(session) = book.get_mut(&level) else {
            return (StatusCode::NOT_FOUND, "no gauntlet active on this level").into_response();
        };
        if let Some(snapshot) = &pre_snapshot {
            let _ = session.observe(snapshot);
        }
        let short_rest = session.wave().short_rest_after;
        match session.begin_advance() {
            Ok((expected_wave, preset)) => (expected_wave, preset, short_rest),
            Err(AdvanceBeginError::AlreadyAdvancing) => {
                return (
                    StatusCode::CONFLICT,
                    "gauntlet wave advance already in progress",
                )
                    .into_response();
            }
            Err(AdvanceBeginError::NoNextWave) => {
                return (StatusCode::CONFLICT, "no further gauntlet waves remain").into_response();
            }
        }
    };
    // Carry surviving hero HP, spell slots, ammo, Exhaustion, Concentration, and materials from
    // the finished wave into the next wave; apply SRD Short Rest recovery ONLY when the finished
    // wave grants `short_rest_after` (never a free Long Rest between waves).
    let mut carried_states = pre_snapshot
        .as_ref()
        .map(extract_hero_states)
        .unwrap_or_default();
    if short_rest_after {
        for hero_state in &mut carried_states {
            hero_state.apply_short_rest();
        }
    }
    let mut guard = AdvanceGuard {
        host: Arc::clone(&host),
        level: level.clone(),
        armed: true,
    };
    if let Err(error) = host
        .start_preset_with_states(&level, preset.clone(), host.party(), carried_states)
        .await
    {
        if let Some(session) = host.gauntlets.lock().await.get_mut(&level) {
            session.cancel_advance();
        }
        guard.armed = false;
        return refused(&level, error);
    }
    let wave_number = {
        let mut book = host.gauntlets.lock().await;
        book.get_mut(&level)
            .and_then(|session| session.complete_advance(expected_wave))
            .unwrap_or(0)
    };
    guard.armed = false;
    host.notify_state_changed();
    let mut fields = serde_json::Map::new();
    fields.insert("level".to_owned(), serde_json::json!(level));
    fields.insert("wave".to_owned(), serde_json::json!(wave_number));
    fields.insert("preset".to_owned(), serde_json::json!(preset));
    host.log_structured(
        "gauntlet",
        "info",
        "gauntlet_advance",
        format!("gauntlet advanced on {level} to wave {wave_number}"),
        fields,
    );
    gauntlet_status_reply(host, level).await
}
