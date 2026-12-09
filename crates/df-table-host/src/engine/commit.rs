//! How the owner saves what it did: the commit policy and the store port behind it (S1 decision,
//! F1 protocol).
//!
//! S1 measured that the commit is over 90 percent of a turn and that eighteen inputs at once miss
//! the 400 ms budget at one commit per input, so the owner commits once per drained batch: it runs
//! each input in serve order against in-memory state, writes one checkpoint for the batch, and
//! releases every input's record and projection after that write. `CommitPolicy` is the seam:
//! `PerInput` is a batch of one, `PerBatch` (the default) is cut by a time slice.
//!
//! The port is `CommitStore`: one writer, owned by the committer thread from `open` to drop. A
//! write is a compare-and-set against the `Parent` the caller last saw, and its outcome is
//! definite or the process ends (`committer`, `owner/save.rs`):
//!
//! - `Committed`: the new head is durable.
//! - `NotCommitted`: transient, and the head was never renamed (objects may have been written
//!   under their digest names, which is harmless); the inputs may retry.
//! - `Rejected`: the checkpoint can never be written; the same state fails again.
//! - `AuthorityLost`, `Corrupt`, `Indeterminate`: the store cannot say what is durable, so the
//!   owner faults and the host exits 70 or 69.
//!
//! Three implementations share one algorithm (`file`) over a `StoreFs`: `FileCommitStore` over
//! `RealFs`, `MemoryCommitStore` over `MemFs` and, in tests, the same store over a crash-simulating
//! filesystem. `ScriptedCommitStore` adds scripted outcomes to the memory store, for tests and the
//! `chaos` verb. PostgreSQL (#1841) will be a fourth adapter: `open` takes the owner epoch,
//! `commit` is one transaction with a compare-and-set on `(generation, manifest)` and the epoch,
//! and a lost acknowledgement is `Indeterminate`.

mod file;
mod format;
mod fs;
mod memory;
#[cfg(test)]
mod sim_fs;

#[cfg(test)]
pub(crate) mod conformance_tests;

#[cfg(test)]
mod world_tests;

use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroUsize;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::limits::{
    MAXIMUM_BATCH_INPUTS, MAXIMUM_CHECKPOINT_BYTES, MAXIMUM_SEGMENTS, batch_time_slice_ms,
};

pub use self::file::FileCommitStore;
pub use self::format::{Digest, ENGINE_SEGMENT, EncodeError, encode_engine};
pub use self::fs::{Durability, FsError, FsOp, IoKind, MemFs, RealFs, StoreFs};
pub use self::memory::{
    CommitRecord, MemoryCommitStore, MemoryDisk, ScriptControl, ScriptedCommit, ScriptedCommitStore,
};

/// How many inputs one commit covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitPolicy {
    /// One commit per input: a batch of one.
    PerInput,
    /// One commit per drained batch, cut after `time_slice_ms` or `maximum_inputs`.
    PerBatch {
        time_slice_ms: u64,
        maximum_inputs: NonZeroUsize,
    },
}

impl CommitPolicy {
    /// The default: per batch, with the large named bounds of `limits`.
    pub fn per_batch() -> Self {
        Self::PerBatch {
            time_slice_ms: batch_time_slice_ms(),
            maximum_inputs: NonZeroUsize::new(MAXIMUM_BATCH_INPUTS).unwrap_or(NonZeroUsize::MIN),
        }
    }

    /// The most inputs one batch serves before it commits.
    pub fn maximum_inputs(self) -> usize {
        match self {
            Self::PerInput => 1,
            Self::PerBatch { maximum_inputs, .. } => maximum_inputs.get(),
        }
    }

    /// How long a batch may keep serving inputs, or `None` when the count alone cuts it.
    pub fn time_slice_ms(self) -> Option<u64> {
        match self {
            Self::PerInput => None,
            Self::PerBatch { time_slice_ms, .. } => Some(time_slice_ms),
        }
    }

