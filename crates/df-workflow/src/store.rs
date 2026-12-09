//! Authoritative SQLite workflow queue store (ADR 0001).
//!
//! All state transitions run in short `BEGIN IMMEDIATE` transactions with parameterized SQL.
//! No database transaction is ever held open across external work.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::Value;

use df_types::RevisionLabel;

use crate::clock::{SystemWorkflowClock, WorkflowClock, format_utc_rfc3339, parse_utc_rfc3339};
use crate::error::{ConflictCause, EntityKind, InputCause, PolicyCause, WorkflowError};
use crate::limits::{
    DEFAULT_QUERY_ROWS, ESCALATION_ATTEMPT_THRESHOLD, MAXIMUM_ADVERSARIAL_EVALUATOR_ROUNDS,
    MAXIMUM_LEASE_DURATION_S, MAXIMUM_QUERY_ROWS, SQLITE_BUSY_TIMEOUT_MS,
};
use crate::schema::WORKFLOW_SCHEMA_SQL;
use crate::types::{
    AgentRole, AttemptPhase, AttemptRecord, AttemptStatus, ClaimRequest, EscalationDecision,
    EvaluationInput, EvaluationVerdict, IntegrationInput, ModelClass, NewFeature, NewTask,
    Submission, TaskFilter, TaskRecord, TaskStage, TaskStatus, WorkDomain, WorkflowStatusSummary,
};

/// Authoritative SQLite-backed store for features, tasks, dependencies, attempts, and devlog.
pub struct WorkflowStore {
    connection: Connection,
    clock: Arc<dyn WorkflowClock>,
}

impl WorkflowStore {
    /// Open or create a WAL-mode workflow database at `path` using the system clock.
    pub fn open(path: &Path) -> Result<Self, WorkflowError> {
        Self::open_with_clock(path, Arc::new(SystemWorkflowClock))
    }

