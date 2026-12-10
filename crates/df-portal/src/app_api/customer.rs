//! The signed-in customer's endpoints: balances, credit, funding, statements and settings.
//! Every reply is a customer-safe wire type; a foreign id is `not_found`, the same as a missing
//! one. Money moves only through the finance and checkout ports, under the caller's operation id.

use axum::extract::{Path, Query, State, rejection::QueryRejection};
use serde::Deserialize;

use df_account_app::wire::InstantRange;
use df_account_app::wire::{
    Accepted, AccountStats, AllocateRequest, ApiError, AssetKind, AssetsView, ChangeEmailRequest,
    ChangePasswordRequest, CheckoutCreated, CheckoutView, CloseAccountRequest, ClosedView,
    ClosureBlocker, ClosureState, CreateCheckoutRequest, CreditOffers, DeviceKind, DeviceSession,
    EmailPreferencesRequest, ErrorCode, ExportDocumentView, ExportRequest, ExportStatus,
    ExportView, FundingView, OverviewView, PacePreset, PlaySessionsView, ProfileRequest, Refusal,
    RevokeSessionRequest, RevokedView, SetPaceRequest, SettingsView, SignInMethod, StatementFilter,
    StatementsView,
};
use df_customer::{
    AccountStatus, CloseResult, EmailChangeResult, ExportResult, PasswordChangeResult,
};
use df_customer::{
    AccountStore, DeviceLabel, DisplayNameRefusal, EmailSender, ProfileResult, Reauthentication,
    RevokeScope,
};

use super::{
    guard::{
        ApiBody, ApiFailure, ApiResult, Nothing, Reply, SameSite, SessionPost, SignedIn,
        clear_secret_cookie, reply, secret_cookie,
    },
    ids,
    ports::{
        AccountExtrasPort, AssetsPort, CampaignDirectory, CheckoutPort, FinancePort, FundingTarget,
        Ports,
    },
    state::AppApiState,
};
use crate::app_api::ports::{
    AllocationReplay, DownloadAdmission, ExportAdmission, ExportReservation, PortError, PortResult,
};
use crate::security::{ClientInfo, SESSION_COOKIE};

const ACCEPTED: Accepted = Accepted { accepted: true };

/// The customer's own checkout and funding actions need a verified address (plan 5).
fn require_verified(customer: &df_customer::Authenticated) -> Result<(), ApiFailure> {
    if customer.account.is_verified {
        Ok(())
    } else {
        Err(ApiFailure::of(ErrorCode::NotVerified))
    }
}

fn refused(refusal: Refusal) -> ApiFailure {
    ApiFailure::new(ApiError::refused(refusal))
}

pub(super) async fn overview<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
) -> ApiResult<OverviewView> {
    let view = state
        .ports
        .finance()
        .overview(caller.account.id, caller.account.is_verified)
        .await?;
    reply(view)
}

pub(super) async fn credit_offers<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(_caller): SignedIn,
) -> ApiResult<CreditOffers> {
    reply(state.ports.checkout().offers())
}

pub(super) async fn create_checkout<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<CreateCheckoutRequest>,
) -> ApiResult<CheckoutCreated> {
    require_verified(&caller)?;
    let offers = state.ports.checkout().offers();
    if !(offers.custom_minimum_cents..=offers.custom_maximum_cents).contains(&body.amount_cents) {
        return Err(refused(Refusal::AmountOutOfRange));
    }
    let operation = ids::operation(&body.operation)?;
    let created = state
        .ports
        .checkout()
        .create(
            caller.account.id,
            body.amount_cents,
            operation,
            body.method.as_deref(),
        )
        .await?;
    reply(created)
}

pub(super) async fn checkout_status<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
    Path(checkout_id): Path<String>,
) -> ApiResult<CheckoutView> {
    let checkout = ids::checkout(&checkout_id)?;
    reply(
        state
            .ports
            .checkout()
            .status(caller.account.id, checkout)
            .await?,
    )
}

async fn funding_view<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    account: df_types::AccountId,
    targets: &[FundingTarget],
) -> Result<FundingView, ApiFailure> {
    Ok(state.ports.finance().funding(account, targets).await?)
}

pub(super) async fn funding<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
) -> ApiResult<FundingView> {
    // One deadline for the whole page: the campaign lookup and the money reads share it.
    let view = tokio::time::timeout(FUNDING_DEADLINE, async {
        let targets = state
            .ports
            .campaigns()
            .funding_targets(caller.account.id)
            .await?;
        funding_view(&state, caller.account.id, &targets).await
    })
    .await
    .map_err(|_| ApiFailure::of(ErrorCode::Unavailable))??;
    reply(view)
}

/// The spending page, the campaign lookup included, answers within this or says it is unavailable.
const FUNDING_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

pub(super) async fn set_pace<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<SetPaceRequest>,
) -> ApiResult<FundingView> {
    let campaign = ids::campaign(&body.campaign_id)?;
    let operation = ids::operation(&body.operation)?;
    // The target is looked up for itself, never found in the bounded list shown on the page.
    let target = state
        .ports
        .campaigns()
        .funding_target_of_campaign(caller.account.id, campaign)
        .await?
        .ok_or_else(|| ApiFailure::of(ErrorCode::NotFound))?;
    if !target.can_choose_pace {
        return Err(ApiFailure::of(ErrorCode::Forbidden));
    }
    if (body.preset == PacePreset::Custom) != body.custom_ceiling_cents_per_hour.is_some() {
        return Err(refused(Refusal::CeilingOutOfRange));
    }
    state
        .ports
        .finance()
        .set_pace(
            caller.account.id,
            campaign,
            body.preset,
            body.custom_ceiling_cents_per_hour,
            operation,
        )
        .await?;
    audit_customer("pace_changed", caller.account.id);
    let targets = state
        .ports
        .campaigns()
        .funding_targets(caller.account.id)
        .await?;
    reply(funding_view(&state, caller.account.id, &targets).await?)
}

