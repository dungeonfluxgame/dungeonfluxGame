//! The committer thread: the one place a store is touched.
//!
//! A store is owned by one thread from `open` to drop (the file store holds its lock that long),
//! so the thread is the store's owner and the table's owner never calls it. `OpenedStore::open`
//! spawns the thread, which opens the store and then serves jobs; the table's owner `hand`s a
//! commit job and `poll`s its ticket from its own loop, so the owner thread never blocks on a
//! write and a read or a fence update is served while one is out (F1).
//!
//! A job is answered once. Between jobs the thread maintains the store: a sweep after a failed
//! or rejected commit and every `SWEEP_EVERY_COMMITS`, whose outcome reaches the owner as a
//! `StoreEvent` to record. After a terminal answer (`AuthorityLost`, `Corrupt`, `Indeterminate`,
//! a poisoned write, a terminal pin outcome) the thread answers, drops the store and ends: no
//! sweep or other call follows. A panic of the store is caught, flagged and ends the thread, so
//! the owner tells it from a dropped answer.
//!
//! The thread is never abandoned silently: `close` drops the job sender and joins within
//! `COMMITTER_JOIN_MS`; a thread still inside a write then lives until the process ends, and only
//! a joined close releases the store's lock in-process.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{
    Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError, sync_channel,
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::commit::{
    Checkpoint, CheckpointError, CommitId, CommitOutcome, CommitStore, Opened, Parent, PinOutcome,
    RestoreError, Segments, StoreCause, SweepOutcome, SweepReport, encode_engine,
};
use super::limits::{COMMITTER_JOIN_MS, SWEEP_EVERY_COMMITS};
use super::report::CheckpointDocument;
use super::setup::EngineStartError;
use crate::world::document::WorldDocument;

/// A monotonic clock for storage deadlines, apart from the game's clock (which a dev table may
/// freeze or move by hand).
pub trait StorageClock: Send + Sync {
    /// Milliseconds since an arbitrary fixed origin; never goes back.
    fn now_ms(&self) -> u64;
}

/// The real monotonic clock.
#[derive(Debug)]
pub struct SystemStorageClock {
    origin: Instant,
}

impl Default for SystemStorageClock {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl StorageClock for SystemStorageClock {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// A clock a test moves by hand.
#[cfg(test)]
#[derive(Debug, Default)]
pub struct ManualStorageClock {
    now_ms: std::sync::atomic::AtomicU64,
}

#[cfg(test)]
impl ManualStorageClock {
    pub fn advance(&self, milliseconds: u64) {
        self.now_ms.fetch_add(milliseconds, Ordering::SeqCst);
    }
}

#[cfg(test)]
impl StorageClock for ManualStorageClock {
    fn now_ms(&self) -> u64 {
        self.now_ms.load(Ordering::SeqCst)
    }
}

/// What a store does between jobs that the owner records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreEvent {
    Swept(SweepReport),
    SweepFailed(StoreCause),
    /// A sweep found another owner: the store has ended and the owner must fault (exit 70).
    AuthorityLost,
    /// A sweep left the pins in doubt: the store has ended and the owner must fault (exit 69).
    Indeterminate(StoreCause),
    /// The store panicked between jobs (in a sweep): the store has ended and the owner must fault
    /// (exit 69).
    Panicked,
}

/// The answer to one job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// A commit's outcome and the size of the engine segment it wrote.
    Commit {
        outcome: CommitOutcome,
        bytes: usize,
    },
    Pin(PinOutcome),
}

/// One commit to write: the owner has built the document, the thread serializes it.
pub struct CommitJob {
    pub commit: CommitId,
    pub inputs: usize,
    pub document: Box<CheckpointDocument>,
    /// The world document the checkpoint carries beside the engine's own segment (F2).
    pub(crate) world: Arc<WorldDocument>,
    pub expected: Parent,
    pub remaining: Duration,
}

enum Request {
    Commit(CommitJob),
    Pin { generation: u64, pinned: bool },
}

struct Job {
    request: Request,
    poison: Arc<AtomicBool>,
    reply: SyncSender<Answer>,
    wake: SyncSender<()>,
}

/// What `Committer::poll` finds.
#[derive(Debug, PartialEq, Eq)]
pub enum Polled {
    /// The write is still out.
    Pending,
    Ready(Answer),
    /// The thread ended without answering: it panicked (`panicked`) or the answer was dropped.
    Lost {
        panicked: bool,
    },
}

/// The `sweep_end` value for a panic.
const PANICKED_END: u8 = 3;

/// How a sweep ended the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SweepEnd {
    /// Another owner holds the table.
    AuthorityLost,
    /// The pins are in doubt.
    Indeterminate,
    /// The store panicked.
    Panicked,
}

