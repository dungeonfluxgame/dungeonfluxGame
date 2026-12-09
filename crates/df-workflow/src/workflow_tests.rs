//! Unit tests pinning task lifecycle, escalation/round-cap rules, idempotent devlog,
//! dependency cycle rejection, and safe artifact cleanup.

use std::fs;
use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;

use crate::cleanup::{
    CleanupPolicy, RetainedReason, execute_cleanup, is_protected_path, plan_cleanup,
};
use crate::clock::{FixedWorkflowClock, WorkflowClock, format_utc_rfc3339, parse_utc_rfc3339};
use crate::devlog::{DevlogAppendStatus, DevlogContext, DevlogEntryInput, DevlogQuery};
use crate::error::{ConflictCause, PolicyCause, WorkflowError};
use crate::store::WorkflowStore;
use crate::types::{
    AgentRole, AttemptPhase, AttemptStatus, ClaimRequest, CriterionEvidence, DevlogKind,
    EscalationDecision, EscalationTarget, EvaluationInput, EvaluationVerdict,
    EvaluatorCapabilities, FeatureKind, IntegrationInput, NewFeature, NewTask, Submission,
    TaskStage, TaskStatus, WorkDomain,
};

// Future-safe deterministic epoch (2090-01-01T00:00:00Z) so SQLite `julianday('now')`
// lease-expiry triggers always evaluate deterministically against our injected clock.
const TEST_BASE_EPOCH_S: u64 = 3_786_912_000;

fn setup_store() -> (WorkflowStore, Arc<FixedWorkflowClock>) {
    let clock = Arc::new(FixedWorkflowClock::new(TEST_BASE_EPOCH_S));
    let clock_dyn: Arc<dyn WorkflowClock> = Arc::<FixedWorkflowClock>::clone(&clock);
    let mut store = WorkflowStore::open_in_memory(clock_dyn).unwrap();
    store
        .create_feature(&NewFeature {
            id: "feat-workflow".to_owned(),
            kind: FeatureKind::Crate,
            title: "Workflow queue".to_owned(),
            goal: "Track tasks, attempts, devlog, and cleanup".to_owned(),
            acceptance: vec!["queue lifecycle works".to_owned()],
            priority: 80,
            plan: json!({"phase": "foundation"}),
            source_fingerprint: "sha256:test-feature".to_owned(),
        })
        .unwrap();
    (store, clock)
}

fn sample_task(id: &str, edit_areas: &[&str]) -> NewTask {
    NewTask {
        id: id.to_owned(),
        feature_id: "feat-workflow".to_owned(),
        title: format!("Task {id}"),
        objective: "Implement bounded behavior".to_owned(),
        stage: TaskStage::Implementation,
        edit_areas: edit_areas.iter().map(|area| (*area).to_owned()).collect(),
        acceptance: vec!["passes unit tests".to_owned()],
        verification: vec!["cargo test -p df-workflow".to_owned()],
        brief: json!({
            "dispatch_ready": 1,
            "record_role": "atomic",
            "scope_status": "frozen",
            "required_capabilities": {
                "computer_use": 0,
                "vision": 0,
                "audio": 0
            }
        }),
        priority: 70,
        source_fingerprint: "sha256:test-task".to_owned(),
        originating_task_id: None,
    }
}

fn sample_claim(attempt_id: &str, task_id: &str, worker: &str, model: &str) -> ClaimRequest {
    ClaimRequest {
        attempt_id: attempt_id.to_owned(),
        task_id: task_id.to_owned(),
        worker: worker.to_owned(),
        model: model.to_owned(),
        effort: Some("medium".to_owned()),
        role: AgentRole::Worker,
        lease_owner: worker.to_owned(),
        lease_token: format!("tok-{attempt_id}"),
        lease_duration_s: 1_800,
        brief_revision: "rev-1".to_owned(),
        brief: json!({"scope": "bounded"}),
        source_revision: Some("abc1234".to_owned()),
    }
}

