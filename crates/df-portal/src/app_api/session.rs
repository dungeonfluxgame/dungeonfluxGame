//! `GET session` (who is signed in, plus the CSRF token for this session or anonymous visit) and
//! `GET operation` (a fresh idempotency key).

use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use df_account_app::wire::{
    AccountView, CSRF_FORM, DevSignIn, ErrorCode, LiveSessionRequest, LiveSessionView,
    OperationView, OperatorView, SessionView,
};
use df_campaign::account_grant::{
    AccountGrantClaims, AccountRole, DEFAULT_DISPLAY_TTL_MS, DEFAULT_GRANT_TTL_MS,
    DisplayGrantClaims, mint, mint_display, mint_session_id, secret_from_env,
};
use df_customer::{AccountStore, Authenticated, EmailSender};
use df_types::SessionId;

use super::{
    guard::{
        ApiBody, ApiFailure, ApiResult, Reply, SessionPost, SignedIn, Visitor,
        presession_for_visitor, reply,
    },
    ids::hex,
    ports::{FinancePort, OperatorDirectory, PortError, Ports, TablePhase, TablePlacement},
    state::AppApiState,
};

pub(super) fn dev_sign_in_hints<S, M, P>(state: &AppApiState<S, M, P>) -> Option<Vec<DevSignIn>> {
    (!state.dev_sign_in.is_empty()).then(|| (*state.dev_sign_in).clone())
}

/// Whether standalone single-host live sessions (`POST /app/api/live-session`) are active: true
/// when no multi-host table placement domain is configured and the shared table-grant secret is
/// present.
pub(super) fn live_session_available<S, M, P>(state: &AppApiState<S, M, P>) -> bool {
    !state.table_origin.is_configured() && secret_from_env().is_some()
}

/// Reads the caller's available credit balance (purchased + free play, in micro-USD) from the
/// finance port, clamped strictly to the FinCEN closed-loop pilot ceiling (`<= $500`, strictly
/// under `$2,000`). Returns `None` if the finance read is temporarily unavailable.
async fn available_balance_micro_usd<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    caller: &Authenticated,
) -> Option<u64> {
    let overview = state
        .ports
        .finance()
        .overview(caller.account.id, caller.account.is_verified)
        .await
        .ok()?;
    let ceiling = df_commerce::margin::clamped_balance_cap_micro_usd(
        df_commerce::margin::DEFAULT_PILOT_BALANCE_CAP_MICRO_USD,
    );
    let available = overview
        .balance
        .purchased_available_micro_dollars
        .saturating_add(overview.balance.promotional_available_micro_dollars)
        .min(ceiling);
    Some(available)
}

/// The session view of a signed-in caller, with the operator's capabilities when it has any.
pub(super) async fn signed_in_view<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    caller: &Authenticated,
) -> Result<SessionView, ApiFailure> {
    let operator = state
        .ports
        .operators()
        .grant(super::staff::staff_caller(caller))
        .await?
        .map(|grant| OperatorView {
            capabilities: grant.capabilities,
            has_second_factor: grant.has_second_factor,
        });
    Ok(SessionView {
        google_enabled: state.service.google_enabled(),
        csrf: caller.csrf.form_token(CSRF_FORM),
        account: Some(AccountView {
            id: super::ids::account_text(caller.account.id),
            email: caller
                .account
                .email
                .as_ref()
                .map_or_else(String::new, |email| email.display().to_owned()),
            display_name: caller
                .account
                .display_name
                .as_ref()
                .map(|name| name.as_str().to_owned()),
            is_verified: caller.account.is_verified,
            operator,
        }),
        dev_sign_in: dev_sign_in_hints(state),
        live_session_available: live_session_available(state),
    })
}

pub(super) async fn get_session<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    visitor: Visitor,
) -> ApiResult<SessionView> {
    if let Some(caller) = &visitor.caller {
        return reply(signed_in_view(&state, caller).await?);
    }
    let (secret, cookie) = presession_for_visitor(visitor.presession)?;
    let view = SessionView {
        google_enabled: state.service.google_enabled(),
        csrf: secret.form_token(CSRF_FORM),
        account: None,
        dev_sign_in: dev_sign_in_hints(&state),
        live_session_available: live_session_available(&state),
    };
    let mut answer = Reply::new(view);
    if let Some(cookie) = cookie {
        answer = answer.with_cookie(cookie);
    }
    Ok(answer)
}

