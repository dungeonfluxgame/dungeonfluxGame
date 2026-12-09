//! Append-only development log contracts and SQLite persistence (ADR 0003).
//!
//! Appending a devlog entry never mutates queue state (`features`, `tasks`, `dependencies`,
//! or `attempts`). Retrying an identical entry ID is idempotent; conflicting payloads with
//! an existing ID are rejected so callers append linked resolutions instead.

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::clock::format_utc_rfc3339;
use crate::error::{ConflictCause, InputCause, PolicyCause, WorkflowError};
use crate::limits::{
    MAXIMUM_DEVLOG_ACTION_BYTES, MAXIMUM_DEVLOG_DETAILS_BYTES, MAXIMUM_DEVLOG_EVIDENCE_REF_BYTES,
    MAXIMUM_DEVLOG_OUTCOME_BYTES, MAXIMUM_DEVLOG_SUGGESTION_BYTES, MAXIMUM_DEVLOG_SUMMARY_BYTES,
    MAXIMUM_QUERY_ROWS,
};
use crate::store::WorkflowStore;
use crate::types::{AgentRole, DevlogKind};

/// Coordinator-supplied execution identity for a devlog write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevlogContext {
    pub agent_id: String,
    pub role: AgentRole,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub attempt_id: Option<String>,
}

/// Agent-authored observation payload for a devlog write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevlogEntryInput {
    pub id: String,
    pub kind: DevlogKind,
    pub summary: String,
    pub details: String,
    pub action: String,
    pub outcome: String,
    #[serde(default)]
    pub suggestion: Option<String>,
    #[serde(default)]
    pub related_entry_id: Option<String>,
    #[serde(default)]
    pub evidence_ref: Option<String>,
}

/// Stored devlog row returned by queries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevlogEntry {
    pub id: String,
    pub created_at: String,
    pub agent_id: String,
    pub role: AgentRole,
    pub task_id: Option<String>,
    pub attempt_id: Option<String>,
    pub kind: DevlogKind,
    pub summary: String,
    pub details: String,
    pub action: String,
    pub outcome: String,
    pub suggestion: Option<String>,
    pub related_entry_id: Option<String>,
    pub evidence_ref: Option<String>,
}

/// Whether an append wrote a new row or matched an identical existing row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevlogAppendStatus {
    Appended,
    Existing,
}

/// Result returned by `WorkflowStore::append_devlog`, matching `development/devlog.py`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevlogAppendOutcome {
    pub id: String,
    pub result: DevlogAppendStatus,
    pub queue_state_changed: bool,
}

/// Filter for querying stored devlog observations.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DevlogQuery {
    pub task_id: Option<String>,
    pub attempt_id: Option<String>,
    pub kind: Option<DevlogKind>,
    pub limit: Option<usize>,
}

impl WorkflowStore {
    /// Append one scoped devlog observation without mutating queue state.
    pub fn append_devlog(
        &mut self,
        context: &DevlogContext,
        entry: &DevlogEntryInput,
    ) -> Result<DevlogAppendOutcome, WorkflowError> {
        validate_devlog_context(context)?;
        validate_devlog_entry(entry)?;

        let created_at = format_utc_rfc3339(self.now_epoch_s());
        let tx = self
            .connection_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|source| WorkflowError::Storage {
                operation: "begin_append_devlog",
                source,
            })?;