pub(super) async fn allocate<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<AllocateRequest>,
) -> ApiResult<FundingView> {
    require_verified(&caller)?;
    let session = ids::session(&body.session_id)?;
    let operation = ids::operation(&body.operation)?;
    if !body.consents_to_host_spending {
        return Err(refused(Refusal::ConsentRequired));
    }
    let max_allocation_cents = df_commerce::margin::clamped_balance_cap_micro_usd(
        df_commerce::margin::DEFAULT_PILOT_BALANCE_CAP_MICRO_USD,
    ) / df_commerce::margin::MICRO_USD_PER_CENT;
    if body.amount_cents == 0 || u64::from(body.amount_cents) > max_allocation_cents {
        return Err(refused(Refusal::AmountOutOfRange));
    }
    // Whether the account may add to this table is decided for the table itself, never from the
    // bounded list shown on the page.
    let eligible = state
        .ports
        .campaigns()
        .funding_target_of_session(caller.account.id, session)
        .await?
        .is_some();
    let targets = state
        .ports
        .campaigns()
        .funding_targets(caller.account.id)
        .await?;
    if !eligible {
        // The table is no longer one the account can add to (it ended, or the account left). A
        // retry of a request that already moved credit still gets its original answer: the
        // operation is looked up before the target is refused; anything else is a missing table.
        return match state
            .ports
            .finance()
            .allocation_replay(caller.account.id, session, operation, body.amount_cents)
            .await?
        {
            AllocationReplay::Same => {
                reply(funding_view(&state, caller.account.id, &targets).await?)
            }
            AllocationReplay::Different => Err(PortError::OPERATION_REUSED.into()),
            AllocationReplay::NotApplied => Err(ApiFailure::of(ErrorCode::NotFound)),
        };
    }
    state
        .ports
        .finance()
        .allocate(caller.account.id, session, body.amount_cents, operation)
        .await?;
    reply(funding_view(&state, caller.account.id, &targets).await?)
}

#[derive(Deserialize)]
pub(super) struct StatementsQuery {
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    filter: Option<String>,
    /// `from-to,from-to`: instants in milliseconds, both ends included (see `InstantRange`).
    #[serde(default)]
    ranges: Option<String>,
}

/// The most ranges one statements request may carry: a few days' worth of clock changes.
const MAXIMUM_STATEMENT_RANGES: usize = 8;

/// `None`: no `ranges` parameter, every line. `Some` of an empty list: `ranges=` with nothing in
/// it, a period with no instants (a skipped day): the answer is empty and the port is never asked.
fn parse_ranges(text: Option<&str>) -> Result<Option<Vec<InstantRange>>, ApiFailure> {
    let Some(text) = text else {
        return Ok(None);
    };
    if text.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let ranges: Vec<InstantRange> = text
        .split(',')
        .map(|pair| {
            let (from, to) = pair.split_once('-')?;
            let (from_ms, to_ms) = (from.parse().ok()?, to.parse().ok()?);
            (from_ms <= to_ms).then_some(InstantRange { from_ms, to_ms })
        })
        .collect::<Option<_>>()
        .ok_or(ApiFailure::of(ErrorCode::Invalid))?;
    if ranges.len() > MAXIMUM_STATEMENT_RANGES {
        return Err(ApiFailure::of(ErrorCode::Invalid));
    }
    Ok(Some(ranges))
}

pub(super) async fn statements<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
    query: Result<Query<StatementsQuery>, QueryRejection>,
) -> ApiResult<StatementsView> {
    let Query(query) = query.map_err(|_| ApiFailure::of(ErrorCode::Invalid))?;
    let filter = match query.filter.as_deref() {
        None | Some("all") => StatementFilter::All,
        Some("top_ups") => StatementFilter::TopUps,
        Some("spend") => StatementFilter::Spend,
        Some(_) => return Err(ApiFailure::of(ErrorCode::Invalid)),
    };
    let ranges = parse_ranges(query.ranges.as_deref())?;
    if ranges.as_ref().is_some_and(Vec::is_empty) {
        return reply(StatementsView {
            lines: Vec::new(),
            next_cursor: None,
            totals: df_account_app::wire::StatementTotals::default(),
            monthly: Vec::new(),
            per_campaign: Vec::new(),
        });
    }
    reply(
        state
            .ports
            .finance()
            .statements_filtered(
                caller.account.id,
                filter,
                ranges.as_deref().unwrap_or(&[]),
                query.cursor.as_deref(),
            )
            .await?,
    )
}

#[derive(Deserialize)]
pub(super) struct PageQuery {
    #[serde(default)]
    cursor: Option<String>,
}

pub(super) async fn play_sessions<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> ApiResult<PlaySessionsView> {
    let Query(query) = query.map_err(|_| ApiFailure::of(ErrorCode::Invalid))?;
    reply(
        state
            .ports
            .campaigns()
            .play_sessions(caller.account.id, query.cursor.as_deref())
            .await?,
    )
}

#[derive(Deserialize)]
pub(super) struct AssetsQuery {
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    campaign: Option<String>,
}

pub(super) async fn assets<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
    query: Result<Query<AssetsQuery>, QueryRejection>,
) -> ApiResult<AssetsView> {
    let Query(query) = query.map_err(|_| ApiFailure::of(ErrorCode::Invalid))?;
    let kind = match query.kind.as_deref() {
        None | Some("") => None,
        Some("portrait") => Some(AssetKind::Portrait),
        Some("scene") => Some(AssetKind::Scene),
        Some("music") => Some(AssetKind::Music),
        Some("video") => Some(AssetKind::Video),
        Some(_) => return Err(ApiFailure::of(ErrorCode::Invalid)),
    };
    reply(
        state
            .ports
            .assets()
            .list(
                caller.account.id,
                kind,
                query.campaign.as_deref().filter(|text| !text.is_empty()),
                query.cursor.as_deref(),
            )
            .await?,
    )
}

