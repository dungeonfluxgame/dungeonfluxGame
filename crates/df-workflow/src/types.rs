//! Domain types, closed enums, and request/record contracts for `df-workflow`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

macro_rules! closed_key_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $($variant:ident => $key:literal),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub const fn key(self) -> &'static str {
                match self {
                    $(Self::$variant => $key),+
                }
            }

            pub fn from_key(key: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|item| item.key() == key)
            }
        }
    };
}

closed_key_enum! {
    /// Classification of a feature row in `features.kind`.
    pub enum FeatureKind {
        Capability => "capability",
        Rules => "rules",
        Crate => "crate",
        Gate => "gate",
        Slice => "slice",
        Crosscutting => "crosscutting",
        Planning => "planning",
    }
}

closed_key_enum! {
    /// Lifecycle status of a feature row in `features.status`.
    pub enum FeatureStatus {
        Planned => "planned",
        Active => "active",
        Review => "review",
        Done => "done",
        Blocked => "blocked",
        Cancelled => "cancelled",
    }
}

closed_key_enum! {
    /// Stage of a task row in `tasks.stage`.
    pub enum TaskStage {
        Resolution => "resolution",
        Design => "design",
        Implementation => "implementation",
        Acceptance => "acceptance",
        Optimization => "optimization",
        Planning => "planning",
    }
}

closed_key_enum! {
    /// Lifecycle status of a task row in `tasks.status`.
    pub enum TaskStatus {
        Pending => "pending",
        Running => "running",
        Review => "review",
        Done => "done",
        Blocked => "blocked",
        Cancelled => "cancelled",
    }
}

closed_key_enum! {
    /// Role executing an attempt or writing a devlog observation.
    pub enum AgentRole {
        Worker => "worker",
        Evaluator => "evaluator",
        Coordinator => "coordinator",
        Cleanup => "cleanup",
        Critic => "critic",
    }
}

closed_key_enum! {
    /// Lifecycle status of an attempt row in `attempts.status`.
    pub enum AttemptStatus {
        Active => "active",
        Submitted => "submitted",
        Approved => "approved",
        Rejected => "rejected",
        Inconclusive => "inconclusive",
        Integrated => "integrated",
        Abandoned => "abandoned",
    }
}

impl AttemptStatus {
    pub const fn is_live(self) -> bool {
        matches!(
            self,
            Self::Active | Self::Submitted | Self::Approved | Self::Inconclusive
        )
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Rejected | Self::Integrated | Self::Abandoned)
    }
}

closed_key_enum! {
    /// Phase of an attempt row in `attempts.phase`.
    pub enum AttemptPhase {
        Implementation => "implementation",
        Review => "review",
        Integration => "integration",
        Terminal => "terminal",
    }
}

closed_key_enum! {
    /// Independent frontier evaluator verdict in `attempts.verdict`.
    pub enum EvaluationVerdict {
        Approve => "approve",
        Reject => "reject",
        Inconclusive => "inconclusive",
    }
}

closed_key_enum! {
    /// Observation category in `devlog.kind`.
    pub enum DevlogKind {
        Confusion => "confusion",
        Error => "error",
        Defect => "defect",
        Blocker => "blocker",
        Challenge => "challenge",
        Discovery => "discovery",
        Resolution => "resolution",
    }
}

closed_key_enum! {
    /// Model family classification used for the two-attempt escalation policy (ADR 0001).
    pub enum ModelClass {
        Luna => "luna",
        Muse => "muse",
        Terra => "terra",
        Sol => "sol",
        Sonnet => "sonnet",
        Opus => "opus",
    }
}

impl ModelClass {
    /// True for economical/standard worker tiers counted toward the 2-attempt escalation rule.
    pub const fn counts_toward_worker_escalation(self) -> bool {
        matches!(self, Self::Luna | Self::Muse | Self::Terra)
    }

    /// Infer model class from a stored model identifier when explicit metadata is absent.
    pub fn classify_model_id(model: &str) -> Option<Self> {
        let lower = model.to_ascii_lowercase();
        if lower.contains("opus") {
            Some(Self::Opus)
        } else if lower.contains("sonnet") {
            Some(Self::Sonnet)
        } else if lower.contains("sol") {
            Some(Self::Sol)
        } else if lower.contains("terra") {
            Some(Self::Terra)
        } else if lower.contains("muse") {
            Some(Self::Muse)
        } else if lower.contains("luna") {
            Some(Self::Luna)
        } else {
            None
        }
    }
}

closed_key_enum! {
    /// Work domain determining the escalation target under ADR 0001.
    pub enum WorkDomain {
        Logic => "logic",
        UiUx => "ui_ux",
    }
}

impl WorkDomain {
    pub const fn escalation_target(self) -> EscalationTarget {
        match self {
            Self::Logic => EscalationTarget::Sol,
            Self::UiUx => EscalationTarget::SolOrOpus,
        }
    }
}

closed_key_enum! {
    /// Required worker tier when the two-attempt escalation threshold is reached.
    pub enum EscalationTarget {
        Sol => "sol",
        SolOrOpus => "sol_or_opus",
    }
}

/// Result of evaluating ADR 0001 worker escalation and the 10-round evaluator cap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum EscalationDecision {
    /// Normal dispatch remains permitted.
    None {
        unsuccessful_attempts: usize,
        evaluator_rounds: usize,
    },
    /// Two or more unsuccessful Luna/Terra/Muse attempts reached; escalate worker tier.
    EscalateWorker {
        target: EscalationTarget,
        unsuccessful_attempts: usize,
        evaluator_rounds: usize,
    },
    /// Ten adversarial evaluator rounds reached; route directly to the Opus final pass.
    OpusFinalPass {
        evaluator_rounds: usize,
        unsuccessful_attempts: usize,
    },
}

