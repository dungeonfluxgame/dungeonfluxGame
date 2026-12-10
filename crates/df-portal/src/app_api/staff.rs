//! Staff two-step and the Staff page (`planning/staff-access.md` sections 6 and 7): set-up of a
//! staff member's authenticator from their emailed link, the second step of each sign-in session,
//! and the read-only staff list. Grants are never changed here (the server command does that).
//! The helpers at the end are shared by the hosted and fake operator directories, so both answer
//! from `df_customer::OperatorService` the same way.

use axum::extract::State;

use df_account_app::wire::{
    Accepted, ErrorCode, OperatorCapability as ConsoleCapability, Refusal, StaffCodeRequest,
    StaffConfirmRequest, StaffEnrolmentRequest, StaffEnrolmentView, StaffMemberView, StaffTwoStep,
    StaffView,
};
use df_account_app::wire::{AuditAction, AuditRow};
use df_customer::operator_contract::{
    OperatorAuditAction, OperatorAuditOutcome, OperatorAuditTarget, OperatorCapabilities,
    OperatorCapability, OperatorError, OperatorMfaState, OperatorReason, StaffMember, StaffRoles,
};
use df_customer::staff::StaffCaller;
use df_customer::staff_actions::{
    ActionStart, ActionTicket, ConsoleAuditOutcome, StaffActionRequest,
};
use df_customer::{AccountStore, Authenticated, EmailSender};
use df_types::OperationId;

use super::{
    guard::{ApiBody, ApiFailure, ApiResult, SessionPost, SignedIn, reply},
    ports::{
        ActionAdmission, AuditAppendOutcome, AuditEntry, OperatorDirectory, OperatorGrant,
        PortError, Ports,
    },
    state::AppApiState,
};

/// The caller as the staff service sees it.
pub fn staff_caller(caller: &Authenticated) -> StaffCaller {
    StaffCaller {
        account: caller.account.id,
        session: caller.session,
        signed_in_at_ms: caller.signed_in_at_ms,
        credential_generation: caller.account.credential_generation,
    }
}

/// The label an authenticator app shows: the masked email, never the full address.
fn label(caller: &Authenticated) -> String {
    caller
        .account
        .email
        .as_ref()
        .map_or_else(|| "staff".to_owned(), |email| email.masked())
}

pub(super) async fn reveal<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<StaffEnrolmentRequest>,
) -> ApiResult<StaffEnrolmentView> {
    parse_token(&body.token)?;
    reply(
        state
            .ports
            .operators()
            .reveal_enrolment(staff_caller(&caller), &body.token, &label(&caller))
            .await?,
    )
}

pub(super) async fn confirm<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<StaffConfirmRequest>,
) -> ApiResult<Accepted> {
    parse_token(&body.token)?;
    state
        .ports
        .operators()
        .confirm_enrolment(staff_caller(&caller), &body.token, &body.code)
        .await?;
    reply(Accepted { accepted: true })
}

pub(super) async fn second_step<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<StaffCodeRequest>,
) -> ApiResult<Accepted> {
    state
        .ports
        .operators()
        .prove_session(staff_caller(&caller), &body.code)
        .await?;
    reply(Accepted { accepted: true })
}

pub(super) async fn list<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
) -> ApiResult<StaffView> {
    let operators = state.ports.operators();
    // Any staff member with a live second step may read the list.
    operators
        .grant(staff_caller(&caller))
        .await?
        .filter(|grant| grant.has_second_factor)
        .ok_or_else(|| ApiFailure::of(ErrorCode::Forbidden))?;
    reply(operators.staff().await?)
}

// ---- shared by the operator directories ----------------------------------------------------

