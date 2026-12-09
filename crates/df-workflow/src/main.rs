//! Scoped `df-workflow` CLI exposing `init`, `status`, `task`, `devlog`, and `cleanup`.
//! Outputs structured JSON to stdout and concise errors to stderr.
#![forbid(unsafe_code)]
#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use df_workflow::limits::{CLEANUP_MINIMUM_AGE_S, DEFAULT_QUERY_ROWS};
use df_workflow::{
    CleanupPolicy, DevlogContext, DevlogEntryInput, DevlogKind, DevlogQuery, InputCause,
    TaskFilter, TaskStatus, WorkDomain, WorkflowError, WorkflowStore, execute_cleanup,
};

const DEFAULT_DATABASE_PATH: &str = "development/workflow.sqlite3";

const USAGE: &str = "\
usage: df-workflow <command> [options]

commands:
  init     [--database <path>]
  status   [--database <path>]
  task     <list|escalation|requeue|block|cancel> [options]
  devlog   <append|list> [options]
  cleanup  [--database <path>] [--workspace <path>] [--min-age-s <n>] [--execute]
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(output) => {
            let mut stdout = io::stdout().lock();
            if writeln!(stdout, "{output}").is_err() {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            let mut stderr = io::stderr().lock();
            let _ = writeln!(stderr, "error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<String, WorkflowError> {
    let Some(command) = args.first().map(String::as_str) else {
        return Ok(USAGE.to_owned());
    };
    let rest = &args[1..];
    match command {
        "help" | "--help" | "-h" => Ok(USAGE.to_owned()),
        "init" => run_init(rest),
        "status" => run_status(rest),
        "task" => run_task(rest),
        "devlog" => run_devlog(rest),
        "cleanup" => run_cleanup(rest),
        _ => Err(WorkflowError::InvalidInput {
            field: "command",
            cause: InputCause::InvalidEnumKey,
        }),
    }
}

fn run_init(args: &[String]) -> Result<String, WorkflowError> {
    let db_path =
        flag_path(args, "--database").unwrap_or_else(|| PathBuf::from(DEFAULT_DATABASE_PATH));
    let _store = WorkflowStore::open(&db_path)?;
    to_json(&serde_json::json!({
        "database": db_path.to_string_lossy(),
        "initialized": true,
    }))
}

fn run_status(args: &[String]) -> Result<String, WorkflowError> {
    let db_path =
        flag_path(args, "--database").unwrap_or_else(|| PathBuf::from(DEFAULT_DATABASE_PATH));
    let store = WorkflowStore::open(&db_path)?;
    let summary = store.status_summary()?;
    to_json(&summary)
}

fn run_task(args: &[String]) -> Result<String, WorkflowError> {
    let sub = args
        .first()
        .map(String::as_str)
        .ok_or(WorkflowError::InvalidInput {
            field: "task_subcommand",
            cause: InputCause::MissingField,
        })?;
    let rest = &args[1..];
    let db_path =
        flag_path(rest, "--database").unwrap_or_else(|| PathBuf::from(DEFAULT_DATABASE_PATH));
    let mut store = WorkflowStore::open(&db_path)?;

    match sub {
        "list" => {
            let limit = flag_usize(rest, "--limit")?.unwrap_or(DEFAULT_QUERY_ROWS);
            if has_flag(rest, "--ready") {
                let tasks = store.list_ready_tasks(limit)?;
                return to_json(&tasks);
            }
            let status = match flag_value(rest, "--status") {
                Some(key) => Some(TaskStatus::from_key(key).ok_or(
                    WorkflowError::InvalidInput {
                        field: "status",
                        cause: InputCause::InvalidEnumKey,
                    },
                )?),
                None => None,
            };
            let filter = TaskFilter {
                feature_id: flag_value(rest, "--feature").map(str::to_owned),
                status,
                stage: None,
                limit: Some(limit),
            };
            let tasks = store.list_tasks(&filter)?;
            to_json(&tasks)
        }
        "escalation" => {
            let task_id = required_flag(rest, "--task", "task")?;
            let domain = match flag_value(rest, "--domain") {
                Some(key) => WorkDomain::from_key(key).ok_or(WorkflowError::InvalidInput {
                    field: "domain",
                    cause: InputCause::InvalidEnumKey,
                })?,
                None => WorkDomain::Logic,
            };
            let decision = store.evaluate_escalation(task_id, domain)?;
            to_json(&decision)
        }
        "requeue" => {
            let task_id = required_flag(rest, "--task", "task")?;
            let reason = required_flag(rest, "--reason", "reason")?;
            let unsuccessful = has_flag(rest, "--unsuccessful");
            let task = store.requeue_task(task_id, reason, unsuccessful)?;
            to_json(&task)
        }
        "block" => {
            let task_id = required_flag(rest, "--task", "task")?;
            let reason = required_flag(rest, "--reason", "reason")?;
            let task = store.block_task(task_id, reason)?;
            to_json(&task)
        }
        "cancel" => {
            let task_id = required_flag(rest, "--task", "task")?;
            let task = store.cancel_task(task_id)?;
            to_json(&task)
        }
        _ => Err(WorkflowError::InvalidInput {
            field: "task_subcommand",
            cause: InputCause::InvalidEnumKey,
        }),
    }
}

fn run_devlog(args: &[String]) -> Result<String, WorkflowError> {
    let sub = args
        .first()
        .map(String::as_str)
        .ok_or(WorkflowError::InvalidInput {
            field: "devlog_subcommand",
            cause: InputCause::MissingField,
        })?;
    let rest = &args[1..];
    let db_path =
        flag_path(rest, "--database").unwrap_or_else(|| PathBuf::from(DEFAULT_DATABASE_PATH));
    let mut store = WorkflowStore::open(&db_path)?;

    match sub {
        "append" => {
            let context_path = Path::new(required_flag(rest, "--context", "context")?);
            let entry_path = Path::new(required_flag(rest, "--entry", "entry")?);
            let context: DevlogContext = read_json_file(context_path, "read_devlog_context")?;
            let entry: DevlogEntryInput = read_json_file(entry_path, "read_devlog_entry")?;
            let outcome = store.append_devlog(&context, &entry)?;
            to_json(&outcome)
        }
        "list" => {
            let kind = match flag_value(rest, "--kind") {
                Some(key) => Some(DevlogKind::from_key(key).ok_or(
                    WorkflowError::InvalidInput {
                        field: "kind",
                        cause: InputCause::InvalidEnumKey,
                    },
                )?),
                None => None,
            };
            let query = DevlogQuery {
                task_id: flag_value(rest, "--task").map(str::to_owned),
                attempt_id: flag_value(rest, "--attempt").map(str::to_owned),
                kind,
                limit: flag_usize(rest, "--limit")?,
            };
            let entries = store.query_devlog(&query)?;
            to_json(&entries)
        }
        _ => Err(WorkflowError::InvalidInput {
            field: "devlog_subcommand",
            cause: InputCause::InvalidEnumKey,
        }),
    }
}

fn run_cleanup(args: &[String]) -> Result<String, WorkflowError> {
    let db_path =
        flag_path(args, "--database").unwrap_or_else(|| PathBuf::from(DEFAULT_DATABASE_PATH));
    let workspace = flag_path(args, "--workspace").unwrap_or_else(|| PathBuf::from("."));
    let min_age_s = flag_u64(args, "--min-age-s")?.unwrap_or(CLEANUP_MINIMUM_AGE_S);
    let dry_run = !has_flag(args, "--execute");

    let store = WorkflowStore::open(&db_path)?;
    let policy = CleanupPolicy::new(workspace).with_min_age_s(min_age_s);
    let report = execute_cleanup(&store, &policy, dry_run)?;
    to_json(&report)
}

fn read_json_file<T: serde::de::DeserializeOwned>(
    path: &Path,
    operation: &'static str,
) -> Result<T, WorkflowError> {
    let text =
        fs::read_to_string(path).map_err(|source| WorkflowError::Io { operation, source })?;
    serde_json::from_str(&text).map_err(|source| WorkflowError::Serialization { operation, source })
}

fn to_json<T: serde::Serialize>(value: &T) -> Result<String, WorkflowError> {
    serde_json::to_string_pretty(value).map_err(|source| WorkflowError::Serialization {
        operation: "format_cli_output",
        source,
    })
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|item| item == flag)
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].as_str())
}

fn required_flag<'a>(
    args: &'a [String],
    flag: &str,
    field: &'static str,
) -> Result<&'a str, WorkflowError> {
    flag_value(args, flag).ok_or(WorkflowError::InvalidInput {
        field,
        cause: InputCause::MissingField,
    })
}

fn flag_path(args: &[String], flag: &str) -> Option<PathBuf> {
    flag_value(args, flag).map(PathBuf::from)
}

fn flag_usize(args: &[String], flag: &str) -> Result<Option<usize>, WorkflowError> {
    match flag_value(args, flag) {
        Some(raw) => raw
            .parse::<usize>()
            .map(Some)
            .map_err(|_| WorkflowError::InvalidInput {
                field: "limit",
                cause: InputCause::OutOfRange,
            }),
        None => Ok(None),
    }
}

fn flag_u64(args: &[String], flag: &str) -> Result<Option<u64>, WorkflowError> {
    match flag_value(args, flag) {
        Some(raw) => raw
            .parse::<u64>()
            .map(Some)
            .map_err(|_| WorkflowError::InvalidInput {
                field: "min_age_s",
                cause: InputCause::OutOfRange,
            }),
        None => Ok(None),
    }
}
