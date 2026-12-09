//! The owner while a write is out, and after the store faults (F1): reads and fence updates are
//! served during a write, nothing is published before it ends, a hold applies at once and filters
//! the output of a write that stands, past the alarm a mutation is refused without being admitted,
//! and a write whose outcome is unknown ends the owner with the right class and exit code.
//!
//! The store is real (`BlockingStore` over the memory store: the whole commit protocol) with its
//! write held by the test, and the storage clock is the test's.

use std::num::NonZeroU128;
use std::sync::Arc;
use std::time::Duration;

use df_table::identity::{OperationId, SeatId};
use df_table::outcome::OutcomeKind;

use super::commit::{
    CommitOutcome, CommitStep, CommitStore, CorruptCause, FsOp, IoKind, MemoryCommitStore,
    ScriptedCommit, ScriptedCommitStore, StoreCause,
};
use super::fence::{FenceUpdate, HoldKey, WithholdReason};
use super::fixtures::{
    BlockingRig, RigOptions, adapters, blocking_rig, config, count_lines, open, rig_with, tap,
    with_operation,
};
use super::handle::{Ended, EngineHandle, Stopped};
use super::report::{CommitDisposition, EngineError, FaultClass, RefusalCause, SubmitReply};
use super::request::{AudienceSpec, InputRequest};

type Submitted = tokio::task::JoinHandle<Result<SubmitReply, EngineError>>;

fn spawn_submit(rig: &BlockingRig, request: InputRequest) -> Submitted {
    let handle = Arc::clone(&rig.handle);
    tokio::spawn(async move { handle.submit(request).await })
}

/// Lets the spawned submit run and waits until the owner's write is in the store.
async fn until_the_write_begins(rig: &BlockingRig) {
    tokio::task::yield_now().await;
    rig.entered.recv().expect("the owner began a write");
}

fn operation(number: u128) -> OperationId {
    OperationId::from_nonzero_u128(NonZeroU128::new(number).expect("nonzero"))
}

fn seat_held(seat: u64) -> HoldKey {
    HoldKey::SeatHeld {
        seat: SeatId::new(seat),
    }
}

async fn eventually(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..400 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what}");
}

#[tokio::test(flavor = "current_thread")]
async fn reads_are_answered_during_a_write_and_nothing_is_published_before_it_ends() {
    let rig = blocking_rig(&RigOptions::default());
    let write = spawn_submit(&rig, tap(1, "join"));
    until_the_write_begins(&rig).await;

    for _ in 0..32 {
        let dump = tokio::time::timeout(Duration::from_secs(5), rig.handle.dump())
            .await
            .expect("a read is answered while the write is out")
            .expect("answered");
        assert_eq!(
            dump.revision, 0,
            "the old commit shows until the publication"
        );
        let view = rig
            .handle
            .projection(AudienceSpec::Tv)
            .await
            .expect("a projection");
        assert!(view.is_object());
    }
    assert!(!write.is_finished(), "no reply before the write ends");
    assert_eq!(rig.store.attempts().len(), 1);

    rig.release.send(()).expect("the store waits");
    let reply = write.await.expect("joined").expect("answered");
    assert_eq!(
        reply.turns[0].commit,
        CommitDisposition::Committed { id: 1 }
    );
    assert_eq!(rig.handle.dump().await.expect("dump").revision, 1);
}

#[tokio::test(flavor = "current_thread")]
async fn a_hold_applies_at_once_during_a_stalled_write_and_filters_its_output() {
    let rig = blocking_rig(&RigOptions::default());
    let blocker = spawn_submit(&rig, tap(3, "join"));
    until_the_write_begins(&rig).await;
    let one = spawn_submit(&rig, with_operation(tap(1, "join"), 11));
    let two = spawn_submit(&rig, with_operation(tap(2, "join"), 22));
    tokio::task::yield_now().await;

    let report = rig
        .handle
        .fence(FenceUpdate::Hold { hold: seat_held(2) })
        .await
        .expect("the update is applied while the write is out");

    assert_eq!(report.holds, [seat_held(2)]);
    assert_eq!(
        rig.handle
            .machine_view(AudienceSpec::Seat { seat: 2 })
            .await
            .map(|_| ()),
        Err(EngineError::Withheld {
            reason: WithholdReason::SeatHeld
        })
    );
    assert!(
        rig.handle
            .machine_view(AudienceSpec::Seat { seat: 1 })
            .await
            .is_ok(),
        "seat 1 is not held"
    );
    assert!(!blocker.is_finished(), "the write is still out");

    rig.release.send(()).expect("the store waits");
    assert!(blocker.await.expect("joined").is_ok());
    rig.entered.recv().expect("seats 1 and 2 are one batch");
    rig.release.send(()).expect("the store waits");
    let first = one.await.expect("joined").expect("seat 1 is answered");
    assert!(first.turns[0].view.is_some(), "seat 1 has its view");
    assert_eq!(
        two.await.expect("joined"),
        Err(EngineError::AppliedWithheld {
            reason: WithholdReason::SeatHeld
        }),
        "the write stands, and its output is withheld from the held seat"
    );
    assert_eq!(rig.store.attempts().len(), 2);

    // The turn is kept, and the receipt is readable once the hold clears.
    assert_eq!(
        rig.handle.receipt(operation(22), 2).await,
        Err(EngineError::Withheld {
            reason: WithholdReason::SeatHeld
        })
    );
    rig.handle
        .fence(FenceUpdate::Clear { hold: seat_held(2) })
        .await
        .expect("cleared");
    let turn = rig
        .handle
        .receipt(operation(22), 2)
        .await
        .expect("readable")
        .into_turn()
        .expect("the turn was kept");
    assert_eq!(turn.outcome, OutcomeKind::Applied);
    assert!(matches!(
        turn.commit,
        CommitDisposition::Committed { id: 2 }
    ));
    assert!(
        rig.handle
            .projection(AudienceSpec::Seat { seat: 2 })
            .await
            .is_ok()
    );
    assert_eq!(rig.store.attempts().len(), 2, "nothing was committed again");
}

