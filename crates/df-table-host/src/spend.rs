//! Unified, thread-safe, persistent Session Spend & Pool Ledger for `df-table-host`.
//!
//! Ties every model call (text, image, TTS, STT, music, video) to exact integer micro-dollar
//! supplier cost, applies the live configurable profit margin (default 20.00% = `2_000` bps from
//! `df_commerce::margin`), deducts the billed amount from the shared session pool, and tracks
//! per-player account balances and contributions. Persisted atomically to
//! `<assets>/players/session-pool.json`.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use df_commerce::margin::{
    BilledCost, DEFAULT_PILOT_BALANCE_CAP_MICRO_USD, DEFAULT_PROFIT_MARGIN_BPS,
    FINCEN_CLOSED_LOOP_MAX_MICRO_USD, MICRO_USD_PER_CENT, MarginError, ModelKind,
    apply_profit_margin, validate_margin_bps, video_model_supplier_micro_usd,
};

use crate::atomic_file::write_atomically;

/// File name persisted inside `<assets>/players/`.
pub const SESSION_POOL_FILE_NAME: &str = "session-pool.json";

/// Optional env var overriding the initial profit margin in basis points (`0..=10_000`).
pub const PROFIT_MARGIN_BPS_VARIABLE: &str = "DF_PROFIT_MARGIN_BPS";

/// Optional env var overriding whether session pool enforcement is active (`true|1` or `false|0`).
///
/// In production builds (`--no-default-features`, without `dev-surfaces`) or when
/// `DF_PROFILE=production`, enforcement is always active and cannot be disabled by environment
/// variable or persisted state.
pub const SPEND_ENFORCED_VARIABLE: &str = "DF_SPEND_ENFORCED";

/// Optional runtime profile environment variable (`production` forces spend enforcement).
pub const PROFILE_VARIABLE: &str = "DF_PROFILE";

/// Whether session pool balance enforcement defaults to enabled for this build.
pub const fn default_enforced() -> bool {
    cfg!(not(feature = "dev-surfaces"))
}

fn is_production_runtime() -> bool {
    cfg!(not(feature = "dev-surfaces"))
        || crate::environment::text(PROFILE_VARIABLE)
            .is_some_and(|raw| raw.trim().eq_ignore_ascii_case("production"))
}

fn resolve_enforced(persisted: bool, env_value: Option<&str>, is_prod: bool) -> bool {
    if is_prod {
        return true;
    }
    if let Some(raw) = env_value {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("true") || trimmed == "1" {
            return true;
        }
        if trimmed.eq_ignore_ascii_case("false") || trimmed == "0" {
            return false;
        }
    }
    persisted
}

/// Maximum itemized spend entries retained in the persisted ledger (FIFO eviction).
pub const MAX_SPEND_ENTRIES: usize = 500;

/// Maximum recent contribution idempotency keys retained in the persisted ledger (FIFO eviction).
pub const MAX_APPLIED_CONTRIBUTION_OPS: usize = 512;

/// Maximum accepted length of a client-supplied contribution `operation_id`.
const MAX_OPERATION_ID_LEN: usize = 128;

/// Maximum single player pool contribution in cents (`$500.00`).
pub const MAX_CONTRIBUTION_CENTS: u64 = 50_000;

/// Hard closed-loop balance ceiling for a session pool or player account (`$500.00` pilot cap,
/// strictly below the `$1,999.00` FinCEN closed-loop prepaid ceiling).
pub const MAX_SESSION_POOL_MICRO_USD: u64 = DEFAULT_PILOT_BALANCE_CAP_MICRO_USD;

const _: () = assert!(MAX_SESSION_POOL_MICRO_USD <= FINCEN_CLOSED_LOOP_MAX_MICRO_USD);

/// One itemized model call billed against the session pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpendEntry {
    pub kind: ModelKind,
    pub provider: String,
    pub model: String,
    pub supplier_micro_usd: u64,
    pub margin_bps: u32,
    pub margin_micro_usd: u64,
    pub billed_micro_usd: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seat: Option<String>,
    pub timestamp_ms: u64,
}

/// Input describing one completed (or estimated) model call to bill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpendCharge {
    pub kind: ModelKind,
    pub provider: String,
    pub model: String,
    pub supplier_micro_usd: u64,
    pub seat: Option<String>,
}

/// Refusal when a paid model call cannot be admitted against the session pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpendRefusal {
    InsufficientPool {
        balance_micro_usd: u64,
        required_micro_usd: u64,
    },
    InvalidMargin(MarginError),
}

impl std::fmt::Display for SpendRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InsufficientPool {
                balance_micro_usd,
                required_micro_usd,
            } => write!(
                f,
                "insufficient session pool balance: have {balance_micro_usd} micro-USD, \
                 need {required_micro_usd} micro-USD"
            ),
            Self::InvalidMargin(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for SpendRefusal {}

/// Refusal when a player's contribution to the session pool is rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolContributeError {
    ZeroAmount,
    AmountTooLarge {
        max_cents: u64,
    },
    InsufficientAccountBalance {
        available_micro_usd: u64,
        requested_micro_usd: u64,
    },
    BalanceCapExceeded {
        resulting_micro_usd: u64,
        max_micro_usd: u64,
    },
    IdempotencyConflict {
        existing_amount_cents: u64,
        requested_amount_cents: u64,
    },
    Overflow,
}

impl std::fmt::Display for PoolContributeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ZeroAmount => f.write_str("contribution amount must be greater than zero"),
            Self::AmountTooLarge { max_cents } => {
                write!(f, "contribution exceeds maximum of {max_cents} cents")
            }
            Self::InsufficientAccountBalance {
                available_micro_usd,
                requested_micro_usd,
            } => write!(
                f,
                "insufficient account balance: have {available_micro_usd} micro-USD, \
                 requested {requested_micro_usd} micro-USD"
            ),
            Self::BalanceCapExceeded {
                resulting_micro_usd,
                max_micro_usd,
            } => write!(
                f,
                "session pool balance {resulting_micro_usd} micro-USD exceeds \
                 closed-loop cap of {max_micro_usd} micro-USD"
            ),
            Self::IdempotencyConflict {
                existing_amount_cents,
                requested_amount_cents,
            } => write!(
                f,
                "operation_id already applied with {existing_amount_cents} cents, \
                 cannot replay with {requested_amount_cents} cents"
            ),
            Self::Overflow => f.write_str("contribution amount overflowed"),
        }
    }
}

impl std::error::Error for PoolContributeError {}

/// Zero-allocation scalar summary of the session pool for hot-path seat view rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionPoolSummaryData {
    pub pool_balance_micro_usd: u64,
    pub total_contributed_micro_usd: u64,
    pub total_billed_micro_usd: u64,
    pub profit_margin_bps: u32,
    pub enforced: bool,
}

/// Full snapshot of the session spend & pool ledger, persisted to JSON and exposed to APIs/MCP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionPoolSnapshot {
    pub profit_margin_bps: u32,
    pub pool_balance_micro_usd: u64,
    #[serde(default)]
    pub pool_deficit_micro_usd: u64,
    pub total_contributed_micro_usd: u64,
    pub total_supplier_micro_usd: u64,
    pub total_margin_micro_usd: u64,
    pub total_billed_micro_usd: u64,
    pub enforced: bool,
    pub contributions: BTreeMap<String, u64>,
    pub account_balances: BTreeMap<String, u64>,
    pub entries: VecDeque<SpendEntry>,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub applied_contribution_ops: VecDeque<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub applied_contribution_amounts: BTreeMap<String, u64>,
}

impl Default for SessionPoolSnapshot {
    fn default() -> Self {
        Self {
            profit_margin_bps: DEFAULT_PROFIT_MARGIN_BPS,
            pool_balance_micro_usd: 0,
            pool_deficit_micro_usd: 0,
            total_contributed_micro_usd: 0,
            total_supplier_micro_usd: 0,
            total_margin_micro_usd: 0,
            total_billed_micro_usd: 0,
            enforced: default_enforced(),
            contributions: BTreeMap::new(),
            account_balances: BTreeMap::new(),
            entries: VecDeque::new(),
            applied_contribution_ops: VecDeque::new(),
            applied_contribution_amounts: BTreeMap::new(),
        }
    }
}

/// Internal locked ledger state combining the persisted snapshot with active in-flight holds.
struct LedgerState {
    snapshot: SessionPoolSnapshot,
    revision: u64,
    reserved_micro_usd: u64,
    applied_ops_index: HashMap<String, Option<u64>>,
}

