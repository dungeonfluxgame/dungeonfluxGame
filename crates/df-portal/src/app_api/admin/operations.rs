//! Operator audit log inspection, action reversal, and live table management endpoints.

use axum::extract::{Path, Query, State, rejection::QueryRejection};
use serde::Deserialize;

use df_account_app::wire::{
    ActionOutcome, AdminActionRequest, AdminActionView, AuditAction, AuditRow, ErrorCode,
    OperatorCapability, Refusal, TableAction, TableActionRequest, TableDetailView, TableHealth,
    TableListView,
};
use df_customer::operator_contract::{
    OperatorAuditAction, OperatorAuditId, OperatorAuditOutcome, OperatorAuditTarget,
    OperatorCapability as Power,
};
use df_customer::{
    AccountStatus, AccountStore, Authenticated, EmailSender, ServiceError, SuspendOutcome,
    UnsuspendOutcome,
};

use crate::app_api::{
    guard::{ApiBody, ApiFailure, ApiResult, SessionPost, SignedIn, reply},
    ids,
    ports::{OperatorDirectory, OperatorTables, Ports},
    state::AppApiState,
};

use super::common::{
    ActionSpec, Effect, act_of, audited, operator, reason_of, refused, staff_action, status_now,
};

pub(in crate::app_api) async fn audit<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
) -> ApiResult<Vec<AuditRow>> {
    let operator = operator(&state, &caller, OperatorCapability::AuditInspect).await?;
    let mut rows = state.ports.operators().audit().await?;
    // The Reverse button needs both capabilities (`planning/admin-controls.md` section 13).
    for row in &mut rows {
        row.reversible = row.reversible
            && operator
                .capabilities
                .contains(&OperatorCapability::ActionReverse)
            && reverse_capability(row.action)
                .is_some_and(|needed| operator.capabilities.contains(&needed));
    }
    reply(rows)
}

/// The capability the inverse of a reversible row needs (with `ActionReverse`).
fn reverse_capability(action: AuditAction) -> Option<OperatorCapability> {
    match action {
        AuditAction::Suspended | AuditAction::Unsuspended => {
            Some(OperatorCapability::AccountRestriction)
        }
        AuditAction::AccountClosed => Some(OperatorCapability::AccountRestore),
        _ => None,
    }
}

/// Reverses one audit row (`planning/admin-controls.md` section 13): the inverse runs through the
/// action model with its own operation, reason and code, on the row's own target, pinned to the
/// state the row produced; a superseded state or a row reversed already is refused.
pub(in crate::app_api) async fn reverse_action<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(audit_id): Path<String>,
    ApiBody(body): ApiBody<AdminActionRequest>,
) -> ApiResult<AdminActionView> {
    operator(&state, &caller, OperatorCapability::ActionReverse).await?;
    let id = audit_id
        .parse::<u64>()
        .map(OperatorAuditId)
        .map_err(|_| ApiFailure::of(ErrorCode::NotFound))?;
    let (row, reversed_by) = state
        .ports
        .operators()
        .audit_entry(id)
        .await?
        .ok_or_else(|| ApiFailure::of(ErrorCode::NotFound))?;
    let OperatorAuditTarget::Account(target) = row.event.target else {
        return Err(refused(Refusal::NotReversible));
    };
    if row.event.outcome != OperatorAuditOutcome::Applied {
        return Err(refused(Refusal::NotReversible));
    }
    let (capability, power, inverse) = match row.event.action {
        OperatorAuditAction::RestrictAccount => (
            OperatorCapability::AccountRestriction,
            Power::AccountRestriction,
            OperatorAuditAction::Unsuspend,
        ),
        OperatorAuditAction::Unsuspend => (
            OperatorCapability::AccountRestriction,
            Power::AccountRestriction,
            OperatorAuditAction::RestrictAccount,
        ),
        OperatorAuditAction::CloseAccount => (
            OperatorCapability::AccountRestore,
            Power::AccountRestore,
            OperatorAuditAction::RestoreAccount,
        ),
        _ => return Err(refused(Refusal::NotReversible)),
    };
    // Refused before the code: a row is reversed once. The same reverse retried under its own
    // operation goes on to replay its first outcome.
    let operation = ids::operation(&body.operation)?;
    if reversed_by.is_some_and(|reverse| reverse != operation) {
        return Err(refused(Refusal::ReverseSuperseded));
    }
    let original = row.event.operation;
    let account_id = ids::account_text(target);
    let state_ref = &state;
    staff_action(
        &state,
        &caller,
        ActionSpec {
            capability: (capability, power),
            action: inverse,
            account_id: &account_id,
            operation: &body.operation,
            reason: &body.reason,
            code: Some(&body.code),
            inputs: Vec::new(),
            reverses: Some(id),
        },
        |scope| async move {
            let service = &state_ref.service;
            let superseded = || Effect::Refused(refused(Refusal::ReverseSuperseded));
            Ok(match inverse {
                // Unsuspend the suspension the row opened, only while it is open.
                OperatorAuditAction::Unsuspend => match service
                    .staff_unsuspend(scope.target, original, scope.operation, scope.by)
                    .await?
                {
                    UnsuspendOutcome::Unsuspended | UnsuspendOutcome::Replayed => {
                        Effect::Applied(ActionOutcome::Done)
                    }
                    UnsuspendOutcome::NotOpen => superseded(),
                },
                // Suspend again, only while the row's unsuspend is the newest change.
                OperatorAuditAction::RestrictAccount => match service
                    .staff_suspend(scope.target, scope.operation, scope.by, Some(original))
                    .await?
                {
                    SuspendOutcome::Suspended { .. } | SuspendOutcome::Replayed => {
                        Effect::Applied(ActionOutcome::Done)
                    }
                    SuspendOutcome::AlreadySuspended | SuspendOutcome::Superseded => superseded(),
                    SuspendOutcome::NoAccount => {
                        Effect::Refused(ApiFailure::of(ErrorCode::NotFound))
                    }
                },
                // Reopen, only while the account is closing under the row's staff closure.
                _ => match service
                    .staff_reopen(scope.target, scope.by, Some(original))
                    .await
                {
                    Ok(true) => Effect::Applied(ActionOutcome::Done),
                    // A retry that finds the account open cannot tell its own reopening from the
                    // holder's: unknown, never a guess.
                    Ok(false)
                        if scope.is_retry
                            && status_now(state_ref, scope.target).await?
                                == Some(AccountStatus::Active) =>
                    {
                        return Err(ServiceError::Unknown);
                    }
                    Ok(false) => superseded(),
                    Err(ServiceError::Suspended) => {
                        Effect::Refused(refused(Refusal::StaffUnsuspendFirst))
                    }
                    Err(error) => return Err(error),
                },
            })
        },
    )
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::app_api) struct TablesQuery {
    #[serde(default)]
    health: Option<String>,
    #[serde(default)]
    q: Option<String>,
}