    /// The closed key of the policy (its serde name), as the log lines and records write it.
    pub fn key(self) -> &'static str {
        match self {
            Self::PerInput => "per_input",
            Self::PerBatch { .. } => "per_batch",
        }
    }
}

/// The identity of one commit attempt, one more than the last, whether or not that one wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CommitId(u64);

impl CommitId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }

    /// The next id, or `None` when the counter is spent.
    pub fn checked_next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }

    /// The next id; the last id repeats rather than wrap. A store refuses a repeat as
    /// `CheckpointError::CommitNotAfterParent`.
    pub fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// What a write is a compare-and-set against: the head the caller last saw made durable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "parent", rename_all = "snake_case")]
pub enum Parent {
    /// No head yet: the first commit of a fresh store, and only that.
    Empty,
    At {
        generation: u64,
        manifest: Digest,
    },
}

impl Parent {
    /// The generation of the head, 0 for an empty store.
    pub fn generation(self) -> u64 {
        match self {
            Self::Empty => 0,
            Self::At { generation, .. } => generation,
        }
    }
}

/// The named byte strings of one checkpoint, in name order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Segments(BTreeMap<String, Vec<u8>>);

impl Segments {
    /// A checkpoint of the engine alone.
    pub fn engine(bytes: Vec<u8>) -> Self {
        let mut segments = Self::default();
        segments.insert(ENGINE_SEGMENT, bytes);
        segments
    }

    /// Adds or replaces a segment. Names and counts are checked by `Checkpoint::validate`.
    pub fn insert(&mut self, name: impl Into<String>, bytes: Vec<u8>) {
        self.0.insert(name.into(), bytes);
    }

    /// The bytes of the segment `name`, if there is one.
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.0.get(name).map(Vec::as_slice)
    }

    /// The segments in name order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.0
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
    }

    /// How many segments there are.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The bytes of every segment together.
    pub fn total_bytes(&self) -> u64 {
        self.0.values().map(|bytes| bytes.len() as u64).sum()
    }
}

/// What a commit writes: the table state after a batch, as named segments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    commit: CommitId,
    inputs: usize,
    segments: Segments,
}

impl Checkpoint {
    /// A checkpoint of attempt `commit` covering `inputs` inputs. It is checked by `validate`,
    /// which every store runs before it writes.
    pub fn new(commit: CommitId, inputs: usize, segments: Segments) -> Self {
        Self {
            commit,
            inputs,
            segments,
        }
    }

    /// The id of this attempt.
    pub fn commit(&self) -> CommitId {
        self.commit
    }

    /// How many inputs the batch held.
    pub fn inputs(&self) -> usize {
        self.inputs
    }

    /// The named bytes to write.
    pub fn segments(&self) -> &Segments {
        &self.segments
    }

    /// Whether a store may write this: at most 64 segments of valid names and 256 MiB, an
    /// `engine` segment that decodes and carries the checkpoint's commit, and world segments (F2)
    /// that decode as the world document. A `Committed`
    /// checkpoint therefore always opens.
    pub fn validate(&self) -> Result<(), CheckpointError> {
        if self.segments.len() > MAXIMUM_SEGMENTS {
            return Err(CheckpointError::TooManySegments);
        }
        if self
            .segments
            .iter()
            .any(|(name, _)| !format::valid_segment_name(name))
        {
            return Err(CheckpointError::InvalidSegmentName);
        }
        if self.segments.total_bytes() > MAXIMUM_CHECKPOINT_BYTES {
            return Err(CheckpointError::TooLarge);
        }
        let engine = self
            .segments
            .get(ENGINE_SEGMENT)
            .ok_or(CheckpointError::MissingEngine)?;
        format::check_engine(engine, self.commit)?;
        crate::world::document::WorldDocument::from_segments(&self.segments)
            .map_err(|_| CheckpointError::WorldUndecodable)?;
        Ok(())
    }
}