/// The console capabilities a store grant gives.
pub fn console_capabilities(capabilities: &OperatorCapabilities) -> Vec<ConsoleCapability> {
    capabilities
        .as_slice()
        .iter()
        .filter_map(|capability| match capability {
            OperatorCapability::SupportInspect => Some(ConsoleCapability::SupportInspect),
            OperatorCapability::Refund => Some(ConsoleCapability::Refund),
            OperatorCapability::GoodwillCredit => Some(ConsoleCapability::GoodwillCredit),
            OperatorCapability::ContentReview => Some(ConsoleCapability::ContentReview),
            OperatorCapability::AuditInspect => Some(ConsoleCapability::AuditInspect),
            OperatorCapability::EmailReveal => Some(ConsoleCapability::EmailReveal),
            OperatorCapability::AccountRestriction => Some(ConsoleCapability::AccountRestriction),
            OperatorCapability::SessionTerminate => Some(ConsoleCapability::SessionTerminate),
            OperatorCapability::ProfileReset => Some(ConsoleCapability::ProfileReset),
            OperatorCapability::AccountDeletion => Some(ConsoleCapability::AccountDeletion),
            OperatorCapability::AccountRestore => Some(ConsoleCapability::AccountRestore),
            OperatorCapability::ActionReverse => Some(ConsoleCapability::ActionReverse),
            OperatorCapability::LinkResend => Some(ConsoleCapability::LinkResend),
            OperatorCapability::ChildDeletion => Some(ConsoleCapability::ChildDeletion),
            OperatorCapability::TableInspect => Some(ConsoleCapability::TableInspect),
            OperatorCapability::TableControl => Some(ConsoleCapability::TableControl),
            OperatorCapability::SessionInspect
            | OperatorCapability::SupportTriage
            | OperatorCapability::SupportContent => None,
        })
        .collect()
}

/// A staff service refusal as the portal answers it.
pub fn staff_port_error(error: OperatorError) -> PortError {
    match error {
        OperatorError::CodeRefused => PortError::Refused(Refusal::StaffCodeRefused),
        OperatorError::SignInTooOld => PortError::Refused(Refusal::StaffSignInAgain),
        OperatorError::Throttled => PortError::Refused(Refusal::StaffThrottled),
        OperatorError::Locked => PortError::Refused(Refusal::StaffLocked),
        OperatorError::NotFound | OperatorError::StaleVersion => {
            PortError::Refused(Refusal::StaffLinkInvalid)
        }
        OperatorError::AccountNotVerified
        | OperatorError::ConfirmedMfaRequired
        | OperatorError::NoSingleGrant => PortError::Forbidden,
        OperatorError::Unknown => PortError::UnknownOutcome,
        OperatorError::SelfTarget => PortError::Refused(Refusal::StaffActionOnSelf),
        OperatorError::StaffTarget => PortError::Refused(Refusal::StaffActionOnStaff),
        OperatorError::HourlyLimit => PortError::Refused(Refusal::StaffHourlyLimit),
        OperatorError::PayloadConflict => PortError::OPERATION_REUSED,
        OperatorError::InvalidReason
        | OperatorError::InvalidCapabilities
        | OperatorError::InvalidExpiry
        | OperatorError::InvalidTarget
        | OperatorError::InvalidPage
        | OperatorError::AlreadyEnrolled
        | OperatorError::Unavailable
        | OperatorError::InvalidRecord => PortError::Unavailable,
    }
}

/// What this session may do: the live second step's grant, or (before the second step) the
/// account's single current grant with `has_second_factor: false`, so the page asks for the code.
/// The account's grant is read first, so a customer's page load never reaches the second-step
/// transaction.
pub async fn session_operator_grant<
    A: AccountStore,
    S: df_customer::operator_ports::OperatorStore,
>(
    service: &df_customer::OperatorService<A, S>,
    caller: StaffCaller,
) -> Result<Option<OperatorGrant>, PortError> {
    let Some(account_grant) = service
        .account_grant(caller.account)
        .await
        .map_err(staff_port_error)?
    else {
        return Ok(None);
    };
    if let Some((grant, _)) = service
        .session_grant(caller)
        .await
        .map_err(staff_port_error)?
    {
        return Ok(Some(OperatorGrant {
            capabilities: console_capabilities(&grant.capabilities),
            has_second_factor: true,
        }));
    }
    Ok(Some(OperatorGrant {
        capabilities: console_capabilities(&account_grant.capabilities),
        has_second_factor: false,
    }))
}

/// The Staff page from the service's (masked) rows, its roles named by the roles file; refused
/// while the roles file is unavailable (staff features are off).
pub fn staff_view(
    members: Vec<StaffMember>,
    roles: Option<&StaffRoles>,
) -> Result<StaffView, PortError> {
    let roles = roles.ok_or(PortError::Refused(Refusal::StaffRolesUnavailable))?;
    Ok(StaffView {
        members: members
            .into_iter()
            .map(|member| StaffMemberView {
                email: member.email,
                role: roles
                    .matching(&member.grant.capabilities)
                    .map(str::to_owned),
                capabilities: console_capabilities(&member.grant.capabilities),
                expires_at_ms: member.grant.expires_at_ms,
                is_revoked: member.grant.revoked_at_ms.is_some(),
                two_step: match member.mfa {
                    None => StaffTwoStep::NotSetUp,
                    Some(OperatorMfaState::Pending) => StaffTwoStep::Pending,
                    Some(OperatorMfaState::Active) => StaffTwoStep::Active,
                    Some(OperatorMfaState::Revoked) => StaffTwoStep::Revoked,
                },
            })
            .collect(),
    })
}

