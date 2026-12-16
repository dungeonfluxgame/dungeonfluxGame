//! Shared operator authentication, validation, audit recording, and two-step staff action harness.

use df_account_app::wire::{
    ActionOutcome, AdminActionView, ApiError, AuditAction, ErrorCode, MAXIMUM_REASON_CHARS,
    OperatorCapability, Refusal,
};
use df_customer::operator_contract::{
    OperatorAuditAction, OperatorAuditId, OperatorAuditOutcome, OperatorAuditTarget,
    OperatorCapability as Power, OperatorReason,
};
use df_customer::staff::StaffCaller;
use df_customer::staff_actions::StaffActionRequest;
use df_customer::{AccountStatus, AccountStore, Authenticated, EmailSender, ServiceError};
use df_types::{AccountId, OperationId};

use crate::app_api::{
    guard::{ApiFailure, ApiResult, reply},
    ids,
    ports::{ActionAdmission, AuditEntry, OperatorAct, OperatorDirectory, PortError, Ports},
    staff,
    state::AppApiState,
};

/// An operator who passed every check for one route.
pub(super) struct Operator {
    pub(super) account: AccountId,
    /// The session the staff checks bind to.
    pub(super) caller: StaffCaller,
    pub(super) label: String,
    /// Everything the operator's grant allows (some routes vary on a second capability).
    pub(super) capabilities: Vec<OperatorCapability>,
}

pub(super) fn refused(refusal: Refusal) -> ApiFailure {
    ApiFailure::new(ApiError::refused(refusal))
}

pub(super) fn audit_failure(error: PortError) -> ApiFailure {
    match error {
        PortError::Because(ErrorCode::StaleForm, _)
        | PortError::Forbidden
        | PortError::Refused(_) => error.into(),
        _ => ApiFailure::of(ErrorCode::UnknownOutcome),
    }
}

/// Forbidden unless the caller holds a grant, passed the second factor and has `capability`.
pub(super) async fn operator<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    caller: &Authenticated,
    capability: OperatorCapability,
) -> Result<Operator, ApiFailure> {
    let grant = state
        .ports
        .operators()
        .grant(staff::staff_caller(caller))
        .await?
        .filter(|grant| grant.has_second_factor && grant.capabilities.contains(&capability))
        .ok_or_else(|| ApiFailure::of(ErrorCode::Forbidden))?;
    Ok(Operator {
        account: caller.account.id,
        caller: staff::staff_caller(caller),
        label: caller
            .account
            .email
            .as_ref()
            .map_or_else(String::new, |email| email.masked()),
        capabilities: grant.capabilities,
    })
}

/// The reason an operator gives: 1 to 500 characters once trimmed.
pub(super) fn reason_of(text: &str) -> Result<String, ApiFailure> {
    let reason = text.trim();
    if reason.is_empty() {
        return Err(refused(Refusal::ReasonRequired));
    }
    if reason.chars().count() > MAXIMUM_REASON_CHARS {
        return Err(refused(Refusal::ReasonTooLong));
    }
    Ok(reason.to_owned())
}

pub(super) fn act_of(operator: &Operator, reason: &str, operation: OperationId) -> OperatorAct {
    OperatorAct {
        operator: operator.account,
        reason: reason.to_owned(),
        operation,
    }
}

/// Records the audit entry of a mutation that already happened. A failure here is reported as
/// an unknown outcome: the action stands, and the operator must look before repeating it.
pub(super) async fn audited<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    operator: &Operator,
    action: AuditAction,
    target: OperatorAuditTarget,
    reason: String,
    operation: OperationId,
    outcome: ActionOutcome,
) -> ApiResult<AdminActionView> {
    let audit_id = state
        .ports
        .operators()
        .append_audit(AuditEntry {
            caller: operator.caller,
            operator_label: operator.label.clone(),
            action,
            target,
            reason,
            operation,
        })
        .await
        .map_err(audit_failure)?;
    reply(AdminActionView { audit_id, outcome })
}

/// What a staff action's effect did (`planning/admin-controls.md` section 3, step 4).
pub(super) enum Effect {
    Applied(ActionOutcome),
    /// Nothing changed; recorded as refused.
    Refused(ApiFailure),
}