impl LedgerState {
    fn from_snapshot(snapshot: SessionPoolSnapshot) -> Self {
        let applied_ops_index = snapshot
            .applied_contribution_ops
            .iter()
            .map(|key| {
                let amount = snapshot.applied_contribution_amounts.get(key).copied();
                (key.clone(), amount)
            })
            .collect();
        Self {
            snapshot,
            revision: 0,
            reserved_micro_usd: 0,
            applied_ops_index,
        }
    }

    fn next_snapshot(&mut self) -> (u64, SessionPoolSnapshot) {
        self.revision = self.revision.saturating_add(1);
        (self.revision, self.snapshot.clone())
    }
}

/// RAII hold on the session pool while a paid model call is in flight.
///
/// Prevents concurrent calls from racing past pool enforcement. Dropping the reservation
/// automatically releases the held micro-USD back to the available pool.
pub struct PoolReservation<'a> {
    ledger: &'a SessionSpendLedger,
    billed: BilledCost,
    held_micro_usd: u64,
}

impl PoolReservation<'_> {
    /// The estimated [`BilledCost`] reserved by this guard.
    pub const fn billed(&self) -> BilledCost {
        self.billed
    }

    /// Explicitly releases the reservation before drop.
    pub fn release(mut self) {
        self.release_inner();
    }

    /// Atomically releases this reservation hold and records the actual completed model call
    /// inside a single ledger lock acquisition, eliminating any TOCTOU window between releasing
    /// reserved capacity and debiting the session pool.
    pub fn commit(mut self, charge: SpendCharge) -> (SpendEntry, u64) {
        let (entry, balance, revision, snapshot) = {
            let mut guard = self
                .ledger
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if self.held_micro_usd > 0 {
                guard.reserved_micro_usd =
                    guard.reserved_micro_usd.saturating_sub(self.held_micro_usd);
                self.held_micro_usd = 0;
            }
            self.ledger.record_call_locked(&mut guard, charge)
        };
        self.ledger.schedule_persist(revision, snapshot);
        (entry, balance)
    }

    fn release_inner(&mut self) {
        if self.held_micro_usd > 0 {
            let mut guard = self
                .ledger
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.reserved_micro_usd = guard.reserved_micro_usd.saturating_sub(self.held_micro_usd);
            self.held_micro_usd = 0;
        }
    }
}

impl Drop for PoolReservation<'_> {
    fn drop(&mut self) {
        self.release_inner();
    }
}

/// Owned RAII hold on the session pool, for async scopes that outlive a local `&SessionSpendLedger`
/// borrow. Automatically releases the reserved micro-USD on drop if not committed.
pub struct OwnedPoolReservation {
    ledger: Arc<SessionSpendLedger>,
    held_micro_usd: u64,
}

impl OwnedPoolReservation {
    /// Explicitly releases the reservation before drop.
    pub fn release(mut self) {
        self.release_inner();
    }

    /// Atomically releases this hold and commits `charge` inside one ledger lock acquisition.
    pub fn commit(mut self, charge: SpendCharge) -> (SpendEntry, u64) {
        let (entry, balance, revision, snapshot) = {
            let mut guard = self
                .ledger
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if self.held_micro_usd > 0 {
                guard.reserved_micro_usd =
                    guard.reserved_micro_usd.saturating_sub(self.held_micro_usd);
                self.held_micro_usd = 0;
            }
            self.ledger.record_call_locked(&mut guard, charge)
        };
        self.ledger.schedule_persist(revision, snapshot);
        (entry, balance)
    }

    fn release_inner(&mut self) {
        if self.held_micro_usd > 0 {
            let mut guard = self
                .ledger
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.reserved_micro_usd = guard.reserved_micro_usd.saturating_sub(self.held_micro_usd);
            self.held_micro_usd = 0;
        }
    }
}

impl Drop for OwnedPoolReservation {
    fn drop(&mut self) {
        self.release_inner();
    }
}

struct PersistSlot {
    pending: Option<(u64, SessionPoolSnapshot)>,
    latest_revision: u64,
    writer_active: bool,
}

/// Serialized, coalescing background persistence queue for `session-pool.json`.
///
/// Guarantees that `serde_json` serialization and `write_atomically` (`fsync`) never run while
/// `SessionSpendLedger::state` is locked, never block a Tokio worker thread, and never allow an
/// older snapshot revision to overwrite a newer revision on disk.
struct PersistQueue {
    path: PathBuf,
    slot: Mutex<PersistSlot>,
    /// Serializes disk writes and records the highest revision attempted/written.
    io_lock: Mutex<u64>,
    last_error: Mutex<Option<String>>,
}

impl PersistQueue {
    fn new(path: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            path,
            slot: Mutex::new(PersistSlot {
                pending: None,
                latest_revision: 0,
                writer_active: false,
            }),
            io_lock: Mutex::new(0),
            last_error: Mutex::new(None),
        })
    }

    fn write_snapshot(&self, revision: u64, snapshot: &SessionPoolSnapshot) {
        let mut last_written = self.io_lock.lock().unwrap_or_else(PoisonError::into_inner);
        if revision <= *last_written {
            return;
        }
        match save_pool(&self.path, snapshot) {
            Ok(()) => {
                *last_written = revision;
                *self
                    .last_error
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = None;
            }
            Err(error) => {
                *last_written = revision;
                *self
                    .last_error
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = Some(error.to_string());
            }
        }
    }

    fn schedule(self: &Arc<Self>, revision: u64, snapshot: SessionPoolSnapshot) {
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let spawn_writer = {
                let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
                if revision <= slot.latest_revision {
                    return;
                }
                slot.latest_revision = revision;
                slot.pending = Some((revision, snapshot));
                if slot.writer_active {
                    false
                } else {
                    slot.writer_active = true;
                    true
                }
            };
            if spawn_writer {
                let queue = Arc::clone(self);
                handle.spawn_blocking(move || queue.drain_loop());
            }
        } else {
            {
                let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
                if revision <= slot.latest_revision {
                    return;
                }
                slot.latest_revision = revision;
            }
            // Outside a Tokio runtime (synchronous tests/CLI), write synchronously after the
            // state mutex has already been released.
            self.write_snapshot(revision, &snapshot);
        }
    }

    fn drain_loop(&self) {
        loop {
            let (revision, next) = {
                let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
                match slot.pending.take() {
                    Some(entry) => entry,
                    None => {
                        slot.writer_active = false;
                        return;
                    }
                }
            };
            self.write_snapshot(revision, &next);
        }
    }
}

/// Thread-safe, disk-persisted unified spend and session pool ledger.
pub struct SessionSpendLedger {
    state: Mutex<LedgerState>,
    persist: Arc<PersistQueue>,
}

impl SessionSpendLedger {
    /// Opens (or creates) the ledger at `<players_dir>/session-pool.json`, applying
    /// `DF_PROFIT_MARGIN_BPS` and `DF_SPEND_ENFORCED` when explicitly configured in the
    /// environment. In production builds (without `dev-surfaces`), enforcement is always enabled.
    pub fn from_environment(players_dir: &Path) -> Self {
        let path = players_dir.join(SESSION_POOL_FILE_NAME);
        let mut persisted = load_pool(&path);
        if let Some(raw) = crate::environment::text(PROFIT_MARGIN_BPS_VARIABLE)
            && let Ok(parsed) = raw.trim().parse::<u32>()
            && validate_margin_bps(parsed).is_ok()
        {
            persisted.profit_margin_bps = parsed;
        }
        let env_enforced = crate::environment::text(SPEND_ENFORCED_VARIABLE);
        persisted.enforced = resolve_enforced(
            persisted.enforced,
            env_enforced.as_deref(),
            is_production_runtime(),
        );
        Self {
            state: Mutex::new(LedgerState::from_snapshot(persisted)),
            persist: PersistQueue::new(path),
        }
    }

    /// Opens (or initializes) a ledger at an explicit `path`.
    pub fn open(path: PathBuf) -> Self {
        let persisted = load_pool(&path);
        Self {
            state: Mutex::new(LedgerState::from_snapshot(persisted)),
            persist: PersistQueue::new(path),
        }
    }

    /// Path on disk where this ledger persists.
    pub fn path(&self) -> &Path {
        &self.persist.path
    }

    /// Last persistence error recorded when saving the ledger, if the most recent write failed.
    pub fn last_persist_error(&self) -> Option<String> {
        self.persist
            .last_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Current live profit margin in basis points (default `2_000` = 20.00%).
    pub fn profit_margin_bps(&self) -> u32 {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .snapshot
            .profit_margin_bps
    }

    /// Dynamically updates the live profit margin (`0..=10_000` bps), persists atomically,
    /// and returns the previous margin in basis points.
    pub fn set_profit_margin_bps(&self, margin_bps: u32) -> Result<u32, MarginError> {
        let validated = validate_margin_bps(margin_bps)?;
        let (previous, revision, snapshot) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let previous = guard.snapshot.profit_margin_bps;
            guard.snapshot.profit_margin_bps = validated;
            let (revision, snapshot) = guard.next_snapshot();
            (previous, revision, snapshot)
        };
        self.schedule_persist(revision, snapshot);
        Ok(previous)
    }

