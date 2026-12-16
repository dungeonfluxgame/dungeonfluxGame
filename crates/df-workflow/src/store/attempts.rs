use rusqlite::{TransactionBehavior, params};

use crate::clock::format_utc_rfc3339;
use crate::error::{ConflictCause, EntityKind, InputCause, PolicyCause, WorkflowError};
use crate::limits::MAXIMUM_LEASE_DURATION_S;
use crate::types::{
    AttemptPhase, AttemptRecord, AttemptStatus, ClaimRequest, EvaluationInput, EvaluationVerdict,
    IntegrationInput, Submission, TaskRecord, TaskStatus,
};

use super::WorkflowStore;
use super::sql::{
    collect_active_edit_areas, load_attempt, load_task, map_sqlite_write_error, serialize_json,
    validate_id, validate_nonempty, validate_revision, verify_approval_policy, verify_live_lease,
};

impl WorkflowStore {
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
}
