//! The owner actor: one dedicated thread that owns the table's queue, machines and committed state.
//!
//! All mutable state of the table lives in `Owner` and is touched only by its thread; routes and
//! the command line reach it through three bounded lanes and wait for a one-shot answer, so the
//! owner thread never holds a lock a request thread can block on and never awaits (the host owns
//! every `.await`; the owner thread owns none). The lanes are `Control` (fence updates), `Read`
//! (commands that only read the published world, now also `History`, `Trace` and `Receipt`) and
//! `Mutation` (everything else); a capacity-one `wake` channel tells the thread that any lane has
//! something, and the committer wakes it too when a write is answered.
//!
//! `Serving` order, one turn: fence updates, reads (`READS_PER_TURN`), parked work that is ready,
//! the carried mutation and the mutation lane in arrival order, then a queue batch. `keep_house`
//! (reap leases, pump the broker, queue the settled resource requests) runs only here. A read
//! therefore waits at most one owner step.
//!
//! Serving is group commit (S1 decision, see `commit`): when a submit arrives and the owner is
//! serving, it takes every submit already waiting in the mutation lane (up to the policy's time
//! slice and count), admits them all, serves them in the queue's order against a copy of the
//! published world, writes ONE checkpoint, and only then answers each submit with its own turn
//! reports, which carry that commit's id. While the write is out the owner is in `Writing`
//! (`wait`): it serves fence updates and reads and nothing else, so a hold applies at once and the
//! reads never wait on the disk; past the alarm it refuses new mutations `StoreUnavailable`
//! without admitting them. A write the store did not take (`NotCommitted`) fails the whole batch:
//! the copy is dropped, the operation ids are released so the same ids may be sent again, and the
//! owner refuses new input `table_busy` for a backoff. A write whose outcome is unknown ends the
//! owner in a fault, and the host exits.
//!
//! What it never does: block on a store (the committer thread owns it), spawn work, read the
//! system clock (the `Clock` and `StorageClock` ports do), or draw a die (the `Dice` port does).
//! Every dev call is audited where it is handled, as one `EngineAudit` line.

mod batch;
mod force;
mod observe;
mod parked;
mod publish;
mod reach;
mod reads;
mod save;
mod submit;
mod wait;
mod wire_view;
mod world;

use std::collections::VecDeque;
use std::num::NonZeroU128;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError};

use tokio::sync::{oneshot, watch};

use df_protocol::common as wire;
use df_table::identity::{Correlation, OperationId, RecoveryEpoch, SeatId, SessionRevision};
use df_table::inspect::InspectAudience;
use df_table::owner_queue::{Lane, OwnerQueue};
use df_table::pipeline::PipelineTable;
use df_table::ports::EventSink;
use df_table::registry::Registry;

use super::adapters::Adapters;
use super::audit::{EngineAudit, FaultDetail};
use super::audit_fields::record_engine;
use super::commit::{
    CheckpointError, CommitId, CorruptCause, OpenOutcome, Parent, RestoreError, SweepOutcome,
    SweepReport,
};
use super::committer::{Committer, OpenedStore, StorageClock, StoreEvent, SweepEnd, Ticket};
use super::extras::Extras;
use super::fence::{FenceClaim, FenceReport, FenceState, FenceUpdate, HeldWork};
use super::handle::{Ended, StopSignal};
use super::limits::{IDLE_TICK, READS_PER_TURN};
use super::replay::Replayer;
use super::report::observe::{ConfigReport, HistoryReport, ReplayReport, TraceReport};
use super::report::reach::{BrokerQueuesReport, DumpReport, InspectReport};
use super::report::{
    BrokerRequested, ChaosReport, ClockReport, Description, DiceReport, EngineDump, EngineError,
    FaultClass, ForceReport, HealthReport, QueueReport, Receipt, ServedReply, SubmissionReport,
    SubmitReply, TurnReport, ViableReport,
};
use super::request::{
    AudienceSpec, ChaosRequest, ClockControl, ConfigControl, DiceControl, ForceRequest,
    HistoryRequest, InputRequest, InspectName, QueueControl, ReplayRequest,
};
use super::setup::{ActionCatalog, EngineConfig, EngineStartError, machines_for, starting_world};
use crate::broker::report::LedgerReport;
use crate::observe::HostEventSink;
use crate::world::book::{WorldBook, WorldCommitError};
use crate::world::document::{WorldDelta, WorldDocument};

