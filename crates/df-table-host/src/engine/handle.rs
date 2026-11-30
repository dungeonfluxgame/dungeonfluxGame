//! The handle to the owner thread: three bounded lanes and the typed calls over them.
//!
//! A call sends one command on its lane (`Control` for a fence update, `Read` for a command that
//! only reads, `Mutation` for the rest), wakes the owner, and awaits the one-shot reply on the
//! caller's runtime; the owner thread itself never awaits. A full lane is refused at once with
//! `MailboxFull` (the caller retries): the call never waits for room.
//!
//! The owner's loop runs inside `catch_unwind`. A panic is recorded once as `ENGINE stopped
//! cause=panic` (never with the panic's message, which may hold text), the table is stopped, and
//! every later call, and every call that was waiting, is answered `OwnerPanicked`; a write in
//! flight may or may not have landed. A store fault ends the owner without a panic: `ended` says
//! `StoreFault { class }` or `FenceLost`, every waiter and later call is answered `StoreFault`,
//! and the host exits 69 or 70 (`Ended::exit_code`).
//!
//! `stop(wait)` closes the lanes and waits for the owner's thread to end: a write that is
//! answered within `wait` finishes and the owner ends clean; one that is not faults the owner.
//! Dropping the handle closes the lanes too but does not wait, because a join on the thread that
//! drops the handle (often an async runtime worker) would block it for as long as the owner's
//! current batch.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use df_table::identity::{OperationId, SeatId};
use df_table::inspect::InspectAudience;
use tokio::sync::{oneshot, watch};

use crate::broker::report::LedgerReport;
use crate::event_log::EventLog;
use crate::observe::{EventLevel, HostEventSink};

use super::adapters::Adapters;
use super::audit::EngineAudit;
use super::audit_fields::record_engine;
use super::committer::OpenedStore;
use super::extras::Extras;
use super::fence::{FenceClaim, FenceReport, FenceUpdate, HeldWork};
use super::limits::{COMMAND_MAILBOX_CAPACITY, CONTROL_CHANNEL_CAPACITY, LOST_ANSWER_WAIT};
use super::owner::{Command, LaneKind, Lanes, Owner, Reply, ViewUse, Wiring, WorldChange};
#[cfg(test)]
use crate::world::book::WorldBook;
use crate::world::book::WorldCommitError;
use crate::world::document::WorldDelta;

use super::report::observe::{ConfigReport, HistoryReport, ReplayReport, TraceReport};
use super::report::reach::{BrokerQueuesReport, DumpReport, InspectReport};
use super::report::{
    BrokerRequested, ChaosReport, ClockReport, Description, DiceReport, EngineDump, EngineError,
    FaultClass, ForceReport, HealthReport, QueueReport, Receipt, ServedReply, SubmitReply,
    ViableReport,
};
use super::request::{
    AudienceSpec, ChaosRequest, ClockControl, ConfigControl, DiceControl, ForceRequest,
    HistoryRequest, InputRequest, InspectName, QueueControl, ReplayRequest, TraceOperation,
};
use super::setup::{EngineConfig, EngineStartError};

/// Why the owner ended without being asked to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The owner's thread panicked; the outcome of a write in flight is unknown.
    Panicked,
    /// The store faulted: the outcome of a write is unknown or the table's head is corrupt.
    StoreFault { class: FaultClass },
    /// Another owner holds the table.
    FenceLost,
}

impl Ended {
    /// The host's exit code for this end: 69 for a storage fault or a panic, 70 for a lost
    /// fence (`hosted-placement.md` 2.4).
    pub fn exit_code(self) -> u8 {
        match self {
            Self::Panicked | Self::StoreFault { .. } => 69,
            Self::FenceLost => 70,
        }
    }

    /// The closed key of how the owner ended, for the host's line.
    pub fn key(self) -> &'static str {
        match self {
            Self::Panicked => "panicked",
            Self::StoreFault { .. } => "store_fault",
            Self::FenceLost => "fence_lost",
        }
    }
}

/// How long `stop` lets a write in flight go on: the deadline of the first stop asked for.
#[derive(Debug)]
pub(super) struct StopSignal {
    /// `None` until a stop is asked for; then the first deadline, which is `None` itself when the
    /// wait was too long to represent (no deadline at all).
    until: Mutex<Option<Option<Instant>>>,
}

impl StopSignal {
    fn new() -> Self {
        Self {
            until: Mutex::new(None),
        }
    }

