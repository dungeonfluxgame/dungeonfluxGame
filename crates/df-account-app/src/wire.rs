//! The JSON contract between the account app and its server API (`df-portal` `app_api`).
//!
//! Customer types carry only what is paid (coordinator decision 26): pace price per table-hour,
//! estimates, maximums, actual charges per line and balances. They have no field for the table
//! fee, the multiplier or a provider price, so a customer reply cannot leak one. Operator types
//! (`Admin*`, `LedgerEntry`) keep the full breakdown. Money is integer micro-dollars or cents.

use serde::{Deserialize, Serialize};

use crate::wire_campaign::Reason;

/// Every API path starts with this.
pub const API_PREFIX: &str = "/app/api";
pub const CURRENT_TERMS_VERSION: &str = "terms-2026-10";
/// The header every mutating request carries its CSRF token in.
pub const CSRF_HEADER: &str = "x-df-csrf";
/// The CSRF form name the API's tokens are derived for.
pub const CSRF_FORM: &str = "app-api";
/// The header the display device calls (redeem, renew) carry instead of a CSRF token. A custom
/// header forces a CORS preflight the server never answers (S1 8.5 step 4).
pub const DEVICE_HEADER: &str = "x-df-device";
/// Longest operator reason accepted (B plan 10.1).
pub const MAXIMUM_REASON_CHARS: usize = 500;

/// Why a request was refused, closed so the app can say what happened and what to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// No valid session; sign in again.
    SignedOut,
    /// Signed in, but this needs a capability the account does not hold.
    Forbidden,
    /// The email address is not verified yet.
    NotVerified,
    /// The request failed the CSRF, origin or content-type check.
    CsrfRefused,
    Throttled,
    /// Missing, or belonging to someone else (indistinguishable on purpose).
    NotFound,
    /// A field was refused; `refusal` says which and why.
    Invalid,
    /// The form was open too long or was sent twice with different fields.
    StaleForm,
    /// Nothing changed; trying again later is safe.
    Unavailable,
    /// Too much work in flight; trying again shortly is safe.
    Busy,
    /// A change may or may not have happened; look before repeating it.
    UnknownOutcome,
}

