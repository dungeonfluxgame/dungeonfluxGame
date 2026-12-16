//! Operator account actions: restriction, sessions, links, asset holds, profile reset, flags.

use axum::extract::{Path, State};

use df_account_app::wire::{
    ActionOutcome, AdminActionRequest, AdminActionView, AdminAssetHoldRequest,
    AdminProfileResetRequest, AdminResendRequest, AdminRevokeSessionRequest, AdminUnsuspendRequest,
    AssetKind, EmailPreferences, ErrorCode, OperatorCapability, Refusal, ResendLink,
};
use df_customer::operator_contract::{OperatorAuditAction, OperatorCapability as Power};
use df_customer::{
    AccountStore, Authenticated, EmailSender, ServiceError, StaffLink, StaffResend, SuspendOutcome,
    UnsuspendOutcome,
};
use df_types::OperationId;

use crate::app_api::{
    guard::{ApiBody, ApiFailure, ApiResult, SessionPost},
    ids,
    ports::{AccountExtrasPort, AssetsPort, OperatorAct, PortError, Ports},
    state::AppApiState,
};

use super::common::{ActionScope, ActionSpec, Effect, refused, staff_action};

pub(in crate::app_api) async fn suspend<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(account_id): Path<String>,
    ApiBody(body): ApiBody<AdminActionRequest>,
) -> ApiResult<AdminActionView> {
    let service = &state.service;
    staff_action(
        &state,
        &caller,
        ActionSpec {
            capability: (
                OperatorCapability::AccountRestriction,
                Power::AccountRestriction,
            ),
            action: OperatorAuditAction::RestrictAccount,
            account_id: &account_id,
            operation: &body.operation,
            reason: &body.reason,
            code: Some(&body.code),
            inputs: Vec::new(),
            reverses: None,
        },
        |scope| async move {
            let ActionScope {
                target,
                operation,
                by,
                ..
            } = scope;
            Ok(
                match service.staff_suspend(target, operation, by, None).await? {
                    SuspendOutcome::Suspended { .. } | SuspendOutcome::Replayed => {
                        Effect::Applied(ActionOutcome::Done)
                    }
                    SuspendOutcome::AlreadySuspended | SuspendOutcome::Superseded => {
                        Effect::Refused(refused(Refusal::SuspensionChanged))
                    }
                    SuspendOutcome::NoAccount => {
                        Effect::Refused(ApiFailure::of(ErrorCode::NotFound))
                    }
                },
            )
        },
    )
    .await
}

pub(in crate::app_api) async fn unsuspend<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(account_id): Path<String>,
    ApiBody(body): ApiBody<AdminUnsuspendRequest>,
) -> ApiResult<AdminActionView> {
    let suspension = ids::operation(&body.suspension)?;
    let service = &state.service;
    staff_action(
        &state,
        &caller,
        ActionSpec {
            capability: (
                OperatorCapability::AccountRestriction,
                Power::AccountRestriction,
            ),
            action: OperatorAuditAction::Unsuspend,
            account_id: &account_id,
            operation: &body.operation,
            reason: &body.reason,
            code: Some(&body.code),
            inputs: suspension.as_bytes().to_vec(),
            reverses: None,
        },
        |scope| async move {
            let ActionScope {
                target,
                operation,
                by,
                ..
            } = scope;
            Ok(
                match service
                    .staff_unsuspend(target, suspension, operation, by)
                    .await?
                {
                    UnsuspendOutcome::Unsuspended | UnsuspendOutcome::Replayed => {
                        Effect::Applied(ActionOutcome::Done)
                    }
                    UnsuspendOutcome::NotOpen => {
                        Effect::Refused(refused(Refusal::SuspensionChanged))
                    }
                },
            )
        },
    )
    .await
}

pub(in crate::app_api) async fn sign_out_everywhere<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(account_id): Path<String>,
    ApiBody(body): ApiBody<AdminActionRequest>,
) -> ApiResult<AdminActionView> {
    let service = &state.service;
    let send_reset = body.send_reset;
    staff_action(
        &state,
        &caller,
        ActionSpec {
            capability: (
                OperatorCapability::SessionTerminate,
                Power::SessionTerminate,
            ),
            action: OperatorAuditAction::SignOutEverywhere,
            account_id: &account_id,
            operation: &body.operation,
            reason: &body.reason,
            code: Some(&body.code),
            inputs: vec![u8::from(send_reset)],
            reverses: None,
        },
        |scope| async move {
            let (target, by) = (scope.target, scope.by);
            Ok(Effect::Applied(
                match service
                    .staff_sign_out_everywhere(target, by, send_reset)
                    .await?
                {
                    None | Some(StaffResend::Sent) => ActionOutcome::Done,
                    Some(_) => ActionOutcome::DoneLinkNotSent,
                },
            ))
        },
    )
    .await
}