    /// Open or create a WAL-mode workflow database at `path` with an injected clock.
    pub fn open_with_clock(
        path: &Path,
        clock: Arc<dyn WorkflowClock>,
    ) -> Result<Self, WorkflowError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
            && !parent.exists()
        {
            std::fs::create_dir_all(parent).map_err(|source| WorkflowError::Io {
                operation: "create_database_parent_dir",
                source,
            })?;
        }
        let connection = Connection::open(path).map_err(|source| WorkflowError::Storage {
            operation: "open_workflow_db",
            source,
        })?;
        let store = Self { connection, clock };
        store.configure_connection(true)?;
        store.init_schema()?;
        Ok(store)
    }

    /// Open an in-memory workflow database with an injected clock for deterministic tests.
    pub fn open_in_memory(clock: Arc<dyn WorkflowClock>) -> Result<Self, WorkflowError> {
        let connection = Connection::open_in_memory().map_err(|source| WorkflowError::Storage {
            operation: "open_in_memory_db",
            source,
        })?;
        let store = Self { connection, clock };
        store.configure_connection(false)?;
        store.init_schema()?;
        Ok(store)
    }

    /// Initialize or idempotently verify the five-table workflow schema.
    pub fn init_schema(&self) -> Result<(), WorkflowError> {
        self.connection
            .execute_batch(WORKFLOW_SCHEMA_SQL)
            .map_err(|source| WorkflowError::Storage {
                operation: "init_schema",
                source,
            })
    }

    pub(crate) fn connection(&self) -> &Connection {
        &self.connection
    }

    pub(crate) fn connection_mut(&mut self) -> &mut Connection {
        &mut self.connection
    }

    pub(crate) fn now_epoch_s(&self) -> u64 {
        self.clock.now_epoch_s()
    }

    fn configure_connection(&self, enable_wal: bool) -> Result<(), WorkflowError> {
        self.connection
            .busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))
            .map_err(|source| WorkflowError::Storage {
                operation: "set_busy_timeout",
                source,
            })?;
        self.connection
            .pragma_update(None, "foreign_keys", "ON")
            .map_err(|source| WorkflowError::Storage {
                operation: "enable_foreign_keys",
                source,
            })?;
        if enable_wal {
            self.connection
                .pragma_update(None, "journal_mode", "WAL")
                .map_err(|source| WorkflowError::Storage {
                    operation: "enable_wal_mode",
                    source,
                })?;
        }
        Ok(())
    }

    /// Insert a new planned feature row.
    pub fn create_feature(&mut self, feature: &NewFeature) -> Result<(), WorkflowError> {
        validate_id("id", &feature.id)?;
        validate_nonempty("title", &feature.title)?;
        validate_nonempty("goal", &feature.goal)?;
        validate_nonempty_list("acceptance", &feature.acceptance)?;
        validate_priority(feature.priority)?;
        validate_nonempty("source_fingerprint", &feature.source_fingerprint)?;

        let acceptance_json = serialize_json("acceptance", &feature.acceptance)?;
        let plan_json = serialize_json("plan", &feature.plan)?;
        let now = format_utc_rfc3339(self.now_epoch_s());

        self.connection
            .execute(
                "INSERT INTO features (
                    id, kind, title, goal, acceptance_json, priority, status,
                    plan_json, source_fingerprint, created_at, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'planned', ?7, ?8, ?9, ?9)",
                params![
                    feature.id,
                    feature.kind.key(),
                    feature.title,
                    feature.goal,
                    acceptance_json,
                    i64::from(feature.priority),
                    plan_json,
                    feature.source_fingerprint,
                    now,
                ],
            )
            .map_err(|source| map_sqlite_write_error("create_feature", source))?;

        Ok(())
    }

    /// Enqueue a new pending task under an existing feature.
    pub fn enqueue_task(&mut self, task: &NewTask) -> Result<(), WorkflowError> {
        validate_id("id", &task.id)?;
        validate_id("feature_id", &task.feature_id)?;
        validate_nonempty("title", &task.title)?;
        validate_nonempty("objective", &task.objective)?;
        validate_nonempty_list("edit_areas", &task.edit_areas)?;
        validate_nonempty_list("acceptance", &task.acceptance)?;
        validate_nonempty_list("verification", &task.verification)?;
        validate_priority(task.priority)?;
        validate_nonempty("source_fingerprint", &task.source_fingerprint)?;

        let edit_areas_json = serialize_json("edit_areas", &task.edit_areas)?;
        let acceptance_json = serialize_json("acceptance", &task.acceptance)?;
        let verification_json = serialize_json("verification", &task.verification)?;
        let brief_json = serialize_json("brief", &task.brief)?;
        let now = format_utc_rfc3339(self.now_epoch_s());

        self.connection
            .execute(
                "INSERT INTO tasks (
                    id, feature_id, title, objective, stage,
                    edit_areas_json, acceptance_json, verification_json, brief_json,
                    status, blocking_reason, originating_task_id, priority,
                    source_fingerprint, created_at, updated_at
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5,
                    ?6, ?7, ?8, ?9,
                    'pending', NULL, ?10, ?11,
                    ?12, ?13, ?13
                )",
                params![
                    task.id,
                    task.feature_id,
                    task.title,
                    task.objective,
                    task.stage.key(),
                    edit_areas_json,
                    acceptance_json,
                    verification_json,
                    brief_json,
                    task.originating_task_id,
                    i64::from(task.priority),
                    task.source_fingerprint,
                    now,
                ],
            )
            .map_err(|source| map_sqlite_write_error("enqueue_task", source))?;

        df_observe::record_audit_line(
            "df-workflow",
            format!(
                "WORKFLOW task_enqueue task={} feature={} stage={}",
                task.id,
                task.feature_id,
                task.stage.key()
            ),
        );
        Ok(())
    }

    /// Add a directed prerequisite edge (`task_id` depends on `prerequisite_task_id`).
    /// Rejects self-dependencies and cycles.
    pub fn add_dependency(
        &mut self,
        task_id: &str,
        prerequisite_task_id: &str,
    ) -> Result<(), WorkflowError> {
        validate_id("task_id", task_id)?;
        validate_id("prerequisite_task_id", prerequisite_task_id)?;
        if task_id == prerequisite_task_id {
            return Err(WorkflowError::InvalidInput {
                field: "prerequisite_task_id",
                cause: InputCause::SelfDependency,
            });
        }

        self.connection
            .execute(
                "INSERT INTO dependencies (task_id, prerequisite_task_id) VALUES (?1, ?2)",
                params![task_id, prerequisite_task_id],
            )
            .map_err(|source| map_sqlite_write_error("add_dependency", source))?;
        Ok(())
    }

    /// Fetch a single task by ID.
    pub fn get_task(&self, task_id: &str) -> Result<TaskRecord, WorkflowError> {
        validate_id("task_id", task_id)?;
        load_task(&self.connection, task_id)?.ok_or_else(|| WorkflowError::NotFound {
            entity: EntityKind::Task,
            id: task_id.to_owned(),
        })
    }

    /// List tasks matching optional filters, ordered by priority descending then ID.
    pub fn list_tasks(&self, filter: &TaskFilter) -> Result<Vec<TaskRecord>, WorkflowError> {
        let limit = filter
            .limit
            .unwrap_or(DEFAULT_QUERY_ROWS)
            .min(MAXIMUM_QUERY_ROWS);
        let limit_i64 = i64::try_from(limit).map_err(|_| WorkflowError::InvalidInput {
            field: "limit",
            cause: InputCause::OutOfRange,
        })?;

        let mut statement = self
            .connection
            .prepare(
                "SELECT id, feature_id, title, objective, stage,
                        edit_areas_json, acceptance_json, verification_json, brief_json,
                        status, blocking_reason, originating_task_id, priority,
                        source_fingerprint, created_at, updated_at,
                        lease_generation, active_attempt_id
                 FROM tasks
                 WHERE (?1 IS NULL OR feature_id = ?1)
                   AND (?2 IS NULL OR status = ?2)
                   AND (?3 IS NULL OR stage = ?3)
                 ORDER BY priority DESC, id ASC
                 LIMIT ?4",
            )
            .map_err(|source| WorkflowError::Storage {
                operation: "prepare_list_tasks",
                source,
            })?;

        let status_key = filter.status.map(TaskStatus::key);
        let stage_key = filter.stage.map(TaskStage::key);
        let rows = statement
            .query_map(
                params![filter.feature_id, status_key, stage_key, limit_i64],
                map_task_row,
            )
            .map_err(|source| WorkflowError::Storage {
                operation: "list_tasks",
                source,
            })?;

        let mut tasks = Vec::new();
        for row in rows {
            tasks.push(row.map_err(|source| WorkflowError::Storage {
                operation: "read_task_row",
                source,
            })?);
        }
        Ok(tasks)
    }

    /// List pending tasks whose prerequisites are all `done` and whose edit areas do not
    /// overlap any currently `running` or `review` task.
    pub fn list_ready_tasks(&self, limit: usize) -> Result<Vec<TaskRecord>, WorkflowError> {
        let bounded = limit.min(MAXIMUM_QUERY_ROWS);
        let active_areas = collect_active_edit_areas(&self.connection)?;

        let mut statement = self
            .connection
            .prepare(
                "SELECT t.id, t.feature_id, t.title, t.objective, t.stage,
                        t.edit_areas_json, t.acceptance_json, t.verification_json, t.brief_json,
                        t.status, t.blocking_reason, t.originating_task_id, t.priority,
                        t.source_fingerprint, t.created_at, t.updated_at,
                        t.lease_generation, t.active_attempt_id
                 FROM tasks t
                 WHERE t.status = 'pending'
                   AND NOT EXISTS (
                       SELECT 1 FROM dependencies d
                       JOIN tasks p ON p.id = d.prerequisite_task_id
                       WHERE d.task_id = t.id AND p.status != 'done'
                   )
                 ORDER BY t.priority DESC, t.id ASC",
            )
            .map_err(|source| WorkflowError::Storage {
                operation: "prepare_list_ready_tasks",
                source,
            })?;

        let rows =
            statement
                .query_map([], map_task_row)
                .map_err(|source| WorkflowError::Storage {
                    operation: "list_ready_tasks",
                    source,
                })?;

        let mut ready = Vec::new();
        for row in rows {
            if ready.len() >= bounded {
                break;
            }
            let task = row.map_err(|source| WorkflowError::Storage {
                operation: "read_ready_task",
                source,
            })?;
            if !task
                .edit_areas
                .iter()
                .any(|area| active_areas.contains(area))
            {
                ready.push(task);
            }
        }
        Ok(ready)
    }

    /// List all attempts for a task in chronological order.
    pub fn list_attempts(&self, task_id: &str) -> Result<Vec<AttemptRecord>, WorkflowError> {
        validate_id("task_id", task_id)?;
        load_task_attempts(&self.connection, task_id)
    }

    /// Transactionally claim a pending task with a new attempt and bounded expiring lease.
    pub fn claim_task(&mut self, request: &ClaimRequest) -> Result<AttemptRecord, WorkflowError> {
        validate_id("attempt_id", &request.attempt_id)?;
        validate_id("task_id", &request.task_id)?;
        validate_nonempty("worker", &request.worker)?;
        validate_nonempty("model", &request.model)?;
        validate_nonempty("lease_owner", &request.lease_owner)?;
        validate_id("lease_token", &request.lease_token)?;
        validate_revision("brief_revision", &request.brief_revision)?;
        if let Some(source_revision) = request.source_revision.as_deref() {
            validate_revision("source_revision", source_revision)?;
        }
        if request.lease_duration_s == 0 || request.lease_duration_s > MAXIMUM_LEASE_DURATION_S {
            return Err(WorkflowError::InvalidInput {
                field: "lease_duration_s",
                cause: InputCause::OutOfRange,
            });
        }

        let brief_json = serialize_json("brief", &request.brief)?;
        let now_epoch_s = self.now_epoch_s();
        let now = format_utc_rfc3339(now_epoch_s);
        let lease_expires_at =
            format_utc_rfc3339(now_epoch_s.saturating_add(request.lease_duration_s));

        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|source| WorkflowError::Storage {
                operation: "begin_claim_task",
                source,
            })?;

        let task = load_task(&tx, &request.task_id)?.ok_or_else(|| WorkflowError::NotFound {
            entity: EntityKind::Task,
            id: request.task_id.clone(),
        })?;
        if task.status != TaskStatus::Pending {
            return Err(WorkflowError::Conflict(ConflictCause::TaskNotClaimable));
        }

        let incomplete_prereqs: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM dependencies d
                 JOIN tasks p ON p.id = d.prerequisite_task_id
                 WHERE d.task_id = ?1 AND p.status != 'done'",
                params![request.task_id],
                |row| row.get(0),
            )
            .map_err(|source| WorkflowError::Storage {
                operation: "check_prerequisites",
                source,
            })?;
        if incomplete_prereqs > 0 {
            return Err(WorkflowError::Conflict(
                ConflictCause::PrerequisitesIncomplete,
            ));
        }

        let active_areas = collect_active_edit_areas(&tx)?;
        if task
            .edit_areas
            .iter()
            .any(|area| active_areas.contains(area))
        {
            return Err(WorkflowError::Conflict(ConflictCause::EditAreaInUse));
        }

        let next_generation = task.lease_generation.saturating_add(1);
        let next_generation_i64 =
            i64::try_from(next_generation).map_err(|_| WorkflowError::InvalidInput {
                field: "lease_generation",
                cause: InputCause::OutOfRange,
            })?;

        tx.execute(
            "INSERT INTO attempts (
                id, task_id, worker, model, effort, role, status, phase,
                lease_owner, lease_token, lease_generation,
                brief_revision, brief_json, lease_expires_at,
                source_revision, evidence_json, defects_json, started_at
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, 'active', 'implementation',
                ?7, ?8, ?9,
                ?10, ?11, ?12,
                ?13, '[]', '[]', ?14
            )",
            params![
                request.attempt_id,
                request.task_id,
                request.worker,
                request.model,
                request.effort,
                request.role.key(),
                request.lease_owner,
                request.lease_token,
                next_generation_i64,
                request.brief_revision,
                brief_json,
                lease_expires_at,
                request.source_revision,
                now,
            ],
        )
        .map_err(|source| map_sqlite_write_error("insert_attempt", source))?;

        tx.execute(
            "UPDATE tasks
             SET status = 'running', lease_generation = ?1, active_attempt_id = ?2, updated_at = ?3
             WHERE id = ?4",
            params![
                next_generation_i64,
                request.attempt_id,
                now,
                request.task_id
            ],
        )
        .map_err(|source| map_sqlite_write_error("claim_update_task", source))?;

        let attempt =
            load_attempt(&tx, &request.attempt_id)?.ok_or_else(|| WorkflowError::NotFound {
                entity: EntityKind::Attempt,
                id: request.attempt_id.clone(),
            })?;
        tx.commit().map_err(|source| WorkflowError::Storage {
            operation: "commit_claim_task",
            source,
        })?;

        df_observe::record_audit_line(
            "df-workflow",
            format!(
                "WORKFLOW task_claim task={} attempt={} worker={} model={} gen={}",
                attempt.task_id,
                attempt.id,
                attempt.worker,
                attempt.model,
                attempt.lease_generation
            ),
        );
        Ok(attempt)
    }

    /// Renew an active lease for the current attempt owner.
    pub fn renew_lease(
        &mut self,
        attempt_id: &str,
        lease_token: &str,
        lease_duration_s: u64,
    ) -> Result<AttemptRecord, WorkflowError> {
        validate_id("attempt_id", attempt_id)?;
        validate_id("lease_token", lease_token)?;
        if lease_duration_s == 0 || lease_duration_s > MAXIMUM_LEASE_DURATION_S {
            return Err(WorkflowError::InvalidInput {
                field: "lease_duration_s",
                cause: InputCause::OutOfRange,
            });
        }

        let now_epoch_s = self.now_epoch_s();
        let next_expiry = format_utc_rfc3339(now_epoch_s.saturating_add(lease_duration_s));
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|source| WorkflowError::Storage {
                operation: "begin_renew_lease",
                source,
            })?;

        let attempt = load_attempt(&tx, attempt_id)?.ok_or_else(|| WorkflowError::NotFound {
            entity: EntityKind::Attempt,
            id: attempt_id.to_owned(),
        })?;
        verify_live_lease(&tx, &attempt, lease_token, now_epoch_s)?;

        tx.execute(
            "UPDATE attempts SET lease_expires_at = ?1 WHERE id = ?2",
            params![next_expiry, attempt_id],
        )
        .map_err(|source| map_sqlite_write_error("renew_lease", source))?;

        let updated = load_attempt(&tx, attempt_id)?.ok_or_else(|| WorkflowError::NotFound {
            entity: EntityKind::Attempt,
            id: attempt_id.to_owned(),
        })?;
        tx.commit().map_err(|source| WorkflowError::Storage {
            operation: "commit_renew_lease",
            source,
        })?;
        Ok(updated)
    }

    /// Submit a completed worker attempt for independent frontier evaluation.
    pub fn submit_attempt(
        &mut self,
        submission: &Submission,
    ) -> Result<AttemptRecord, WorkflowError> {
        validate_id("attempt_id", &submission.attempt_id)?;
        validate_id("lease_token", &submission.lease_token)?;
        if let Some(source_revision) = submission.source_revision.as_deref() {
            validate_revision("source_revision", source_revision)?;
        }
        let evidence_json = serialize_json("evidence", &submission.evidence)?;
        let now_epoch_s = self.now_epoch_s();
        let now = format_utc_rfc3339(now_epoch_s);

        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|source| WorkflowError::Storage {
                operation: "begin_submit_attempt",
                source,
            })?;

        let attempt =
            load_attempt(&tx, &submission.attempt_id)?.ok_or_else(|| WorkflowError::NotFound {
                entity: EntityKind::Attempt,
                id: submission.attempt_id.clone(),
            })?;
        if attempt.status != AttemptStatus::Active || attempt.phase != AttemptPhase::Implementation
        {
            return Err(WorkflowError::Conflict(ConflictCause::InvalidTransition));
        }
        verify_live_lease(&tx, &attempt, &submission.lease_token, now_epoch_s)?;

        tx.execute(
            "UPDATE attempts
             SET status = 'submitted',
                 phase = 'review',
                 submitted_commit = COALESCE(?1, submitted_commit),
                 source_revision = COALESCE(?2, source_revision),
                 evidence_json = ?3
             WHERE id = ?4",
            params![
                submission.submitted_commit,
                submission.source_revision,
                evidence_json,
                submission.attempt_id,
            ],
        )
        .map_err(|source| map_sqlite_write_error("submit_update_attempt", source))?;

        tx.execute(
            "UPDATE tasks SET status = 'review', updated_at = ?1 WHERE id = ?2",
            params![now, attempt.task_id],
        )
        .map_err(|source| map_sqlite_write_error("submit_update_task", source))?;

        let updated =
            load_attempt(&tx, &submission.attempt_id)?.ok_or_else(|| WorkflowError::NotFound {
                entity: EntityKind::Attempt,
                id: submission.attempt_id.clone(),
            })?;
        tx.commit().map_err(|source| WorkflowError::Storage {
            operation: "commit_submit_attempt",
            source,
        })?;

        df_observe::record_audit_line(
            "df-workflow",
            format!(
                "WORKFLOW attempt_submit task={} attempt={} status=review",
                updated.task_id, updated.id
            ),
        );
        Ok(updated)
    }

    /// Record an independent frontier evaluator verdict (`approve`, `reject`, or `inconclusive`).
    pub fn evaluate_attempt(
        &mut self,
        evaluation: &EvaluationInput,
    ) -> Result<AttemptRecord, WorkflowError> {
        validate_id("attempt_id", &evaluation.attempt_id)?;
        validate_id("lease_token", &evaluation.lease_token)?;
        validate_nonempty("evaluator_id", &evaluation.evaluator_id)?;
        validate_nonempty("evaluator_model", &evaluation.evaluator_model)?;
        validate_revision("tested_revision", &evaluation.tested_revision)?;

        let now_epoch_s = self.now_epoch_s();
        let now = format_utc_rfc3339(now_epoch_s);
        let capabilities_json =
            serialize_json("capabilities", &evaluation.capabilities.to_schema_json())?;
        let review_evidence_json = serialize_json("review_evidence", &evaluation.review_evidence)?;
        let defects_json = serialize_json("defects", &evaluation.defects)?;

        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|source| WorkflowError::Storage {
                operation: "begin_evaluate_attempt",
                source,
            })?;

        let attempt =
            load_attempt(&tx, &evaluation.attempt_id)?.ok_or_else(|| WorkflowError::NotFound {
                entity: EntityKind::Attempt,
                id: evaluation.attempt_id.clone(),
            })?;
        if !matches!(
            attempt.status,
            AttemptStatus::Submitted | AttemptStatus::Inconclusive
        ) || attempt.phase != AttemptPhase::Review
        {
            return Err(WorkflowError::Conflict(ConflictCause::InvalidTransition));
        }
        verify_live_lease(&tx, &attempt, &evaluation.lease_token, now_epoch_s)?;

        if evaluation.evaluator_id == attempt.worker {
            return Err(WorkflowError::PolicyViolation(
                PolicyCause::EvaluatorNotIndependent,
            ));
        }

        let task = load_task(&tx, &attempt.task_id)?.ok_or_else(|| WorkflowError::NotFound {
            entity: EntityKind::Task,
            id: attempt.task_id.clone(),
        })?;

        if evaluation.verdict == EvaluationVerdict::Approve {
            verify_approval_policy(&task, evaluation)?;
        }

        let unsuccessful_flag = i32::from(
            evaluation.verdict == EvaluationVerdict::Reject
                && evaluation.unsuccessful_implementation,
        );

        match evaluation.verdict {
            EvaluationVerdict::Approve => {
                tx.execute(
                    "UPDATE attempts
                     SET status = 'approved',
                         phase = 'review',
                         evaluator_id = ?1,
                         evaluator_model = ?2,
                         tested_revision = ?3,
                         capabilities_json = ?4,
                         review_evidence_json = ?5,
                         defects_json = ?6,
                         verdict = 'approve',
                         unsuccessful_implementation = 0
                     WHERE id = ?7",
                    params![
                        evaluation.evaluator_id,
                        evaluation.evaluator_model,
                        evaluation.tested_revision,
                        capabilities_json,
                        review_evidence_json,
                        defects_json,
                        evaluation.attempt_id,
                    ],
                )
                .map_err(|source| map_sqlite_write_error("approve_attempt", source))?;
            }
            EvaluationVerdict::Inconclusive => {
                tx.execute(
                    "UPDATE attempts
                     SET status = 'inconclusive',
                         phase = 'review',
                         evaluator_id = ?1,
                         evaluator_model = ?2,
                         tested_revision = ?3,
                         capabilities_json = ?4,
                         review_evidence_json = ?5,
                         defects_json = ?6,
                         verdict = 'inconclusive'
                     WHERE id = ?7",
                    params![
                        evaluation.evaluator_id,
                        evaluation.evaluator_model,
                        evaluation.tested_revision,
                        capabilities_json,
                        review_evidence_json,
                        defects_json,
                        evaluation.attempt_id,
                    ],
                )
                .map_err(|source| map_sqlite_write_error("inconclusive_attempt", source))?;
            }
            EvaluationVerdict::Reject => {
                // Schema trigger `verdict_current_phase_fence` requires phase='review' when
                // verdict is written, and `attempt_lifecycle_update` requires status='rejected'
                // with phase='terminal'. Two updates in one atomic transaction satisfy both.
                tx.execute(
                    "UPDATE attempts
                     SET evaluator_id = ?1,
                         evaluator_model = ?2,
                         tested_revision = ?3,
                         capabilities_json = ?4,
                         review_evidence_json = ?5,
                         defects_json = ?6,
                         verdict = 'reject',
                         unsuccessful_implementation = ?7
                     WHERE id = ?8",
                    params![
                        evaluation.evaluator_id,
                        evaluation.evaluator_model,
                        evaluation.tested_revision,
                        capabilities_json,
                        review_evidence_json,
                        defects_json,
                        unsuccessful_flag,
                        evaluation.attempt_id,
                    ],
                )
                .map_err(|source| map_sqlite_write_error("reject_attempt_verdict", source))?;

                tx.execute(
                    "UPDATE attempts
                     SET status = 'rejected', phase = 'terminal', finished_at = ?1
                     WHERE id = ?2",
                    params![now, evaluation.attempt_id],
                )
                .map_err(|source| map_sqlite_write_error("reject_attempt_terminal", source))?;

                tx.execute(
                    "UPDATE tasks
                     SET status = 'pending', active_attempt_id = NULL, updated_at = ?1
                     WHERE id = ?2",
                    params![now, attempt.task_id],
                )
                .map_err(|source| map_sqlite_write_error("reject_requeue_task", source))?;
            }
        }

        let updated =
            load_attempt(&tx, &evaluation.attempt_id)?.ok_or_else(|| WorkflowError::NotFound {
                entity: EntityKind::Attempt,
                id: evaluation.attempt_id.clone(),
            })?;
        tx.commit().map_err(|source| WorkflowError::Storage {
            operation: "commit_evaluate_attempt",
            source,
        })?;

        df_observe::record_audit_line(
            "df-workflow",
            format!(
                "WORKFLOW attempt_evaluate task={} attempt={} verdict={} evaluator={}",
                updated.task_id,
                updated.id,
                evaluation.verdict.key(),
                evaluation.evaluator_id
            ),
        );
        Ok(updated)
    }

    /// Integrate an independently approved attempt and mark its task `done`.
    pub fn complete_task(
        &mut self,
        integration: &IntegrationInput,
    ) -> Result<TaskRecord, WorkflowError> {
        validate_id("attempt_id", &integration.attempt_id)?;
        validate_id("lease_token", &integration.lease_token)?;
        validate_revision("integrated_revision", &integration.integrated_revision)?;
        if integration.integration_evidence.is_empty() {
            return Err(WorkflowError::InvalidInput {
                field: "integration_evidence",
                cause: InputCause::Empty,
            });
        }
        let integration_evidence_json =
            serialize_json("integration_evidence", &integration.integration_evidence)?;
        let now_epoch_s = self.now_epoch_s();
        let now = format_utc_rfc3339(now_epoch_s);

        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|source| WorkflowError::Storage {
                operation: "begin_complete_task",
                source,
            })?;

        let attempt =
            load_attempt(&tx, &integration.attempt_id)?.ok_or_else(|| WorkflowError::NotFound {
                entity: EntityKind::Attempt,
                id: integration.attempt_id.clone(),
            })?;
        if attempt.status != AttemptStatus::Approved {
            return Err(WorkflowError::Conflict(ConflictCause::InvalidTransition));
        }
        verify_live_lease(&tx, &attempt, &integration.lease_token, now_epoch_s)?;

        if attempt.tested_revision.as_deref() != Some(integration.integrated_revision.as_str()) {
            return Err(WorkflowError::PolicyViolation(
                PolicyCause::TestedIntegratedRevisionMismatch,
            ));
        }

        // Schema requires `approved/review -> approved/integration -> integrated/terminal`.
        if attempt.phase == AttemptPhase::Review {
            tx.execute(
                "UPDATE attempts SET phase = 'integration' WHERE id = ?1",
                params![integration.attempt_id],
            )
            .map_err(|source| map_sqlite_write_error("enter_integration_phase", source))?;
        }

        tx.execute(
            "UPDATE attempts
             SET status = 'integrated',
                 phase = 'terminal',
                 integrated_commit = COALESCE(?1, integrated_commit),
                 integrated_revision = ?2,
                 integration_evidence_json = ?3,
                 finished_at = ?4
             WHERE id = ?5",
            params![
                integration.integrated_commit,
                integration.integrated_revision,
                integration_evidence_json,
                now,
                integration.attempt_id,
            ],
        )
        .map_err(|source| map_sqlite_write_error("integrate_attempt", source))?;

        tx.execute(
            "UPDATE tasks SET status = 'done', updated_at = ?1 WHERE id = ?2",
            params![now, attempt.task_id],
        )
        .map_err(|source| map_sqlite_write_error("complete_task_done", source))?;

        let task = load_task(&tx, &attempt.task_id)?.ok_or_else(|| WorkflowError::NotFound {
            entity: EntityKind::Task,
            id: attempt.task_id.clone(),
        })?;
        tx.commit().map_err(|source| WorkflowError::Storage {
            operation: "commit_complete_task",
            source,
        })?;

        df_observe::record_audit_line(
            "df-workflow",
            format!(
                "WORKFLOW task_complete task={} attempt={} rev={}",
                task.id, integration.attempt_id, integration.integrated_revision
            ),
        );
        Ok(task)
    }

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