/// A refused field value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    EmailEmpty,
    EmailTooLong,
    EmailMalformed,
    PasswordTooShort,
    PasswordTooLong,
    PasswordMatchesEmail,
    PasswordCommon,
    PasswordMismatch,
    WrongPassword,
    ReauthenticationRequired,
    AdultRequired,
    UsResidentRequired,
    TermsRequired,
    DisplayNameTooLong,
    DisplayNameControlCharacter,
    AmountOutOfRange,
    /// The host's credit does not cover the table's spending limit; adding credit recovers it.
    InsufficientCredit,
    /// More than one way to pay is offered and none was chosen, or the one named is not offered.
    MethodNotChosen,
    /// The payment page of this attempt can no longer be used: it expired, was closed, or was
    /// never issued and its window passed. A new attempt starts from a fresh operation.
    CheckoutEnded,
    ReasonRequired,
    ReasonTooLong,
    SupportCaseRequired,
    CeilingOutOfRange,
    ConfirmationRequired,
    ConsentRequired,
    CampaignNameRequired,
    CampaignNameTooLong,
    AdventureRequired,
    ContentRatingRequired,
    SeatsOutOfRange,
    /// Play now's price or spending limit is no longer the one the customer was shown.
    PriceChanged,
    /// Another table (an unstarted lobby) is open, so a different adventure was not started; the
    /// host may close it and start the other.
    TableAlreadyOpen,
    /// The open table has started, so it cannot be replaced; the host resumes it.
    TableRunning,
    /// This Play now's table was not opened because another opened first and was withdrawn; the
    /// host presses Play now again.
    TableWithdrawn,
    /// The adventure is not in the catalog.
    AdventureUnavailable,
    CodeRequired,
    /// More lines or veils than a table keeps, or one that is empty or too long.
    SafetyEntriesOutOfRange,
    /// A humour level outside 0 to 3.
    HumourOutOfRange,
    /// Staff two-step: the code is wrong, already used or too old.
    StaffCodeRefused,
    /// Staff two-step: the sign-in is too old to show the set-up code; sign in again.
    StaffSignInAgain,
    /// Staff two-step: five wrong codes in 15 minutes; wait and try again.
    StaffThrottled,
    /// Staff two-step: too many wrong codes; the account owner must reset the authenticator.
    StaffLocked,
    /// Staff two-step: the set-up link is not valid (used, expired, replaced or someone else's).
    StaffLinkInvalid,
    /// The staff roles file is missing or broken (`planning/admin-controls.md` section 1).
    StaffRolesUnavailable,
    /// Staff suspended this account; sign-in is refused (`planning/admin-controls.md` section 4).
    AccountSuspended,
    /// Staff action: not on your own account.
    StaffActionOnSelf,
    /// Staff action: not on a staff account (the server command changes staff).
    StaffActionOnStaff,
    /// Staff action: too many destructive actions in the last hour.
    StaffHourlyLimit,
    /// Staff action: the account is already suspended, or the suspension shown has ended.
    SuspensionChanged,
    /// Re-send: the address is already verified.
    AlreadyVerifiedAddress,
    /// Staff action: this request was refused before and nothing changed; start a new one.
    StaffActionRefusedBefore,
    /// Reset profile: choose at least one part to reset.
    ProfileResetNothingChosen,
    /// Delete account: money or a hosted campaign is outstanding (listed on the account page).
    ClosureBlocked,
    /// Restore: the account is not closing, or its window has ended.
    AccountNotClosing,
    /// Restore: the account is suspended; end the suspension first.
    StaffUnsuspendFirst,
    /// The request date is not a real date, or is in the future.
    RequestDateInvalid,
    /// Child deletion: confirm that the account belongs to a child and must be deleted now.
    ChildDeletionNotConfirmed,
    /// Mark reviewed: the account has no open sign-up flag.
    NoSignupFlag,
    /// Reverse: this row is not an applied suspend, unsuspend or staff deletion of an account
    /// (`planning/admin-controls.md` section 13).
    NotReversible,
    /// Reverse: the row was reversed already, or the account changed since; nothing changed.
    ReverseSuperseded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: ErrorCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<Refusal>,
    /// Why a campaign request was refused (S1's closed set); beside `code`, never instead of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
}

impl ApiError {
    pub const fn of(code: ErrorCode) -> Self {
        Self {
            code,
            refusal: None,
            reason: None,
        }
    }

    pub const fn refused(refusal: Refusal) -> Self {
        Self {
            code: ErrorCode::Invalid,
            refusal: Some(refusal),
            reason: None,
        }
    }

    pub const fn because(code: ErrorCode, reason: Reason) -> Self {
        Self {
            code,
            refusal: None,
            reason: Some(reason),
        }
    }
}

/// Who is signed in, and the CSRF token for this session or anonymous visit.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionView {
    #[serde(default)]
    pub google_enabled: bool,
    pub csrf: String,
    pub account: Option<AccountView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dev_sign_in: Option<Vec<DevSignIn>>,
    /// True when this deployment launches standalone live sessions directly via
    /// `POST /app/api/live-session` instead of placing tables on separate table hosts.
    #[serde(default)]
    pub live_session_available: bool,
}

impl std::fmt::Debug for SessionView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SessionView")
            .field("google_enabled", &self.google_enabled)
            .field("csrf", &"[redacted]")
            .field("account", &self.account)
            .field("dev_sign_in", &self.dev_sign_in)
            .field("live_session_available", &self.live_session_available)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevSignIn {
    pub label: String,
    pub email: String,
    pub password: String,
}