/// Dashboard stats composed server-side from finance, campaigns, play history and assets.
pub(super) async fn account_stats<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
) -> ApiResult<AccountStats> {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64);
    let mut stats = state
        .ports
        .finance()
        .account_stats(caller.account.id, now_ms)
        .await?;
    let actor = super::ports::Actor {
        account: caller.account.id,
        display_name: caller
            .account
            .display_name
            .as_ref()
            .map_or_else(String::new, |name| name.as_str().to_owned()),
        is_verified: caller.account.is_verified,
    };
    // A dependency that cannot answer fails the request: the numbers are never a partial sum
    // presented as the whole.
    let dashboard = state.ports.campaigns().dashboard(&actor).await?;
    stats.campaigns_active = dashboard
        .campaigns
        .iter()
        .filter(|card| !card.is_archived)
        .count() as u64;
    stats.campaigns_archived = dashboard
        .campaigns
        .iter()
        .filter(|card| card.is_archived)
        .count() as u64;
    // Characters are the character templates the account owns, not its campaigns; players hosted
    // are the seats of the campaigns it hosts, not of those it only joined.
    stats.characters = count_character_templates(&state, caller.account.id).await?;
    stats.players_hosted = dashboard
        .campaigns
        .iter()
        .filter(|card| card.role == df_account_app::wire_campaign::CampaignRole::Host)
        .map(|card| u64::from(card.party_size))
        .sum();
    // Page through play history with the bounded page size the port already enforces. A history
    // longer than the pages allow fails the request: a partial total is never shown as the whole.
    let mut cursor: Option<String> = None;
    let mut sessions = Vec::new();
    for _ in 0..HISTORY_PAGE_LIMIT {
        let page = state
            .ports
            .campaigns()
            .play_sessions(caller.account.id, cursor.as_deref())
            .await?;
        sessions.extend(page.sessions.iter().cloned());
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    if cursor.is_some() {
        return Err(ApiFailure::of(ErrorCode::Unavailable));
    }
    stats.play_sessions = sessions.len() as u64;
    stats.played_seconds_total = sessions.iter().map(|row| row.duration_seconds).sum();
    // "This month" is the calendar month in UTC, up to now, the month the money side counts too.
    // A session that spans a month boundary counts in each month only for the time inside it.
    let month_start_ms = utc_month_start_ms(now_ms);
    stats.played_seconds_this_month = sessions
        .iter()
        .map(|row| seconds_since(row, month_start_ms))
        .sum();
    stats.average_spend_per_table_hour_micro_dollars = stats
        .spent_at_tables_micro_dollars
        .saturating_mul(3600)
        .checked_div(stats.played_seconds_total)
        .unwrap_or(0);
    stats.assets_generated = state
        .ports
        .assets()
        .list(caller.account.id, None, None, None)
        .await?
        .total;
    reply(stats)
}

/// The seconds of a played session that fall at or after `from_ms` (a session that began before it
/// counts only the time after it).
fn seconds_since(row: &df_account_app::wire::PlaySessionRow, from_ms: u64) -> u64 {
    let end_ms = row
        .ended_at_ms
        .unwrap_or_else(|| row.started_at_ms + row.duration_seconds * 1_000);
    end_ms.saturating_sub(row.started_at_ms.max(from_ms)) / 1_000
}

/// The most pages of play history the dashboard totals read.
const HISTORY_PAGE_LIMIT: usize = 50;

/// The first millisecond of the UTC calendar month `at_ms` falls in.
fn utc_month_start_ms(at_ms: u64) -> u64 {
    // Civil date from days since the Unix epoch (Howard Hinnant's algorithm).
    let days = (at_ms / 86_400_000) as i64;
    let shifted = days + 719_468;
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day_of_month = day_of_year - (153 * month_prime + 2) / 5;
    // `days - (day_of_month)` is the day number of the first of the month (day 1 is offset 0).
    let first = days - day_of_month;
    u64::try_from(first).unwrap_or(0) * 86_400_000
}

pub(super) const fn device_kind(label: DeviceLabel) -> DeviceKind {
    match label {
        DeviceLabel::Phone => DeviceKind::Phone,
        DeviceLabel::Tablet => DeviceKind::Tablet,
        DeviceLabel::Desktop => DeviceKind::Desktop,
        DeviceLabel::Unknown => DeviceKind::Unknown,
    }
}

/// What stops the account from closing: the money side's blockers, then hosted campaigns.
pub(super) async fn closure_blockers<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    account: df_types::AccountId,
) -> Result<Vec<ClosureBlocker>, ApiFailure> {
    let mut blockers: Vec<ClosureBlocker> = state
        .ports
        .campaigns()
        .closure_blockers(account)
        .await?
        .into_iter()
        .map(|campaign_name| ClosureBlocker::HostsActiveCampaign { campaign_name })
        .collect();
    blockers.extend(state.ports.finance().closure_blockers(account).await?);
    Ok(blockers)
}

