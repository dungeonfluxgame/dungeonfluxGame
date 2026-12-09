//! Embedded SQLite schema matching `development/schema.sql`.

/// Authoritative five-table workflow schema (features, tasks, dependencies, attempts, devlog)
/// with cycle prevention, append-only devlog triggers, fenced lease checks, and independent
/// frontier approval guards.
pub(crate) const WORKFLOW_SCHEMA_SQL: &str = include_str!("../../../development/schema.sql");
