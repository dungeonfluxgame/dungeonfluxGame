//! Serving the queue in batches with group commit (S1 decision), over the real pipeline.
//!
//! A batch serves inputs in the queue's total order until the queue is empty, the policy's time
//! slice or count is reached, and runs each through `Pipeline::run` against a checkpoint of the
//! committed table. The pipeline stages everything a turn changes in that copy and holds the
//! events and views in the turn's result. Then one checkpoint is written (`save`). Only after the
//! write succeeds do the copy become the committed table, the staged events reach the log, each
//! input finish in the queue, each narration get asked for, each committed resource request go to
//! the broker, and each report carry the commit's id and the sender's view. A write the store did
//! not take (`NotCommitted`, or `Rejected` for good) fails the whole batch: the copy, the staged
//! events and the views are dropped, every input ends `declined` with code `table_busy` and its
//! operation id is released so the same id may be sent again (H.4), and a `COMMIT failed` or
//! `COMMIT rejected` line names the cause. A write whose outcome is unknown faults the owner
//! instead and publishes nothing (`wait`). A batch whose table is unchanged writes nothing.

use df_table::envelope::{EngineInput, InputOrigin, PlayerInput, ProposalOrigin};
use df_table::event::{FailureCause, TableEvent};
use df_table::identity::TableScope;
use df_table::outcome::{DeclineCode, OutcomeKind};
use df_table::owner_queue::{ServeError, ServedInput};
use df_table::pipeline::{PipelineTable, TurnResult};
use df_table::private_data::LengthClass;

use super::Owner;
use super::save::WriteEnd;
use crate::engine::audit::EngineAudit;
use crate::engine::commit::CheckpointError;
use crate::engine::fence::FenceClaim;
use crate::engine::labels::sender_label;
use crate::engine::limits::MAXIMUM_RECENT_TURNS;
use crate::engine::projection_adapter::sender_view;
use crate::engine::report::{CommitDisposition, EngineError, ServedReply, TurnReport};
use crate::engine::request::QueueControl;
use crate::engine::turn::{machine_state, run_turn};

/// What a turn that could not be saved reads as to the seat (H.4).
const NOT_SAVED_READOUT: &str = "Could not save that. Try again.";
/// What a turn the store will never take reads as: trying again does not help.
const NOT_SAVABLE_READOUT: &str = "That cannot be saved.";

pub(super) struct PendingTurn {
    pub(super) served: ServedInput,
    pub(super) result: TurnResult,
    machine_before: (String, String),
    machine_after: (String, String),
    /// What the sending seat is shown after this input, held until the batch is saved.
    pub(super) view: Option<serde_json::Value>,
    /// How long the input's step took on the owner's clock.
    step_ms: u64,
}

/// Why a batch stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BatchEnd {
    /// Nothing was waiting that could be served.
    Empty,
    Committed,
    /// The commit failed and the owner is backing off, or the store refused it for good.
    Failed,
    /// The owner faulted: nothing was published and the host is ending.
    Faulted,
    /// The owner is backing off from an earlier failure and started no batch.
    BackingOff,
}

impl Owner {
    /// Serves batches until nothing is waiting or a commit fails, with the reads that arrived
    /// served between any two of them.
    pub(super) fn drain(&mut self) -> Vec<TurnReport> {
        let mut all = Vec::new();
        loop {
            let (turns, end) = self.run_batch(usize::MAX);
            all.extend(turns);
            if end != BatchEnd::Committed {
                break;
            }
            self.serve_reads();
        }
        all
    }

    pub(super) fn control_queue(
        &mut self,
        control: QueueControl,
    ) -> Result<ServedReply, EngineError> {
        let (verb, turns) = match control {
            QueueControl::Hold => {
                self.held = true;
                ("hold", Vec::new())
            }
            QueueControl::Release => {
                self.held = false;
                ("release", self.drain())
            }
            QueueControl::Step { count } => {
                if count == 0 {
                    return Err(EngineError::ZeroStep);
                }
                ("step", self.run_batch(count).0)
            }
        };
        if self.fault.is_some() {
            return Err(self.fault_error());
        }
        self.audit(EngineAudit::Queue {
            verb,
            served: turns.len(),
        });
        Ok(ServedReply { turns })
    }