pub(super) async fn settings<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
) -> ApiResult<SettingsView> {
    let security = state.service.security_overview(&caller).await?;
    let preferences = state.ports.extras().preferences(caller.account.id).await?;
    let (export_status, _) = state
        .ports
        .extras()
        .export_status(caller.account.id)
        .await?;
    let mut sign_in_methods = Vec::new();
    if state.service.has_password_method(&caller).await? {
        sign_in_methods.push(SignInMethod::Password);
    }
    if state.service.google_is_linked(&caller).await? {
        sign_in_methods.push(SignInMethod::Google);
    }
    reply(SettingsView {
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
        sessions: security
            .sessions
            .iter()
            .map(|session| DeviceSession {
                session_id: ids::hex(session.id.as_bytes()),
                device: device_kind(session.device),
                signed_in_at_ms: session.created_at_ms,
                last_seen_at_ms: session.last_seen_at_ms,
                is_current: session.id == caller.session,
            })
            .collect(),
        closure_blockers: closure_blockers(&state, caller.account.id).await?,
        created_at_ms: caller.account.created_at_ms,
        is_verified: caller.account.is_verified,
        // Consent facts are stored at sign-up (B round 2c) but are not yet on the account
        // record the service returns; see P/request.md.
        terms_version: None,
        terms_accepted_at_ms: None,
        adult_attested_at_ms: None,
        closure_state: match caller.account.status {
            AccountStatus::Active => ClosureState::Open,
            AccountStatus::Closing | AccountStatus::Closed => ClosureState::Closing,
        },
        sign_in_methods,
        email_preferences: preferences,
        export_status,
    })
}

fn audit_customer(action: &str, account: df_types::AccountId) {
    df_observe::record_audit_line(
        "app_api.account",
        format!("ACCOUNT {action} account={}", ids::account_text(account)),
    );
}

pub(super) async fn change_email<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<ChangeEmailRequest>,
) -> ApiResult<Accepted> {
    let operation = ids::operation(&body.operation)?;
    match state
        .service
        .request_email_change(&caller, &body.password, &body.new_email, operation)
        .await?
    {
        EmailChangeResult::ConfirmationSent => {
            audit_customer("email_change_requested", caller.account.id);
            reply(ACCEPTED)
        }
        EmailChangeResult::WrongPassword => Err(refused(Refusal::WrongPassword)),
        EmailChangeResult::Refused(refusal) => Err(refused(match refusal {
            df_customer::EmailRefusal::Empty => Refusal::EmailEmpty,
            df_customer::EmailRefusal::TooLong => Refusal::EmailTooLong,
            df_customer::EmailRefusal::Malformed => Refusal::EmailMalformed,
        })),
        EmailChangeResult::SameAddress => Err(refused(Refusal::EmailMalformed)),
        EmailChangeResult::StaleForm => Err(ApiFailure::of(ErrorCode::StaleForm)),
        EmailChangeResult::ProviderManaged => Err(ApiFailure::of(ErrorCode::Unavailable)),
        EmailChangeResult::Throttled => Err(ApiFailure::of(ErrorCode::Throttled)),
    }
}

pub(super) async fn change_password<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ClientInfo(client): ClientInfo,
    ApiBody(body): ApiBody<ChangePasswordRequest>,
) -> ApiResult<df_account_app::wire::SessionView> {
    match state
        .service
        .change_password(
            &caller,
            &body.current_password,
            &body.password,
            &body.confirmation,
            client,
        )
        .await?
    {
        PasswordChangeResult::Changed(issued) => {
            audit_customer("password_changed", caller.account.id);
            let token = issued.token.text();
            let Some(fresh) = state.service.authenticate(&token).await? else {
                return Err(ApiFailure::of(ErrorCode::Unavailable));
            };
            let view = super::session::signed_in_view(&state, &fresh).await?;
            Ok(Reply::new(view).with_cookie(secret_cookie(
                SESSION_COOKIE,
                &token,
                issued.max_age_s,
                SameSite::Lax,
            )))
        }
        PasswordChangeResult::WrongPassword => Err(refused(Refusal::WrongPassword)),
        PasswordChangeResult::Mismatch => Err(refused(Refusal::PasswordMismatch)),
        PasswordChangeResult::Refused(refusal) => Err(refused(match refusal {
            df_customer::PasswordRefusal::TooShort => Refusal::PasswordTooShort,
            df_customer::PasswordRefusal::TooLong => Refusal::PasswordTooLong,
            df_customer::PasswordRefusal::MatchesEmail => Refusal::PasswordMatchesEmail,
            df_customer::PasswordRefusal::Common => Refusal::PasswordCommon,
        })),
        PasswordChangeResult::ProviderManaged => Err(ApiFailure::of(ErrorCode::Unavailable)),
        PasswordChangeResult::Throttled => Err(ApiFailure::of(ErrorCode::Throttled)),
    }
}

pub(super) async fn save_preferences<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<EmailPreferencesRequest>,
) -> ApiResult<Accepted> {
    let operation = ids::operation(&body.operation)?;
    state
        .ports
        .extras()
        .save_preferences(
            caller.account.id,
            df_account_app::wire::EmailPreferences {
                product_news: body.product_news,
                session_reminders: body.session_reminders,
                transactional_always_on: true,
            },
            operation,
        )
        .await?;
    audit_customer("email_preferences_changed", caller.account.id);
    reply(ACCEPTED)
}

/// Re-proves the person for a data action: the password-attempt limit is applied before the
/// password is checked, a wrong one counts against it, and a throttled or failed proof ends the
/// request.
async fn prove_for_data<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    caller: &df_customer::Authenticated,
    password: &str,
) -> Result<df_customer::VerifiedDataProof, ApiFailure> {
    let proof = sensitive_proof(state, caller, password).await?;
    match state.service.verify_data_proof(caller, proof).await? {
        df_customer::DataProofResult::Verified(token) => Ok(token),
        df_customer::DataProofResult::NotReauthenticated => Err(refused(Refusal::WrongPassword)),
        df_customer::DataProofResult::Throttled => Err(ApiFailure::of(ErrorCode::Throttled)),
    }
}