/// A write in flight: its answer, and the flag the owner sets to cancel it before its commit
/// point.
pub struct Ticket {
    answer: Receiver<Answer>,
    poison: Arc<AtomicBool>,
}

impl Ticket {
    /// Sets the poison flag: a write that has not passed its commit point will not.
    pub fn poison(&self) {
        self.poison.store(true, Ordering::Release);
    }
}

/// The job could not be handed to the thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandError;

impl std::fmt::Display for HandError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the committer thread did not take the job")
    }
}

impl std::error::Error for HandError {}

/// Runs a store's jobs off the owner thread.
pub struct Committer {
    jobs: Option<SyncSender<Job>>,
    thread: Option<JoinHandle<()>>,
    done: Receiver<()>,
    panicked: Arc<AtomicBool>,
    sweep_end: Arc<AtomicU8>,
    events: Receiver<(u64, StoreEvent)>,
}

impl Committer {
    fn start(
        mut store: Box<dyn CommitStore>,
        opened: SyncSender<Result<Opened, RestoreError>>,
    ) -> Result<Self, EngineStartError> {
        let (jobs, received) = sync_channel::<Job>(1);
        let (done_sender, done) = sync_channel::<()>(1);
        let (events_sender, events) = sync_channel::<(u64, StoreEvent)>(1_024);
        let panicked = Arc::new(AtomicBool::new(false));
        let thread_panicked = Arc::clone(&panicked);
        let sweep_end = Arc::new(AtomicU8::new(0));
        let thread_sweep_end = Arc::clone(&sweep_end);
        let thread = std::thread::Builder::new()
            .name("df-table-committer".to_owned())
            .spawn(move || {
                let outcome = catch_unwind(AssertUnwindSafe(|| {
                    serve(
                        store.as_mut(),
                        opened,
                        &received,
                        &events_sender,
                        &thread_panicked,
                        &thread_sweep_end,
                    );
                }));
                // The adapter's own teardown can panic too: it is the same end, never a clean one.
                let dropped = catch_unwind(AssertUnwindSafe(|| drop(store)));
                if outcome.is_err() || dropped.is_err() {
                    thread_panicked.store(true, Ordering::Release);
                    // A panic outside a job (the open, the thread's own bookkeeping) is the same
                    // end as one in a sweep: the owner reads it at its next turn and at shutdown.
                    let _ = thread_sweep_end.compare_exchange(
                        0,
                        PANICKED_END,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    );
                }
                // The closer may have stopped waiting; there is nobody left to tell.
                let _ = done_sender.try_send(());
            })
            .map_err(|error| EngineStartError::Thread(error.kind()))?;
        Ok(Self {
            jobs: Some(jobs),
            thread: Some(thread),
            done,
            panicked,
            sweep_end,
            events,
        })
    }

    fn hand_request(&self, request: Request, wake: &SyncSender<()>) -> Result<Ticket, HandError> {
        let (reply, answer) = sync_channel(1);
        let poison = Arc::new(AtomicBool::new(false));
        let job = Job {
            request,
            poison: Arc::clone(&poison),
            reply,
            wake: wake.clone(),
        };
        let jobs = self.jobs.as_ref().ok_or(HandError)?;
        match jobs.try_send(job) {
            Ok(()) => Ok(Ticket { answer, poison }),
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => Err(HandError),
        }
    }

    /// Hands a commit to the thread; `wake` is signalled when it is answered.
    pub fn hand(&self, job: CommitJob, wake: &SyncSender<()>) -> Result<Ticket, HandError> {
        self.hand_request(Request::Commit(job), wake)
    }

    /// Hands a pin or unpin to the thread, awaited the same way as a commit.
    pub fn hand_pin(
        &self,
        generation: u64,
        pinned: bool,
        wake: &SyncSender<()>,
    ) -> Result<Ticket, HandError> {
        self.hand_request(Request::Pin { generation, pinned }, wake)
    }

    /// The ticket's answer if it has come.
    pub fn poll(&self, ticket: &Ticket) -> Polled {
        match ticket.answer.try_recv() {
            Ok(answer) => Polled::Ready(answer),
            Err(TryRecvError::Empty) => Polled::Pending,
            Err(TryRecvError::Disconnected) => Polled::Lost {
                panicked: self.panicked.load(Ordering::Acquire),
            },
        }
    }

    /// How a sweep ended the store, if one did: the thread is gone and a job that waited behind
    /// it will never be answered, so the owner reads the reason here and not from the job.
    pub fn sweep_end(&self) -> Option<SweepEnd> {
        match self.sweep_end.load(Ordering::Acquire) {
            1 => Some(SweepEnd::AuthorityLost),
            2 => Some(SweepEnd::Indeterminate),
            PANICKED_END => Some(SweepEnd::Panicked),
            _ => None,
        }
    }

