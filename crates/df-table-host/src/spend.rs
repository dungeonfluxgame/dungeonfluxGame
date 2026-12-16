//! Unified, thread-safe, persistent Session Spend & Pool Ledger for `df-table-host`.
//!
//! Ties every model call (text, image, TTS, STT, music, video) to exact integer micro-dollar
//! supplier cost, applies the live configurable profit margin (default 20.00% = `2_000` bps from
//! `df_commerce::margin`), deducts the billed amount from the shared session pool, and tracks
//! per-player account balances and contributions. Persisted atomically to
//! `<assets>/players/session-pool.json`.

mod ledger;
mod persist;
mod reservation;
#[cfg(test)]
mod tests;
mod types;

pub use self::ledger::SessionSpendLedger;
pub use self::reservation::{OwnedPoolReservation, PoolReservation};
pub use self::types::{
    MAX_APPLIED_CONTRIBUTION_OPS, MAX_CONTRIBUTION_CENTS, MAX_SESSION_POOL_MICRO_USD,
    MAX_SPEND_ENTRIES, PROFILE_VARIABLE, PROFIT_MARGIN_BPS_VARIABLE, PoolContributeError,
    SESSION_POOL_FILE_NAME, SPEND_ENFORCED_VARIABLE, SessionPoolSnapshot, SessionPoolSummaryData,
    SpendCharge, SpendEntry, SpendRefusal, default_enforced, format_spend_audit_line,
};
