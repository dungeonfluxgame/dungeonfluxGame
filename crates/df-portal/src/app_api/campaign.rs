//! S1's campaign endpoints, as the account app uses them. S1 owns every rule; these handlers only
//! apply the request guard, translate path and body into typed ids and call `CampaignDirectory`.
//! A foreign or malformed id is `not_found`. The invitation token travels in the body (it came
//! from a URL fragment); the only place it is kept is the `__Host-df_join` cookie.

use axum::{
    extract::{Path, State},
    http::HeaderMap,
};

use df_account_app::{
    wire::{Accepted, ErrorCode},
    wire_campaign::{
        ApproveRequestBody, CampaignOverview, CreateInvitationRequest, DashboardView,
        InvitationCreated, InvitePreview, JoinAcceptRequest, JoinAccepted, JoinRequested,
        LobbyOpened, LobbyView, OperationRequest, PendingInvitation, RoomCodeJoinRequest,
        RoomCodeLookupRequest, SaveDraftRequest, TokenBody,
    },
};
use df_customer::{AccountStore, Authenticated, EmailSender};

use super::{
    guard::{
        ApiBody, ApiFailure, ApiResult, JOIN_COOKIE, Reply, SameSite, SessionPost, SignedIn,
        VisitorPost, clear_secret_cookie, reply, secret_cookie,
    },
    ids,
    ports::{Actor, CampaignDirectory, FinancePort, Ports, RequestDecision},
    state::AppApiState,
};
use crate::security::cookie;

/// The invitation a person was holding stays for an hour (S1 8.2).
const JOIN_COOKIE_MAX_AGE_S: u64 = 60 * 60;
const ACCEPTED: Accepted = Accepted { accepted: true };

pub(super) fn actor(caller: &Authenticated) -> Actor {
    let display_name = caller
        .account
        .display_name
        .as_ref()
        .map(|name| name.as_str().to_owned())
        .or_else(|| {
            caller
                .account
                .email
                .as_ref()
                .and_then(|email| email.display().split('@').next().map(str::to_owned))
        })
        .unwrap_or_else(|| "Player".to_owned());
    Actor {
        account: caller.account.id,
        display_name,
        is_verified: caller.account.is_verified,
    }
}

/// Creating a campaign needs a verified email (S1 decision 12); joining does not.
fn verified_actor(caller: &Authenticated) -> Result<Actor, ApiFailure> {
    if caller.account.is_verified {
        Ok(actor(caller))
    } else {
        Err(ApiFailure::of(ErrorCode::NotVerified))
    }
}

pub(super) async fn dashboard<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
) -> ApiResult<DashboardView> {
    reply(state.ports.campaigns().dashboard(&actor(&caller)).await?)
}

pub(super) async fn campaign<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
    Path(campaign_id): Path<String>,
) -> ApiResult<CampaignOverview> {
    let campaign = ids::campaign(&campaign_id)?;
    reply(
        state
            .ports
            .campaigns()
            .campaign(&actor(&caller), campaign)
            .await?,
    )
}

pub(super) async fn create_invitation<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(campaign_id): Path<String>,
    ApiBody(body): ApiBody<CreateInvitationRequest>,
) -> ApiResult<InvitationCreated> {
    let campaign = ids::campaign(&campaign_id)?;
    let operation = ids::operation(&body.operation)?;
    let created = state
        .ports
        .campaigns()
        .create_invitation(&actor(&caller), campaign, body.kind, operation)
        .await?;
    df_observe::record_audit_line(
        "portal.campaign_invitation_created",
        format!(
            "CAMPAIGN invitation_created campaign={}",
            ids::hex(campaign.as_bytes())
        ),
    );
    reply(created)
}

pub(super) async fn revoke_invitation<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path((campaign_id, invitation_id)): Path<(String, String)>,
    ApiBody(body): ApiBody<OperationRequest>,
) -> ApiResult<CampaignOverview> {
    let campaign = ids::campaign(&campaign_id)?;
    ids::operation(&body.operation)?;
    let overview = state
        .ports
        .campaigns()
        .revoke_invitation(&actor(&caller), campaign, &invitation_id)
        .await?;
    df_observe::record_audit_line(
        "portal.campaign_invitation_revoked",
        format!(
            "CAMPAIGN invitation_revoked campaign={}",
            ids::hex(campaign.as_bytes())
        ),
    );
    reply(overview)
}