    /// Serves one batch of at most `limit` inputs and commits it.
    pub(super) fn run_batch(&mut self, limit: usize) -> (Vec<TurnReport>, BatchEnd) {
        let started_ms = self.now_ms();
        if self.backoff_remaining_ms(started_ms).is_some() {
            return (Vec::new(), BatchEnd::BackingOff);
        }
        let limit = limit.min(self.config.policy.maximum_inputs());
        let mut working = self.committed.checkpoint();
        let mut pending: Vec<PendingTurn> = Vec::new();
        let mut hand_off_asked = false;
        while pending.len() < limit {
            if let Some(slice_ms) = self.config.policy.time_slice_ms()
                && !pending.is_empty()
                && self.now_ms().saturating_sub(started_ms) >= slice_ms
            {
                break;
            }
            let served = match self.queue.serve_next(self.now_ms()) {
                Ok(Some(served)) => served,
                Ok(None) => break,
                Err(ServeError::TurnSequenceExhausted) => {
                    self.audit(EngineAudit::Stalled {
                        cause: "turn_sequence_exhausted",
                    });
                    break;
                }
            };
            let step_started_ms = self.now_ms();
            let ran = {
                let ctx = self.turn_context();
                let before = machine_state(&ctx, &working);
                run_turn(&ctx, &mut working, &served).map(|result| {
                    let after = machine_state(&ctx, &working);
                    (result, before, after)
                })
            };
            let Ok((result, machine_before, machine_after)) = ran else {
                self.stop_unbuildable(&served);
                break;
            };
            let step_ms = self.now_ms().saturating_sub(step_started_ms);
            if is_hand_off(&served) && result.record.outcome == OutcomeKind::Applied {
                hand_off_asked = false;
            }
            if result.hand_off_wanted
                && !hand_off_asked
                && let Some(machine) = working.running_machine()
            {
                hand_off_asked = self.queue_hand_off(&machine);
            }
            let view = served
                .envelope
                .seat()
                .and_then(|seat| sender_view(&result.projections, seat))
                .and_then(|view| self.view_or_event(view));
            pending.push(PendingTurn {
                served,
                result,
                machine_before,
                machine_after,
                view,
                step_ms,
            });
        }
        if pending.is_empty() {
            return (Vec::new(), BatchEnd::Empty);
        }
        self.finish_batch(working, pending)
    }

    /// A view that could not be written is recorded once, as the input's own failure, and the
    /// report goes without it.
    fn view_or_event(
        &self,
        view: Result<serde_json::Value, crate::engine::projection_adapter::ViewError>,
    ) -> Option<serde_json::Value> {
        match view {
            Ok(view) => Some(view),
            Err(_) => {
                self.audit(EngineAudit::Stalled {
                    cause: "view_unwritable",
                });
                None
            }
        }
    }

    /// The pipeline could not be built, which `Owner::new` proves it can: the input is released
    /// so its id may be sent again, and the owner says it stopped serving.
    fn stop_unbuildable(&mut self, served: &ServedInput) {
        self.audit(EngineAudit::Stalled {
            cause: "pipeline_unbuildable",
        });
        let now_ms = self.now_ms();
        // The input was served a moment ago and nothing else runs, so releasing it cannot fail.
        let _ = self.queue.release(
            served.envelope.sender(),
            served.envelope.operation_id(),
            FailureCause::Unavailable,
            now_ms,
        );
    }

    fn finish_batch(
        &mut self,
        working: PipelineTable,
        pending: Vec<PendingTurn>,
    ) -> (Vec<TurnReport>, BatchEnd) {
        let inputs = pending.len();
        // What the views show is not worth a checkpoint by itself: a batch that only declined
        // changes the notices and readouts and nothing a restart must keep, so it writes none and
        // the views are saved with the next checkpoint.
        if working.durable_hash() == self.committed.durable_hash() {
            self.publish_unchanged(working, inputs);
            let reports = self.release(pending, &CommitDisposition::NothingToCommit);
            return (reports, BatchEnd::Committed);
        }
        let staged: usize = pending
            .iter()
            .map(|turn| turn.result.committed_events.len())
            .sum();
        let last_turn = pending
            .last()
            .map_or(self.queue.last_turn_seq(), |turn| turn.served.turn_seq);
        match self.commit_world(working, &FenceClaim::none(), inputs, staged, last_turn) {
            WriteEnd::Committed { saved, table } => {
                self.publish_committed(*table, &saved, inputs);
                let disposition = CommitDisposition::Committed {
                    id: saved.commit.get(),
                };
                let reports = self.release(pending, &disposition);
                self.issue_committed_requests();
                (reports, BatchEnd::Committed)
            }
            WriteEnd::NotCommitted(cause) => (
                self.fail_batch(pending, CommitDisposition::Failed { cause }),
                BatchEnd::Failed,
            ),
            WriteEnd::Rejected(cause) => (
                self.fail_batch(pending, CommitDisposition::Rejected { cause }),
                BatchEnd::Failed,
            ),
            // An engine batch claims no fence, so a fenced verdict cannot come back for it.
            WriteEnd::Fenced(_) => (
                self.fail_batch(
                    pending,
                    CommitDisposition::Rejected {
                        cause: CheckpointError::CommitMismatch,
                    },
                ),
                BatchEnd::Failed,
            ),
            WriteEnd::Faulted => (Vec::new(), BatchEnd::Faulted),
        }
    }

