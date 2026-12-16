//! Account lifecycle (deletion, restoration, child deletion) and DSAR suspension record routes.

use axum::extract::{Path, State};

use df_account_app::wire::{
    ActionOutcome, AdminActionView, AdminChildDeletionRequest, AdminHolderRequest,
    AdminRecordEraseRequest, AuditAction, ErrorCode, HolderCheck, OperatorCapability, Refusal,
    SuspensionRecordLookup, SuspensionRecordView,
};
use df_customer::operator_contract::{
    OperatorAuditAction, OperatorAuditTarget, OperatorCapability as Power,
};
use df_customer::{AccountStatus, AccountStore, EmailAddress, EmailSender, ServiceError};

use crate::app_api::{
    customer,
    guard::{ApiBody, ApiFailure, ApiResult, SessionPost, reply},
    ids,
    ports::{AuditEntry, OperatorDirectory, Ports},
    state::AppApiState,
};

use super::common::{
    ActionSpec, Effect, audited, operator, reason_of, refused, staff_action, status_now,
};

/// A request date as the form sends it (`YYYY-MM-DD`), checked to be a real day not after
/// `today_ms` (`planning/admin-controls.md` section 5: deletion and restore record when the
/// holder asked).
fn request_date(text: &str, today_ms: u64) -> Result<String, ApiFailure> {
    let invalid = || refused(Refusal::RequestDateInvalid);
    let parts: Vec<&str> = text.trim().split('-').collect();
    let [year, month, day] = parts.as_slice() else {
        return Err(invalid());
    };
    let numbers = (
        year.parse::<i64>(),
        month.parse::<u32>(),
        day.parse::<u32>(),
    );
    let (Ok(year), Ok(month), Ok(day)) = numbers else {
        return Err(invalid());
    };
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => return Err(invalid()),
    };
    if !(2020..=9999).contains(&year) || day == 0 || day > days_in_month {
        return Err(invalid());
    }
    let date = format!("{year:04}-{month:02}-{day:02}");
    // A request cannot be dated after today (UTC, with a day of grace for time zones).
    let latest = civil_day(today_ms + 86_400_000);
    if date > latest {
        return Err(invalid());
    }
    Ok(date)
}

/// `YYYY-MM-DD` of an instant, in UTC.
fn civil_day(at_ms: u64) -> String {
    let days = i64::try_from(at_ms / 86_400_000).unwrap_or(0);
    // Days to civil date (H. Hinnant).
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The reason kept for a deletion or restore: the staff member's words, the request date and how
/// the holder was confirmed.
fn holder_reason(reason: &str, requested_on: &str, checked_by: HolderCheck) -> String {
    let check = match checked_by {
        HolderCheck::ReplyFromEmailOfRecord => "reply from the email of record",
    };
    format!(
        "{} (requested {requested_on}; holder confirmed by {check})",
        reason.trim()
    )
}

pub(in crate::app_api) async fn delete_account<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(account_id): Path<String>,
    ApiBody(body): ApiBody<AdminHolderRequest>,
) -> ApiResult<AdminActionView> {
    let requested_on = request_date(&body.requested_on, state.service.now_ms())?;
    let reason = holder_reason(&reason_of(&body.reason)?, &requested_on, body.checked_by);
    let state_ref = &state;
    staff_action(
        &state,
        &caller,
        ActionSpec {
            capability: (OperatorCapability::AccountDeletion, Power::AccountDeletion),
            action: OperatorAuditAction::CloseAccount,
            account_id: &account_id,
            operation: &body.operation,
            reason: &reason,
            code: Some(&body.code),
            inputs: requested_on.clone().into_bytes(),
            reverses: None,
        },
        |scope| async move {
            // A retry never closes an account the holder reopened after the first attempt: an
            // open account on retry is a deletion whose outcome cannot be told.
            if scope.is_retry
                && status_now(state_ref, scope.target).await? == Some(AccountStatus::Active)
            {
                return Err(ServiceError::Unknown);
            }
            // Money and hosted campaigns first: nothing outstanding is lost to a deletion.
            match customer::closure_blockers(state_ref, scope.target).await {
                Ok(blockers) if !blockers.is_empty() => {
                    return Ok(Effect::Refused(refused(Refusal::ClosureBlocked)));
                }
                Ok(_) => {}
                Err(_) => return Err(ServiceError::Unavailable),
            }
            Ok(
                match state_ref
                    .service
                    .staff_close(scope.target, scope.operation, scope.by)
                    .await?
                {
                    df_customer::CloseOutcome::Closed { .. }
                    | df_customer::CloseOutcome::AlreadyClosing { .. } => {
                        Effect::Applied(ActionOutcome::Done)
                    }
                    df_customer::CloseOutcome::Blocked(_) => {
                        Effect::Refused(refused(Refusal::ClosureBlocked))
                    }
                },
            )
        },
    )
    .await
}