impl std::fmt::Debug for DevSignIn {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DevSignIn")
            .field("label", &self.label)
            .field("email", &self.email)
            .field("password", &"[redacted]")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountView {
    /// The account's stable id (hex): it never changes when the email does, so the page keys
    /// what it keeps on this device for an account (a table action not yet confirmed) by it.
    /// Empty from a server that predates it (a bundle newer than its server during a rolling
    /// deploy), and the page then keys by the email (`Model::account_key`).
    #[serde(default)]
    pub id: String,
    pub email: String,
    pub display_name: Option<String>,
    pub is_verified: bool,
    /// Present only for operators; the server re-checks every capability on every request.
    pub operator: Option<OperatorView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperatorView {
    pub capabilities: Vec<OperatorCapability>,
    /// Whether this sign-in passed the operator second factor (plan 9.13).
    pub has_second_factor: bool,
}

/// What an operator may do in the console. Payer, host or owner never imply any of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorCapability {
    /// Read accounts, ledgers, disputes, reconciliation, providers and the audit log.
    SupportInspect,
    Refund,
    /// A goodwill credit (promotional class, never cash value); there is no "set balance".
    GoodwillCredit,
    DisputeResponse,
    /// Pause or resume a provider, independent of game read-only access.
    ProviderControl,
    ContentReview,
    /// Read the staff audit log (`planning/staff-access.md` section 1).
    AuditInspect,
    /// See a customer's full email address; everyone else sees it masked.
    EmailReveal,
    /// Suspend and unsuspend accounts (`planning/admin-controls.md`).
    AccountRestriction,
    /// Sign an account out of one session or everywhere.
    SessionTerminate,
    /// Clear profile data and hold portraits.
    ProfileReset,
    /// Delete an account's data (30-day window).
    AccountDeletion,
    /// Restore a closing account at its holder's request.
    AccountRestore,
    /// Reverse an earlier staff action.
    ActionReverse,
    /// Send a verification or reset link again.
    LinkResend,
    /// Delete a child's account at once (admin only).
    ChildDeletion,
    /// Read-only inspection of live game tables (`planning/live-tables.md` D1).
    TableInspect,
    /// Staff Restart, Stop now, and Close on live game tables (`planning/live-tables.md` D2).
    TableControl,
}

/// A fresh idempotency key for one form, issued by the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationView {
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignUpRequest {
    pub email: String,
    pub password: String,
    pub is_adult: bool,
    pub is_us_resident: bool,
    pub accepts_terms: bool,
    pub terms_version: String,
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignInRequest {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenRequest {
    pub token: String,
}

/// Verification replaces the sign-up password: the mailbox owner chooses the password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyEmailRequest {
    pub token: String,
    pub password: String,
    pub confirmation: String,
}

/// Development-outbox only: asks the development portal for the latest verification token for
/// `email` when no real mail provider is configured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevVerifyLinkRequest {
    pub email: String,
}

/// Development-outbox only: the verification token extracted from the local outbox.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevVerifyLinkView {
    pub token: String,
}

impl std::fmt::Debug for DevVerifyLinkView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DevVerifyLinkView")
            .field("token", &"[redacted]")
            .finish()
    }
}

/// Requests a short-lived signed `DFACCT1:...` grant token for entering the live game (`/play`).
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableTokenRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

/// Signed account grant returned by `POST /app/api/table-token`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableTokenView {
    pub token: String,
    pub account_id: String,
    pub display_name: String,
    pub expires_at_ms: u64,
}

impl std::fmt::Debug for TableTokenView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TableTokenView")
            .field("token", &"[redacted]")
            .field("account_id", &self.account_id)
            .field("display_name", &self.display_name)
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

/// Requests an isolated, session-scoped live game room (`/s/<session_id>/tv` and
/// `/s/<session_id>/play`) with session-bound host and display grants.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveSessionRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adventure_id: Option<String>,
}