pub(super) async fn rotate_code<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(campaign_id): Path<String>,
    ApiBody(body): ApiBody<OperationRequest>,
) -> ApiResult<CampaignOverview> {
    let campaign = ids::campaign(&campaign_id)?;
    ids::operation(&body.operation)?;
    let overview = state
        .ports
        .campaigns()
        .rotate_code(&actor(&caller), campaign)
        .await?;
    df_observe::record_audit_line(
        "portal.campaign_code_rotated",
        format!(
            "CAMPAIGN code_rotated campaign={}",
            ids::hex(campaign.as_bytes())
        ),
    );
    reply(overview)
}

pub(super) async fn approve_request<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path((campaign_id, request_id)): Path<(String, String)>,
    ApiBody(body): ApiBody<ApproveRequestBody>,
) -> ApiResult<CampaignOverview> {
    let campaign = ids::campaign(&campaign_id)?;
    ids::operation(&body.operation)?;
    let overview = state
        .ports
        .campaigns()
        .decide_join_request(
            &actor(&caller),
            campaign,
            &request_id,
            RequestDecision::Approve(body.role),
        )
        .await?;
    df_observe::record_audit_line(
        "portal.campaign_request_approved",
        format!(
            "CAMPAIGN request_approved campaign={}",
            ids::hex(campaign.as_bytes())
        ),
    );
    reply(overview)
}

pub(super) async fn deny_request<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path((campaign_id, request_id)): Path<(String, String)>,
    ApiBody(body): ApiBody<OperationRequest>,
) -> ApiResult<CampaignOverview> {
    let campaign = ids::campaign(&campaign_id)?;
    ids::operation(&body.operation)?;
    let overview = state
        .ports
        .campaigns()
        .decide_join_request(
            &actor(&caller),
            campaign,
            &request_id,
            RequestDecision::Deny,
        )
        .await?;
    df_observe::record_audit_line(
        "portal.campaign_request_denied",
        format!(
            "CAMPAIGN request_denied campaign={}",
            ids::hex(campaign.as_bytes())
        ),
    );
    reply(overview)
}

pub(super) async fn leave<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(campaign_id): Path<String>,
    ApiBody(body): ApiBody<OperationRequest>,
) -> ApiResult<Accepted> {
    let campaign = ids::campaign(&campaign_id)?;
    ids::operation(&body.operation)?;
    state
        .ports
        .campaigns()
        .leave(&actor(&caller), campaign)
        .await?;
    df_observe::record_audit_line(
        "portal.campaign_left",
        format!("CAMPAIGN left campaign={}", ids::hex(campaign.as_bytes())),
    );
    reply(ACCEPTED)
}

pub(super) async fn open_lobby<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(campaign_id): Path<String>,
    ApiBody(body): ApiBody<OperationRequest>,
) -> ApiResult<LobbyOpened> {
    let campaign = ids::campaign(&campaign_id)?;
    ids::operation(&body.operation)?;
    let session = state
        .ports
        .campaigns()
        .open_lobby(&actor(&caller), campaign)
        .await?;
    df_observe::record_audit_line(
        "portal.campaign_lobby_opened",
        format!(
            "CAMPAIGN lobby_opened campaign={} session={}",
            ids::hex(campaign.as_bytes()),
            ids::hex(session.as_bytes())
        ),
    );
    reply(LobbyOpened {
        session_id: ids::hex(session.as_bytes()),
    })
}

pub(super) async fn lobby<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
    Path(session_id): Path<String>,
) -> ApiResult<LobbyView> {
    let session = ids::session(&session_id)?;
    let view = state
        .ports
        .campaigns()
        .lobby(&actor(&caller), session)
        .await?;
    lobby_reply(&state, &caller, session, view).await
}

async fn lobby_reply<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    caller: &Authenticated,
    session: df_types::SessionId,
    mut view: LobbyView,
) -> ApiResult<LobbyView> {
    // A session that ended has no credit to show: no finance read stands between the person and
    // the way back to the table page.
    if !view.has_started
        && view
            .start_blockers
            .contains(&df_account_app::wire_campaign::StartBlocker::SessionNotInLobby)
    {
        return reply(view);
    }
    if !view.has_started
        && state.ports.finance().host_credit_readiness(session).await? == Some(false)
    {
        if !view
            .start_blockers
            .contains(&df_account_app::wire_campaign::StartBlocker::FundingNotReady)
        {
            view.start_blockers
                .push(df_account_app::wire_campaign::StartBlocker::FundingNotReady);
        }
        view.funding_note = df_account_app::wire_campaign::FundingNote::WaitingForSponsor;
    }
    // The quote shows for a running table too (what the table is funded at), never as "checking".
    if let Some(quote) = state
        .ports
        .finance()
        .host_credit(caller.account.id, session)
        .await?
    {
        view.funding_note = df_account_app::wire_campaign::FundingNote::HostCredit(quote);
        if view.has_started {
            return reply(view);
        }
        if quote.is_fundable {
            view.start_blockers.retain(|blocker| {
                *blocker != df_account_app::wire_campaign::StartBlocker::FundingNotReady
            });
        }
        if !quote.is_fundable
            && !view
                .start_blockers
                .contains(&df_account_app::wire_campaign::StartBlocker::FundingNotReady)
        {
            view.start_blockers
                .push(df_account_app::wire_campaign::StartBlocker::FundingNotReady);
        }
    }
    reply(view)
}