/// The set-up page's secret, from the service's, with the address as a QR grid.
pub fn enrolment_view(
    secret: df_customer::staff::StaffEnrolmentSecret,
) -> Result<StaffEnrolmentView, PortError> {
    let qr = df_qr::qr_modules(&secret.otpauth_uri).map_err(|_| PortError::Unavailable)?;
    if !qr.is_valid() {
        return Err(PortError::Unavailable);
    }
    Ok(StaffEnrolmentView {
        secret: secret.base32,
        otpauth_uri: secret.otpauth_uri,
        qr,
    })
}

/// A token as typed in the link: unknown text is the same answer as an unknown token.
pub fn parse_token(token: &str) -> Result<df_customer::SecretToken, PortError> {
    df_customer::SecretToken::parse(token).ok_or(PortError::Refused(Refusal::StaffLinkInvalid))
}

/// The store code a console audit action is recorded under (`planning/admin-controls.md`
/// section 2).
pub const fn audit_action_code(action: AuditAction) -> OperatorAuditAction {
    match action {
        AuditAction::Refund => OperatorAuditAction::Refund,
        AuditAction::GoodwillCredit => OperatorAuditAction::GoodwillCredit,
        AuditAction::DisputeEvidence => OperatorAuditAction::DisputeEvidence,
        AuditAction::ProviderPaused => OperatorAuditAction::ProviderPaused,
        AuditAction::ProviderResumed => OperatorAuditAction::ProviderResumed,
        AuditAction::ReviewApproved => OperatorAuditAction::ReviewApproved,
        AuditAction::ReviewRejected => OperatorAuditAction::ReviewRejected,
        AuditAction::EmailViewed => OperatorAuditAction::RevealEmail,
        AuditAction::SignInSessionRevoked => OperatorAuditAction::TerminateSession,
        AuditAction::AssetHeld => OperatorAuditAction::AssetHeld,
        AuditAction::AssetReleased => OperatorAuditAction::AssetReleased,
        AuditAction::Suspended => OperatorAuditAction::RestrictAccount,
        AuditAction::Unsuspended => OperatorAuditAction::Unsuspend,
        AuditAction::SignedOutEverywhere => OperatorAuditAction::SignOutEverywhere,
        AuditAction::LinkResent => OperatorAuditAction::ResendLink,
        AuditAction::ProfileReset => OperatorAuditAction::ResetProfile,
        AuditAction::AccountClosed => OperatorAuditAction::CloseAccount,
        AuditAction::AccountRestored => OperatorAuditAction::RestoreAccount,
        AuditAction::ChildAccountDeleted => OperatorAuditAction::DeleteChildAccount,
        AuditAction::SignupFlagCleared => OperatorAuditAction::ClearSignupFlag,
        AuditAction::SuspensionRecordViewed => OperatorAuditAction::InspectAccount,
        AuditAction::SuspensionRecordErased => OperatorAuditAction::EraseSuspensionRecord,
        AuditAction::StaffGranted => OperatorAuditAction::Grant,
        AuditAction::StaffRevoked => OperatorAuditAction::Revoke,
        AuditAction::StaffEnrolment => OperatorAuditAction::ConfirmEnrolment,
        AuditAction::StaffSecondStep => OperatorAuditAction::VerifyMfa,
        AuditAction::TableRestarted => OperatorAuditAction::TableRestarted,
        AuditAction::TableStopped => OperatorAuditAction::TableStopped,
        AuditAction::TableClosed => OperatorAuditAction::TableClosed,
        AuditAction::Other => OperatorAuditAction::InspectAudit,
    }
}

