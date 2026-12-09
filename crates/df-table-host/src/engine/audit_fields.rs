//! The structured rendering of an `EngineAudit` line: the same call, the same fields, as typed
//! attributes for the host's event sink.
//!
//! `EngineAudit` writes its `ENGINE verb key=value` line in `audit.rs`; this file writes the same
//! record's attributes from the same value, with an exhaustive `match`, so a variant added to the
//! audit without its attributes does not compile and the line and the record cannot disagree. The
//! line is never parsed. A line about one input names its operation (`df.operation`), which is how
//! `trace` finds the host's own record of an input beside the table's events for it; a commit
//! covers a batch and names none.

use super::audit::{EngineAudit, WireIntentOutcome};
use super::labels::sender_label;
use super::projection_adapter::audience_label;
use super::request::inspect_audience_word;
use crate::observe::{AttributeValue, HostEventSink, RecordClass, RecordDraft, RecordSeverity};

pub(super) fn text(value: &str) -> AttributeValue {
    AttributeValue::Text(value.to_owned())
}

pub(super) fn whole(value: impl TryInto<i64>) -> AttributeValue {
    AttributeValue::Whole(value.try_into().unwrap_or(i64::MAX))
}

/// What one audit variant contributes to its record, beyond its line.
struct Parts {
    /// The OTEL event name.
    name: &'static str,
    /// The verb as `df.event` carries it.
    kind: &'static str,
    severity: RecordSeverity,
    operation: Option<String>,
    fields: Vec<(&'static str, AttributeValue)>,
}

impl Parts {
    fn new(name: &'static str, kind: &'static str) -> Self {
        Self {
            name,
            kind,
            severity: RecordSeverity::Info,
            operation: None,
            fields: Vec::new(),
        }
    }

    fn field(mut self, name: &'static str, value: AttributeValue) -> Self {
        self.fields.push((name, value));
        self
    }

    fn severity(mut self, severity: RecordSeverity) -> Self {
        self.severity = severity;
        self
    }

    fn operation(mut self, operation: String) -> Self {
        self.operation = Some(operation);
        self
    }

