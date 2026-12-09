//! While a write is out (`Writing`), and after the owner has faulted (`Terminal`).
//!
//! `await_write` is the owner's loop for as long as the committer holds a write. Each iteration:
//! (1) the answer, if it came, wins over a deadline passed meanwhile; (2) a write out past
//! `commit_fault_ms` (or past the wait `stop` allowed) is a fault, and past `commit_alarm_ms`,
//! once,
//! `commit.alarm`; (3) every waiting fence update, so a hold applies at once (the pass is bounded
//! by the control lane's capacity); (4) one read; (5) past the alarm, one mutation, the carried
//! one first, answered `StoreUnavailable` without being admitted. Nothing else runs: no reap, so
//! the batch stays in progress, and a read waits only for the reads ahead of it.
//!
//! After the answer the loop drains the control lane once more, so a fence update queued before
//! the owner saw the answer is applied before anything is published or delivered.
//!
//! A fault (`raise_fault`) sets the poison flag of the write that was out, finishes every parked
//! item `Fault`, and records `commit.fault`; the callers that were waiting are answered
//! `StoreFault` as they unwind, and then the loop publishes `Ended` and enters `terminal`, which
//! answers every later command `StoreFault` and records a late answer as `commit.late_answer`.
//! Nothing is published, released or retried after a fault.

use std::sync::mpsc::TryRecvError;

use super::Owner;
use crate::engine::audit::{EngineAudit, FaultDetail};
use crate::engine::commit::{CommitId, CommitOutcome, PinOutcome};
use crate::engine::committer::{Answer, Polled, SweepEnd, Ticket};
use crate::engine::fence::WorkEnd;
use crate::engine::handle::Ended;
use crate::engine::limits::WRITING_TICK;
use crate::engine::report::{EngineError, FaultClass};

/// Whether an answer ends the owner: the write's outcome is unknown, another owner holds the
/// table, or the head is corrupt.
fn ends_owner(answer: &Answer) -> bool {
    matches!(
        answer,
        Answer::Commit {
            outcome: CommitOutcome::AuthorityLost { .. }
                | CommitOutcome::Corrupt { .. }
                | CommitOutcome::Indeterminate { .. },
            ..
        } | Answer::Pin(PinOutcome::AuthorityLost | PinOutcome::Indeterminate { .. })
    )
}

/// How the wait for a write ended.
pub(super) enum Awaited {
    Answer(Answer),
    /// The committer ended without answering.
    Lost {
        panicked: bool,
    },
    /// The fault deadline passed; the ticket is kept to hear a late answer.
    Deadline(Ticket),
}

impl Owner {
    /// Serves reads and fence updates until the committer answers `ticket`, which was handed at
    /// `handed_ms` on the storage clock.
    pub(super) fn await_write(
        &mut self,
        ticket: Ticket,
        attempt: CommitId,
        handed_ms: u64,
    ) -> Awaited {
        let mut alarmed = false;
        loop {
            match self.committer.poll(&ticket) {
                Polled::Ready(answer) => {
                    // Every control queued before the owner saw the answer applies before any
                    // output of it: the lane is drained, not offered one bounded pass. An answer
                    // that already ends the owner is final: no control is acknowledged after it.
                    if !ends_owner(&answer) {
                        self.drain_fences_fully();
                    }
                    return Awaited::Answer(answer);
                }
                Polled::Lost { panicked } => return Awaited::Lost { panicked },
                Polled::Pending => {}
            }
            let waited_ms = self.storage_clock.now_ms().saturating_sub(handed_ms);
            if waited_ms >= self.config.commit_fault_ms || self.stop.expired() {
                return Awaited::Deadline(ticket);
            }
            if waited_ms >= self.config.commit_alarm_ms && !alarmed {
                alarmed = true;
                self.audit(EngineAudit::CommitAlarm {
                    attempt: attempt.get(),
                    waited_ms,
                });
            }
            self.serve_fences();
            self.serve_one_read();
            if alarmed {
                self.refuse_one_mutation();
            }
            // A token (a command, or the answer) or the tick; both lead back to the poll.
            let _ = self.lanes.wake.recv_timeout(WRITING_TICK);
        }
    }

