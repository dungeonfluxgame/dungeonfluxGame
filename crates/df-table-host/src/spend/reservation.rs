//! RAII pool capacity reservation guards (borrowed and owned) for in-flight model calls.

use std::sync::{Arc, PoisonError};

use df_commerce::margin::BilledCost;

use super::ledger::SessionSpendLedger;
use super::types::{SpendCharge, SpendEntry};

/// RAII hold on the session pool while a paid model call is in flight.
///
/// Prevents concurrent calls from racing past pool enforcement. Dropping the reservation
/// automatically releases the held micro-USD back to the available pool.
pub struct PoolReservation<'a> {
    pub(super) ledger: &'a SessionSpendLedger,
    pub(super) billed: BilledCost,
    pub(super) held_micro_usd: u64,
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
    pub(super) ledger: Arc<SessionSpendLedger>,
    pub(super) held_micro_usd: u64,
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