/// Session-scoped TV and player URLs returned by `POST /app/api/live-session`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveSessionView {
    pub session_id: String,
    pub play_url: String,
    pub tv_url: String,
    pub join_url: String,
    pub expires_at_ms: u64,
}

fn redact_url_fragment(url: &str) -> String {
    match url.split_once('#') {
        Some((head, _)) => format!("{head}#[redacted]"),
        None => url.to_owned(),
    }
}

impl std::fmt::Debug for LiveSessionView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LiveSessionView")
            .field("session_id", &self.session_id)
            .field("play_url", &redact_url_fragment(&self.play_url))
            .field("tv_url", &redact_url_fragment(&self.tv_url))
            .field("join_url", &self.join_url)
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifyOutcome {
    Verified,
    AlreadyVerified,
    /// Unknown, expired or used link: one answer for all.
    InvalidLink,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForgotPasswordRequest {
    pub email: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResetPasswordRequest {
    pub token: String,
    pub password: String,
    pub confirmation: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResetOutcome {
    Reset,
    InvalidLink,
}

/// An accepted request whose result arrives by email (the same reply for every address).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accepted {
    pub accepted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewView {
    pub balance: BalanceView,
    pub trial: TrialView,
}

/// The five amounts of plan 9.7, in micro-dollars.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BalanceView {
    pub purchased_available_micro_dollars: u64,
    pub promotional_available_micro_dollars: u64,
    pub allocated_micro_dollars: u64,
    pub reserved_micro_dollars: u64,
    pub consumed_this_month_micro_dollars: u64,
}

/// The free-play credit granted when the email address is verified (decision 3 and D3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum TrialView {
    AwaitingVerification {
        amount_micro_dollars: u64,
    },
    Active {
        granted_micro_dollars: u64,
        remaining_micro_dollars: u64,
    },
    Spent {
        granted_micro_dollars: u64,
    },
    /// The address is verified and eligible; the credit is being added and appears shortly.
    Pending,
    /// The credit could not be added yet and no refusal applies; support can help if it stays
    /// missing.
    Delayed,
    /// An address this account has used already received a trial, on another account or on one
    /// that was deleted. One trial per verified address, even after deletion; changing address
    /// does not undo it.
    NotEligible,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreditOffers {
    /// B's processor port is in test mode: nobody is charged a real amount (plan 17, PAY).
    pub is_test_mode: bool,
    /// How the customer can pay, one entry per configured processor. The customer chooses; none
    /// means checkout is unavailable.
    #[serde(default)]
    pub methods: Vec<PaymentMethod>,
    pub preset_amounts_cents: Vec<u32>,
    pub custom_minimum_cents: u32,
    pub custom_maximum_cents: u32,
}

/// One way to pay: the processor's name as the server knows it, and what the customer reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaymentMethod {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateCheckoutRequest {
    pub amount_cents: u32,
    pub operation: String,
    /// The method the customer chose (`PaymentMethod::id`). Required when more than one is
    /// offered; a replay of an issued checkout ignores it.
    #[serde(default)]
    pub method: Option<String>,
}

/// Where the browser goes to pay. The return URL never credits anything (PAY-01).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckoutCreated {
    pub checkout_id: String,
    pub redirect_url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutStatus {
    /// Paid or not, the processor has not told us yet.
    Pending,
    Paid,
    /// The card company opened a dispute: the credit is held, not lost, until it closes.
    OnHold,
    Failed,
    Cancelled,
    /// The payment page timed out (or was never issued and its window passed): nothing was
    /// charged.
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckoutView {
    pub checkout_id: String,
    pub amount_cents: u32,
    pub status: CheckoutStatus,
    /// How much of the credit a refund or a lost dispute has already taken back. Zero for a
    /// payment nothing was taken from.
    #[serde(default)]
    pub taken_back_cents: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PacePreset {
    Story,
    Immersive,
    Cinematic,
    Custom,
}

/// A preset's table ceiling per active table-hour; `None` for Custom (the host sets it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetOffer {
    pub preset: PacePreset,
    pub ceiling_cents_per_hour: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FundingView {
    pub presets: Vec<PresetOffer>,
    /// True until the owner approves pricing: prices are shown as "proposed pilot pricing".
    pub is_proposed_pricing: bool,
    pub custom_minimum_cents_per_hour: u32,
    pub custom_maximum_cents_per_hour: u32,
    pub campaigns: Vec<CampaignFunding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CampaignFunding {
    pub campaign_id: String,
    pub name: String,
    /// Only the host chooses the table's pace; others see it.
    pub can_choose_pace: bool,
    pub preset: PacePreset,
    pub ceiling_cents_per_hour: u32,
    /// The open lobby or running session whose pot this account can add to, if any.
    pub session: Option<SessionFunding>,
}

/// What the table has, in what the table pays (plan 9.9; F section 18.9, customer-safe by type).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionFunding {
    pub session_id: String,
    pub pot_available_micro_dollars: u64,
    pub open_holds_micro_dollars: u64,
    pub spent_micro_dollars: u64,
    /// What this account has put in and what of it the host may still use.
    pub own_allocation_micro_dollars: u64,
    pub own_remaining_micro_dollars: u64,
    /// How long the pot lasts at the pace ceiling, and at the recent rate when there is one.
    pub runway_at_ceiling_minutes: Option<u32>,
    pub runway_at_recent_rate_minutes: Option<u32>,
    pub funds: FundsState,
    /// Whether other players see each person's contribution (plan 9.9).
    pub contributions_visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FundsState {
    Funded,
    Low,
    FundingRequired,
}

/// Adds credit from the caller's own balance to a session's pot, with the consent the plan asks
/// for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllocateRequest {
    pub session_id: String,
    pub amount_cents: u32,
    pub consents_to_host_spending: bool,
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetPaceRequest {
    pub campaign_id: String,
    pub preset: PacePreset,
    pub custom_ceiling_cents_per_hour: Option<u32>,
    pub operation: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatementFilter {
    #[default]
    All,
    TopUps,
    Spend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StatementTotals {
    pub topped_up_micro_dollars: u64,
    pub promotional_granted_micro_dollars: u64,
    pub spent_micro_dollars: u64,
    pub refunded_micro_dollars: u64,
}

/// A stretch of instants, both ends included, in milliseconds since the epoch. The statements
/// filter asks for the union of a list of these: the exact UTC instants of the local days the
/// person chose, which can be more than one stretch when a clock change repeats a midnight. Open
/// ends are 0 and `u64::MAX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstantRange {
    /// The first instant included.
    pub from_ms: u64,
    /// The last instant included.
    pub to_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonthlySummary {
    /// `YYYY-MM` in UTC.
    pub month: String,
    pub topped_up_micro_dollars: u64,
    pub promotional_granted_micro_dollars: u64,
    pub spent_micro_dollars: u64,
    pub refunded_micro_dollars: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CampaignSpend {
    pub campaign_name: String,
    pub spent_micro_dollars: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatementsView {
    pub lines: Vec<StatementLine>,
    pub next_cursor: Option<String>,
    #[serde(default)]
    pub totals: StatementTotals,
    #[serde(default)]
    pub monthly: Vec<MonthlySummary>,
    #[serde(default)]
    pub per_campaign: Vec<CampaignSpend>,
}

/// One customer-safe statement line (plan 7.2): what, when, where, how much, its status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatementLine {
    pub line_id: String,
    pub at_ms: u64,
    pub category: StatementCategory,
    pub campaign_name: Option<String>,
    pub quantity: Quantity,
    pub direction: Direction,
    pub amount_micro_dollars: u64,
    pub status: LineStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatementCategory {
    TableTime,
    Narration,
    SceneImage,
    Portrait,
    Music,
    Purchase,
    TrialCredit,
    GoodwillCredit,
    TechnicalCredit,
    Refund,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "unit")]
pub enum Quantity {
    None,
    Seconds { seconds: u64 },
    AudioTenthsOfMinute { tenths: u64 },
    Images { count: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Adds to the balance (purchase, credit, refund reversal).
    Credit,
    /// Spends from the balance.
    Charge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineStatus {
    Settled,
    /// A hold or a session still settling: may still go down, never up.
    Provisional,
    Pending,
    Refunded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignInMethod {
    Password,
    Google,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClosureState {
    Open,
    Closing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EmailPreferences {
    pub product_news: bool,
    pub session_reminders: bool,
    /// Transactional mail is always sent; shown so the form cannot imply otherwise.
    pub transactional_always_on: bool,
}

impl EmailPreferences {
    /// What a customer who never saved a choice has, and what a staff profile reset restores:
    /// product news off, session reminders on.
    pub const DEFAULT: Self = Self {
        product_news: false,
        session_reminders: true,
        transactional_always_on: true,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportStatus {
    NotRequested,
    Requested,
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsView {
    pub email: String,
    pub display_name: Option<String>,
    pub sessions: Vec<DeviceSession>,
    pub closure_blockers: Vec<ClosureBlocker>,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub is_verified: bool,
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
    pub email_preferences: EmailPreferences,
    #[serde(default = "default_export_status")]
    pub export_status: ExportStatus,
}

fn default_closure_state() -> ClosureState {
    ClosureState::Open
}

fn default_export_status() -> ExportStatus {
    ExportStatus::NotRequested
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSession {
    #[serde(default)]
    pub session_id: String,
    pub device: DeviceKind,
    pub signed_in_at_ms: u64,
    pub last_seen_at_ms: u64,
    pub is_current: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Phone,
    Tablet,
    Desktop,
    Unknown,
}

/// What must be settled before the account can close (J14; S1 8.7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ClosureBlocker {
    HostsActiveCampaign { campaign_name: String },
    PurchasedBalance { amount_micro_dollars: u64 },
    PendingHolds { amount_micro_dollars: u64 },
    OpenDispute,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileRequest {
    pub display_name: String,
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloseAccountRequest {
    pub password: String,
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeEmailRequest {
    pub new_email: String,
    pub password: String,
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub password: String,
    pub confirmation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmailPreferencesRequest {
    pub product_news: bool,
    pub session_reminders: bool,
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportRequest {
    pub password: String,
    pub operation: String,
}

/// The prepared copy of the account's data, answered to `POST /app/api/settings/export/download`
/// after the password (or a fresh Google confirmation) is checked again. The browser saves
/// `document` as `filename`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportDocumentView {
    pub filename: String,
    pub document: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportView {
    pub status: ExportStatus,
    pub requested_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevokeSessionRequest {
    /// One sign-in session id, as listed in `SettingsView::sessions`.
    pub session_id: String,
}

/// Plain numbers for the dashboard, computed server-side from the account's own records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AccountStats {
    pub played_seconds_total: u64,
    pub played_seconds_this_month: u64,
    pub play_sessions: u64,
    pub campaigns_active: u64,
    pub campaigns_archived: u64,
    pub characters: u64,
    pub players_hosted: u64,
    pub assets_generated: u64,
    pub spent_this_month_micro_dollars: u64,
    pub spent_lifetime_micro_dollars: u64,
    /// The part of the lifetime spend that was spent at tables (time and what the table's
    /// requests cost), not on things made for the account itself such as a hero's portrait.
    #[serde(default)]
    pub spent_at_tables_micro_dollars: u64,
    /// Table spend divided by total table-hours; zero when nothing was played.
    pub average_spend_per_table_hour_micro_dollars: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaySessionRow {
    pub session_id: String,
    pub campaign_id: String,
    pub campaign_name: String,
    pub started_at_ms: u64,
    pub ended_at_ms: Option<u64>,
    pub duration_seconds: u64,
    pub players: u32,
    pub spent_micro_dollars: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaySessionsView {
    pub sessions: Vec<PlaySessionRow>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Portrait,
    Scene,
    Music,
    Video,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetHoldState {
    Ready,
    Held,
    Retained,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetRow {
    pub asset_id: String,
    pub kind: AssetKind,
    pub campaign_id: Option<String>,
    pub campaign_name: Option<String>,
    pub created_at_ms: u64,
    pub size_bytes: u64,
    /// Thumbnail through the existing media URL scheme (`/app/assets/...` is the bundle;
    /// media bytes use this server-provided path).
    pub thumbnail_url: Option<String>,
    /// Where the whole asset opens (a picture to view, a track or clip to play), through the same
    /// server-provided media scheme; `None` when there is nothing to open yet.
    #[serde(default)]
    pub media_url: Option<String>,
    pub hold_state: AssetHoldState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetsView {
    pub assets: Vec<AssetRow>,
    pub next_cursor: Option<String>,
    pub total: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosedView {
    pub delete_after_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevokedView {
    pub revoked: u64,
}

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

// Live tables (admin controls phase D, `planning/live-tables.md`).

/// Health of a live table row, ordered worst first (`planning/live-tables.md` section 2.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableHealth {
    LoopDown,
    Unresponsive,
    Stopping,
    Crashed,
    WaitingOnFunding,
    Restarting,
    Starting,
    Draining,
    Running,
}

impl TableHealth {
    pub const ALL: [Self; 9] = [
        Self::LoopDown,
        Self::Unresponsive,
        Self::Stopping,
        Self::Crashed,
        Self::WaitingOnFunding,
        Self::Restarting,
        Self::Starting,
        Self::Draining,
        Self::Running,
    ];

    pub const fn query_value(self) -> &'static str {
        match self {
            Self::LoopDown => "loop_down",
            Self::Unresponsive => "unresponsive",
            Self::Stopping => "stopping",
            Self::Crashed => "crashed",
            Self::WaitingOnFunding => "waiting_on_funding",
            Self::Restarting => "restarting",
            Self::Starting => "starting",
            Self::Draining => "draining",
            Self::Running => "running",
        }
    }

    pub fn from_query(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|health| health.query_value() == value)
    }
}

/// Slot occupancy of one table-host machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableMachineFleet {
    pub machine: String,
    pub slots_used: u32,
    pub slots_total: u32,
}

/// Fleet header computed over all rows (`planning/live-tables.md` section 2.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableFleet {
    pub placer_holder: Option<String>,
    pub lease_until_ms: Option<u64>,
    pub loop_running: bool,
    pub machines: Vec<TableMachineFleet>,
    pub queue_length: u32,
    pub oldest_wait_ms: Option<u64>,
    pub blocked_count: u32,
}

/// One row of the Live tables list (`planning/live-tables.md` section 2.2).
/// Never carries game content, secrets, ports, fences, or player names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableRow {
    pub session_id: String,
    pub campaign_id: String,
    pub campaign_name: String,
    pub host_account_id: String,
    pub host_email: String,
    pub health: TableHealth,
    pub phase: String,
    pub funding_state: String,
    pub ready_at_ms: Option<u64>,
    pub last_heartbeat_ms: Option<u64>,
    pub last_phone_seen_ms: Option<u64>,
    pub machine: Option<String>,
    pub slot: Option<u32>,
    pub generation: u32,
    pub revision: u64,
    pub unclean_releases: u32,
    pub queue_position: Option<u32>,
    pub blocked_reason: Option<String>,
}

/// `GET /app/api/admin/tables`: fleet header plus bounded, sorted table rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableListView {
    pub now_ms: u64,
    pub fleet: TableFleet,
    pub rows: Vec<TableRow>,
    pub truncated: bool,
}

/// One placement history row for a session (`planning/live-tables.md` section 2.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TablePlacementRow {
    pub placement_id: String,
    pub generation: u32,
    pub state: String,
    pub machine: Option<String>,
    pub slot: Option<u32>,
    pub requested_at_ms: u64,
    pub ready_at_ms: Option<u64>,
    pub released_at_ms: Option<u64>,
    pub release_cause: Option<String>,
    pub ended_outcome: Option<String>,
}

/// One funding command row for a session (no amounts).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableFundingCommandRow {
    pub seq: u64,
    pub operation: String,
    pub state: String,
    pub attempts: u32,
    pub age_ms: u64,
}

/// Staff actions on a live table (`planning/live-tables.md` section 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableAction {
    Restart,
    Stop,
    Close,
}

impl TableAction {
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Restart => "restart",
            Self::Stop => "stop",
            Self::Close => "close",
        }
    }
}

/// `GET /app/api/admin/tables/{session_id}`: full diagnostic state for one session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableDetailView {
    pub now_ms: u64,
    pub row: TableRow,
    pub placements: Vec<TablePlacementRow>,
    pub standing_intent: Option<String>,
    pub intent_id: Option<String>,
    pub intent_age_ms: Option<u64>,
    pub restart_pending: bool,
    pub start_state: Option<String>,
    pub start_attempt: Option<u32>,
    pub start_abort_reason: Option<String>,
    pub seated_count: Option<u32>,
    pub funding_commands: Vec<TableFundingCommandRow>,
    pub end_cause: Option<String>,
    pub offered_actions: Vec<TableAction>,
}

/// `POST /app/api/admin/tables/{session_id}/{restart|stop|close}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableActionRequest {
    pub reason: String,
    pub operation: String,
    #[serde(default)]
    pub code: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_secret_types_redact_sensitive_fields_in_debug() {
        let csrf = "csrf-secret-value-999";
        let password = "dev-password-secret-888";
        let token = "staff-enrol-token-777";
        let code = "654321";

        let session = SessionView {
            google_enabled: false,
            csrf: csrf.to_owned(),
            account: None,
            dev_sign_in: Some(vec![DevSignIn {
                label: "Dev".to_owned(),
                email: "dev@example.test".to_owned(),
                password: password.to_owned(),
            }]),
            live_session_available: false,
        };
        let session_dbg = format!("{session:?}");
        assert!(!session_dbg.contains(csrf), "leaked csrf: {session_dbg}");
        assert!(
            !session_dbg.contains(password),
            "leaked password: {session_dbg}"
        );
        assert!(session_dbg.contains("[redacted]"), "got: {session_dbg}");

        let enrol = StaffEnrolmentRequest {
            token: token.to_owned(),
        };
        let enrol_dbg = format!("{enrol:?}");
        assert!(!enrol_dbg.contains(token), "leaked token: {enrol_dbg}");
        assert!(enrol_dbg.contains("[redacted]"), "got: {enrol_dbg}");

        let confirm = StaffConfirmRequest {
            token: token.to_owned(),
            code: code.to_owned(),
        };
        let confirm_dbg = format!("{confirm:?}");
        assert!(!confirm_dbg.contains(token), "leaked token: {confirm_dbg}");
        assert!(!confirm_dbg.contains(code), "leaked code: {confirm_dbg}");
        assert!(confirm_dbg.contains("[redacted]"), "got: {confirm_dbg}");

        let second_step = StaffCodeRequest {
            code: code.to_owned(),
        };
        let second_step_dbg = format!("{second_step:?}");
        assert!(
            !second_step_dbg.contains(code),
            "leaked code: {second_step_dbg}"
        );
        assert!(
            second_step_dbg.contains("[redacted]"),
            "got: {second_step_dbg}"
        );
    }
}