/// How an operation that has not finished is worded in a duplicate's `first_status`: the words
/// a wire intent reads to tell "not served yet" from "finished and forgotten".
pub(super) const STATUS_QUEUED: &str = "queued";
pub(super) const STATUS_IN_PROGRESS: &str = "in_progress";

/// Who a `MachineView` is made for: a TV or a phone it is served to, which is audited as a
/// `wire_view` line and is a delivery, or the route of a wire intent reading the seat's view to
/// fill the intent, which is part of that intent's own line, writes none and is not a delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ViewUse {
    Served,
    Internal,
    Observed,
}

/// The one-shot answer to a command.
pub(super) type Reply<T> = oneshot::Sender<Result<T, EngineError>>;

/// A change of the world and the fence claim its caller made, when it made one (a seat's purchase).
pub(super) struct WorldChange {
    pub(super) delta: WorldDelta,
    pub(super) claim: Option<FenceClaim>,
}

/// The answer to a change of the world, which a blocking caller waits for (`WorldBook::commit`).
pub(super) type WorldReply = std::sync::mpsc::SyncSender<Result<(), WorldCommitError>>;

/// What the routes and the command line ask the owner to do.
pub(super) enum Command {
    Submit(InputRequest, Reply<SubmitReply>),
    Dump(Reply<EngineDump>),
    DumpOf(String, Reply<DumpReport>),
    Inspect(InspectName, InspectAudience, Reply<InspectReport>),
    ChaosShow(Reply<Vec<ChaosReport>>),
    Viable(u64, Reply<ViableReport>),
    Force(ForceRequest, Reply<ForceReport>),
    Projection(AudienceSpec, Reply<serde_json::Value>),
    MachineView(AudienceSpec, ViewUse, Reply<wire::MachineView>),
    QueueShow(Reply<QueueReport>),
    QueueControl(QueueControl, Reply<ServedReply>),
    Describe(Reply<Description>),
    Health(Reply<HealthReport>),
    Clock(ClockControl, Reply<ClockReport>),
    Dice(DiceControl, Reply<DiceReport>),
    Chaos(ChaosRequest, Reply<ChaosReport>),
    BrokerQueues(Reply<BrokerQueuesReport>),
    BrokerLedger(Reply<LedgerReport>),
    BrokerRequest(String, Reply<BrokerRequested>),
    History(HistoryRequest, Reply<HistoryReport>),
    Trace(OperationId, Reply<TraceReport>),
    /// The turn a seat's operation ran, as that seat may be shown it (a delivery).
    Receipt(OperationId, SeatId, Reply<Receipt>),
    /// Whether output may be shown to a seat now, for an answer the caller builds itself.
    Delivery(SeatId, Reply<()>),
    Replay(ReplayRequest, Reply<ReplayReport>),
    Config(ConfigControl, Reply<ConfigReport>),
    Fence(FenceUpdate, Reply<FenceReport>),
    /// Work for the owner to run and own until it finishes it; the reply says it was taken.
    Work(Box<dyn HeldWork>, Reply<()>),
    /// A change of the world document (F2): applied, committed with the changes waiting beside it,
    /// and answered once it is durable.
    World(WorldChange, WorldReply),
    /// The fence claim of a change made for a seat (a read of the fence state).
    SeatClaim(SeatId, Reply<FenceClaim>),
    /// A read that holds the owner where it is served until the test lets it go.
    #[cfg(test)]
    Probe(Arc<ProbeGate>, Reply<()>),
}

/// Two barriers a test uses to freeze the owner inside a read: it says it has arrived, then
/// waits to depart.
#[cfg(test)]
pub(crate) struct ProbeGate {
    pub(crate) arrived: std::sync::Barrier,
    pub(crate) depart: std::sync::Barrier,
}

#[cfg(test)]
impl ProbeGate {
    pub(crate) fn new() -> Self {
        Self {
            arrived: std::sync::Barrier::new(2),
            depart: std::sync::Barrier::new(2),
        }
    }
}

