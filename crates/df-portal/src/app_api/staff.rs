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
use df_customer::operator_contract::{
    OperatorCapabilities, OperatorCapability, OperatorError, OperatorMfaState, StaffMember,
    StaffRoles,
};
use df_customer::staff::StaffCaller;
use df_customer::{AccountStore, Authenticated, EmailSender};

use super::{
    guard::{ApiBody, ApiFailure, ApiResult, SessionPost, SignedIn, reply},
    ports::{OperatorDirectory, OperatorGrant, PortError, Ports},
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
            OperatorCapability::AccountRestriction
            | OperatorCapability::SessionInspect
            | OperatorCapability::SessionTerminate
            | OperatorCapability::SupportTriage
            | OperatorCapability::SupportContent
            | OperatorCapability::ProfileReset
            | OperatorCapability::AccountDeletion
            | OperatorCapability::AccountRestore
            | OperatorCapability::ActionReverse
            | OperatorCapability::LinkResend
            | OperatorCapability::ChildDeletion => None,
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
        OperatorError::InvalidReason
        | OperatorError::InvalidCapabilities
        | OperatorError::InvalidExpiry
        | OperatorError::InvalidTarget
        | OperatorError::InvalidPage
        | OperatorError::PayloadConflict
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
