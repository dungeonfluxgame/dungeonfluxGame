use serde::{Deserialize, Serialize};

use super::{
    AssetRow, AuditRow, BalanceView, CampaignFunding, ClosureBlocker, ClosureState, DeviceSession,
    DisputeRow, LineStatus, MonthlySummary, PlaySessionRow, SignInMethod, StatementTotals,
    default_closure_state,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminSummary {
    pub accounts: u64,
    pub verified_accounts: u64,
    pub customer_liability_micro_dollars: u64,
    pub open_disputes: u64,
    pub reconciliation_differences: u64,
    pub providers_degraded: u64,
    pub review_pending: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminAccountRow {
    pub account_id: String,
    pub email_masked: String,
    pub display_name: Option<String>,
    pub is_verified: bool,
    pub standing: Standing,
    pub balance_micro_dollars: u64,
    #[serde(default)]
    pub last_activity_at_ms: Option<u64>,
    #[serde(default)]
    pub lifetime_topups_micro_dollars: u64,
    #[serde(default)]
    pub lifetime_spend_micro_dollars: u64,
    #[serde(default)]
    pub campaign_names: Vec<String>,
    /// The billing reads answered unavailable: the amounts above are not known (shown as such).
    #[serde(default)]
    pub billing_unavailable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Standing {
    Active,
    Restricted,
    Closing,
    /// Staff suspended the account: it cannot sign in (`planning/admin-controls.md` section 4).
    Suspended,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminAccountDetail {
    pub account: AdminAccountRow,
    pub ledger: Vec<LedgerEntry>,
    pub refundable_lots: Vec<RefundableLot>,
    /// Unmasked only when the caller holds the inspect capability; every read is audited.
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub terms_version: Option<String>,
    #[serde(default)]
    pub terms_accepted_at_ms: Option<u64>,
    #[serde(default)]
    pub adult_attested_at_ms: Option<u64>,
    #[serde(default = "default_closure_state")]
    pub closure_state: ClosureState,
    #[serde(default)]
    pub sign_in_methods: Vec<SignInMethod>,
    #[serde(default)]
    pub sessions: Vec<DeviceSession>,
    #[serde(default)]
    pub play_sessions: Vec<PlaySessionRow>,
    #[serde(default)]
    pub assets: Vec<AssetRow>,
    #[serde(default)]
    pub balance: Option<BalanceView>,
    #[serde(default)]
    pub campaign_funding: Vec<CampaignFunding>,
    #[serde(default)]
    pub disputes: Vec<DisputeRow>,
    #[serde(default)]
    pub audit: Vec<AuditRow>,
    #[serde(default)]
    pub statement_totals: StatementTotals,
    #[serde(default)]
    pub monthly: Vec<MonthlySummary>,
    /// The open staff suspension, if any.
    #[serde(default)]
    pub suspension: Option<SuspensionView>,
    /// The billing reads answered unavailable: ledger, balance, funding, statements and disputes
    /// are empty because they are not known, not because there are none.
    #[serde(default)]
    pub billing_unavailable: bool,
    /// When a closing account's data is deleted (its restore window ends).
    #[serde(default)]
    pub delete_after_ms: Option<u64>,
    /// What stops deleting the account now (money first, then hosted campaigns).
    #[serde(default)]
    pub closure_blockers: Vec<ClosureBlocker>,
    /// When the account's verified address matched a suspension record (waiting for review).
    #[serde(default)]
    pub signup_flagged_at_ms: Option<u64>,
}

/// `POST admin/suspension-records/lookup`: the address of an access request, in the body so it
/// never reaches a URL, a proxy log or browser history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuspensionRecordLookup {
    pub email: String,
}

/// What `POST admin/suspension-records/lookup` finds kept about an address after a suspended
/// account was deleted (`planning/admin-controls.md` section 7); dates only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuspensionRecordView {
    pub found: bool,
    pub suspended_at_ms: Option<u64>,
    pub deleted_at_ms: Option<u64>,
}

/// `POST admin/suspension-records/erase`: erases an address's suspension record (a successful
/// objection or erasure request).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminRecordEraseRequest {
    pub email: String,
    pub reason: String,
    pub operation: String,
}

/// `POST admin/accounts/{id}/reset-profile`: the parts to reset (at least one), with a reason and
/// a fresh code (`planning/admin-controls.md` section 5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminProfileResetRequest {
    pub operation: String,
    pub reason: String,
    pub code: String,
    pub clear_display_name: bool,
    pub reset_email_preferences: bool,
    pub hold_portraits: bool,
}

