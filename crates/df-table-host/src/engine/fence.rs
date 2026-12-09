//! Fences, holds and what a recipient may be shown (R-order, finding 8).
//!
//! A fence is a counter the owner raises when something a piece of work was built on has changed
//! (the run, a scene, the safety profile, the host, a seat's membership); a hold keeps a recipient
//! or the whole table from being shown output (the pause, one seat). Work claims the fence values
//! it was built on (`FenceClaim`); the owner checks the claim once, at handoff to the committer
//! (`FenceState::check`). An update applies at once, even while a write is out: the write stands,
//! and its output is filtered against the fence state at each delivery (`DeliveryFilter`).
//!
//! `HeldWork` is the port of work that can be parked behind a hold and rebuilt when it clears:
//! its first producer is S1; F1 tests use a fake. The owner owns each box until `finish`, which
//! answers the work's caller exactly once.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use df_table::identity::{OperationId, SceneId, SeatId};
use df_table::pipeline::PipelineTable;

use super::commit::{CheckpointError, StoreCause};
use super::limits::{MAXIMUM_CLAIM_HOLDS, MAXIMUM_CLAIM_KEYS};

/// The fence state holds `MAXIMUM_FENCE_ENTRIES` entries and the update would add another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FenceFull;

impl std::fmt::Display for FenceFull {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the fence state is full")
    }
}

impl std::error::Error for FenceFull {}

/// A counter work may have been built on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "key", rename_all = "snake_case", deny_unknown_fields)]
pub enum FenceKey {
    RunGeneration,
    Scene { scene: SceneId },
    SafetyProfile,
    Host,
    Membership { seat: SeatId },
}

/// Something that keeps output from a recipient while it is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "hold", rename_all = "snake_case", deny_unknown_fields)]
pub enum HoldKey {
    /// The whole table is paused: nothing is shown to anyone.
    Paused,
    SeatHeld {
        seat: SeatId,
    },
}

/// One step of a seat's operation, for `Depart`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepRef {
    pub seat: SeatId,
    pub operation: OperationId,
    pub index: u32,
}

/// A seat that left an operation: its later steps end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Departure {
    pub seat: SeatId,
    pub operation: OperationId,
    pub after_index: u32,
}

/// Why a claim could not be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimError {
    TooManyKeys,
    TooManyHolds,
}

impl std::fmt::Display for ClaimError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::TooManyKeys => "a claim holds at most MAXIMUM_CLAIM_KEYS keys",
            Self::TooManyHolds => "a claim holds at most MAXIMUM_CLAIM_HOLDS holds",
        })
    }
}

impl std::error::Error for ClaimError {}

/// What a piece of work was built on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FenceClaim {
    expect: Vec<(FenceKey, u64)>,
    holds: Vec<HoldKey>,
    step: Option<StepRef>,
}

impl FenceClaim {
    /// A claim of at most `MAXIMUM_CLAIM_KEYS` keys and `MAXIMUM_CLAIM_HOLDS` holds.
    pub fn new(
        expect: Vec<(FenceKey, u64)>,
        holds: Vec<HoldKey>,
        step: Option<StepRef>,
    ) -> Result<Self, ClaimError> {
        if expect.len() > MAXIMUM_CLAIM_KEYS {
            return Err(ClaimError::TooManyKeys);
        }
        if holds.len() > MAXIMUM_CLAIM_HOLDS {
            return Err(ClaimError::TooManyHolds);
        }
        Ok(Self {
            expect,
            holds,
            step,
        })
    }

    /// The counters the work was built on, with the values it read.
    pub fn expectations(&self) -> &[(FenceKey, u64)] {
        &self.expect
    }

    /// The holds that would keep the work from being committed.
    pub fn holds(&self) -> &[HoldKey] {
        &self.holds
    }

    /// The claim of work that depends on no fence: engine batches.
    pub fn none() -> Self {
        Self {
            expect: Vec::new(),
            holds: Vec::new(),
            step: None,
        }
    }
}

/// What the owner finds when it checks a claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum FenceVerdict {
    Pass,
    Invalidated {
        key: FenceKey,
        expected: u64,
        found: u64,
    },
    /// Every hold of the claim that is set.
    Held {
        keys: Vec<HoldKey>,
    },
    Departed {
        seat: SeatId,
        operation: OperationId,
    },
    /// `SafetyProfile` moved: rebuild the work against it at once.
    Restamp {
        expected: u64,
        found: u64,
    },
}

impl FenceVerdict {
    /// The closed key of the verdict, for the audit lines.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Invalidated { .. } => "invalidated",
            Self::Held { .. } => "held",
            Self::Departed { .. } => "departed",
            Self::Restamp { .. } => "restamp",
        }
    }
}