/// How the console log names a stored audit action.
pub const fn console_audit_action(action: OperatorAuditAction) -> AuditAction {
    match action {
        OperatorAuditAction::Grant => AuditAction::StaffGranted,
        OperatorAuditAction::Revoke | OperatorAuditAction::RevokeProof => AuditAction::StaffRevoked,
        OperatorAuditAction::PrepareEnrolment | OperatorAuditAction::ConfirmEnrolment => {
            AuditAction::StaffEnrolment
        }
        OperatorAuditAction::VerifyMfa => AuditAction::StaffSecondStep,
        OperatorAuditAction::RevealEmail => AuditAction::EmailViewed,
        OperatorAuditAction::RestrictAccount => AuditAction::Suspended,
        OperatorAuditAction::TerminateSession => AuditAction::SignInSessionRevoked,
        OperatorAuditAction::Refund => AuditAction::Refund,
        OperatorAuditAction::GoodwillCredit => AuditAction::GoodwillCredit,
        OperatorAuditAction::Unsuspend => AuditAction::Unsuspended,
        OperatorAuditAction::SignOutEverywhere => AuditAction::SignedOutEverywhere,
        OperatorAuditAction::ResendLink => AuditAction::LinkResent,
        OperatorAuditAction::ResetProfile => AuditAction::ProfileReset,
        OperatorAuditAction::CloseAccount => AuditAction::AccountClosed,
        OperatorAuditAction::RestoreAccount => AuditAction::AccountRestored,
        OperatorAuditAction::DeleteChildAccount => AuditAction::ChildAccountDeleted,
        OperatorAuditAction::ClearSignupFlag => AuditAction::SignupFlagCleared,
        OperatorAuditAction::InspectAccount => AuditAction::SuspensionRecordViewed,
        OperatorAuditAction::EraseSuspensionRecord => AuditAction::SuspensionRecordErased,
        OperatorAuditAction::DisputeEvidence => AuditAction::DisputeEvidence,
        OperatorAuditAction::ProviderPaused => AuditAction::ProviderPaused,
        OperatorAuditAction::ProviderResumed => AuditAction::ProviderResumed,
        OperatorAuditAction::ReviewApproved => AuditAction::ReviewApproved,
        OperatorAuditAction::ReviewRejected => AuditAction::ReviewRejected,
        OperatorAuditAction::AssetHeld => AuditAction::AssetHeld,
        OperatorAuditAction::AssetReleased => AuditAction::AssetReleased,
        OperatorAuditAction::TableRestarted => AuditAction::TableRestarted,
        OperatorAuditAction::TableStopped => AuditAction::TableStopped,
        OperatorAuditAction::TableClosed => AuditAction::TableClosed,
        OperatorAuditAction::InspectSession
        | OperatorAuditAction::TriageSupport
        | OperatorAuditAction::ReadSupport
        | OperatorAuditAction::ReviewContent
        | OperatorAuditAction::InspectAudit
        | OperatorAuditAction::ReverseAction => AuditAction::Other,
    }
}

/// How the console shows a target: an account by its hex id (the account page filters on it).
pub fn target_text(target: &OperatorAuditTarget) -> String {
    match target {
        OperatorAuditTarget::Account(id) => super::ids::account_text(*id),
        OperatorAuditTarget::Grant(id) => format!("grant {}", super::ids::hex(id.0.as_bytes())),
        OperatorAuditTarget::WebSession(id) => {
            format!("session {}", super::ids::hex(id.as_bytes()))
        }
        OperatorAuditTarget::RuntimeSession(id) => {
            format!("table {}", super::ids::hex(id.as_bytes()))
        }
        OperatorAuditTarget::Payment(id) => format!("payment {}", super::ids::hex(id.as_bytes())),
        OperatorAuditTarget::SupportTicket(reference) | OperatorAuditTarget::Content(reference) => {
            reference.as_str().to_owned()
        }
        OperatorAuditTarget::Audit => "audit log".to_owned(),
    }
}

/// `append_audit` over the staff service (hosted, and the fake with staff on).
pub async fn append_console_audit<
    A: AccountStore,
    S: df_customer::operator_ports::OperatorStore,
>(
    service: &df_customer::OperatorService<A, S>,
    entry: AuditEntry,
) -> Result<String, PortError> {
    match append_console_audit_outcome(service, entry).await? {
        AuditAppendOutcome::Recorded(id) | AuditAppendOutcome::Replayed(id) => Ok(id),
    }
}

/// `append_audit_outcome` over the staff service, distinguishing newly recorded rows from replays.
pub async fn append_console_audit_outcome<
    A: AccountStore,
    S: df_customer::operator_ports::OperatorStore,
>(
    service: &df_customer::OperatorService<A, S>,
    entry: AuditEntry,
) -> Result<AuditAppendOutcome, PortError> {
    let reason = OperatorReason::parse(&entry.reason).map_err(staff_port_error)?;
    match service
        .record_console_event_outcome(
            entry.caller,
            audit_action_code(entry.action),
            entry.target,
            reason,
            entry.operation,
        )
        .await
        .map_err(staff_port_error)?
    {
        ConsoleAuditOutcome::Recorded(record) => {
            Ok(AuditAppendOutcome::Recorded(record.id.0.to_string()))
        }
        ConsoleAuditOutcome::Replayed(record) => {
            Ok(AuditAppendOutcome::Replayed(record.id.0.to_string()))
        }
    }
}

