//! `GET session` (who is signed in, plus the CSRF token for this session or anonymous visit) and
//! `GET operation` (a fresh idempotency key).

use axum::extract::State;
use serde::{Deserialize, Serialize};

use df_account_app::wire::{
    AccountView, CSRF_FORM, ErrorCode, OperationView, OperatorView, SessionView,
};
use df_campaign::account_grant::{
    AccountGrantClaims, AccountRole, DEFAULT_GRANT_TTL_MS, mint, secret_from_env,
};
use df_customer::{AccountStore, Authenticated, EmailSender};

use super::{
    guard::{
        ApiBody, ApiFailure, ApiResult, Reply, SessionPost, SignedIn, Visitor,
        presession_for_visitor, reply,
    },
    ids::hex,
    ports::{OperatorDirectory, Ports},
    state::AppApiState,
};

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
        dev_sign_in: None,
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
        dev_sign_in: None,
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
}

#[derive(Debug, Serialize)]
pub(super) struct TableTokenReply {
    pub(super) token: String,
    pub(super) account_id: String,
    pub(super) display_name: String,
    pub(super) role: AccountRole,
    pub(super) expires_at_ms: u64,
}

/// `POST /app/api/table-token`: mints a short-lived HMAC-signed `DFACCT1:...` grant token so a
/// signed-in host or player can sign straight into a live `df-table-host` room with their
/// DungeonFlux account and persisted cross-device heroes.
pub(super) async fn mint_table_token<S: AccountStore, M: EmailSender, P: Ports>(
    SignedIn(caller): SignedIn,
    _post: SessionPost,
    ApiBody(body): ApiBody<TableTokenRequest>,
) -> ApiResult<TableTokenReply> {
    let Some(secret) = secret_from_env() else {
        return Err(ApiFailure::of(ErrorCode::Unavailable));
    };
    let role = body.role.unwrap_or(AccountRole::Player);
    if role == AccountRole::Host && !caller.account.is_verified {
        return Err(ApiFailure::of(ErrorCode::Forbidden));
    }
    let account_id = super::ids::account_text(caller.account.id);
    let display_name = caller
        .account
        .display_name
        .as_ref()
        .map(|name| name.as_str().to_owned())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "Adventurer".to_owned());
    let issued_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    let expires_at_ms = issued_at_ms.saturating_add(DEFAULT_GRANT_TTL_MS);
    let claims = AccountGrantClaims {
        account_id: account_id.clone(),
        display_name: display_name.clone(),
        role,
        issued_at_ms,
        expires_at_ms,
    };
    let token = mint(&secret, &claims).map_err(|_| ApiFailure::of(ErrorCode::Unavailable))?;
    reply(TableTokenReply {
        token,
        account_id,
        display_name,
        role,
        expires_at_ms,
    })
}
