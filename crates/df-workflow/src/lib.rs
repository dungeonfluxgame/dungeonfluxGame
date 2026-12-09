//! Authoritative SQLite development workflow queue, append-only devlog, and bounded artifact
//! cleanup (ADR 0001, ADR 0002, ADR 0003).
//!
//! Native tooling crate only; never enters the WASM browser closure.
#![forbid(unsafe_code)]
#![cfg(not(target_arch = "wasm32"))]

mod cleanup;
mod clock;
mod devlog;
mod error;
pub mod limits;
mod schema;
mod store;
mod types;

#[cfg(test)]
mod workflow_tests;

pub use cleanup::{
    CleanupCandidate, CleanupPlan, CleanupPolicy, CleanupReport, RetainedCandidate, RetainedReason,
    execute_cleanup, is_protected_path, plan_cleanup,
};
pub use clock::{
    FixedWorkflowClock, SystemWorkflowClock, WorkflowClock, format_utc_rfc3339, parse_utc_rfc3339,
};
pub use devlog::{
    DevlogAppendOutcome, DevlogAppendStatus, DevlogContext, DevlogEntry, DevlogEntryInput,
    DevlogQuery,
};
pub use error::{ConflictCause, EntityKind, InputCause, PolicyCause, WorkflowError};
pub use store::WorkflowStore;
pub use types::{
    AgentRole, AttemptPhase, AttemptRecord, AttemptStatus, ClaimRequest, CriterionEvidence,
    DevlogKind, EscalationDecision, EscalationTarget, EvaluationInput, EvaluationVerdict,
    EvaluatorCapabilities, FeatureKind, FeatureRecord, FeatureStatus, IntegrationInput, ModelClass,
    NewFeature, NewTask, Submission, TaskFilter, TaskRecord, TaskStage, TaskStatus, WorkDomain,
    WorkflowStatusSummary,
};
