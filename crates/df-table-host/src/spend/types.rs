//! Constants, wire/persisted snapshot types, errors, and audit line formatting for session spend.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use df_commerce::margin::{
    DEFAULT_PILOT_BALANCE_CAP_MICRO_USD, DEFAULT_PROFIT_MARGIN_BPS,
    FINCEN_CLOSED_LOOP_MAX_MICRO_USD, MarginError, ModelKind,
};

/// File name persisted inside `<assets>/players/`.
pub const SESSION_POOL_FILE_NAME: &str = "session-pool.json";

/// Optional env var overriding the initial profit margin in basis points (`0..=10_000`).
pub const PROFIT_MARGIN_BPS_VARIABLE: &str = "DF_PROFIT_MARGIN_BPS";

/// Optional env var overriding whether session pool enforcement is active (`true|1` or `false|0`).
///
/// In production builds (`--no-default-features`, without `dev-surfaces`) or when
/// `DF_PROFILE=production`, enforcement is always active and cannot be disabled by environment
/// variable or persisted state.
pub const SPEND_ENFORCED_VARIABLE: &str = "DF_SPEND_ENFORCED";

/// Optional runtime profile environment variable (`production` forces spend enforcement).
pub const PROFILE_VARIABLE: &str = "DF_PROFILE";

/// Whether session pool balance enforcement defaults to enabled for this build.
pub const fn default_enforced() -> bool {
    cfg!(not(feature = "dev-surfaces"))
}

pub(super) fn is_production_runtime() -> bool {
    cfg!(not(feature = "dev-surfaces"))
        || crate::environment::text(PROFILE_VARIABLE)
            .is_some_and(|raw| raw.trim().eq_ignore_ascii_case("production"))
}

pub(super) fn resolve_enforced(persisted: bool, env_value: Option<&str>, is_prod: bool) -> bool {
    if is_prod {
        return true;
    }
    if let Some(raw) = env_value {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("true") || trimmed == "1" {
            return true;
        }
        if trimmed.eq_ignore_ascii_case("false") || trimmed == "0" {
            return false;
        }
    }
    persisted
}

/// Maximum itemized spend entries retained in the persisted ledger (FIFO eviction).
pub const MAX_SPEND_ENTRIES: usize = 500;

/// Maximum recent contribution idempotency keys retained in the persisted ledger (FIFO eviction).
pub const MAX_APPLIED_CONTRIBUTION_OPS: usize = 512;

/// Maximum accepted length of a client-supplied contribution `operation_id`.
pub(super) const MAX_OPERATION_ID_LEN: usize = 128;

/// Maximum single player pool contribution in cents (`$500.00`).
pub const MAX_CONTRIBUTION_CENTS: u64 = 50_000;

/// Hard closed-loop balance ceiling for a session pool or player account (`$500.00` pilot cap,
/// strictly below the `$1,999.00` FinCEN closed-loop prepaid ceiling).
pub const MAX_SESSION_POOL_MICRO_USD: u64 = DEFAULT_PILOT_BALANCE_CAP_MICRO_USD;

const _: () = assert!(MAX_SESSION_POOL_MICRO_USD <= FINCEN_CLOSED_LOOP_MAX_MICRO_USD);

/// One itemized model call billed against the session pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpendEntry {
    pub kind: ModelKind,
    pub provider: String,
    pub model: String,
    pub supplier_micro_usd: u64,
    pub margin_bps: u32,
    pub margin_micro_usd: u64,
    pub billed_micro_usd: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seat: Option<String>,
    pub timestamp_ms: u64,
}

/// Input describing one completed (or estimated) model call to bill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpendCharge {
    pub kind: ModelKind,
    pub provider: String,
    pub model: String,
    pub supplier_micro_usd: u64,
    pub seat: Option<String>,
}

/// Refusal when a paid model call cannot be admitted against the session pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpendRefusal {
    InsufficientPool {
        balance_micro_usd: u64,
        required_micro_usd: u64,
    },
    InvalidMargin(MarginError),
}

impl std::fmt::Display for SpendRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InsufficientPool {
                balance_micro_usd,
                required_micro_usd,
            } => write!(
                f,
                "insufficient session pool balance: have {balance_micro_usd} micro-USD, \
                 need {required_micro_usd} micro-USD"
            ),
            Self::InvalidMargin(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for SpendRefusal {}

/// Refusal when a player's contribution to the session pool is rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolContributeError {
    ZeroAmount,
    AmountTooLarge {
        max_cents: u64,
    },
    InsufficientAccountBalance {
        available_micro_usd: u64,
        requested_micro_usd: u64,
    },
    BalanceCapExceeded {
        resulting_micro_usd: u64,
        max_micro_usd: u64,
    },
    IdempotencyConflict {
        existing_amount_cents: u64,
        requested_amount_cents: u64,
    },
    Overflow,
}