pub(super) async fn request_export<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<ExportRequest>,
) -> ApiResult<ExportView> {
    let operation = ids::operation(&body.operation)?;
    let extras = state.ports.extras();
    // A copy that is already asked for (a second tab, a repeat after a lost answer) is answered
    // with where it stands: nothing is spent, re-proved or recorded.
    let (status, requested_at_ms) = extras.export_status(caller.account.id).await?;
    if status != ExportStatus::NotRequested {
        return reply(ExportView {
            status,
            requested_at_ms,
        });
    }
    // The allowance and the password-attempt limit come before the password is checked.
    let quota = state.service.data_quota();
    if extras.export_allowance(caller.account.id, quota).await? == 0 {
        return Err(ApiFailure::of(ErrorCode::Throttled));
    }
    prove_for_data(&state, &caller, &body.password).await?;
    // Quota and job are decided together by the port, atomically: no job is visible before the
    // decision and nothing is left to withdraw.
    match extras
        .admit_export_request(caller.account.id, operation, quota)
        .await?
    {
        ExportAdmission::Created(job) => {
            audit_customer("export_requested", caller.account.id);
            reply(ExportView {
                status: job.status,
                requested_at_ms: job.requested_at_ms,
            })
        }
        ExportAdmission::Existing(job) => reply(ExportView {
            status: job.status,
            requested_at_ms: job.requested_at_ms,
        }),
        ExportAdmission::QuotaExhausted => Err(ApiFailure::of(ErrorCode::Throttled)),
    }
}

/// A statement line's quantity in the unit it is kept in.
fn export_quantity(
    quantity: df_account_app::wire::Quantity,
) -> Option<df_customer::ExportQuantity> {
    use df_account_app::wire::Quantity;
    let (unit, amount) = match quantity {
        Quantity::None => return None,
        Quantity::Seconds { seconds } => ("seconds", seconds),
        Quantity::AudioTenthsOfMinute { tenths } => ("audio_tenths_of_minute", tenths),
        Quantity::Images { count } => ("images", u64::from(count)),
    };
    Some(df_customer::ExportQuantity {
        unit: unit.to_owned(),
        amount,
    })
}

/// The most pages of statement lines or assets one export reads; an account past it fails the
/// export rather than delivering a silently cut copy.
use crate::app_api::ports::EXPORT_PAGE_LIMIT;

/// How many character templates the account owns, counted page by page. A count that cannot be
/// finished within the page bound fails rather than being shown as the whole.
async fn count_character_templates<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    account: df_types::AccountId,
) -> Result<u64, ApiFailure> {
    let most_pages = df_customer::MAXIMUM_SECTION_RECORDS / EXPORT_PAGE_RECORDS + 1;
    let mut counted = 0_u64;
    let mut cursor: Option<String> = None;
    for _ in 0..most_pages {
        let page = state
            .ports
            .extras()
            .character_templates(
                account,
                df_customer::ExportPageRequest {
                    cursor: cursor.as_deref(),
                    limit: EXPORT_PAGE_RECORDS,
                    max_bytes: COUNT_PAGE_BYTES,
                },
            )
            .await?;
        counted += page.records.len() as u64;
        cursor = page.next_cursor;
        if cursor.is_none() {
            return Ok(counted);
        }
    }
    Err(ApiFailure::of(ErrorCode::Unavailable))
}

/// The bytes one page may hold when records are only counted, not kept.
const COUNT_PAGE_BYTES: usize = 4 * 1024 * 1024;

/// The most records or entries one page of an extras section may hold.
const EXPORT_PAGE_RECORDS: usize = 500;

/// Reads one section page by page. Each page holds at most `EXPORT_PAGE_RECORDS` (a port that
/// returns more is refused) and a page also stops at the room the copy has left (the port is told
/// it as `max_bytes`), so a page holds at most that room plus the one record that crossed it. Every
/// record takes its real serialized size from the budget as it arrives, so a section that cannot
/// fit stops at the first record past the line: the rest of it, and the sections after it, are
/// never read.
async fn collect_pages<T, Fut>(
    budget: &mut df_customer::ExportBudget,
    size: fn(&T) -> usize,
    mut fetch: impl FnMut(Option<String>, usize) -> Fut,
) -> Result<Vec<T>, ApiFailure>
where
    Fut: std::future::Future<Output = PortResult<df_customer::ExportPage<T>>>,
{
    let most_pages = df_customer::MAXIMUM_SECTION_RECORDS / EXPORT_PAGE_RECORDS + 1;
    let mut records = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..most_pages {
        let page = fetch(cursor.take(), budget.remaining()).await?;
        // A page holds at most its limit, and a page that names a next one holds at least one
        // record (the port returns the record that cannot fit rather than nothing), so the
        // cursor always moves.
        if page.records.len() > EXPORT_PAGE_RECORDS
            || (page.records.is_empty() && page.next_cursor.is_some())
        {
            return Err(ApiFailure::of(ErrorCode::Unavailable));
        }
        for record in &page.records {
            budget
                .take(size(record))
                .map_err(|_| ApiFailure::of(ErrorCode::Unavailable))?;
        }
        records.extend(page.records);
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return Ok(records),
        }
    }
    Err(ApiFailure::of(ErrorCode::Unavailable))
}

/// A campaign whose entries spanned pages arrives once per page; this joins the pieces that follow
/// each other into one campaign again.
fn join_continued_campaigns(
    pieces: Vec<df_customer::ExportCampaignExcerpt>,
) -> Vec<df_customer::ExportCampaignExcerpt> {
    let mut campaigns: Vec<df_customer::ExportCampaignExcerpt> = Vec::new();
    for piece in pieces {
        match campaigns.last_mut() {
            Some(last) if last.campaign_id == piece.campaign_id => {
                last.entries.extend(piece.entries);
            }
            _ => campaigns.push(piece),
        }
    }
    campaigns
}