pub(super) async fn cancel_host_lobby<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(session_id): Path<String>,
    ApiBody(body): ApiBody<OperationRequest>,
) -> ApiResult<Accepted> {
    let session = ids::session(&session_id)?;
    ids::operation(&body.operation)?;
    // The one place a lobby ends: finance ends the session and releases its credit in one
    // transaction; nothing else keeps lobby state to cancel.
    state
        .ports
        .finance()
        .cancel_host_lobby(caller.account.id, session)
        .await?;
    reply(ACCEPTED)
}

pub(super) async fn consent_host_credit<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(session_id): Path<String>,
    ApiBody(body): ApiBody<df_account_app::wire_campaign::HostConsentRequest>,
) -> ApiResult<LobbyView> {
    let session = ids::session(&session_id)?;
    let operation = ids::operation(&body.operation)?;
    state
        .ports
        .campaigns()
        .lobby(&actor(&caller), session)
        .await?;
    state
        .ports
        .finance()
        .consent_host_credit(caller.account.id, session, body, operation)
        .await?;
    df_observe::record_audit_line(
        "portal.host_credit_consented",
        format!("SPEND host_credit_consented session={session_id}"),
    );
    let view = state
        .ports
        .campaigns()
        .lobby(&actor(&caller), session)
        .await?;
    lobby_reply(&state, &caller, session, view).await
}

pub(super) async fn join_preview<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    _guard: VisitorPost,
    ApiBody(body): ApiBody<TokenBody>,
) -> ApiResult<InvitePreview> {
    reply(state.ports.campaigns().join_preview(&body.token).await?)
}

/// Remembers a usable invitation across sign in, sign up and verification without a token in
/// any URL or script-reachable storage.
pub(super) async fn join_hold<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    _guard: VisitorPost,
    ApiBody(body): ApiBody<TokenBody>,
) -> ApiResult<Accepted> {
    state.ports.campaigns().join_preview(&body.token).await?;
    if !body.token.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(ApiFailure::of(ErrorCode::Invalid));
    }
    Ok(Reply::new(ACCEPTED).with_cookie(secret_cookie(
        JOIN_COOKIE,
        &body.token,
        JOIN_COOKIE_MAX_AGE_S,
        SameSite::Lax,
    )))
}

/// The remembered invitation's preview, if it is still usable; an unusable one is forgotten.
pub(super) async fn join_pending<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    headers: HeaderMap,
) -> ApiResult<PendingInvitation> {
    let Some(token) = cookie(&headers, JOIN_COOKIE).filter(|token| !token.is_empty()) else {
        return reply(PendingInvitation { preview: None });
    };
    match state.ports.campaigns().join_preview(token).await {
        Ok(preview) => reply(PendingInvitation {
            preview: Some(preview),
        }),
        Err(_) => Ok(Reply::new(PendingInvitation { preview: None })
            .with_cookie(clear_secret_cookie(JOIN_COOKIE, SameSite::Lax))),
    }
}

pub(super) async fn join_accept<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    headers: HeaderMap,
    ApiBody(body): ApiBody<JoinAcceptRequest>,
) -> ApiResult<JoinAccepted> {
    let operation = ids::operation(&body.operation)?;
    let token = body
        .token
        .or_else(|| cookie(&headers, JOIN_COOKIE).map(str::to_owned))
        .filter(|token| !token.is_empty())
        .ok_or_else(|| ApiFailure::of(ErrorCode::NotFound))?;
    let campaign = state
        .ports
        .campaigns()
        .join_accept(&actor(&caller), &token, operation)
        .await?;
    df_observe::record_audit_line(
        "portal.campaign_join_accepted",
        format!(
            "CAMPAIGN join_accepted campaign={}",
            ids::hex(campaign.as_bytes())
        ),
    );
    Ok(Reply::new(JoinAccepted {
        campaign_id: ids::hex(campaign.as_bytes()),
    })
    .with_cookie(clear_secret_cookie(JOIN_COOKIE, SameSite::Lax)))
}