impl std::fmt::Display for PoolContributeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ZeroAmount => f.write_str("contribution amount must be greater than zero"),
            Self::AmountTooLarge { max_cents } => {
                write!(f, "contribution exceeds maximum of {max_cents} cents")
            }
            Self::InsufficientAccountBalance {
                available_micro_usd,
                requested_micro_usd,
            } => write!(
                f,
                "insufficient account balance: have {available_micro_usd} micro-USD, \
                 requested {requested_micro_usd} micro-USD"
            ),
            Self::BalanceCapExceeded {
                resulting_micro_usd,
                max_micro_usd,
            } => write!(
                f,
                "session pool balance {resulting_micro_usd} micro-USD exceeds \
                 closed-loop cap of {max_micro_usd} micro-USD"
            ),
            Self::IdempotencyConflict {
                existing_amount_cents,
                requested_amount_cents,
            } => write!(
                f,
                "operation_id already applied with {existing_amount_cents} cents, \
                 cannot replay with {requested_amount_cents} cents"
            ),
            Self::Overflow => f.write_str("contribution amount overflowed"),
        }
    }
}

impl std::error::Error for PoolContributeError {}

/// Zero-allocation scalar summary of the session pool for hot-path seat view rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionPoolSummaryData {
    pub pool_balance_micro_usd: u64,
    pub total_contributed_micro_usd: u64,
    pub total_billed_micro_usd: u64,
    pub profit_margin_bps: u32,
    pub enforced: bool,
}

/// Full snapshot of the session spend & pool ledger, persisted to JSON and exposed to APIs/MCP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionPoolSnapshot {
    pub profit_margin_bps: u32,
    pub pool_balance_micro_usd: u64,
    #[serde(default)]
    pub pool_deficit_micro_usd: u64,
    pub total_contributed_micro_usd: u64,
    pub total_supplier_micro_usd: u64,
    pub total_margin_micro_usd: u64,
    pub total_billed_micro_usd: u64,
    pub enforced: bool,
    pub contributions: BTreeMap<String, u64>,
    pub account_balances: BTreeMap<String, u64>,
    pub entries: VecDeque<SpendEntry>,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub applied_contribution_ops: VecDeque<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub applied_contribution_amounts: BTreeMap<String, u64>,
}

impl Default for SessionPoolSnapshot {
    fn default() -> Self {
        Self {
            profit_margin_bps: DEFAULT_PROFIT_MARGIN_BPS,
            pool_balance_micro_usd: 0,
            pool_deficit_micro_usd: 0,
            total_contributed_micro_usd: 0,
            total_supplier_micro_usd: 0,
            total_margin_micro_usd: 0,
            total_billed_micro_usd: 0,
            enforced: default_enforced(),
            contributions: BTreeMap::new(),
            account_balances: BTreeMap::new(),
            entries: VecDeque::new(),
            applied_contribution_ops: VecDeque::new(),
            applied_contribution_amounts: BTreeMap::new(),
        }
    }
}

/// Internal locked ledger state combining the persisted snapshot with active in-flight holds.
pub(super) struct LedgerState {
    pub(super) snapshot: SessionPoolSnapshot,
    pub(super) revision: u64,
    pub(super) reserved_micro_usd: u64,
    pub(super) applied_ops_index: HashMap<String, Option<u64>>,
}

impl LedgerState {
    pub(super) fn from_snapshot(snapshot: SessionPoolSnapshot) -> Self {
        let applied_ops_index = snapshot
            .applied_contribution_ops
            .iter()
            .map(|key| {
                let amount = snapshot.applied_contribution_amounts.get(key).copied();
                (key.clone(), amount)
            })
            .collect();
        Self {
            snapshot,
            revision: 0,
            reserved_micro_usd: 0,
            applied_ops_index,
        }
    }

    pub(super) fn next_snapshot(&mut self) -> (u64, SessionPoolSnapshot) {
        self.revision = self.revision.saturating_add(1);
        (self.revision, self.snapshot.clone())
    }
}

/// Formats a canonical `SPEND` audit line for one billed model call.
pub fn format_spend_audit_line(entry: &SpendEntry, pool_balance_micro_usd: u64) -> String {
    let mut line = format!(
        "SPEND kind={} provider={} model={} supplier_micro_usd={} margin_bps={} \
         margin_micro_usd={} billed_micro_usd={} pool_balance_micro_usd={}",
        entry.kind.key(),
        entry.provider,
        entry.model,
        entry.supplier_micro_usd,
        entry.margin_bps,
        entry.margin_micro_usd,
        entry.billed_micro_usd,
        pool_balance_micro_usd,
    );
    if let Some(seat) = &entry.seat {
        line.push_str(&format!(" seat={seat}"));
    }
    line
}

pub(super) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