    fn driven(self) -> Self {
        self.field("driven", AttributeValue::Flag(true))
    }
}

impl EngineAudit {
    fn parts(&self) -> Parts {
        match self {
            Self::Input {
                sender,
                kind,
                operation,
                result,
                lane_depth,
            } => {
                let parts = Parts::new("engine.input", "input")
                    .operation(operation.to_string())
                    .field("sender", AttributeValue::Text(sender_label(*sender)))
                    .field("input_kind", text(kind))
                    .field("result", text(result.key()));
                match lane_depth {
                    Some(depth) => parts.field("lane_depth", whole(*depth)),
                    None => parts,
                }
            }
            Self::Served {
                operation,
                waited_ms,
                step_ms,
                outcome,
            } => Parts::new("engine.served", "served")
                .operation(operation.to_string())
                .field("waited_ms", whole(*waited_ms))
                .field("step_ms", whole(*step_ms))
                .field("outcome", text(outcome.key())),
            Self::WireIntent {
                seat,
                operation,
                outcome,
                code,
            } => {
                let severity = match outcome {
                    WireIntentOutcome::Accepted | WireIntentOutcome::Declined => {
                        RecordSeverity::Info
                    }
                    WireIntentOutcome::Refused => RecordSeverity::Warn,
                };
                let parts = Parts::new("engine.wire_intent", "wire_intent")
                    .severity(severity)
                    .field("seat", whole(*seat))
                    .field("outcome", text(outcome.key()));
                let parts = match operation {
                    Some(operation) => parts.operation(operation.to_string()),
                    None => parts,
                };
                match code {
                    Some(code) => parts.field("code", text(code)),
                    None => parts,
                }
            }
            Self::WireView {
                audience,
                revision,
                bytes,
            } => Parts::new("engine.wire_view", "wire_view")
                .field("audience", AttributeValue::Text(audience_label(*audience)))
                .field("revision", whole(*revision))
                .field("bytes", whole(*bytes)),
            Self::Inspect { report, audience } => Parts::new("engine.inspect", "inspect")
                .field("report", text(report.key()))
                .field(
                    "audience",
                    AttributeValue::Text(inspect_audience_word(*audience)),
                ),
            Self::ChaosShow { in_force } => Parts::new("engine.chaos", "chaos")
                .field("verb", text("show"))
                .field("in_force", whole(*in_force)),
            Self::Viable { seat, count } => Parts::new("engine.viable", "viable")
                .field("seat", whole(*seat))
                .field("count", whole(*count)),
            Self::Dump {
                revision,
                commit,
                of,
            } => Parts::new("engine.dump", "dump")
                .field("revision", whole(*revision))
                .field("commit", whole(*commit))
                .field("of", AttributeValue::Text(of.label())),
            Self::Force {
                machine,
                state,
                revision,
            } => Parts::new("engine.force", "force")
                .field("machine", AttributeValue::Text(machine.to_string()))
                .field("state", AttributeValue::Text(state.to_string()))
                .field("revision", whole(*revision))
                .driven(),
            Self::ForceRefused { machine, cause } => {
                Parts::new("engine.force_refused", "force_refused")
                    .severity(RecordSeverity::Warn)
                    .field(
                        "machine",
                        AttributeValue::Text(
                            machine
                                .as_ref()
                                .map_or_else(|| "invalid_name".to_owned(), ToString::to_string),
                        ),
                    )
                    .field("cause", text(cause))
            }
            Self::Projection { audience, revision } => {
                Parts::new("engine.projection", "projection")
                    .field("audience", AttributeValue::Text(audience_label(*audience)))
                    .field("revision", whole(*revision))
            }
            Self::Queue { verb, served } => Parts::new("engine.queue", "queue")
                .field("verb", text(verb))
                .field("served", whole(*served)),
            Self::Describe => Parts::new("engine.describe", "describe"),
            Self::Health => Parts::new("engine.health", "health"),
            Self::Clock { verb, now_ms } => Parts::new("engine.clock", "clock")
                .field("verb", text(verb))
                .field("now_ms", whole(*now_ms))
                .driven(),
            Self::Dice { verb, values } => Parts::new("engine.dice", "dice")
                .field("verb", text(verb))
                .field("values", whole(*values))
                .driven(),
            Self::Chaos {
                dependency,
                fault,
                count,
            } => Parts::new("engine.chaos", "chaos")
                .field("dependency", text(dependency))
                .field("fault", text(fault))
                .field("count", whole(*count))
                .driven(),
            Self::Stalled { cause } => Parts::new("engine.stalled", "stalled")
                .severity(RecordSeverity::Error)
                .field("cause", text(cause)),
            Self::Stopped { dropped_inputs } => Parts::new("engine.stopped", "stopped")
                .field("cause", text("closed"))
                .field("dropped_inputs", whole(*dropped_inputs)),
            Self::Panicked => Parts::new("engine.stopped", "stopped")
                .severity(RecordSeverity::Error)
                .field("cause", text("panic")),
            Self::Broker { verb, purpose } => {
                let parts = Parts::new("engine.broker", "broker").field("verb", text(verb));
                match purpose {
                    Some(purpose) => {
                        parts.field("purpose", AttributeValue::Text(purpose.to_string()))
                    }
                    None => parts,
                }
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
            } => Parts::new("commit.applied", "applied")
                .field("commit", whole(*commit))
                .field("revision", whole(*revision))
                .field("generation", whole(*generation))
                .field("inputs", whole(*inputs))
                .field("bytes", whole(*bytes))
                .field("ms", whole(*ms))
                .field("build_ms", whole(*build_ms))
                .field("policy", text(policy)),
            Self::NothingToCommit { inputs } => {
                Parts::new("commit.none", "none").field("inputs", whole(*inputs))
            }
            Self::CommitFailed {
                inputs,
                cause,
                discarded_events,
            } => Parts::new("commit.failed", "failed")
                .severity(RecordSeverity::Error)
                .field("inputs", whole(*inputs))
                .field("cause", text(cause.key()))
                .field("discarded_events", whole(*discarded_events)),
            Self::CommitRejected { inputs, cause } => Parts::new("commit.rejected", "rejected")
                .severity(RecordSeverity::Error)
                .field("inputs", whole(*inputs))
                .field("cause", text(cause.key())),
            Self::CommitAlarm { attempt, waited_ms } => Parts::new("commit.alarm", "alarm")
                .severity(RecordSeverity::Warn)
                .field("attempt", whole(*attempt))
                .field("waited_ms", whole(*waited_ms)),
            Self::CommitFault {
                attempt,
                class,
                cause,
                detail,
            } => {
                let mut parts = Parts::new("commit.fault", "fault")
                    .severity(RecordSeverity::Error)
                    .field("attempt", whole(*attempt))
                    .field("class", text(class.key()))
                    .field("cause", text(cause));
                if let Some(step) = detail.step {
                    parts = parts.field("step", text(step));
                }
                if let Some(store_cause) = detail.store_cause {
                    parts = parts.field("store_cause", text(store_cause));
                }
                parts
            }
            Self::CommitLateAnswer { attempt, outcome } => {
                Parts::new("commit.late_answer", "late_answer")
                    .severity(RecordSeverity::Warn)
                    .field("attempt", whole(*attempt))
                    .field("outcome", text(outcome))
            }
            Self::CommitSuperseded { operation, verdict } => {
                Parts::new("commit.superseded", "superseded")
                    .operation(operation.to_string())
                    .field("verdict", text(verdict))
            }
            Self::CommitHeld { operation, keys } => Parts::new("commit.held", "held")
                .operation(operation.to_string())
                .field("keys", whole(*keys)),
            Self::CommitParkFull { operation } => Parts::new("commit.park_full", "park_full")
                .severity(RecordSeverity::Warn)
                .operation(operation.to_string()),
            Self::FenceUpdated { update, key, value } => {
                let parts = Parts::new("fence.update", "update")
                    .field("update", text(update))
                    .field("key", text(key));
                match value {
                    Some(value) => parts.field("value", whole(*value)),
                    None => parts,
                }
            }
            Self::StoreOpened {
                outcome,
                generation,
                durability,
                open_ms,
            } => Parts::new("store.opened", "opened")
                .field("outcome", text(outcome))
                .field("generation", whole(*generation))
                .field("durability", text(durability))
                .field("open_ms", whole(*open_ms)),
            Self::StoreSwept {
                generation,
                deleted,
                kept,
                more,
            } => Parts::new("store.swept", "swept")
                .field("generation", whole(*generation))
                .field("deleted", whole(*deleted))
                .field("kept", whole(*kept))
                .field("more", AttributeValue::Flag(*more)),
            Self::StoreSweepFailed { generation, cause } => {
                Parts::new("store.sweep_failed", "sweep_failed")
                    .severity(RecordSeverity::Warn)
                    .field("generation", whole(*generation))
                    .field("cause", text(cause.key()))
            }
            Self::StoreChainCut { generation, cause } => Parts::new("store.chain_cut", "chain_cut")
                .severity(RecordSeverity::Warn)
                .field("generation", whole(*generation))
                .field("cause", text(cause.key())),
            Self::HostEngineEnded { cause, exit } => {
                Parts::new("host.engine_ended", "engine_ended")
                    .severity(RecordSeverity::Error)
                    .field("cause", text(cause))
                    .field("exit", whole(*exit))
            }
            Self::StorePinExpired {
                generation,
                version,
            } => Parts::new("store.pin_expired", "pin_expired")
                .field("generation", whole(*generation))
                .field("version", whole(*version)),
            Self::BackingOff {
                operation,
                retry_after_ms,
            } => Parts::new("commit.refused", "refused")
                .severity(RecordSeverity::Warn)
                .operation(operation.to_string())
                .field("cause", text("backing_off"))
                .field("retry_after_ms", whole(*retry_after_ms)),
            Self::History { count } => {
                Parts::new("engine.history", "history").field("count", whole(*count))
            }
            Self::Trace { operation, events } => Parts::new("engine.trace", "trace")
                .operation(operation.to_string())
                .field("events", whole(*events)),
            Self::Config {
                verb,
                setting,
                value,
            } => {
                let parts = Parts::new("engine.config", "config").field("verb", text(verb));
                match (setting, value) {
                    (Some(setting), Some(value)) => parts
                        .field("setting", text(setting))
                        .field("value", whole(*value))
                        .driven(),
                    _ => parts,
                }
            }
            Self::ConfigRefused { setting, cause } => {
                let parts = Parts::new("engine.config_refused", "config_refused")
                    .severity(RecordSeverity::Warn)
                    .field("cause", text(cause));
                match setting {
                    Some(setting) => parts.field("setting", text(setting)),
                    None => parts,
                }
            }
            Self::Replayed { turns } => {
                Parts::new("engine.replay", "replay").field("turns", whole(*turns))
            }
            Self::ReplayRefused { cause } => Parts::new("engine.replay_refused", "replay_refused")
                .severity(RecordSeverity::Warn)
                .field("cause", text(cause)),
            Self::WorldChanged { taken, conflicts } => {
                Parts::new("engine.world_changed", "world_changed")
                    .field("taken", whole(*taken))
                    .field("conflicts", whole(*conflicts))
            }
        }
    }

    /// The record of this line: always class A (a dev call or a commit is never sampled), with the
    /// same line the log gets.
    pub fn draft(&self) -> RecordDraft {
        let parts = self.parts();
        let mut draft = RecordDraft::new(
            RecordClass::Always,
            parts.severity,
            self.area(),
            parts.name,
            parts.kind,
            self.render_audit_line(),
        );
        if let Some(operation) = parts.operation {
            draft = draft.about_operation(operation);
        }
        for (name, value) in parts.fields {
            draft = draft.with_field(name, value);
        }
        draft
    }
}

/// Records one engine audit line through the sink: the line to the log and the record to every
/// outlet, from the one value.
pub fn record_engine(sink: &HostEventSink, audit: &EngineAudit) {
    sink.record_draft(audit.draft());
}
