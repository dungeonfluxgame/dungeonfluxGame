//! Stale-artifact cleanup planner and bounded executor (ADR 0002).
//!
//! Only per-attempt scratch entries directly inside `<workspace>/artifacts/tmp/` are ever
//! eligible for deletion. Protected roots (`development/workflow.sqlite3` and its `-wal`/`-shm`,
//! `artifacts/build/`, `artifacts/cache/`, symlinks, `.old` archives, and retained evidence)
//! are never deleted.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::clock::parse_utc_rfc3339;
use crate::error::{InputCause, WorkflowError};
use crate::limits::{CLEANUP_MINIMUM_AGE_S, MAXIMUM_CLEANUP_ENTRIES};
use crate::store::WorkflowStore;
use crate::types::AttemptStatus;

/// Configuration for one bounded stale-artifact cleanup pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupPolicy {
    pub workspace_root: PathBuf,
    pub min_age_s: u64,
    pub max_entries: usize,
}

impl CleanupPolicy {
    pub fn new(workspace_root: PathBuf) -> Self {
        Self {
            workspace_root,
            min_age_s: CLEANUP_MINIMUM_AGE_S,
            max_entries: MAXIMUM_CLEANUP_ENTRIES,
        }
    }

    pub fn with_min_age_s(mut self, min_age_s: u64) -> Self {
        self.min_age_s = min_age_s;
        self
    }

    pub fn with_max_entries(mut self, max_entries: usize) -> Self {
        self.max_entries = max_entries.min(MAXIMUM_CLEANUP_ENTRIES);
        self
    }
}

/// Closed reason why a candidate under `artifacts/tmp/` was retained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetainedReason {
    ProtectedPath,
    Symlink,
    UnknownOwner,
    AttemptActive,
    MissingFinishedTimestamp,
    TooRecent,
    ReferencedEvidence,
    OutsideTmpRoot,
}

/// One path eligible for deletion by the cleanup executor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupCandidate {
    pub path: PathBuf,
    pub attempt_id: String,
    pub size_bytes: u64,
    pub age_s: u64,
}

/// One path inspected and intentionally kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetainedCandidate {
    pub path: PathBuf,
    pub reason: RetainedReason,
}

/// Deterministic plan produced before any filesystem deletion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupPlan {
    pub tmp_root: PathBuf,
    pub eligible: Vec<CleanupCandidate>,
    pub retained: Vec<RetainedCandidate>,
    pub truncated: bool,
}

/// Summary produced after executing (or dry-running) a cleanup plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupReport {
    pub dry_run: bool,
    pub removed_paths: Vec<PathBuf>,
    pub reclaimed_bytes: u64,
    pub retained: Vec<RetainedCandidate>,
    pub truncated: bool,
}

/// Returns true if `path` is any protected database, build, cache, or archive path.
pub fn is_protected_path(workspace_root: &Path, path: &Path) -> bool {
    let relative = path.strip_prefix(workspace_root).unwrap_or(path);
    let mut components = relative.components();
    let first = components
        .next()
        .and_then(|component| component.as_os_str().to_str());
    let second = components
        .next()
        .and_then(|component| component.as_os_str().to_str());

    if let Some(name) = path.file_name().and_then(|value| value.to_str()) {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".sqlite")
            || lower.ends_with(".sqlite3")
            || lower.ends_with(".sqlite-wal")
            || lower.ends_with(".sqlite-shm")
            || lower.ends_with(".sqlite3-wal")
            || lower.ends_with(".sqlite3-shm")
            || lower.ends_with(".old")
        {
            return true;
        }
    }

    matches!(
        (first, second),
        (Some("artifacts"), Some("build" | "cache"))
            | (
                Some("development" | "crates" | "planning" | "ADR" | "docs" | ".git"),
                _
            )
    )
}

