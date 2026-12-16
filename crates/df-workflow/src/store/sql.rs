use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::Value;

use df_types::RevisionLabel;

use crate::clock::parse_utc_rfc3339;
use crate::error::{ConflictCause, EntityKind, InputCause, PolicyCause, WorkflowError};
use crate::types::{
    AgentRole, AttemptPhase, AttemptRecord, AttemptStatus, EvaluationInput, EvaluationVerdict,
    TaskRecord, TaskStage, TaskStatus,
};

pub(super) fn verify_live_lease(
    tx: &Transaction<'_>,
    attempt: &AttemptRecord,
    lease_token: &str,
    now_epoch_s: u64,
) -> Result<(), WorkflowError> {
    let task = load_task(tx, &attempt.task_id)?.ok_or_else(|| WorkflowError::NotFound {
        entity: EntityKind::Task,
        id: attempt.task_id.clone(),
    })?;
    if task.active_attempt_id.as_deref() != Some(attempt.id.as_str())
        || task.lease_generation != attempt.lease_generation
        || attempt.lease_token.as_deref() != Some(lease_token)
    {
        return Err(WorkflowError::Conflict(ConflictCause::LeaseMismatch));
    }
    let Some(expires_epoch_s) = attempt
        .lease_expires_at
        .as_deref()
        .and_then(parse_utc_rfc3339)
    else {
        return Err(WorkflowError::Conflict(ConflictCause::LeaseExpired));
    };
    if expires_epoch_s <= now_epoch_s {
        return Err(WorkflowError::Conflict(ConflictCause::LeaseExpired));
    }
    Ok(())
}

pub(super) fn verify_approval_policy(
    task: &TaskRecord,
    evaluation: &EvaluationInput,
) -> Result<(), WorkflowError> {
    if !evaluation.capabilities.frontier {
        return Err(WorkflowError::PolicyViolation(
            PolicyCause::MissingFrontierCapability,
        ));
    }
    if let Some(required) = task.brief.get("required_capabilities") {
        let needs_cu = required.get("computer_use").and_then(Value::as_i64) == Some(1)
            || required.get("computer_use").and_then(Value::as_bool) == Some(true);
        let needs_vision = required.get("vision").and_then(Value::as_i64) == Some(1)
            || required.get("vision").and_then(Value::as_bool) == Some(true);
        let needs_audio = required.get("audio").and_then(Value::as_i64) == Some(1)
            || required.get("audio").and_then(Value::as_bool) == Some(true);
        if (needs_cu && !evaluation.capabilities.computer_use_enabled)
            || (needs_vision && !evaluation.capabilities.vision_enabled)
            || (needs_audio && !evaluation.capabilities.audio_observation)
        {
            return Err(WorkflowError::PolicyViolation(
                PolicyCause::MissingRequiredCapability,
            ));
        }
    }
    for criterion in &task.acceptance {
        let covered = evaluation.review_evidence.iter().any(|item| {
            item.criterion == *criterion
                && item.result == "pass"
                && !item.evidence_ref.trim().is_empty()
        });
        if !covered {
            return Err(WorkflowError::PolicyViolation(
                PolicyCause::IncompleteAcceptanceEvidence,
            ));
        }
    }
    Ok(())
}

pub(super) fn collect_active_edit_areas(
    connection: &Connection,
) -> Result<HashSet<String>, WorkflowError> {
    let mut statement = connection
        .prepare("SELECT edit_areas_json FROM tasks WHERE status IN ('running', 'review')")
        .map_err(|source| WorkflowError::Storage {
            operation: "prepare_active_edit_areas",
            source,
        })?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|source| WorkflowError::Storage {
            operation: "query_active_edit_areas",
            source,
        })?;
    let mut areas = HashSet::new();
    for row in rows {
        let raw = row.map_err(|source| WorkflowError::Storage {
            operation: "read_active_edit_areas",
            source,
        })?;
        let parsed: Vec<String> =
            serde_json::from_str(&raw).map_err(|source| WorkflowError::Serialization {
                operation: "parse_edit_areas",
                source,
            })?;
        areas.extend(parsed);
    }
    Ok(areas)
}

pub(super) fn load_task(
    connection: &Connection,
    task_id: &str,
) -> Result<Option<TaskRecord>, WorkflowError> {
    connection
        .query_row(
            "SELECT id, feature_id, title, objective, stage,
                    edit_areas_json, acceptance_json, verification_json, brief_json,
                    status, blocking_reason, originating_task_id, priority,
                    source_fingerprint, created_at, updated_at,
                    lease_generation, active_attempt_id
             FROM tasks WHERE id = ?1",
            params![task_id],
            map_task_row,
        )
        .optional()
        .map_err(|source| WorkflowError::Storage {
            operation: "load_task",
            source,
        })
}

