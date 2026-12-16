use rusqlite::params;

use crate::clock::format_utc_rfc3339;
use crate::error::{EntityKind, InputCause, WorkflowError};
use crate::limits::{DEFAULT_QUERY_ROWS, MAXIMUM_QUERY_ROWS};
use crate::types::{
    AttemptRecord, NewFeature, NewTask, TaskFilter, TaskRecord, TaskStage, TaskStatus,
};

use super::WorkflowStore;
use super::sql::{
    collect_active_edit_areas, load_task, load_task_attempts, map_sqlite_write_error, map_task_row,
    serialize_json, validate_id, validate_nonempty, validate_nonempty_list, validate_priority,
};

impl WorkflowStore {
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
}