    /// The next thing the store did between jobs, with the generation of the head it was done at.
    pub fn next_event(&self) -> Option<(u64, StoreEvent)> {
        self.events.try_recv().ok()
    }

    /// Whether the thread panicked: in a job, a sweep, or outside either.
    pub fn panicked(&self) -> bool {
        self.panicked.load(Ordering::Acquire)
    }

    /// Drops the job sender and joins the thread within `COMMITTER_JOIN_MS`; `false` when the
    /// thread did not end in that time. A thread still in a write or a sweep is left to the
    /// process's end, and the lock it holds with it.
    pub fn close(&mut self) -> bool {
        self.jobs.take();
        let ended = matches!(
            self.done
                .recv_timeout(Duration::from_millis(COMMITTER_JOIN_MS)),
            Ok(()) | Err(RecvTimeoutError::Disconnected)
        );
        if ended && let Some(thread) = self.thread.take() {
            // The thread has finished its closure; a join only collects it.
            if thread.join().is_err() {
                self.panicked.store(true, Ordering::Release);
            }
        }
        ended
    }
}

/// A store opened on its thread, ready to be handed to the engine.
pub struct OpenedStore {
    committer: Committer,
    opened: Opened,
    clock: Arc<dyn StorageClock>,
    open_ms: u64,
}

impl OpenedStore {
    /// Starts the committer thread, which opens `store`; waits at most `wait` for that.
    pub fn open(store: Box<dyn CommitStore>, wait: Duration) -> Result<Self, EngineStartError> {
        let started = Instant::now();
        let (opened_sender, opened_receiver) = sync_channel(1);
        let committer = Committer::start(store, opened_sender)?;
        match opened_receiver.recv_timeout(wait) {
            Ok(Ok(opened)) => Ok(Self {
                committer,
                opened,
                clock: Arc::new(SystemStorageClock::default()),
                open_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            }),
            Ok(Err(error)) => Err(EngineStartError::Store(error)),
            Err(RecvTimeoutError::Timeout) => {
                Err(EngineStartError::Store(RestoreError::Unavailable {
                    cause: StoreCause::Io {
                        kind: super::commit::IoKind::TimedOut,
                        op: super::commit::FsOp::OpenLock,
                    },
                }))
            }
            Err(RecvTimeoutError::Disconnected) => {
                Err(EngineStartError::Store(RestoreError::Unavailable {
                    cause: StoreCause::Poisoned,
                }))
            }
        }
    }

    /// A store whose clock is `clock`, for tests that move time by hand.
    pub fn with_clock(mut self, clock: Arc<dyn StorageClock>) -> Self {
        self.clock = clock;
        self
    }

    /// What `open` found.
    pub fn opened(&self) -> &Opened {
        &self.opened
    }

    /// How long `open` took.
    pub fn open_ms(&self) -> u64 {
        self.open_ms
    }

    pub(super) fn into_parts(self) -> (Committer, Opened, Arc<dyn StorageClock>) {
        (self.committer, self.opened, self.clock)
    }
}

impl Drop for Committer {
    fn drop(&mut self) {
        // Closing the sender ends the thread once its write, if any, returns; joining here could
        // hold a runtime worker for as long as that write.
        self.jobs.take();
    }
}

