//! Durable operator authority contracts. Values alone confer no caller authorization.
//! MFA cryptography and HTTP admission belong to their respective adapters.

use sha2::{Digest, Sha256};

use df_types::{AccountId, OperationId, TenantId, WebSessionId};

/// Maximum lifetime of a newly issued operator grant, in milliseconds.
pub const MAXIMUM_OPERATOR_GRANT_MS: u64 = 30 * 24 * 60 * 60 * 1_000;
/// Maximum number of rows returned by an operator projection.
pub const MAXIMUM_OPERATOR_PAGE: u16 = 100;

/// Explicit independent powers; no capability implies another capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(i16)]
pub enum OperatorCapability {
    SupportInspect = 1,
    EmailReveal,
    AccountRestriction,
    SessionInspect,
    SessionTerminate,
    Refund,
    GoodwillCredit,
    SupportTriage,
    SupportContent,
    ContentReview,
    AuditInspect,
    /// Admin controls (`planning/admin-controls.md` section 2).
    ProfileReset,
    AccountDeletion,
    AccountRestore,
    ActionReverse,
    LinkResend,
    /// The admin-only immediate deletion of a child's account.
    ChildDeletion,
    /// Read-only inspection of live game tables (`planning/live-tables.md` D1).
    TableInspect,
    /// Staff Restart, Stop now, and Close on live game tables (`planning/live-tables.md` D2).
    TableControl,
}

impl OperatorCapability {
    pub const ALL: [Self; 19] = [
        Self::SupportInspect,
        Self::EmailReveal,
        Self::AccountRestriction,
        Self::SessionInspect,
        Self::SessionTerminate,
        Self::Refund,
        Self::GoodwillCredit,
        Self::SupportTriage,
        Self::SupportContent,
        Self::ContentReview,
        Self::AuditInspect,
        Self::ProfileReset,
        Self::AccountDeletion,
        Self::AccountRestore,
        Self::ActionReverse,
        Self::LinkResend,
        Self::ChildDeletion,
        Self::TableInspect,
        Self::TableControl,
    ];

    /// The name the roles file uses.
    pub const fn name(self) -> &'static str {
        match self {
            Self::SupportInspect => "support_inspect",
            Self::EmailReveal => "email_reveal",
            Self::AccountRestriction => "account_restriction",
            Self::SessionInspect => "session_inspect",
            Self::SessionTerminate => "session_terminate",
            Self::Refund => "refund",
            Self::GoodwillCredit => "goodwill_credit",
            Self::SupportTriage => "support_triage",
            Self::SupportContent => "support_content",
            Self::ContentReview => "content_review",
            Self::AuditInspect => "audit_inspect",
            Self::ProfileReset => "profile_reset",
            Self::AccountDeletion => "account_deletion",
            Self::AccountRestore => "account_restore",
            Self::ActionReverse => "action_reverse",
            Self::LinkResend => "link_resend",
            Self::ChildDeletion => "child_deletion",
            Self::TableInspect => "table_inspect",
            Self::TableControl => "table_control",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|capability| capability.name() == name)
    }

    pub fn from_code(code: i16) -> Option<Self> {
        match code {
            1 => Some(Self::SupportInspect),
            2 => Some(Self::EmailReveal),
            3 => Some(Self::AccountRestriction),
            4 => Some(Self::SessionInspect),
            5 => Some(Self::SessionTerminate),
            6 => Some(Self::Refund),
            7 => Some(Self::GoodwillCredit),
            8 => Some(Self::SupportTriage),
            9 => Some(Self::SupportContent),
            10 => Some(Self::ContentReview),
            11 => Some(Self::AuditInspect),
            12 => Some(Self::ProfileReset),
            13 => Some(Self::AccountDeletion),
            14 => Some(Self::AccountRestore),
            15 => Some(Self::ActionReverse),
            16 => Some(Self::LinkResend),
            17 => Some(Self::ChildDeletion),
            18 => Some(Self::TableInspect),
            19 => Some(Self::TableControl),
            _ => None,
        }
    }
}