#[test]
fn utc_rfc3339_round_trips_exact_epoch_seconds() {
    let formatted = format_utc_rfc3339(TEST_BASE_EPOCH_S);
    assert_eq!(formatted, "2090-01-01T00:00:00Z");
    assert_eq!(parse_utc_rfc3339(&formatted), Some(TEST_BASE_EPOCH_S));
    assert_eq!(
        parse_utc_rfc3339("2090-01-01T00:00:00+00:00"),
        Some(TEST_BASE_EPOCH_S)
    );
}

#[test]
fn task_lifecycle_enforces_dependencies_edit_areas_independent_review_and_integration() {
    let (mut store, _clock) = setup_store();
    store
        .enqueue_task(&sample_task("task-1", &["workflow"]))
        .unwrap();
    store
        .enqueue_task(&sample_task("task-2", &["workflow-cli"]))
        .unwrap();
    store
        .enqueue_task(&sample_task("task-3", &["workflow"]))
        .unwrap();
    store.add_dependency("task-2", "task-1").unwrap();

    // Cycles are rejected by the schema trigger.
    let cycle = store.add_dependency("task-1", "task-2");
    assert!(matches!(
        cycle,
        Err(WorkflowError::Conflict(ConflictCause::DependencyCycle))
    ));

    // task-2 cannot be claimed while prerequisite task-1 is not done.
    let blocked_claim = store.claim_task(&sample_claim("att-2", "task-2", "w1", "luna-1"));
    assert!(matches!(
        blocked_claim,
        Err(WorkflowError::Conflict(
            ConflictCause::PrerequisitesIncomplete
        ))
    ));

    // Claim task-1; task-3 shares the `workflow` edit area so it is blocked until task-1 completes.
    let att1 = store
        .claim_task(&sample_claim(
            "att-1",
            "task-1",
            "worker-luna",
            "gpt-6-luna",
        ))
        .unwrap();
    assert_eq!(att1.status, AttemptStatus::Active);
    assert_eq!(att1.phase, AttemptPhase::Implementation);
    assert_eq!(att1.lease_generation, 1);

    let overlap = store.claim_task(&sample_claim("att-3", "task-3", "w2", "luna-1"));
    assert!(matches!(
        overlap,
        Err(WorkflowError::Conflict(ConflictCause::EditAreaInUse))
    ));

    // Submit task-1 for review.
    let submitted = store
        .submit_attempt(&Submission {
            attempt_id: "att-1".to_owned(),
            lease_token: "tok-att-1".to_owned(),
            submitted_commit: Some("deadbeef".to_owned()),
            source_revision: Some("abc1234".to_owned()),
            evidence: vec![json!({"test": "pass"})],
        })
        .unwrap();
    assert_eq!(submitted.status, AttemptStatus::Submitted);
    assert_eq!(submitted.phase, AttemptPhase::Review);

    // Self-approval by the implementing worker is rejected.
    let self_approve = store.evaluate_attempt(&EvaluationInput {
        attempt_id: "att-1".to_owned(),
        lease_token: "tok-att-1".to_owned(),
        evaluator_id: "worker-luna".to_owned(),
        evaluator_model: "sol-1".to_owned(),
        tested_revision: "deadbeef".to_owned(),
        capabilities: EvaluatorCapabilities {
            frontier: true,
            ..Default::default()
        },
        verdict: EvaluationVerdict::Approve,
        review_evidence: vec![CriterionEvidence {
            criterion: "passes unit tests".to_owned(),
            result: "pass".to_owned(),
            evidence_ref: "logs/test.txt".to_owned(),
        }],
        defects: Vec::new(),
        unsuccessful_implementation: false,
    });
    assert!(matches!(
        self_approve,
        Err(WorkflowError::PolicyViolation(
            PolicyCause::EvaluatorNotIndependent
        ))
    ));

    // Independent frontier approval succeeds.
    let approved = store
        .evaluate_attempt(&EvaluationInput {
            attempt_id: "att-1".to_owned(),
            lease_token: "tok-att-1".to_owned(),
            evaluator_id: "eval-sol".to_owned(),
            evaluator_model: "sol-1".to_owned(),
            tested_revision: "deadbeef".to_owned(),
            capabilities: EvaluatorCapabilities {
                frontier: true,
                ..Default::default()
            },
            verdict: EvaluationVerdict::Approve,
            review_evidence: vec![CriterionEvidence {
                criterion: "passes unit tests".to_owned(),
                result: "pass".to_owned(),
                evidence_ref: "logs/test.txt".to_owned(),
            }],
            defects: Vec::new(),
            unsuccessful_implementation: false,
        })
        .unwrap();
    assert_eq!(approved.status, AttemptStatus::Approved);

    // Integration completes the task and unblocks task-2 and task-3.
    let done = store
        .complete_task(&IntegrationInput {
            attempt_id: "att-1".to_owned(),
            lease_token: "tok-att-1".to_owned(),
            integrated_commit: Some("deadbeef".to_owned()),
            integrated_revision: "deadbeef".to_owned(),
            integration_evidence: vec![json!({"gate": "pass"})],
        })
        .unwrap();
    assert_eq!(done.status, TaskStatus::Done);

    let ready_ids: Vec<String> = store
        .list_ready_tasks(10)
        .unwrap()
        .into_iter()
        .map(|task| task.id)
        .collect();
    assert_eq!(ready_ids, vec!["task-2".to_owned(), "task-3".to_owned()]);
}