pub(in crate::app_api) async fn resend_link<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(account_id): Path<String>,
    ApiBody(body): ApiBody<AdminResendRequest>,
) -> ApiResult<AdminActionView> {
    let service = &state.service;
    let link = match body.link {
        ResendLink::Verification => StaffLink::Verification,
        ResendLink::PasswordReset => StaffLink::PasswordReset,
    };
    staff_action(
        &state,
        &caller,
        ActionSpec {
            capability: (OperatorCapability::LinkResend, Power::LinkResend),
            action: OperatorAuditAction::ResendLink,
            account_id: &account_id,
            operation: &body.operation,
            reason: &body.reason,
            code: None,
            inputs: vec![u8::from(link == StaffLink::PasswordReset)],
            reverses: None,
        },
        |scope| async move {
            let target = scope.target;
            Ok(match service.staff_resend(target, link).await? {
                StaffResend::Sent => Effect::Applied(ActionOutcome::Done),
                StaffResend::AlreadyVerified => {
                    Effect::Refused(refused(Refusal::AlreadyVerifiedAddress))
                }
                StaffResend::Throttled => Effect::Refused(ApiFailure::of(ErrorCode::Throttled)),
                StaffResend::NoAccount => Effect::Refused(ApiFailure::of(ErrorCode::NotFound)),
            })
        },
    )
    .await
}

pub(in crate::app_api) async fn revoke_account_session<
    S: AccountStore,
    M: EmailSender,
    P: Ports,
>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(account_id): Path<String>,
    ApiBody(body): ApiBody<AdminRevokeSessionRequest>,
) -> ApiResult<AdminActionView> {
    let session = df_types::WebSessionId::from_hex(&body.session_id)
        .map_err(|_| ApiFailure::of(ErrorCode::NotFound))?;
    let service = &state.service;
    staff_action(
        &state,
        &caller,
        ActionSpec {
            capability: (
                OperatorCapability::SessionTerminate,
                Power::SessionTerminate,
            ),
            action: OperatorAuditAction::TerminateSession,
            account_id: &account_id,
            operation: &body.operation,
            reason: &body.reason,
            code: Some(&body.code),
            inputs: session.as_bytes().to_vec(),
            reverses: None,
        },
        |scope| async move {
            let (target, by) = (scope.target, scope.by);
            // Another account's session id matches nothing: not found, as for any other. A retry
            // of an admitted attempt that finds nothing left to end applied the first time.
            Ok(
                match service.staff_revoke_session(target, session, by).await? {
                    0 if !scope.is_retry => Effect::Refused(ApiFailure::of(ErrorCode::NotFound)),
                    _ => Effect::Applied(ActionOutcome::Done),
                },
            )
        },
    )
    .await
}

async fn set_asset_hold<S: AccountStore, M: EmailSender, P: Ports>(
    state: AppApiState<S, M, P>,
    caller: Authenticated,
    account_id: String,
    asset_id: String,
    body: AdminAssetHoldRequest,
    held: bool,
) -> ApiResult<AdminActionView> {
    let assets = state.ports.assets();
    let reason_text = body.reason.clone();
    let asset = asset_id.clone();
    staff_action(
        &state,
        &caller,
        ActionSpec {
            capability: (OperatorCapability::ProfileReset, Power::ProfileReset),
            action: if held {
                OperatorAuditAction::AssetHeld
            } else {
                OperatorAuditAction::AssetReleased
            },
            account_id: &account_id,
            operation: &body.operation,
            reason: &body.reason,
            code: Some(&body.code),
            inputs: asset_id.into_bytes(),
            reverses: None,
        },
        |scope| async move {
            let ActionScope {
                target,
                operation,
                by,
                ..
            } = scope;
            let act = OperatorAct {
                operator: by,
                reason: reason_text,
                operation,
            };
            match assets.set_hold(act, target, &asset, held).await {
                Ok(outcome) => Ok(Effect::Applied(outcome)),
                Err(PortError::UnknownOutcome) => Err(ServiceError::Unknown),
                Err(PortError::Unavailable) => Err(ServiceError::Unavailable),
                Err(error) => Ok(Effect::Refused(error.into())),
            }
        },
    )
    .await
}

pub(in crate::app_api) async fn hold_asset<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path((account_id, asset_id)): Path<(String, String)>,
    ApiBody(body): ApiBody<AdminAssetHoldRequest>,
) -> ApiResult<AdminActionView> {
    set_asset_hold(state, caller, account_id, asset_id, body, true).await
}