/// `POST admin/accounts/{id}/delete-child`: the admin-only immediate deletion of a child's
/// account (`planning/admin-controls.md` section 5); `confirm_child` is the second confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminChildDeletionRequest {
    pub operation: String,
    pub reason: String,
    pub code: String,
    pub confirm_child: bool,
}

/// How staff confirmed that a deletion or restore request came from the account holder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HolderCheck {
    /// The request came from, or was confirmed by a reply from, the account's email of record.
    ReplyFromEmailOfRecord,
}

/// `POST admin/accounts/{id}/delete` and `.../restore`: done at the account holder's verified
/// request; the request date (`YYYY-MM-DD`) and the check are recorded with the reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminHolderRequest {
    pub operation: String,
    pub reason: String,
    pub code: String,
    pub requested_on: String,
    pub checked_by: HolderCheck,
}

/// An account's open suspension, for the console banner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuspensionView {
    /// The suspending operation's id (unsuspend names it).
    pub operation: String,
    pub suspended_at_ms: u64,
    /// The staff member, masked.
    pub suspended_by: String,
    /// From the reason store; `None` if it was never recorded.
    pub reason: Option<String>,
}

/// `POST admin/accounts/{id}/suspend` and `.../sign-out-everywhere`: a staff action with its
/// reason and a fresh 6-digit code (`planning/admin-controls.md` section 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminActionRequest {
    pub operation: String,
    pub reason: String,
    pub code: String,
    /// Sign out everywhere only: also send a password reset link.
    #[serde(default)]
    pub send_reset: bool,
}

/// `POST admin/accounts/{id}/unsuspend`: ends the named suspension.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminUnsuspendRequest {
    pub operation: String,
    pub reason: String,
    pub code: String,
    /// `SuspensionView.operation` as shown.
    pub suspension: String,
}

/// Which link staff send again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResendLink {
    Verification,
    PasswordReset,
}

/// `POST admin/accounts/{id}/resend-link`: no code (`planning/admin-controls.md` section 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminResendRequest {
    pub operation: String,
    pub reason: String,
    pub link: ResendLink,
}

/// Tabs of the operator account page (client-side selection only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdminTab {
    #[default]
    Details,
    SignInSessions,
    PlaySessions,
    Assets,
    Funding,
    History,
    RefundsDisputes,
    Audit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminRevokeSessionRequest {
    pub session_id: String,
    pub reason: String,
    pub operation: String,
    /// A fresh 6-digit code (`planning/admin-controls.md` section 3).
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminAssetHoldRequest {
    pub held: bool,
    pub reason: String,
    pub operation: String,
    /// A fresh 6-digit code (`planning/admin-controls.md` section 3).
    pub code: String,
}

/// A journal line with the full breakdown, for operators only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerEntry {
    pub entry_id: String,
    pub at_ms: u64,
    pub kind: LedgerKind,
    pub campaign_name: Option<String>,
    pub retail_micro_dollars: u64,
    pub table_fee_micro_dollars: u64,
    pub multiplier_permille: u32,
    pub provider: Option<String>,
    pub provider_cost_micro_dollars: u64,
    pub price_version: String,
    pub status: LineStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LedgerKind {
    Purchase,
    TrialGrant,
    GoodwillCredit,
    Usage,
    Refund,
    DisputeHold,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefundableLot {
    pub lot_id: String,
    pub purchased_at_ms: u64,
    pub refundable_cents: u32,
    pub card_suffix: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefundRequest {
    pub account_id: String,
    pub lot_id: String,
    pub amount_cents: u32,
    pub reason: String,
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoodwillCreditRequest {
    pub account_id: String,
    pub amount_cents: u32,
    pub reason: String,
    pub support_case: String,
    pub operation: String,
}

/// An operator action that is either done or waiting on the processor; always audited.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminActionView {
    pub audit_id: String,
    pub outcome: ActionOutcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionOutcome {
    Done,
    /// Sent to the processor; the final status arrives by webhook.
    Pending,
    /// Signed out everywhere, but the reset link was not sent (the account's own sending limit,
    /// or no address).
    DoneLinkNotSent,
    /// Closed now; retention finishes deleting the data on its next pass.
    DeletionFinishing,
}