/// A change to the fence state; it is atomic on the owner and applies at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "update", rename_all = "snake_case", deny_unknown_fields)]
pub enum FenceUpdate {
    /// Raises the key's counter.
    Set {
        key: FenceKey,
    },
    Hold {
        hold: HoldKey,
    },
    Clear {
        hold: HoldKey,
    },
    Depart {
        departure: Departure,
    },
    /// Raises `Membership(seat)` and withholds the seat from now on.
    Revoke {
        seat: SeatId,
    },
}

impl FenceUpdate {
    /// The closed key of the update, for the `fence.update` line.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Set { .. } => "set",
            Self::Hold { .. } => "hold",
            Self::Clear { .. } => "clear",
            Self::Depart { .. } => "depart",
            Self::Revoke { .. } => "revoke",
        }
    }
}

/// The counters, holds, revocations and departures now in force.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FenceState {
    counters: BTreeMap<FenceKey, u64>,
    holds: BTreeSet<HoldKey>,
    revoked: BTreeSet<SeatId>,
    departed: BTreeMap<(SeatId, OperationId), u32>,
}

impl FenceState {
    pub fn counter(&self, key: FenceKey) -> u64 {
        self.counters.get(&key).copied().unwrap_or(0)
    }

    pub fn is_held(&self, hold: HoldKey) -> bool {
        self.holds.contains(&hold)
    }

    pub fn is_revoked(&self, seat: SeatId) -> bool {
        self.revoked.contains(&seat)
    }

    fn raise(&mut self, key: FenceKey) -> u64 {
        let counter = self.counters.entry(key).or_insert(0);
        *counter = counter.saturating_add(1);
        *counter
    }

    /// Applies `update`; returns the counter it raised, when it raised one. An update that would
    /// add an entry past `MAXIMUM_FENCE_ENTRIES` is refused and changes nothing.
    pub fn apply(&mut self, update: FenceUpdate) -> Result<Option<u64>, FenceFull> {
        if !self.has_room_for(update) {
            return Err(FenceFull);
        }
        Ok(self.apply_within_bounds(update))
    }

    fn apply_within_bounds(&mut self, update: FenceUpdate) -> Option<u64> {
        match update {
            FenceUpdate::Set { key } => Some(self.raise(key)),
            FenceUpdate::Hold { hold } => {
                self.holds.insert(hold);
                None
            }
            FenceUpdate::Clear { hold } => {
                self.holds.remove(&hold);
                None
            }
            FenceUpdate::Depart { departure } => {
                self.departed
                    .entry((departure.seat, departure.operation))
                    .and_modify(|after| *after = (*after).min(departure.after_index))
                    .or_insert(departure.after_index);
                None
            }
            FenceUpdate::Revoke { seat } => {
                self.revoked.insert(seat);
                Some(self.raise(FenceKey::Membership { seat }))
            }
        }
    }

    /// Checks `claim`. Precedence: `Invalidated`, `Departed`, `Held` (all the claim's holds that
    /// are set), `Restamp` (the safety profile moved), `Pass`.
    pub fn check(&self, claim: &FenceClaim) -> FenceVerdict {
        for (key, expected) in &claim.expect {
            let found = self.counter(*key);
            if found != *expected && *key != FenceKey::SafetyProfile {
                return FenceVerdict::Invalidated {
                    key: *key,
                    expected: *expected,
                    found,
                };
            }
        }
        if let Some(step) = claim.step
            && self
                .departed
                .get(&(step.seat, step.operation))
                .is_some_and(|after| step.index > *after)
        {
            return FenceVerdict::Departed {
                seat: step.seat,
                operation: step.operation,
            };
        }
        let held: Vec<HoldKey> = claim
            .holds
            .iter()
            .copied()
            .filter(|hold| self.holds.contains(hold))
            .collect();
        if !held.is_empty() {
            return FenceVerdict::Held { keys: held };
        }
        for (key, expected) in &claim.expect {
            let found = self.counter(*key);
            if *key == FenceKey::SafetyProfile && found != *expected {
                return FenceVerdict::Restamp {
                    expected: *expected,
                    found,
                };
            }
        }
        FenceVerdict::Pass
    }

    /// How many entries the state keeps: counters, holds, revocations and departures.
    pub fn entries(&self) -> usize {
        self.counters.len() + self.holds.len() + self.revoked.len() + self.departed.len()
    }