/// The roles file (`content/staff-roles.json`, named by `DF_STAFF_ROLES`;
/// `planning/admin-controls.md` section 1): role names and the capabilities each expands to. It
/// only expands `staff grant --role` and labels the Staff page; the grant row's capabilities are
/// the live authority, so editing a role never changes a grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaffRoles(Vec<(String, OperatorCapabilities)>);

/// Why a roles file was refused; staff features stay off until it is fixed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StaffRolesError {
    /// Not the expected JSON shape.
    Malformed,
    /// A `schema` other than 1.
    UnsupportedSchema,
    /// No roles at all.
    Empty,
    /// A role name outside `[a-z][a-z0-9-]{0,31}`.
    BadName(String),
    /// A capability the store does not know.
    UnknownCapability(String),
    /// A role with no capabilities.
    EmptyRole(String),
}

impl StaffRoles {
    pub fn parse(json: &str) -> Result<Self, StaffRolesError> {
        let file: serde_json::Value =
            serde_json::from_str(json).map_err(|_| StaffRolesError::Malformed)?;
        let file = file.as_object().ok_or(StaffRolesError::Malformed)?;
        if file.keys().any(|key| key != "schema" && key != "roles") {
            return Err(StaffRolesError::Malformed);
        }
        if file.get("schema").and_then(serde_json::Value::as_u64) != Some(1) {
            return Err(StaffRolesError::UnsupportedSchema);
        }
        let listed = file
            .get("roles")
            .and_then(serde_json::Value::as_object)
            .ok_or(StaffRolesError::Malformed)?;
        if listed.is_empty() {
            return Err(StaffRolesError::Empty);
        }
        let mut sorted: Vec<(&String, &serde_json::Value)> = listed.iter().collect();
        sorted.sort_by(|left, right| left.0.cmp(right.0));
        let mut roles = Vec::with_capacity(sorted.len());
        for (name, capability_names) in sorted {
            let name = name.clone();
            let capability_names = capability_names
                .as_array()
                .ok_or(StaffRolesError::Malformed)?
                .iter()
                .map(|value| value.as_str().map(str::to_owned))
                .collect::<Option<Vec<String>>>()
                .ok_or(StaffRolesError::Malformed)?;
            let valid_name = name.len() <= 32
                && name
                    .bytes()
                    .next()
                    .is_some_and(|byte| byte.is_ascii_lowercase())
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
            if !valid_name {
                return Err(StaffRolesError::BadName(name));
            }
            let mut capabilities = Vec::with_capacity(capability_names.len());
            for capability in &capability_names {
                capabilities.push(
                    OperatorCapability::from_name(capability)
                        .ok_or_else(|| StaffRolesError::UnknownCapability(capability.clone()))?,
                );
            }
            let capabilities = OperatorCapabilities::new(capabilities)
                .map_err(|_| StaffRolesError::EmptyRole(name.clone()))?;
            roles.push((name, capabilities));
        }
        Ok(Self(roles))
    }

    /// The capabilities a role expands to.
    pub fn capabilities(&self, name: &str) -> Option<&OperatorCapabilities> {
        self.0
            .iter()
            .find(|(role, _)| role == name)
            .map(|(_, capabilities)| capabilities)
    }

    /// The first role (by name) these capabilities are exactly, if any.
    pub fn matching(&self, capabilities: &OperatorCapabilities) -> Option<&str> {
        self.0
            .iter()
            .find(|(_, role)| role == capabilities)
            .map(|(name, _)| name.as_str())
    }

    /// The role names, in order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(name, _)| name.as_str())
    }
}

/// A nonempty canonical set, bounded by the closed capability catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorCapabilities(Vec<OperatorCapability>);

impl OperatorCapabilities {
    pub fn new(mut capabilities: Vec<OperatorCapability>) -> Result<Self, OperatorError> {
        if capabilities.is_empty() || capabilities.len() > OperatorCapability::ALL.len() {
            return Err(OperatorError::InvalidCapabilities);
        }
        capabilities.sort_unstable();
        capabilities.dedup();
        Ok(Self(capabilities))
    }

    pub fn as_slice(&self) -> &[OperatorCapability] {
        &self.0
    }

    pub fn contains(&self, capability: OperatorCapability) -> bool {
        self.0.binary_search(&capability).is_ok()
    }
}