pub(super) async fn code_lookup<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<RoomCodeLookupRequest>,
) -> ApiResult<InvitePreview> {
    reply(
        state
            .ports
            .campaigns()
            .code_lookup(&actor(&caller), &body.code)
            .await?,
    )
}

pub(super) async fn code_request<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<RoomCodeJoinRequest>,
) -> ApiResult<JoinRequested> {
    let operation = ids::operation(&body.operation)?;
    let requested = state
        .ports
        .campaigns()
        .code_request(&actor(&caller), &body.code, operation)
        .await?;
    df_observe::record_audit_line(
        "portal.campaign_join_code_requested",
        "CAMPAIGN join_code_requested".to_owned(),
    );
    reply(requested)
}

/// The finance operation id of a Play now consent: derived from the request's operation, the
/// session and the quote consented to (price version, hourly rate, cap, terms), so the same click
/// replays, a repriced click is a new command, and one click never collides with another
/// session's consent (finance deduplicates by account and operation across sessions).
fn consent_operation(
    operation: df_types::OperationId,
    session: df_types::SessionId,
    quote: &df_account_app::wire_campaign::HostCreditView,
) -> df_types::OperationId {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"df-portal play-now consent v2");
    hash.update(operation.as_bytes());
    hash.update(session.as_bytes());
    hash.update(quote.price_version);
    hash.update(quote.hourly_micro_dollars.to_le_bytes());
    hash.update(quote.cap_micro_dollars.to_le_bytes());
    hash.update(quote.terms_version.to_le_bytes());
    let digest = hash.finalize();
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    df_types::OperationId::from_bytes(&bytes).unwrap_or(operation)
}

/// Withdraws a campaign Play now created and could not give a lobby, so it never shows on the
/// dashboard; a failure to withdraw is audited and the caller's answer stands.
async fn discard_unopened<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    who: &super::ports::Actor,
    campaign: df_types::CampaignId,
) {
    if state
        .ports
        .campaigns()
        .discard_new_campaign(who, campaign)
        .await
        .is_err()
    {
        df_observe::record_audit_line(
            "portal.play_now_partial",
            format!(
                "SESSION play_now_discard_failed campaign={}",
                ids::hex(campaign.as_bytes())
            ),
        );
    }
}