/// The kinds a reverse undoes (`planning/admin-controls.md` section 13): suspend, unsuspend and a
/// staff deletion of an account.
pub fn is_reversible_kind(action: OperatorAuditAction) -> bool {
    matches!(
        action,
        OperatorAuditAction::RestrictAccount
            | OperatorAuditAction::Unsuspend
            | OperatorAuditAction::CloseAccount
    )
}

/// The console log over the staff service: the newest 100 rows. A row is reversible when it
/// applied, is a reversible kind on an account and no listed row reverses it (a reverse is always
/// newer than its row, so the page that lists a row lists its reverse); the capability part is
/// the caller's.
pub async fn console_audit_rows<A: AccountStore, S: df_customer::operator_ports::OperatorStore>(
    service: &df_customer::OperatorService<A, S>,
) -> Result<Vec<AuditRow>, PortError> {
    let log = service.audit_log(100).await.map_err(staff_port_error)?;
    let reversed: Vec<_> = log
        .iter()
        .filter(|row| {
            matches!(
                row.record.event.outcome,
                OperatorAuditOutcome::Applied | OperatorAuditOutcome::Unknown
            )
        })
        .filter_map(|row| row.record.event.reverses)
        .collect();
    Ok(log
        .into_iter()
        .map(|row| AuditRow {
            audit_id: row.record.id.0.to_string(),
            at_ms: row.record.event.at_ms,
            operator: row
                .operator_email
                .unwrap_or_else(|| "closed account".to_owned()),
            action: console_audit_action(row.record.event.action),
            target: target_text(&row.record.event.target),
            reversible: row.record.event.outcome == OperatorAuditOutcome::Applied
                && matches!(row.record.event.target, OperatorAuditTarget::Account(_))
                && is_reversible_kind(row.record.event.action)
                && !reversed.contains(&row.record.id),
            reverses: row.record.event.reverses.map(|id| id.0.to_string()),
            reason: row.reason,
        })
        .collect())
}

/// One audit row by id over the staff service, and the operation that reversed it.
pub async fn audit_entry_of<A: AccountStore, S: df_customer::operator_ports::OperatorStore>(
    service: &df_customer::OperatorService<A, S>,
    id: df_customer::operator_contract::OperatorAuditId,
) -> Result<
    Option<(
        df_customer::operator_contract::OperatorAuditRecord,
        Option<OperationId>,
    )>,
    PortError,
> {
    service.audit_entry(id).await.map_err(staff_port_error)
}

/// `begin_action` over the staff service.
pub async fn begin_staff_action<A: AccountStore, S: df_customer::operator_ports::OperatorStore>(
    service: &df_customer::OperatorService<A, S>,
    caller: StaffCaller,
    request: StaffActionRequest,
    code: Option<&str>,
) -> Result<ActionAdmission, PortError> {
    match service
        .begin_action(caller, request, code)
        .await
        .map_err(staff_port_error)?
    {
        ActionStart::Ready(ticket) => Ok(ActionAdmission::Ready(Box::new(ticket))),
        // A recorded unknown outcome is final: the operator checks the account and starts again.
        ActionStart::Replayed(record) if record.event.outcome == OperatorAuditOutcome::Unknown => {
            Err(PortError::UnknownOutcome)
        }
        // Refused before, recorded as refused: nothing changed, and nothing runs again.
        ActionStart::Replayed(record) if record.event.outcome == OperatorAuditOutcome::Refused => {
            Err(PortError::Refused(Refusal::StaffActionRefusedBefore))
        }
        ActionStart::Replayed(record) => Ok(ActionAdmission::Replayed {
            audit_id: record.id.0.to_string(),
        }),
    }
}

/// `finish_action` over the staff service.
pub async fn finish_staff_action<A: AccountStore, S: df_customer::operator_ports::OperatorStore>(
    service: &df_customer::OperatorService<A, S>,
    ticket: ActionTicket,
    outcome: OperatorAuditOutcome,
) -> Result<String, PortError> {
    service
        .finish_action(ticket, outcome)
        .await
        .map(|record| record.id.0.to_string())
        .map_err(staff_port_error)
}

/// The reason kept for an operation, over the staff service.
pub async fn kept_reason<A: AccountStore, S: df_customer::operator_ports::OperatorStore>(
    service: &df_customer::OperatorService<A, S>,
    operation: OperationId,
) -> Result<Option<String>, PortError> {
    service
        .kept_reason(operation)
        .await
        .map_err(staff_port_error)
}