/// The resource boundary at which a capability may be exercised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperatorScope {
    Global,
    Account(AccountId),
    Tenant(TenantId),
}

impl OperatorScope {
    pub fn allows(self, requested: Self) -> bool {
        self == Self::Global || self == requested
    }

    pub fn parts(self) -> (i16, Option<[u8; 16]>) {
        match self {
            Self::Global => (0, None),
            Self::Account(id) => (1, Some(*id.as_bytes())),
            Self::Tenant(id) => (2, Some(*id.as_bytes())),
        }
    }
}

/// A grant identity shares its creating operation's stable identity, without a new registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperatorGrantId(pub OperationId);

/// A normalized reason or support reference, containing 1..500 non-control characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorReason(String);

impl OperatorReason {
    pub fn parse(reason: &str) -> Result<Self, OperatorError> {
        let reason = reason.trim();
        if reason.is_empty() || reason.chars().count() > 500 || reason.chars().any(char::is_control)
        {
            return Err(OperatorError::InvalidReason);
        }
        Ok(Self(reason.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperatorFingerprint(pub [u8; 32]);

/// Session facts must be loaded from durable server authority, never browser claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperatorSessionBasis {
    pub account: AccountId,
    pub session: WebSessionId,
    pub credential_generation: u64,
    pub enrolment_generation: u64,
    pub proof: OperationId,
    pub verified_at_ms: u64,
    pub grant: OperatorGrantId,
    pub grant_version: u64,
}

/// Host-only bootstrap has no web session; protected web actions retain the exact proof basis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperatorAuditBasis {
    Host,
    Session(OperatorSessionBasis),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i16)]
pub enum OperatorAuditAction {
    Grant = 1,
    Revoke,
    PrepareEnrolment,
    ConfirmEnrolment,
    VerifyMfa,
    RevokeProof,
    InspectAccount,
    RevealEmail,
    RestrictAccount,
    InspectSession,
    TerminateSession,
    Refund,
    GoodwillCredit,
    TriageSupport,
    ReadSupport,
    ReviewContent,
    InspectAudit,
    /// Admin controls (`planning/admin-controls.md` section 2).
    Unsuspend,
    SignOutEverywhere,
    ResetProfile,
    CloseAccount,
    RestoreAccount,
    ReverseAction,
    ResendLink,
    DeleteChildAccount,
    /// The console's earlier actions, so the hosted audit can record them.
    DisputeEvidence,
    ProviderPaused,
    ProviderResumed,
    ReviewApproved,
    ReviewRejected,
    AssetHeld,
    AssetReleased,
    /// A sign-up flag cleared after review (`planning/admin-controls.md` section 7).
    ClearSignupFlag,
    /// A suspension record erased at the data subject's request.
    EraseSuspensionRecord,
    /// Staff live-table actions (`planning/live-tables.md` D2).
    TableRestarted,
    TableStopped,
    TableClosed,
}

impl OperatorAuditAction {
    pub fn from_code(code: i16) -> Option<Self> {
        match code {
            1 => Some(Self::Grant),
            2 => Some(Self::Revoke),
            3 => Some(Self::PrepareEnrolment),
            4 => Some(Self::ConfirmEnrolment),
            5 => Some(Self::VerifyMfa),
            6 => Some(Self::RevokeProof),
            7 => Some(Self::InspectAccount),
            8 => Some(Self::RevealEmail),
            9 => Some(Self::RestrictAccount),
            10 => Some(Self::InspectSession),
            11 => Some(Self::TerminateSession),
            12 => Some(Self::Refund),
            13 => Some(Self::GoodwillCredit),
            14 => Some(Self::TriageSupport),
            15 => Some(Self::ReadSupport),
            16 => Some(Self::ReviewContent),
            17 => Some(Self::InspectAudit),
            18 => Some(Self::Unsuspend),
            19 => Some(Self::SignOutEverywhere),
            20 => Some(Self::ResetProfile),
            21 => Some(Self::CloseAccount),
            22 => Some(Self::RestoreAccount),
            23 => Some(Self::ReverseAction),
            24 => Some(Self::ResendLink),
            25 => Some(Self::DeleteChildAccount),
            26 => Some(Self::DisputeEvidence),
            27 => Some(Self::ProviderPaused),
            28 => Some(Self::ProviderResumed),
            29 => Some(Self::ReviewApproved),
            30 => Some(Self::ReviewRejected),
            31 => Some(Self::AssetHeld),
            32 => Some(Self::AssetReleased),
            33 => Some(Self::ClearSignupFlag),
            34 => Some(Self::EraseSuspensionRecord),
            35 => Some(Self::TableRestarted),
            36 => Some(Self::TableStopped),
            37 => Some(Self::TableClosed),
            _ => None,
        }
    }
}

/// External owner ids remain opaque bounded references, never private content or URLs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorTargetReference(String);

impl OperatorTargetReference {
    pub fn parse(value: &str) -> Result<Self, OperatorError> {
        if value.is_empty()
            || value.len() > 128
            || !value.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(OperatorError::InvalidTarget);
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperatorAuditTarget {
    Account(AccountId),
    Grant(OperatorGrantId),
    WebSession(WebSessionId),
    RuntimeSession(df_types::SessionId),
    Payment(OperationId),
    SupportTicket(OperatorTargetReference),
    Content(OperatorTargetReference),
    Audit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i16)]
pub enum OperatorAuditOutcome {
    Applied = 1,
    Refused,
    Unavailable,
    Unknown,
}

/// Redacted durable audit metadata; no credentials, secret bytes or private bodies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewOperatorAudit {
    pub basis: OperatorAuditBasis,
    pub action: OperatorAuditAction,
    pub target: OperatorAuditTarget,
    pub reason: OperatorReason,
    pub operation: OperationId,
    pub fingerprint: OperatorFingerprint,
    pub outcome: OperatorAuditOutcome,
    pub correlation: OperationId,
    pub at_ms: u64,
    /// The row this one reverses (`planning/admin-controls.md` section 13); its action is the
    /// inverse's own code.
    pub reverses: Option<OperatorAuditId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct OperatorAuditId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorAuditRecord {
    pub id: OperatorAuditId,
    pub event: NewOperatorAudit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorGrant {
    pub id: OperatorGrantId,
    pub account: AccountId,
    pub capabilities: OperatorCapabilities,
    pub scope: OperatorScope,
    pub version: u64,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub revoked_at_ms: Option<u64>,
    pub enrolment_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrantOperator {
    pub account: AccountId,
    pub capabilities: OperatorCapabilities,
    pub scope: OperatorScope,
    pub expires_at_ms: u64,
    pub reason: OperatorReason,
    pub operation: OperationId,
    pub correlation: OperationId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevokeOperator {
    pub grant: OperatorGrantId,
    pub account: AccountId,
    pub expected_version: u64,
    pub reason: OperatorReason,
    pub operation: OperationId,
    pub correlation: OperationId,
}

/// Host-only commands; adapters must not expose this authority through HTTP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperatorCommand {
    Grant(GrantOperator),
    Revoke(RevokeOperator),
}

impl OperatorCommand {
    pub fn account(&self) -> AccountId {
        match self {
            Self::Grant(value) => value.account,
            Self::Revoke(value) => value.account,
        }
    }

    pub fn operation(&self) -> OperationId {
        match self {
            Self::Grant(value) => value.operation,
            Self::Revoke(value) => value.operation,
        }
    }

    /// Canonical server-computed binding excludes retry time and diagnostic correlation.
    pub fn fingerprint(&self) -> OperatorFingerprint {
        let mut hash = Sha256::new();
        hash.update(b"dungeonflux.operator-command/1");
        hash.update(self.account().as_bytes());
        match self {
            Self::Grant(value) => {
                hash.update([1]);
                let (kind, id) = value.scope.parts();
                hash.update(kind.to_be_bytes());
                if let Some(id) = id {
                    hash.update(id);
                }
                hash.update(value.expires_at_ms.to_be_bytes());
                for capability in value.capabilities.as_slice() {
                    hash.update((*capability as i16).to_be_bytes());
                }
                hash.update([0]);
                hash.update(value.reason.as_str().as_bytes());
            }
            Self::Revoke(value) => {
                hash.update([2]);
                hash.update(value.grant.0.as_bytes());
                hash.update(value.expected_version.to_be_bytes());
                hash.update(value.reason.as_str().as_bytes());
            }
        }
        OperatorFingerprint(hash.finalize().into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperatorReceipt {
    pub operation: OperationId,
    pub grant: OperatorGrantId,
    pub version: u64,
    pub audit: OperatorAuditId,
}

/// Definite refusals are separate from storage loss and uncertain commit acknowledgement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperatorError {
    InvalidReason,
    InvalidCapabilities,
    InvalidExpiry,
    InvalidTarget,
    InvalidPage,
    AccountNotVerified,
    ConfirmedMfaRequired,
    NotFound,
    StaleVersion,
    PayloadConflict,
    Unavailable,
    Unknown,
    InvalidRecord,
    /// Staff two-step: the account already has an active authenticator (use `staff reset`).
    AlreadyEnrolled,
    /// Staff two-step: the code is wrong, used, or outside the one-step window.
    CodeRefused,
    /// Staff two-step: the account has no single current grant to prove a session for.
    NoSingleGrant,
    /// Staff two-step: the sign-in is older than the recent-authentication window.
    SignInTooOld,
    /// Staff two-step: too many refused codes; locked until `staff reset`.
    Locked,
    /// Staff two-step: five refused codes in 15 minutes; try again later.
    Throttled,
    /// Staff action: the target is the operator's own account.
    SelfTarget,
    /// Staff action: the target holds a staff grant (staff change only by the server command).
    StaffTarget,
    /// Staff action: more destructive actions in the last hour than the cap allows.
    HourlyLimit,
}

/// A validated keyset page size; zero and unbounded requests are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperatorPageSize(u16);

impl OperatorPageSize {
    pub fn new(limit: u16) -> Result<Self, OperatorError> {
        if limit == 0 || limit > MAXIMUM_OPERATOR_PAGE {
            return Err(OperatorError::InvalidPage);
        }
        Ok(Self(limit))
    }
    pub fn get(self) -> u16 {
        self.0
    }
}

/// Sealed material has deliberately no Debug implementation; AF02 owns sealing and activation.
#[derive(Clone)]
pub struct SealedOperatorSecret {
    pub key_id: String,
    pub ciphertext: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperatorMfaState {
    Pending,
    Active,
    Revoked,
}

#[derive(Clone)]
pub struct OperatorMfaRecord {
    pub account: AccountId,
    pub generation: u64,
    pub credential_generation: u64,
    pub state: OperatorMfaState,
    pub sealed: SealedOperatorSecret,
    pub created_at_ms: u64,
    pub confirmed_at_ms: Option<u64>,
    pub last_used_step: Option<u64>,
}

#[derive(Clone)]
pub struct OperatorEnrolmentTicket {
    pub digest: crate::TokenDigest,
    pub account: AccountId,
    pub enrolment_generation: u64,
    pub credential_generation: u64,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub consumed_at_ms: Option<u64>,
}

/// A sensitive-action proof is bound to one exact command and consumed atomically by its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorActionProof {
    pub id: OperationId,
    pub basis: OperatorSessionBasis,
    pub operation: OperationId,
    pub action: OperatorAuditAction,
    pub target: OperatorAuditTarget,
    pub fingerprint: OperatorFingerprint,
    pub expires_at_ms: u64,
    pub consumed_at_ms: Option<u64>,
}

/// One account's staff two-step row read with the account's current credential generation.
#[derive(Clone)]
pub struct StaffMfa {
    pub record: OperatorMfaRecord,
    pub account_credential_generation: u64,
}

/// Replace the account's two-step row with a pending one and issue its enrolment ticket
/// (`planning/staff-access.md` section 4). Applied only while the row is still at
/// `expected_generation` (`None`: no row yet).
#[derive(Clone)]
pub struct BeginEnrolment {
    pub account: AccountId,
    pub expected_generation: Option<u64>,
    pub generation: u64,
    pub credential_generation: u64,
    pub sealed: SealedOperatorSecret,
    pub ticket: crate::TokenDigest,
    pub ticket_expires_at_ms: u64,
    pub audit: NewOperatorAudit,
}

/// Activate a pending row with its ticket and the step of the first accepted code.
#[derive(Clone)]
pub struct ConfirmEnrolment {
    pub ticket: crate::TokenDigest,
    pub account: AccountId,
    pub generation: u64,
    pub credential_generation: u64,
    pub step: u64,
    pub audit: NewOperatorAudit,
}

/// Record a second step for one sign-in session, under the account's single current grant.
#[derive(Clone)]
pub struct NewSessionProof {
    pub proof: OperationId,
    pub account: AccountId,
    pub session: WebSessionId,
    pub generation: u64,
    pub credential_generation: u64,
    pub step: u64,
    /// The secret sealed again under the current key, when it was under an older one.
    pub resealed: Option<SealedOperatorSecret>,
    pub expires_at_ms: u64,
    pub audit: NewOperatorAudit,
}

/// One row of the Staff page. The store returns the full email; the service masks it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaffMember {
    pub account: AccountId,
    pub email: String,
    /// The latest grant issued in the window, current or not.
    pub grant: OperatorGrant,
    pub mfa: Option<OperatorMfaState>,
}

/// An enrolment ticket read with its account's two-step row.
pub type TicketWithRow = (OperatorEnrolmentTicket, StaffMfa);
/// A session's live grant and the second step it rests on.
pub type SessionGrant = (OperatorGrant, OperatorSessionBasis);

/// How long a staff session's second step lasts, and how long it may sit idle (research 7.2).
pub const STAFF_PROOF_ABSOLUTE_MS: u64 = 8 * 60 * 60 * 1_000;
pub const STAFF_PROOF_IDLE_MS: u64 = 15 * 60 * 1_000;
/// How long an enrolment link works.
pub const STAFF_ENROLMENT_TICKET_MS: u64 = 15 * 60 * 1_000;
/// A sign-in counts as recent for revealing the enrolment secret for this long.
pub const STAFF_RECENT_SIGN_IN_MS: u64 = 10 * 60 * 1_000;
/// Refused codes in 24 hours that lock the account's staff steps until `staff reset`.
pub const STAFF_LOCK_REFUSALS: u32 = 20;

/// How long a staff action's accepted code stays usable for its effect
/// (`planning/admin-controls.md` section 3).
pub const STAFF_ACTION_PROOF_MS: u64 = 5 * 60 * 1_000;
/// Destructive actions (suspend, sign out everywhere, delete, child delete) one operator may start
/// in an hour.
pub const STAFF_DESTRUCTIVE_PER_HOUR: u32 = 10;
/// The audit row's reason for an action whose reason is in the reason store.
pub const REASON_IN_STORE: &str = "recorded in the reason store";
/// What a staff reason about an account says once the account's data is purged
/// (`planning/admin-controls.md` section 3, decision 5).
pub const REDACTED_REASON: &str = "[redacted after deletion]";

/// A staff action's accepted code: under the authenticator row's lock the code's step must be
/// later than the last one used (`CodeRefused` otherwise); it becomes the last used step and the
/// proof is stored, unconsumed, until `expires_at_ms`, with the reason in the reason store under
/// the operation id (so the effect's rows can refer to it before the audit row exists).
#[derive(Debug, Clone)]
pub struct NewActionProof {
    pub proof: OperationId,
    pub basis: OperatorSessionBasis,
    pub operation: OperationId,
    pub action: OperatorAuditAction,
    pub target: OperatorAuditTarget,
    pub fingerprint: OperatorFingerprint,
    pub step: u64,
    pub expires_at_ms: u64,
    pub target_account: AccountId,
    pub reason: OperatorReason,
}

/// The end of a staff action, in one transaction: its proof (if any) consumed, its audit row
/// appended under the operator's account and its reason kept in the reason store under the
/// operation id. A repeat returns the first row.
#[derive(Debug, Clone)]
pub struct FinishAction {
    pub operator: AccountId,
    pub target_account: AccountId,
    pub reason: OperatorReason,
    pub audit: NewOperatorAudit,
}

/// A reason from the reason store; after the target's deletion its text is a fixed placeholder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredReason {
    pub text: String,
    pub is_redacted: bool,
}