        if let Some(attempt_id) = context.attempt_id.as_deref() {
            let attempt: Option<(String, String, Option<String>)> = tx
                .query_row(
                    "SELECT task_id, worker, evaluator_id FROM attempts WHERE id = ?1",
                    params![attempt_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()
                .map_err(|source| WorkflowError::Storage {
                    operation: "lookup_devlog_attempt",
                    source,
                })?;

            let Some((attempt_task_id, worker, evaluator_id)) = attempt else {
                return Err(WorkflowError::Conflict(ConflictCause::TaskAttemptMismatch));
            };
            if context.task_id.as_deref() != Some(attempt_task_id.as_str()) {
                return Err(WorkflowError::Conflict(ConflictCause::TaskAttemptMismatch));
            }
            if context.role != AgentRole::Coordinator
                && context.agent_id != worker
                && evaluator_id.as_deref() != Some(context.agent_id.as_str())
            {
                return Err(WorkflowError::PolicyViolation(
                    PolicyCause::AgentNotAssignedToAttempt,
                ));
            }
        }

        let existing = load_devlog_row(&tx, &entry.id)?;
        let status = if let Some(previous) = existing {
            if !devlog_matches(&previous, context, entry) {
                return Err(WorkflowError::Conflict(ConflictCause::DevlogIdMismatch));
            }
            DevlogAppendStatus::Existing
        } else {
            tx.execute(
                "INSERT INTO devlog (
                    id, created_at, agent_id, role, task_id, attempt_id,
                    kind, summary, details, action, outcome,
                    suggestion, related_entry_id, evidence_ref
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    entry.id,
                    created_at,
                    context.agent_id,
                    context.role.key(),
                    context.task_id,
                    context.attempt_id,
                    entry.kind.key(),
                    entry.summary,
                    entry.details,
                    entry.action,
                    entry.outcome,
                    entry.suggestion,
                    entry.related_entry_id,
                    entry.evidence_ref,
                ],
            )
            .map_err(|source| WorkflowError::Storage {
                operation: "insert_devlog",
                source,
            })?;
            DevlogAppendStatus::Appended
        };

        tx.commit().map_err(|source| WorkflowError::Storage {
            operation: "commit_append_devlog",
            source,
        })?;

        df_observe::record_audit_line(
            "df-workflow",
            format!(
                "WORKFLOW devlog_append id={} status={} kind={} role={}",
                entry.id,
                match status {
                    DevlogAppendStatus::Appended => "appended",
                    DevlogAppendStatus::Existing => "existing",
                },
                entry.kind.key(),
                context.role.key(),
            ),
        );

        Ok(DevlogAppendOutcome {
            id: entry.id.clone(),
            result: status,
            queue_state_changed: false,
        })
    }

    /// Query devlog entries ordered newest first, bounded by `MAXIMUM_QUERY_ROWS`.
    pub fn query_devlog(&self, query: &DevlogQuery) -> Result<Vec<DevlogEntry>, WorkflowError> {
        let limit = query
            .limit
            .unwrap_or(crate::limits::DEFAULT_QUERY_ROWS)
            .min(MAXIMUM_QUERY_ROWS);
        let limit_i64 = i64::try_from(limit).map_err(|_| WorkflowError::InvalidInput {
            field: "limit",
            cause: InputCause::OutOfRange,
        })?;

        let mut statement = self
            .connection()
            .prepare(
                "SELECT id, created_at, agent_id, role, task_id, attempt_id,
                        kind, summary, details, action, outcome,
                        suggestion, related_entry_id, evidence_ref
                 FROM devlog
                 WHERE (?1 IS NULL OR task_id = ?1)
                   AND (?2 IS NULL OR attempt_id = ?2)
                   AND (?3 IS NULL OR kind = ?3)
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?4",
            )
            .map_err(|source| WorkflowError::Storage {
                operation: "prepare_query_devlog",
                source,
            })?;

        let kind_key = query.kind.map(DevlogKind::key);
        let rows = statement
            .query_map(
                params![query.task_id, query.attempt_id, kind_key, limit_i64],
                map_devlog_row,
            )
            .map_err(|source| WorkflowError::Storage {
                operation: "query_devlog",
                source,
            })?;

        let mut entries = Vec::new();
        for row in rows {
            let entry = row.map_err(|source| WorkflowError::Storage {
                operation: "read_devlog_row",
                source,
            })?;
            entries.push(entry);
        }
        Ok(entries)
    }
}

fn validate_devlog_context(context: &DevlogContext) -> Result<(), WorkflowError> {
    validate_nonempty_trimmed("agent_id", &context.agent_id)?;
    if context.attempt_id.is_some() && context.task_id.is_none() {
        return Err(WorkflowError::InvalidInput {
            field: "task_id",
            cause: InputCause::MissingField,
        });
    }
    if let Some(task_id) = context.task_id.as_deref() {
        validate_nonempty_trimmed("task_id", task_id)?;
    }
    if let Some(attempt_id) = context.attempt_id.as_deref() {
        validate_nonempty_trimmed("attempt_id", attempt_id)?;
    }
    Ok(())
}

