//! Typed errors for workflow queue, devlog, and artifact cleanup operations.

use std::fmt;

/// Entity kind referenced by a `NotFound` error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityKind {
    Feature,
    Task,
    Attempt,
    DevlogEntry,
}

impl EntityKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::Feature => "feature",
            Self::Task => "task",
            Self::Attempt => "attempt",
            Self::DevlogEntry => "devlog_entry",
        }
    }
}

/// Closed reason why caller input was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputCause {
    Empty,
    Untrimmed,
    OutOfRange,
    TooLong,
    InvalidRevision,
    InvalidEnumKey,
    InvalidJson,
    SelfDependency,
    MissingField,
    ProtectedPath,
}

/// Closed reason why a valid request conflicted with current queue or devlog state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictCause {
    AlreadyExists,
    DependencyCycle,
    PrerequisitesIncomplete,
    EditAreaInUse,
    TaskNotClaimable,
    InvalidTransition,
    LeaseMismatch,
    LeaseExpired,
    DevlogIdMismatch,
    TaskAttemptMismatch,
}

/// Closed reason why an operation violated ADR 0001/0002/0003 policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyCause {
    EvaluatorNotIndependent,
    MissingFrontierCapability,
    MissingRequiredCapability,
    IncompleteAcceptanceEvidence,
    TestedIntegratedRevisionMismatch,
    AgentNotAssignedToAttempt,
}

/// Unified error type returned by `df-workflow`.
#[derive(Debug)]
pub enum WorkflowError {
    InvalidInput {
        field: &'static str,
        cause: InputCause,
    },
    NotFound {
        entity: EntityKind,
        id: String,
    },
    Conflict(ConflictCause),
    PolicyViolation(PolicyCause),
    Storage {
        operation: &'static str,
        source: rusqlite::Error,
    },
    Serialization {
        operation: &'static str,
        source: serde_json::Error,
    },
    Io {
        operation: &'static str,
        source: std::io::Error,
    },
}

impl fmt::Display for WorkflowError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput { field, cause } => {
                write!(formatter, "invalid input for {field}: {cause:?}")
            }
            Self::NotFound { entity, id } => {
                write!(formatter, "{} not found: {id}", entity.key())
            }
            Self::Conflict(cause) => write!(formatter, "workflow state conflict: {cause:?}"),
            Self::PolicyViolation(cause) => {
                write!(formatter, "workflow policy violation: {cause:?}")
            }
            Self::Storage { operation, source } => {
                write!(
                    formatter,
                    "sqlite storage error during {operation}: {source}"
                )
            }
            Self::Serialization { operation, source } => {
                write!(
                    formatter,
                    "json serialization error during {operation}: {source}"
                )
            }
            Self::Io { operation, source } => {
                write!(formatter, "filesystem error during {operation}: {source}")
            }
        }
    }
}

impl std::error::Error for WorkflowError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Storage { source, .. } => Some(source),
            Self::Serialization { source, .. } => Some(source),
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}