/// Why a checkpoint can never be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointError {
    TooLarge,
    TooManySegments,
    InvalidSegmentName,
    MissingEngine,
    EngineUndecodable,
    /// The world document cannot be written as segments.
    WorldUnencodable,
    /// A `world_*` segment is not the shape this build reads.
    WorldUndecodable,
    /// The engine payload names another commit than the checkpoint.
    CommitMismatch,
    /// The commit id is not above the head's: ids only grow.
    CommitNotAfterParent,
    /// The generation or the commit counter is spent.
    CounterExhausted,
}

impl CheckpointError {
    /// The closed key of the refusal (its serde name), as the log lines and records write it.
    pub fn key(self) -> &'static str {
        match self {
            Self::TooLarge => "too_large",
            Self::TooManySegments => "too_many_segments",
            Self::InvalidSegmentName => "invalid_segment_name",
            Self::MissingEngine => "missing_engine",
            Self::EngineUndecodable => "engine_undecodable",
            Self::WorldUnencodable => "world_unencodable",
            Self::WorldUndecodable => "world_undecodable",
            Self::CommitMismatch => "commit_mismatch",
            Self::CommitNotAfterParent => "commit_not_after_parent",
            Self::CounterExhausted => "counter_exhausted",
        }
    }
}

impl fmt::Display for CheckpointError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the checkpoint cannot be written: {}",
            self.key()
        )
    }
}

impl std::error::Error for CheckpointError {}

/// Why a store step failed for a reason that may pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cause", rename_all = "snake_case")]
pub enum StoreCause {
    Io {
        kind: IoKind,
        op: FsOp,
    },
    /// The owner poisoned the write (it faulted) before the commit point.
    Poisoned,
}

impl StoreCause {
    /// The closed key of the cause (its serde name), as the log lines and records write it.
    pub fn key(self) -> &'static str {
        match self {
            Self::Io { .. } => "io",
            Self::Poisoned => "poisoned",
        }
    }
}

impl From<FsError> for StoreCause {
    fn from(error: FsError) -> Self {
        Self::Io {
            kind: error.kind,
            op: error.op,
        }
    }
}

impl fmt::Display for StoreCause {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { kind, op } => {
                write!(formatter, "{} failed: {}", op.key(), kind.key())
            }
            Self::Poisoned => formatter.write_str("the write was poisoned"),
        }
    }
}

/// What is wrong with what the store holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorruptCause {
    HeadMissing,
    HeadMalformed,
    ManifestMissing,
    ManifestMalformed,
    DigestMismatch,
    SegmentMissing,
    GenerationMismatch,
    CommitMismatch,
    PinsMalformed,
    PinTargetMissing,
    PinsWithoutHead,
    Checkpoint(CheckpointError),
}

impl CorruptCause {
    /// The closed key of the damage (its serde name), as the log lines and records write it.
    pub fn key(self) -> &'static str {
        match self {
            Self::HeadMissing => "head_missing",
            Self::HeadMalformed => "head_malformed",
            Self::ManifestMissing => "manifest_missing",
            Self::ManifestMalformed => "manifest_malformed",
            Self::DigestMismatch => "digest_mismatch",
            Self::SegmentMissing => "segment_missing",
            Self::GenerationMismatch => "generation_mismatch",
            Self::CommitMismatch => "commit_mismatch",
            Self::PinsMalformed => "pins_malformed",
            Self::PinTargetMissing => "pin_target_missing",
            Self::PinsWithoutHead => "pins_without_head",
            Self::Checkpoint(_) => "checkpoint",
        }
    }
}

/// The step of a commit after which an error leaves its outcome unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitStep {
    /// Reading the head to compare it with `expected` failed.
    CheckHead,
    /// The rename of the head failed.
    Rename,
    /// Making the renamed head durable failed.
    SyncHead,
}

impl CommitStep {
    /// The step's closed key (`check_head`, `rename`, `sync_head`), as the fault record writes it.
    pub fn key(self) -> &'static str {
        match self {
            Self::CheckHead => "check_head",
            Self::Rename => "rename",
            Self::SyncHead => "sync_head",
        }
    }
}