    /// Whether pool balance enforcement is enabled (blocking paid calls when balance is too low).
    pub fn enforced(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .snapshot
            .enforced
    }

    /// Enables or disables strict session pool balance enforcement and persists.
    ///
    /// In production builds (without `dev-surfaces`) or `DF_PROFILE=production`, enforcement
    /// cannot be disabled.
    pub fn set_enforced(&self, enforced: bool) {
        let effective = enforced || is_production_runtime();
        let (revision, snapshot) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard.snapshot.enforced = effective;
            guard.next_snapshot()
        };
        self.schedule_persist(revision, snapshot);
    }

    /// Zero-allocation scalar summary of pool balances and enforcement state for hot-path views.
    pub fn summary(&self) -> SessionPoolSummaryData {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        SessionPoolSummaryData {
            pool_balance_micro_usd: guard.snapshot.pool_balance_micro_usd,
            total_contributed_micro_usd: guard.snapshot.total_contributed_micro_usd,
            total_billed_micro_usd: guard.snapshot.total_billed_micro_usd,
            profit_margin_bps: guard.snapshot.profit_margin_bps,
            enforced: guard.snapshot.enforced,
        }
    }

    /// Current remaining session pool balance in micro-dollars.
    pub fn pool_balance_micro_usd(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .snapshot
            .pool_balance_micro_usd
    }

    /// Uncovered post-call overage deficit owed by the session pool in micro-dollars.
    pub fn pool_deficit_micro_usd(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .snapshot
            .pool_deficit_micro_usd
    }

    /// Total micro-dollars currently reserved by in-flight [`PoolReservation`] guards.
    pub fn reserved_micro_usd(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .reserved_micro_usd
    }

    /// Sets or seeds a player/account's available balance in micro-dollars (clamped to the
    /// closed-loop pilot cap [`MAX_SESSION_POOL_MICRO_USD`]) and persists.
    pub fn set_account_balance(&self, payer_id: &str, balance_micro_usd: u64) {
        let capped = balance_micro_usd.min(MAX_SESSION_POOL_MICRO_USD);
        let (revision, snapshot) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard
                .snapshot
                .account_balances
                .insert(payer_id.to_owned(), capped);
            guard.next_snapshot()
        };
        self.schedule_persist(revision, snapshot);
    }

    /// Seeds a player/account's available balance in micro-dollars ONLY when `payer_id` does not
    /// already have a tracked balance in this session (clamped to the closed-loop pilot cap
    /// [`MAX_SESSION_POOL_MICRO_USD`]). Never overwrites an already-active/debited balance in the
    /// same session. Returns `true` when newly seeded, `false` when an existing balance was kept.
    pub fn seed_account_balance_if_unset(&self, payer_id: &str, balance_micro_usd: u64) -> bool {
        let capped = balance_micro_usd.min(MAX_SESSION_POOL_MICRO_USD);
        let (revision, snapshot) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if guard.snapshot.account_balances.contains_key(payer_id) {
                return false;
            }
            guard
                .snapshot
                .account_balances
                .insert(payer_id.to_owned(), capped);
            guard.next_snapshot()
        };
        self.schedule_persist(revision, snapshot);
        true
    }

    /// Returns a player/account's tracked balance in micro-dollars, if tracked.
    pub fn account_balance(&self, payer_id: &str) -> Option<u64> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .snapshot
            .account_balances
            .get(payer_id)
            .copied()
    }

    /// Contributes `amount_cents` from `payer_id` into the shared session pool.
    ///
    /// If `payer_id` has a tracked account balance in `account_balances`, the contribution is
    /// deducted from that account balance (and refused if insufficient). Persists atomically.
    pub fn contribute(
        &self,
        payer_id: &str,
        amount_cents: u64,
    ) -> Result<SessionPoolSnapshot, PoolContributeError> {
        self.contribute_idempotent(payer_id, amount_cents, None)
    }

    /// Idempotently contributes `amount_cents` from `payer_id` into the shared session pool.
    ///
    /// When `operation_id` is supplied and matches a recently applied operation for `payer_id`,
    /// returns the current snapshot without double-debiting `account_balances`. Any outstanding
    /// `pool_deficit_micro_usd` is paid down before crediting `pool_balance_micro_usd`.
    pub fn contribute_idempotent(
        &self,
        payer_id: &str,
        amount_cents: u64,
        operation_id: Option<&str>,
    ) -> Result<SessionPoolSnapshot, PoolContributeError> {
        if amount_cents == 0 {
            return Err(PoolContributeError::ZeroAmount);
        }
        if amount_cents > MAX_CONTRIBUTION_CENTS {
            return Err(PoolContributeError::AmountTooLarge {
                max_cents: MAX_CONTRIBUTION_CENTS,
            });
        }
        let amount_micro_usd = amount_cents
            .checked_mul(MICRO_USD_PER_CENT)
            .ok_or(PoolContributeError::Overflow)?;
        let op_key = operation_id
            .map(str::trim)
            .filter(|id| {
                !id.is_empty()
                    && id.len() <= MAX_OPERATION_ID_LEN
                    && !id.chars().any(char::is_control)
            })
            .map(|id| format!("{payer_id}:{id}"));

        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(ref key) = op_key
            && let Some(&recorded_amount) = guard.applied_ops_index.get(key)
        {
            if let Some(existing_amount_cents) = recorded_amount
                && existing_amount_cents != amount_cents
            {
                return Err(PoolContributeError::IdempotencyConflict {
                    existing_amount_cents,
                    requested_amount_cents: amount_cents,
                });
            }
            return Ok(guard.snapshot.clone());
        }
        let deficit_paid = guard.snapshot.pool_deficit_micro_usd.min(amount_micro_usd);
        let net_to_pool = amount_micro_usd - deficit_paid;
        let resulting_pool = guard
            .snapshot
            .pool_balance_micro_usd
            .checked_add(net_to_pool)
            .ok_or(PoolContributeError::Overflow)?;
        if resulting_pool > MAX_SESSION_POOL_MICRO_USD {
            return Err(PoolContributeError::BalanceCapExceeded {
                resulting_micro_usd: resulting_pool,
                max_micro_usd: MAX_SESSION_POOL_MICRO_USD,
            });
        }
        let require_backed_account = guard.snapshot.enforced || is_production_runtime();
        if let Some(available) = guard.snapshot.account_balances.get(payer_id).copied() {
            if available < amount_micro_usd {
                return Err(PoolContributeError::InsufficientAccountBalance {
                    available_micro_usd: available,
                    requested_micro_usd: amount_micro_usd,
                });
            }
            guard
                .snapshot
                .account_balances
                .insert(payer_id.to_owned(), available - amount_micro_usd);
        } else if require_backed_account {
            return Err(PoolContributeError::InsufficientAccountBalance {
                available_micro_usd: 0,
                requested_micro_usd: amount_micro_usd,
            });
        }

        guard.snapshot.pool_deficit_micro_usd -= deficit_paid;
        guard.snapshot.pool_balance_micro_usd = resulting_pool;
        guard.snapshot.total_contributed_micro_usd = guard
            .snapshot
            .total_contributed_micro_usd
            .saturating_add(amount_micro_usd);
        let contributed = guard
            .snapshot
            .contributions
            .entry(payer_id.to_owned())
            .or_insert(0);
        *contributed = contributed.saturating_add(amount_micro_usd);
        if let Some(key) = op_key {
            while guard.snapshot.applied_contribution_ops.len() >= MAX_APPLIED_CONTRIBUTION_OPS {
                if let Some(evicted) = guard.snapshot.applied_contribution_ops.pop_front() {
                    guard.applied_ops_index.remove(&evicted);
                    guard.snapshot.applied_contribution_amounts.remove(&evicted);
                }
            }
            guard
                .applied_ops_index
                .insert(key.clone(), Some(amount_cents));
            guard
                .snapshot
                .applied_contribution_amounts
                .insert(key.clone(), amount_cents);
            guard.snapshot.applied_contribution_ops.push_back(key);
        }

        let (revision, snapshot) = guard.next_snapshot();
        drop(guard);
        self.schedule_persist(revision, snapshot.clone());
        Ok(snapshot)
    }

    /// Checks whether the session pool (minus active in-flight reservations) can cover a call with
    /// `estimated_supplier_micro_usd` at the current live profit margin. Always returns the
    /// computed [`BilledCost`] when admitted.
    pub fn check_pool(
        &self,
        estimated_supplier_micro_usd: u64,
    ) -> Result<BilledCost, SpendRefusal> {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let billed = apply_profit_margin(
            estimated_supplier_micro_usd,
            guard.snapshot.profit_margin_bps,
        )
        .map_err(SpendRefusal::InvalidMargin)?;
        if guard.snapshot.enforced && guard.snapshot.pool_deficit_micro_usd > 0 {
            return Err(SpendRefusal::InsufficientPool {
                balance_micro_usd: 0,
                required_micro_usd: billed
                    .billed_micro_usd
                    .saturating_add(guard.snapshot.pool_deficit_micro_usd),
            });
        }
        let available = guard
            .snapshot
            .pool_balance_micro_usd
            .saturating_sub(guard.reserved_micro_usd);
        if guard.snapshot.enforced && available < billed.billed_micro_usd {
            return Err(SpendRefusal::InsufficientPool {
                balance_micro_usd: available,
                required_micro_usd: billed.billed_micro_usd,
            });
        }
        Ok(billed)
    }

    /// Atomically checks available pool balance (net of active reservations) and places an RAII
    /// [`PoolReservation`] hold for `estimated_supplier_micro_usd` at the live profit margin.
    ///
    /// Concurrent callers cannot race past the pool limit while the returned guard is held; the
    /// hold is released automatically on drop.
    pub fn reserve_pool(
        &self,
        estimated_supplier_micro_usd: u64,
    ) -> Result<PoolReservation<'_>, SpendRefusal> {
        let billed = self.reserve_billed(estimated_supplier_micro_usd)?;
        Ok(PoolReservation {
            ledger: self,
            billed,
            held_micro_usd: billed.billed_micro_usd,
        })
    }

    /// Like [`Self::reserve_pool`], returning an owned [`OwnedPoolReservation`] that can cross
    /// async task-local scopes without borrowing the ledger.
    pub fn reserve_pool_owned(
        self: &Arc<Self>,
        estimated_supplier_micro_usd: u64,
    ) -> Result<OwnedPoolReservation, SpendRefusal> {
        let billed = self.reserve_billed(estimated_supplier_micro_usd)?;
        Ok(OwnedPoolReservation {
            ledger: Arc::clone(self),
            held_micro_usd: billed.billed_micro_usd,
        })
    }

    fn reserve_billed(
        &self,
        estimated_supplier_micro_usd: u64,
    ) -> Result<BilledCost, SpendRefusal> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let billed = apply_profit_margin(
            estimated_supplier_micro_usd,
            guard.snapshot.profit_margin_bps,
        )
        .map_err(SpendRefusal::InvalidMargin)?;
        if guard.snapshot.enforced && guard.snapshot.pool_deficit_micro_usd > 0 {
            return Err(SpendRefusal::InsufficientPool {
                balance_micro_usd: 0,
                required_micro_usd: billed
                    .billed_micro_usd
                    .saturating_add(guard.snapshot.pool_deficit_micro_usd),
            });
        }
        let available = guard
            .snapshot
            .pool_balance_micro_usd
            .saturating_sub(guard.reserved_micro_usd);
        if guard.snapshot.enforced && available < billed.billed_micro_usd {
            return Err(SpendRefusal::InsufficientPool {
                balance_micro_usd: available,
                required_micro_usd: billed.billed_micro_usd,
            });
        }
        guard.reserved_micro_usd = guard
            .reserved_micro_usd
            .saturating_add(billed.billed_micro_usd);
        Ok(billed)
    }

    /// Pre-quotes a video generation call using canonical Fal.ai list rates from
    /// `df_commerce::margin` plus the live profit margin, checking pool capacity when enforcement
    /// is enabled (never blocking local play when unenforced).
    pub fn estimate_video_charge(
        &self,
        model: &str,
        resolution_height_px: u32,
        output_seconds: u64,
        reference_video_seconds: u64,
    ) -> Result<BilledCost, SpendRefusal> {
        let supplier = video_model_supplier_micro_usd(
            model,
            resolution_height_px,
            output_seconds,
            reference_video_seconds,
        );
        self.check_pool(supplier)
    }

    /// Records a completed video generation call using canonical `df_commerce::margin` list rates
    /// plus the live profit margin, deducting the billed amount from the shared session pool.
    pub fn record_video_call(
        &self,
        provider: &str,
        model: &str,
        resolution_height_px: u32,
        output_seconds: u64,
        reference_video_seconds: u64,
        seat: Option<String>,
    ) -> (SpendEntry, u64) {
        let supplier_micro_usd = video_model_supplier_micro_usd(
            model,
            resolution_height_px,
            output_seconds,
            reference_video_seconds,
        );
        self.record_call(SpendCharge {
            kind: ModelKind::Video,
            provider: provider.to_owned(),
            model: model.to_owned(),
            supplier_micro_usd,
            seat,
        })
    }

    /// Records a completed model call, applies the live profit margin, deducts the billed amount
    /// from the session pool, appends an itemized entry, and persists atomically.
    ///
    /// Returns the recorded [`SpendEntry`] and the updated `pool_balance_micro_usd`.
    pub fn record_call(&self, charge: SpendCharge) -> (SpendEntry, u64) {
        let (entry, balance, revision, snapshot) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            self.record_call_locked(&mut guard, charge)
        };
        self.schedule_persist(revision, snapshot);
        (entry, balance)
    }

    fn record_call_locked(
        &self,
        guard: &mut LedgerState,
        charge: SpendCharge,
    ) -> (SpendEntry, u64, u64, SessionPoolSnapshot) {
        // Fail closed on margin overflow: saturate to maximum billable cost so an overflowing
        // charge can never silently bypass profit margin or pool deficit enforcement.
        let billed = match apply_profit_margin(
            charge.supplier_micro_usd,
            guard.snapshot.profit_margin_bps,
        ) {
            Ok(billed) => billed,
            Err(_) => BilledCost {
                supplier_micro_usd: charge.supplier_micro_usd,
                margin_bps: guard.snapshot.profit_margin_bps,
                margin_micro_usd: u64::MAX.saturating_sub(charge.supplier_micro_usd),
                billed_micro_usd: u64::MAX,
            },
        };
        let uncovered = billed
            .billed_micro_usd
            .saturating_sub(guard.snapshot.pool_balance_micro_usd);
        guard.snapshot.pool_balance_micro_usd = guard
            .snapshot
            .pool_balance_micro_usd
            .saturating_sub(billed.billed_micro_usd);
        if uncovered > 0 {
            guard.snapshot.pool_deficit_micro_usd = guard
                .snapshot
                .pool_deficit_micro_usd
                .saturating_add(uncovered);
        }
        guard.snapshot.total_supplier_micro_usd = guard
            .snapshot
            .total_supplier_micro_usd
            .saturating_add(billed.supplier_micro_usd);
        guard.snapshot.total_margin_micro_usd = guard
            .snapshot
            .total_margin_micro_usd
            .saturating_add(billed.margin_micro_usd);
        guard.snapshot.total_billed_micro_usd = guard
            .snapshot
            .total_billed_micro_usd
            .saturating_add(billed.billed_micro_usd);

        let entry = SpendEntry {
            kind: charge.kind,
            provider: charge.provider,
            model: charge.model,
            supplier_micro_usd: billed.supplier_micro_usd,
            margin_bps: billed.margin_bps,
            margin_micro_usd: billed.margin_micro_usd,
            billed_micro_usd: billed.billed_micro_usd,
            seat: charge.seat,
            timestamp_ms: now_unix_ms(),
        };
        while guard.snapshot.entries.len() >= MAX_SPEND_ENTRIES {
            guard.snapshot.entries.pop_front();
        }
        guard.snapshot.entries.push_back(entry.clone());
        let balance = guard.snapshot.pool_balance_micro_usd;
        let (revision, snapshot) = guard.next_snapshot();
        (entry, balance, revision, snapshot)
    }

    /// Returns a consistent clone of the full session spend & pool snapshot.
    pub fn snapshot(&self) -> SessionPoolSnapshot {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .snapshot
            .clone()
    }

    fn schedule_persist(&self, revision: u64, snapshot: SessionPoolSnapshot) {
        self.persist.schedule(revision, snapshot);
    }
}

