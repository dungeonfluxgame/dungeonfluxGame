use serde::{Deserialize, Serialize};

use super::OperatorCapability;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisputeRow {
    pub dispute_id: String,
    pub account_id: String,
    pub amount_cents: u32,
    pub status: DisputeStatus,
    pub opened_at_ms: u64,
    pub evidence_due_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisputeStatus {
    NeedsResponse,
    UnderReview,
    Won,
    Lost,
}

/// One account review row for the operator's list (`GET /app/api/admin/account-reviews`): an
/// external refund larger than the available credit, or a dispute correction the ledger could not
/// account for (#1974). Amounts are micro-dollars.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountReviewView {
    pub processor: String,
    /// `<payment>:<refund id>`, `legacy:<payment>`, or a loss's dispute reference.
    pub refund_ref: String,
    pub account_id: String,
    pub lot_id: String,
    pub reason: AccountReviewReason,
    pub shortfall_micro_dollars: u64,
    pub resolved_micro_dollars: u64,
    /// Whether some of the shortfall is still unresolved.
    pub open: bool,
    pub raised_at_ms: u64,
    /// Why the console cannot release this review's held-back credit, while it cannot
    /// ([`REVIEW_RELEASE_UNAVAILABLE`]); `None` once a release can be made from it.
    pub release_unavailable: Option<String>,
}

/// What the review list and the operator's account page say while no operator holds the database
/// authority a release needs (the operator's database login, TODO(FIN-11)).
pub const REVIEW_RELEASE_UNAVAILABLE: &str =
    "release requires an operator with database authority — not available yet";

/// Why an account review row was raised.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountReviewReason {
    ExternalRefundOverAvailable,
    DisputeCorrectionUnbooked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReasonRequest {
    pub reason: String,
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconciliationView {
    pub last_run_at_ms: Option<u64>,
    pub differences: Vec<ReconciliationDifference>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconciliationDifference {
    pub kind: ReconciliationKind,
    pub reference: String,
    pub difference_micro_dollars: u64,
    pub found_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReconciliationKind {
    ProcessorCapture,
    ProcessorRefund,
    Payout,
    SupplierUsage,
    AgedReservation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderRow {
    pub provider_id: String,
    pub name: String,
    pub health: ProviderHealth,
    pub error_rate_permille: u32,
    pub open_exposure_micro_dollars: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderHealth {
    Healthy,
    Degraded,
    Paused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewItem {
    pub item_id: String,
    pub kind: ReviewKind,
    pub campaign_name: String,
    pub submitted_at_ms: u64,
    /// `staged_at + quarantine_max_age` (O2 6.2): after it the upload is rejected unreviewed.
    pub review_deadline_ms: u64,
    pub flag: ReviewFlag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewKind {
    UploadedPortrait,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewFlag {
    PossibleRealPerson,
    PossibleExplicitContent,
    ScreenUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    Approve,
    Reject,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewDecisionRequest {
    pub decision: ReviewDecision,
    pub reason: String,
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditRow {
    pub audit_id: String,
    pub at_ms: u64,
    pub operator: String,
    pub action: AuditAction,
    pub target: String,
    pub reason: String,
    /// This operator may reverse the row (`POST admin/audit/{audit_id}/reverse`): applied, a
    /// reversible kind, not reversed yet, and both capabilities held. The server decides.
    #[serde(default)]
    pub reversible: bool,
    /// The row this one reverses, when it was made by Reverse.
    #[serde(default)]
    pub reverses: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditAction {
    Refund,
    GoodwillCredit,
    DisputeEvidence,
    ProviderPaused,
    ProviderResumed,
    ReviewApproved,
    ReviewRejected,
    EmailViewed,
    SignInSessionRevoked,
    AssetHeld,
    AssetReleased,
    Suspended,
    Unsuspended,
    SignedOutEverywhere,
    LinkResent,
    ProfileReset,
    AccountClosed,
    AccountRestored,
    ChildAccountDeleted,
    SignupFlagCleared,
    SuspensionRecordViewed,
    SuspensionRecordErased,
    StaffGranted,
    StaffRevoked,
    StaffEnrolment,
    StaffSecondStep,
    TableRestarted,
    TableStopped,
    TableClosed,
    /// Any other recorded staff read or action.
    Other,
}

/// `POST staff/enrolment`: the set-up link's token (from the address fragment).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StaffEnrolmentRequest {
    pub token: String,
}

impl std::fmt::Debug for StaffEnrolmentRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StaffEnrolmentRequest")
            .field("token", &"[redacted]")
            .finish()
    }
}

/// The pending authenticator secret, shown on the set-up page until it is confirmed. `Debug`
/// prints nothing of it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaffEnrolmentView {
    /// Base32, for typing into an authenticator app.
    pub secret: String,
    /// The `otpauth://` address, for apps that take a link.
    pub otpauth_uri: String,
    /// The address as a QR grid, drawn by the page.
    pub qr: crate::wire_campaign::QrModules,
}

impl std::fmt::Debug for StaffEnrolmentView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("StaffEnrolmentView(<redacted>)")
    }
}

/// `POST staff/enrolment/confirm`: the token and the first code.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StaffConfirmRequest {
    pub token: String,
    pub code: String,
}

impl std::fmt::Debug for StaffConfirmRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StaffConfirmRequest")
            .field("token", &"[redacted]")
            .field("code", &"[redacted]")
            .finish()
    }
}

/// `POST staff/second-step`: this sign-in's code.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StaffCodeRequest {
    pub code: String,
}

impl std::fmt::Debug for StaffCodeRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StaffCodeRequest")
            .field("code", &"[redacted]")
            .finish()
    }
}

/// Where a staff member's authenticator stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StaffTwoStep {
    NotSetUp,
    /// Sent a set-up link, not confirmed yet.
    Pending,
    Active,
    /// Reset or locked: needs a new set-up link.
    Revoked,
}

/// One row of the Staff page: never a full email.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaffMemberView {
    pub email: String,
    /// The roles file's name for these capabilities; `None`: a custom set.
    pub role: Option<String>,
    pub capabilities: Vec<OperatorCapability>,
    pub expires_at_ms: u64,
    pub is_revoked: bool,
    pub two_step: StaffTwoStep,
}

/// `GET staff`: staff with a grant in the last 90 days.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaffView {
    pub members: Vec<StaffMemberView>,
}