pub(super) async fn play_now<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<df_account_app::wire_campaign::PlayNowRequest>,
) -> ApiResult<df_account_app::wire_campaign::PlayNowView> {
    let who = verified_actor(&caller)?;
    let operation = ids::operation(&body.operation)?;
    let refuse = |refusal| -> ApiFailure { super::ports::PortError::Refused(refusal).into() };
    // An adventure that is not in the catalog is refused whichever branch would have run (a
    // replacement's own retry is judged by its durable record first, below).
    let requested = body.adventure_id.as_deref();
    let ensure_listed = async |id: &str| -> Result<(), ApiFailure> {
        if state.ports.campaigns().lists_adventure(id).await? {
            Ok(())
        } else {
            Err(refuse(df_account_app::wire::Refusal::AdventureUnavailable))
        }
    };
    // One table at a time. A table of the requested adventure (or any table, when none was named)
    // is resumed; a different named adventure is never silently swapped for the open game: the host
    // chooses to resume it or, if it has not started, to close it and start the named one. The
    // table is found by one exact lookup, never through the dashboard's bounded list.
    let mut open_table = state.ports.campaigns().hosted_table(&who).await?;
    // A quote is the price of the open table the page showed. A press whose table is gone (it
    // closed since) or is being replaced is stale: nothing is created, closed or consented, and
    // the page reloads what is open now.
    if let Some(seen) = &body.quote
        && (body.replace_session_id.is_some()
            || open_table.is_none_or(|open| seen.session_id != ids::hex(open.session.as_bytes())))
    {
        return Err(refuse(df_account_app::wire::Refusal::PriceChanged));
    }
    let mut replaced_lobby = None;
    let mut bound_campaign = None;
    if let Some(offered_text) = body.replace_session_id.as_deref() {
        let (Some(id), Ok(offered)) = (requested, ids::session(offered_text)) else {
            return Err(refuse(df_account_app::wire::Refusal::TableAlreadyOpen));
        };
        // The durable record of this operation's replacement binds the host, the lobby it closes,
        // the adventure asked for and the campaign it created. A request that matches it is the
        // operation's own retry (or replay); a changed request under the same key conflicts.
        let bound = state
            .ports
            .campaigns()
            .replacement(&who, operation, offered, id)
            .await
            .map_err(|error| match error {
                super::ports::PortError::Forbidden | super::ports::PortError::NotFound => {
                    refuse(df_account_app::wire::Refusal::TableAlreadyOpen)
                }
                other => ApiFailure::from(other),
            })?;
        if let Some(binding) = bound {
            // A replacement that opened its lobby (recorded, or opened without the record) never
            // opens another: it resumes that table or answers that it was withdrawn.
            let opened = binding.opened.is_some() || binding.had_session;
            bound_campaign = Some(binding.campaign);
            match (opened, open_table) {
                // Only the lobby this replacement opened is replayed: a recorded lobby must be the
                // open table, whatever else the campaign has had.
                (true, Some(open))
                    if open.campaign == binding.campaign
                        && binding.opened.is_none_or(|session| session == open.session) =>
                {
                    if binding.opened.is_none() {
                        state
                            .ports
                            .campaigns()
                            .replacement_opened(&who, operation, offered, id, open.session)
                            .await?;
                    }
                }
                (true, _) => return Err(refuse(df_account_app::wire::Refusal::TableWithdrawn)),
                // Stopped between the binding and the cancellation: the old lobby is still the
                // open table. It is closed now (unless it started) and the new one opens.
                (false, Some(open)) if open.session == offered => {
                    if open.has_started {
                        return Err(refuse(df_account_app::wire::Refusal::TableRunning));
                    }
                    replaced_lobby = Some(offered);
                    open_table = None;
                }
                (false, Some(_)) => {
                    return Err(refuse(df_account_app::wire::Refusal::TableAlreadyOpen));
                }
                // The old lobby may be closed already; closing it is repeated as a no-op and the
                // new lobby opens below.
                (false, None) => replaced_lobby = Some(offered),
            }
        } else {
            ensure_listed(id).await?;
            // A replace request is valid for exactly the lobby it names: if the open table is that
            // lobby it is closed for the named adventure, unless it already is that adventure or
            // has started.
            let Some(open) = open_table.filter(|open| open.session == offered) else {
                return Err(refuse(df_account_app::wire::Refusal::TableAlreadyOpen));
            };
            let open_adventure = state
                .ports
                .campaigns()
                .campaign_settings(&who, open.campaign)
                .await?
                .draft
                .adventure_id;
            if open_adventure.as_deref() == Some(id) {
                return Err(refuse(df_account_app::wire::Refusal::TableAlreadyOpen));
            }
            if open.has_started {
                return Err(refuse(df_account_app::wire::Refusal::TableRunning));
            }
            replaced_lobby = Some(open.session);
            open_table = None;
        }
    } else {
        if let Some(id) = requested {
            ensure_listed(id).await?;
        }
        if let (Some(open), Some(id)) = (open_table, requested) {
            let open_adventure = state
                .ports
                .campaigns()
                .campaign_settings(&who, open.campaign)
                .await?
                .draft
                .adventure_id;
            if open_adventure.as_deref() != Some(id) {
                return Err(refuse(if open.has_started {
                    df_account_app::wire::Refusal::TableRunning
                } else {
                    df_account_app::wire::Refusal::TableAlreadyOpen
                }));
            }
        }
    }
    let (campaign, session) = match open_table {
        Some(table) => {
            df_observe::record_audit_line(
                "portal.play_now",
                format!(
                    "SESSION play_now_resumed session={}",
                    ids::hex(table.session.as_bytes())
                ),
            );
            (table.campaign, table.session)
        }
        None => {
            // The campaign is the operation's own: a retry finds the same one. A bound
            // replacement uses the campaign it was bound to, whatever the catalog says today.
            let campaign = match bound_campaign {
                Some(campaign) => campaign,
                None => {
                    state
                        .ports
                        .campaigns()
                        .play_now_campaign(&who, operation, requested)
                        .await?
                }
            };
            // Replacing runs in this order: (1) the new campaign is created, so any refusal (a
            // restriction, the catalog, the rating, seats) leaves the host's table untouched;
            // (2) the operation is bound durably to the lobby it closes, the adventure and the new
            // campaign; (3) the old lobby is closed and its credit released in one finance
            // transaction; (4) the new lobby opens and is recorded on the binding. A failure after
            // (3) leaves a campaign without a lobby and no old table; the identical retry finds the
            // binding and completes (4). If Start won in between (the old lobby is no longer
            // cancellable) the answer is `TableRunning`, and nothing else changes.
            if let Some(old_session) = replaced_lobby {
                let adventure = requested.unwrap_or_default();
                let bound = state
                    .ports
                    .campaigns()
                    .bind_replacement(&who, operation, old_session, adventure, campaign)
                    .await
                    .map_err(|error| launch_after_creation_failed(campaign, error))?;
                if bound.campaign != campaign {
                    return Err(refuse(df_account_app::wire::Refusal::TableAlreadyOpen));
                }
                // A sibling retry may have opened this replacement's lobby since the first read:
                // never open another. The host's table is theirs to resume; if it ended, the
                // operation is over.
                if bound.opened.is_some() || bound.had_session {
                    let live = state.ports.campaigns().hosted_table(&who).await?;
                    return Err(refuse(
                        if live.is_some_and(|open| {
                            open.campaign == campaign
                                && bound.opened.is_none_or(|session| session == open.session)
                        }) {
                            df_account_app::wire::Refusal::TableAlreadyOpen
                        } else {
                            df_account_app::wire::Refusal::TableWithdrawn
                        },
                    ));
                }
                let closed = state
                    .ports
                    .finance()
                    .cancel_host_lobby(who.account, old_session)
                    .await;
                match closed {
                    Ok(()) => {}
                    Err(super::ports::PortError::Refused(
                        df_account_app::wire::Refusal::TableRunning,
                    )) => {
                        // The lobby is not cancellable any more: it started.
                        discard_unopened(&state, &who, campaign).await;
                        return Err(refuse(df_account_app::wire::Refusal::TableRunning));
                    }
                    Err(
                        super::ports::PortError::Forbidden
                        | super::ports::PortError::Refused(
                            df_account_app::wire::Refusal::TableAlreadyOpen,
                        ),
                    ) => {
                        // The lobby ended on its own, or is no longer this host's: stale offer.
                        discard_unopened(&state, &who, campaign).await;
                        return Err(refuse(df_account_app::wire::Refusal::TableAlreadyOpen));
                    }
                    Err(other) => return Err(launch_after_creation_failed(campaign, other)),
                }
            }
            // A concurrent request opened a table first: this campaign never gets a lobby, so it is
            // withdrawn (atomically, only while it has never had a session) and never shows on the
            // dashboard; the host's answer is the refusal. The operation's campaign opens only
            // once: if it already had a table, which has ended (a sibling retry opened it and the
            // host closed it), nothing opens and the answer is `TableWithdrawn`. Any other failure
            // leaves the campaign for a retry with the same operation.
            let session = match state
                .ports
                .campaigns()
                .open_play_now_lobby(&who, campaign)
                .await
            {
                Ok(session) => session,
                Err(
                    error @ super::ports::PortError::Refused(
                        df_account_app::wire::Refusal::TableAlreadyOpen,
                    ),
                ) => {
                    discard_unopened(&state, &who, campaign).await;
                    return Err(ApiFailure::from(error));
                }
                Err(other) => return Err(launch_after_creation_failed(campaign, other)),
            };
            if let Some(old_session) = replaced_lobby {
                state
                    .ports
                    .campaigns()
                    .replacement_opened(
                        &who,
                        operation,
                        old_session,
                        requested.unwrap_or_default(),
                        session,
                    )
                    .await
                    .map_err(|error| launch_after_creation_failed(campaign, error))?;
            }
            (campaign, session)
        }
    };
    let view = state
        .ports
        .campaigns()
        .lobby(&who, session)
        .await
        .map_err(|error| launch_after_creation_failed(campaign, error))?;
    let mut view = view;
    if let Some(mut quote) = state
        .ports
        .finance()
        .host_credit(who.account, session)
        .await
        .map_err(|error| launch_after_creation_failed(campaign, error))?
    {
        // Credit is consented only for a quote the host was shown: the request carries the price
        // version, cap and terms the page displayed, and any other quote is refused (the host
        // checks the new price and presses again). Without one the table opens and its lobby shows
        // the price for approval. The credit must also cover the cap; a retry finds it recorded.
        if let Some(seen) = &body.quote
            && (seen.session_id != ids::hex(session.as_bytes())
                || seen.price_version != quote.price_version
                || seen.hourly_micro_dollars != quote.hourly_micro_dollars
                || seen.cap_micro_dollars != quote.cap_micro_dollars
                || seen.terms_version != quote.terms_version)
        {
            return Err(super::ports::PortError::Refused(
                df_account_app::wire::Refusal::PriceChanged,
            )
            .into());
        }
        if body.quote.is_some()
            && quote.consented_at_ms.is_none()
            && quote.available_micro_dollars >= quote.cap_micro_dollars
        {
            // The consent operation belongs to the price it consents to: a retry after a
            // repricing (the old consent committed, Start did not finish) is a new command, not a
            // replay of the old one with different terms.
            let consent_operation = consent_operation(operation, session, &quote);
            state
                .ports
                .finance()
                .consent_host_credit(
                    who.account,
                    session,
                    df_account_app::wire_campaign::HostConsentRequest {
                        price_version: quote.price_version,
                        hourly_micro_dollars: quote.hourly_micro_dollars,
                        cap_micro_dollars: quote.cap_micro_dollars,
                        terms_version: quote.terms_version,
                        operation: ids::hex(consent_operation.as_bytes()),
                    },
                    consent_operation,
                )
                .await
                .map_err(|error| match error {
                    // The price changed between the check and the write: the same recovery as a
                    // stale quote, so the browser reloads the quote and the host can accept it.
                    super::ports::PortError::Because(
                        df_account_app::wire::ErrorCode::StaleForm,
                        _,
                    ) => ApiFailure::from(super::ports::PortError::Refused(
                        df_account_app::wire::Refusal::PriceChanged,
                    )),
                    other => launch_after_creation_failed(campaign, other),
                })?;
            df_observe::record_audit_line(
                "portal.host_credit_consented",
                format!(
                    "SPEND host_credit_consented session={} via=play_now",
                    ids::hex(session.as_bytes())
                ),
            );
            view = state
                .ports
                .campaigns()
                .lobby(&who, session)
                .await
                .map_err(|error| launch_after_creation_failed(campaign, error))?;
            if let Some(refreshed) = state
                .ports
                .finance()
                .host_credit(who.account, session)
                .await
                .map_err(|error| launch_after_creation_failed(campaign, error))?
            {
                quote = refreshed;
            }
        }
        view.funding_note = df_account_app::wire_campaign::FundingNote::HostCredit(quote);
        if !quote.is_fundable
            && !view
                .start_blockers
                .contains(&df_account_app::wire_campaign::StartBlocker::FundingNotReady)
        {
            view.start_blockers
                .push(df_account_app::wire_campaign::StartBlocker::FundingNotReady);
        }
    }
    df_observe::record_audit_line(
        "portal.play_now",
        format!(
            "SESSION play_now session={} status={}",
            ids::hex(session.as_bytes()),
            if view
                .start_blockers
                .contains(&df_account_app::wire_campaign::StartBlocker::FundingNotReady)
            {
                "funding_required"
            } else {
                "opened"
            }
        ),
    );
    reply(df_account_app::wire_campaign::PlayNowView {
        campaign_id: ids::hex(campaign.as_bytes()),
        lobby: view,
    })
}