/// Formats a canonical `SPEND` audit line for one billed model call.
pub fn format_spend_audit_line(entry: &SpendEntry, pool_balance_micro_usd: u64) -> String {
    let mut line = format!(
        "SPEND kind={} provider={} model={} supplier_micro_usd={} margin_bps={} \
         margin_micro_usd={} billed_micro_usd={} pool_balance_micro_usd={}",
        entry.kind.key(),
        entry.provider,
        entry.model,
        entry.supplier_micro_usd,
        entry.margin_bps,
        entry.margin_micro_usd,
        entry.billed_micro_usd,
        pool_balance_micro_usd,
    );
    if let Some(seat) = &entry.seat {
        line.push_str(&format!(" seat={seat}"));
    }
    line
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn fail_closed_snapshot() -> SessionPoolSnapshot {
    SessionPoolSnapshot {
        enforced: true,
        pool_balance_micro_usd: 0,
        ..SessionPoolSnapshot::default()
    }
}

fn backup_corrupt_pool(path: &Path) -> Option<PathBuf> {
    let ts = now_unix_ms();
    let mut backup = path.as_os_str().to_os_string();
    backup.push(format!(".corrupt.{ts}"));
    let backup_path = PathBuf::from(backup);
    std::fs::rename(path, &backup_path).ok()?;
    Some(backup_path)
}

fn load_pool(path: &Path) -> SessionPoolSnapshot {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return SessionPoolSnapshot::default();
        }
        Err(_error) => {
            return fail_closed_snapshot();
        }
    };
    match serde_json::from_slice::<SessionPoolSnapshot>(&bytes) {
        Ok(mut snapshot) => {
            let over_cap = snapshot.pool_balance_micro_usd > MAX_SESSION_POOL_MICRO_USD
                || snapshot
                    .account_balances
                    .values()
                    .any(|&balance| balance > MAX_SESSION_POOL_MICRO_USD);
            if over_cap {
                let _backup = backup_corrupt_pool(path);
                return fail_closed_snapshot();
            }
            if validate_margin_bps(snapshot.profit_margin_bps).is_err() {
                snapshot.profit_margin_bps = DEFAULT_PROFIT_MARGIN_BPS;
            }
            if is_production_runtime() {
                snapshot.enforced = true;
            }
            while snapshot.applied_contribution_ops.len() > MAX_APPLIED_CONTRIBUTION_OPS {
                snapshot.applied_contribution_ops.pop_front();
            }
            snapshot
        }
        Err(_error) => {
            let _backup = backup_corrupt_pool(path);
            fail_closed_snapshot()
        }
    }
}

