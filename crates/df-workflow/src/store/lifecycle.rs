use rusqlite::{TransactionBehavior, params};

use crate::clock::{format_utc_rfc3339, parse_utc_rfc3339};
use crate::error::{ConflictCause, EntityKind, WorkflowError};
use crate::limits::{
    ESCALATION_ATTEMPT_THRESHOLD, MAXIMUM_ADVERSARIAL_EVALUATOR_ROUNDS, MAXIMUM_QUERY_ROWS,
};
use crate::types::{
    EscalationDecision, ModelClass, TaskRecord, TaskStatus, WorkDomain, WorkflowStatusSummary,
};

use super::WorkflowStore;
use super::sql::{
    count_query, load_task, load_task_attempts, map_sqlite_write_error, serialize_json,
    validate_id, validate_nonempty,
};

impl WorkflowStore {
    /// Abandon any live attempt on `task_id` and return the task to `pending`.
    pub fn requeue_task(
        &mut self,
        task_id: &str,
        reason: &str,
        count_unsuccessful: bool,
    ) -> Result<TaskRecord, WorkflowError> {
        validate_id("task_id", task_id)?;
        validate_nonempty("reason", reason)?;
        let now = format_utc_rfc3339(self.now_epoch_s());

        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|source| WorkflowError::Storage {
                operation: "begin_requeue_task",
                source,
            })?;

        let task = load_task(&tx, task_id)?.ok_or_else(|| WorkflowError::NotFound {
            entity: EntityKind::Task,
            id: task_id.to_owned(),
        })?;
        if matches!(task.status, TaskStatus::Done | TaskStatus::Cancelled) {
            return Err(WorkflowError::Conflict(ConflictCause::InvalidTransition));
        }

        if let Some(attempt_id) = task.active_attempt_id.as_deref() {
            let defects_json = serialize_json("defects", &[reason])?;
            let unsuccessful = i32::from(count_unsuccessful);
            tx.execute(
                "UPDATE attempts
                 SET status = 'abandoned',
                     phase = 'terminal',
                     defects_json = ?1,
                     unsuccessful_implementation = CASE
                         WHEN ?2 = 1 THEN 1
                         ELSE unsuccessful_implementation
                     END,
                     finished_at = ?3
                 WHERE id = ?4 AND status IN ('active','submitted','approved','inconclusive')",
                params![defects_json, unsuccessful, now, attempt_id],
            )
            .map_err(|source| map_sqlite_write_error("abandon_attempt_on_requeue", source))?;
        }

        tx.execute(
            "UPDATE tasks
             SET status = 'pending',
                 blocking_reason = NULL,
                 active_attempt_id = NULL,
                 updated_at = ?1
             WHERE id = ?2",
            params![now, task_id],
        )
        .map_err(|source| map_sqlite_write_error("requeue_task", source))?;

        let updated = load_task(&tx, task_id)?.ok_or_else(|| WorkflowError::NotFound {
            entity: EntityKind::Task,
            id: task_id.to_owned(),
        })?;
        tx.commit().map_err(|source| WorkflowError::Storage {
            operation: "commit_requeue_task",
            source,
        })?;