pub(super) fn load_attempt(
    connection: &Connection,
    attempt_id: &str,
) -> Result<Option<AttemptRecord>, WorkflowError> {
    connection
        .query_row(
            "SELECT id, task_id, worker, model, effort, role, status, phase,
                    lease_owner, lease_token, lease_generation,
                    brief_revision, brief_json, lease_expires_at,
                    submitted_commit, integrated_commit, source_revision, tested_revision,
                    integrated_revision, evaluator_id, evaluator_model,
                    capabilities_json, review_evidence_json, integration_evidence_json,
                    evidence_json, verdict, defects_json, started_at, finished_at,
                    unsuccessful_implementation
             FROM attempts WHERE id = ?1",
            params![attempt_id],
            map_attempt_row,
        )
        .optional()
        .map_err(|source| WorkflowError::Storage {
            operation: "load_attempt",
            source,
        })
}

pub(super) fn load_task_attempts(
    connection: &Connection,
    task_id: &str,
) -> Result<Vec<AttemptRecord>, WorkflowError> {
    let mut statement = connection
        .prepare(
            "SELECT id, task_id, worker, model, effort, role, status, phase,
                    lease_owner, lease_token, lease_generation,
                    brief_revision, brief_json, lease_expires_at,
                    submitted_commit, integrated_commit, source_revision, tested_revision,
                    integrated_revision, evaluator_id, evaluator_model,
                    capabilities_json, review_evidence_json, integration_evidence_json,
                    evidence_json, verdict, defects_json, started_at, finished_at,
                    unsuccessful_implementation
             FROM attempts
             WHERE task_id = ?1
             ORDER BY started_at ASC, id ASC",
        )
        .map_err(|source| WorkflowError::Storage {
            operation: "prepare_list_attempts",
            source,
        })?;
    let rows = statement
        .query_map(params![task_id], map_attempt_row)
        .map_err(|source| WorkflowError::Storage {
            operation: "list_attempts",
            source,
        })?;
    let mut attempts = Vec::new();
    for row in rows {
        attempts.push(row.map_err(|source| WorkflowError::Storage {
            operation: "read_attempt_row",
            source,
        })?);
    }
    Ok(attempts)
}

pub(super) fn count_query(connection: &Connection, sql: &str) -> Result<u64, WorkflowError> {
    let count: i64 = connection
        .query_row(sql, [], |row| row.get(0))
        .map_err(|source| WorkflowError::Storage {
            operation: "count_query",
            source,
        })?;
    Ok(u64::try_from(count).unwrap_or(0))
}

pub(super) fn map_task_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskRecord> {
    let stage_str: String = row.get(4)?;
    let status_str: String = row.get(9)?;
    let edit_areas_raw: String = row.get(5)?;
    let acceptance_raw: String = row.get(6)?;
    let verification_raw: String = row.get(7)?;
    let brief_raw: String = row.get(8)?;
    let priority_i64: i64 = row.get(12)?;
    let lease_gen_i64: i64 = row.get(16)?;

    let stage = TaskStage::from_key(&stage_str).ok_or_else(|| conversion_error(4, "task stage"))?;
    let status =
        TaskStatus::from_key(&status_str).ok_or_else(|| conversion_error(9, "task status"))?;
    let edit_areas = parse_json_col(&edit_areas_raw, 5)?;
    let acceptance = parse_json_col(&acceptance_raw, 6)?;
    let verification = parse_json_col(&verification_raw, 7)?;
    let brief = parse_json_col(&brief_raw, 8)?;
    let priority = u8::try_from(priority_i64).map_err(|_| conversion_error(12, "priority"))?;
    let lease_generation =
        u64::try_from(lease_gen_i64).map_err(|_| conversion_error(16, "lease_generation"))?;

    Ok(TaskRecord {
        id: row.get(0)?,
        feature_id: row.get(1)?,
        title: row.get(2)?,
        objective: row.get(3)?,
        stage,
        edit_areas,
        acceptance,
        verification,
        brief,
        status,
        blocking_reason: row.get(10)?,
        originating_task_id: row.get(11)?,
        priority,
        source_fingerprint: row.get(13)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
        lease_generation,
        active_attempt_id: row.get(17)?,
    })
}