/// The lane a command travels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LaneKind {
    Control,
    Read,
    Mutation,
}

impl Command {
    pub(super) fn lane(&self) -> LaneKind {
        match self {
            Self::Fence(..) => LaneKind::Control,
            _ if self.only_reads() => LaneKind::Read,
            _ => LaneKind::Mutation,
        }
    }

    /// Whether the command only reads the published world, which does not change until a batch
    /// is published. Such a command is answered between batches and while a write is out.
    pub(super) fn only_reads(&self) -> bool {
        matches!(
            self,
            Self::Dump(_)
                | Self::DumpOf(..)
                | Self::Inspect(..)
                | Self::ChaosShow(_)
                | Self::Viable(..)
                | Self::Projection(..)
                | Self::MachineView(..)
                | Self::QueueShow(_)
                | Self::Describe(_)
                | Self::Health(_)
                | Self::History(..)
                | Self::Trace(..)
                | Self::Receipt(..)
                | Self::Delivery(..)
                | Self::SeatClaim(..)
        ) || self.is_probe()
    }

    #[cfg(test)]
    fn is_probe(&self) -> bool {
        matches!(self, Self::Probe(..))
    }

    #[cfg(not(test))]
    fn is_probe(&self) -> bool {
        false
    }

    /// Answers the command with `error` and does nothing else.
    pub(super) fn reject(self, error: EngineError) {
        match self {
            Self::Submit(_, reply) => answer(reply, Err(error)),
            Self::Dump(reply) => answer(reply, Err(error)),
            Self::DumpOf(_, reply) => answer(reply, Err(error)),
            Self::Inspect(_, _, reply) => answer(reply, Err(error)),
            Self::ChaosShow(reply) => answer(reply, Err(error)),
            Self::Viable(_, reply) => answer(reply, Err(error)),
            Self::Force(_, reply) => answer(reply, Err(error)),
            Self::Projection(_, reply) => answer(reply, Err(error)),
            Self::MachineView(_, _, reply) => answer(reply, Err(error)),
            Self::QueueShow(reply) => answer(reply, Err(error)),
            Self::QueueControl(_, reply) => answer(reply, Err(error)),
            Self::Describe(reply) => answer(reply, Err(error)),
            Self::Health(reply) => answer(reply, Err(error)),
            Self::Clock(_, reply) => answer(reply, Err(error)),
            Self::Dice(_, reply) => answer(reply, Err(error)),
            Self::Chaos(_, reply) => answer(reply, Err(error)),
            Self::BrokerQueues(reply) => answer(reply, Err(error)),
            Self::BrokerLedger(reply) => answer(reply, Err(error)),
            Self::BrokerRequest(_, reply) => answer(reply, Err(error)),
            Self::History(_, reply) => answer(reply, Err(error)),
            Self::Trace(_, reply) => answer(reply, Err(error)),
            Self::Receipt(_, _, reply) => answer(reply, Err(error)),
            Self::Delivery(_, reply) => answer(reply, Err(error)),
            Self::SeatClaim(_, reply) => answer(reply, Err(error)),
            Self::Replay(_, reply) => answer(reply, Err(error)),
            Self::Config(_, reply) => answer(reply, Err(error)),
            Self::Fence(_, reply) => answer(reply, Err(error)),
            Self::Work(work, reply) => {
                work.finish(super::fence::WorkEnd::Fault);
                answer(reply, Err(error));
            }
            Self::World(_, reply) => {
                // Not applied: a refusal for a full store is retryable, anything else is the end
                // of the owner.
                let refused = match error {
                    EngineError::StoreUnavailable => WorldCommitError::Busy,
                    _ => WorldCommitError::Unavailable,
                };
                let _ = reply.send(Err(refused));
            }
            #[cfg(test)]
            Self::Probe(_, reply) => answer(reply, Err(error)),
        }
    }
}

/// The receiving ends of the owner's lanes.
pub(super) struct Lanes {
    pub(super) control: Receiver<Box<Command>>,
    pub(super) read: Receiver<Box<Command>>,
    pub(super) mutation: Receiver<Box<Command>>,
    /// Capacity one: a token says some lane or the committer has something for the owner.
    pub(super) wake: Receiver<()>,
}

