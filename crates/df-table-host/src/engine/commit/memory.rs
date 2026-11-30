//! The in-memory stores: `MemoryCommitStore`, the file algorithm over `MemFs`, and
//! `ScriptedCommitStore`, which adds scripted outcomes for tests and the `chaos` verb.
//!
//! Both are built on a `MemoryDisk`, a handle over shared memory files and the log of what was
//! committed. A test keeps the disk (or the `ScriptControl` that holds one) while the store moves
//! to the committer thread, and reopens a store over it as a restart of the host would: the lock
//! is released when the store is dropped.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use crate::engine::limits::MAXIMUM_COMMIT_RECORDS;

use super::file::FileCommitStore;
use super::fs::{FsOp, IoKind, MemFs};
use super::{
    Checkpoint, CommitId, CommitOutcome, CommitStep, CommitStore, ENGINE_SEGMENT, Head, Opened,
    Parent, PinOutcome, RestoreError, StoreCause, SweepOutcome,
};

/// One write the store kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitRecord {
    pub generation: u64,
    pub commit: CommitId,
    pub inputs: usize,
    /// The size of the engine segment.
    pub bytes: usize,
}

#[derive(Debug, Default)]
struct Log {
    records: VecDeque<CommitRecord>,
    latest: Option<Vec<u8>>,
}

/// Shared memory files and the log of what was committed to them.
#[derive(Debug, Clone, Default)]
pub struct MemoryDisk {
    fs: MemFs,
    log: Arc<Mutex<Log>>,
}

impl MemoryDisk {
    fn keep(&self, generation: u64, checkpoint: &Checkpoint) {
        let engine = checkpoint
            .segments()
            .get(ENGINE_SEGMENT)
            .unwrap_or_default();
        let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        log.records.push_back(CommitRecord {
            generation,
            commit: checkpoint.commit(),
            inputs: checkpoint.inputs(),
            bytes: engine.len(),
        });
        while log.records.len() > MAXIMUM_COMMIT_RECORDS {
            log.records.pop_front();
        }
        log.latest = Some(engine.to_vec());
    }

    /// The writes that were committed, oldest first.
    pub fn records(&self) -> Vec<CommitRecord> {
        let log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        log.records.iter().cloned().collect()
    }

    /// The engine segment of the newest commit.
    pub fn latest(&self) -> Option<Vec<u8>> {
        self.log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .latest
            .clone()
    }
}

/// A store that keeps its checkpoints in memory, with the whole commit protocol.
pub struct MemoryCommitStore {
    inner: FileCommitStore<MemFs>,
    disk: MemoryDisk,
}

impl MemoryCommitStore {
    /// A store over `disk`. Two stores over one disk are two owners: the second `open` is
    /// `Locked` until the first is dropped.
    pub fn new(disk: MemoryDisk) -> Self {
        Self {
            inner: FileCommitStore::new(disk.fs.clone(), PathBuf::from("memory")),
            disk,
        }
    }

    pub fn disk(&self) -> &MemoryDisk {
        &self.disk
    }
}

impl Default for MemoryCommitStore {
    fn default() -> Self {
        Self::new(MemoryDisk::default())
    }
}

impl CommitStore for MemoryCommitStore {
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
            self.disk.keep(*generation, checkpoint);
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

/// What a scripted write does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptedCommit {
    /// Answers this outcome and writes nothing.
    Outcome(CommitOutcome),
    /// Commits for real, then loses the answer: `Indeterminate`, as a write whose acknowledgement
    /// never came back.
    Lands,
    /// Waits until `ScriptControl::release` (or the owner poisons the write), then commits for
    /// real.
    Blocks,
}

/// A run of identical scripted writes, so `chaos commit <fault> <count>` costs no memory per write.
#[derive(Debug, Clone)]
struct Run {
    commit: ScriptedCommit,
    remaining: u64,
}

/// The test's and the `chaos` verb's side of a scripted store: the script, the count of attempts,
/// the gate a blocked write waits at, and the disk the store commits to.
#[derive(Debug, Default)]
pub struct ScriptControl {
    script: Mutex<VecDeque<Run>>,
    attempts: AtomicU64,
    releases: Mutex<u64>,
    released: Condvar,
    disk: MemoryDisk,
}