/// What `CommitStore::commit` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitOutcome {
    /// The new head is durable.
    Committed { generation: u64, manifest: Digest },
    /// Transient: the head was never renamed; the inputs may retry.
    NotCommitted { cause: StoreCause },
    /// Permanent: the same state fails again.
    Rejected { cause: CheckpointError },
    /// The durable head is a well-formed head that is not `expected` (`None` when the store
    /// itself knows a different head than the caller).
    AuthorityLost { found: Option<Parent> },
    /// The head the commit-point check found is missing, malformed or unsupported.
    Corrupt { cause: CorruptCause },
    /// The commit-point check could not read the head, or the rename or its sync failed.
    Indeterminate { step: CommitStep, cause: StoreCause },
}

impl CommitOutcome {
    /// The outcome's closed key (`committed`, `not_committed`, `rejected`, `authority_lost`,
    /// `corrupt`, `indeterminate`), as the audit line writes it.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Committed { .. } => "committed",
            Self::NotCommitted { .. } => "not_committed",
            Self::Rejected { .. } => "rejected",
            Self::AuthorityLost { .. } => "authority_lost",
            Self::Corrupt { .. } => "corrupt",
            Self::Indeterminate { .. } => "indeterminate",
        }
    }
}

/// Why a pin was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinCause {
    /// The generation is neither the head nor a retained ancestor that verifies.
    NotRetained,
    /// The store already holds `MAXIMUM_PINS` pins.
    Capacity,
    /// The generation is retained, but what the store holds for it is missing or wrong.
    Corrupt,
}

/// What `CommitStore::pin` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinOutcome {
    /// The pins file at `version` is durable.
    Done {
        version: u64,
    },
    /// The generation is already pinned (or, to unpin, not pinned).
    Unchanged,
    Refused {
        cause: PinCause,
    },
    /// Transient: the pins file was not renamed.
    NotDone {
        cause: StoreCause,
    },
    AuthorityLost,
    /// The rename of the pins file or its sync failed.
    Indeterminate {
        cause: StoreCause,
    },
}

/// What a sweep did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SweepReport {
    /// Files removed.
    pub deleted: usize,
    /// Files kept because the head, its retained ancestors or a pin names them.
    pub kept: usize,
    /// More names exist than one pass lists; the next passes go on from where this one stopped,
    /// whatever it could not remove.
    pub more: bool,
    /// The generations of pins released because they aged out, and the pins file's version after
    /// that release.
    pub expired_pins: Vec<u64>,
    pub pins_version: Option<u64>,
    /// The first removal or directory sync that failed; the rest of the pass still ran, and
    /// every other field is complete.
    pub failure: Option<StoreCause>,
    /// Why the ancestor walk stopped early, when it did.
    pub chain_cut: Option<CorruptCause>,
}

/// What `CommitStore::sweep` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SweepOutcome {
    Swept(SweepReport),
    /// A read, remove or sync failed; nothing the head, a retained ancestor or a pin names was
    /// touched, and the next sweep may succeed.
    Failed {
        cause: StoreCause,
    },
    /// Another owner holds the table. The report is what the sweep had done by then, so a pin it
    /// had already released durably is still reported.
    AuthorityLost(SweepReport),
    /// The release of an aged-out pin may or may not have landed; the pins are in doubt, so the
    /// store ends (at open, the open fails; later, the owner faults).
    Indeterminate {
        cause: StoreCause,
    },
}

/// Why `open` or `load` failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "restore", rename_all = "snake_case")]
pub enum RestoreError {
    /// Another owner holds the store.
    Locked,
    Corrupt {
        cause: CorruptCause,
    },
    /// A file is of a format this build does not read.
    Unsupported {
        format: u32,
    },
    Unavailable {
        cause: StoreCause,
    },
    /// `load` names a generation that is neither the head, a retained ancestor nor a pin.
    NotRetained {
        generation: u64,
    },
    /// What the store holds changed under the lock: another owner exists.
    AuthorityLost,
}