/// What the handle gives the owner to wire it in.
pub(super) struct Wiring {
    pub(super) lanes: Lanes,
    pub(super) wake: SyncSender<()>,
    pub(super) ended: Arc<watch::Sender<Option<Ended>>>,
    pub(super) stop: Arc<StopSignal>,
    /// Held by the handle while it can send; gone when it cannot.
    pub(super) alive: std::sync::Weak<()>,
}

/// How commits have gone, for `queue show`.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct CommitStats {
    pub(super) commits: u64,
    pub(super) failures: u64,
    pub(super) last_bytes: Option<usize>,
}

/// The table's owner.
pub(super) struct Owner {
    pub(super) config: EngineConfig,
    pub(super) registry: Registry,
    pub(super) catalog: ActionCatalog,
    pub(super) adapters: Adapters,
    /// The table's event port, which is `observer` seen as the port the pure crate takes.
    pub(super) sink: Arc<dyn EventSink>,
    /// The sink as itself, for the engine's own lines, `history`, `trace` and `health`.
    pub(super) observer: Arc<HostEventSink>,
    pub(super) replayer: Arc<dyn Replayer>,
    pub(super) committer: Committer,
    pub(super) lanes: Lanes,
    pub(super) wake: SyncSender<()>,
    pub(super) ended: Arc<watch::Sender<Option<Ended>>>,
    pub(super) stop: Arc<StopSignal>,
    alive: std::sync::Weak<()>,
    /// The clock of storage deadlines, apart from the game's.
    pub(super) storage_clock: Arc<dyn StorageClock>,
    pub(super) queue: OwnerQueue,
    /// The published table: what reads see. Replaced only in `publish`.
    pub(super) committed: PipelineTable,
    /// The committed world document, published to `book` with it (F2).
    pub(super) world: Arc<WorldDocument>,
    /// The host's view of the committed world: readers take its snapshot and writers send their
    /// changes here.
    pub(super) book: WorldBook,
    /// The newest commit that succeeded; its number is the table's revision.
    pub(super) commit_id: CommitId,
    /// The newest commit attempt, successful or not. An attempt's id is never used twice.
    pub(super) last_attempt: CommitId,
    /// The durable head every write is a compare-and-set against.
    pub(super) parent: Parent,
    pub(super) durability: &'static str,
    pub(super) fence: FenceState,
    parked: parked::Parked,
    /// A mutation taken off its lane that ends a batch collection, handled next.
    pub(super) carried: Option<Command>,
    pub(super) fault: Option<FaultClass>,
    /// The write in flight when the owner faulted, kept to record a late answer.
    pub(super) late: Option<(CommitId, Ticket)>,
    pub(super) held: bool,
    pub(super) backoff_until_ms: Option<u64>,
    pub(super) next_operation: u64,
    pub(super) next_engine_operation: u64,
    pub(super) next_utterance: u64,
    pub(super) recent_turns: VecDeque<TurnReport>,
    pub(super) recent_submissions: VecDeque<SubmissionReport>,
    pub(super) stats: CommitStats,
    wire_view_throttle: wire_view::WireViewAuditThrottle,
}

/// The operation ids the owner mints start here for seats and here for the engine, far above any
/// number a person types with `--op`, so the two never meet by accident.
const MINTED_SEAT_OPERATIONS: u128 = 1 << 64;
const MINTED_ENGINE_OPERATIONS: u128 = 2 << 64;