pub(super) async fn get_operation<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
) -> ApiResult<OperationView> {
    let operation = state.service.new_operation()?;
    reply(OperationView {
        operation: hex(operation.as_bytes()),
    })
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TableTokenRequest {
    #[serde(default)]
    pub(super) role: Option<AccountRole>,
    #[serde(default)]
    pub(super) session_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub(super) struct TableTokenReply {
    pub(super) token: String,
    pub(super) account_id: String,
    pub(super) display_name: String,
    pub(super) role: AccountRole,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) table_id: Option<String>,
    pub(super) expires_at_ms: u64,
}

/// `POST /app/api/table-token`: mints a short-lived HMAC-signed `DFACCT1:...` grant token so a
/// signed-in host or player can sign straight into a live `df-table-host` room with their
/// DungeonFlux account and persisted cross-device heroes.
///
/// `AccountRole::Host` is only minted when the caller is verified and the placement store proves
/// they currently host/manage the requested live `session_id`; unscoped or unverified host
/// requests are always rejected with `Forbidden`.
pub(super) async fn mint_table_token<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
    _post: SessionPost,
    ApiBody(body): ApiBody<TableTokenRequest>,
) -> ApiResult<TableTokenReply> {
    let Some(secret) = secret_from_env() else {
        crate::log::session_error(
            "mint_table_token",
            "grant_secret_missing",
            StatusCode::SERVICE_UNAVAILABLE,
        );
        return Err(ApiFailure::of(ErrorCode::Unavailable));
    };
    reply(mint_table_token_with_secret(&state, &caller, body, &secret).await?)
}

pub(super) async fn mint_table_token_with_secret<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    caller: &Authenticated,
    body: TableTokenRequest,
    secret: &[u8],
) -> Result<TableTokenReply, ApiFailure> {
    let role = body.role.unwrap_or(AccountRole::Player);
    let table_id = match role {
        AccountRole::Host => {
            if !caller.account.is_verified {
                return Err(ApiFailure::of(ErrorCode::Forbidden));
            }
            let raw_session = body
                .session_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .ok_or_else(|| ApiFailure::of(ErrorCode::Forbidden))?;
            let session = SessionId::from_hex(raw_session)
                .map_err(|_| ApiFailure::of(ErrorCode::Forbidden))?;
            let actor = super::campaign::actor(caller);
            let snapshot = match state.ports.placement().table(&actor, session).await {
                Ok(snapshot) => snapshot,
                Err(error @ (PortError::Unavailable | PortError::Busy)) => {
                    return Err(ApiFailure::from(error));
                }
                Err(_) => return Err(ApiFailure::of(ErrorCode::Forbidden)),
            };
            if !snapshot.scope.can_manage || snapshot.scope.phase == TablePhase::Ended {
                return Err(ApiFailure::of(ErrorCode::Forbidden));
            }
            Some(hex(session.as_bytes()))
        }
        AccountRole::Player => match body
            .session_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            Some(raw_session) => {
                let session = SessionId::from_hex(raw_session)
                    .map_err(|_| ApiFailure::of(ErrorCode::Invalid))?;
                Some(hex(session.as_bytes()))
            }
            None => None,
        },
    };
    let account_id = super::ids::account_text(caller.account.id);
    let display_name = caller
        .account
        .display_name
        .as_ref()
        .map(|name| name.as_str().to_owned())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "Adventurer".to_owned());
    let account_balance_micro_usd = available_balance_micro_usd(state, caller).await;
    let issued_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    let expires_at_ms = issued_at_ms.saturating_add(DEFAULT_GRANT_TTL_MS);
    let claims = AccountGrantClaims {
        account_id: account_id.clone(),
        display_name: display_name.clone(),
        role,
        table_id: table_id.clone(),
        account_balance_micro_usd,
        issued_at_ms,
        expires_at_ms,
    };
    let token = mint(secret, &claims).map_err(|_| ApiFailure::of(ErrorCode::Unavailable))?;
    Ok(TableTokenReply {
        token,
        account_id,
        display_name,
        role,
        table_id,
        expires_at_ms,
    })
}