    /// Fails a whole batch whose commit did not happen (`commit_world` has counted it, audited it
    /// and started the backoff): its staged events, views and table are dropped, each input ends
    /// refused, and its operation id is released so the same id sent again is a new operation
    /// (H.4), except after a final refusal (`Rejected`), which keeps the id remembered as declined.
    fn fail_batch(
        &mut self,
        pending: Vec<PendingTurn>,
        disposition: CommitDisposition,
    ) -> Vec<TurnReport> {
        let now_ms = self.now_ms();
        // The dice the refused inputs drew are provisional until a commit: they go back to the
        // source, newest input first, so the same ids sent again meet the same values (H.3).
        for turn in pending.iter().rev() {
            turn.result.return_draws(&*self.adapters.dice);
        }
        let mut reports = Vec::with_capacity(pending.len());
        for turn in pending {
            let (sender, operation) = (
                turn.served.envelope.sender(),
                turn.served.envelope.operation_id(),
            );
            // The owner served this input a moment ago and nothing else runs in between, so the
            // queue still knows it and neither call can be refused. A refusal the store will
            // never take back is final: the id stays remembered as declined, so it is not run
            // again. A transient one frees the id for a retry.
            if matches!(disposition, CommitDisposition::Rejected { .. }) {
                let _ = self.queue.finish(sender, operation, OutcomeKind::Declined);
            } else {
                let _ = self
                    .queue
                    .release(sender, operation, FailureCause::Unavailable, now_ms);
            }
            self.sink.record(&TableEvent::InputDeclined {
                scope: TableScope::of_table(self.config.table),
                correlation: turn.served.correlation(),
                code: DeclineCode::TableBusy,
            });
            self.audit_served(&turn, OutcomeKind::Declined);
            let mut report = turn_report(turn, &disposition, self.revision(), None);
            report.outcome = OutcomeKind::Declined;
            report.decline = Some(DeclineCode::TableBusy);
            report.readout = match disposition {
                CommitDisposition::Rejected { .. } => NOT_SAVABLE_READOUT,
                _ => NOT_SAVED_READOUT,
            }
            .to_owned();
            report.machine_after = report.machine_before.clone();
            report.state_after = report.state_before.clone();
            report.effects = 0;
            report.pending = None;
            report.view = None;
            reports.push(report);
        }
        self.remember_turns(&reports);
        reports
    }

    /// The `ENGINE served` line of a turn whose batch was saved or failed: how long it waited in
    /// its lane, how long its step took and how it ended.
    pub(super) fn audit_served(&self, turn: &PendingTurn, outcome: OutcomeKind) {
        self.audit(EngineAudit::Served {
            operation: turn.served.envelope.operation_id(),
            waited_ms: turn.served.waited_ms,
            step_ms: turn.step_ms,
            outcome,
        });
    }

    pub(super) fn end_in_queue(&mut self, served: &ServedInput, outcome: OutcomeKind) {
        let sender = served.envelope.sender();
        // The owner served this input a moment ago and nothing else runs in between, so the queue
        // still knows it and ending it cannot be refused.
        let _ = self
            .queue
            .finish(sender, served.envelope.operation_id(), outcome);
    }

    /// Keeps the report for `queue show`, without its view: the list is bounded by count, not by
    /// size, and a view is only what the answer to the sender carries.
    pub(super) fn remember_turns(&mut self, reports: &[TurnReport]) {
        let skip = reports.len().saturating_sub(MAXIMUM_RECENT_TURNS);
        self.recent_turns
            .extend(reports.iter().skip(skip).map(|report| TurnReport {
                view: None,
                ..report.clone()
            }));
        while self.recent_turns.len() > MAXIMUM_RECENT_TURNS {
            self.recent_turns.pop_front();
        }
    }
}

/// Whether the input is the engine proposal a machine's hand-off is made by.
fn is_hand_off(served: &ServedInput) -> bool {
    matches!(
        served.envelope.origin(),
        InputOrigin::Engine(EngineInput::Proposal {
            origin: ProposalOrigin::Machine,
            ..
        })
    )
}

/// The action a seat's input named: the one it tapped, or the one a line was read as when the
/// pipeline asked for its narration.
fn action_of(served: &ServedInput, result: &TurnResult) -> Option<String> {
    match served.envelope.origin() {
        InputOrigin::Player {
            input: PlayerInput::Tap { action },
            ..
        } => Some(action.as_str().to_owned()),
        _ => result
            .narration_job
            .as_ref()
            .map(|job| job.committed.action.as_str().to_owned()),
    }
}

pub(super) fn turn_report(
    turn: PendingTurn,
    disposition: &CommitDisposition,
    revision: u64,
    narration: Option<LengthClass>,
) -> TurnReport {
    let PendingTurn {
        served,
        result,
        machine_before: (machine_before, state_before),
        machine_after: (machine_after, state_after),
        view,
        ..
    } = turn;
    let action = action_of(&served, &result);
    TurnReport {
        turn_seq: served.turn_seq.get(),
        operation: served.envelope.operation_id().to_string(),
        sender: sender_label(served.envelope.sender()),
        kind: served.envelope.kind().key().to_owned(),
        lane: served.lane,
        waited_ms: served.waited_ms,
        outcome: result.record.outcome,
        decline: result.record.declined,
        readout: result.readout.as_str().to_owned(),
        action,
        replayed: result.record.replayed,
        pending: result.pending.map(|pending| pending.get()),
        machine_before,
        state_before,
        machine_after,
        state_after,
        effects: result.record.effects.len(),
        commit: disposition.clone(),
        revision: Some(revision),
        narration,
        view,
    }
}