    /// Asks for a stop that lets a write go on for `wait` and returns the deadline in force. The
    /// first stop asked for sets it and a later one never moves it; a wait too long to represent
    /// is no deadline.
    fn request(&self, wait: Duration) -> Option<Instant> {
        let mut held = self.until.lock().unwrap_or_else(PoisonError::into_inner);
        *held.get_or_insert_with(|| Instant::now().checked_add(wait))
    }

    /// Whether a stop was asked for and its wait has passed.
    pub(super) fn expired(&self) -> bool {
        self.until
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some_and(|until| until.is_some_and(|until| Instant::now() >= until))
    }
}

/// What a seat's next intent is drawn from: the machine that offered it and the revision.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Observed {
    pub(crate) machine: String,
    pub(crate) revision: u64,
    /// The seat's whole view, as the table holds it: not a delivery, for host code that reads the
    /// state of a seat other than the caller's.
    pub(crate) view: df_protocol::common::MachineView,
}

/// How `stop` found the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// The owner's thread ended, and the committer with it, without a fault.
    Clean,
    /// The owner's thread ended with a fault (its terminal record says which); never a clean stop.
    Faulted(Ended),
    /// The owner had not ended when the wait ran out.
    TimedOut,
}

/// The sending ends of the owner's lanes.
#[derive(Clone)]
struct Senders {
    /// The token the owner watches: the lanes are closed when no handle can send.
    _alive: Arc<()>,
    control: SyncSender<Box<Command>>,
    read: SyncSender<Box<Command>>,
    mutation: SyncSender<Box<Command>>,
    wake: SyncSender<()>,
}

/// How a world book reaches its owner: the owner's lanes, which close when the handle stops or is
/// dropped, whoever still holds the link.
#[derive(Clone)]
pub(crate) struct WorldLink {
    senders: Arc<Mutex<Option<Senders>>>,
}

impl WorldLink {
    /// Puts `delta` on the owner's mutation lane, with the fence claim its caller made (checked
    /// again at the commit boundary); `reply` is answered once, after the commit.
    pub(crate) fn send(
        &self,
        delta: WorldDelta,
        claim: Option<FenceClaim>,
        reply: SyncSender<Result<(), WorldCommitError>>,
    ) -> Result<(), WorldCommitError> {
        let senders = self
            .senders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or(WorldCommitError::Unavailable)?;
        match senders.mutation.try_send(Box::new(Command::World(
            WorldChange { delta, claim },
            reply,
        ))) {
            // A full wake lane already holds a token, which is all the owner needs.
            Ok(()) => {
                let _ = senders.wake.try_send(());
                Ok(())
            }
            Err(TrySendError::Full(_)) => Err(WorldCommitError::Busy),
            Err(TrySendError::Disconnected(_)) => Err(WorldCommitError::Unavailable),
        }
    }
}

/// A running owner thread.
pub struct EngineHandle {
    senders: Arc<Mutex<Option<Senders>>>,
    ended: watch::Receiver<Option<Ended>>,
    finished: watch::Receiver<bool>,
    stop: Arc<StopSignal>,
    /// The owner's event sink, for the lines a call writes outside the owner thread (a wire
    /// intent's answer) and for the event level, which is an atomic of the sink.
    observer: Arc<HostEventSink>,
    /// The world book the owner took (`Extras::world`), for the tests that read the committed
    /// world through the handle.
    #[cfg(test)]
    world: WorldBook,
}

impl EngineHandle {
    /// Builds the owner over an opened store (a failure is a typed `EngineStartError`, and the
    /// store is closed) and starts its thread.
    pub fn start(
        config: EngineConfig,
        adapters: Adapters,
        store: OpenedStore,
        log: Arc<EventLog>,
    ) -> Result<Self, EngineStartError> {
        Self::start_with_mailbox(config, adapters, store, log, COMMAND_MAILBOX_CAPACITY)
    }

    /// `start` with a chosen mailbox size, so a test can fill it.
    pub fn start_with_mailbox(
        config: EngineConfig,
        adapters: Adapters,
        store: OpenedStore,
        log: Arc<EventLog>,
        mailbox_capacity: usize,
    ) -> Result<Self, EngineStartError> {
        Self::start_with_extras(
            config,
            adapters,
            store,
            Extras::memory_only(log),
            mailbox_capacity,
        )
    }