/// The thread's work: open, answer, maintain, until the store ends or the sender closes.
fn serve(
    store: &mut dyn CommitStore,
    opened: SyncSender<Result<Opened, RestoreError>>,
    jobs: &Receiver<Job>,
    events: &SyncSender<(u64, StoreEvent)>,
    panicked: &AtomicBool,
    sweep_end: &AtomicU8,
) {
    let answer = store.open();
    let failed = answer.is_err();
    let mut generation = answer
        .as_ref()
        .map_or(0, |opened| opened.parent().generation());
    // The caller may have stopped waiting; then nobody wants the store.
    if opened.send(answer).is_err() || failed {
        return;
    }
    let mut commits_since_sweep = 0_u64;
    for job in jobs {
        let Job {
            request,
            poison,
            reply,
            wake,
        } = job;
        let work = catch_unwind(AssertUnwindSafe(|| match request {
            Request::Commit(job) => run_commit(store, job, &poison),
            Request::Pin { generation, pinned } => {
                let outcome = store.pin(generation, pinned);
                let terminal = matches!(
                    outcome,
                    PinOutcome::AuthorityLost | PinOutcome::Indeterminate { .. }
                );
                (Answer::Pin(outcome), terminal, false)
            }
        }));
        let Ok((answer, terminal, sweep_now)) = work else {
            // The flag is set before the reply sender is dropped, so the owner that sees the
            // answer gone also sees why.
            panicked.store(true, Ordering::Release);
            return;
        };
        let committed = matches!(
            &answer,
            Answer::Commit {
                outcome: CommitOutcome::Committed { .. },
                ..
            }
        );
        if let Answer::Commit {
            outcome: CommitOutcome::Committed {
                generation: landed, ..
            },
            ..
        } = &answer
        {
            generation = *landed;
        }
        // The owner may have faulted and gone; the store still ends as its answer says.
        let _ = reply.send(answer);
        let _ = wake.try_send(());
        #[cfg(test)]
        answered::note();
        if terminal {
            return;
        }
        commits_since_sweep += u64::from(committed);
        if sweep_now || commits_since_sweep >= SWEEP_EVERY_COMMITS {
            commits_since_sweep = 0;
            let swept = catch_unwind(AssertUnwindSafe(|| store.sweep()));
            let Ok(swept) = swept else {
                // No job is waiting that could carry the flag, so the event and the wake are how
                // the owner learns the writer is gone.
                panicked.store(true, Ordering::Release);
                sweep_end.store(PANICKED_END, Ordering::Release);
                let _ = events.send((generation, StoreEvent::Panicked));
                let _ = wake.try_send(());
                return;
            };
            match swept {
                SweepOutcome::Swept(report) => {
                    let _ = events.send((generation, StoreEvent::Swept(report)));
                }
                SweepOutcome::Failed { cause } => {
                    let _ = events.send((generation, StoreEvent::SweepFailed(cause)));
                }
                SweepOutcome::AuthorityLost(report) => {
                    sweep_end.store(1, Ordering::Release);
                    // What the sweep had done before it found the other owner (a pin it released
                    // durably) is recorded before the end.
                    if !report.expired_pins.is_empty() {
                        let _ = events.send((generation, StoreEvent::Swept(report)));
                    }
                    let _ = events.send((generation, StoreEvent::AuthorityLost));
                    let _ = wake.try_send(());
                    return;
                }
                SweepOutcome::Indeterminate { cause } => {
                    sweep_end.store(2, Ordering::Release);
                    let _ = events.send((generation, StoreEvent::Indeterminate(cause)));
                    let _ = wake.try_send(());
                    return;
                }
            }
        }
    }
}

/// Serializes and writes one commit; returns the answer, whether the store ends after it, and
/// whether a sweep follows.
fn run_commit(
    store: &mut dyn CommitStore,
    job: CommitJob,
    poison: &AtomicBool,
) -> (Answer, bool, bool) {
    let encoded = encode_engine(job.commit, &job.document).map_err(|_| ());
    let world = job.world.segments().map_err(|_| ());
    let (outcome, bytes) = match (encoded, world) {
        (Err(()), _) => (
            CommitOutcome::Rejected {
                cause: CheckpointError::EngineUndecodable,
            },
            0,
        ),
        (Ok(_), Err(())) => (
            CommitOutcome::Rejected {
                cause: CheckpointError::WorldUnencodable,
            },
            0,
        ),
        (Ok(bytes), Ok(world)) => {
            let length = bytes.len();
            let mut segments = Segments::engine(bytes);
            for (name, bytes) in world {
                segments.insert(name, bytes.to_vec());
            }
            let checkpoint = Checkpoint::new(job.commit, job.inputs, segments);
            (
                store.commit(&checkpoint, job.expected, poison, job.remaining),
                length,
            )
        }
    };
    let terminal = matches!(
        outcome,
        CommitOutcome::AuthorityLost { .. }
            | CommitOutcome::Corrupt { .. }
            | CommitOutcome::Indeterminate { .. }
            | CommitOutcome::NotCommitted {
                cause: StoreCause::Poisoned
            }
    );
    let sweep_now = matches!(
        outcome,
        CommitOutcome::Rejected { .. }
            | CommitOutcome::NotCommitted {
                cause: StoreCause::Io { .. }
            }
    );
    (Answer::Commit { outcome, bytes }, terminal, sweep_now)
}

/// What a test reads to know that a job's answer is on its ticket and its wake sent: the count of
/// answers each committer thread has handed back, by thread.
#[cfg(test)]
pub(crate) mod answered {
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex, PoisonError};
    use std::thread::ThreadId;

    static COUNTS: LazyLock<Mutex<HashMap<ThreadId, usize>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    /// The calling thread handed one more answer back.
    pub(super) fn note() {
        *COUNTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(std::thread::current().id())
            .or_default() += 1;
    }

    /// How many answers `thread` has handed back.
    pub(crate) fn count(thread: ThreadId) -> usize {
        COUNTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&thread)
            .copied()
            .unwrap_or(0)
    }
}