pub(super) async fn campaign_settings<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
    Path(campaign): Path<String>,
) -> ApiResult<df_account_app::wire_campaign::CampaignSettingsView> {
    reply(
        state
            .ports
            .campaigns()
            .campaign_settings(&actor(&caller), ids::campaign(&campaign)?)
            .await?,
    )
}

pub(super) async fn save_campaign_settings<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(campaign): Path<String>,
    ApiBody(body): ApiBody<SaveDraftRequest>,
) -> ApiResult<df_account_app::wire_campaign::CampaignSettingsView> {
    let campaign = ids::campaign(&campaign)?;
    let view = state
        .ports
        .campaigns()
        .save_campaign_settings(&actor(&caller), campaign, body.draft)
        .await?;
    df_observe::record_audit_line(
        "portal.campaign_settings_saved",
        format!(
            "CAMPAIGN settings_changed campaign={}",
            ids::hex(campaign.as_bytes())
        ),
    );
    reply(view)
}

pub(super) async fn launcher_settings<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
    Path(campaign): Path<String>,
) -> ApiResult<df_account_app::wire_campaign::LauncherSettingsView> {
    reply(
        state
            .ports
            .campaigns()
            .launcher_settings(&actor(&caller), ids::campaign(&campaign)?)
            .await?,
    )
}