        df_observe::record_audit_line(
            "df-workflow",
            format!(
                "WORKFLOW task_requeue task={} unsuccessful={}",
                updated.id, count_unsuccessful
            ),
        );
        Ok(updated)
    }

    /// Mark a task `blocked` with a concrete non-empty blocking reason.
    pub fn block_task(&mut self, task_id: &str, reason: &str) -> Result<TaskRecord, WorkflowError> {
        validate_id("task_id", task_id)?;
        validate_nonempty("reason", reason)?;
        let now = format_utc_rfc3339(self.now_epoch_s());

        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|source| WorkflowError::Storage {
                operation: "begin_block_task",
                source,
            })?;

        let task = load_task(&tx, task_id)?.ok_or_else(|| WorkflowError::NotFound {
            entity: EntityKind::Task,
            id: task_id.to_owned(),
        })?;
        if matches!(task.status, TaskStatus::Done | TaskStatus::Cancelled) {
            return Err(WorkflowError::Conflict(ConflictCause::InvalidTransition));
        }

        if let Some(attempt_id) = task.active_attempt_id.as_deref() {
            tx.execute(
                "UPDATE attempts
                 SET status = 'abandoned', phase = 'terminal', finished_at = ?1
                 WHERE id = ?2 AND status IN ('active','submitted','approved','inconclusive')",
                params![now, attempt_id],
            )
            .map_err(|source| map_sqlite_write_error("abandon_attempt_on_block", source))?;
        }

        tx.execute(
            "UPDATE tasks
             SET status = 'blocked', blocking_reason = ?1, active_attempt_id = NULL, updated_at = ?2
             WHERE id = ?3",
            params![reason, now, task_id],
        )
        .map_err(|source| map_sqlite_write_error("block_task", source))?;

        let updated = load_task(&tx, task_id)?.ok_or_else(|| WorkflowError::NotFound {
            entity: EntityKind::Task,
            id: task_id.to_owned(),
        })?;
        tx.commit().map_err(|source| WorkflowError::Storage {
            operation: "commit_block_task",
            source,
        })?;
        Ok(updated)
    }

    /// Cancel a task and abandon any live attempt. Cancelled tasks never satisfy dependencies.
    pub fn cancel_task(&mut self, task_id: &str) -> Result<TaskRecord, WorkflowError> {
        validate_id("task_id", task_id)?;
        let now = format_utc_rfc3339(self.now_epoch_s());

        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|source| WorkflowError::Storage {
                operation: "begin_cancel_task",
                source,
            })?;

        let task = load_task(&tx, task_id)?.ok_or_else(|| WorkflowError::NotFound {
            entity: EntityKind::Task,
            id: task_id.to_owned(),
        })?;
        if task.status == TaskStatus::Done {
            return Err(WorkflowError::Conflict(ConflictCause::InvalidTransition));
        }

        if let Some(attempt_id) = task.active_attempt_id.as_deref() {
            tx.execute(
                "UPDATE attempts
                 SET status = 'abandoned', phase = 'terminal', finished_at = ?1
                 WHERE id = ?2 AND status IN ('active','submitted','approved','inconclusive')",
                params![now, attempt_id],
            )
            .map_err(|source| map_sqlite_write_error("abandon_attempt_on_cancel", source))?;
        }

        tx.execute(
            "UPDATE tasks
             SET status = 'cancelled', active_attempt_id = NULL, updated_at = ?1
             WHERE id = ?2",
            params![now, task_id],
        )
        .map_err(|source| map_sqlite_write_error("cancel_task", source))?;

        let updated = load_task(&tx, task_id)?.ok_or_else(|| WorkflowError::NotFound {
            entity: EntityKind::Task,
            id: task_id.to_owned(),
        })?;
        tx.commit().map_err(|source| WorkflowError::Storage {
            operation: "commit_cancel_task",
            source,
        })?;
        Ok(updated)
    }

    /// Compute worker escalation (2-attempt rule) and evaluator round cap (10-round rule).
    pub fn evaluate_escalation(
        &self,
        task_id: &str,
        domain: WorkDomain,
    ) -> Result<EscalationDecision, WorkflowError> {
        validate_id("task_id", task_id)?;
        let _ = self.get_task(task_id)?;
        let attempts = load_task_attempts(&self.connection, task_id)?;

        let mut unsuccessful_attempts = 0usize;
        let mut evaluator_rounds = 0usize;

        for attempt in &attempts {
            if attempt.verdict.is_some() {
                evaluator_rounds += 1;
            }
            if attempt.unsuccessful_implementation {
                let class = ModelClass::classify_model_id(&attempt.model);
                if class.is_none_or(ModelClass::counts_toward_worker_escalation) {
                    unsuccessful_attempts += 1;
                }
            }
        }

        if evaluator_rounds >= MAXIMUM_ADVERSARIAL_EVALUATOR_ROUNDS {
            return Ok(EscalationDecision::OpusFinalPass {
                evaluator_rounds,
                unsuccessful_attempts,
            });
        }
        if unsuccessful_attempts >= ESCALATION_ATTEMPT_THRESHOLD {
            return Ok(EscalationDecision::EscalateWorker {
                target: domain.escalation_target(),
                unsuccessful_attempts,
                evaluator_rounds,
            });
        }
        Ok(EscalationDecision::None {
            unsuccessful_attempts,
            evaluator_rounds,
        })
    }

    /// Return a compact summary of queue counts, active attempts, expired leases, and devlog rows.
    pub fn status_summary(&self) -> Result<WorkflowStatusSummary, WorkflowError> {
        let now_epoch_s = self.now_epoch_s();
        let features_total = count_query(&self.connection, "SELECT COUNT(*) FROM features")?;
        let features_done = count_query(
            &self.connection,
            "SELECT COUNT(*) FROM features WHERE status = 'done'",
        )?;
        let tasks_pending = count_query(
            &self.connection,
            "SELECT COUNT(*) FROM tasks WHERE status = 'pending'",
        )?;
        let tasks_running = count_query(
            &self.connection,
            "SELECT COUNT(*) FROM tasks WHERE status = 'running'",
        )?;
        let tasks_review = count_query(
            &self.connection,
            "SELECT COUNT(*) FROM tasks WHERE status = 'review'",
        )?;
        let tasks_done = count_query(
            &self.connection,
            "SELECT COUNT(*) FROM tasks WHERE status = 'done'",
        )?;
        let tasks_blocked = count_query(
            &self.connection,
            "SELECT COUNT(*) FROM tasks WHERE status = 'blocked'",
        )?;
        let tasks_cancelled = count_query(
            &self.connection,
            "SELECT COUNT(*) FROM tasks WHERE status = 'cancelled'",
        )?;
        let tasks_ready = self.list_ready_tasks(MAXIMUM_QUERY_ROWS)?.len() as u64;
        let active_attempts = count_query(
            &self.connection,
            "SELECT COUNT(*) FROM attempts \
             WHERE status IN ('active','submitted','approved','inconclusive')",
        )?;
        let devlog_entries = count_query(&self.connection, "SELECT COUNT(*) FROM devlog")?;

        let mut lease_stmt = self
            .connection
            .prepare(
                "SELECT lease_expires_at FROM attempts
                 WHERE status IN ('active','submitted','approved','inconclusive')",
            )
            .map_err(|source| WorkflowError::Storage {
                operation: "prepare_expired_leases",
                source,
            })?;
        let lease_rows = lease_stmt
            .query_map([], |row| row.get::<_, Option<String>>(0))
            .map_err(|source| WorkflowError::Storage {
                operation: "query_expired_leases",
                source,
            })?;
        let mut expired_leases = 0u64;
        for row in lease_rows {
            let expires_at = row.map_err(|source| WorkflowError::Storage {
                operation: "read_lease_expiry",
                source,
            })?;
            if expires_at
                .as_deref()
                .and_then(parse_utc_rfc3339)
                .is_none_or(|expiry| expiry <= now_epoch_s)
            {
                expired_leases += 1;
            }
        }

        Ok(WorkflowStatusSummary {
            features_total,
            features_done,
            tasks_pending,
            tasks_ready,
            tasks_running,
            tasks_review,
            tasks_done,
            tasks_blocked,
            tasks_cancelled,
            active_attempts,
            expired_leases,
            devlog_entries,
        })
    }
}
