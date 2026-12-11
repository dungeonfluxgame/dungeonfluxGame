//! Every bound and timing value of the owner actor, in one place.
//!
//! The owner's rule is that there are no small invented caps: a bound is either stated by the plan
//! (and cited) or a very large named constant to be scoped down when a measurement says so (owner,
//! 2026-11-02). The lane caps of the queue itself are `df_table::owner_queue::QueueLimits`.

use std::time::Duration;

/// Commands that may wait for the owner thread before a caller is told it is busy. The mailbox is
/// the owner's inbox from the routes; the owner queue behind it holds the inputs. A caller that
/// finds it full is refused with a typed error and retries. Deliberately large.
pub const COMMAND_MAILBOX_CAPACITY: usize = 65_536;

/// Most turn reports kept for `queue show`; the oldest are forgotten first. Deliberately huge.
pub const MAXIMUM_RECENT_TURNS: usize = 100_000;
/// Most submissions (admitted or refused) kept for `queue show`; the oldest are forgotten first.
pub const MAXIMUM_RECENT_SUBMISSIONS: usize = 100_000;
/// Most turn or submission lines one `queue show` answer carries.
pub const MAXIMUM_LINES_PER_ANSWER: usize = 10_000;
/// Most broker ledger entries one `broker ledger` answer carries.
pub const MAXIMUM_LEDGER_ENTRIES_PER_ANSWER: usize = 10_000;
/// Most commit records a store remembers; the oldest are forgotten first. Deliberately huge;
/// scope it down later (owner, 2026-11-02).
pub const MAXIMUM_COMMIT_RECORDS: usize = 1_000_000;

/// Seats the dev engine joins to the owner queue at start (the authenticated session's members,
/// 1 to this number). The lobby then seats them at the table.
pub const DEV_SEAT_COUNT: u64 = 6;

/// The most inputs one commit may cover. Deliberately unbounded by count (S1 decision, 2026-11-02):
/// a batch is cut by the time slice, not by a number.
pub const MAXIMUM_BATCH_INPUTS: usize = usize::MAX;
/// The time slice that cuts a batch, in milliseconds: the owner stops collecting inputs into one
/// commit after this long. Deliberately large (five seconds), so a burst is one commit and not
/// several; to be tuned from measurement (S1 decision, owner 2026-11-02).
pub const BATCH_TIME_SLICE_MS: u64 = 5_000;
/// The variable that sets the batch time slice, in whole milliseconds, for dev work.
pub const BATCH_TIME_SLICE_VARIABLE: &str = "DF_ENGINE_BATCH_SLICE_MS";

/// The time slice that cuts a batch: `DF_ENGINE_BATCH_SLICE_MS` when a number, else the default.
pub fn batch_time_slice_ms() -> u64 {
    crate::environment::text(BATCH_TIME_SLICE_VARIABLE)
        .and_then(|value| value.parse().ok())
        .unwrap_or(BATCH_TIME_SLICE_MS)
}

/// How long a write may run before the owner records `commit.alarm` and refuses new mutations
/// retryable `StoreUnavailable` (`commit_alarm_ms`, F1), in milliseconds. Above the fsync stalls S1
/// measured.
pub const DEFAULT_COMMIT_ALARM_MS: u64 = 10_000;
/// How long a write may run before the host treats its outcome as unknown and exits 69
/// (`commit_fault_ms`, F1), in milliseconds. Under the placement `owner_lease` of 300 seconds.
pub const DEFAULT_COMMIT_FAULT_MS: u64 = 120_000;
/// How long after a failed commit the owner refuses new input `table_busy` and starts no batch,
/// in milliseconds, so the queue does not pile up behind a stalled store (S1 decision).
pub const DEFAULT_COMMIT_BACKOFF_MS: u64 = 1_000;

/// How long the owner thread waits for a command before it ticks the broker and its watchdog.
pub const IDLE_TICK: Duration = Duration::from_millis(50);