fn map_attempt_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AttemptRecord> {
    let role_str: String = row.get(5)?;
    let status_str: String = row.get(6)?;
    let phase_str: String = row.get(7)?;
    let lease_gen_i64: i64 = row.get(10)?;
    let brief_raw: String = row.get(12)?;
    let capabilities_raw: String = row.get(21)?;
    let review_evidence_raw: String = row.get(22)?;
    let integration_evidence_raw: String = row.get(23)?;
    let evidence_raw: String = row.get(24)?;
    let verdict_opt: Option<String> = row.get(25)?;
    let defects_raw: String = row.get(26)?;
    let unsuccessful_i64: i64 = row.get(29)?;

    let role = AgentRole::from_key(&role_str).ok_or_else(|| conversion_error(5, "attempt role"))?;
    let status = AttemptStatus::from_key(&status_str)
        .ok_or_else(|| conversion_error(6, "attempt status"))?;
    let phase =
        AttemptPhase::from_key(&phase_str).ok_or_else(|| conversion_error(7, "attempt phase"))?;
    let lease_generation =
        u64::try_from(lease_gen_i64).map_err(|_| conversion_error(10, "lease_generation"))?;
    let verdict = match verdict_opt {
        Some(key) => Some(
            EvaluationVerdict::from_key(&key)
                .ok_or_else(|| conversion_error(25, "attempt verdict"))?,
        ),
        None => None,
    };

    Ok(AttemptRecord {
        id: row.get(0)?,
        task_id: row.get(1)?,
        worker: row.get(2)?,
        model: row.get(3)?,
        effort: row.get(4)?,
        role,
        status,
        phase,
        lease_owner: row.get(8)?,
        lease_token: row.get(9)?,
        lease_generation,
        brief_revision: row.get(11)?,
        brief: parse_json_col(&brief_raw, 12)?,
        lease_expires_at: row.get(13)?,
        submitted_commit: row.get(14)?,
        integrated_commit: row.get(15)?,
        source_revision: row.get(16)?,
        tested_revision: row.get(17)?,
        integrated_revision: row.get(18)?,
        evaluator_id: row.get(19)?,
        evaluator_model: row.get(20)?,
        capabilities: parse_json_col(&capabilities_raw, 21)?,
        review_evidence: parse_json_col(&review_evidence_raw, 22)?,
        integration_evidence: parse_json_col(&integration_evidence_raw, 23)?,
        evidence: parse_json_col(&evidence_raw, 24)?,
        verdict,
        defects: parse_json_col(&defects_raw, 26)?,
        started_at: row.get(27)?,
        finished_at: row.get(28)?,
        unsuccessful_implementation: unsuccessful_i64 != 0,
    })
}

fn parse_json_col<T: serde::de::DeserializeOwned>(raw: &str, col: usize) -> rusqlite::Result<T> {
    serde_json::from_str(raw).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(col, rusqlite::types::Type::Text, Box::new(err))
    })
}

fn conversion_error(col: usize, label: &'static str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        col,
        rusqlite::types::Type::Text,
        Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, label)),
    )
}

pub(super) fn map_sqlite_write_error(
    operation: &'static str,
    source: rusqlite::Error,
) -> WorkflowError {
    if let rusqlite::Error::SqliteFailure(err, ref message) = source {
        if let Some(text) = message.as_deref() {
            if text.contains("dependency cycle") {
                return WorkflowError::Conflict(ConflictCause::DependencyCycle);
            }
            if text.contains("superseded or expired") {
                return WorkflowError::Conflict(ConflictCause::LeaseExpired);
            }
        }
        if err.code == rusqlite::ErrorCode::ConstraintViolation
            && message
                .as_deref()
                .is_some_and(|text| text.contains("UNIQUE constraint failed"))
        {
            return WorkflowError::Conflict(ConflictCause::AlreadyExists);
        }
    }
    WorkflowError::Storage { operation, source }
}

pub(super) fn serialize_json<T: serde::Serialize>(
    operation: &'static str,
    value: &T,
) -> Result<String, WorkflowError> {
    serde_json::to_string(value)
        .map_err(|source| WorkflowError::Serialization { operation, source })
}

pub(super) fn validate_id(field: &'static str, value: &str) -> Result<(), WorkflowError> {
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

pub(super) fn validate_nonempty(field: &'static str, value: &str) -> Result<(), WorkflowError> {
    if value.trim().is_empty() {
        return Err(WorkflowError::InvalidInput {
            field,
            cause: InputCause::Empty,
        });
    }
    Ok(())
}

pub(super) fn validate_nonempty_list(
    field: &'static str,
    values: &[String],
) -> Result<(), WorkflowError> {
    if values.is_empty() || values.iter().any(|item| item.trim().is_empty()) {
        return Err(WorkflowError::InvalidInput {
            field,
            cause: InputCause::Empty,
        });
    }
    Ok(())
}

pub(super) fn validate_priority(priority: u8) -> Result<(), WorkflowError> {
    if priority > 100 {
        return Err(WorkflowError::InvalidInput {
            field: "priority",
            cause: InputCause::OutOfRange,
        });
    }
    Ok(())
}

pub(super) fn validate_revision(field: &'static str, value: &str) -> Result<(), WorkflowError> {
    RevisionLabel::new(Some(value)).map_err(|_| WorkflowError::InvalidInput {
        field,
        cause: InputCause::InvalidRevision,
    })?;
    Ok(())
}