pub(in crate::app_api) async fn restore_account<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(account_id): Path<String>,
    ApiBody(body): ApiBody<AdminHolderRequest>,
) -> ApiResult<AdminActionView> {
    let requested_on = request_date(&body.requested_on, state.service.now_ms())?;
    let reason = holder_reason(&reason_of(&body.reason)?, &requested_on, body.checked_by);
    let service = &state.service;
    let state_ref = &state;
    staff_action(
        &state,
        &caller,
        ActionSpec {
            capability: (OperatorCapability::AccountRestore, Power::AccountRestore),
            action: OperatorAuditAction::RestoreAccount,
            account_id: &account_id,
            operation: &body.operation,
            reason: &reason,
            code: Some(&body.code),
            inputs: requested_on.clone().into_bytes(),
            reverses: None,
        },
        |scope| async move {
            Ok(
                match service.staff_reopen(scope.target, scope.by, None).await {
                    Ok(true) => Effect::Applied(ActionOutcome::Done),
                    // A retry of an admitted restore that finds the account open applied the first
                    // time; a closed or still-closing account was never restored.
                    Ok(false)
                        if scope.is_retry
                            && status_now(state_ref, scope.target).await?
                                == Some(AccountStatus::Active) =>
                    {
                        Effect::Applied(ActionOutcome::Done)
                    }
                    Ok(false) => Effect::Refused(refused(Refusal::AccountNotClosing)),
                    Err(ServiceError::Suspended) => {
                        Effect::Refused(refused(Refusal::StaffUnsuspendFirst))
                    }
                    Err(error) => return Err(error),
                },
            )
        },
    )
    .await
}

pub(in crate::app_api) async fn delete_child_account<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(account_id): Path<String>,
    ApiBody(body): ApiBody<AdminChildDeletionRequest>,
) -> ApiResult<AdminActionView> {
    if !body.confirm_child {
        return Err(refused(Refusal::ChildDeletionNotConfirmed));
    }
    let state_ref = &state;
    staff_action(
        &state,
        &caller,
        ActionSpec {
            capability: (OperatorCapability::ChildDeletion, Power::ChildDeletion),
            action: OperatorAuditAction::DeleteChildAccount,
            account_id: &account_id,
            operation: &body.operation,
            reason: &body.reason,
            code: Some(&body.code),
            inputs: Vec::new(),
            reverses: None,
        },
        |scope| async move {
            // A retry that finds the data gone: the first attempt deleted it.
            if scope.is_retry
                && status_now(state_ref, scope.target).await? == Some(AccountStatus::Closed)
            {
                return Ok(Effect::Applied(ActionOutcome::Done));
            }
            // Money first: what a child's account holds is settled before it goes (refund
            // handling is counsel's, #2022); nothing outstanding is lost to a deletion.
            match customer::closure_blockers(state_ref, scope.target).await {
                Ok(blockers) if !blockers.is_empty() => {
                    return Ok(Effect::Refused(refused(Refusal::ClosureBlocked)));
                }
                Ok(_) => {}
                Err(_) => return Err(ServiceError::Unavailable),
            }
            Ok(
                match state_ref
                    .service
                    .staff_delete_now(scope.target, scope.by)
                    .await?
                {
                    df_customer::StaffDeletion::Purged => Effect::Applied(ActionOutcome::Done),
                    df_customer::StaffDeletion::Finishing => {
                        Effect::Applied(ActionOutcome::DeletionFinishing)
                    }
                    df_customer::StaffDeletion::Blocked(_) => {
                        Effect::Refused(refused(Refusal::ClosureBlocked))
                    }
                },
            )
        },
    )
    .await
}

/// The address of an access request or an erasure, parsed: one that does not parse is `Invalid`,
/// never "no record", so a reply to the data subject is never built on a typo.
fn record_address(text: &str) -> Result<String, ApiFailure> {
    EmailAddress::parse(text)
        .map(|address| address.normalized().to_owned())
        .map_err(|_| ApiFailure::of(ErrorCode::Invalid))
}

/// A data-subject access request: what is kept about an address after a suspended account was
/// deleted. Every lookup is audited (without the address).
pub(in crate::app_api) async fn suspension_record<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<SuspensionRecordLookup>,
) -> ApiResult<SuspensionRecordView> {
    let operator = operator(&state, &caller, OperatorCapability::AccountRestriction).await?;
    let address = record_address(&body.email)?;
    let record = state.service.staff_suspension_record(&address).await?;
    let operation = state.service.new_operation()?;
    state
        .ports
        .operators()
        .append_audit(AuditEntry {
            caller: operator.caller,
            operator_label: operator.label.clone(),
            action: AuditAction::SuspensionRecordViewed,
            target: OperatorAuditTarget::Audit,
            reason: "suspension record looked up for an access request".to_owned(),
            operation,
        })
        .await?;
    reply(SuspensionRecordView {
        found: record.is_some(),
        suspended_at_ms: record.map(|record| record.suspended_at_ms),
        deleted_at_ms: record.map(|record| record.deleted_at_ms),
    })
}

/// Erases an address's suspension record at the data subject's request; audited with the
/// reason (never the address) before anything is deleted, so no erasure goes unaudited. A retry
/// under the same operation replays its audit row and finishes the erasure.
pub(in crate::app_api) async fn erase_suspension_record<
    S: AccountStore,
    M: EmailSender,
    P: Ports,
>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<AdminRecordEraseRequest>,
) -> ApiResult<AdminActionView> {
    let operator = operator(&state, &caller, OperatorCapability::AccountDeletion).await?;
    let reason = reason_of(&body.reason)?;
    let operation = ids::operation(&body.operation)?;
    let address = record_address(&body.email)?;
    if state
        .service
        .staff_suspension_record(&address)
        .await?
        .is_none()
    {
        return Err(ApiFailure::of(ErrorCode::NotFound));
    }
    let view = audited(
        &state,
        &operator,
        AuditAction::SuspensionRecordErased,
        OperatorAuditTarget::Audit,
        reason,
        operation,
        ActionOutcome::Done,
    )
    .await?;
    state
        .service
        .staff_erase_suspension_record(&address, operator.account)
        .await?;
    Ok(view)
}