/// `POST /app/api/live-session`: starts (or re-authorizes) an isolated live game session and
/// returns session-scoped TV and player URLs carrying session-bound `DFDISP1:` and `DFACCT1:`
/// grants in their URL fragments.
pub(super) async fn create_live_session<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
    _post: SessionPost,
    ApiBody(body): ApiBody<LiveSessionRequest>,
) -> ApiResult<LiveSessionView> {
    let Some(secret) = secret_from_env() else {
        crate::log::session_error(
            "create_live_session",
            "grant_secret_missing",
            StatusCode::SERVICE_UNAVAILABLE,
        );
        return Err(ApiFailure::of(ErrorCode::Unavailable));
    };
    reply(create_live_session_with_secret(&state, &caller, body, &secret).await?)
}

pub(super) async fn create_live_session_with_secret<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    caller: &Authenticated,
    body: LiveSessionRequest,
    secret: &[u8],
) -> Result<LiveSessionView, ApiFailure> {
    if !caller.account.is_verified {
        crate::log::session_error(
            "create_live_session",
            "account_not_verified",
            StatusCode::FORBIDDEN,
        );
        return Err(ApiFailure::of(ErrorCode::Forbidden));
    }
    let session_id = match body
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        Some(raw_session) => {
            let session = SessionId::from_hex(raw_session)
                .map_err(|_| ApiFailure::of(ErrorCode::Forbidden))?;
            let actor = super::campaign::actor(caller);
            let snapshot = match state.ports.placement().table(&actor, session).await {
                Ok(snapshot) => snapshot,
                Err(error @ (PortError::Unavailable | PortError::Busy)) => {
                    return Err(ApiFailure::from(error));
                }
                Err(_) => return Err(ApiFailure::of(ErrorCode::Forbidden)),
            };
            if !snapshot.scope.can_manage || snapshot.scope.phase == TablePhase::Ended {
                return Err(ApiFailure::of(ErrorCode::Forbidden));
            }
            hex(session.as_bytes())
        }
        None => mint_session_id().map_err(|_| ApiFailure::of(ErrorCode::Unavailable))?,
    };
    if let Some(raw_adventure) = body
        .adventure_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        && (raw_adventure.len() > 64
            || !raw_adventure
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
    {
        return Err(ApiFailure::of(ErrorCode::Invalid));
    }
    let account_id = super::ids::account_text(caller.account.id);
    let display_name = caller
        .account
        .display_name
        .as_ref()
        .map(|name| name.as_str().to_owned())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "Adventurer".to_owned());
    let account_balance_micro_usd = available_balance_micro_usd(state, caller).await;
    let issued_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    let display_expires_at_ms = issued_at_ms.saturating_add(DEFAULT_DISPLAY_TTL_MS);
    // Keep the session-bound host handset link valid for the full 12-hour live session alongside
    // the TV link so clicking "Open player handset" later in the session never hits expiry.
    let account_expires_at_ms = display_expires_at_ms;
    let account_token = mint(
        secret,
        &AccountGrantClaims {
            account_id: account_id.clone(),
            display_name,
            role: AccountRole::Host,
            table_id: Some(session_id.clone()),
            account_balance_micro_usd,
            issued_at_ms,
            expires_at_ms: account_expires_at_ms,
        },
    )
    .map_err(|_| ApiFailure::of(ErrorCode::Unavailable))?;
    let display_token = mint_display(
        secret,
        &DisplayGrantClaims {
            session_id: session_id.clone(),
            host_account_id: Some(account_id),
            host_account_balance_micro_usd: account_balance_micro_usd,
            issued_at_ms,
            expires_at_ms: display_expires_at_ms,
        },
    )
    .map_err(|_| ApiFailure::of(ErrorCode::Unavailable))?;
    let public_origin = state.origin.as_str().trim_end_matches('/');
    Ok(LiveSessionView {
        play_url: format!("/s/{session_id}/play#account_token={account_token}"),
        tv_url: format!("/s/{session_id}/tv#display_token={display_token}"),
        join_url: format!("{public_origin}/s/{session_id}/play"),
        session_id,
        expires_at_ms: account_expires_at_ms,
    })
}