/// What an effect acts on: the target, the operation id, who acts, and whether an earlier
/// attempt of this operation was admitted and did not finish (its effect may have applied).
#[derive(Clone, Copy)]
pub(super) struct ActionScope {
    pub(super) target: AccountId,
    pub(super) operation: OperationId,
    pub(super) by: AccountId,
    pub(super) is_retry: bool,
}

/// One staff action as the request gave it.
pub(super) struct ActionSpec<'a> {
    /// What the console checks the grant for, and the store's name for it.
    pub(super) capability: (OperatorCapability, Power),
    pub(super) action: OperatorAuditAction,
    pub(super) account_id: &'a str,
    pub(super) operation: &'a str,
    pub(super) reason: &'a str,
    /// `None` for re-send links (no code step).
    pub(super) code: Option<&'a str>,
    /// The request's other fields, fixed-encoded for the replay fingerprint.
    pub(super) inputs: Vec<u8>,
    /// A reverse: the row it reverses (`planning/admin-controls.md` section 13).
    pub(super) reverses: Option<OperatorAuditId>,
}

/// Runs one staff action: admission (replay, refusals, the fresh code), the effect through its
/// owner, then the proof consumed and the audit row and reason written together. An effect whose
/// outcome is unknown is recorded as unknown, which is final.
pub(super) async fn staff_action<S: AccountStore, M: EmailSender, P: Ports, F, Fut>(
    state: &AppApiState<S, M, P>,
    caller: &Authenticated,
    spec: ActionSpec<'_>,
    effect: F,
) -> ApiResult<AdminActionView>
where
    F: FnOnce(ActionScope) -> Fut,
    Fut: std::future::Future<Output = Result<Effect, ServiceError>>,
{
    let (capability, power) = spec.capability;
    let operator = operator(state, caller, capability).await?;
    let reason = reason_of(spec.reason)?;
    let target = ids::account(spec.account_id)?;
    let operation = ids::operation(spec.operation)?;
    let request = StaffActionRequest {
        action: spec.action,
        capability: power,
        target,
        operation,
        reason: OperatorReason::parse(&reason).map_err(|_| refused(Refusal::ReasonRequired))?,
        inputs: spec.inputs,
        reverses: spec.reverses,
    };
    // An empty code is no code (a replay needs none; otherwise it is refused).
    let code = spec.code.map(str::trim).filter(|code| !code.is_empty());
    let operators = state.ports.operators();
    let ticket = match operators
        .begin_action(operator.caller, request, code)
        .await?
    {
        ActionAdmission::Replayed { audit_id } => {
            return reply(AdminActionView {
                audit_id,
                outcome: ActionOutcome::Done,
            });
        }
        ActionAdmission::Ready(ticket) => *ticket,
    };
    let scope = ActionScope {
        target,
        operation,
        by: operator.account,
        is_retry: ticket.is_retry(),
    };
    match effect(scope).await {
        Ok(Effect::Applied(outcome)) => {
            let audit_id = operators
                .finish_action(ticket, OperatorAuditOutcome::Applied)
                .await
                .map_err(|_| ApiFailure::of(ErrorCode::UnknownOutcome))?;
            reply(AdminActionView { audit_id, outcome })
        }
        Ok(Effect::Refused(failure)) => {
            // Recorded as refused, which uses up the admission: the same request is not run
            // again later without a code.
            let _recorded = operators
                .finish_action(ticket, OperatorAuditOutcome::Refused)
                .await;
            Err(failure)
        }
        Err(ServiceError::Unknown) => {
            // Recorded as unknown (final): staff check the account before a new operation.
            let _recorded = operators
                .finish_action(ticket, OperatorAuditOutcome::Unknown)
                .await;
            Err(ApiFailure::of(ErrorCode::UnknownOutcome))
        }
        Err(error) => Err(error.into()),
    }
}

/// The target's account status now, for a retried effect that must tell whether its first attempt
/// applied.
pub(super) async fn status_now<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    account: AccountId,
) -> Result<Option<AccountStatus>, ServiceError> {
    Ok(state
        .service
        .account_for_staff(account)
        .await?
        .map(|record| record.status))
}