/// The latency of a fake text call in the dev engine's broker, in milliseconds.
pub const DEV_TEXT_LATENCY_MS: u64 = 400;
/// The latency of a fake image call in the dev engine's broker, in milliseconds.
pub const DEV_IMAGE_LATENCY_MS: u64 = 2_000;

/// How long a call whose owner went away waits to learn why (a panic of the owner thread says so
/// within moments), before it reports only that the owner is gone.
pub const LOST_ANSWER_WAIT: Duration = Duration::from_secs(5);

/// Most bytes of one checkpoint, all segments together.
pub const MAXIMUM_CHECKPOINT_BYTES: u64 = 256 * 1024 * 1024;
/// Most segments of one checkpoint.
pub const MAXIMUM_SEGMENTS: usize = 64;
/// Longest segment name.
pub const MAXIMUM_SEGMENT_NAME_BYTES: usize = 64;
/// Largest `head` or `pins` file the store reads.
pub const MAXIMUM_HEAD_BYTES: u64 = 4 * 1024;
/// Largest manifest the store reads.
pub const MAXIMUM_MANIFEST_BYTES: u64 = 64 * 1024;
/// Most heads kept besides pins: the head and the ancestors reachable by `parent`.
pub const MAXIMUM_RETAINED_HEADS: usize = 16;
/// Most pins a store holds.
pub const MAXIMUM_PINS: usize = 4;
/// A pin older than this many generations is released by the next sweep.
pub const MAXIMUM_PIN_AGE_GENERATIONS: u64 = 10_000;
/// Most names one sweep pass lists in one directory; more wait for the next pass.
pub const MAXIMUM_LISTED_ENTRIES: usize = 100_000;
/// A sweep runs after this many commits.
pub const SWEEP_EVERY_COMMITS: u64 = 16;

/// Most entries (counters, holds, revocations, departures) the fence state keeps; an update that
/// would add one more is refused `Stalled`.
pub const MAXIMUM_FENCE_ENTRIES: usize = 1_024;
/// Most fence updates one pass over the control lane applies before the owner looks at its
/// deadlines again.
pub const FENCE_UPDATES_PER_PASS: usize = 64;

/// Most keys of one fence claim.
pub const MAXIMUM_CLAIM_KEYS: usize = 256;
/// Most holds of one fence claim.
pub const MAXIMUM_CLAIM_HOLDS: usize = 16;
/// Most work items parked behind a hold, and their bytes together.
pub const MAXIMUM_PARKED: usize = 256;
pub const MAXIMUM_PARKED_BYTES: usize = 64 * 1024 * 1024;

/// Capacity of the control lane; the read and mutation lanes use `COMMAND_MAILBOX_CAPACITY`.
pub const CONTROL_CHANNEL_CAPACITY: usize = 1_024;
/// Most reads the owner answers before it looks at the next kind of work.
pub const READS_PER_TURN: usize = 64;
/// How often the owner looks again while a write is out, when nothing wakes it.
pub const WRITING_TICK: Duration = Duration::from_millis(5);

/// How long the host waits for the store to open before it exits 73.
pub const STORE_OPEN_DEADLINE_MS: u64 = 120_000;
/// How long `Committer::close` waits for the thread to end.
pub const COMMITTER_JOIN_MS: u64 = 5_000;
/// How long the host waits after recording a fatal store line before it exits.
pub const FAULT_FLUSH_MS: u64 = 1_000;

/// Minimum milliseconds before an unchanged `(audience, revision, bytes)` `ENGINE wire_view`
/// audit line is emitted again; any revision or byte-length change logs immediately.
pub const WIRE_VIEW_UNCHANGED_THROTTLE_MS: u64 = 60_000;
/// Most distinct audiences remembered for `wire_view` audit throttling; the oldest entry is
/// evicted first.
pub const MAXIMUM_TRACKED_WIRE_VIEWS: usize = 64;