pub(super) async fn save_launcher_settings<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(campaign): Path<String>,
    ApiBody(body): ApiBody<df_account_app::wire_campaign::LauncherSettings>,
) -> ApiResult<df_account_app::wire_campaign::LauncherSettingsView> {
    let campaign = ids::campaign(&campaign)?;
    let settings = validate_launcher_settings(body)?;
    let view = state
        .ports
        .campaigns()
        .save_launcher_settings(&actor(&caller), campaign, settings)
        .await?;
    df_observe::record_audit_line(
        "portal.launcher_settings_saved",
        format!(
            "CAMPAIGN launcher_settings_changed campaign={}",
            ids::hex(campaign.as_bytes())
        ),
    );
    reply(view)
}

/// The launcher settings as kept: each line and veil trimmed, none empty, at most
/// `MAXIMUM_SAFETY_ENTRIES` of each and each at most `MAXIMUM_SAFETY_ENTRY_CHARS` characters
/// without control characters, and a humour level of 0 to `MAXIMUM_HUMOUR`.
pub(super) fn validate_launcher_settings(
    mut settings: df_account_app::wire_campaign::LauncherSettings,
) -> Result<df_account_app::wire_campaign::LauncherSettings, ApiFailure> {
    use df_account_app::{
        wire::{ApiError, Refusal},
        wire_campaign::{MAXIMUM_HUMOUR, MAXIMUM_SAFETY_ENTRIES, MAXIMUM_SAFETY_ENTRY_CHARS},
    };
    if settings.humour > MAXIMUM_HUMOUR {
        return Err(ApiError::refused(Refusal::HumourOutOfRange).into());
    }
    for entries in [&mut settings.lines, &mut settings.veils] {
        let kept: Vec<String> = entries
            .iter()
            .map(|entry| entry.trim().to_owned())
            .collect();
        if kept.len() > MAXIMUM_SAFETY_ENTRIES
            || kept.iter().any(|entry| {
                entry.is_empty()
                    || entry.chars().count() > MAXIMUM_SAFETY_ENTRY_CHARS
                    || entry.chars().any(char::is_control)
            })
        {
            return Err(ApiError::refused(Refusal::SafetyEntriesOutOfRange).into());
        }
        *entries = kept;
    }
    Ok(settings)
}

