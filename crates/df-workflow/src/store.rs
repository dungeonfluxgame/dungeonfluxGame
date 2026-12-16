//! Authoritative SQLite workflow queue store (ADR 0001).
//!
//! All state transitions run in short `BEGIN IMMEDIATE` transactions with parameterized SQL.
//! No database transaction is ever held open across external work.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::Connection;

use crate::clock::{SystemWorkflowClock, WorkflowClock};
use crate::error::WorkflowError;
use crate::limits::SQLITE_BUSY_TIMEOUT_MS;
use crate::schema::WORKFLOW_SCHEMA_SQL;

mod attempts;
mod lifecycle;
mod sql;
mod tasks;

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
}