    /// `start` with the event sink and the replayer the caller chose (`Extras`).
    pub fn start_with_extras(
        config: EngineConfig,
        adapters: Adapters,
        store: OpenedStore,
        extras: Extras,
        mailbox_capacity: usize,
    ) -> Result<Self, EngineStartError> {
        let observer = Arc::clone(&extras.sink);
        let world = extras.world.clone();
        let panic_observer = Arc::clone(&observer);
        let (control, control_lane) = sync_channel(CONTROL_CHANNEL_CAPACITY);
        let (read, read_lane) = sync_channel(mailbox_capacity);
        let (mutation, mutation_lane) = sync_channel(mailbox_capacity);
        let (wake, wake_lane) = sync_channel(1);
        let (ended_sender, ended) = watch::channel(None);
        let ended_sender = Arc::new(ended_sender);
        let (finished_sender, finished) = watch::channel(false);
        let stop = Arc::new(StopSignal::new());
        let alive = Arc::new(());
        let mut owner = Owner::new(
            config,
            adapters,
            store,
            extras,
            Wiring {
                lanes: Lanes {
                    control: control_lane,
                    read: read_lane,
                    mutation: mutation_lane,
                    wake: wake_lane,
                },
                wake: wake.clone(),
                ended: Arc::clone(&ended_sender),
                stop: Arc::clone(&stop),
                alive: Arc::downgrade(&alive),
            },
        )?;
        let senders = Arc::new(Mutex::new(Some(Senders {
            _alive: alive,
            control,
            read,
            mutation,
            wake,
        })));
        // The owner starts from the world the book held when it was taken, and from then on the
        // book is only the owner's published view of it.
        owner.adopt_world(world.attach(WorldLink {
            senders: Arc::clone(&senders),
        }));
        std::thread::Builder::new()
            .name("df-table-owner".to_owned())
            .spawn(move || {
                let outcome = catch_unwind(AssertUnwindSafe(move || owner.run()));
                if outcome.is_err() {
                    record_engine(&panic_observer, &EngineAudit::Panicked);
                    ended_sender.send_replace(Some(Ended::Panicked));
                }
                finished_sender.send_replace(true);
            })
            .map_err(|error| EngineStartError::Thread(error.kind()))?;
        Ok(Self {
            senders,
            ended,
            finished,
            stop,
            observer,
            #[cfg(test)]
            world,
        })
    }

    /// The world book this owner checkpoints: its snapshot is the committed world, and a change
    /// sent through it is committed by this owner.
    #[cfg(test)]
    pub(crate) fn world(&self) -> &WorldBook {
        &self.world
    }

    /// Records one engine line through the owner's sink, from the caller's thread.
    pub(super) fn record(&self, audit: &EngineAudit) {
        record_engine(&self.observer, audit);
    }

    /// The level of the owner's event sink.
    pub fn event_level(&self) -> EventLevel {
        self.observer.level()
    }

    /// Sets the level of the owner's event sink; class A is recorded either way.
    pub fn set_event_level(&self, level: EventLevel) {
        self.observer.set_level(level);
    }

    /// How the owner ended, once it has without being asked to: a panic, a store fault, or a lost
    /// fence. The host watches this to exit 69 or 70.
    pub fn ended(&self) -> watch::Receiver<Option<Ended>> {
        self.ended.clone()
    }