fn launch_after_creation_failed(
    campaign: df_types::CampaignId,
    error: super::ports::PortError,
) -> ApiFailure {
    // A definitive answer (the price changed, the table is running, ...) is returned as it is: it
    // is not an unknown outcome and the host acts on it.
    if matches!(
        error,
        super::ports::PortError::Refused(
            df_account_app::wire::Refusal::PriceChanged
                | df_account_app::wire::Refusal::InsufficientCredit
                | df_account_app::wire::Refusal::ConsentRequired
                | df_account_app::wire::Refusal::TableRunning
                | df_account_app::wire::Refusal::TableAlreadyOpen
                | df_account_app::wire::Refusal::TableWithdrawn
        )
    ) {
        return ApiFailure::from(error);
    }
    df_observe::record_audit_line(
        "portal.play_now_partial",
        format!(
            "SESSION play_now_partial campaign={} reason={error:?}",
            ids::hex(campaign.as_bytes())
        ),
    );
    ApiFailure::of(ErrorCode::UnknownOutcome)
}

#[cfg(test)]
mod consent_operation_tests {
    use super::*;

    fn quote(price: u8, cap: u64) -> df_account_app::wire_campaign::HostCreditView {
        df_account_app::wire_campaign::HostCreditView {
            price_version: [price; 16],
            hourly_micro_dollars: 1,
            available_micro_dollars: 1,
            cap_micro_dollars: cap,
            terms_version: 1,
            consented_at_ms: None,
            is_fundable: true,
        }
    }

    #[test]
    fn a_consent_operation_replays_for_the_same_quote_and_changes_with_the_terms_and_session() {
        let operation = df_types::OperationId::from_bytes(&[9; 16]).unwrap();
        let session = df_types::SessionId::from_bytes(&[3; 16]).unwrap();
        let other = df_types::SessionId::from_bytes(&[4; 16]).unwrap();
        let base = consent_operation(operation, session, &quote(1, 100));
        assert_eq!(base, consent_operation(operation, session, &quote(1, 100)));
        assert_ne!(base, consent_operation(operation, session, &quote(2, 100)));
        assert_ne!(base, consent_operation(operation, session, &quote(1, 200)));
        assert_ne!(base, consent_operation(operation, other, &quote(1, 100)));
        let mut repriced = quote(1, 100);
        repriced.hourly_micro_dollars = 2;
        assert_ne!(base, consent_operation(operation, session, &repriced));
    }
}