/// Everything beyond the account's own record that a complete copy carries (launch plan 13.11),
/// read through the ports that own it: characters, campaign excerpts and uploads (the extras
/// port), usage statements with their exact micro-dollar amounts (finance) and generated media
/// (media, under its own key: it is not an upload). A source that cannot be read refuses the whole
/// copy. Other people's private notes, hidden game state, credentials and operator material are not
/// in any of those reads.
///
/// The cap on the copy's size is enforced while collecting: the extras ports are read a bounded
/// page at a time and every record takes its real serialized size (escapes counted) from a budget
/// before it is kept, so a copy that cannot fit stops here, before the rest is read, allocated or
/// serialised. The final copy is checked again at its exact compact size.
async fn export_sections<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    account: df_types::AccountId,
) -> Result<df_customer::ExportSections, ApiFailure> {
    use df_customer::{ExportDirection, ExportGeneratedMedia, ExportUsageLine};
    let mut budget = df_customer::ExportBudget::new();
    let too_large = |_| ApiFailure::of(ErrorCode::Unavailable);
    let extras = state.ports.extras();
    let character_templates = collect_pages(
        &mut budget,
        df_customer::ExportCharacter::estimated_bytes,
        |cursor, max_bytes| async move {
            extras
                .character_templates(
                    account,
                    df_customer::ExportPageRequest {
                        cursor: cursor.as_deref(),
                        limit: EXPORT_PAGE_RECORDS,
                        max_bytes,
                    },
                )
                .await
        },
    )
    .await?;
    let campaign_excerpts = join_continued_campaigns(
        collect_pages(
            &mut budget,
            df_customer::ExportCampaignExcerpt::estimated_bytes,
            |cursor, max_bytes| async move {
                extras
                    .campaign_excerpts(
                        account,
                        df_customer::ExportPageRequest {
                            cursor: cursor.as_deref(),
                            limit: EXPORT_PAGE_RECORDS,
                            max_bytes,
                        },
                    )
                    .await
            },
        )
        .await?,
    );
    let uploads = collect_pages(
        &mut budget,
        df_customer::ExportUpload::estimated_bytes,
        |cursor, max_bytes| async move {
            extras
                .owned_uploads(
                    account,
                    df_customer::ExportPageRequest {
                        cursor: cursor.as_deref(),
                        limit: EXPORT_PAGE_RECORDS,
                        max_bytes,
                    },
                )
                .await
        },
    )
    .await?;
    let mut usage_statements = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..EXPORT_PAGE_LIMIT {
        let page = state
            .ports
            .finance()
            .statements_filtered(account, StatementFilter::All, &[], cursor.as_deref())
            .await?;
        for line in page.lines {
            let is_charge = line.direction == df_account_app::wire::Direction::Charge;
            let cents = if is_charge {
                line.amount_micro_dollars
                    .div_ceil(df_account_app::money::MICRO_DOLLARS_PER_CENT)
            } else {
                line.amount_micro_dollars / df_account_app::money::MICRO_DOLLARS_PER_CENT
            };
            let record = ExportUsageLine {
                reference: line.line_id,
                at_ms: line.at_ms,
                what: df_account_app::copy::category_name(line.category).to_owned(),
                campaign: line.campaign_name,
                direction: if is_charge {
                    ExportDirection::Charge
                } else {
                    ExportDirection::Credit
                },
                amount_micro_dollars: line.amount_micro_dollars,
                amount_usd_shown: df_account_app::money::plain_dollars(cents, is_charge),
                quantity: export_quantity(line.quantity),
                status: df_account_app::copy::line_status(line.status).to_owned(),
            };
            budget.take(record.estimated_bytes()).map_err(too_large)?;
            usage_statements.push(record);
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    if cursor.is_some() {
        return Err(ApiFailure::of(ErrorCode::Unavailable));
    }
    let mut generated_media = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..EXPORT_PAGE_LIMIT {
        let page = state
            .ports
            .assets()
            .list(account, None, None, cursor.as_deref())
            .await?;
        for asset in page.assets {
            let record = ExportGeneratedMedia {
                asset_id: asset.asset_id,
                kind: df_account_app::copy::asset_kind_name(asset.kind).to_owned(),
                campaign: asset.campaign_name,
                created_at_ms: asset.created_at_ms,
                size_bytes: asset.size_bytes,
            };
            budget.take(record.estimated_bytes()).map_err(too_large)?;
            generated_media.push(record);
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    if cursor.is_some() {
        return Err(ApiFailure::of(ErrorCode::Unavailable));
    }
    Ok(df_customer::ExportSections {
        character_templates,
        campaign_excerpts,
        usage_statements,
        uploads,
        generated_media,
    })
}

/// A download slot this request spent, given back unless the copy was prepared. The slot stays held
/// by the guard until the give-back has finished, so a request cancelled in the middle of giving it
/// back still gives it back, from an owned task of the app (`TableTasks`), not a detached one.
struct DownloadReservation<P: Ports> {
    ports: std::sync::Arc<P>,
    tasks: std::sync::Arc<crate::app_api::state::TableTasks>,
    account: df_types::AccountId,
    reservation: Option<ExportReservation>,
}

impl<P: Ports> DownloadReservation<P> {
    /// The copy was delivered (the port has confirmed it): the slot is spent for good. The
    /// response may still be lost on its way; the customer asks again under the same operation id
    /// and is served again without spending, even with no allowance left.
    fn disarm(mut self) {
        self.reservation = None;
    }

    /// The copy could not be prepared: give the slot back now. If that fails the reservation stays
    /// unconfirmed at the port, which gives the slot back itself once it is past
    /// `EXPORT_BUILD_DEADLINE_MS` (the next admission for the account); the audit line says so.
    async fn release(mut self) {
        let Some(reservation) = self.reservation.as_ref() else {
            return;
        };
        if self
            .ports
            .extras()
            .release_export_download(self.account, reservation)
            .await
            .is_err()
        {
            audit_customer("export_release_failed", self.account);
        }
        self.reservation = None;
    }
}

impl<P: Ports> Drop for DownloadReservation<P> {
    fn drop(&mut self) {
        let Some(reservation) = self.reservation.take() else {
            return;
        };
        let (ports, account) = (self.ports.clone(), self.account);
        // If the owned task cannot be admitted, the reservation stays unconfirmed at the port and
        // is given back there once it is past `EXPORT_BUILD_DEADLINE_MS`.
        let given_back = self.tasks.spawn(async move {
            if ports
                .extras()
                .release_export_download(account, &reservation)
                .await
                .is_err()
            {
                audit_customer("export_release_failed", account);
            }
        });
        if given_back.is_err() {
            audit_customer("export_release_failed", account);
        }
    }
}

/// The copy of the account's data that was asked for and is ready: the account's record plus every
/// section, so a copy that cannot be completed fails instead of arriving looking whole. The order
/// bounds the work. The allowance and the password-attempt limit come first, then the password;
/// then the data action is reserved atomically at the port under the request's operation id, and
/// only an admitted request reads records (so concurrent requests cannot each scan before the
/// quota decides). The same operation id asked again (the answer was lost, or the request was
/// cancelled after the copy was prepared) is served from the same reservation without spending
/// another slot, a bounded number of times: a repeat counts only when its copy is delivered, so
/// repeats that fail never use up the recovery. A request for an operation id that is still being
/// prepared answers `busy`, even with no allowance left. A copy is delivered only after the port
/// confirmed its reservation; a reservation the port has given back as abandoned (past
/// `EXPORT_BUILD_DEADLINE_MS`) cannot be confirmed, so a late copy is never delivered without its
/// slot. If the copy cannot be prepared after a new slot was taken (a source, validation, the
/// size, the audit write) or the request is cancelled before it was prepared, that reservation,
/// and only it, is given back, so a customer never loses a slot without receiving a file and a
/// late failure never returns someone else's slot.
pub(super) async fn download_export<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ClientInfo(client): ClientInfo,
    ApiBody(body): ApiBody<ExportRequest>,
) -> ApiResult<ExportDocumentView> {
    let operation = ids::operation(&body.operation)?;
    let extras = state.ports.extras();
    let account = caller.account.id;
    let (status, _) = extras.export_status(account).await?;
    if status != ExportStatus::Ready {
        return Err(ApiFailure::of(ErrorCode::NotFound));
    }
    let quota = state.service.data_quota();
    // A repeat of a held download (delivered, or still being prepared) spends nothing, so it
    // reaches admission with no allowance left: to be served again, or told it is in progress.
    if extras.export_allowance(account, quota).await? == 0
        && !extras.export_download_held(account, operation).await?
    {
        return Err(ApiFailure::of(ErrorCode::Throttled));
    }
    let token = prove_for_data(&state, &caller, &body.password).await?;
    // The reservation to confirm on delivery, and the slot this request spent (none for a repeat).
    let (delivery, reservation) = match extras
        .admit_export_download(account, operation, quota)
        .await?
    {
        DownloadAdmission::Reserved(reservation) => (reservation.clone(), Some(reservation)),
        DownloadAdmission::Replayed(reservation) => (reservation, None),
        // The first request for this operation is still preparing its copy: this one builds
        // nothing, so there is never a second copy whose slot the first could give back.
        DownloadAdmission::InProgress => return Err(ApiFailure::of(ErrorCode::Busy)),
        DownloadAdmission::QuotaExhausted => return Err(ApiFailure::of(ErrorCode::Throttled)),
    };
    let guard = DownloadReservation {
        ports: state.ports.clone(),
        tasks: state.table_tasks.clone(),
        account,
        reservation,
    };
    let built = async {
        let sections = export_sections(&state, account).await?;
        match state
            .service
            .export_with_sections(token, client, sections)
            .await?
        {
            ExportResult::Document(document) => Ok(document),
            ExportResult::NotReauthenticated => Err(refused(Refusal::WrongPassword)),
            ExportResult::Throttled => Err(ApiFailure::of(ErrorCode::Throttled)),
        }
    }
    .await;
    match built {
        Ok(document) => {
            // Deliver only what the port has recorded as delivered (a repeat is counted there): if
            // that cannot be recorded nothing is delivered, and the guard gives back a slot this
            // request spent. A reservation the port gave back as abandoned is `NotFound`: its slot
            // is free again, and trying again under the same operation id reserves anew.
            if let Err(error) = extras.confirm_export_download(account, &delivery).await {
                guard.release().await;
                return Err(match error {
                    PortError::NotFound => ApiFailure::of(ErrorCode::Unavailable),
                    other => other.into(),
                });
            }
            guard.disarm();
            audit_customer("export_downloaded", account);
            reply(ExportDocumentView {
                filename: "dungeonflux-account-data.json".to_owned(),
                document,
            })
        }
        Err(failure) => {
            guard.release().await;
            Err(failure)
        }
    }
}

pub(super) async fn revoke_session<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ClientInfo(client): ClientInfo,
    ApiBody(body): ApiBody<RevokeSessionRequest>,
) -> ApiResult<RevokedView> {
    let target = df_types::WebSessionId::from_hex(&body.session_id)
        .map_err(|_| ApiFailure::of(ErrorCode::NotFound))?;
    if target == caller.session {
        // Signing out this device ends the current session.
        state.service.logout(&caller, client).await?;
        audit_customer("session_revoked", caller.account.id);
        return reply(RevokedView { revoked: 1 });
    }
    let revoked = state
        .service
        .revoke_sessions(&caller, RevokeScope::One(target), client)
        .await?;
    if revoked == 0 {
        return Err(ApiFailure::of(ErrorCode::NotFound));
    }
    audit_customer("session_revoked", caller.account.id);
    reply(RevokedView { revoked })
}

pub(super) async fn revoke_all_sessions<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ClientInfo(client): ClientInfo,
    ApiBody(_nothing): ApiBody<Nothing>,
) -> ApiResult<RevokedView> {
    let revoked = state
        .service
        .revoke_sessions(&caller, RevokeScope::All, client)
        .await?;
    audit_customer("sessions_revoked_all", caller.account.id);
    reply(RevokedView { revoked })
}

pub(super) async fn save_profile<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<ProfileRequest>,
) -> ApiResult<Accepted> {
    ids::operation(&body.operation)?;
    match state
        .service
        .update_profile(&caller, &body.display_name)
        .await?
    {
        ProfileResult::Saved => {
            audit_customer("display_name_changed", caller.account.id);
            reply(ACCEPTED)
        }
        ProfileResult::Refused(DisplayNameRefusal::TooLong) => {
            Err(refused(Refusal::DisplayNameTooLong))
        }
        ProfileResult::Refused(DisplayNameRefusal::ControlCharacter) => {
            Err(refused(Refusal::DisplayNameControlCharacter))
        }
        ProfileResult::Throttled => Err(ApiFailure::of(ErrorCode::Throttled)),
    }
}

