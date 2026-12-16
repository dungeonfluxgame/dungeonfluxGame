//! The operator console's endpoints. Every route re-checks, on every request, that the caller
//! holds a current grant with the second factor and the capability the route needs; payer, host
//! or owner never imply one. A mutation also needs a reason of 1 to 500 characters and writes an
//! audit entry keyed by its operation id. A customer never reaches the operator types.

mod account_actions;
mod accounts;
mod common;
mod finance;
mod lifecycle;
mod operations;

/// Admin view of the configured profit margin in basis points (`2_000` = 20.00%).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PricingMarginView {
    pub profit_margin_bps: u32,
    pub default_margin_bps: u32,
    pub max_margin_bps: u32,
}

pub(super) use account_actions::{
    clear_signup_flag, hold_asset, release_asset, resend_link, reset_profile,
    revoke_account_session, sign_out_everywhere, suspend, unsuspend,
};
pub(super) use accounts::{account, accounts, summary};
pub(super) use finance::{
    account_reviews, decide_review, dispute_evidence, disputes, goodwill_credit, pause_provider,
    pricing_margin, providers, reconciliation, refund, resume_provider, review_queue,
    set_pricing_margin,
};
pub(super) use lifecycle::{
    delete_account, delete_child_account, erase_suspension_record, restore_account,
    suspension_record,
};
pub(super) use operations::{
    audit, close_table, restart_table, reverse_action, stop_table, table_detail, tables,
};