    /// Whether `update` can be applied within `MAXIMUM_FENCE_ENTRIES`: exactly the entries it
    /// would add are counted, and an update that adds none always can.
    pub fn has_room_for(&self, update: FenceUpdate) -> bool {
        let added = match update {
            FenceUpdate::Set { key } => usize::from(!self.counters.contains_key(&key)),
            FenceUpdate::Hold { hold } => usize::from(!self.holds.contains(&hold)),
            FenceUpdate::Clear { .. } => 0,
            FenceUpdate::Depart { departure } => usize::from(
                !self
                    .departed
                    .contains_key(&(departure.seat, departure.operation)),
            ),
            // A revocation adds a revoked seat and a membership counter, each if new.
            FenceUpdate::Revoke { seat } => {
                usize::from(!self.revoked.contains(&seat))
                    + usize::from(!self.counters.contains_key(&FenceKey::Membership { seat }))
            }
        };
        self.entries() + added <= crate::engine::limits::MAXIMUM_FENCE_ENTRIES
    }

    /// What `FENCE` reports after an update.
    pub fn report(&self, parked: usize) -> FenceReport {
        FenceReport {
            holds: self.holds.iter().copied().collect(),
            revoked: self.revoked.iter().map(|seat| seat.get()).collect(),
            counters: self
                .counters
                .iter()
                .map(|(key, value)| FenceCounter {
                    key: *key,
                    value: *value,
                })
                .collect(),
            parked,
        }
    }
}

/// One counter of `FenceReport`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FenceCounter {
    pub key: FenceKey,
    pub value: u64,
}

/// The fence state after an update, as `FENCE` answers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FenceReport {
    pub holds: Vec<HoldKey>,
    pub revoked: Vec<u64>,
    pub counters: Vec<FenceCounter>,
    /// How many work items are parked behind a hold.
    pub parked: usize,
}

/// Who an output is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recipient {
    /// The shared screen.
    Tv,
    Seat(SeatId),
}

/// Why output was withheld from a recipient.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WithholdReason {
    Paused,
    SeatHeld,
    Revoked,
}

impl WithholdReason {
    /// The closed key of the reason, for error lines.
    pub fn key(self) -> &'static str {
        match self {
            Self::Paused => "paused",
            Self::SeatHeld => "seat_held",
            Self::Revoked => "revoked",
        }
    }
}

/// Decides, whenever an output is built for one recipient, whether the recipient may be shown it
/// now. It runs against the fence state of that moment, so a hold or a revocation that arrived
/// while a write was out keeps the output back even though the write stands. Operator reads
/// (`dump`, `queue`, `health`, `describe`, `history`, `trace`) are not deliveries.
#[derive(Debug, Clone, Copy)]
pub struct DeliveryFilter;

impl DeliveryFilter {
    /// `Ok` when `recipient` may be shown output, else why not. `Paused` withholds all;
    /// `SeatHeld(s)` or a revoked `s` withholds `Seat(s)`.
    pub fn admits(recipient: Recipient, state: &FenceState) -> Result<(), WithholdReason> {
        if state.is_held(HoldKey::Paused) {
            return Err(WithholdReason::Paused);
        }
        if let Recipient::Seat(seat) = recipient {
            if state.is_revoked(seat) {
                return Err(WithholdReason::Revoked);
            }
            if state.is_held(HoldKey::SeatHeld { seat }) {
                return Err(WithholdReason::SeatHeld);
            }
        }
        Ok(())
    }
}

/// How work the owner owned ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkEnd {
    /// Its table is the published one (committed, or unchanged).
    Published,
    /// A fence invalidated it, or its seat departed.
    Superseded { verdict: FenceVerdict },
    /// The store did not commit it (transient); the work may be built again.
    NotCommitted { cause: StoreCause },
    /// The store will never take it.
    Rejected { cause: CheckpointError },
    /// The owner could not park it: the parking bounds are full. Final.
    ParkFull,
    /// The owner faulted; nothing more happens.
    Fault,
    /// The owner stopped in an orderly way before the work ran.
    Stopped,
}

/// What `HeldWork::rebuild` hands back: the table rebuilt on the published one, and the claim it
/// is now built on (which carries the safety profile it was restamped with).
pub struct Rebuilt {
    /// The table the work rebuilt on the published one.
    pub table: PipelineTable,
    /// The claim the rebuilt table stands on, restamped with the safety profile in force now.
    pub claim: FenceClaim,
}

/// Work that can wait behind a hold and be rebuilt when it clears.
pub trait HeldWork: Send {
    /// The operation the work belongs to, for the lines about it.
    fn operation(&self) -> OperationId;

    /// What the work was built on, checked when it is offered, when a fence update arrives while
    /// it is parked, and at handoff.
    fn claim(&self) -> &FenceClaim;

    /// The bytes the work keeps while parked, against `MAXIMUM_PARKED_BYTES`.
    fn retained_bytes(&self) -> usize;

    /// The work again, built from the published table. `Err` is a verdict that ends it.
    fn rebuild(&mut self, published: &PipelineTable) -> Result<Rebuilt, FenceVerdict>;

    /// Ends the work, answering its caller once.
    fn finish(self: Box<Self>, end: WorkEnd);
}