pub(super) async fn revoke_other_sessions<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ClientInfo(client): ClientInfo,
    ApiBody(_nothing): ApiBody<Nothing>,
) -> ApiResult<RevokedView> {
    let revoked = state
        .service
        .revoke_sessions(&caller, RevokeScope::AllExcept(caller.session), client)
        .await?;
    reply(RevokedView { revoked })
}

/// Closes the account after the password is re-entered. Blockers are checked first, so a
/// refused closure changes nothing.
pub(super) async fn close_account<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<CloseAccountRequest>,
) -> ApiResult<ClosedView> {
    ids::operation(&body.operation)?;
    if !closure_blockers(&state, caller.account.id)
        .await?
        .is_empty()
    {
        return Err(ApiFailure::of(ErrorCode::Invalid));
    }
    let proof = sensitive_proof(&state, &caller, &body.password).await?;
    match state.service.close(&caller, proof).await? {
        CloseResult::Closed { delete_after_ms } => Ok(Reply::new(ClosedView { delete_after_ms })
            .with_cookie(clear_secret_cookie(SESSION_COOKIE, SameSite::Lax))),
        CloseResult::Blocked(_) => Err(ApiFailure::of(ErrorCode::Invalid)),
        CloseResult::NotReauthenticated => Err(refused(Refusal::WrongPassword)),
        CloseResult::Throttled => Err(ApiFailure::of(ErrorCode::Throttled)),
    }
}