#[test]
fn escalation_triggers_after_two_unsuccessful_attempts_and_caps_at_ten_evaluator_rounds() {
    let (mut store, _clock) = setup_store();
    store
        .enqueue_task(&sample_task("task-esc", &["rules"]))
        .unwrap();

    // Two unsuccessful attempts across different economical models trigger worker escalation.
    for (idx, model) in [(1, "gpt-6-luna"), (2, "muse-spark")] {
        let attempt_id = format!("att-{idx}");
        let token = format!("tok-{attempt_id}");
        store
            .claim_task(&sample_claim(&attempt_id, "task-esc", "w1", model))
            .unwrap();
        store
            .submit_attempt(&Submission {
                attempt_id: attempt_id.clone(),
                lease_token: token.clone(),
                submitted_commit: Some(format!("rev-{idx}")),
                source_revision: Some(format!("rev-{idx}")),
                evidence: vec![json!({"check": "ran"})],
            })
            .unwrap();
        let rejected = store
            .evaluate_attempt(&EvaluationInput {
                attempt_id,
                lease_token: token,
                evaluator_id: "eval-sol".to_owned(),
                evaluator_model: "sol-1".to_owned(),
                tested_revision: format!("rev-{idx}"),
                capabilities: EvaluatorCapabilities {
                    frontier: true,
                    ..Default::default()
                },
                verdict: EvaluationVerdict::Reject,
                review_evidence: Vec::new(),
                defects: vec!["missing edge case".to_owned()],
                unsuccessful_implementation: true,
            })
            .unwrap();
        assert_eq!(rejected.status, AttemptStatus::Rejected);
    }

    assert_eq!(
        store
            .evaluate_escalation("task-esc", WorkDomain::Logic)
            .unwrap(),
        EscalationDecision::EscalateWorker {
            target: EscalationTarget::Sol,
            unsuccessful_attempts: 2,
            evaluator_rounds: 2,
        }
    );
    assert_eq!(
        store
            .evaluate_escalation("task-esc", WorkDomain::UiUx)
            .unwrap(),
        EscalationDecision::EscalateWorker {
            target: EscalationTarget::SolOrOpus,
            unsuccessful_attempts: 2,
            evaluator_rounds: 2,
        }
    );

    // Eight more rejected rounds bring total evaluator rounds to 10 -> Opus final pass.
    for idx in 3..=10 {
        let attempt_id = format!("att-{idx}");
        let token = format!("tok-{attempt_id}");
        store
            .claim_task(&sample_claim(&attempt_id, "task-esc", "w-sol", "sol-1"))
            .unwrap();
        store
            .submit_attempt(&Submission {
                attempt_id: attempt_id.clone(),
                lease_token: token.clone(),
                submitted_commit: Some(format!("rev-{idx}")),
                source_revision: Some(format!("rev-{idx}")),
                evidence: vec![json!({"check": "ran"})],
            })
            .unwrap();
        store
            .evaluate_attempt(&EvaluationInput {
                attempt_id,
                lease_token: token,
                evaluator_id: "eval-sol".to_owned(),
                evaluator_model: "sol-1".to_owned(),
                tested_revision: format!("rev-{idx}"),
                capabilities: EvaluatorCapabilities {
                    frontier: true,
                    ..Default::default()
                },
                verdict: EvaluationVerdict::Reject,
                review_evidence: Vec::new(),
                defects: vec!["still failing".to_owned()],
                unsuccessful_implementation: true,
            })
            .unwrap();
    }

    assert_eq!(
        store
            .evaluate_escalation("task-esc", WorkDomain::Logic)
            .unwrap(),
        EscalationDecision::OpusFinalPass {
            evaluator_rounds: 10,
            unsuccessful_attempts: 2,
        }
    );
}