pub(in crate::app_api) async fn release_asset<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path((account_id, asset_id)): Path<(String, String)>,
    ApiBody(body): ApiBody<AdminAssetHoldRequest>,
) -> ApiResult<AdminActionView> {
    set_asset_hold(state, caller, account_id, asset_id, body, false).await
}

/// The assets owner's operation id for holding one portrait in a profile reset: derived from the
/// reset's operation and the asset, so each portrait is its own command (the assets owner replays
/// by operation) and a retried reset replays every hold it already made.
fn portrait_hold_operation(operation: OperationId, asset_id: &str) -> OperationId {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"df-portal profile-reset portrait hold v1");
    hash.update(operation.as_bytes());
    hash.update(asset_id.as_bytes());
    let digest = hash.finalize();
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    OperationId::from_bytes(&bytes).unwrap_or(operation)
}

pub(in crate::app_api) async fn reset_profile<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(account_id): Path<String>,
    ApiBody(body): ApiBody<AdminProfileResetRequest>,
) -> ApiResult<AdminActionView> {
    if !(body.clear_display_name || body.reset_email_preferences || body.hold_portraits) {
        return Err(refused(Refusal::ProfileResetNothingChosen));
    }
    let service = &state.service;
    let ports = &state.ports;
    let reason_text = body.reason.clone();
    let parts = [
        body.clear_display_name,
        body.reset_email_preferences,
        body.hold_portraits,
    ];
    staff_action(
        &state,
        &caller,
        ActionSpec {
            capability: (OperatorCapability::ProfileReset, Power::ProfileReset),
            action: OperatorAuditAction::ResetProfile,
            account_id: &account_id,
            operation: &body.operation,
            reason: &body.reason,
            code: Some(&body.code),
            inputs: parts.iter().map(|part| u8::from(*part)).collect(),
            reverses: None,
        },
        |scope| async move {
            let ActionScope {
                target,
                operation,
                by,
                ..
            } = scope;
            // Portraits first: a hold the assets owner cannot make changes nothing else.
            if body.hold_portraits {
                let mut cursor: Option<String> = None;
                loop {
                    let page = match ports
                        .assets()
                        .list(target, Some(AssetKind::Portrait), None, cursor.as_deref())
                        .await
                    {
                        Ok(view) => view,
                        Err(PortError::Unavailable) => {
                            return Err(ServiceError::Unavailable);
                        }
                        Err(error) => return Ok(Effect::Refused(error.into())),
                    };
                    for portrait in &page.assets {
                        let act = OperatorAct {
                            operator: by,
                            reason: reason_text.clone(),
                            operation: portrait_hold_operation(operation, &portrait.asset_id),
                        };
                        match ports
                            .assets()
                            .set_hold(act, target, &portrait.asset_id, true)
                            .await
                        {
                            Ok(_) => {}
                            Err(PortError::UnknownOutcome) => {
                                return Err(ServiceError::Unknown);
                            }
                            Err(PortError::Unavailable) => {
                                return Err(ServiceError::Unavailable);
                            }
                            Err(error) => return Ok(Effect::Refused(error.into())),
                        }
                    }
                    match page.next_cursor {
                        Some(next) => cursor = Some(next),
                        None => break,
                    }
                }
            }
            if body.reset_email_preferences {
                match ports
                    .extras()
                    .save_preferences(target, EmailPreferences::DEFAULT, operation)
                    .await
                {
                    Ok(()) => {}
                    Err(PortError::UnknownOutcome) => {
                        return Err(ServiceError::Unknown);
                    }
                    Err(PortError::Unavailable) => {
                        return Err(ServiceError::Unavailable);
                    }
                    Err(error) => return Ok(Effect::Refused(error.into())),
                }
            }
            if body.clear_display_name {
                service.staff_clear_display_name(target, by).await?;
            }
            Ok(Effect::Applied(ActionOutcome::Done))
        },
    )
    .await
}

pub(in crate::app_api) async fn clear_signup_flag<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(account_id): Path<String>,
    ApiBody(body): ApiBody<AdminActionRequest>,
) -> ApiResult<AdminActionView> {
    let service = &state.service;
    staff_action(
        &state,
        &caller,
        ActionSpec {
            capability: (
                OperatorCapability::AccountRestriction,
                Power::AccountRestriction,
            ),
            action: OperatorAuditAction::ClearSignupFlag,
            account_id: &account_id,
            operation: &body.operation,
            reason: &body.reason,
            code: Some(&body.code),
            inputs: Vec::new(),
            reverses: None,
        },
        |scope| async move {
            Ok(
                if service
                    .staff_clear_signup_flag(scope.target, scope.operation, scope.by)
                    .await?
                {
                    Effect::Applied(ActionOutcome::Done)
                } else {
                    Effect::Refused(refused(Refusal::NoSignupFlag))
                },
            )
        },
    )
    .await
}
