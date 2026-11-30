//! Fence updates and held work on the owner.
//!
//! An update applies at once and atomically (`apply_fence`), even while a write is out, and is
//! audited `fence.update`. Work (`HeldWork`) offered to the owner is checked against its claim: a
//! fence that invalidated it or a seat that departed ends it `Superseded`; a hold parks it within
//! `MAXIMUM_PARKED` items and `MAXIMUM_PARKED_BYTES` (else `ParkFull`, final); anything else runs
//! at once. Each later update re-checks the parked items in park order: `Invalidated` or
//! `Departed` ends one, a remaining hold keeps it, otherwise it is ready, and ready items run in
//! park order in `Serving`, rebuilt from the published table and checked again at handoff (an item
//! re-parked there keeps its place at the front). A `Restamp` is a rebuild: the work is rebuilt
//! (at most twice) against the new safety profile. The owner owns each box until `finish`.

use crate::engine::audit::EngineAudit;
use crate::engine::fence::{
    FenceClaim, FenceKey, FenceReport, FenceUpdate, FenceVerdict, HeldWork, HoldKey, WorkEnd,
};
use crate::engine::limits::{MAXIMUM_PARKED, MAXIMUM_PARKED_BYTES};

use super::Owner;
use super::save::WriteEnd;
use crate::engine::report::EngineError;

/// How many times work is rebuilt against a moving safety profile before it is given up.
const MAXIMUM_RESTAMPS: u32 = 2;

/// One parked item: where it stands in arrival order, the claim it is checked against (the one
/// it was built on, or the one its last rebuild returned), and the work.
struct Entry {
    seq: u64,
    claim: FenceClaim,
    work: Box<dyn HeldWork>,
}

/// Work waiting behind a hold. Items keep their arrival order whatever order their holds clear
/// in: the oldest ready item runs first.
#[derive(Default)]
pub(super) struct Parked {
    entries: Vec<Entry>,
    next: u64,
    bytes: usize,
}

impl Parked {
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether `bytes` more could be parked.
    fn has_room_for(&self, bytes: usize) -> bool {
        self.len() < MAXIMUM_PARKED && self.bytes.saturating_add(bytes) <= MAXIMUM_PARKED_BYTES
    }

    /// Every parked item, emptying the parking.
    pub(super) fn take_all(&mut self) -> Vec<Box<dyn HeldWork>> {
        self.bytes = 0;
        self.entries.drain(..).map(|entry| entry.work).collect()
    }

    fn insert(&mut self, entry: Entry) {
        self.bytes += entry.work.retained_bytes();
        let at = self.entries.partition_point(|held| held.seq < entry.seq);
        self.entries.insert(at, entry);
    }

    fn remove(&mut self, index: usize) -> Entry {
        let entry = self.entries.remove(index);
        self.bytes = self.bytes.saturating_sub(entry.work.retained_bytes());
        entry
    }
}

fn key_label(update: &FenceUpdate) -> &'static str {
    match update {
        FenceUpdate::Set { key } => match key {
            FenceKey::RunGeneration => "run_generation",
            FenceKey::Scene { .. } => "scene",
            FenceKey::SafetyProfile => "safety_profile",
            FenceKey::Host => "host",
            FenceKey::Membership { .. } => "membership",
        },
        FenceUpdate::Hold { hold } | FenceUpdate::Clear { hold } => match hold {
            HoldKey::Paused => "paused",
            HoldKey::SeatHeld { .. } => "seat_held",
        },
        FenceUpdate::Depart { .. } => "operation",
        FenceUpdate::Revoke { .. } => "membership",
    }
}

impl Owner {
    /// Applies a fence update at once, re-checks the parked items and reports the new state.
    pub(super) fn apply_fence(&mut self, update: FenceUpdate) -> Result<FenceReport, EngineError> {
        let value = self.fence.apply(update).map_err(|_| EngineError::Stalled)?;
        self.audit(EngineAudit::FenceUpdated {
            update: update.key(),
            key: key_label(&update),
            value,
        });
        self.recheck_parked();
        Ok(self.fence.report(self.parked.len()))
    }

    /// Re-checks every parked item in arrival order: a control served after an item could run
    /// can still end it or hold it again.
    fn recheck_parked(&mut self) {
        let mut index = 0;
        while index < self.parked.entries.len() {
            let verdict = self.fence.check(&self.parked.entries[index].claim);
            if matches!(
                verdict,
                FenceVerdict::Invalidated { .. } | FenceVerdict::Departed { .. }
            ) {
                let entry = self.parked.remove(index);
                self.supersede(entry.work, verdict);
            } else {
                index += 1;
            }
        }
    }

    fn supersede(&mut self, work: Box<dyn HeldWork>, verdict: FenceVerdict) {
        self.audit(EngineAudit::CommitSuperseded {
            operation: work.operation(),
            verdict: verdict.key(),
        });
        work.finish(WorkEnd::Superseded { verdict });
    }

