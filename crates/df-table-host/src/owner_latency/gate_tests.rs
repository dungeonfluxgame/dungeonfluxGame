//! The cost gate of F1 (A1): eighteen joins at once on the real file store, each answered
//! `Committed` within the budget, and each join first appearing in the checkpoint its own reply
//! names. The fsync is the cost being measured, so the gate runs on Linux; other targets keep the
//! test compiled and ignored.
//!
//! The evidence is collected as each commit lands (a recording wrapper over the file store sees
//! every checkpoint before retention can prune any), so a run of 17 or 18 commits can be judged;
//! after the host stops, the store is reopened and its head must be the last recorded commit.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use df_table::outcome::OutcomeKind;

use super::real::{start_over, tap};
use crate::engine::commit::{
    Checkpoint, CommitOutcome, CommitStore, ENGINE_SEGMENT, FileCommitStore, Head, OpenOutcome,
    Opened, Parent, PinOutcome, RealFs, RestoreError, SweepOutcome,
};
use crate::engine::committer::OpenedStore;
use crate::engine::handle::Stopped;
use crate::engine::report::CommitDisposition;

/// The seats of the gate, all joining at once.
const SEATS: u64 = 18;
/// The budget of S1's decision: the slowest tenth of inputs, from input to reply.
const BUDGET: Duration = Duration::from_millis(400);

/// One checkpoint the store took: where it landed and who was seated in it.
#[derive(Debug, Clone)]
struct Landed {
    generation: u64,
    commit: u64,
    seated: Vec<u64>,
}

/// The file store, remembering what each commit held as it lands.
struct Recording {
    inner: FileCommitStore<RealFs>,
    landed: Arc<Mutex<Vec<Landed>>>,
}

fn seated_in(payload: &[u8]) -> Vec<u64> {
    let document: serde_json::Value = serde_json::from_slice(payload).expect("json");
    serde_json::from_value(document["document"]["dump"]["table"]["seats"].clone())
        .expect("the seats")
}

impl CommitStore for Recording {
    fn open(&mut self) -> Result<Opened, RestoreError> {
        self.inner.open()
    }

    fn commit(
        &mut self,
        checkpoint: &Checkpoint,
        expected: Parent,
        poison: &AtomicBool,
        remaining: Duration,
    ) -> CommitOutcome {
        let outcome = self.inner.commit(checkpoint, expected, poison, remaining);
        if let CommitOutcome::Committed { generation, .. } = &outcome {
            let engine = checkpoint
                .segments()
                .get(ENGINE_SEGMENT)
                .unwrap_or_default();
            self.landed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(Landed {
                    generation: *generation,
                    commit: checkpoint.commit().get(),
                    seated: seated_in(engine),
                });
        }
        outcome
    }

    fn pin(&mut self, generation: u64, pinned: bool) -> PinOutcome {
        self.inner.pin(generation, pinned)
    }

    fn load(&mut self, generation: u64) -> Result<Head, RestoreError> {
        self.inner.load(generation)
    }

    fn sweep(&mut self) -> SweepOutcome {
        self.inner.sweep()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the cost gate measures fsync on the Linux target"
)]
async fn eighteen_joins_at_once_commit_within_the_budget_and_each_first_appears_in_its_own_commit()
{
    let directory = tempfile::TempDir::new().expect("a directory");
    let root = directory.path().join("table");
    let landed = Arc::new(Mutex::new(Vec::new()));
    let store = OpenedStore::open(
        Box::new(Recording {
            inner: FileCommitStore::new(RealFs, root.clone()),
            landed: Arc::clone(&landed),
        }),
        Duration::from_secs(10),
    )
    .expect("the store opens");
    let handle = Arc::new(start_over(store, SEATS).expect("the engine starts"));
    let barrier = Arc::new(tokio::sync::Barrier::new(SEATS as usize));
    let mut tasks = Vec::new();
    for seat in 1..=SEATS {
        let (handle, barrier) = (Arc::clone(&handle), Arc::clone(&barrier));
        tasks.push(tokio::spawn(async move {
            barrier.wait().await;
            let started = Instant::now();
            let reply = handle.submit(tap(seat, "join")).await.expect("answered");
            (seat, started.elapsed(), reply)
        }));
    }
    let mut elapsed = Vec::new();
    let mut replies = Vec::new();
    for task in tasks {
        let (seat, took, reply) = task.await.expect("joined");
        let turn = &reply.turns[0];
        assert_eq!(turn.outcome, OutcomeKind::Applied, "seat {seat}");
        let CommitDisposition::Committed { id } = turn.commit else {
            panic!("seat {seat} was not committed: {:?}", turn.commit);
        };
        elapsed.push(took);
        replies.push((seat, id));
    }
    elapsed.sort();
    let p95 = elapsed[(elapsed.len() * 95).div_ceil(100) - 1];
    assert!(
        p95 <= BUDGET,
        "p95 input-to-reply {p95:?} is over {BUDGET:?}"
    );

    assert_eq!(handle.stop(Duration::from_secs(10)).await, Stopped::Clean);
    let landed = landed
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    for (seat, id) in replies {
        let at = landed
            .iter()
            .position(|held| held.commit == id)
            .unwrap_or_else(|| panic!("seat {seat}: commit {id} never landed"));
        assert!(
            landed[at].seated.contains(&seat),
            "seat {seat} is in the checkpoint of its own reply (commit {id})"
        );
        let before: &[u64] = match at.checked_sub(1) {
            Some(previous) => &landed[previous].seated,
            None => &[],
        };
        assert!(
            !before.contains(&seat),
            "seat {seat} was already seated before commit {id}: \
             the reply is credited to a later commit"
        );
    }
    let last = landed.last().expect("commits landed");
    let mut reopened = FileCommitStore::new(RealFs, root);
    let OpenOutcome::At(head) = reopened.open().expect("the store reopens").outcome else {
        panic!("a head");
    };
    assert_eq!(
        (head.generation, head.commit.get()),
        (last.generation, last.commit)
    );
}
