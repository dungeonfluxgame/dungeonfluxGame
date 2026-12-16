use serde::{Deserialize, Serialize};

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
