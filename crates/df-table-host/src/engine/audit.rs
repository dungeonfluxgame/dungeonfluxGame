//! What the owner actor records besides the table's own events: the broker's audit and the
//! `EngineAudit` lines for every dev call and every commit.
//!
//! The engine's `TableEvent`s go to the host's event sink (`crate::observe::HostEventSink`), which
//! renders each as the line and the structured record; the broker's events go to `LogBrokerAudit`,
//! which appends their line to the same bounded log the canvas uses, so `df-table dev events`
//! shows all of them. A dev call and a commit are not table events (the pure crate's enum is
//! closed and has no variant for them), so they are `EngineAudit`: a closed enum whose `ENGINE
//! verb key=value` and `COMMIT verb key=value` lines hold ids, closed keys and counts only, never
//! player text, and which `audit_fields` also gives to the sink as structured records. Every
//! field is a validated type (`MachineId`, `PurposeName`, `OperationId`, `Sender`) or a closed
//! key, so a string from a request, which could hold a newline and forge a line, cannot be passed
//! in; the one place a request's name is refused is recorded as the fixed key `invalid_name`.

use std::fmt::Write;
use std::sync::Arc;

use df_table::envelope::Sender;
use df_table::identity::{MachineId, OperationId};
use df_table::inspect::InspectAudience;
use df_table::machine::StateName;
use df_table::outcome::OutcomeKind;
use df_table::ports::{Audience, PurposeName};

use crate::broker::{BrokerAudit, BrokerEvent};
use crate::event_log::EventLog;

use super::commit::{CheckpointError, CorruptCause, StoreCause};
use super::labels::sender_label;
use super::projection_adapter::audience_label;
use super::report::FaultClass;
use super::request::{InspectName, inspect_audience_word};

/// Appends every broker event to the host's log.
pub struct LogBrokerAudit {
    log: Arc<EventLog>,
}

impl LogBrokerAudit {
    pub fn new(log: Arc<EventLog>) -> Self {
        Self { log }
    }
}

impl BrokerAudit for LogBrokerAudit {
    fn record(&self, event: &BrokerEvent) {
        self.log.push(event.render_audit_line());
    }
}

/// How an input that was refused before the queue is reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitResult {
    Admitted,
    Refused,
}

impl SubmitResult {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Admitted => "admitted",
            Self::Refused => "refused",
        }
    }
}

/// What a `dump` printed: the active machine with the table, the table alone, or one machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DumpOf {
    Active,
    Table,
    Machine(MachineId),
}

impl DumpOf {
    pub(super) fn label(&self) -> String {
        match self {
            Self::Active => "active".to_owned(),
            Self::Table => "table".to_owned(),
            Self::Machine(machine) => machine.to_string(),
        }
    }
}

/// How a wire intent was answered: a receipt that took it, a receipt that declined it, or no
/// receipt at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireIntentOutcome {
    Accepted,
    Declined,
    Refused,
}

impl WireIntentOutcome {
    pub fn key(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Declined => "declined",
            Self::Refused => "refused",
        }
    }
}

/// What the store said about a fault, beyond its class: the step of a commit that left its outcome
/// unknown and the cause the store gave. Closed keys; both absent when the class says it all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FaultDetail {
    pub step: Option<&'static str>,
    pub store_cause: Option<&'static str>,
}