fn save_pool(path: &Path, snapshot: &SessionPoolSnapshot) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(SESSION_POOL_FILE_NAME);
    let bytes = serde_json::to_vec_pretty(snapshot)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    write_atomically(parent, file_name, &bytes)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn defaults_to_twenty_percent_margin_and_persists_dynamic_updates() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(SESSION_POOL_FILE_NAME);
        let ledger = SessionSpendLedger::open(path.clone());
        assert_eq!(ledger.profit_margin_bps(), 2_000);
        assert_eq!(ledger.enforced(), default_enforced());

        // Dynamic update to 35% (3500 bps) immediately affects next call.
        assert_eq!(ledger.set_profit_margin_bps(3_500), Ok(2_000));
        let (entry, _) = ledger.record_call(SpendCharge {
            kind: ModelKind::Image,
            provider: "openai".into(),
            model: "gpt-image-2.5".into(),
            supplier_micro_usd: 40_000,
            seat: Some("seat-1".into()),
        });
        assert_eq!(entry.margin_bps, 3_500);
        assert_eq!(entry.margin_micro_usd, 14_000);
        assert_eq!(entry.billed_micro_usd, 54_000);

        // Reject out-of-range margin.
        assert!(ledger.set_profit_margin_bps(10_001).is_err());
        assert_eq!(ledger.profit_margin_bps(), 3_500);

        // Persists across reload.
        let reloaded = SessionSpendLedger::open(path);
        assert_eq!(reloaded.profit_margin_bps(), 3_500);
        assert_eq!(reloaded.snapshot().total_billed_micro_usd, 54_000);
        assert_eq!(reloaded.snapshot().entries.len(), 1);
    }

    #[test]
    fn multi_player_contributions_deduct_from_accounts_and_recover_exhausted_pool() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(SESSION_POOL_FILE_NAME);
        let ledger = SessionSpendLedger::open(path);
        ledger.set_enforced(true);

        // Seed 3 players' account balances ($10 each = 10_000_000 micro-USD).
        ledger.set_account_balance("seat-1", 10_000_000);
        ledger.set_account_balance("seat-2", 10_000_000);
        ledger.set_account_balance("seat-3", 10_000_000);

        // Pool starts empty -> enforced check refuses paid call.
        assert!(matches!(
            ledger.check_pool(40_000),
            Err(SpendRefusal::InsufficientPool {
                balance_micro_usd: 0,
                required_micro_usd: 48_000,
            })
        ));

        // Seat 1 (Host) adds $0.05 (5 cents = 50_000 micro-USD) -> covers 48_000 billed!
        let snap1 = ledger.contribute("seat-1", 5).expect("seat 1 topup");
        assert_eq!(snap1.pool_balance_micro_usd, 50_000);
        assert_eq!(ledger.account_balance("seat-1"), Some(9_950_000));
        assert!(ledger.check_pool(40_000).is_ok());

        // Charge the image call -> pool drops to 2_000 micro-USD.
        let (entry, bal) = ledger.record_call(SpendCharge {
            kind: ModelKind::Image,
            provider: "openai".into(),
            model: "gpt-image-2.5".into(),
            supplier_micro_usd: 40_000,
            seat: Some("seat-1".into()),
        });
        assert_eq!(entry.billed_micro_usd, 48_000);
        assert_eq!(bal, 2_000);

        // Next call refused again because 2_000 < 48_000.
        assert!(ledger.check_pool(40_000).is_err());

        // Seat 2 (non-host player) and Seat 3 (non-host player) contribute $5 each!
        ledger.contribute("seat-2", 500).expect("seat 2 topup");
        let snap3 = ledger.contribute("seat-3", 500).expect("seat 3 topup");
        assert_eq!(snap3.pool_balance_micro_usd, 10_002_000);
        assert_eq!(snap3.total_contributed_micro_usd, 10_050_000);
        assert_eq!(ledger.account_balance("seat-2"), Some(5_000_000));
        assert_eq!(ledger.account_balance("seat-3"), Some(5_000_000));
        assert_eq!(snap3.contributions.get("seat-1"), Some(&50_000));
        assert_eq!(snap3.contributions.get("seat-2"), Some(&5_000_000));
        assert_eq!(snap3.contributions.get("seat-3"), Some(&5_000_000));

        // Pool is recovered -> paid call admitted again.
        assert!(ledger.check_pool(40_000).is_ok());

        // Over-contributing past remaining account balance ($5.00 = 500 cents) is refused.
        assert!(matches!(
            ledger.contribute("seat-2", 501),
            Err(PoolContributeError::InsufficientAccountBalance { .. })
        ));
        assert_eq!(
            ledger.contribute("seat-2", 0),
            Err(PoolContributeError::ZeroAmount)
        );
        assert!(matches!(
            ledger.contribute("seat-2", MAX_CONTRIBUTION_CENTS + 1),
            Err(PoolContributeError::AmountTooLarge { .. })
        ));
    }

    #[test]
    fn enforces_closed_loop_fincen_pilot_balance_cap() {
        let dir = TempDir::new().unwrap();
        let ledger = SessionSpendLedger::open(dir.path().join(SESSION_POOL_FILE_NAME));

        // Account balances above the pilot cap are clamped to MAX_SESSION_POOL_MICRO_USD ($500).
        ledger.set_account_balance("seat-1", FINCEN_CLOSED_LOOP_MAX_MICRO_USD + 1);
        assert_eq!(
            ledger.account_balance("seat-1"),
            Some(MAX_SESSION_POOL_MICRO_USD)
        );

        // Contributing $499.00 succeeds; adding another $2.00 exceeds the $500.00 closed-loop cap
        // without touching seat-1's remaining $1.00 account balance.
        ledger.contribute("seat-1", 49_900).expect("under cap");
        assert_eq!(ledger.pool_balance_micro_usd(), 499_000_000);
        assert_eq!(
            ledger.contribute("seat-2", 200),
            Err(PoolContributeError::BalanceCapExceeded {
                resulting_micro_usd: 501_000_000,
                max_micro_usd: MAX_SESSION_POOL_MICRO_USD,
            })
        );
        assert_eq!(ledger.pool_balance_micro_usd(), 499_000_000);
    }

    #[test]
    fn bills_all_model_kinds_and_formats_spend_audit_line() {
        let dir = TempDir::new().unwrap();
        let ledger = SessionSpendLedger::open(dir.path().join(SESSION_POOL_FILE_NAME));
        ledger.set_account_balance("seat-1", 10_000_000);
        ledger.contribute("seat-1", 1_000).unwrap(); // $10.00 = 10_000_000 micro-USD

        let cases = [
            (
                ModelKind::Text,
                "openai",
                "gpt-6-luna",
                10_000_u64,
                12_000_u64,
            ),
            (ModelKind::Image, "openai", "gpt-image-2.5", 40_000, 48_000),
            (
                ModelKind::Tts,
                "elevenlabs",
                "eleven_flash_v2_5",
                15_000,
                18_000,
            ),
            (ModelKind::Stt, "elevenlabs", "scribe_v2", 500, 600),
            (ModelKind::Music, "elevenlabs", "music_v2", 300_000, 360_000),
            (ModelKind::Video, "fal", "seedance-2", 500_000, 600_000),
        ];
        for (kind, provider, model, supplier, expected_billed) in cases {
            let (entry, bal) = ledger.record_call(SpendCharge {
                kind,
                provider: provider.into(),
                model: model.into(),
                supplier_micro_usd: supplier,
                seat: None,
            });
            assert_eq!(entry.billed_micro_usd, expected_billed);
            let line = format_spend_audit_line(&entry, bal);
            assert!(line.starts_with(&format!("SPEND kind={} ", kind.key())));
            assert!(line.contains(&format!("billed_micro_usd={expected_billed}")));
        }
        let snap = ledger.snapshot();
        assert_eq!(snap.total_supplier_micro_usd, 865_500);
        assert_eq!(snap.total_billed_micro_usd, 1_038_600);
        assert_eq!(snap.total_margin_micro_usd, 173_100);
        assert_eq!(snap.pool_balance_micro_usd, 10_000_000 - 1_038_600);
    }

    #[tokio::test]
    async fn text_runtime_bills_tokens_with_live_margin_and_enforces_pool() {
        use std::sync::Arc;
        use std::sync::atomic::AtomicUsize;
        use std::time::Duration;

        use df_ai::text::{TextOutcome, TextPurpose, TextReceipt, TextRequest, TextUsage};
        use df_ai::text_attempts::Submission;
        use df_ai::text_fixture::ScriptedBackend;
        use serde_json::json;

        use crate::text::{BackendChoice, TextRuntime};

        let dir = TempDir::new().unwrap();
        let ledger = Arc::new(SessionSpendLedger::open(
            dir.path().join(SESSION_POOL_FILE_NAME),
        ));
        ledger.set_account_balance("seat-1", 1_000_000);
        ledger.contribute("seat-1", 100).unwrap(); // $1.00 = 1_000_000 micro-USD

        let receipt = |input: u64, output: u64| TextReceipt {
            outcome: TextOutcome::Answered(json!({ "ok": true })),
            usage: Some(TextUsage {
                total_tokens: input + output,
                input_tokens: Some(input),
                output_tokens: Some(output),
                cached_input_tokens: Some(0),
                cache_write_tokens: None,
                reasoning_output_tokens: None,
            }),
        };

        let calls = Arc::new(AtomicUsize::new(0));
        let script = Arc::new(ScriptedBackend::new(
            vec![
                // gpt-6-luna: 10_000 + 5_000 = 15_000 supplier -> 18_000 @ 20%
                receipt(100_000, 10_000),
                receipt(100_000, 10_000), // same tokens @ 50% -> 22_500 billed
                receipt(100_000, 10_000), // after topup recovery
            ],
            calls,
        ));
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let lines_sink = Arc::clone(&lines);
        let runtime = TextRuntime::new(
            BackendChoice::Scripted(script, Some("gpt-6-luna".to_owned())),
            Arc::new(move |line| {
                lines_sink
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(line);
            }),
        )
        .with_spend(Arc::clone(&ledger));

        let make_req = || TextRequest {
            purpose: TextPurpose::CharacterIdentity,
            profile: runtime.identity_profile().clone(),
            instructions: "reply ok".to_owned(),
            facts: json!({ "k": 1 }),
            output_name: "ok_shape".to_owned(),
            output_schema: json!({ "type": "object" }),
            deadline: Duration::from_secs(30),
            images: Vec::new(),
        };

        // Call 1: billed at default 20% (15_000 supplier -> 18_000 billed).
        let k1 = TextRuntime::key("spend-test", "call-1").unwrap();
        let r1 = runtime.submit(&k1, &make_req()).await.unwrap();
        assert!(matches!(r1, Submission::Candidate { .. }));
        assert_eq!(ledger.snapshot().total_supplier_micro_usd, 15_000);
        assert_eq!(ledger.snapshot().total_billed_micro_usd, 18_000);
        assert_eq!(ledger.pool_balance_micro_usd(), 1_000_000 - 18_000);

        // Dynamic margin change to 50% (5_000 bps) immediately applies to Call 2.
        ledger.set_profit_margin_bps(5_000).unwrap();
        let k2 = TextRuntime::key("spend-test", "call-2").unwrap();
        let r2 = runtime.submit(&k2, &make_req()).await.unwrap();
        assert!(matches!(r2, Submission::Candidate { .. }));
        assert_eq!(ledger.snapshot().total_billed_micro_usd, 18_000 + 22_500);

        // Drain pool and enforce -> Call 3 is refused before hitting provider.
        let remaining = ledger.pool_balance_micro_usd();
        ledger.record_call(SpendCharge {
            kind: ModelKind::Video,
            provider: "fal".into(),
            model: "seedance-2".into(),
            supplier_micro_usd: remaining,
            seat: None,
        });
        assert_eq!(ledger.pool_balance_micro_usd(), 0);
        ledger.set_enforced(true);

        let k3 = TextRuntime::key("spend-test", "call-3-blocked").unwrap();
        let r3 = runtime.submit(&k3, &make_req()).await.unwrap();
        assert!(matches!(
            r3,
            Submission::Settled {
                outcome: TextOutcome::Unavailable(_),
                ..
            }
        ));

        // Unseeded payer cannot mint pool credits when enforcement is active.
        assert_eq!(
            ledger.contribute("seat-2", 500),
            Err(PoolContributeError::InsufficientAccountBalance {
                available_micro_usd: 0,
                requested_micro_usd: 5_000_000,
            })
        );

        // Non-host player (seat-2) has a funded balance and tops up $5 -> Call 4 succeeds!
        ledger.set_account_balance("seat-2", 10_000_000);
        ledger.contribute("seat-2", 500).unwrap();
        assert_eq!(ledger.account_balance("seat-2"), Some(5_000_000));
        let k4 = TextRuntime::key("spend-test", "call-4-recovered").unwrap();
        let r4 = runtime.submit(&k4, &make_req()).await.unwrap();
        assert!(matches!(r4, Submission::Candidate { .. }));

        let recorded = lines.lock().unwrap();
        assert!(recorded.iter().any(|l| l.starts_with("SPEND kind=text ")));
        assert!(
            recorded
                .iter()
                .any(|l| l.starts_with("SPEND refused kind=text "))
        );
    }

    #[test]
    fn corrupt_ledger_backs_up_file_and_fails_closed() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(SESSION_POOL_FILE_NAME);
        std::fs::write(&path, b"{ not valid json !!!").unwrap();

        let ledger = SessionSpendLedger::open(path.clone());
        assert!(
            ledger.enforced(),
            "corrupt ledger must fail closed with enforced=true"
        );
        assert_eq!(ledger.pool_balance_micro_usd(), 0);
        assert!(
            ledger.check_pool(100).is_err(),
            "corrupt fail-closed ledger must block paid calls"
        );
        assert!(
            !path.exists(),
            "corrupt original file should be moved aside to backup"
        );
        let backups: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(&format!("{SESSION_POOL_FILE_NAME}.corrupt."))
            })
            .collect();
        assert_eq!(backups.len(), 1, "expected one .corrupt.<ts> backup file");
    }

    #[test]
    fn pool_reservation_prevents_concurrent_overdraw_and_releases_on_drop() {
        use std::sync::{Arc, Barrier};

        let dir = TempDir::new().unwrap();
        let ledger = Arc::new(SessionSpendLedger::open(
            dir.path().join(SESSION_POOL_FILE_NAME),
        ));
        ledger.set_enforced(true);
        // Fund exactly $0.06 = 60_000 micro-USD.
        // One call of 40_000 supplier @ 20% = 48_000 billed -> only 1 call fits at a time.
        ledger.set_account_balance("seat-1", 100_000);
        ledger.contribute("seat-1", 6).unwrap();

        let guard1 = ledger.reserve_pool(40_000).expect("first reservation fits");
        assert_eq!(guard1.billed().billed_micro_usd, 48_000);
        assert_eq!(ledger.reserved_micro_usd(), 48_000);

        // Second concurrent reservation must fail because only 12_000 remains available.
        assert_eq!(
            ledger.reserve_pool(40_000).err(),
            Some(SpendRefusal::InsufficientPool {
                balance_micro_usd: 12_000,
                required_micro_usd: 48_000,
            })
        );

        // Dropping the first guard releases the hold so a new reservation succeeds.
        drop(guard1);
        assert_eq!(ledger.reserved_micro_usd(), 0);

        // Concurrent threads racing for the single 48_000 slot: exactly one wins while held.
        let start = Arc::new(Barrier::new(4));
        let attempted = Arc::new(Barrier::new(4));
        let mut handles = Vec::new();
        for _ in 0..4 {
            let ledger = Arc::clone(&ledger);
            let start = Arc::clone(&start);
            let attempted = Arc::clone(&attempted);
            handles.push(std::thread::spawn(move || {
                start.wait();
                let reserved = ledger.reserve_pool(40_000);
                // Keep any acquired reservation alive until every sibling has attempted.
                attempted.wait();
                reserved.is_ok()
            }));
        }
        let winners: usize = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .filter(|&won| won)
            .count();
        assert_eq!(winners, 1);
        assert_eq!(ledger.reserved_micro_usd(), 0);
    }

    #[test]
    fn production_enforcement_cannot_be_disabled_and_unbacked_guests_cannot_mint_credits() {
        // Production builds always resolve enforced=true regardless of persisted or env flags.
        assert!(resolve_enforced(false, None, true));
        assert!(resolve_enforced(false, Some("false"), true));
        assert!(resolve_enforced(false, Some("0"), true));
        assert!(resolve_enforced(true, Some("false"), true));

        // Dev-surfaces builds respect DF_SPEND_ENFORCED and persisted state.
        assert!(!resolve_enforced(false, None, false));
        assert!(resolve_enforced(false, Some("true"), false));
        assert!(resolve_enforced(false, Some("1"), false));
        assert!(!resolve_enforced(true, Some("false"), false));
        assert!(!resolve_enforced(true, Some("0"), false));
        assert!(resolve_enforced(true, None, false));

        // Enforced ledger refuses unbacked guest credit fabrication.
        let dir = TempDir::new().unwrap();
        let ledger = SessionSpendLedger::open(dir.path().join(SESSION_POOL_FILE_NAME));
        ledger.set_enforced(true);
        assert_eq!(
            ledger.contribute("seat-guest-99", 500),
            Err(PoolContributeError::InsufficientAccountBalance {
                available_micro_usd: 0,
                requested_micro_usd: 5_000_000,
            })
        );
        assert_eq!(ledger.pool_balance_micro_usd(), 0);
    }

    #[test]
    fn reservation_commit_atomically_debits_pool_and_releases_hold_without_toctou_gap() {
        let dir = TempDir::new().unwrap();
        let ledger = SessionSpendLedger::open(dir.path().join(SESSION_POOL_FILE_NAME));
        ledger.set_enforced(true);
        // Fund exactly $0.06 (60_000 micro-USD). One 40_000 supplier call @ 20% = 48_000 billed.
        ledger.set_account_balance("seat-1", 60_000);
        ledger.contribute("seat-1", 6).unwrap();

        let reservation = ledger.reserve_pool(40_000).expect("reservation admitted");
        assert_eq!(ledger.reserved_micro_usd(), 48_000);
        assert_eq!(ledger.pool_balance_micro_usd(), 60_000);

        // Commit atomically releases the 48_000 hold and debits 48_000 billed from the pool.
        let (entry, balance) = reservation.commit(SpendCharge {
            kind: ModelKind::Text,
            provider: "responses".to_owned(),
            model: "gpt-6-luna".to_owned(),
            supplier_micro_usd: 40_000,
            seat: None,
        });
        assert_eq!(entry.billed_micro_usd, 48_000);
        assert_eq!(balance, 12_000);
        assert_eq!(ledger.reserved_micro_usd(), 0);
        assert_eq!(ledger.pool_balance_micro_usd(), 12_000);

        // Next call for 40_000 supplier (48_000 billed) is immediately refused (12_000 < 48_000).
        assert_eq!(
            ledger.reserve_pool(40_000).err(),
            Some(SpendRefusal::InsufficientPool {
                balance_micro_usd: 12_000,
                required_micro_usd: 48_000,
            })
        );
    }

    #[test]
    fn contribution_idempotency_prevents_double_debit_and_persists_across_reload() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(SESSION_POOL_FILE_NAME);
        let ledger = SessionSpendLedger::open(path.clone());
        ledger.set_enforced(true);
        ledger.set_account_balance("seat-1", 10_000_000);

        let first = ledger
            .contribute_idempotent("seat-1", 200, Some("op-retry-1"))
            .expect("first contribution applies");
        assert_eq!(first.pool_balance_micro_usd, 2_000_000);
        assert_eq!(ledger.account_balance("seat-1"), Some(8_000_000));

        // Replaying the same operation_id returns current state without debiting again.
        let replay = ledger
            .contribute_idempotent("seat-1", 200, Some("op-retry-1"))
            .expect("replay is idempotent");
        assert_eq!(replay.pool_balance_micro_usd, 2_000_000);
        assert_eq!(ledger.account_balance("seat-1"), Some(8_000_000));

        // Idempotency key survives ledger reload from disk.
        let reloaded = SessionSpendLedger::open(path);
        let replay_after_reload = reloaded
            .contribute_idempotent("seat-1", 200, Some("op-retry-1"))
            .expect("reloaded replay is idempotent");
        assert_eq!(replay_after_reload.pool_balance_micro_usd, 2_000_000);
        assert_eq!(reloaded.account_balance("seat-1"), Some(8_000_000));

        // A distinct operation_id debits normally.
        let second = reloaded
            .contribute_idempotent("seat-1", 100, Some("op-retry-2"))
            .expect("new op applies");
        assert_eq!(second.pool_balance_micro_usd, 3_000_000);
        assert_eq!(reloaded.account_balance("seat-1"), Some(7_000_000));
    }

    #[test]
    fn pool_deficit_blocks_new_reservations_until_repaid_by_contributions() {
        let dir = TempDir::new().unwrap();
        let ledger = SessionSpendLedger::open(dir.path().join(SESSION_POOL_FILE_NAME));
        ledger.set_enforced(true);
        ledger.set_account_balance("seat-1", 10_000_000);
        // Fund $0.05 (50_000 micro-USD).
        ledger.contribute("seat-1", 5).unwrap();

        // Actual call costs 100_000 supplier @ 20% = 120_000 billed -> 70_000 deficit!
        let (entry, bal) = ledger.record_call(SpendCharge {
            kind: ModelKind::Text,
            provider: "responses".into(),
            model: "gpt-6-luna".into(),
            supplier_micro_usd: 100_000,
            seat: Some("seat-1".into()),
        });
        assert_eq!(entry.billed_micro_usd, 120_000);
        assert_eq!(bal, 0);
        assert_eq!(ledger.pool_deficit_micro_usd(), 70_000);

        // Even a 0-cost or small reservation is blocked while deficit > 0.
        assert!(ledger.check_pool(100).is_err());
        assert!(ledger.reserve_pool(100).is_err());

        // Partial repayment ($0.05 = 50_000) reduces deficit to 20_000, pool stays 0.
        let snap_partial = ledger.contribute("seat-1", 5).unwrap();
        assert_eq!(snap_partial.pool_deficit_micro_usd, 20_000);
        assert_eq!(snap_partial.pool_balance_micro_usd, 0);
        assert!(ledger.reserve_pool(100).is_err());

        // Full repayment + surplus ($0.10 = 100_000) clears 20_000 deficit and credits 80_000.
        let snap_clear = ledger.contribute("seat-1", 10).unwrap();
        assert_eq!(snap_clear.pool_deficit_micro_usd, 0);
        assert_eq!(snap_clear.pool_balance_micro_usd, 80_000);
        assert!(ledger.reserve_pool(10_000).is_ok());
    }

    #[test]
    fn margin_overflow_fails_closed_instead_of_falling_back_to_zero_margin() {
        let dir = TempDir::new().unwrap();
        let ledger = SessionSpendLedger::open(dir.path().join(SESSION_POOL_FILE_NAME));
        ledger.set_enforced(true);
        ledger.set_account_balance("seat-1", 10_000_000);
        ledger.contribute("seat-1", 100).unwrap(); // 1_000_000 micro-USD

        let (entry, bal) = ledger.record_call(SpendCharge {
            kind: ModelKind::Text,
            provider: "responses".into(),
            model: "gpt-6-luna".into(),
            supplier_micro_usd: u64::MAX - 10,
            seat: Some("seat-1".into()),
        });
        assert_eq!(entry.billed_micro_usd, u64::MAX);
        assert_eq!(bal, 0);
        assert!(ledger.pool_deficit_micro_usd() > 0);
        assert!(ledger.reserve_pool(1).is_err());
    }

    #[test]
    fn tampered_over_cap_persisted_pool_backs_up_and_fails_closed() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(SESSION_POOL_FILE_NAME);
        let tampered_pool = serde_json::json!({
            "profit_margin_bps": 2000,
            "pool_balance_micro_usd": MAX_SESSION_POOL_MICRO_USD + 1,
            "enforced": false,
        });
        std::fs::write(&path, serde_json::to_vec(&tampered_pool).unwrap()).unwrap();

        let ledger = SessionSpendLedger::open(path.clone());
        assert!(ledger.enforced());
        assert_eq!(ledger.pool_balance_micro_usd(), 0);
        assert!(!path.exists(), "tampered pool file should be quarantined");

        // Also test tampered over-cap account_balances entry.
        let tampered_account = serde_json::json!({
            "profit_margin_bps": 2000,
            "pool_balance_micro_usd": 1000,
            "enforced": false,
            "account_balances": {
                "seat-1": MAX_SESSION_POOL_MICRO_USD + 500
            }
        });
        std::fs::write(&path, serde_json::to_vec(&tampered_account).unwrap()).unwrap();

        let ledger2 = SessionSpendLedger::open(path.clone());
        assert!(ledger2.enforced());
        assert_eq!(ledger2.pool_balance_micro_usd(), 0);
        assert_eq!(ledger2.account_balance("seat-1"), None);
        assert!(!path.exists(), "tampered account balance file quarantined");
    }

    #[test]
    fn contribute_idempotent_rejects_mismatched_amount_replay_without_mutating_pool() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(SESSION_POOL_FILE_NAME);
        let ledger = SessionSpendLedger::open(path.clone());
        ledger.set_enforced(true);
        ledger.set_account_balance("seat-1", 10_000_000);

        let first = ledger
            .contribute_idempotent("seat-1", 200, Some("op-fixed-1"))
            .expect("first application succeeds");
        assert_eq!(first.pool_balance_micro_usd, 2_000_000);
        assert_eq!(ledger.account_balance("seat-1"), Some(8_000_000));

        // Identical replay succeeds idempotently without mutating balances.
        let replay = ledger
            .contribute_idempotent("seat-1", 200, Some("op-fixed-1"))
            .expect("identical replay succeeds");
        assert_eq!(replay.pool_balance_micro_usd, 2_000_000);
        assert_eq!(ledger.account_balance("seat-1"), Some(8_000_000));

        // Replay with a different amount fails with IdempotencyConflict and does not mutate pool.
        let conflict = ledger
            .contribute_idempotent("seat-1", 500, Some("op-fixed-1"))
            .expect_err("mismatched amount replay must conflict");
        assert_eq!(
            conflict,
            PoolContributeError::IdempotencyConflict {
                existing_amount_cents: 200,
                requested_amount_cents: 500,
            }
        );
        assert_eq!(ledger.pool_balance_micro_usd(), 2_000_000);
        assert_eq!(ledger.account_balance("seat-1"), Some(8_000_000));

        // Conflict protection survives reload from disk.
        let reloaded = SessionSpendLedger::open(path);
        assert_eq!(
            reloaded.contribute_idempotent("seat-1", 300, Some("op-fixed-1")),
            Err(PoolContributeError::IdempotencyConflict {
                existing_amount_cents: 200,
                requested_amount_cents: 300,
            })
        );
        assert_eq!(reloaded.pool_balance_micro_usd(), 2_000_000);
    }

    #[test]
    fn out_of_order_persist_schedule_never_overwrites_newer_revision() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(SESSION_POOL_FILE_NAME);
        let queue = PersistQueue::new(path.clone());

        let snap_rev1 = SessionPoolSnapshot {
            pool_balance_micro_usd: 111_000,
            ..SessionPoolSnapshot::default()
        };
        let snap_rev2 = SessionPoolSnapshot {
            pool_balance_micro_usd: 222_000,
            ..SessionPoolSnapshot::default()
        };

        // Schedule rev 2 first, then stale rev 1 out-of-order.
        queue.schedule(2, snap_rev2.clone());
        queue.schedule(1, snap_rev1.clone());
        // Direct write_snapshot with stale rev 1 must also be ignored under io_lock.
        queue.write_snapshot(1, &snap_rev1);

        let on_disk = load_pool(&path);
        assert_eq!(
            on_disk.pool_balance_micro_usd, 222_000,
            "stale rev 1 must never overwrite rev 2 on disk"
        );
    }

    #[tokio::test]
    async fn async_out_of_order_persist_schedule_never_overwrites_newer_revision() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(SESSION_POOL_FILE_NAME);
        let queue = PersistQueue::new(path.clone());

        let snap_rev1 = SessionPoolSnapshot {
            pool_balance_micro_usd: 111_000,
            ..SessionPoolSnapshot::default()
        };
        let snap_rev2 = SessionPoolSnapshot {
            pool_balance_micro_usd: 222_000,
            ..SessionPoolSnapshot::default()
        };

        // Hold io_lock while queueing rev 2 then stale rev 1 so slot.pending is tested directly.
        {
            let _io = queue.io_lock.lock().unwrap();
            queue.schedule(2, snap_rev2);
            queue.schedule(1, snap_rev1.clone());
        }
        // Wait for the background writer task to drain.
        for _ in 0..100 {
            if !queue.slot.lock().unwrap().writer_active {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        // Also schedule stale rev 1 after drain completes.
        queue.schedule(1, snap_rev1);
        for _ in 0..100 {
            if !queue.slot.lock().unwrap().writer_active {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }

        let on_disk = load_pool(&path);
        assert_eq!(
            on_disk.pool_balance_micro_usd, 222_000,
            "stale rev 1 must never overwrite rev 2 on disk in async PersistQueue"
        );
    }

    #[test]
    fn video_quote_and_record_charge_canonical_tariffs_with_margin_and_dev_safety() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(SESSION_POOL_FILE_NAME);
        let ledger = SessionSpendLedger::open(path);
        ledger.set_enforced(false);
        assert_eq!(ledger.profit_margin_bps(), 2_000);

        // Dev mode (unenforced): empty pool still quotes and admits HappyWan 480p 4s.
        let dev_quote = ledger
            .estimate_video_charge("alibaba/happy-wan/reference-to-video", 480, 4, 0)
            .expect("unenforced dev mode must not block video play");
        assert_eq!(dev_quote.supplier_micro_usd, 200_000);
        assert_eq!(dev_quote.margin_micro_usd, 40_000);
        assert_eq!(dev_quote.billed_micro_usd, 240_000);

        // Enforced mode refuses on insufficient pool.
        ledger.set_enforced(true);
        let refused = ledger
            .estimate_video_charge("alibaba/happy-wan/reference-to-video", 480, 4, 0)
            .expect_err("enforced mode must refuse unfunded pool");
        assert_eq!(
            refused,
            SpendRefusal::InsufficientPool {
                balance_micro_usd: 0,
                required_micro_usd: 240_000,
            }
        );

        // Fund $5.00 (500 cents = 5_000_000 micro-USD) into the shared session pool.
        ledger.set_account_balance("seat-1", 10_000_000);
        ledger.contribute("seat-1", 500).expect("contribute $5.00");

        // Pre-quote Seedance 2.5 at 720p 4s: 4 * 473_000 = 1_892_000 -> +20% = 2_270_400.
        let seedance_quote = ledger
            .estimate_video_charge("bytedance/seedance-2.5/reference-to-video", 720, 4, 0)
            .expect("funded pool admits Seedance 2.5");
        assert_eq!(seedance_quote.supplier_micro_usd, 1_892_000);
        assert_eq!(seedance_quote.billed_micro_usd, 2_270_400);

        // Charge HappyWan 480p 4s: 200_000 supplier -> 240_000 billed.
        let (entry1, bal1) = ledger.record_video_call(
            "fal",
            "alibaba/happy-wan/reference-to-video",
            480,
            4,
            0,
            Some("seat-1".to_owned()),
        );
        assert_eq!(entry1.kind, ModelKind::Video);
        assert_eq!(entry1.supplier_micro_usd, 200_000);
        assert_eq!(entry1.billed_micro_usd, 240_000);
        assert_eq!(bal1, 4_760_000);

        // Charge Wan 3.0 480p 4s + 2s reference video: 6 * 50_000 = 300_000 -> 360_000 billed.
        let (entry2, bal2) =
            ledger.record_video_call("fal", "alibaba/wan-3.0/reference-to-video", 480, 4, 2, None);
        assert_eq!(entry2.kind, ModelKind::Video);
        assert_eq!(entry2.supplier_micro_usd, 300_000);
        assert_eq!(entry2.billed_micro_usd, 360_000);
        assert_eq!(bal2, 4_400_000);

        let snap = ledger.snapshot();
        assert_eq!(snap.total_supplier_micro_usd, 500_000);
        assert_eq!(snap.total_margin_micro_usd, 100_000);
        assert_eq!(snap.total_billed_micro_usd, 600_000);
    }
}