/// Inspect `<workspace>/artifacts/tmp/` and classify entries as eligible or retained.
pub fn plan_cleanup(
    store: &WorkflowStore,
    policy: &CleanupPolicy,
) -> Result<CleanupPlan, WorkflowError> {
    if policy.max_entries == 0 || policy.max_entries > MAXIMUM_CLEANUP_ENTRIES {
        return Err(WorkflowError::InvalidInput {
            field: "max_entries",
            cause: InputCause::OutOfRange,
        });
    }

    let tmp_root = policy.workspace_root.join("artifacts").join("tmp");
    if !tmp_root.exists() {
        return Ok(CleanupPlan {
            tmp_root,
            eligible: Vec::new(),
            retained: Vec::new(),
            truncated: false,
        });
    }

    let tmp_meta = fs::symlink_metadata(&tmp_root).map_err(|source| WorkflowError::Io {
        operation: "stat_tmp_root",
        source,
    })?;
    if tmp_meta.file_type().is_symlink() || !tmp_meta.is_dir() {
        return Err(WorkflowError::InvalidInput {
            field: "workspace_root",
            cause: InputCause::ProtectedPath,
        });
    }

    let attempts = load_attempt_ownership(store)?;
    let referenced_evidence = collect_referenced_evidence(store)?;
    let now_epoch_s = store.now_epoch_s();

    let mut entries: Vec<PathBuf> = Vec::new();
    let read_dir = fs::read_dir(&tmp_root).map_err(|source| WorkflowError::Io {
        operation: "read_tmp_root",
        source,
    })?;
    let mut truncated = false;
    for item in read_dir {
        if entries.len() >= policy.max_entries {
            truncated = true;
            break;
        }
        let dir_entry = item.map_err(|source| WorkflowError::Io {
            operation: "read_tmp_entry",
            source,
        })?;
        entries.push(dir_entry.path());
    }
    entries.sort();

    let mut eligible = Vec::new();
    let mut retained = Vec::new();

    for path in entries {
        classify_entry(
            &policy.workspace_root,
            &tmp_root,
            &path,
            &attempts,
            &referenced_evidence,
            now_epoch_s,
            policy.min_age_s,
            &mut eligible,
            &mut retained,
        )?;
    }

    Ok(CleanupPlan {
        tmp_root,
        eligible,
        retained,
        truncated,
    })
}

/// Re-verify ownership immediately before deletion and remove eligible entries when `!dry_run`.
pub fn execute_cleanup(
    store: &WorkflowStore,
    policy: &CleanupPolicy,
    dry_run: bool,
) -> Result<CleanupReport, WorkflowError> {
    let plan = plan_cleanup(store, policy)?;
    if dry_run {
        let reclaimed_bytes = plan.eligible.iter().map(|item| item.size_bytes).sum();
        let removed_paths = plan.eligible.iter().map(|item| item.path.clone()).collect();
        return Ok(CleanupReport {
            dry_run: true,
            removed_paths,
            reclaimed_bytes,
            retained: plan.retained,
            truncated: plan.truncated,
        });
    }

    let canonical_tmp = fs::canonicalize(&plan.tmp_root).map_err(|source| WorkflowError::Io {
        operation: "canonicalize_tmp_root",
        source,
    })?;

    // Recheck ownership immediately before deletion (ADR 0002).
    let fresh_plan = plan_cleanup(store, policy)?;
    let mut retained = fresh_plan.retained;
    let mut removed_paths = Vec::new();
    let mut reclaimed_bytes: u64 = 0;

    for candidate in fresh_plan.eligible {
        if is_protected_path(&policy.workspace_root, &candidate.path) {
            retained.push(RetainedCandidate {
                path: candidate.path,
                reason: RetainedReason::ProtectedPath,
            });
            continue;
        }
        let meta = match fs::symlink_metadata(&candidate.path) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            retained.push(RetainedCandidate {
                path: candidate.path,
                reason: RetainedReason::Symlink,
            });
            continue;
        }
        let canonical_candidate =
            fs::canonicalize(&candidate.path).map_err(|source| WorkflowError::Io {
                operation: "canonicalize_cleanup_candidate",
                source,
            })?;
        if !canonical_candidate.starts_with(&canonical_tmp) || canonical_candidate == canonical_tmp
        {
            retained.push(RetainedCandidate {
                path: candidate.path,
                reason: RetainedReason::OutsideTmpRoot,
            });
            continue;
        }

        if meta.is_dir() {
            fs::remove_dir_all(&candidate.path).map_err(|source| WorkflowError::Io {
                operation: "remove_stale_dir",
                source,
            })?;
        } else {
            fs::remove_file(&candidate.path).map_err(|source| WorkflowError::Io {
                operation: "remove_stale_file",
                source,
            })?;
        }
        reclaimed_bytes = reclaimed_bytes.saturating_add(candidate.size_bytes);
        removed_paths.push(candidate.path);
    }

    df_observe::record_audit_line(
        "df-workflow",
        format!(
            "WORKFLOW cleanup removed={} reclaimed_bytes={} retained={}",
            removed_paths.len(),
            reclaimed_bytes,
            retained.len(),
        ),
    );

    Ok(CleanupReport {
        dry_run: false,
        removed_paths,
        reclaimed_bytes,
        retained,
        truncated: fresh_plan.truncated,
    })
}

