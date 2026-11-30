//! Writing one checkpoint: the single place the owner commits.
//!
//! Both a served batch and a forced change, and parked work, commit through `commit_world`, so
//! the rules of S1 and F1 live once. The attempt gets an id that is never used again (a write that
//! is given up may still land, so the next attempt must not share its id); the table's revision is
//! stamped with that id (the pipeline never stamps it from an input); the checkpoint document holds
//! the table's dump and everything the pipeline holds, including the results of the operations
//! committed so far, which answer a duplicate after a restart (H.2). The owner builds the document
//! (`build_ms`) and hands it to the committer with the head it expects and a poison flag; the
//! committer serializes, validates and writes it, and the owner serves reads and fence updates
//! until the answer comes (`wait`). The fence claim is checked once, here, at handoff.
//!
//! Only a `Committed` answer makes the table publishable and moves the revision; the caller
//! publishes it (`publish`). Every other answer is typed: a transient refusal counts and starts the
//! backoff, a permanent one is final for that state, and an answer that leaves the outcome unknown
//! faults the owner (`wait`), which the caller sees as `Faulted` and unwinds from.

use std::sync::Arc;

use df_table::identity::{Correlation, RecoveryEpoch, SessionRevision, TurnSeq};
use df_table::pipeline::PipelineTable;

use crate::engine::audit::{EngineAudit, FaultDetail};
use crate::engine::commit::{CheckpointError, CommitId, CommitOutcome, Parent, StoreCause};
use crate::engine::committer::{Answer, CommitJob};
use crate::engine::fence::{FenceClaim, FenceVerdict};
use crate::engine::report::{CheckpointDocument, FaultClass};
use crate::world::document::WorldDocument;

use super::Owner;
use super::wait::Awaited;

/// What a successful commit reports.
#[derive(Debug, Clone, Copy)]
pub(super) struct Saved {
    pub(super) commit: CommitId,
    pub(super) generation: u64,
    pub(super) bytes: usize,
    /// Handoff to answer, on the storage clock.
    pub(super) ms: u64,
    /// Building the document on the owner thread.
    pub(super) build_ms: u64,
}

/// What was handed to the committer and how long it took, for the lines that follow its answer.
#[derive(Debug, Clone, Copy)]
struct Handed {
    attempt: CommitId,
    inputs: usize,
    discarded_events: usize,
    build_ms: u64,
    ms: u64,
}

/// How a write ended.
pub(super) enum WriteEnd {
    /// The new head is durable; the table is ready to publish.
    Committed {
        saved: Saved,
        table: Box<PipelineTable>,
    },
    /// The store did not take it and the head was never renamed.
    NotCommitted(StoreCause),
    /// The store will never take it.
    Rejected(CheckpointError),
    /// The claim failed at handoff; nothing was written.
    Fenced(FenceVerdict),
    /// The owner faulted (`Owner::fault` says how); nothing is published.
    Faulted,
}

impl Owner {
    /// Writes `working` as the next attempt, after the input served as turn `last_turn`, with the
    /// world document the owner holds. `discarded_events` is how many staged events a failure
    /// throws away.
    pub(super) fn commit_world(
        &mut self,
        working: PipelineTable,
        claim: &FenceClaim,
        inputs: usize,
        discarded_events: usize,
        last_turn: TurnSeq,
    ) -> WriteEnd {
        let world = Arc::clone(&self.world);
        self.commit_staged(working, world, claim, (inputs, discarded_events), last_turn)
    }