    /// Takes work the caller offered: ends it, parks it, or runs it.
    pub(super) fn offer_work(&mut self, work: Box<dyn HeldWork>) {
        let claim = work.claim().clone();
        match self.fence.check(&claim) {
            verdict @ (FenceVerdict::Invalidated { .. } | FenceVerdict::Departed { .. }) => {
                self.supersede(work, verdict);
            }
            FenceVerdict::Held { keys } => self.park(work, claim, None, keys.len()),
            FenceVerdict::Pass | FenceVerdict::Restamp { .. } => self.run_work(work, claim, None),
        }
    }

    /// Parks `work` under `claim` (in its old place when it has one), or ends it `ParkFull`.
    fn park(&mut self, work: Box<dyn HeldWork>, claim: FenceClaim, seq: Option<u64>, keys: usize) {
        let bytes = work.retained_bytes();
        if !self.parked.has_room_for(bytes) {
            self.audit(EngineAudit::CommitParkFull {
                operation: work.operation(),
            });
            work.finish(WorkEnd::ParkFull);
            return;
        }
        self.audit(EngineAudit::CommitHeld {
            operation: work.operation(),
            keys,
        });
        let seq = seq.unwrap_or_else(|| {
            self.parked.next += 1;
            self.parked.next
        });
        self.parked.insert(Entry { seq, claim, work });
    }

    /// Runs the oldest ready item. Returns whether one ran.
    pub(super) fn run_ready_parked(&mut self) -> bool {
        if self.fault.is_some() {
            return false;
        }
        let ready = self.parked.entries.iter().position(|entry| {
            matches!(
                self.fence.check(&entry.claim),
                FenceVerdict::Pass | FenceVerdict::Restamp { .. }
            )
        });
        let Some(index) = ready else {
            return false;
        };
        let Entry { seq, claim, work } = self.parked.remove(index);
        // One item a turn: the read lane is looked at again before the next.
        self.run_work(work, claim, Some(seq));
        true
    }

    /// Rebuilds `work` from the published table, checks its claim, and commits it. `claim` is
    /// what it is checked against before the rebuild, `seq` its place if it was parked.
    fn run_work(&mut self, mut work: Box<dyn HeldWork>, mut claim: FenceClaim, seq: Option<u64>) {
        let mut restamps = 0;
        loop {
            // The claim the work stands on is checked before it is rebuilt against another.
            match self.fence.check(&claim) {
                verdict @ (FenceVerdict::Invalidated { .. } | FenceVerdict::Departed { .. }) => {
                    self.supersede(work, verdict);
                    return;
                }
                FenceVerdict::Held { keys } => {
                    self.park(work, claim, seq, keys.len());
                    return;
                }
                FenceVerdict::Pass | FenceVerdict::Restamp { .. } => {}
            }
            let rebuilt = match work.rebuild(&self.committed) {
                Ok(rebuilt) => rebuilt,
                Err(verdict) => {
                    self.supersede(work, verdict);
                    return;
                }
            };
            claim = rebuilt.claim;
            self.drain_fences_fully();
            match self.fence.check(&claim) {
                FenceVerdict::Pass => {}
                FenceVerdict::Restamp { .. } if restamps < MAXIMUM_RESTAMPS => {
                    restamps += 1;
                    continue;
                }
                FenceVerdict::Held { keys } => {
                    // Parked under the claim just checked, so the next check is against it.
                    self.park(work, claim, seq, keys.len());
                    return;
                }
                verdict => {
                    self.supersede(work, verdict);
                    return;
                }
            }
            let last_turn = self.queue.last_turn_seq();
            if rebuilt.table.durable_hash() == self.committed.durable_hash() {
                self.publish_unchanged(rebuilt.table, 0);
                work.finish(WorkEnd::Published);
                return;
            }
            match self.commit_world(rebuilt.table, &claim, 0, 0, last_turn) {
                WriteEnd::Committed { saved, table } => {
                    self.publish_committed(*table, &saved, 0);
                    self.issue_committed_requests();
                    work.finish(WorkEnd::Published);
                }
                WriteEnd::NotCommitted(cause) => work.finish(WorkEnd::NotCommitted { cause }),
                WriteEnd::Rejected(cause) => work.finish(WorkEnd::Rejected { cause }),
                // A control that came in at the handoff itself: a hold parks the work again, a
                // moved safety profile rebuilds it once more.
                WriteEnd::Fenced(FenceVerdict::Held { keys }) => {
                    self.park(work, claim, seq, keys.len());
                }
                WriteEnd::Fenced(FenceVerdict::Restamp { .. }) if restamps < MAXIMUM_RESTAMPS => {
                    restamps += 1;
                    continue;
                }
                WriteEnd::Fenced(verdict) => self.supersede(work, verdict),
                WriteEnd::Faulted => work.finish(WorkEnd::Fault),
            }
            return;
        }
    }
}