struct AttemptOwnership {
    status: AttemptStatus,
    finished_at: Option<String>,
}

fn load_attempt_ownership(
    store: &WorkflowStore,
) -> Result<HashMap<String, AttemptOwnership>, WorkflowError> {
    let mut statement = store
        .connection()
        .prepare("SELECT id, status, finished_at FROM attempts")
        .map_err(|source| WorkflowError::Storage {
            operation: "prepare_cleanup_attempts",
            source,
        })?;
    let rows = statement
        .query_map([], |row| {
            let id: String = row.get(0)?;
            let status_key: String = row.get(1)?;
            let finished_at: Option<String> = row.get(2)?;
            Ok((id, status_key, finished_at))
        })
        .map_err(|source| WorkflowError::Storage {
            operation: "query_cleanup_attempts",
            source,
        })?;

    let mut map = HashMap::new();
    for row in rows {
        let (id, status_key, finished_at) = row.map_err(|source| WorkflowError::Storage {
            operation: "read_cleanup_attempt",
            source,
        })?;
        if let Some(status) = AttemptStatus::from_key(&status_key) {
            map.insert(
                id,
                AttemptOwnership {
                    status,
                    finished_at,
                },
            );
        }
    }
    Ok(map)
}

fn collect_referenced_evidence(store: &WorkflowStore) -> Result<HashSet<String>, WorkflowError> {
    let mut refs = HashSet::new();
    let mut devlog_stmt = store
        .connection()
        .prepare("SELECT evidence_ref FROM devlog WHERE evidence_ref IS NOT NULL")
        .map_err(|source| WorkflowError::Storage {
            operation: "prepare_cleanup_devlog_evidence",
            source,
        })?;
    let devlog_rows = devlog_stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|source| WorkflowError::Storage {
            operation: "query_cleanup_devlog_evidence",
            source,
        })?;
    for row in devlog_rows {
        let value = row.map_err(|source| WorkflowError::Storage {
            operation: "read_cleanup_devlog_evidence",
            source,
        })?;
        refs.insert(normalize_reference(&value));
    }

    let mut attempt_stmt = store
        .connection()
        .prepare(
            "SELECT evidence_json, review_evidence_json, integration_evidence_json FROM attempts",
        )
        .map_err(|source| WorkflowError::Storage {
            operation: "prepare_cleanup_attempt_evidence",
            source,
        })?;
    let attempt_rows = attempt_stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|source| WorkflowError::Storage {
            operation: "query_cleanup_attempt_evidence",
            source,
        })?;
    for row in attempt_rows {
        let (evidence, review, integration) = row.map_err(|source| WorkflowError::Storage {
            operation: "read_cleanup_attempt_evidence",
            source,
        })?;
        for blob in [evidence, review, integration] {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&blob) {
                extract_json_strings(&value, &mut refs);
            }
        }
    }
    Ok(refs)
}