/// Input for creating a feature row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewFeature {
    pub id: String,
    pub kind: FeatureKind,
    pub title: String,
    pub goal: String,
    pub acceptance: Vec<String>,
    pub priority: u8,
    pub plan: Value,
    pub source_fingerprint: String,
}

/// Stored feature row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeatureRecord {
    pub id: String,
    pub kind: FeatureKind,
    pub title: String,
    pub goal: String,
    pub acceptance: Vec<String>,
    pub priority: u8,
    pub status: FeatureStatus,
    pub plan: Value,
    pub source_fingerprint: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Input for enqueueing a pending task row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewTask {
    pub id: String,
    pub feature_id: String,
    pub title: String,
    pub objective: String,
    pub stage: TaskStage,
    pub edit_areas: Vec<String>,
    pub acceptance: Vec<String>,
    pub verification: Vec<String>,
    pub brief: Value,
    pub priority: u8,
    pub source_fingerprint: String,
    pub originating_task_id: Option<String>,
}

/// Stored task row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskRecord {
    pub id: String,
    pub feature_id: String,
    pub title: String,
    pub objective: String,
    pub stage: TaskStage,
    pub edit_areas: Vec<String>,
    pub acceptance: Vec<String>,
    pub verification: Vec<String>,
    pub brief: Value,
    pub status: TaskStatus,
    pub blocking_reason: Option<String>,
    pub originating_task_id: Option<String>,
    pub priority: u8,
    pub source_fingerprint: String,
    pub created_at: String,
    pub updated_at: String,
    pub lease_generation: u64,
    pub active_attempt_id: Option<String>,
}

/// Filter for listing tasks.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TaskFilter {
    pub feature_id: Option<String>,
    pub status: Option<TaskStatus>,
    pub stage: Option<TaskStage>,
    pub limit: Option<usize>,
}

/// Request to transactionally claim a pending task with a bounded lease.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaimRequest {
    pub attempt_id: String,
    pub task_id: String,
    pub worker: String,
    pub model: String,
    pub effort: Option<String>,
    pub role: AgentRole,
    pub lease_owner: String,
    pub lease_token: String,
    pub lease_duration_s: u64,
    pub brief_revision: String,
    pub brief: Value,
    pub source_revision: Option<String>,
}

/// Submission from the active worker transitioning an attempt into review.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Submission {
    pub attempt_id: String,
    pub lease_token: String,
    pub submitted_commit: Option<String>,
    pub source_revision: Option<String>,
    pub evidence: Vec<Value>,
}

/// Per-criterion evidence observed by an independent frontier evaluator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CriterionEvidence {
    pub criterion: String,
    pub result: String,
    pub evidence_ref: String,
}

/// Capabilities actually enabled on the independent frontier evaluator (ADR 0005).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvaluatorCapabilities {
    pub frontier: bool,
    pub computer_use_enabled: bool,
    pub vision_enabled: bool,
    pub audio_observation: bool,
}

impl EvaluatorCapabilities {
    pub(crate) fn to_schema_json(self) -> Value {
        serde_json::json!({
            "frontier": i32::from(self.frontier),
            "computer_use_enabled": i32::from(self.computer_use_enabled),
            "vision_enabled": i32::from(self.vision_enabled),
            "audio_observation": i32::from(self.audio_observation),
        })
    }
}

/// Independent evaluator verdict input for an attempt in review.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluationInput {
    pub attempt_id: String,
    pub lease_token: String,
    pub evaluator_id: String,
    pub evaluator_model: String,
    pub tested_revision: String,
    pub capabilities: EvaluatorCapabilities,
    pub verdict: EvaluationVerdict,
    pub review_evidence: Vec<CriterionEvidence>,
    pub defects: Vec<String>,
    /// True when rejection is an implementation defect counted toward the 2-attempt escalation.
    /// False for external environment/prerequisite failures (ADR 0001).
    pub unsuccessful_implementation: bool,
}

/// Integration completion input transitioning an approved attempt to integrated and task to done.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IntegrationInput {
    pub attempt_id: String,
    pub lease_token: String,
    pub integrated_commit: Option<String>,
    pub integrated_revision: String,
    pub integration_evidence: Vec<Value>,
}

/// Stored attempt row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttemptRecord {
    pub id: String,
    pub task_id: String,
    pub worker: String,
    pub model: String,
    pub effort: Option<String>,
    pub role: AgentRole,
    pub status: AttemptStatus,
    pub phase: AttemptPhase,
    pub lease_owner: Option<String>,
    pub lease_token: Option<String>,
    pub lease_generation: u64,
    pub brief_revision: String,
    pub brief: Value,
    pub lease_expires_at: Option<String>,
    pub submitted_commit: Option<String>,
    pub integrated_commit: Option<String>,
    pub source_revision: Option<String>,
    pub tested_revision: Option<String>,
    pub integrated_revision: Option<String>,
    pub evaluator_id: Option<String>,
    pub evaluator_model: Option<String>,
    pub capabilities: Value,
    pub review_evidence: Value,
    pub integration_evidence: Value,
    pub evidence: Value,
    pub verdict: Option<EvaluationVerdict>,
    pub defects: Value,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub unsuccessful_implementation: bool,
}

/// Compact workflow queue status summary for operators and the coordinator loop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowStatusSummary {
    pub features_total: u64,
    pub features_done: u64,
    pub tasks_pending: u64,
    pub tasks_ready: u64,
    pub tasks_running: u64,
    pub tasks_review: u64,
    pub tasks_done: u64,
    pub tasks_blocked: u64,
    pub tasks_cancelled: u64,
    pub active_attempts: u64,
    pub expired_leases: u64,
    pub devlog_entries: u64,
}
