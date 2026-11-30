//! Changes of the world document (F2): the host truth of the campaign, committed with the table.
//!
//! A route plans its change over a snapshot of the committed world and sends it as a
//! `WorldDelta`, with the fence claim of the seat it was made for when it was made for one. The
//! owner collects every change waiting in the mutation lane (within the policy's count and time
//! slice, as `serve_submits` collects inputs), refuses a change whose claim no longer passes
//! (`Withheld`: a hold, a revocation or a pause that landed first), applies the rest in arrival
//! order to a copy of the world (six reference counts: a write clones only the part it changes),
//! writes ONE checkpoint, and only then publishes the new document to the host's `WorldBook` and
//! answers each caller. The batch's claims are checked again at the handoff to the committer, the
//! one commit boundary. A change whose expectations no longer hold (another change in the batch or
//! an earlier commit replaced what its plan read) is answered `Conflict` without being applied; the
//! others are not affected. A write the store did not take answers every change of the batch
//! `NotCommitted` and the published world is as it was, so a reader sees a change whole or not at
//! all. A world whose segments already fill the checkpoint's share refuses before any work
//! (`TooLarge`). The first mutation that is not a world change ends the collection and is left in
//! `carried`.

use std::collections::BTreeSet;
use std::sync::Arc;

use df_table::identity::SeatId;

use crate::engine::audit::EngineAudit;
use crate::engine::fence::{
    DeliveryFilter, FenceClaim, FenceKey, FenceVerdict, HoldKey, Recipient,
};
use crate::engine::report::EngineError;
use crate::world::book::WorldCommitError;
use crate::world::document::MAXIMUM_WORLD_BYTES;

use super::save::WriteEnd;
use super::{Command, Owner, WorldChange, WorldReply};

impl Owner {
    /// The claim of a change made for `seat`: its membership counter now and the holds that would
    /// withhold it. A seat that is held, revoked or paused already is `Withheld`.
    pub(super) fn seat_claim(&self, seat: SeatId) -> Result<FenceClaim, EngineError> {
        DeliveryFilter::admits(Recipient::Seat(seat), &self.fence)
            .map_err(|reason| EngineError::Withheld { reason })?;
        let membership = FenceKey::Membership { seat };
        FenceClaim::new(
            vec![(membership, self.fence.counter(membership))],
            vec![HoldKey::Paused, HoldKey::SeatHeld { seat }],
            None,
        )
        .map_err(|_| EngineError::Stalled)
    }