#[test]
fn devlog_append_is_idempotent_rejects_mismatched_retry_and_supports_linked_resolutions() {
    let (mut store, _clock) = setup_store();
    store
        .enqueue_task(&sample_task("task-log", &["devlog"]))
        .unwrap();
    store
        .claim_task(&sample_claim("att-log", "task-log", "worker-1", "luna-1"))
        .unwrap();

    let context = DevlogContext {
        agent_id: "worker-1".to_owned(),
        role: AgentRole::Worker,
        task_id: Some("task-log".to_owned()),
        attempt_id: Some("att-log".to_owned()),
    };
    let entry = DevlogEntryInput {
        id: "dl-1".to_owned(),
        kind: DevlogKind::Error,
        summary: "Trigger rejected verdict update".to_owned(),
        details: "Phase was terminal during verdict write".to_owned(),
        action: "Inspected development/schema.sql".to_owned(),
        outcome: "Identified two-step atomic update requirement".to_owned(),
        suggestion: Some("Document trigger ordering".to_owned()),
        related_entry_id: None,
        evidence_ref: Some("artifacts/tmp/att-log/trace.log".to_owned()),
    };

    let first = store.append_devlog(&context, &entry).unwrap();
    assert_eq!(first.result, DevlogAppendStatus::Appended);
    assert!(!first.queue_state_changed);

    // Same-ID retry with identical fields is idempotent.
    let retry = store.append_devlog(&context, &entry).unwrap();
    assert_eq!(retry.result, DevlogAppendStatus::Existing);

    // Same-ID retry with modified content is rejected.
    let mut mutated = entry.clone();
    mutated.outcome = "Changed outcome".to_owned();
    let conflict = store.append_devlog(&context, &mutated);
    assert!(matches!(
        conflict,
        Err(WorkflowError::Conflict(ConflictCause::DevlogIdMismatch))
    ));

    // Linked resolution appends cleanly and leaves task status untouched.
    let resolution = DevlogEntryInput {
        id: "dl-2".to_owned(),
        kind: DevlogKind::Resolution,
        summary: "Updated rejection transaction".to_owned(),
        details: "Write verdict in review phase then transition to terminal".to_owned(),
        action: "Added unit test".to_owned(),
        outcome: "Passed".to_owned(),
        suggestion: None,
        related_entry_id: Some("dl-1".to_owned()),
        evidence_ref: None,
    };
    let resolved = store.append_devlog(&context, &resolution).unwrap();
    assert_eq!(resolved.result, DevlogAppendStatus::Appended);

    let rows = store
        .query_devlog(&DevlogQuery {
            task_id: Some("task-log".to_owned()),
            attempt_id: None,
            kind: None,
            limit: Some(10),
        })
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        store.get_task("task-log").unwrap().status,
        TaskStatus::Running
    );
}