/// One audited dev call or commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineAudit {
    Input {
        sender: Sender,
        kind: &'static str,
        operation: OperationId,
        result: SubmitResult,
        /// How many inputs wait in the lane it was admitted to, itself included; `None` when it
        /// was refused.
        lane_depth: Option<usize>,
    },
    /// One input ran to its end: how long it waited in its lane, how long its step took on the
    /// owner's clock, and how it ended once its batch was saved or failed.
    Served {
        operation: OperationId,
        waited_ms: u64,
        step_ms: u64,
        outcome: OutcomeKind,
    },
    /// One wire intent and its answer. `operation` is absent when the intent was refused before
    /// its id was read; `code` is the decline code or the refusal's key, a closed key either way.
    WireIntent {
        seat: u64,
        operation: Option<OperationId>,
        outcome: WireIntentOutcome,
        code: Option<&'static str>,
    },
    /// A `MachineView` served to a TV or a phone, and its size on the wire.
    WireView {
        audience: Audience,
        revision: u64,
        bytes: usize,
    },
    /// An inspect report was built for an audience.
    Inspect {
        report: InspectName,
        audience: InspectAudience,
    },
    /// `chaos` with no words: how many faults are in force.
    ChaosShow {
        in_force: usize,
    },
    Viable {
        seat: u64,
        count: usize,
    },
    Dump {
        revision: u64,
        commit: u64,
        of: DumpOf,
    },
    Force {
        machine: MachineId,
        state: StateName,
        revision: u64,
    },
    /// A forced change that was refused. `machine` is absent when the name given was not a valid
    /// name, which is all that may be said about it.
    ForceRefused {
        machine: Option<MachineId>,
        cause: &'static str,
    },
    Projection {
        audience: Audience,
        revision: u64,
    },
    Queue {
        verb: &'static str,
        served: usize,
    },
    Describe,
    Health,
    Clock {
        verb: &'static str,
        now_ms: u64,
    },
    Dice {
        verb: &'static str,
        values: usize,
    },
    Chaos {
        dependency: &'static str,
        fault: &'static str,
        count: u32,
    },
    /// The owner could not serve: the queue is not able to number another input.
    Stalled {
        cause: &'static str,
    },
    /// The owner ended in an orderly way, with this many admitted inputs never served.
    Stopped {
        dropped_inputs: usize,
    },
    /// The owner thread panicked. Nothing of the panic's message is recorded: it may hold text.
    Panicked,
    Broker {
        verb: &'static str,
        purpose: Option<PurposeName>,
    },
    Committed {
        commit: u64,
        revision: u64,
        generation: u64,
        inputs: usize,
        bytes: usize,
        /// Handoff to answer, on the storage clock.
        ms: u64,
        /// Building the checkpoint document on the owner thread.
        build_ms: u64,
        policy: &'static str,
    },
    NothingToCommit {
        inputs: usize,
    },
    CommitFailed {
        inputs: usize,
        cause: StoreCause,
        discarded_events: usize,
    },
    /// The store will never take the batch's checkpoint.
    CommitRejected {
        inputs: usize,
        cause: CheckpointError,
    },
    /// A write has been out past `commit_alarm_ms`.
    CommitAlarm {
        attempt: u64,
        waited_ms: u64,
    },
    /// The owner faulted: the host ends.
    CommitFault {
        attempt: u64,
        class: FaultClass,
        cause: &'static str,
        /// What the store said, when it said more than the class does.
        detail: FaultDetail,
    },
    /// An answer arrived after the owner faulted.
    CommitLateAnswer {
        attempt: u64,
        outcome: &'static str,
    },
    /// Work was ended by a fence before it was committed.
    CommitSuperseded {
        operation: OperationId,
        verdict: &'static str,
    },
    /// Work was parked behind `keys` holds.
    CommitHeld {
        operation: OperationId,
        keys: usize,
    },
    /// Work could not be parked: the parking bounds are full.
    CommitParkFull {
        operation: OperationId,
    },
    /// A fence update was applied. `value` is the counter it raised, when it raised one.
    FenceUpdated {
        update: &'static str,
        key: &'static str,
        value: Option<u64>,
    },
    /// The store opened: what it held and how long that took.
    StoreOpened {
        outcome: &'static str,
        generation: u64,
        durability: &'static str,
        open_ms: u64,
    },
    StoreSwept {
        generation: u64,
        deleted: usize,
        kept: usize,
        more: bool,
    },
    StoreSweepFailed {
        generation: u64,
        cause: StoreCause,
    },
    StoreChainCut {
        generation: u64,
        cause: CorruptCause,
    },
    StorePinExpired {
        generation: u64,
        version: u64,
    },
    /// The host is ending because the engine did: the closed cause and the exit code.
    HostEngineEnded {
        cause: &'static str,
        exit: u8,
    },
    /// New input was refused `table_busy` while the owner backs off from a failed commit.
    BackingOff {
        operation: OperationId,
        retry_after_ms: u64,
    },
    /// `history` was read: how many records it showed.
    History {
        count: usize,
    },
    /// `trace` was read: the operation and how many events of it were retained.
    Trace {
        operation: OperationId,
        events: usize,
    },
    /// `config show` or `config set`. `setting` and `value` are present for a change, and the
    /// setting is always one of the closed list of names, never a name from the request.
    Config {
        verb: &'static str,
        setting: Option<&'static str>,
        value: Option<u32>,
    },
    /// A `config set` that was refused. `setting` is absent when the name given is not a setting.
    ConfigRefused {
        setting: Option<&'static str>,
        cause: &'static str,
    },
    /// `replay` ran and replayed this many turns.
    Replayed {
        turns: u64,
    },
    /// `replay` was asked for and refused with `cause`, a closed key (`not_supported_yet` until
    /// C7's replay is behind the seam).
    ReplayRefused {
        cause: &'static str,
    },
    /// The world changes of one batch (F2): how many were taken into the commit and how many were
    /// refused because the document had moved since their plan read it. The commit itself is the
    /// `COMMIT` line that follows.
    WorldChanged {
        taken: usize,
        conflicts: usize,
    },
}