impl Owner {
    pub(super) fn new(
        config: EngineConfig,
        adapters: Adapters,
        store: OpenedStore,
        extras: Extras,
        wiring: Wiring,
    ) -> Result<Self, EngineStartError> {
        let machines = machines_for(&config)?;
        let committed = starting_world(&config, &machines)?;
        let Extras {
            sink: observer,
            replayer,
            world: book,
            ..
        } = extras;
        let sink: Arc<dyn EventSink> = observer.clone();
        let mut queue = OwnerQueue::new(config.table, &config.settings, Arc::clone(&sink))?;
        let now_ms = adapters.clock.now_ms();
        for seat in 1..=config.seats {
            queue.join_seat(SeatId::new(seat), now_ms)?;
        }
        if config.commit_alarm_ms == 0 || config.commit_alarm_ms >= config.commit_fault_ms {
            return Err(EngineStartError::Config {
                detail: "commit_alarm_ms must be above 0 and below commit_fault_ms",
            });
        }
        let parent = store.opened().parent();
        let durability = store.opened().durability.key();
        let opened_outcome = match store.opened().outcome {
            OpenOutcome::Empty => "empty",
            OpenOutcome::At(_) => "at",
        };
        let open_ms = store.open_ms();
        record_engine(
            &observer,
            &EngineAudit::StoreOpened {
                outcome: opened_outcome,
                generation: parent.generation(),
                durability,
                open_ms,
            },
        );
        for line in match &store.opened().sweep {
            SweepOutcome::Swept(report) => swept_audits(parent.generation(), report),
            SweepOutcome::Failed { cause } | SweepOutcome::Indeterminate { cause } => {
                vec![EngineAudit::StoreSweepFailed {
                    generation: parent.generation(),
                    cause: *cause,
                }]
            }
            SweepOutcome::AuthorityLost(_) => Vec::new(),
        } {
            record_engine(&observer, &line);
        }
        // What the store held and what its open did are recorded first. A saved head restores the
        // campaign's world (F2) and the commit counter; the table itself starts fresh until the
        // rest of #1957 rebuilds it from the engine segment.
        let restored = match &store.opened().outcome {
            OpenOutcome::Empty => None,
            OpenOutcome::At(head) => {
                let world = WorldDocument::from_segments(&head.segments).map_err(|_| {
                    EngineStartError::Store(RestoreError::Corrupt {
                        cause: CorruptCause::Checkpoint(CheckpointError::WorldUndecodable),
                    })
                })?;
                Some((head.commit, Arc::new(world)))
            }
        };
        if let Some((_, world)) = &restored {
            book.publish(Arc::clone(world));
        }
        let (restored_commit, restored_world) = match restored {
            Some((commit, world)) => (commit, Some(world)),
            None => (CommitId::new(0), None),
        };
        let (committer, _, storage_clock) = store.into_parts();
        let Wiring {
            lanes,
            wake,
            ended,
            stop,
            alive,
        } = wiring;
        Ok(Self {
            held: config.start_held,
            registry: machines.registry,
            catalog: machines.catalog,
            committed,
            world: restored_world.unwrap_or_else(|| book.snapshot()),
            book,
            config,
            adapters,
            sink,
            observer,
            replayer,
            committer,
            lanes,
            wake,
            ended,
            stop,
            alive,
            storage_clock,
            queue,
            commit_id: restored_commit,
            last_attempt: restored_commit,
            parent,
            durability,
            fence: FenceState::default(),
            parked: parked::Parked::default(),
            carried: None,
            fault: None,
            late: None,
            backoff_until_ms: None,
            next_operation: 0,
            next_engine_operation: 0,
            next_utterance: 0,
            recent_turns: VecDeque::new(),
            recent_submissions: VecDeque::new(),
            stats: CommitStats::default(),
            wire_view_throttle: wire_view::WireViewAuditThrottle::default(),
        })
    }

    /// Starts from `document`, the world the host's book held when this owner took it.
    pub(super) fn adopt_world(&mut self, document: Arc<WorldDocument>) {
        self.world = document;
    }

    /// The thread's loop: serve a turn, or wait for a wake or the idle tick. It ends when every
    /// sender of the lanes is gone, or when the owner has faulted and the terminal state has
    /// answered what was left.
    pub(super) fn run(mut self) {
        loop {
            if self.fault.is_some() {
                self.terminal();
                break;
            }
            match self.turn() {
                Turn::Worked => {}
                Turn::Idle => {
                    // A timeout and a token are the same to the loop; so is a closed channel,
                    // which the next turn reads from the lanes.
                    let _ = self.lanes.wake.recv_timeout(IDLE_TICK);
                }
                Turn::Closed => break,
            }
        }
        self.shut_down();
    }