#[test]
fn cleanup_removes_only_aged_unreferenced_terminal_tmp_dirs_and_preserves_protected_roots() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    // Protected files that must NEVER be deleted.
    let db_path = root.join("development").join("workflow.sqlite3");
    let build_file = root
        .join("artifacts")
        .join("build")
        .join("lane")
        .join("bin");
    let cache_file = root.join("artifacts").join("cache").join("pkg");
    fs::create_dir_all(build_file.parent().unwrap()).unwrap();
    fs::create_dir_all(cache_file.parent().unwrap()).unwrap();
    fs::write(&build_file, b"warm-build").unwrap();
    fs::write(&cache_file, b"shared-cache").unwrap();

    assert!(is_protected_path(root, &db_path));
    assert!(is_protected_path(
        root,
        &root.join("development").join("workflow.sqlite3-wal")
    ));
    assert!(is_protected_path(
        root,
        &root.join("development").join("workflow.sqlite3-shm")
    ));
    assert!(is_protected_path(root, &build_file));
    assert!(is_protected_path(root, &cache_file));

    let clock = Arc::new(FixedWorkflowClock::new(TEST_BASE_EPOCH_S));
    let clock_dyn: Arc<dyn WorkflowClock> = Arc::<FixedWorkflowClock>::clone(&clock);
    let mut store = WorkflowStore::open_with_clock(&db_path, clock_dyn).unwrap();
    store
        .create_feature(&NewFeature {
            id: "feat-workflow".to_owned(),
            kind: FeatureKind::Crate,
            title: "Cleanup test".to_owned(),
            goal: "Verify safe cleanup".to_owned(),
            acceptance: vec!["ok".to_owned()],
            priority: 50,
            plan: json!({}),
            source_fingerprint: "sha256:clean".to_owned(),
        })
        .unwrap();
    store.enqueue_task(&sample_task("t-old", &["a"])).unwrap();
    store.enqueue_task(&sample_task("t-ev", &["b"])).unwrap();
    store.enqueue_task(&sample_task("t-live", &["c"])).unwrap();

    // 1. Old abandoned attempt -> eligible once clock advances past min_age_s.
    store
        .claim_task(&sample_claim("att-old", "t-old", "w1", "luna-1"))
        .unwrap();
    store.requeue_task("t-old", "abandoned", false).unwrap();

    // 2. Old abandoned attempt referenced by devlog evidence_ref -> must be retained.
    store
        .claim_task(&sample_claim("att-ev", "t-ev", "w1", "luna-1"))
        .unwrap();
    store
        .append_devlog(
            &DevlogContext {
                agent_id: "w1".to_owned(),
                role: AgentRole::Worker,
                task_id: Some("t-ev".to_owned()),
                attempt_id: Some("att-ev".to_owned()),
            },
            &DevlogEntryInput {
                id: "dl-ev".to_owned(),
                kind: DevlogKind::Discovery,
                summary: "Retained evidence".to_owned(),
                details: "Keep this scratch directory".to_owned(),
                action: "Saved log".to_owned(),
                outcome: "Retained".to_owned(),
                suggestion: None,
                related_entry_id: None,
                evidence_ref: Some("artifacts/tmp/att-ev/evidence.log".to_owned()),
            },
        )
        .unwrap();
    store.requeue_task("t-ev", "abandoned", false).unwrap();

    // 3. Live active attempt -> must be retained.
    store
        .claim_task(&sample_claim("att-live", "t-live", "w1", "luna-1"))
        .unwrap();

    let tmp_root = root.join("artifacts").join("tmp");
    for name in ["att-old", "att-ev", "att-live", "unknown-dir"] {
        let p = tmp_root.join(name);
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("data.bin"), b"0123456789").unwrap();
    }

    // Before 30 minutes elapse, att-old is retained as TooRecent.
    let policy = CleanupPolicy::new(root.to_path_buf());
    let early_plan = plan_cleanup(&store, &policy).unwrap();
    assert!(early_plan.eligible.is_empty());
    assert!(
        early_plan
            .retained
            .iter()
            .any(|item| item.path.ends_with("att-old") && item.reason == RetainedReason::TooRecent)
    );

    // Advance clock by 31 minutes; only att-old becomes eligible.
    clock.advance_s(1_860);
    let report = execute_cleanup(&store, &policy, false).unwrap();
    assert!(!report.dry_run);
    assert_eq!(report.removed_paths.len(), 1);
    assert!(report.removed_paths[0].ends_with("att-old"));
    assert_eq!(report.reclaimed_bytes, 10);

    // Verify filesystem state: att-old removed; all others + protected roots intact.
    assert!(!tmp_root.join("att-old").exists());
    assert!(tmp_root.join("att-ev").exists());
    assert!(tmp_root.join("att-live").exists());
    assert!(tmp_root.join("unknown-dir").exists());
    assert!(db_path.exists());
    assert!(build_file.exists());
    assert!(cache_file.exists());
}