impl EngineAudit {
    pub fn area(&self) -> &'static str {
        match self {
            Self::Committed { .. }
            | Self::NothingToCommit { .. }
            | Self::CommitFailed { .. }
            | Self::CommitRejected { .. }
            | Self::CommitAlarm { .. }
            | Self::CommitFault { .. }
            | Self::CommitLateAnswer { .. }
            | Self::CommitSuperseded { .. }
            | Self::CommitHeld { .. }
            | Self::CommitParkFull { .. }
            | Self::BackingOff { .. } => "COMMIT",
            Self::FenceUpdated { .. } => "FENCE",
            Self::StoreOpened { .. }
            | Self::StoreSwept { .. }
            | Self::StoreSweepFailed { .. }
            | Self::StoreChainCut { .. }
            | Self::StorePinExpired { .. } => "STORE",
            Self::HostEngineEnded { .. } => "HOST",
            _ => "ENGINE",
        }
    }

    /// The whole line, `AREA verb key=value ...`.
    pub fn render_audit_line(&self) -> String {
        let mut line = String::with_capacity(128);
        // Writing into a String cannot fail, so the result carries no information.
        let _ = self.write_line(&mut line);
        line
    }

    fn write_line(&self, out: &mut String) -> std::fmt::Result {
        write!(out, "{} ", self.area())?;
        match self {
            Self::Input {
                sender,
                kind,
                operation,
                result,
                lane_depth,
            } => {
                write!(
                    out,
                    "input sender={} kind={kind} operation_id={operation} result={} lane_depth=",
                    sender_label(*sender),
                    result.key()
                )?;
                write_or_dash(out, *lane_depth)
            }
            Self::Served {
                operation,
                waited_ms,
                step_ms,
                outcome,
            } => write!(
                out,
                "served operation={operation} waited_ms={waited_ms} step_ms={step_ms} outcome={}",
                outcome.key()
            ),
            Self::WireIntent {
                seat,
                operation,
                outcome,
                code,
            } => {
                write!(out, "wire_intent seat={seat} operation=")?;
                write_or_dash(out, operation.as_ref())?;
                write!(out, " outcome={} code=", outcome.key())?;
                write_or_dash(out, *code)
            }
            Self::WireView {
                audience,
                revision,
                bytes,
            } => write!(
                out,
                "wire_view audience={} revision={revision} bytes={bytes}",
                audience_label(*audience)
            ),
            Self::Inspect { report, audience } => write!(
                out,
                "inspect report={} audience={}",
                report.key(),
                inspect_audience_word(*audience)
            ),
            Self::ChaosShow { in_force } => write!(out, "chaos verb=show in_force={in_force}"),
            Self::Viable { seat, count } => write!(out, "viable seat={seat} count={count}"),
            Self::Dump {
                revision,
                commit,
                of,
            } => write!(
                out,
                "dump revision={revision} commit={commit} of={}",
                of.label()
            ),
            Self::Force {
                machine,
                state,
                revision,
            } => write!(
                out,
                "force machine={machine} state={state} driven=true revision={revision}"
            ),
            Self::ForceRefused { machine, cause } => {
                let machine = machine
                    .as_ref()
                    .map_or_else(|| "invalid_name".to_owned(), ToString::to_string);
                write!(out, "force_refused machine={machine} cause={cause}")
            }
            Self::Projection { audience, revision } => write!(
                out,
                "projection audience={} revision={revision}",
                audience_label(*audience)
            ),
            Self::Queue { verb, served } => write!(out, "queue verb={verb} served={served}"),
            Self::Describe => out.write_str("describe"),
            Self::Health => out.write_str("health"),
            Self::Clock { verb, now_ms } => {
                write!(out, "clock verb={verb} now_ms={now_ms} driven=true")
            }
            Self::Dice { verb, values } => {
                write!(out, "dice verb={verb} values={values} driven=true")
            }
            Self::Chaos {
                dependency,
                fault,
                count,
            } => write!(
                out,
                "chaos dependency={dependency} fault={fault} count={count} driven=true"
            ),
            Self::Stalled { cause } => write!(out, "stalled cause={cause}"),
            Self::Stopped { dropped_inputs } => {
                write!(out, "stopped cause=closed dropped_inputs={dropped_inputs}")
            }
            Self::Panicked => out.write_str("stopped cause=panic"),
            Self::Broker { verb, purpose } => {
                write!(out, "broker verb={verb}")?;
                if let Some(purpose) = purpose {
                    write!(out, " purpose={purpose}")?;
                }
                Ok(())
            }
            Self::Committed {
                commit,
                revision,
                generation,
                inputs,
                bytes,
                ms,
                build_ms,
                policy,
            } => write!(
                out,
                "applied commit={commit} revision={revision} generation={generation} \
                 inputs={inputs} bytes={bytes} ms={ms} build_ms={build_ms} policy={policy}"
            ),
            Self::NothingToCommit { inputs } => write!(out, "none inputs={inputs}"),
            Self::CommitFailed {
                inputs,
                cause,
                discarded_events,
            } => write!(
                out,
                "failed inputs={inputs} cause={} discarded_events={discarded_events}",
                cause.key()
            ),
            Self::CommitRejected { inputs, cause } => {
                write!(out, "rejected inputs={inputs} cause={}", cause.key())
            }
            Self::CommitAlarm { attempt, waited_ms } => {
                write!(out, "alarm attempt={attempt} waited_ms={waited_ms}")
            }
            Self::CommitFault {
                attempt,
                class,
                cause,
                detail,
            } => {
                write!(
                    out,
                    "fault attempt={attempt} class={} cause={cause}",
                    class.key()
                )?;
                if let Some(step) = detail.step {
                    write!(out, " step={step}")?;
                }
                if let Some(store_cause) = detail.store_cause {
                    write!(out, " store_cause={store_cause}")?;
                }
                Ok(())
            }
            Self::CommitLateAnswer { attempt, outcome } => {
                write!(out, "late_answer attempt={attempt} outcome={outcome}")
            }
            Self::CommitSuperseded { operation, verdict } => {
                write!(out, "superseded operation_id={operation} verdict={verdict}")
            }
            Self::CommitHeld { operation, keys } => {
                write!(out, "held operation_id={operation} keys={keys}")
            }
            Self::CommitParkFull { operation } => {
                write!(out, "park_full operation_id={operation}")
            }
            Self::FenceUpdated { update, key, value } => {
                write!(out, "update update={update} key={key} value=")?;
                write_or_dash(out, *value)
            }
            Self::StoreOpened {
                outcome,
                generation,
                durability,
                open_ms,
            } => write!(
                out,
                "opened outcome={outcome} generation={generation} durability={durability} \
                 open_ms={open_ms}"
            ),
            Self::StoreSwept {
                generation,
                deleted,
                kept,
                more,
            } => write!(
                out,
                "swept generation={generation} deleted={deleted} kept={kept} more={more}"
            ),
            Self::StoreSweepFailed { generation, cause } => write!(
                out,
                "sweep_failed generation={generation} cause={}",
                cause.key()
            ),
            Self::StoreChainCut { generation, cause } => write!(
                out,
                "chain_cut generation={generation} cause={}",
                cause.key()
            ),
            Self::StorePinExpired {
                generation,
                version,
            } => write!(out, "pin_expired generation={generation} version={version}"),
            Self::HostEngineEnded { cause, exit } => {
                write!(out, "engine_ended cause={cause} exit={exit}")
            }
            Self::BackingOff {
                operation,
                retry_after_ms,
            } => write!(
                out,
                "refused operation_id={operation} cause=backing_off retry_after_ms={retry_after_ms}"
            ),
            Self::History { count } => write!(out, "history count={count}"),
            Self::Trace { operation, events } => {
                write!(out, "trace operation_id={operation} events={events}")
            }
            Self::Config {
                verb,
                setting,
                value,
            } => {
                write!(out, "config verb={verb}")?;
                if let (Some(setting), Some(value)) = (setting, value) {
                    write!(out, " setting={setting} value={value} driven=true")?;
                }
                Ok(())
            }
            Self::ConfigRefused { setting, cause } => {
                write!(out, "config_refused")?;
                if let Some(setting) = setting {
                    write!(out, " setting={setting}")?;
                }
                write!(out, " cause={cause}")
            }
            Self::Replayed { turns } => write!(out, "replay turns={turns}"),
            Self::ReplayRefused { cause } => write!(out, "replay_refused cause={cause}"),
            Self::WorldChanged { taken, conflicts } => {
                write!(out, "world_changed taken={taken} conflicts={conflicts}")
            }
        }
    }
}

/// Writes `value`, or `-` when there is none.
fn write_or_dash(out: &mut String, value: Option<impl std::fmt::Display>) -> std::fmt::Result {
    match value {
        Some(value) => write!(out, "{value}"),
        None => out.write_str("-"),
    }
}