fn verify_live_lease(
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

fn verify_approval_policy(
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

fn collect_active_edit_areas(connection: &Connection) -> Result<HashSet<String>, WorkflowError> {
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

fn load_task(connection: &Connection, task_id: &str) -> Result<Option<TaskRecord>, WorkflowError> {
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

fn load_attempt(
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

fn load_task_attempts(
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

fn count_query(connection: &Connection, sql: &str) -> Result<u64, WorkflowError> {
    let count: i64 = connection
        .query_row(sql, [], |row| row.get(0))
        .map_err(|source| WorkflowError::Storage {
            operation: "count_query",
            source,
        })?;
    Ok(u64::try_from(count).unwrap_or(0))
}

fn map_task_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskRecord> {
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

fn map_sqlite_write_error(operation: &'static str, source: rusqlite::Error) -> WorkflowError {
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

fn serialize_json<T: serde::Serialize>(
    operation: &'static str,
    value: &T,
) -> Result<String, WorkflowError> {
    serde_json::to_string(value)
        .map_err(|source| WorkflowError::Serialization { operation, source })
}

fn validate_id(field: &'static str, value: &str) -> Result<(), WorkflowError> {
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

fn validate_nonempty(field: &'static str, value: &str) -> Result<(), WorkflowError> {
    if value.trim().is_empty() {
        return Err(WorkflowError::InvalidInput {
            field,
            cause: InputCause::Empty,
        });
    }
    Ok(())
}

fn validate_nonempty_list(field: &'static str, values: &[String]) -> Result<(), WorkflowError> {
    if values.is_empty() || values.iter().any(|item| item.trim().is_empty()) {
        return Err(WorkflowError::InvalidInput {
            field,
            cause: InputCause::Empty,
        });
    }
    Ok(())
}

fn validate_priority(priority: u8) -> Result<(), WorkflowError> {
    if priority > 100 {
        return Err(WorkflowError::InvalidInput {
            field: "priority",
            cause: InputCause::OutOfRange,
        });
    }
    Ok(())
}

fn validate_revision(field: &'static str, value: &str) -> Result<(), WorkflowError> {
    RevisionLabel::new(Some(value)).map_err(|_| WorkflowError::InvalidInput {
        field,
        cause: InputCause::InvalidRevision,
    })?;
    Ok(())
}