#[tokio::test(flavor = "current_thread")]
async fn a_revoked_seat_is_withheld_from_the_moment_of_the_update() {
    let rig = blocking_rig(&RigOptions::default());
    let write = spawn_submit(&rig, with_operation(tap(2, "join"), 22));
    until_the_write_begins(&rig).await;

    rig.handle
        .fence(FenceUpdate::Revoke {
            seat: SeatId::new(2),
        })
        .await
        .expect("applied during the write");

    assert_eq!(
        rig.handle
            .machine_view(AudienceSpec::Seat { seat: 2 })
            .await
            .map(|_| ()),
        Err(EngineError::Withheld {
            reason: WithholdReason::Revoked
        })
    );
    rig.release.send(()).expect("the store waits");
    assert_eq!(
        write.await.expect("joined"),
        Err(EngineError::AppliedWithheld {
            reason: WithholdReason::Revoked
        })
    );
    assert!(
        rig.handle
            .machine_view(AudienceSpec::Seat { seat: 1 })
            .await
            .is_ok()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_pause_withholds_the_shared_screen_too() {
    let rig = blocking_rig(&RigOptions::default());
    rig.handle
        .fence(FenceUpdate::Hold {
            hold: HoldKey::Paused,
        })
        .await
        .expect("applied");

    assert_eq!(
        rig.handle.projection(AudienceSpec::Tv).await,
        Err(EngineError::Withheld {
            reason: WithholdReason::Paused
        })
    );
    assert!(
        rig.handle.dump().await.is_ok(),
        "an operator read is not a delivery"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn past_the_alarm_a_submit_is_refused_without_being_admitted_and_admitted_when_resent() {
    let rig = blocking_rig(&RigOptions::default());
    let write = spawn_submit(&rig, tap(1, "join"));
    until_the_write_begins(&rig).await;
    rig.storage_clock.advance(1_500);

    let refused = rig.handle.submit(with_operation(tap(2, "join"), 22)).await;

    assert_eq!(refused, Err(EngineError::StoreUnavailable));
    assert_eq!(count_lines(&rig.log, "COMMIT alarm attempt=1"), 1);
    rig.release.send(()).expect("the store waits");
    rig.release
        .send(())
        .expect("the store waits for the next write too");
    assert!(write.await.expect("joined").is_ok());

    let again = rig
        .handle
        .submit(with_operation(tap(2, "join"), 22))
        .await
        .expect("the same id is admitted when it is resent");
    assert!(
        again.submission.refusal.is_none(),
        "it was never admitted before"
    );
    assert!(matches!(
        again.turns[0].commit,
        CommitDisposition::Committed { id: 2 }
    ));
}

#[tokio::test(flavor = "current_thread")]
async fn a_write_not_back_by_the_fault_deadline_faults_the_owner_and_a_late_answer_is_recorded() {
    let rig = blocking_rig(&RigOptions {
        commit_alarm_ms: 1_000,
        commit_fault_ms: 5_000,
        ..RigOptions::default()
    });
    let write = spawn_submit(&rig, tap(1, "join"));
    until_the_write_begins(&rig).await;

    rig.storage_clock.advance(5_001);

    let class = FaultClass::Deadline;
    assert_eq!(
        write.await.expect("joined"),
        Err(EngineError::StoreFault { class })
    );
    assert_eq!(
        *rig.handle.ended().borrow(),
        Some(Ended::StoreFault { class })
    );
    assert_eq!(
        rig.handle.dump().await,
        Err(EngineError::StoreFault { class }),
        "the terminal state answers every later call"
    );
    rig.release.send(()).expect("the store waits");
    eventually("the late answer is recorded", || {
        count_lines(
            &rig.log,
            "COMMIT late_answer attempt=1 outcome=not_committed",
        ) == 1
    })
    .await;
    assert_eq!(
        count_lines(&rig.log, "COMMIT applied"),
        0,
        "the poisoned write never passed its commit point and nothing was published"
    );
    assert_eq!(
        count_lines(&rig.log, "COMMIT fault attempt=1 class=deadline"),
        1
    );
}

fn io() -> StoreCause {
    StoreCause::Io {
        kind: IoKind::Other,
        op: FsOp::Rename,
    }
}

#[tokio::test]
async fn an_unknown_or_foreign_outcome_ends_the_owner_with_its_class_and_exit_code() {
    let cases = [
        (
            CommitOutcome::AuthorityLost { found: None },
            FaultClass::AuthorityLost,
            Ended::FenceLost,
            70,
        ),
        (
            CommitOutcome::Corrupt {
                cause: CorruptCause::HeadMissing,
            },
            FaultClass::Corrupt,
            Ended::StoreFault {
                class: FaultClass::Corrupt,
            },
            69,
        ),
        (
            CommitOutcome::Indeterminate {
                step: CommitStep::Rename,
                cause: io(),
            },
            FaultClass::Storage,
            Ended::StoreFault {
                class: FaultClass::Storage,
            },
            69,
        ),
    ];
    for (outcome, class, ended, code) in cases {
        let rig = rig_with(RigOptions {
            script: vec![ScriptedCommit::Outcome(outcome)],
            ..RigOptions::default()
        });

        let reply = rig.handle.submit(tap(1, "join")).await;

        assert_eq!(reply, Err(EngineError::StoreFault { class }));
        assert_eq!(*rig.handle.ended().borrow(), Some(ended));
        assert_eq!(ended.exit_code(), code);
        assert_eq!(
            rig.handle.dump().await,
            Err(EngineError::StoreFault { class })
        );
        assert!(rig.store.records().is_empty());
    }
}

#[tokio::test]
async fn a_commit_that_landed_but_whose_answer_was_lost_is_durable_and_never_published() {
    let rig = rig_with(RigOptions {
        script: vec![ScriptedCommit::Lands],
        ..RigOptions::default()
    });

    let reply = rig.handle.submit(tap(1, "join")).await;

    assert_eq!(
        reply,
        Err(EngineError::StoreFault {
            class: FaultClass::Storage
        })
    );
    assert_eq!(rig.store.records().len(), 1, "the disk has the commit");
    assert_eq!(
        count_lines(&rig.log, "COMMIT applied"),
        0,
        "nothing was published"
    );
    // The next process opens the head that landed.
    let mut reopened = None;
    for _ in 0..500 {
        let mut next = ScriptedCommitStore::new(Arc::clone(&rig.store));
        match next.open() {
            Err(super::commit::RestoreError::Locked) => {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            other => {
                reopened = Some(other);
                break;
            }
        }
    }
    let opened = reopened.expect("the lock is released").expect("opens");
    assert!(
        matches!(opened.outcome, super::commit::OpenOutcome::At(ref head) if head.generation == 1)
    );
}

/// A store that breaks inside a write.
struct PanickingStore(MemoryCommitStore);

impl CommitStore for PanickingStore {
    fn open(&mut self) -> Result<super::commit::Opened, super::commit::RestoreError> {
        self.0.open()
    }

    fn commit(
        &mut self,
        _checkpoint: &super::commit::Checkpoint,
        _expected: super::commit::Parent,
        _poison: &std::sync::atomic::AtomicBool,
        _remaining: Duration,
    ) -> CommitOutcome {
        panic!("the store broke")
    }

    fn pin(&mut self, generation: u64, pinned: bool) -> super::commit::PinOutcome {
        self.0.pin(generation, pinned)
    }

    fn load(
        &mut self,
        generation: u64,
    ) -> Result<super::commit::Head, super::commit::RestoreError> {
        self.0.load(generation)
    }

    fn sweep(&mut self) -> super::commit::SweepOutcome {
        self.0.sweep()
    }
}

#[tokio::test]
async fn a_committer_that_panics_ends_the_owner_with_a_storage_fault() {
    let clock = Arc::new(df_table::testkit::ManualClock::default());
    let log = Arc::new(crate::event_log::EventLog::default());
    let handle = EngineHandle::start(
        config(&RigOptions::default()),
        adapters(clock, &log),
        open(Box::new(PanickingStore(MemoryCommitStore::default()))),
        Arc::clone(&log),
    )
    .expect("the owner starts");

    let reply = handle.submit(tap(1, "join")).await;

    let class = FaultClass::Panic;
    assert_eq!(reply, Err(EngineError::StoreFault { class }));
    assert_eq!(*handle.ended().borrow(), Some(Ended::StoreFault { class }));
}

#[tokio::test(flavor = "current_thread")]
async fn stop_lets_a_write_that_is_answered_in_time_finish_and_ends_clean() {
    let rig = blocking_rig(&RigOptions::default());
    let write = spawn_submit(&rig, tap(1, "join"));
    until_the_write_begins(&rig).await;
    let stopping = tokio::spawn({
        let handle = Arc::clone(&rig.handle);
        async move { handle.stop(Duration::from_secs(20)).await }
    });
    tokio::task::yield_now().await;

    rig.release.send(()).expect("the store waits");

    let reply = write.await.expect("joined").expect("the write finished");
    assert!(matches!(
        reply.turns[0].commit,
        CommitDisposition::Committed { id: 1 }
    ));
    assert_eq!(stopping.await.expect("joined"), Stopped::Clean);
    assert_eq!(
        *rig.handle.ended().borrow(),
        None,
        "an orderly stop is not a fault"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn stop_faults_a_write_that_is_not_answered_within_its_wait() {
    let rig = blocking_rig(&RigOptions::default());
    let write = spawn_submit(&rig, tap(1, "join"));
    until_the_write_begins(&rig).await;

    let stopped = rig.handle.stop(Duration::from_millis(100)).await;

    assert_eq!(stopped, Stopped::TimedOut);
    let class = FaultClass::Deadline;
    assert_eq!(
        write.await.expect("joined"),
        Err(EngineError::StoreFault { class })
    );
    rig.release
        .send(())
        .expect("the store waits so the thread can end");
}

// ---- Defects of the first review ----

#[tokio::test]
async fn a_retry_that_committed_is_the_receipt_not_the_attempt_the_store_refused() {
    let rig = rig_with(RigOptions {
        script: vec![ScriptedCommit::Outcome(CommitOutcome::NotCommitted {
            cause: io(),
        })],
        ..RigOptions::default()
    });
    let first = rig
        .handle
        .submit(with_operation(tap(1, "join"), 9))
        .await
        .expect("answered");
    assert!(matches!(
        first.turns[0].commit,
        CommitDisposition::Failed { .. }
    ));
    rig.clock.advance_ms(5_000);
    let retried = rig
        .handle
        .submit(with_operation(tap(1, "join"), 9))
        .await
        .expect("answered");
    assert!(matches!(
        retried.turns[0].commit,
        CommitDisposition::Committed { .. }
    ));

    let hold = HoldKey::SeatHeld {
        seat: SeatId::new(1),
    };
    rig.handle
        .fence(FenceUpdate::Hold { hold })
        .await
        .expect("applied");
    assert!(matches!(
        rig.handle.receipt(operation(9), 1).await,
        Err(EngineError::Withheld { .. })
    ));
    rig.handle
        .fence(FenceUpdate::Clear { hold })
        .await
        .expect("cleared");

    let turn = rig
        .handle
        .receipt(operation(9), 1)
        .await
        .expect("readable")
        .into_turn()
        .expect("kept");
    assert!(
        matches!(turn.commit, CommitDisposition::Committed { .. }),
        "the newest committed turn wins over the one the store refused: {:?}",
        turn.commit
    );
}

#[tokio::test]
async fn every_live_output_path_is_filtered_the_views_and_the_queue_refusals_too() {
    let rig = rig_with(RigOptions::default());
    rig.handle
        .submit(with_operation(tap(1, "join"), 5))
        .await
        .expect("answered");
    let hold = HoldKey::SeatHeld {
        seat: SeatId::new(1),
    };
    rig.handle
        .fence(FenceUpdate::Hold { hold })
        .await
        .expect("applied");
    let withheld = EngineError::Withheld {
        reason: WithholdReason::SeatHeld,
    };

    assert_eq!(
        rig.handle
            .intent_view(AudienceSpec::Seat { seat: 1 })
            .await
            .map(|_| ()),
        Err(withheld.clone()),
        "the room and lobby reads are deliveries too"
    );
    assert!(
        rig.handle.observed(1).await.is_ok(),
        "what an intent is drawn from is not a delivery"
    );
    assert_eq!(
        rig.handle
            .submit(with_operation(tap(1, "join"), 5))
            .await
            .map(|_| ()),
        Err(withheld),
        "a refusal of a repeat is withheld from the held seat as well"
    );
}

/// A store whose first write is not taken and whose sweep then finds another owner.
struct LostInTheSweep(MemoryCommitStore, bool);

impl CommitStore for LostInTheSweep {
    fn open(&mut self) -> Result<super::commit::Opened, super::commit::RestoreError> {
        self.0.open()
    }

    fn commit(
        &mut self,
        checkpoint: &super::commit::Checkpoint,
        expected: super::commit::Parent,
        poison: &std::sync::atomic::AtomicBool,
        remaining: Duration,
    ) -> CommitOutcome {
        if self.1 {
            return self.0.commit(checkpoint, expected, poison, remaining);
        }
        self.1 = true;
        CommitOutcome::NotCommitted { cause: io() }
    }

    fn pin(&mut self, generation: u64, pinned: bool) -> super::commit::PinOutcome {
        self.0.pin(generation, pinned)
    }

    fn load(
        &mut self,
        generation: u64,
    ) -> Result<super::commit::Head, super::commit::RestoreError> {
        self.0.load(generation)
    }

    fn sweep(&mut self) -> super::commit::SweepOutcome {
        super::commit::SweepOutcome::AuthorityLost(super::commit::SweepReport::default())
    }
}

#[tokio::test]
async fn a_background_sweep_that_finds_another_owner_ends_the_owner_with_70() {
    let clock = Arc::new(df_table::testkit::ManualClock::default());
    let log = Arc::new(crate::event_log::EventLog::default());
    let handle = EngineHandle::start(
        config(&RigOptions::default()),
        adapters(clock, &log),
        open(Box::new(LostInTheSweep(
            MemoryCommitStore::default(),
            false,
        ))),
        Arc::clone(&log),
    )
    .expect("the owner starts");

    handle.submit(tap(1, "join")).await.expect("answered");

    eventually("the owner faulted", || {
        *handle.ended().borrow() == Some(Ended::FenceLost)
    })
    .await;
    assert_eq!(
        handle.dump().await,
        Err(EngineError::StoreFault {
            class: FaultClass::AuthorityLost
        })
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_flood_of_fence_updates_does_not_keep_the_owner_from_its_deadline() {
    let rig = blocking_rig(&RigOptions {
        commit_alarm_ms: 1_000,
        commit_fault_ms: 5_000,
        ..RigOptions::default()
    });
    let write = spawn_submit(&rig, tap(1, "join"));
    until_the_write_begins(&rig).await;
    let flood = tokio::spawn({
        let handle = Arc::clone(&rig.handle);
        async move {
            for index in 0..3_000_u64 {
                let key = super::fence::FenceKey::Scene {
                    scene: df_table::identity::SceneId::new(index % 8),
                };
                if handle.fence(FenceUpdate::Set { key }).await.is_err() {
                    break;
                }
            }
        }
    });
    tokio::task::yield_now().await;

    rig.storage_clock.advance(5_001);

    let answered = tokio::time::timeout(Duration::from_secs(20), write)
        .await
        .expect("the owner reached its deadline despite the flood")
        .expect("joined");
    assert_eq!(
        answered,
        Err(EngineError::StoreFault {
            class: FaultClass::Deadline
        })
    );
    flood.abort();
}

#[tokio::test]
async fn the_fence_state_is_bounded_and_a_full_one_stalls_new_keys() {
    let rig = rig_with(RigOptions::default());
    let mut refused = None;
    for index in 0..2_000_u64 {
        let key = super::fence::FenceKey::Scene {
            scene: df_table::identity::SceneId::new(index),
        };
        if let Err(error) = rig.handle.fence(FenceUpdate::Set { key }).await {
            refused = Some((index, error));
            break;
        }
    }
    let (index, error) = refused.expect("the state fills");
    assert_eq!(error, EngineError::Stalled);
    assert!(
        index <= super::limits::MAXIMUM_FENCE_ENTRIES as u64,
        "{index}"
    );
    rig.handle
        .fence(FenceUpdate::Set {
            key: super::fence::FenceKey::Scene {
                scene: df_table::identity::SceneId::new(0),
            },
        })
        .await
        .expect("a key that exists is raised again");
}

// ---- Defects of the second review ----

#[tokio::test]
async fn a_phone_action_applied_under_a_hold_is_applied_and_its_seat_is_not_stranded() {
    use df_table::lobby::LobbyAction;

    use crate::seat::table::{ActionResult, act, is_seated, quiet_view};

    let rig = rig_with(RigOptions::default());
    let hold = HoldKey::SeatHeld {
        seat: SeatId::new(1),
    };
    rig.handle
        .fence(FenceUpdate::Hold { hold })
        .await
        .expect("applied");

    // The real join path: the action runs, and only its answer is withheld.
    let result = act(&rig.handle, 1, LobbyAction::Join)
        .await
        .expect("a withheld answer of an applied action is not an error of the phone path");

    assert_eq!(result, ActionResult::Applied);
    assert_eq!(rig.handle.dump().await.expect("dump").table.seats, [1]);
    rig.handle
        .fence(FenceUpdate::Clear { hold })
        .await
        .expect("cleared");
    let view = quiet_view(&rig.handle, 1).await.expect("readable");
    assert!(is_seated(&view), "the seat is the one the action seated");
    assert_eq!(
        rig.store.attempts(),
        1,
        "nothing was run again to find that out"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn every_control_queued_before_the_answer_is_applied_before_its_delivery() {
    let rig = blocking_rig(&RigOptions::default());
    let write = spawn_submit(&rig, with_operation(tap(2, "join"), 22));
    until_the_write_begins(&rig).await;

    // The owner is held inside a read, where it can neither take the answer nor a control.
    let gate = Arc::new(super::owner::ProbeGate::new());
    let probe = tokio::spawn({
        let (handle, gate) = (Arc::clone(&rig.handle), Arc::clone(&gate));
        async move { handle.probe(gate).await }
    });
    tokio::task::spawn_blocking({
        let gate = Arc::clone(&gate);
        move || {
            gate.arrived.wait();
        }
    })
    .await
    .expect("the owner arrived");

    // Far more updates than one bounded pass applies, the pause last of all, all on the lane.
    let mut queued = Vec::new();
    for index in 0..200_u64 {
        queued.push(
            rig.handle
                .fence_queued(FenceUpdate::Set {
                    key: super::fence::FenceKey::Scene {
                        scene: df_table::identity::SceneId::new(index % 4),
                    },
                })
                .expect("on the lane"),
        );
    }
    let pause = rig
        .handle
        .fence_queued(FenceUpdate::Hold {
            hold: HoldKey::Paused,
        })
        .expect("on the lane");

    // The store answers while the controls still wait: the answer is on its ticket, and the owner
    // woken for it, before the owner moves.
    rig.release.send(()).expect("the store waits");
    while rig.store.answered() == 0 {
        tokio::task::yield_now().await;
    }
    gate.depart.wait();
    probe.await.expect("joined").expect("the probe was served");

    // The pause was queued before the answer was seen, so the reply is withheld.
    assert!(matches!(
        write.await.expect("joined"),
        Err(EngineError::AppliedWithheld {
            reason: WithholdReason::Paused
        })
    ));
    pause.await.expect("answered").expect("applied");
    for update in queued {
        update.await.expect("answered").expect("applied");
    }
}

/// A store whose first write is not taken, and whose sweep then finds another owner while a
/// second write waits behind it. The sweep tells the test it has begun and ends when it is told.
struct LostWhileAJobWaits {
    store: MemoryCommitStore,
    commits: u32,
    begun: std::sync::mpsc::Sender<()>,
    end: std::sync::mpsc::Receiver<()>,
    /// Whether the sweep panics instead of finding the other owner.
    panics: bool,
}

impl CommitStore for LostWhileAJobWaits {
    fn open(&mut self) -> Result<super::commit::Opened, super::commit::RestoreError> {
        self.store.open()
    }

    fn commit(
        &mut self,
        checkpoint: &super::commit::Checkpoint,
        expected: super::commit::Parent,
        poison: &std::sync::atomic::AtomicBool,
        remaining: Duration,
    ) -> CommitOutcome {
        self.commits += 1;
        if self.commits == 1 {
            return CommitOutcome::NotCommitted { cause: io() };
        }
        self.store.commit(checkpoint, expected, poison, remaining)
    }

    fn pin(&mut self, generation: u64, pinned: bool) -> super::commit::PinOutcome {
        self.store.pin(generation, pinned)
    }

    fn load(
        &mut self,
        generation: u64,
    ) -> Result<super::commit::Head, super::commit::RestoreError> {
        self.store.load(generation)
    }

    fn sweep(&mut self) -> super::commit::SweepOutcome {
        let _ = self.begun.send(());
        // The next job is handed while this runs, and the test ends it when it has seen so.
        let _ = self.end.recv();
        assert!(!self.panics, "the sweep broke");
        super::commit::SweepOutcome::AuthorityLost(super::commit::SweepReport::default())
    }
}

/// Starts an owner over `LostWhileAJobWaits`, with the receiver that hears the sweep begin and
/// the sender that ends it.
fn lost_while_a_job_waits() -> HeldSweep {
    held_sweep(false)
}

/// What a test holds of an owner over `LostWhileAJobWaits`: the handle, the clock, the log, the
/// receiver that hears the sweep begin and the sender that ends it.
type HeldSweep = (
    Arc<EngineHandle>,
    Arc<df_table::testkit::ManualClock>,
    Arc<crate::event_log::EventLog>,
    std::sync::mpsc::Receiver<()>,
    std::sync::mpsc::Sender<()>,
);

/// `lost_while_a_job_waits`, whose sweep panics when `panics`.
fn held_sweep(panics: bool) -> HeldSweep {
    let clock = Arc::new(df_table::testkit::ManualClock::default());
    let log = Arc::new(crate::event_log::EventLog::default());
    let (begun, heard) = std::sync::mpsc::channel();
    let (end_sender, end) = std::sync::mpsc::channel();
    let handle = Arc::new(
        EngineHandle::start(
            config(&RigOptions {
                commit_backoff_ms: 1,
                ..RigOptions::default()
            }),
            adapters(clock.clone(), &log),
            open(Box::new(LostWhileAJobWaits {
                store: MemoryCommitStore::default(),
                commits: 0,
                begun,
                end,
                panics,
            })),
            Arc::clone(&log),
        )
        .expect("the owner starts"),
    );
    (handle, clock, log, heard, end_sender)
}

#[tokio::test]
async fn a_sweep_that_finds_another_owner_is_70_even_when_a_write_waits_behind_it() {
    let (handle, clock, _log, heard, end) = lost_while_a_job_waits();
    handle.submit(tap(1, "join")).await.expect("answered");
    clock.advance_ms(10);
    tokio::task::spawn_blocking(move || heard.recv())
        .await
        .expect("joined")
        .expect("the sweep began");

    // This write is handed while the sweep runs: it is in progress, which a read served inside
    // the wait for its write shows, so its ticket is in the committer's lane.
    let waiting = tokio::spawn({
        let handle = Arc::clone(&handle);
        async move { handle.submit(tap(2, "join")).await }
    });
    loop {
        let shown = handle.queue_show().await.expect("a read is served");
        if !shown.in_progress.is_empty() {
            break;
        }
        tokio::task::yield_now().await;
    }
    end.send(()).expect("the sweep waits");

    assert_eq!(
        waiting.await.expect("joined"),
        Err(EngineError::StoreFault {
            class: FaultClass::AuthorityLost
        })
    );
    eventually("the owner ended as a lost fence", || {
        *handle.ended().borrow() == Some(Ended::FenceLost)
    })
    .await;
}

#[tokio::test]
async fn a_sweep_that_panics_with_no_write_waiting_ends_the_owner_with_69() {
    let (handle, _clock, _log, heard, end) = held_sweep(true);
    handle.submit(tap(1, "join")).await.expect("answered");
    tokio::task::spawn_blocking(move || heard.recv())
        .await
        .expect("joined")
        .expect("the sweep began");
    end.send(()).expect("the sweep waits");

    // No ticket waits that could carry the panic: the owner hears of it from the thread.
    eventually("the owner faulted", || {
        *handle.ended().borrow()
            == Some(Ended::StoreFault {
                class: FaultClass::Panic,
            })
    })
    .await;
    assert_eq!(
        handle.dump().await,
        Err(EngineError::StoreFault {
            class: FaultClass::Panic
        }),
        "nothing is served without a writer"
    );
}

#[tokio::test]
async fn a_sweep_that_panics_during_the_final_join_is_not_a_clean_stop() {
    let (handle, _clock, log, heard, end) = held_sweep(true);
    handle.submit(tap(1, "join")).await.expect("answered");
    tokio::task::spawn_blocking(move || heard.recv())
        .await
        .expect("joined")
        .expect("the sweep began");
    let stopping = tokio::spawn({
        let handle = Arc::clone(&handle);
        async move { handle.stop(Duration::from_secs(20)).await }
    });
    eventually("the owner is stopping", || {
        log.after_sequence(0, 1_000_000)
            .iter()
            .any(|line| line.text.contains("stopped cause=closed"))
    })
    .await;
    end.send(()).expect("the sweep waits");

    assert_eq!(
        stopping.await.expect("joined"),
        Stopped::Faulted(Ended::StoreFault {
            class: FaultClass::Panic
        })
    );
}

#[tokio::test]
async fn a_sweep_that_finds_another_owner_during_the_final_join_is_not_a_clean_stop() {
    let (handle, _clock, log, heard, end) = lost_while_a_job_waits();
    // The failed write makes a sweep follow it; the sweep is held.
    handle.submit(tap(1, "join")).await.expect("answered");
    tokio::task::spawn_blocking(move || heard.recv())
        .await
        .expect("joined")
        .expect("the sweep began");

    let stopping = tokio::spawn({
        let handle = Arc::clone(&handle);
        async move { handle.stop(Duration::from_secs(20)).await }
    });
    // The owner has begun to stop when it says so; it then joins the committer, which is in
    // the sweep until the test ends it.
    eventually("the owner is stopping", || {
        log.after_sequence(0, 1_000_000)
            .iter()
            .any(|line| line.text.contains("stopped cause=closed"))
    })
    .await;
    end.send(()).expect("the sweep waits");

    assert_eq!(
        stopping.await.expect("joined"),
        Stopped::Faulted(Ended::FenceLost),
        "a stop that lost the store's authority in its last moment is not clean"
    );
}

/// A store whose teardown, after the thread's last job, panics.
struct PanicsWhenDropped(MemoryCommitStore);

impl CommitStore for PanicsWhenDropped {
    fn open(&mut self) -> Result<super::commit::Opened, super::commit::RestoreError> {
        self.0.open()
    }

    fn commit(
        &mut self,
        checkpoint: &super::commit::Checkpoint,
        expected: super::commit::Parent,
        poison: &std::sync::atomic::AtomicBool,
        remaining: Duration,
    ) -> CommitOutcome {
        self.0.commit(checkpoint, expected, poison, remaining)
    }

    fn pin(&mut self, generation: u64, pinned: bool) -> super::commit::PinOutcome {
        self.0.pin(generation, pinned)
    }

    fn load(
        &mut self,
        generation: u64,
    ) -> Result<super::commit::Head, super::commit::RestoreError> {
        self.0.load(generation)
    }

    fn sweep(&mut self) -> super::commit::SweepOutcome {
        self.0.sweep()
    }
}

impl Drop for PanicsWhenDropped {
    fn drop(&mut self) {
        panic!("the adapter's teardown broke");
    }
}

#[tokio::test]
async fn an_adapter_that_panics_when_dropped_is_not_a_clean_stop() {
    let clock = Arc::new(df_table::testkit::ManualClock::default());
    let log = Arc::new(crate::event_log::EventLog::default());
    let handle = EngineHandle::start(
        config(&RigOptions::default()),
        adapters(clock, &log),
        open(Box::new(PanicsWhenDropped(MemoryCommitStore::default()))),
        Arc::clone(&log),
    )
    .expect("the owner starts");
    handle.submit(tap(1, "join")).await.expect("answered");

    assert_eq!(
        handle.stop(Duration::from_secs(20)).await,
        Stopped::Faulted(Ended::StoreFault {
            class: FaultClass::Panic
        }),
        "a writer that broke while it ended is not a clean end"
    );
}

#[tokio::test]
async fn a_final_rejection_is_remembered_as_the_rejection_and_not_as_a_busy_table() {
    let rig = rig_with(RigOptions {
        script: vec![
            ScriptedCommit::Outcome(CommitOutcome::NotCommitted { cause: io() }),
            ScriptedCommit::Outcome(CommitOutcome::Rejected {
                cause: super::commit::CheckpointError::TooLarge,
            }),
            ScriptedCommit::Outcome(CommitOutcome::NotCommitted { cause: io() }),
        ],
        commit_backoff_ms: 1_000,
        ..RigOptions::default()
    });
    rig.handle
        .submit(with_operation(tap(1, "join"), 5))
        .await
        .expect("answered declined: the store did not take it");
    rig.clock.advance_ms(1_001);
    rig.handle
        .submit(with_operation(tap(1, "join"), 9))
        .await
        .expect_err("rejected");
    rig.clock.advance_ms(1_001);
    rig.handle
        .submit(with_operation(tap(2, "join"), 6))
        .await
        .expect("answered declined: the store did not take it, and the table backs off");
    let report = rig.handle.queue_show().await.expect("readable");
    assert!(
        report.commit.backing_off_for_ms.is_some(),
        "the table is backing off now"
    );

    // The retry of the rejected operation is answered as the repeat it is, from what was kept,
    // and not turned away as a busy table.
    let retried = rig
        .handle
        .submit(with_operation(tap(1, "join"), 9))
        .await
        .expect("answered");
    let refusal = retried.submission.refusal.expect("a repeat is refused");
    assert_eq!(
        refusal.cause,
        RefusalCause::NotDeclined(df_table::owner_queue::NotDeclinedCause::Duplicate)
    );
    let turn = rig
        .handle
        .receipt(operation(9), 1)
        .await
        .expect("readable")
        .into_turn()
        .expect("kept");
    assert!(matches!(turn.commit, CommitDisposition::Rejected { .. }));
    assert_eq!(turn.readout, "That cannot be saved.");
}

/// A file store whose write lands and whose thread then breaks before it answers.
struct LandsThenBreaks(super::commit::FileCommitStore<super::commit::RealFs>);

impl CommitStore for LandsThenBreaks {
    fn open(&mut self) -> Result<super::commit::Opened, super::commit::RestoreError> {
        self.0.open()
    }

    fn commit(
        &mut self,
        checkpoint: &super::commit::Checkpoint,
        expected: super::commit::Parent,
        poison: &std::sync::atomic::AtomicBool,
        remaining: Duration,
    ) -> CommitOutcome {
        let landed = self.0.commit(checkpoint, expected, poison, remaining);
        assert!(matches!(landed, CommitOutcome::Committed { .. }));
        panic!("the thread broke after the head landed")
    }

    fn pin(&mut self, generation: u64, pinned: bool) -> super::commit::PinOutcome {
        self.0.pin(generation, pinned)
    }

    fn load(
        &mut self,
        generation: u64,
    ) -> Result<super::commit::Head, super::commit::RestoreError> {
        self.0.load(generation)
    }

    fn sweep(&mut self) -> super::commit::SweepOutcome {
        self.0.sweep()
    }
}

#[tokio::test]
async fn a_head_that_landed_before_the_thread_broke_is_found_by_the_next_open_on_disk() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let root = directory.path().join("table");
    let clock = Arc::new(df_table::testkit::ManualClock::default());
    let log = Arc::new(crate::event_log::EventLog::default());
    let handle = EngineHandle::start(
        config(&RigOptions::default()),
        adapters(clock, &log),
        open(Box::new(LandsThenBreaks(
            super::commit::FileCommitStore::new(super::commit::RealFs, root.clone()),
        ))),
        Arc::clone(&log),
    )
    .expect("the owner starts");

    let reply = handle.submit(tap(1, "join")).await;

    assert_eq!(
        reply,
        Err(EngineError::StoreFault {
            class: FaultClass::Panic
        })
    );
    assert_eq!(count_lines(&log, "COMMIT applied"), 0);
    let mut reopened = None;
    for _ in 0..500 {
        let mut next = super::commit::FileCommitStore::new(super::commit::RealFs, root.clone());
        match next.open() {
            Err(super::commit::RestoreError::Locked) => {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            other => {
                reopened = Some(other);
                break;
            }
        }
    }
    let opened = reopened.expect("the lock is released").expect("opens");
    assert!(
        matches!(opened.outcome, super::commit::OpenOutcome::At(ref head) if head.generation == 1)
    );
}