/// How often a blocked write looks at its poison flag.
const BLOCKED_POLL: Duration = Duration::from_millis(5);

impl ScriptControl {
    /// A control with an empty script: every write is real.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// A control whose first writes follow `script`, one entry each.
    pub fn scripted(script: impl IntoIterator<Item = ScriptedCommit>) -> Arc<Self> {
        let control = Self::new();
        for commit in script {
            control.push(commit, 1);
        }
        control
    }

    /// Adds `count` writes that each do `scripted`, after those already waiting. A count of 0
    /// adds nothing.
    pub fn push(&self, scripted: ScriptedCommit, count: u64) {
        if count == 0 {
            return;
        }
        self.script
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(Run {
                commit: scripted,
                remaining: count,
            });
    }

    /// How many writes were attempted, whether or not they succeeded.
    pub fn attempts(&self) -> u64 {
        // Relaxed: a counter that orders no other data.
        self.attempts.load(Ordering::Relaxed)
    }

    /// How many scripted writes still wait.
    pub fn scripted_remaining(&self) -> u64 {
        self.script
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|run| run.remaining)
            .fold(0, u64::saturating_add)
    }

    /// Lets one blocked write (now or the next to block) go on.
    pub fn release(&self) {
        let mut releases = self.releases.lock().unwrap_or_else(PoisonError::into_inner);
        *releases += 1;
        self.released.notify_all();
    }

    /// The writes that were committed, oldest first.
    pub fn records(&self) -> Vec<CommitRecord> {
        self.disk.records()
    }

    /// The engine segment of the newest commit.
    pub fn latest(&self) -> Option<Vec<u8>> {
        self.disk.latest()
    }

    /// The disk the scripted store commits to, to reopen a store over.
    pub fn disk(&self) -> MemoryDisk {
        self.disk.clone()
    }

    fn next(&self) -> Option<ScriptedCommit> {
        let mut script = self.script.lock().unwrap_or_else(PoisonError::into_inner);
        match script.front_mut() {
            Some(run) if run.remaining > 1 => {
                run.remaining -= 1;
                Some(run.commit.clone())
            }
            Some(_) => script.pop_front().map(|run| run.commit),
            None => None,
        }
    }

    /// Waits for a release; `false` when the write was poisoned first.
    fn wait_released(&self, poison: &AtomicBool) -> bool {
        let mut releases = self.releases.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if *releases > 0 {
                *releases -= 1;
                return true;
            }
            if poison.load(Ordering::Acquire) {
                return false;
            }
            releases = self
                .released
                .wait_timeout(releases, BLOCKED_POLL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// A memory store whose writes follow a `ScriptControl`'s script, then are real.
pub struct ScriptedCommitStore {
    inner: MemoryCommitStore,
    control: Arc<ScriptControl>,
}

impl ScriptedCommitStore {
    /// A store over the control's disk.
    pub fn new(control: Arc<ScriptControl>) -> Self {
        Self {
            inner: MemoryCommitStore::new(control.disk()),
            control,
        }
    }
}

impl CommitStore for ScriptedCommitStore {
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
        self.control.attempts.fetch_add(1, Ordering::Relaxed);
        match self.control.next() {
            Some(ScriptedCommit::Outcome(outcome)) => outcome,
            Some(ScriptedCommit::Lands) => {
                match self.inner.commit(checkpoint, expected, poison, remaining) {
                    CommitOutcome::Committed { .. } => CommitOutcome::Indeterminate {
                        step: CommitStep::SyncHead,
                        cause: StoreCause::Io {
                            kind: IoKind::Other,
                            op: FsOp::SyncDir,
                        },
                    },
                    other => other,
                }
            }
            Some(ScriptedCommit::Blocks) => {
                if !self.control.wait_released(poison) {
                    return CommitOutcome::NotCommitted {
                        cause: StoreCause::Poisoned,
                    };
                }
                self.inner.commit(checkpoint, expected, poison, remaining)
            }
            None => self.inner.commit(checkpoint, expected, poison, remaining),
        }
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