fn validate_devlog_entry(entry: &DevlogEntryInput) -> Result<(), WorkflowError> {
    validate_nonempty_trimmed("id", &entry.id)?;
    validate_bounded_text("summary", &entry.summary, MAXIMUM_DEVLOG_SUMMARY_BYTES)?;
    validate_bounded_text("details", &entry.details, MAXIMUM_DEVLOG_DETAILS_BYTES)?;
    validate_bounded_text("action", &entry.action, MAXIMUM_DEVLOG_ACTION_BYTES)?;
    validate_bounded_text("outcome", &entry.outcome, MAXIMUM_DEVLOG_OUTCOME_BYTES)?;
    if entry
        .suggestion
        .as_deref()
        .is_some_and(|suggestion| suggestion.len() > MAXIMUM_DEVLOG_SUGGESTION_BYTES)
    {
        return Err(WorkflowError::InvalidInput {
            field: "suggestion",
            cause: InputCause::TooLong,
        });
    }
    if entry
        .evidence_ref
        .as_deref()
        .is_some_and(|evidence_ref| evidence_ref.len() > MAXIMUM_DEVLOG_EVIDENCE_REF_BYTES)
    {
        return Err(WorkflowError::InvalidInput {
            field: "evidence_ref",
            cause: InputCause::TooLong,
        });
    }
    if let Some(related_entry_id) = entry.related_entry_id.as_deref() {
        validate_nonempty_trimmed("related_entry_id", related_entry_id)?;
    }
    Ok(())
}

fn validate_nonempty_trimmed(field: &'static str, value: &str) -> Result<(), WorkflowError> {
    if value.trim().is_empty() {
        return Err(WorkflowError::InvalidInput {
            field,
            cause: InputCause::Empty,
        });
    }
    if value != value.trim() {
        return Err(WorkflowError::InvalidInput {
            field,
            cause: InputCause::Untrimmed,
        });
    }
    Ok(())
}

fn validate_bounded_text(
    field: &'static str,
    value: &str,
    max_bytes: usize,
) -> Result<(), WorkflowError> {
    if value.trim().is_empty() {
        return Err(WorkflowError::InvalidInput {
            field,
            cause: InputCause::Empty,
        });
    }
    if value.len() > max_bytes {
        return Err(WorkflowError::InvalidInput {
            field,
            cause: InputCause::TooLong,
        });
    }
    Ok(())
}

fn load_devlog_row(
    connection: &rusqlite::Connection,
    id: &str,
) -> Result<Option<DevlogEntry>, WorkflowError> {
    connection
        .query_row(
            "SELECT id, created_at, agent_id, role, task_id, attempt_id,
                    kind, summary, details, action, outcome,
                    suggestion, related_entry_id, evidence_ref
             FROM devlog
             WHERE id = ?1",
            params![id],
            map_devlog_row,
        )
        .optional()
        .map_err(|source| WorkflowError::Storage {
            operation: "load_devlog_row",
            source,
        })
}

fn map_devlog_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DevlogEntry> {
    let role_str: String = row.get(3)?;
    let kind_str: String = row.get(6)?;
    let role = AgentRole::from_key(&role_str).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            3,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "unknown devlog role",
            )),
        )
    })?;
    let kind = DevlogKind::from_key(&kind_str).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            6,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "unknown devlog kind",
            )),
        )
    })?;
    Ok(DevlogEntry {
        id: row.get(0)?,
        created_at: row.get(1)?,
        agent_id: row.get(2)?,
        role,
        task_id: row.get(4)?,
        attempt_id: row.get(5)?,
        kind,
        summary: row.get(7)?,
        details: row.get(8)?,
        action: row.get(9)?,
        outcome: row.get(10)?,
        suggestion: row.get(11)?,
        related_entry_id: row.get(12)?,
        evidence_ref: row.get(13)?,
    })
}

fn devlog_matches(
    existing: &DevlogEntry,
    context: &DevlogContext,
    entry: &DevlogEntryInput,
) -> bool {
    existing.id == entry.id
        && existing.agent_id == context.agent_id
        && existing.role == context.role
        && existing.task_id == context.task_id
        && existing.attempt_id == context.attempt_id
        && existing.kind == entry.kind
        && existing.summary == entry.summary
        && existing.details == entry.details
        && existing.action == entry.action
        && existing.outcome == entry.outcome
        && existing.suggestion == entry.suggestion
        && existing.related_entry_id == entry.related_entry_id
        && existing.evidence_ref == entry.evidence_ref
}