    /// Closes the lanes and waits for the owner to end until the deadline of the first stop asked
    /// for (`wait` after that call; no deadline when `wait` is too long to represent, and a later
    /// call never moves it). A write the store answers within it finishes and the owner ends
    /// clean; a write still out when it runs out is a fault of the owner (`Deadline`). An owner
    /// that ended with a fault, a panicked committer or one that did not join included, is
    /// `Faulted`, never `Clean`.
    pub async fn stop(&self, wait: Duration) -> Stopped {
        let deadline = self.stop.request(wait);
        self.senders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let mut finished = self.finished.clone();
        let ended = finished.wait_for(|finished| *finished);
        let heard = match deadline {
            Some(deadline) => {
                tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), ended)
                    .await
                    .ok()
            }
            None => Some(ended.await),
        };
        match heard {
            Some(Ok(_)) => match *self.ended.borrow() {
                Some(ended) => Stopped::Faulted(ended),
                None => Stopped::Clean,
            },
            Some(Err(_)) | None => Stopped::TimedOut,
        }
    }

    fn senders(&self) -> Option<Senders> {
        self.senders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// What a call that lost its owner reports: why the owner ended once its thread says so (it
    /// says so within moments of the call failing), `fallback` if it never does.
    async fn lost_owner(&self, fallback: EngineError) -> EngineError {
        let mut ended = self.ended.clone();
        let heard = tokio::time::timeout(LOST_ANSWER_WAIT, ended.wait_for(Option::is_some)).await;
        match heard {
            Ok(Ok(reason)) => match *reason {
                Some(Ended::StoreFault { class }) => EngineError::StoreFault { class },
                Some(Ended::FenceLost) => EngineError::StoreFault {
                    class: FaultClass::AuthorityLost,
                },
                Some(Ended::Panicked) | None => EngineError::OwnerPanicked,
            },
            Ok(Err(_)) | Err(_) => fallback,
        }
    }

    async fn call<T>(&self, command: impl FnOnce(Reply<T>) -> Command) -> Result<T, EngineError> {
        let (reply, answer) = oneshot::channel();
        let command = Box::new(command(reply));
        let senders = self.senders().ok_or(EngineError::Stopped)?;
        let sent = match command.lane() {
            LaneKind::Control => senders.control.try_send(command),
            LaneKind::Read => senders.read.try_send(command),
            LaneKind::Mutation => senders.mutation.try_send(command),
        };
        match sent {
            // A full wake lane already holds a token, which is all the owner needs.
            Ok(()) => {
                let _ = senders.wake.try_send(());
            }
            Err(TrySendError::Full(_)) => return Err(EngineError::MailboxFull),
            Err(TrySendError::Disconnected(_)) => {
                return Err(self.lost_owner(EngineError::Stopped).await);
            }
        }
        match answer.await {
            Ok(result) => result,
            Err(_) => Err(self.lost_owner(EngineError::NoAnswer).await),
        }
    }

    /// Puts a fence update on the control lane and returns without waiting for it: a test uses it
    /// to queue updates while the owner is held somewhere it cannot read them.
    #[cfg(test)]
    pub(crate) fn fence_queued(
        &self,
        update: FenceUpdate,
    ) -> Result<oneshot::Receiver<Result<FenceReport, EngineError>>, EngineError> {
        let (reply, answer) = oneshot::channel();
        let senders = self.senders().ok_or(EngineError::Stopped)?;
        senders
            .control
            .try_send(Box::new(Command::Fence(update, reply)))
            .map_err(|_| EngineError::MailboxFull)?;
        let _ = senders.wake.try_send(());
        Ok(answer)
    }

    /// Holds the owner inside a read until `gate` lets it depart.
    #[cfg(test)]
    pub(crate) async fn probe(
        &self,
        gate: Arc<super::owner::ProbeGate>,
    ) -> Result<(), EngineError> {
        self.call(|reply| Command::Probe(gate, reply)).await
    }

    /// Applies a fence update at once, even while a write is out, and reports the state.
    pub async fn fence(&self, update: FenceUpdate) -> Result<FenceReport, EngineError> {
        self.call(|reply| Command::Fence(update, reply)).await
    }

    /// Gives the owner work to run and own until it finishes it (`HeldWork::finish` answers its
    /// caller); the reply says the owner took it.
    pub async fn offer_work(&self, work: Box<dyn HeldWork>) -> Result<(), EngineError> {
        self.call(|reply| Command::Work(work, reply)).await
    }

    /// The claim a change made for `seat` carries to the owner's commit boundary: the seat's
    /// membership counter now and the holds that would withhold it. `Withheld` when the seat is
    /// held, revoked or the table is paused already.
    pub(crate) async fn seat_claim(&self, seat: u64) -> Result<FenceClaim, EngineError> {
        self.call(|reply| Command::SeatClaim(SeatId::new(seat), reply))
            .await
    }

    /// Whether `seat` may be shown an answer the caller built itself (a receipt of a decline
    /// the wire path makes without running anything): `Withheld` while a hold or revocation
    /// applies.
    pub(crate) async fn delivery_open(&self, seat: u64) -> Result<(), EngineError> {
        self.call(|reply| Command::Delivery(SeatId::new(seat), reply))
            .await
    }

    /// What `seat`'s repeat of `operation` finds, as the seat may be shown it now: `Withheld`
    /// while a hold or revocation applies; else the turn it ran, that it is not finished, or
    /// that the owner keeps no turn of it.
    pub(crate) async fn receipt(
        &self,
        operation: OperationId,
        seat: u64,
    ) -> Result<Receipt, EngineError> {
        self.call(|reply| Command::Receipt(operation, SeatId::new(seat), reply))
            .await
    }

    pub async fn submit(&self, request: InputRequest) -> Result<SubmitReply, EngineError> {
        self.call(|reply| Command::Submit(request, reply)).await
    }

    pub async fn dump(&self) -> Result<EngineDump, EngineError> {
        self.call(Command::Dump).await
    }

    /// `dump table` or `dump <machine>`.
    pub async fn dump_named(&self, target: String) -> Result<DumpReport, EngineError> {
        self.call(|reply| Command::DumpOf(target, reply)).await
    }

    /// One module's inspect report, as `audience` may see it.
    pub async fn inspect(
        &self,
        report: InspectName,
        audience: InspectAudience,
    ) -> Result<InspectReport, EngineError> {
        self.call(|reply| Command::Inspect(report, audience, reply))
            .await
    }

    /// The faults in force, one per dev control the table has.
    pub async fn chaos_show(&self) -> Result<Vec<ChaosReport>, EngineError> {
        self.call(Command::ChaosShow).await
    }

    pub async fn viable(&self, seat: u64) -> Result<ViableReport, EngineError> {
        self.call(|reply| Command::Viable(seat, reply)).await
    }

    pub async fn force(&self, request: ForceRequest) -> Result<ForceReport, EngineError> {
        self.call(|reply| Command::Force(request, reply)).await
    }

    pub async fn projection(
        &self,
        audience: AudienceSpec,
    ) -> Result<serde_json::Value, EngineError> {
        self.call(|reply| Command::Projection(audience, reply))
            .await
    }

    /// What a TV (`Tv`) or one seat's phone is served now, as the wire's `MachineView`: one
    /// `wire_view` line.
    pub async fn machine_view(
        &self,
        audience: AudienceSpec,
    ) -> Result<df_protocol::common::MachineView, EngineError> {
        self.call(|reply| Command::MachineView(audience, ViewUse::Served, reply))
            .await
    }

    /// The machine and revision a seat's next intent is drawn from, for a route that fills an
    /// intent, and the view they came from. It is not a delivery: no view content leaves the host
    /// by it, so a hold does not refuse it and the receipt path stays the one place the answer is
    /// checked.
    pub(crate) async fn observed(&self, seat: u64) -> Result<Observed, EngineError> {
        let view = self
            .call(|reply| {
                Command::MachineView(AudienceSpec::Seat { seat }, ViewUse::Observed, reply)
            })
            .await?;
        Ok(Observed {
            machine: view.machine_id.clone(),
            revision: view
                .revision
                .as_ref()
                .and_then(|revision| revision.sequence)
                .unwrap_or_default(),
            view,
        })
    }

    /// The seat's `MachineView` read to decide whether a phone's seat joins or the room is
    /// gathering: a delivery, so the fence state of this moment filters it like any other, and
    /// the caller's own line covers it, so it writes none.
    pub(crate) async fn intent_view(
        &self,
        audience: AudienceSpec,
    ) -> Result<df_protocol::common::MachineView, EngineError> {
        self.call(|reply| Command::MachineView(audience, ViewUse::Internal, reply))
            .await
    }

    pub async fn queue_show(&self) -> Result<QueueReport, EngineError> {
        self.call(Command::QueueShow).await
    }

    pub async fn queue_control(&self, control: QueueControl) -> Result<ServedReply, EngineError> {
        self.call(|reply| Command::QueueControl(control, reply))
            .await
    }

    pub async fn describe(&self) -> Result<Description, EngineError> {
        self.call(Command::Describe).await
    }

    pub async fn health(&self) -> Result<HealthReport, EngineError> {
        self.call(Command::Health).await
    }

    pub async fn clock(&self, control: ClockControl) -> Result<ClockReport, EngineError> {
        self.call(|reply| Command::Clock(control, reply)).await
    }

    pub async fn dice(&self, control: DiceControl) -> Result<DiceReport, EngineError> {
        self.call(|reply| Command::Dice(control, reply)).await
    }

    pub async fn chaos(&self, request: ChaosRequest) -> Result<ChaosReport, EngineError> {
        self.call(|reply| Command::Chaos(request, reply)).await
    }

    pub async fn broker_queues(&self) -> Result<BrokerQueuesReport, EngineError> {
        self.call(Command::BrokerQueues).await
    }

    pub async fn broker_ledger(&self) -> Result<LedgerReport, EngineError> {
        self.call(Command::BrokerLedger).await
    }

    pub async fn broker_request(&self, purpose: String) -> Result<BrokerRequested, EngineError> {
        self.call(|reply| Command::BrokerRequest(purpose, reply))
            .await
    }

    pub async fn history(&self, request: HistoryRequest) -> Result<HistoryReport, EngineError> {
        self.call(|reply| Command::History(request, reply)).await
    }

    pub async fn trace(&self, operation: TraceOperation) -> Result<TraceReport, EngineError> {
        self.call(|reply| Command::Trace(operation.id(), reply))
            .await
    }

    pub async fn replay(&self, request: ReplayRequest) -> Result<ReplayReport, EngineError> {
        self.call(|reply| Command::Replay(request, reply)).await
    }

    pub async fn config(&self, control: ConfigControl) -> Result<ConfigReport, EngineError> {
        self.call(|reply| Command::Config(control, reply)).await
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        // Closing the lanes ends the owner's loop; see the module documentation for why the
        // thread is not joined.
        self.senders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}