    /// Collects `first` and every world change waiting behind it, commits them as one checkpoint
    /// and answers each.
    pub(super) fn serve_world(&mut self, first: (WorldChange, WorldReply)) {
        let started_ms = self.now_ms();
        let mut waiting = vec![first];
        while self.may_collect_more(started_ms, waiting.len()) {
            match self.next_world(started_ms, waiting.len()) {
                Some(next) => waiting.push(next),
                None => break,
            }
        }
        let refuse_all = |waiting: Vec<(WorldChange, WorldReply)>, error: WorldCommitError| {
            for (_, reply) in waiting {
                let _ = reply.send(Err(error));
            }
        };
        if self.backoff_remaining_ms(self.now_ms()).is_some() {
            return refuse_all(waiting, WorldCommitError::Busy);
        }
        // The size is checked before any work: a world that fills its share is not copied,
        // changed or encoded again.
        match self.world.encoded_size() {
            Ok(size) if size > MAXIMUM_WORLD_BYTES => {
                return refuse_all(waiting, WorldCommitError::TooLarge);
            }
            Ok(_) => {}
            Err(_) => return refuse_all(waiting, WorldCommitError::Rejected),
        }
        let mut staged = (*self.world).clone();
        let mut taken: Vec<(Option<FenceClaim>, WorldReply)> = Vec::with_capacity(waiting.len());
        let mut conflicts = 0;
        for (change, reply) in waiting {
            if let Some(claim) = &change.claim
                && self.fence.check(claim) != FenceVerdict::Pass
            {
                let _ = reply.send(Err(WorldCommitError::Withheld));
                continue;
            }
            match staged.apply(&change.delta) {
                Ok(()) => taken.push((change.claim, reply)),
                Err(refusal) => {
                    conflicts += 1;
                    let _ = reply.send(Err(WorldCommitError::from(refusal)));
                }
            }
        }
        self.audit(EngineAudit::WorldChanged {
            taken: taken.len(),
            conflicts,
        });
        if taken.is_empty() {
            return;
        }
        // Changes that leave the document as it is need no checkpoint.
        if staged == *self.world {
            for (_, reply) in taken {
                let _ = reply.send(Ok(()));
            }
            return;
        }
        let answer_all = |taken: Vec<(Option<FenceClaim>, WorldReply)>, answer| {
            for (_, reply) in taken {
                let _ = reply.send(answer);
            }
        };
        match staged.encoded_size() {
            Ok(size) if size > MAXIMUM_WORLD_BYTES => {
                return answer_all(taken, Err(WorldCommitError::TooLarge));
            }
            Ok(_) => {}
            Err(_) => return answer_all(taken, Err(WorldCommitError::Rejected)),
        }
        let claim = merged(taken.iter().filter_map(|(claim, _)| claim.as_ref()));
        let staged = Arc::new(staged);
        let working = self.committed.checkpoint();
        let last_turn = self.queue.last_turn_seq();
        let end = self.commit_staged(working, Arc::clone(&staged), &claim, (0, 0), last_turn);
        match end {
            WriteEnd::Committed { saved, table } => {
                self.publish_committed(*table, &saved, 0);
                self.world = Arc::clone(&staged);
                self.book.publish(staged);
                answer_all(taken, Ok(()));
            }
            WriteEnd::NotCommitted(_) => answer_all(taken, Err(WorldCommitError::NotCommitted)),
            WriteEnd::Rejected(_) => answer_all(taken, Err(WorldCommitError::Rejected)),
            // A hold or a revocation landed between the check and the handoff: the change of a
            // seat that is withheld now was not made; the others may be sent again.
            WriteEnd::Fenced(_) => {
                for (claim, reply) in taken {
                    let withheld = claim
                        .as_ref()
                        .is_some_and(|claim| self.fence.check(claim) != FenceVerdict::Pass);
                    let _ = reply.send(Err(if withheld {
                        WorldCommitError::Withheld
                    } else {
                        WorldCommitError::Busy
                    }));
                }
            }
            // The owner faulted while the write was out (or after the commit point): the head may
            // hold the change, so it is unconfirmed, never a safe refusal.
            WriteEnd::Faulted => answer_all(taken, Err(WorldCommitError::Unconfirmed)),
        }
    }

    /// The next world change waiting behind the batch, or `None` when the lane is empty or closed,
    /// another mutation comes first (it is left in `carried`), the owner faulted, or the batch is
    /// full.
    fn next_world(
        &mut self,
        started_ms: u64,
        collected: usize,
    ) -> Option<(WorldChange, WorldReply)> {
        if !self.may_collect_more(started_ms, collected) {
            return None;
        }
        self.serve_fences();
        self.serve_reads();
        if self.fault.is_some() {
            return None;
        }
        match *self.lanes.mutation.try_recv().ok()? {
            Command::World(change, reply) => Some((change, reply)),
            other => {
                self.carried = Some(other);
                None
            }
        }
    }
}

/// One claim that holds everything `claims` claim, each key and hold once. A batch that claims
/// more than a claim may hold claims nothing at the handoff: each change was checked on its own
/// when the batch was collected.
fn merged<'a>(claims: impl Iterator<Item = &'a FenceClaim>) -> FenceClaim {
    let mut expect = BTreeSet::new();
    let mut holds = BTreeSet::new();
    for claim in claims {
        expect.extend(claim.expectations().iter().copied());
        holds.extend(claim.holds().iter().copied());
    }
    FenceClaim::new(
        expect.into_iter().collect(),
        holds.into_iter().collect(),
        None,
    )
    .unwrap_or_else(|_| FenceClaim::none())
}
