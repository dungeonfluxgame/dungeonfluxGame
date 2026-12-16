//! Core [`BattleHost`] state, settings, error/outcome types, spend/toggle/gRPC tunnel accounting,
//! and mobile hand idempotency cache.
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path as FilePath, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use df_battle_hand::wire::HandReply;
use df_battle_script::{BattleSnapshot, HeroBattleState};

use crate::arena::{Arena, ArenaError};
use crate::catalog::{CatalogLevel, LevelCatalog};
use crate::encounter::SrdMonsterCatalog;
use crate::finisher::FinisherDirector;
use crate::floor::{FloorGrid, GridFit};
use crate::gauntlet::GauntletBook;
use crate::hand::seats::HeroSeats;
use crate::limits::MAXIMUM_LEVEL_FILE_BYTES;
use crate::mcp::{LogSink, ToggleEntry, ToggleRegistry};
use crate::scene::{default_level, grid_fit_for};

use super::assets::read_bounded_within;
use super::helpers::record;
use super::views::{BattleViewLogSummary, LevelViewCacheSlot};

/// `battle.state.phase` once the battle is over.
const ENDED_PHASE: &str = "ended";
/// A level's collision voxel files, beside its manifest.
const VOXEL_METADATA_FILE: &str = "scene.voxel.json";
const VOXEL_TREE_FILE: &str = "scene.voxel.bin";
/// Maximum cached `df-battle-hand` idempotency replies kept per host (FIFO ring eviction).
const MAXIMUM_HAND_IDEMPOTENCY_ENTRIES: usize = 128;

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
    pub(super) catalog: LevelCatalog,
    pub(super) floors: BTreeMap<String, Arc<FloorGrid>>,
    /// The level the pages show when they ask for none (a scene manifest's `default`), listed
    /// first.
    /// The default level id served first in `GET /levels`; mutable at runtime via dev routes so
    /// switching maps never requires restarting `df-battle`.
    active_level: std::sync::RwLock<Option<String>>,
    /// The active encounter preset for newly launched/restarted battles; mutable at runtime.
    active_preset: std::sync::RwLock<Option<String>>,
    /// One battle per level the page has shown, started on its first state request.
    pub(super) arenas: tokio::sync::Mutex<BTreeMap<String, Arc<Arena>>>,
    pub(super) settings: BattleSettings,
    pub(super) package_directory: PathBuf,
    /// The hero sheets new battles start with.
    pub(super) party: std::sync::Mutex<Vec<serde_json::Value>>,
    /// Which phone may play which hero.
    seats: Arc<dyn HeroSeats>,
    /// The finishing-move clips, when they are on (`finisher`).
    finisher: Option<Arc<FinisherDirector>>,
    /// Shared spend & session-pool budget ledger for all outbound battle AI calls.
    spend_ledger: Arc<crate::spend::BattleSpendLedger>,
    /// Active multi-wave gauntlets per level (`gauntlet`).
    pub(super) gauntlets: tokio::sync::Mutex<GauntletBook>,
    /// Monotonic state-version notifier bumped on every battle, hand, or gauntlet mutation.
    pub(super) state_version: Arc<tokio::sync::watch::Sender<u64>>,
    /// Host-level revision bumped on gauntlet or host-wide state mutations so ticking one level
    /// never invalidates another level's cached `BattleView`.
    pub(super) host_revision: AtomicU64,
    /// Per-level cached serialized `BattleView` JSON keyed by `BattleViewCacheKey`. Each level
    /// owns its own async mutex so concurrent watchers on one level coalesce without blocking
    /// other levels.
    pub(super) battle_view_cache: std::sync::Mutex<BTreeMap<String, LevelViewCacheSlot>>,
    /// Last `BATTLE state served` summary logged per level so unchanged HTTP polls do not flood
    /// the audit log.
    pub(super) last_state_served: std::sync::Mutex<BTreeMap<String, BattleViewLogSummary>>,
    /// Active-tunnel permit semaphore capping concurrent live `/battle/grpc` WebSocket sessions.
    grpc_tunnel_slots: Arc<tokio::sync::Semaphore>,
    /// Per-key (peer IP or seat grant bucket) live `/battle/grpc` tunnel counters.
    grpc_tunnels_by_key: Arc<std::sync::Mutex<HashMap<String, usize>>>,
    /// Bounded structured log ring buffer forwarding to `df-observe` and queryable via MCP.
    pub(super) log_sink: Arc<LogSink>,
    /// Live battle and dynamic custom toggles managed via MCP.
    pub(super) toggles: Arc<ToggleRegistry>,
    /// Verified SRD 5.2.1 monster ids loaded from `assets/battle/data/monsters/cr_*.lua`.
    srd_monsters: SrdMonsterCatalog,
    /// Bounded cache of `$0` keyed `256x384` RGBA standee PNGs per `(level, combatant_id)`.
    pub(super) standees: Arc<crate::standee::StandeeStore>,
    /// Bounded cache of validated Mixamo-rigged hero `.glb` models per `(level, combatant_id)`.
    pub(super) custom_models: Arc<crate::custom_model::CustomModelStore>,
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

    /// Directory where battle replays are stored.
    pub(crate) fn replays_directory(&self) -> PathBuf {
        self.settings.replays_directory.clone()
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

    /// Which phone may play which hero.
    pub(crate) fn seats(&self) -> &dyn HeroSeats {
        self.seats.as_ref()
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

    /// The battle assets folder (`assets/battle/`).
    pub(crate) fn assets_directory(&self) -> &FilePath {
        &self.settings.assets_directory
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