async fn sensitive_proof<'a, S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    caller: &df_customer::Authenticated,
    password: &'a str,
) -> Result<Reauthentication<'a>, ApiFailure> {
    if password.is_empty() && state.service.google_is_linked(caller).await? {
        if !state.service.has_fresh_google_proof(caller).await? {
            return Err(refused(Refusal::ReauthenticationRequired));
        }
        return Ok(Reauthentication::RecentSignIn);
    }
    Ok(Reauthentication::Password(password))
}

#[cfg(test)]
mod month_tests {
    use super::{seconds_since, utc_month_start_ms};
    use df_account_app::wire::PlaySessionRow;

    fn session(
        started_at_ms: u64,
        ended_at_ms: Option<u64>,
        duration_seconds: u64,
    ) -> PlaySessionRow {
        PlaySessionRow {
            session_id: String::new(),
            campaign_id: String::new(),
            campaign_name: String::new(),
            started_at_ms,
            ended_at_ms,
            duration_seconds,
            players: 1,
            spent_micro_dollars: 0,
        }
    }

    #[test]
    fn a_session_across_a_month_boundary_counts_only_its_time_in_each_month() {
        // 23:00 on 30 November to 01:00 on 1 December 2026, UTC: an hour in each month.
        let december = 1_796_083_200_000;
        let row = session(december - 3_600_000, Some(december + 3_600_000), 7_200);
        assert_eq!(seconds_since(&row, december), 3_600);
        assert_eq!(seconds_since(&row, utc_month_start_ms(december - 1)), 7_200);
        // One that is still running counts up to its recorded length.
        let running = session(december - 1_800_000, None, 3_600);
        assert_eq!(seconds_since(&running, december), 1_800);
        // A session wholly before the month counts nothing.
        let old = session(december - 10_000_000, Some(december - 5_000_000), 5_000);
        assert_eq!(seconds_since(&old, december), 0);
    }

    #[test]
    fn a_month_starts_at_midnight_utc_on_its_first_day() {
        // 2026-11-30T23:59:59.999Z and 2026-12-01T00:00:00Z.
        assert_eq!(utc_month_start_ms(1_796_083_199_999), 1_793_491_200_000);
        assert_eq!(utc_month_start_ms(1_796_083_200_000), 1_796_083_200_000);
        // The leap day: 2028-02-29T12:00:00Z is in the month starting 2028-02-01.
        assert_eq!(utc_month_start_ms(1_835_438_400_000), 1_832_976_000_000);
        assert_eq!(utc_month_start_ms(0), 0);
    }
}