fn extract_json_strings(value: &serde_json::Value, out: &mut HashSet<String>) {
    match value {
        serde_json::Value::String(text) => {
            out.insert(normalize_reference(text));
        }
        serde_json::Value::Array(items) => {
            for item in items {
                extract_json_strings(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            for item in map.values() {
                extract_json_strings(item, out);
            }
        }
        _ => {}
    }
}

fn normalize_reference(value: &str) -> String {
    value.replace('\\', "/")
}

#[expect(
    clippy::too_many_arguments,
    reason = "private classification helper grouping immutable cleanup pass inputs"
)]
fn classify_entry(
    workspace_root: &Path,
    tmp_root: &Path,
    path: &Path,
    attempts: &HashMap<String, AttemptOwnership>,
    referenced_evidence: &HashSet<String>,
    now_epoch_s: u64,
    min_age_s: u64,
    eligible: &mut Vec<CleanupCandidate>,
    retained: &mut Vec<RetainedCandidate>,
) -> Result<(), WorkflowError> {
    if is_protected_path(workspace_root, path) {
        retained.push(RetainedCandidate {
            path: path.to_path_buf(),
            reason: RetainedReason::ProtectedPath,
        });
        return Ok(());
    }

    let meta = fs::symlink_metadata(path).map_err(|source| WorkflowError::Io {
        operation: "stat_cleanup_entry",
        source,
    })?;
    if meta.file_type().is_symlink() {
        retained.push(RetainedCandidate {
            path: path.to_path_buf(),
            reason: RetainedReason::Symlink,
        });
        return Ok(());
    }

    if path.parent() != Some(tmp_root) {
        retained.push(RetainedCandidate {
            path: path.to_path_buf(),
            reason: RetainedReason::OutsideTmpRoot,
        });
        return Ok(());
    }

    let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
        retained.push(RetainedCandidate {
            path: path.to_path_buf(),
            reason: RetainedReason::UnknownOwner,
        });
        return Ok(());
    };

    let Some(attempt) = attempts.get(name) else {
        retained.push(RetainedCandidate {
            path: path.to_path_buf(),
            reason: RetainedReason::UnknownOwner,
        });
        return Ok(());
    };

    if !attempt.status.is_terminal() {
        retained.push(RetainedCandidate {
            path: path.to_path_buf(),
            reason: RetainedReason::AttemptActive,
        });
        return Ok(());
    }

    let Some(finished_epoch_s) = attempt.finished_at.as_deref().and_then(parse_utc_rfc3339) else {
        retained.push(RetainedCandidate {
            path: path.to_path_buf(),
            reason: RetainedReason::MissingFinishedTimestamp,
        });
        return Ok(());
    };

    let age_s = now_epoch_s.saturating_sub(finished_epoch_s);
    if age_s < min_age_s {
        retained.push(RetainedCandidate {
            path: path.to_path_buf(),
            reason: RetainedReason::TooRecent,
        });
        return Ok(());
    }

    let relative_key = normalize_reference(&format!("artifacts/tmp/{name}"));
    let full_key = normalize_reference(&path.to_string_lossy());
    let is_referenced = referenced_evidence
        .iter()
        .any(|item| item.contains(&relative_key) || item.contains(&full_key));
    if is_referenced {
        retained.push(RetainedCandidate {
            path: path.to_path_buf(),
            reason: RetainedReason::ReferencedEvidence,
        });
        return Ok(());
    }

    let size_bytes = measure_entry_bytes(path)?;
    eligible.push(CleanupCandidate {
        path: path.to_path_buf(),
        attempt_id: name.to_owned(),
        size_bytes,
        age_s,
    });
    Ok(())
}

fn measure_entry_bytes(path: &Path) -> Result<u64, WorkflowError> {
    let meta = fs::symlink_metadata(path).map_err(|source| WorkflowError::Io {
        operation: "measure_entry_metadata",
        source,
    })?;
    if meta.file_type().is_symlink() {
        return Ok(0);
    }
    if meta.is_file() {
        return Ok(meta.len());
    }
    if !meta.is_dir() {
        return Ok(0);
    }
    let mut total: u64 = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(&dir).map_err(|source| WorkflowError::Io {
            operation: "measure_dir_entries",
            source,
        })?;
        for entry in entries {
            let entry = entry.map_err(|source| WorkflowError::Io {
                operation: "measure_dir_entry",
                source,
            })?;
            let entry_path = entry.path();
            let entry_meta =
                fs::symlink_metadata(&entry_path).map_err(|source| WorkflowError::Io {
                    operation: "measure_child_metadata",
                    source,
                })?;
            if entry_meta.file_type().is_symlink() {
                continue;
            }
            if entry_meta.is_dir() {
                stack.push(entry_path);
            } else if entry_meta.is_file() {
                total = total.saturating_add(entry_meta.len());
            }
        }
    }
    Ok(total)
}