    /// `commit_world` with a world document that is not the published one yet: the owner
    /// publishes it when this answers `Committed`. `counts` is the inputs the batch held and the
    /// staged events a failure throws away.
    pub(super) fn commit_staged(
        &mut self,
        mut working: PipelineTable,
        world: Arc<WorldDocument>,
        claim: &FenceClaim,
        counts: (usize, usize),
        last_turn: TurnSeq,
    ) -> WriteEnd {
        let (inputs, discarded_events) = counts;
        // Every control queued before this handoff is applied before it is checked.
        self.drain_fences_fully();
        let verdict = self.fence.check(claim);
        if verdict != FenceVerdict::Pass {
            return WriteEnd::Fenced(verdict);
        }
        let Some(attempt) = self.last_attempt.checked_next() else {
            return WriteEnd::Rejected(CheckpointError::CounterExhausted);
        };
        self.last_attempt = attempt;
        let operation = self.mint_engine_operation();
        let correlation = Correlation {
            operation_id: operation,
            turn_seq: last_turn,
            revision: SessionRevision::new(RecoveryEpoch::FIRST, attempt.get()),
        };
        let built_at = self.storage_clock.now_ms();
        let Some(document) = self.document_of(&mut working, attempt, correlation) else {
            self.audit(EngineAudit::CommitRejected {
                inputs,
                cause: CheckpointError::EngineUndecodable,
            });
            return WriteEnd::Rejected(CheckpointError::EngineUndecodable);
        };
        // Controls queued while the document was built apply before the last look at the claim:
        // nothing is handed over that a hold or a restamp has already ruled out.
        self.drain_fences_fully();
        let verdict = self.fence.check(claim);
        if verdict != FenceVerdict::Pass {
            return WriteEnd::Fenced(verdict);
        }
        let handed_at = self.storage_clock.now_ms();
        let build_ms = handed_at.saturating_sub(built_at);
        let job = CommitJob {
            commit: attempt,
            inputs,
            document: Box::new(document),
            world,
            expected: self.parent,
            remaining: std::time::Duration::from_millis(self.config.commit_fault_ms),
        };
        let ticket = match self.committer.hand(job, &self.wake) {
            Ok(ticket) => ticket,
            Err(_) => {
                // What the thread said before it went is audited first; the fault is raised from
                // it, or here when it said nothing.
                self.drain_store_events();
                if self.fault.is_none() {
                    let (class, cause) = self.lost_class(false, "hand_failed");
                    self.raise_fault(class, cause, attempt, None);
                }
                return WriteEnd::Faulted;
            }
        };
        match self.await_write(ticket, attempt, handed_at) {
            Awaited::Answer(Answer::Commit { outcome, bytes }) => {
                let handed = Handed {
                    attempt,
                    inputs,
                    discarded_events,
                    build_ms,
                    ms: self.storage_clock.now_ms().saturating_sub(handed_at),
                };
                self.settle(working, outcome, bytes, &handed)
            }
            Awaited::Answer(Answer::Pin(_)) => {
                self.raise_fault(FaultClass::LostAnswer, "wrong_answer", attempt, None);
                WriteEnd::Faulted
            }
            Awaited::Lost { panicked } => {
                self.drain_store_events();
                if self.fault.is_none() {
                    let (class, cause) = self.lost_class(panicked, "answer_dropped");
                    self.raise_fault(class, cause, attempt, None);
                }
                WriteEnd::Faulted
            }
            Awaited::Deadline(ticket) => {
                self.raise_fault(
                    FaultClass::Deadline,
                    "fault_deadline",
                    attempt,
                    Some(ticket),
                );
                WriteEnd::Faulted
            }
        }
    }

    /// Maps the store's answer to what the owner does next.
    fn settle(
        &mut self,
        working: PipelineTable,
        outcome: CommitOutcome,
        bytes: usize,
        handed: &Handed,
    ) -> WriteEnd {
        let Handed {
            attempt,
            inputs,
            discarded_events,
            build_ms,
            ms,
        } = *handed;
        match outcome {
            CommitOutcome::Committed {
                generation,
                manifest,
            } => {
                self.parent = Parent::At {
                    generation,
                    manifest,
                };
                self.commit_id = attempt;
                WriteEnd::Committed {
                    saved: Saved {
                        commit: attempt,
                        generation,
                        bytes,
                        ms,
                        build_ms,
                    },
                    table: Box::new(working),
                }
            }
            CommitOutcome::NotCommitted { cause } => {
                self.stats.failures += 1;
                let now_ms = self.now_ms();
                self.backoff_until_ms = Some(now_ms.saturating_add(self.config.commit_backoff_ms));
                self.audit(EngineAudit::CommitFailed {
                    inputs,
                    cause,
                    discarded_events,
                });
                WriteEnd::NotCommitted(cause)
            }
            CommitOutcome::Rejected { cause } => {
                self.stats.failures += 1;
                self.audit(EngineAudit::CommitRejected { inputs, cause });
                WriteEnd::Rejected(cause)
            }
            CommitOutcome::AuthorityLost { .. } => {
                self.raise_fault(FaultClass::AuthorityLost, "authority_lost", attempt, None);
                WriteEnd::Faulted
            }
            CommitOutcome::Corrupt { cause } => {
                let detail = FaultDetail {
                    step: None,
                    store_cause: Some(cause.key()),
                };
                self.raise_fault_with(FaultClass::Corrupt, "corrupt", detail, attempt, None);
                WriteEnd::Faulted
            }
            CommitOutcome::Indeterminate { step, cause } => {
                let detail = FaultDetail {
                    step: Some(step.key()),
                    store_cause: Some(cause.key()),
                };
                self.raise_fault_with(FaultClass::Storage, "indeterminate", detail, attempt, None);
                WriteEnd::Faulted
            }
        }
    }

    /// The checkpoint document of `working` as attempt `attempt`, or `None` when the pipeline or
    /// the dump refuses to build one.
    fn document_of(
        &self,
        working: &mut PipelineTable,
        attempt: CommitId,
        correlation: Correlation,
    ) -> Option<CheckpointDocument> {
        working.stamp_commit_revision(correlation).ok()?;
        Some(CheckpointDocument {
            dump: self.dump_of(working, attempt.get(), attempt).ok()?,
            record: working.to_record(self.now_ms()),
        })
    }
}