    /// One pass over the lanes in `Serving` order.
    fn turn(&mut self) -> Turn {
        self.drain_store_events();
        // A store fault already known: no view is served and no control acknowledged first.
        if self.fault.is_some() {
            return Turn::Worked;
        }
        let mut worked = self.serve_fences();
        self.keep_house();
        worked |= self.serve_reads();
        if self.fault.is_some() {
            return Turn::Worked;
        }
        // One step of work a turn (a parked item, a mutation or a batch), then back to the top:
        // the reads and controls that arrived meanwhile are served between any two steps.
        if self.run_ready_parked() {
            return Turn::Worked;
        }
        let (command, closed) = self.next_mutation();
        match command {
            Some(command) => {
                self.dispatch(command);
                return Turn::Worked;
            }
            None if closed && !worked && self.lanes_closed() => return Turn::Closed,
            None => {}
        }
        if !self.held && !self.run_batch(usize::MAX).0.is_empty() {
            worked = true;
        }
        if worked { Turn::Worked } else { Turn::Idle }
    }

    /// The carried mutation, else the next on the lane; and whether the lane is closed.
    pub(super) fn next_mutation(&mut self) -> (Option<Command>, bool) {
        if let Some(command) = self.carried.take() {
            return (Some(command), false);
        }
        match self.lanes.mutation.try_recv() {
            Ok(command) => (Some(*command), false),
            Err(TryRecvError::Empty) => (None, false),
            Err(TryRecvError::Disconnected) => (None, true),
        }
    }

    /// Whether every sender of the lanes is gone, read from the handle's token and not from a
    /// receive: a command that is there is never taken to find out.
    fn lanes_closed(&self) -> bool {
        self.alive.strong_count() == 0
    }

    /// Handles one mutation. A submit to an owner that is serving collects every submit waiting
    /// behind it into one batch; the first command that changes something ends the collection
    /// and is left in `carried` to be handled next.
    fn dispatch(&mut self, command: Command) {
        match command {
            Command::Submit(request, reply) if !self.held => {
                self.serve_submits((request, reply));
            }
            other => self.handle(other),
        }
    }

    pub(super) fn handle(&mut self, command: Command) {
        match command {
            Command::Submit(request, reply) => {
                let result = self.submit_held(request);
                answer(reply, result);
            }
            Command::Dump(reply) => answer(reply, self.dump()),
            Command::DumpOf(target, reply) => answer(reply, self.dump_named(&target)),
            Command::Inspect(report, audience, reply) => {
                answer(reply, self.inspect(report, audience));
            }
            Command::ChaosShow(reply) => answer(reply, Ok(self.chaos_show())),
            Command::Viable(seat, reply) => answer(reply, self.viable(seat)),
            Command::Force(request, reply) => answer(reply, self.force(request)),
            Command::Projection(audience, reply) => answer(reply, self.projection(audience)),
            Command::MachineView(audience, view_use, reply) => {
                answer(reply, self.wire_view(audience, view_use));
            }
            Command::QueueShow(reply) => answer(reply, Ok(self.queue_show())),
            Command::QueueControl(control, reply) => answer(reply, self.control_queue(control)),
            Command::Describe(reply) => answer(reply, Ok(self.describe())),
            Command::Health(reply) => answer(reply, Ok(self.health())),
            Command::Clock(control, reply) => answer(reply, self.clock(control)),
            Command::Dice(control, reply) => answer(reply, self.dice(control)),
            Command::Chaos(request, reply) => answer(reply, self.chaos(request)),
            Command::BrokerQueues(reply) => answer(reply, Ok(self.broker_queues())),
            Command::BrokerLedger(reply) => answer(reply, Ok(self.broker_ledger())),
            Command::BrokerRequest(purpose, reply) => answer(reply, self.broker_request(&purpose)),
            Command::History(request, reply) => answer(reply, Ok(self.history(&request))),
            Command::Trace(operation, reply) => answer(reply, Ok(self.trace(operation))),
            Command::Receipt(operation, seat, reply) => {
                answer(reply, self.receipt(operation, seat));
            }
            #[cfg(test)]
            Command::Probe(gate, reply) => {
                gate.arrived.wait();
                gate.depart.wait();
                answer(reply, Ok(()));
            }
            Command::Delivery(seat, reply) => {
                let admitted = super::fence::DeliveryFilter::admits(
                    super::fence::Recipient::Seat(seat),
                    &self.fence,
                )
                .map_err(|reason| EngineError::Withheld { reason });
                answer(reply, admitted);
            }
            Command::Replay(request, reply) => answer(reply, self.replay(&request)),
            Command::Config(control, reply) => answer(reply, self.config(control)),
            Command::Fence(update, reply) => answer(reply, self.apply_fence(update)),
            Command::Work(work, reply) => {
                self.offer_work(work);
                answer(reply, Ok(()));
            }
            Command::World(change, reply) => self.serve_world((change, reply)),
            Command::SeatClaim(seat, reply) => answer(reply, self.seat_claim(seat)),
        }
    }