    /// What a job that was never answered says about the store: a panic, a sweep that found
    /// another owner or left the pins in doubt (the thread ended behind the job's back), or
    /// just an answer that went missing.
    pub(super) fn lost_class(
        &self,
        panicked: bool,
        otherwise: &'static str,
    ) -> (FaultClass, &'static str) {
        if panicked {
            return (FaultClass::Panic, "committer_panic");
        }
        match self.committer.sweep_end() {
            Some(SweepEnd::AuthorityLost) => (FaultClass::AuthorityLost, "sweep_authority_lost"),
            Some(SweepEnd::Indeterminate) => (FaultClass::Storage, "sweep_indeterminate"),
            Some(SweepEnd::Panicked) => (FaultClass::Panic, "committer_panic"),
            None => (FaultClass::LostAnswer, otherwise),
        }
    }

    /// The error a caller is answered with once the owner has faulted.
    pub(super) fn fault_error(&self) -> EngineError {
        EngineError::StoreFault {
            class: self.fault.unwrap_or(FaultClass::Storage),
        }
    }

    /// Answers one waiting mutation `StoreUnavailable`, the carried one first. It was not
    /// admitted, so the same operation id may be sent again.
    fn refuse_one_mutation(&mut self) {
        let command = match self.carried.take() {
            Some(command) => Some(command),
            None => self.lanes.mutation.try_recv().ok().map(|command| *command),
        };
        if let Some(command) = command {
            command.reject(EngineError::StoreUnavailable);
        }
    }

    /// Faults the owner: the outcome of the write is unknown, or another owner holds the table.
    /// `ticket` is the write still out, when there is one: it is poisoned, so a write that has not
    /// passed its commit point never will, and kept to hear a late answer.
    pub(super) fn raise_fault(
        &mut self,
        class: FaultClass,
        cause: &'static str,
        attempt: CommitId,
        ticket: Option<Ticket>,
    ) {
        self.raise_fault_with(class, cause, FaultDetail::default(), attempt, ticket);
    }

    /// `raise_fault` with what the store said about it, kept in the fault's record.
    pub(super) fn raise_fault_with(
        &mut self,
        class: FaultClass,
        cause: &'static str,
        detail: FaultDetail,
        attempt: CommitId,
        ticket: Option<Ticket>,
    ) {
        if let Some(ticket) = &ticket {
            ticket.poison();
        }
        self.audit(EngineAudit::CommitFault {
            attempt: attempt.get(),
            class,
            cause,
            detail,
        });
        self.fault = Some(class);
        self.late = ticket.map(|ticket| (attempt, ticket));
        for work in self.parked.take_all() {
            work.finish(WorkEnd::Fault);
        }
    }

    /// The state after a fault: publish how the owner ended, then answer every command
    /// `StoreFault` until the lanes close.
    pub(super) fn terminal(&mut self) {
        let Some(class) = self.fault else {
            return;
        };
        let ended = match class {
            FaultClass::AuthorityLost => Ended::FenceLost,
            other => Ended::StoreFault { class: other },
        };
        self.ended.send_replace(Some(ended));
        if let Some(command) = self.carried.take() {
            command.reject(EngineError::StoreFault { class });
        }
        loop {
            self.hear_late_answer();
            let mut closed = 0;
            let mut got = false;
            for lane in [&self.lanes.control, &self.lanes.read, &self.lanes.mutation] {
                match lane.try_recv() {
                    Ok(command) => {
                        got = true;
                        command.reject(EngineError::StoreFault { class });
                    }
                    Err(TryRecvError::Disconnected) => closed += 1,
                    Err(TryRecvError::Empty) => {}
                }
            }
            if closed == 3 {
                break;
            }
            if !got {
                let _ = self
                    .lanes
                    .wake
                    .recv_timeout(crate::engine::limits::IDLE_TICK);
            }
        }
    }

    /// Records the answer of the write the owner gave up on, once, if it comes while the process
    /// is still alive.
    fn hear_late_answer(&mut self) {
        let Some((attempt, ticket)) = &self.late else {
            return;
        };
        let outcome = match self.committer.poll(ticket) {
            Polled::Pending => return,
            Polled::Ready(Answer::Commit { outcome, .. }) => outcome.key(),
            Polled::Ready(Answer::Pin(_)) => "pin",
            Polled::Lost { .. } => "lost",
        };
        let attempt = attempt.get();
        self.late = None;
        self.audit(EngineAudit::CommitLateAnswer { attempt, outcome });
    }
}