pub(in crate::app_api) async fn tables<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
    query: Result<Query<TablesQuery>, QueryRejection>,
) -> ApiResult<TableListView> {
    let _operator = operator(&state, &caller, OperatorCapability::TableInspect).await?;
    let Query(query) = query.map_err(|_| ApiFailure::of(ErrorCode::Invalid))?;
    let health = match query
        .health
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => None,
        Some(value) => {
            Some(TableHealth::from_query(value).ok_or_else(|| ApiFailure::of(ErrorCode::Invalid))?)
        }
    };
    let view = state
        .ports
        .operator_tables()
        .list(health, query.q.as_deref())
        .await?;
    reply(view)
}

pub(in crate::app_api) async fn table_detail<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
    Path(session_id): Path<String>,
) -> ApiResult<TableDetailView> {
    let _operator = operator(&state, &caller, OperatorCapability::TableInspect).await?;
    let session = ids::session(&session_id)?;
    let view = state.ports.operator_tables().detail(session).await?;
    reply(view)
}

async fn run_table_action<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    caller: Authenticated,
    session_id: String,
    action: TableAction,
    body: TableActionRequest,
) -> ApiResult<AdminActionView> {
    let operator = operator(state, &caller, OperatorCapability::TableControl).await?;
    let reason = reason_of(&body.reason)?;
    let operation = ids::operation(&body.operation)?;
    let session = ids::session(&session_id)?;
    let outcome = state
        .ports
        .operator_tables()
        .act(act_of(&operator, &reason, operation), session, action)
        .await?;
    let audit_action = match action {
        TableAction::Restart => AuditAction::TableRestarted,
        TableAction::Stop => AuditAction::TableStopped,
        TableAction::Close => AuditAction::TableClosed,
    };
    audited(
        state,
        &operator,
        audit_action,
        OperatorAuditTarget::RuntimeSession(session),
        reason,
        operation,
        outcome,
    )
    .await
}

pub(in crate::app_api) async fn restart_table<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(session_id): Path<String>,
    ApiBody(body): ApiBody<TableActionRequest>,
) -> ApiResult<AdminActionView> {
    run_table_action(&state, caller, session_id, TableAction::Restart, body).await
}

pub(in crate::app_api) async fn stop_table<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(session_id): Path<String>,
    ApiBody(body): ApiBody<TableActionRequest>,
) -> ApiResult<AdminActionView> {
    run_table_action(&state, caller, session_id, TableAction::Stop, body).await
}

pub(in crate::app_api) async fn close_table<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(session_id): Path<String>,
    ApiBody(body): ApiBody<TableActionRequest>,
) -> ApiResult<AdminActionView> {
    run_table_action(&state, caller, session_id, TableAction::Close, body).await
}