    /// Fence updates waiting on the control lane, all applied at once (bounded by the lane's
    /// capacity, so a producer that refills it cannot hold the loop). Returns whether any ran.
    pub(super) fn serve_fences(&mut self) -> bool {
        let mut worked = false;
        for _ in 0..super::limits::FENCE_UPDATES_PER_PASS {
            let Ok(command) = self.lanes.control.try_recv() else {
                break;
            };
            worked = true;
            self.handle(*command);
        }
        worked
    }

    /// Every control update queued now: at most the lane's capacity, which is all that can be
    /// queued before an answer is seen, so the pass ends even under a producer that refills it.
    pub(super) fn drain_fences_fully(&mut self) {
        for _ in 0..super::limits::CONTROL_CHANNEL_CAPACITY {
            let Ok(command) = self.lanes.control.try_recv() else {
                break;
            };
            self.handle(*command);
        }
    }

    /// Up to `READS_PER_TURN` reads from the read lane. Returns whether any ran.
    pub(super) fn serve_reads(&mut self) -> bool {
        let mut worked = false;
        for _ in 0..READS_PER_TURN {
            if !self.serve_one_read() {
                break;
            }
            worked = true;
        }
        worked
    }

    /// One read, if one waits.
    pub(super) fn serve_one_read(&mut self) -> bool {
        match self.lanes.read.try_recv() {
            Ok(command) => {
                self.handle(*command);
                true
            }
            Err(_) => false,
        }
    }

    /// Records what the committer thread did between jobs: sweeps and the pins they released. An
    /// event that ends the store is audited with its own cause whether or not the owner already
    /// faulted, so the evidence of a fault is never dropped by the order things were seen in.
    fn drain_store_events(&mut self) {
        while let Some((generation, event)) = self.committer.next_event() {
            match event {
                StoreEvent::Swept(report) => {
                    for line in swept_audits(generation, &report) {
                        self.audit(line);
                    }
                }
                StoreEvent::SweepFailed(cause) => {
                    self.audit(EngineAudit::StoreSweepFailed { generation, cause });
                }
                StoreEvent::AuthorityLost => {
                    if self.fault.is_none() {
                        self.raise_fault(
                            FaultClass::AuthorityLost,
                            "sweep_authority_lost",
                            self.last_attempt,
                            None,
                        );
                    }
                }
                StoreEvent::Indeterminate(cause) => {
                    self.audit(EngineAudit::StoreSweepFailed { generation, cause });
                    if self.fault.is_none() {
                        // The fault record carries what the sweep said, as a commit's does.
                        let detail = FaultDetail {
                            step: Some("sweep"),
                            store_cause: Some(cause.key()),
                        };
                        self.raise_fault_with(
                            FaultClass::Storage,
                            "sweep_indeterminate",
                            detail,
                            self.last_attempt,
                            None,
                        );
                    }
                }
                StoreEvent::Panicked => {
                    if self.fault.is_none() {
                        self.raise_fault(
                            FaultClass::Panic,
                            "committer_panic",
                            self.last_attempt,
                            None,
                        );
                    }
                }
            }
        }
    }

    /// The bounded work the owner does around every turn: abandon inputs whose lease ran out,
    /// let the broker's worker run, and queue the resource requests that settled.
    fn keep_house(&mut self) {
        let now_ms = self.adapters.clock.now_ms();
        self.queue.reap_expired(now_ms);
        self.adapters.broker.worker.pump(now_ms);
        self.admit_resource_results(now_ms);
    }