impl RestoreError {
    /// The closed key of the refusal (its serde name), as the log lines and records write it.
    pub fn key(self) -> &'static str {
        match self {
            Self::Locked => "locked",
            Self::Corrupt { .. } => "corrupt",
            Self::Unsupported { .. } => "unsupported",
            Self::Unavailable { .. } => "unavailable",
            Self::NotRetained { .. } => "not_retained",
            Self::AuthorityLost => "authority_lost",
        }
    }
}

impl fmt::Display for RestoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Locked => formatter.write_str("another process holds the store"),
            Self::Corrupt { cause } => write!(formatter, "the store is corrupt: {}", cause.key()),
            Self::Unsupported { format } => {
                write!(
                    formatter,
                    "the store is of format {format}, which this build does not read"
                )
            }
            Self::Unavailable { cause } => write!(formatter, "the store is unavailable: {cause}"),
            Self::NotRetained { generation } => {
                write!(formatter, "generation {generation} is not retained")
            }
            Self::AuthorityLost => formatter.write_str("the store changed under its lock"),
        }
    }
}

impl std::error::Error for RestoreError {}

/// A head as `open` and `load` hand it back: the generation's segments, verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    pub generation: u64,
    pub commit: CommitId,
    pub manifest: Digest,
    pub segments: Segments,
}

impl Head {
    /// The parent a successor of this head expects.
    pub fn parent(&self) -> Parent {
        Parent::At {
            generation: self.generation,
            manifest: self.manifest,
        }
    }
}

/// What a store held when it opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenOutcome {
    /// Nothing was ever committed: the first commit expects `Parent::Empty`.
    Empty,
    At(Head),
}

/// What `CommitStore::open` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    pub outcome: OpenOutcome,
    pub durability: Durability,
    /// The sweep that ended the open. An ordinary failure of it is reported here and the open
    /// succeeds; `AuthorityLost` and `Indeterminate` fail the open.
    pub sweep: SweepOutcome,
}

impl Opened {
    /// The parent the first commit of this store expects.
    pub fn parent(&self) -> Parent {
        match &self.outcome {
            OpenOutcome::Empty => Parent::Empty,
            OpenOutcome::At(head) => head.parent(),
        }
    }
}

/// The place checkpoints are written. One owner, on one thread, from `open` to drop: a store is
/// never shared, and every write is a compare-and-set against what it made durable.
pub trait CommitStore: Send {
    /// Takes the lock (or the owner epoch), recovers what is durable, verifies it, makes it
    /// durable if it was only visible, and sweeps. Nothing named by the head, its retained
    /// ancestors or a pin is deleted before the recovered head and pins are durable.
    fn open(&mut self) -> Result<Opened, RestoreError>;

    /// Writes `checkpoint` as the child of `expected`. `poison` is checked at the commit point:
    /// once set, the write fails `NotCommitted { Poisoned }` unless it already passed that point.
    /// `remaining` is how long the caller will wait; a store with its own timeout uses it, the
    /// file store ignores it (the owner's fault deadline covers an `fsync`).
    fn commit(
        &mut self,
        checkpoint: &Checkpoint,
        expected: Parent,
        poison: &AtomicBool,
        remaining: Duration,
    ) -> CommitOutcome;

    /// Pins or unpins `generation`: a pinned generation survives retention until unpinned. To pin,
    /// it must be the head or a retained ancestor that verifies; to unpin, only the pin set is
    /// consulted, so an aged-out pin can always be released.
    fn pin(&mut self, generation: u64, pinned: bool) -> PinOutcome;

    /// The verified segments of `generation`, which must be the head, a retained ancestor or a
    /// pin (`NotRetained` otherwise); a retained generation whose files are missing or wrong is
    /// `Corrupt`, an unreadable one `Unavailable`.
    fn load(&mut self, generation: u64) -> Result<Head, RestoreError>;

    /// Releases pins older than `MAXIMUM_PIN_AGE_GENERATIONS`, then removes every file that the
    /// head, its retained ancestors and the pins do not name, and the temporaries of the
    /// directory. It runs between jobs, never during a write.
    fn sweep(&mut self) -> SweepOutcome;
}
