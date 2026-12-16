//! Thread-safe, disk-persisted session spend and pool ledger operations.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use df_commerce::margin::{
    BilledCost, MICRO_USD_PER_CENT, MarginError, ModelKind, apply_profit_margin,
    validate_margin_bps, video_model_supplier_micro_usd,
};

use super::persist::{PersistQueue, load_pool};
use super::reservation::{OwnedPoolReservation, PoolReservation};
use super::types::{
    LedgerState, MAX_APPLIED_CONTRIBUTION_OPS, MAX_CONTRIBUTION_CENTS, MAX_OPERATION_ID_LEN,
    MAX_SESSION_POOL_MICRO_USD, MAX_SPEND_ENTRIES, PROFIT_MARGIN_BPS_VARIABLE, PoolContributeError,
    SESSION_POOL_FILE_NAME, SPEND_ENFORCED_VARIABLE, SessionPoolSnapshot, SessionPoolSummaryData,
    SpendCharge, SpendEntry, SpendRefusal, is_production_runtime, now_unix_ms, resolve_enforced,
};

/// Thread-safe, disk-persisted unified spend and session pool ledger.
pub struct SessionSpendLedger {
    pub(super) state: Mutex<LedgerState>,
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

    /// Zero-entry-clone pool view for a single payer (`GET /play/seat/pool`), avoiding cloning
    /// up to [`MAX_SPEND_ENTRIES`] itemized spend entries on every poll.
    pub fn payer_pool_view(&self, payer_id: &str) -> df_playground::seat::wire::SessionPoolView {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        Self::payer_pool_view_from(&guard.snapshot, payer_id)
    }

    fn payer_pool_view_from(
        snapshot: &SessionPoolSnapshot,
        payer_id: &str,
    ) -> df_playground::seat::wire::SessionPoolView {
        // Privacy guardrail: never expose other players' raw account_ids or individual contribution
        // amounts to other seats by default.
        df_playground::seat::wire::SessionPoolView {
            balance_micro_usd: snapshot.pool_balance_micro_usd,
            total_contributed_micro_usd: snapshot.total_contributed_micro_usd,
            total_billed_micro_usd: snapshot.total_billed_micro_usd,
            profit_margin_bps: snapshot.profit_margin_bps,
            enforced: snapshot.enforced,
            your_account_balance_micro_usd: snapshot.account_balances.get(payer_id).copied(),
            your_contributed_micro_usd: snapshot.contributions.get(payer_id).copied().unwrap_or(0),
            contributors: Vec::new(),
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

    fn prepare_contribution(
        payer_id: &str,
        amount_cents: u64,
        operation_id: Option<&str>,
    ) -> Result<(u64, Option<String>), PoolContributeError> {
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
        Ok((amount_micro_usd, op_key))
    }

    /// Applies an idempotent contribution under `guard`, returning `Ok(true)` when newly applied
    /// (requiring persistence) or `Ok(false)` when satisfied by an existing idempotency record.
    fn apply_contribution_locked(
        guard: &mut LedgerState,
        payer_id: &str,
        amount_cents: u64,
        amount_micro_usd: u64,
        op_key: Option<String>,
    ) -> Result<bool, PoolContributeError> {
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
            return Ok(false);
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
        Ok(true)
    }

    /// Idempotently contributes `amount_cents` from `payer_id` into the shared session pool and
    /// returns the caller's [`SessionPoolView`] without double-cloning [`SessionPoolSnapshot`].
    pub fn contribute_idempotent_view(
        &self,
        payer_id: &str,
        amount_cents: u64,
        operation_id: Option<&str>,
    ) -> Result<df_playground::seat::wire::SessionPoolView, PoolContributeError> {
        let (amount_micro_usd, op_key) =
            Self::prepare_contribution(payer_id, amount_cents, operation_id)?;
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let applied = Self::apply_contribution_locked(
            &mut guard,
            payer_id,
            amount_cents,
            amount_micro_usd,
            op_key,
        )?;
        let view = Self::payer_pool_view_from(&guard.snapshot, payer_id);
        if applied {
            let (revision, snapshot) = guard.next_snapshot();
            drop(guard);
            self.schedule_persist(revision, snapshot);
        }
        Ok(view)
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
        let (amount_micro_usd, op_key) =
            Self::prepare_contribution(payer_id, amount_cents, operation_id)?;
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let applied = Self::apply_contribution_locked(
            &mut guard,
            payer_id,
            amount_cents,
            amount_micro_usd,
            op_key,
        )?;
        if !applied {
            return Ok(guard.snapshot.clone());
        }
        let (revision, snapshot) = guard.next_snapshot();
        drop(guard);
        let returned = snapshot.clone();
        self.schedule_persist(revision, snapshot);
        Ok(returned)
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

    pub(super) fn record_call_locked(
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

    pub(super) fn schedule_persist(&self, revision: u64, snapshot: SessionPoolSnapshot) {
        self.persist.schedule(revision, snapshot);
    }
}