    /// The loop ended because the host closed the lanes: close the broker and say what was left.
    fn shut_down(&mut self) {
        self.audit(EngineAudit::Stopped {
            dropped_inputs: self.waiting_inputs(),
        });
        self.adapters.broker.hub.close();
        for work in self.parked.take_all() {
            work.finish(super::fence::WorkEnd::Stopped);
        }
        let joined = self.committer.close();
        // What the thread did last is read now, so a clean stop is never reported over it: a
        // final sweep that found another owner or left the pins in doubt, a panic, or a thread
        // that did not end within the join (it still holds the store's lock).
        self.drain_store_events();
        if self.fault.is_none() {
            let ended = match self.committer.sweep_end() {
                Some(SweepEnd::AuthorityLost) => {
                    Some((FaultClass::AuthorityLost, "sweep_authority_lost"))
                }
                Some(SweepEnd::Indeterminate) => Some((FaultClass::Storage, "sweep_indeterminate")),
                Some(SweepEnd::Panicked) => Some((FaultClass::Panic, "committer_panic")),
                None if self.committer.panicked() => Some((FaultClass::Panic, "committer_panic")),
                None if !joined => Some((FaultClass::Storage, "committer_not_joined")),
                None => None,
            };
            if let Some((class, cause)) = ended {
                self.raise_fault(class, cause, self.last_attempt, None);
            }
        }
        if let Some(class) = self.fault {
            self.ended.send_replace(Some(match class {
                FaultClass::AuthorityLost => Ended::FenceLost,
                other => Ended::StoreFault { class: other },
            }));
        }
    }

    pub(super) fn waiting_inputs(&self) -> usize {
        Lane::ALL.iter().map(|lane| self.queue.depth(*lane)).sum()
    }

    /// Records one engine line: the line to the log and the record to every outlet.
    pub(super) fn audit(&self, audit: EngineAudit) {
        record_engine(&self.observer, &audit);
    }

    pub(super) fn now_ms(&self) -> u64 {
        self.adapters.clock.now_ms()
    }

    /// The revision of the table: the number of the newest commit that succeeded.
    pub(super) fn revision(&self) -> u64 {
        self.commit_id.get()
    }

    pub(super) fn session_revision(&self) -> SessionRevision {
        SessionRevision::new(RecoveryEpoch::FIRST, self.revision())
    }

    /// The correlation of work the owner does for no served input, such as a forced change.
    pub(super) fn correlation_for(&self, operation_id: OperationId) -> Correlation {
        Correlation {
            operation_id,
            turn_seq: self.queue.last_turn_seq(),
            revision: self.session_revision(),
        }
    }

    pub(super) fn mint_seat_operation(&mut self) -> OperationId {
        self.next_operation = self.next_operation.saturating_add(1);
        minted(MINTED_SEAT_OPERATIONS, self.next_operation)
    }

    pub(super) fn mint_engine_operation(&mut self) -> OperationId {
        self.next_engine_operation = self.next_engine_operation.saturating_add(1);
        minted(MINTED_ENGINE_OPERATIONS, self.next_engine_operation)
    }
}

/// The lines a finished sweep records: a cut chain, each pin it released, and the sweep itself.
fn swept_audits(generation: u64, report: &SweepReport) -> Vec<EngineAudit> {
    let mut lines = Vec::new();
    if let Some(cause) = report.chain_cut {
        lines.push(EngineAudit::StoreChainCut { generation, cause });
    }
    for expired in &report.expired_pins {
        lines.push(EngineAudit::StorePinExpired {
            generation: *expired,
            version: report.pins_version.unwrap_or(0),
        });
    }
    if let Some(cause) = report.failure {
        lines.push(EngineAudit::StoreSweepFailed { generation, cause });
    }
    lines.push(EngineAudit::StoreSwept {
        generation,
        deleted: report.deleted,
        kept: report.kept,
        more: report.more,
    });
    lines
}

/// What one pass over the lanes found.
enum Turn {
    Worked,
    Idle,
    Closed,
}

fn minted(base: u128, counter: u64) -> OperationId {
    OperationId::from_nonzero_u128(NonZeroU128::MIN.saturating_add(base + u128::from(counter)))
}

/// Sends the answer. A caller that stopped waiting has nobody left to tell, so a failed send is
/// not an error.
pub(super) fn answer<T>(reply: Reply<T>, value: Result<T, EngineError>) {
    let _ = reply.send(value);
}
