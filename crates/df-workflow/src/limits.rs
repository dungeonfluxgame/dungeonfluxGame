//! Named operational, validation, and retention bounds for `df-workflow`.

/// SQLite busy timeout matching `development/devlog.py`.
pub const SQLITE_BUSY_TIMEOUT_MS: u64 = 3_000;

/// Default attempt lease duration when a caller omits an explicit duration.
pub const DEFAULT_LEASE_DURATION_S: u64 = 1_800;

/// Upper bound on a single attempt lease duration (24 hours).
pub const MAXIMUM_LEASE_DURATION_S: u64 = 86_400;

/// Unsuccessful Luna/Terra/Muse implementation attempts before mandatory escalation (ADR 0001).
pub const ESCALATION_ATTEMPT_THRESHOLD: usize = 2;

/// Adversarial evaluator (Sol) rounds before the Opus final pass (owner decision 2026-11-30).
pub const MAXIMUM_ADVERSARIAL_EVALUATOR_ROUNDS: usize = 10;

/// Minimum elapsed time after an attempt becomes terminal before its scratch output is eligible
/// for periodic cleanup (ADR 0002).
pub const CLEANUP_MINIMUM_AGE_S: u64 = 1_800;

/// Maximum directory entries inspected in one bounded cleanup pass.
pub const MAXIMUM_CLEANUP_ENTRIES: usize = 4_096;

/// Default and maximum row count returned by list/query operations.
pub const DEFAULT_QUERY_ROWS: usize = 100;
pub const MAXIMUM_QUERY_ROWS: usize = 1_000;

/// Field size bounds for devlog entries, matching `development/devlog.py`.
pub const MAXIMUM_DEVLOG_SUMMARY_BYTES: usize = 300;
pub const MAXIMUM_DEVLOG_DETAILS_BYTES: usize = 16_000;
pub const MAXIMUM_DEVLOG_ACTION_BYTES: usize = 8_000;
pub const MAXIMUM_DEVLOG_OUTCOME_BYTES: usize = 8_000;
pub const MAXIMUM_DEVLOG_SUGGESTION_BYTES: usize = 4_000;
pub const MAXIMUM_DEVLOG_EVIDENCE_REF_BYTES: usize = 2_000;
