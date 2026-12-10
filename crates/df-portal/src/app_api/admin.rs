//! The operator console's endpoints. Every route re-checks, on every request, that the caller
//! holds a current grant with the second factor and the capability the route needs; payer, host
//! or owner never imply one. A mutation also needs a reason of 1 to 500 characters and writes an
//! audit entry keyed by its operation id. A customer never reaches the operator types.

use axum::extract::{Path, Query, State, rejection::QueryRejection};
use serde::Deserialize;

use df_account_app::{
    api::ProviderSwitch,
    wire::{
        AccountReviewView, ActionOutcome, AdminAccountDetail, AdminAccountRow, AdminActionRequest,
        AdminActionView, AdminAssetHoldRequest, AdminChildDeletionRequest, AdminHolderRequest,
        AdminProfileResetRequest, AdminRecordEraseRequest, AdminResendRequest,
        AdminRevokeSessionRequest, AdminSummary, AdminUnsuspendRequest, ApiError, AssetKind,
        AuditAction, AuditRow, ClosureState, DeviceSession, DisputeRow, EmailPreferences,
        ErrorCode, GoodwillCreditRequest, HolderCheck, MAXIMUM_REASON_CHARS, OperatorCapability,
        ProviderRow, ReasonRequest, ReconciliationView, RefundRequest, Refusal, ResendLink,
        ReviewDecision, ReviewDecisionRequest, ReviewItem, SignInMethod, Standing,
        SuspensionRecordLookup, SuspensionRecordView, SuspensionView, TableAction,
        TableActionRequest, TableDetailView, TableHealth, TableListView,
    },
};
use df_customer::operator_contract::{
    OperatorAuditAction, OperatorAuditId, OperatorAuditOutcome, OperatorAuditTarget,
    OperatorCapability as Power, OperatorReason, OperatorTargetReference,
};
use df_customer::staff::StaffCaller;
use df_customer::staff_actions::StaffActionRequest;
use df_customer::{
    AccountStatus, AccountStore, Authenticated, EmailSender, RecentAccount, ServiceError,
    StaffLink, StaffResend, SuspendOutcome, UnsuspendOutcome,
};
use df_types::{AccountId, OperationId};

use super::{
    guard::{ApiBody, ApiFailure, ApiResult, SessionPost, SignedIn, reply},
    ids,
    ports::{
        AccountExtrasPort, AccountReviewSearch, ActionAdmission, AssetsPort, AuditAppendOutcome,
        AuditEntry, CampaignDirectory, FinancePort, OperatorAct, OperatorDirectory, OperatorTables,
        PortError, Ports, ReviewQueue,
    },
    state::AppApiState,
};

/// An operator who passed every check for one route.
struct Operator {
    account: AccountId,
    /// The session the staff checks bind to.
    caller: StaffCaller,
    label: String,
    /// Everything the operator's grant allows (some routes vary on a second capability).
    capabilities: Vec<OperatorCapability>,
}

/// Maximum single goodwill credit in cents: the closed-loop pilot balance cap ($500, < $2,000).
const MAX_GOODWILL_CREDIT_CENTS: u32 =
    (df_commerce::margin::DEFAULT_PILOT_BALANCE_CAP_MICRO_USD / 10_000) as u32;

fn refused(refusal: Refusal) -> ApiFailure {
    ApiFailure::new(ApiError::refused(refusal))
}

fn self_target_forbidden() -> ApiFailure {
    ApiFailure::new(ApiError {
        code: ErrorCode::Forbidden,
        refusal: Some(Refusal::StaffActionOnSelf),
        reason: None,
    })
}

fn audit_failure(error: PortError) -> ApiFailure {
    match error {
        PortError::Because(ErrorCode::StaleForm, _)
        | PortError::Forbidden
        | PortError::Refused(_) => error.into(),
        _ => ApiFailure::of(ErrorCode::UnknownOutcome),
    }
}

/// Forbidden unless the caller holds a grant, passed the second factor and has `capability`.
async fn operator<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    caller: &Authenticated,
    capability: OperatorCapability,
) -> Result<Operator, ApiFailure> {
    let grant = state
        .ports
        .operators()
        .grant(super::staff::staff_caller(caller))
        .await?
        .filter(|grant| grant.has_second_factor && grant.capabilities.contains(&capability))
        .ok_or_else(|| ApiFailure::of(ErrorCode::Forbidden))?;
    Ok(Operator {
        account: caller.account.id,
        caller: super::staff::staff_caller(caller),
        label: caller
            .account
            .email
            .as_ref()
            .map_or_else(String::new, |email| email.masked()),
        capabilities: grant.capabilities,
    })
}

/// The reason an operator gives: 1 to 500 characters once trimmed.
fn reason_of(text: &str) -> Result<String, ApiFailure> {
    let reason = text.trim();
    if reason.is_empty() {
        return Err(refused(Refusal::ReasonRequired));
    }
    if reason.chars().count() > MAXIMUM_REASON_CHARS {
        return Err(refused(Refusal::ReasonTooLong));
    }
    Ok(reason.to_owned())
}

fn act_of(operator: &Operator, reason: &str, operation: OperationId) -> OperatorAct {
    OperatorAct {
        operator: operator.account,
        reason: reason.to_owned(),
        operation,
    }
}

/// Records the audit entry of a mutation that already happened. A failure here is reported as
/// an unknown outcome: the action stands, and the operator must look before repeating it.
async fn audited<S: AccountStore, M: EmailSender, P: Ports>(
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

pub(super) async fn summary<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
) -> ApiResult<AdminSummary> {
    operator(&state, &caller, OperatorCapability::SupportInspect).await?;
    let accounts = state.service.dev_summary().await?;
    let finance = state.ports.finance().operator_summary().await?;
    let review_pending = state.ports.review().pending().await?.len() as u64;
    reply(AdminSummary {
        accounts: accounts.active + accounts.closing + accounts.closed,
        verified_accounts: accounts.verified,
        customer_liability_micro_dollars: finance.customer_liability_micro_dollars,
        open_disputes: finance.open_disputes,
        reconciliation_differences: finance.reconciliation_differences,
        providers_degraded: finance.providers_degraded,
        review_pending,
    })
}

const fn standing_of(status: AccountStatus, is_suspended: bool) -> Standing {
    match status {
        AccountStatus::Active if is_suspended => Standing::Suspended,
        AccountStatus::Active => Standing::Active,
        AccountStatus::Closing | AccountStatus::Closed => Standing::Closing,
    }
}

/// An outside owner's id (a dispute, provider or review item) as an audit target.
fn reference(id: &str) -> Result<OperatorAuditTarget, ApiFailure> {
    OperatorTargetReference::parse(id)
        .map(OperatorAuditTarget::Content)
        .map_err(|_| ApiFailure::of(ErrorCode::NotFound))
}

/// A billing read for the console: its value, or `None` (and `missing` set) when finance answers
/// unavailable, so the account part still shows and the page says billing data is unavailable
/// (`planning/admin-controls.md` section 3). Any other error stands.
fn billing<T>(
    read: Result<T, super::ports::PortError>,
    missing: &mut bool,
) -> Result<Option<T>, ApiFailure> {
    match read {
        Ok(value) => Ok(Some(value)),
        Err(super::ports::PortError::Unavailable) => {
            *missing = true;
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

async fn account_row<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    recent: &RecentAccount,
) -> Result<AdminAccountRow, ApiFailure> {
    let mut billing_unavailable = false;
    let (topups, spend, last_activity) = billing(
        state
            .ports
            .finance()
            .operator_account_totals(recent.id)
            .await,
        &mut billing_unavailable,
    )?
    .unwrap_or((0, 0, None));
    let balance = billing(
        state.ports.finance().operator_balance(recent.id).await,
        &mut billing_unavailable,
    )?
    .unwrap_or(0);
    let targets = state
        .ports
        .campaigns()
        .funding_targets(recent.id)
        .await
        .unwrap_or_default();
    Ok(AdminAccountRow {
        account_id: ids::account_text(recent.id),
        email_masked: recent
            .email
            .as_ref()
            .map_or_else(|| "closed".to_owned(), |email| email.masked()),
        display_name: None,
        is_verified: recent.is_verified,
        standing: standing_of(recent.status, recent.is_suspended),
        balance_micro_dollars: balance,
        last_activity_at_ms: last_activity,
        lifetime_topups_micro_dollars: topups,
        lifetime_spend_micro_dollars: spend,
        campaign_names: targets.iter().map(|target| target.name.clone()).collect(),
        billing_unavailable,
    })
}

#[derive(Deserialize)]
pub(super) struct AccountsQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    standing: Option<String>,
    #[serde(default)]
    verified: Option<String>,
    #[serde(default)]
    has_balance: Option<String>,
    #[serde(default)]
    sort: Option<String>,
}

/// TODO(B): the account store has no exact-match lookup yet, so search covers the most recent
/// accounts the development summary lists. B's `OperatorDirectory` replaces it.
pub(super) async fn accounts<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
    query: Result<Query<AccountsQuery>, QueryRejection>,
) -> ApiResult<Vec<AdminAccountRow>> {
    operator(&state, &caller, OperatorCapability::SupportInspect).await?;
    let Query(query) = query.map_err(|_| ApiFailure::of(ErrorCode::Invalid))?;
    let needle = query.q.trim().to_ascii_lowercase();
    let summary = state.service.dev_summary().await?;
    let mut rows = Vec::new();
    for recent in &summary.recent {
        let row = account_row(&state, recent).await?;
        let is_match = needle.is_empty()
            || row.account_id == needle
            || recent
                .email
                .as_ref()
                .is_some_and(|email| email.normalized().contains(&needle))
            || row
                .campaign_names
                .iter()
                .any(|name| name.to_ascii_lowercase().contains(&needle));
        let standing_ok = match query.standing.as_deref() {
            None | Some("") => true,
            Some("active") => row.standing == Standing::Active,
            Some("restricted") => row.standing == Standing::Restricted,
            Some("closing") => row.standing == Standing::Closing,
            Some("suspended") => row.standing == Standing::Suspended,
            Some(_) => return Err(ApiFailure::of(ErrorCode::Invalid)),
        };
        let verified_ok = match query.verified.as_deref() {
            None | Some("") => true,
            Some("yes" | "true") => row.is_verified,
            Some("no" | "false") => !row.is_verified,
            Some(_) => return Err(ApiFailure::of(ErrorCode::Invalid)),
        };
        let balance_ok = match query.has_balance.as_deref() {
            None | Some("") => true,
            Some("yes" | "true") => row.balance_micro_dollars > 0,
            Some("no" | "false") => row.balance_micro_dollars == 0,
            Some(_) => return Err(ApiFailure::of(ErrorCode::Invalid)),
        };
        if is_match && standing_ok && verified_ok && balance_ok {
            rows.push(row);
        }
    }
    match query.sort.as_deref() {
        None | Some("") | Some("last_activity") => {
            rows.sort_by_key(|row| std::cmp::Reverse(row.last_activity_at_ms));
        }
        Some("balance") => rows.sort_by_key(|row| std::cmp::Reverse(row.balance_micro_dollars)),
        Some("lifetime_topups") => {
            rows.sort_by_key(|row| std::cmp::Reverse(row.lifetime_topups_micro_dollars));
        }
        Some("lifetime_spend") => {
            rows.sort_by_key(|row| std::cmp::Reverse(row.lifetime_spend_micro_dollars));
        }
        Some(_) => return Err(ApiFailure::of(ErrorCode::Invalid)),
    }
    rows.truncate(100);
    reply(rows)
}

pub(super) async fn account<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
    Path(account_id): Path<String>,
) -> ApiResult<AdminAccountDetail> {
    let operator = operator(&state, &caller, OperatorCapability::SupportInspect).await?;
    let id = ids::account(&account_id)?;
    // Any account by its exact id, not only the recent ones the list shows.
    let record = state
        .service
        .account_for_staff(id)
        .await?
        .ok_or_else(|| ApiFailure::of(ErrorCode::NotFound))?;
    let sessions = state.service.staff_sessions(id).await?;
    let recent = &RecentAccount {
        id: record.id,
        email: record.email.clone(),
        status: record.status,
        is_verified: record.is_verified,
        active_sessions: sessions.len() as u64,
        last_event: None,
        is_suspended: record.is_suspended,
    };
    let row = account_row(&state, recent).await?;
    let mut billing_unavailable = row.billing_unavailable;
    let (ledger, refundable_lots) = billing(
        state.ports.finance().operator_ledger(id).await,
        &mut billing_unavailable,
    )?
    .unwrap_or_default();
    let suspension = match state.service.staff_suspension(id).await? {
        Some(open) => {
            let by = state
                .service
                .account_for_staff(open.suspended_by)
                .await?
                .and_then(|staff| staff.email)
                .map_or_else(|| "closed account".to_owned(), |email| email.masked());
            Some(SuspensionView {
                operation: ids::hex(open.operation.as_bytes()),
                suspended_at_ms: open.suspended_at_ms,
                suspended_by: by,
                reason: state.ports.operators().reason(open.operation).await?,
            })
        }
        None => None,
    };
    // The full email only with `EmailReveal`, and only once its read is audited: a view whose
    // audit cannot be written is refused, never shown.
    let reveals_email = operator
        .capabilities
        .contains(&OperatorCapability::EmailReveal);
    if reveals_email {
        let operation = state.service.new_operation()?;
        state
            .ports
            .operators()
            .append_audit(AuditEntry {
                operator_label: operator.label.clone(),
                caller: operator.caller,
                action: AuditAction::EmailViewed,
                target: OperatorAuditTarget::Account(id),
                reason: "account detail viewed".to_owned(),
                operation,
            })
            .await?;
    }
    let overview = billing(
        state.ports.finance().overview(id, recent.is_verified).await,
        &mut billing_unavailable,
    )?;
    let targets = state
        .ports
        .campaigns()
        .funding_targets(id)
        .await
        .unwrap_or_default();
    let funding = billing(
        state.ports.finance().funding(id, &targets).await,
        &mut billing_unavailable,
    )?;
    let play = state
        .ports
        .campaigns()
        .play_sessions(id, None)
        .await
        .unwrap_or(df_account_app::wire::PlaySessionsView {
            sessions: Vec::new(),
            next_cursor: None,
        });
    let assets = state
        .ports
        .assets()
        .list(id, None, None, None)
        .await
        .unwrap_or(df_account_app::wire::AssetsView {
            assets: Vec::new(),
            next_cursor: None,
            total: 0,
        });
    let statements = billing(
        state
            .ports
            .finance()
            .statements_filtered(id, df_account_app::wire::StatementFilter::All, &[], None)
            .await,
        &mut billing_unavailable,
    )?;
    // The account's audit rows (with their reasons) only for staff who may read the audit log.
    let account_audit: Vec<AuditRow> = if operator
        .capabilities
        .contains(&OperatorCapability::AuditInspect)
    {
        state
            .ports
            .operators()
            .audit()
            .await?
            .into_iter()
            .filter(|row| row.target.contains(&account_id))
            .collect()
    } else {
        Vec::new()
    };
    let disputes: Vec<df_account_app::wire::DisputeRow> = billing(
        state.ports.finance().disputes().await,
        &mut billing_unavailable,
    )?
    .unwrap_or_default()
    .into_iter()
    .filter(|dispute| dispute.account_id == account_id)
    .collect();
    reply(AdminAccountDetail {
        account: row,
        ledger,
        refundable_lots,
        email: recent.email.as_ref().map(|email| {
            if reveals_email {
                email.display().to_owned()
            } else {
                email.masked()
            }
        }),
        created_at_ms: record.created_at_ms,
        terms_version: None,
        terms_accepted_at_ms: None,
        adult_attested_at_ms: None,
        closure_state: match recent.status {
            AccountStatus::Active => ClosureState::Open,
            AccountStatus::Closing | AccountStatus::Closed => ClosureState::Closing,
        },
        sign_in_methods: vec![SignInMethod::Password],
        sessions: sessions
            .iter()
            .map(|session| DeviceSession {
                session_id: ids::hex(session.id.as_bytes()),
                device: super::customer::device_kind(session.device),
                signed_in_at_ms: session.created_at_ms,
                last_seen_at_ms: session.last_seen_at_ms,
                is_current: false,
            })
            .collect(),
        play_sessions: play.sessions,
        assets: assets.assets,
        balance: overview.map(|overview| overview.balance),
        campaign_funding: funding.map(|funding| funding.campaigns).unwrap_or_default(),
        disputes,
        audit: account_audit,
        delete_after_ms: record.delete_after_ms,
        signup_flagged_at_ms: state
            .service
            .staff_signup_flag(id)
            .await?
            .map(|flag| flag.flagged_at_ms),
        closure_blockers: billing(
            super::customer::closure_blockers(&state, id)
                .await
                .map_err(|_| super::ports::PortError::Unavailable),
            &mut billing_unavailable,
        )?
        .unwrap_or_default(),
        statement_totals: statements
            .as_ref()
            .map(|statements| statements.totals)
            .unwrap_or_default(),
        monthly: statements
            .map(|statements| statements.monthly)
            .unwrap_or_default(),
        suspension,
        billing_unavailable,
    })
}

/// What a staff action's effect did (`planning/admin-controls.md` section 3, step 4).
enum Effect {
    Applied(ActionOutcome),
    /// Nothing changed; recorded as refused.
    Refused(ApiFailure),
}

/// What an effect acts on: the target, the operation id, who acts, and whether an earlier
/// attempt of this operation was admitted and did not finish (its effect may have applied).
#[derive(Clone, Copy)]
struct ActionScope {
    target: AccountId,
    operation: OperationId,
    by: AccountId,
    is_retry: bool,
}

/// One staff action as the request gave it.
struct ActionSpec<'a> {
    /// What the console checks the grant for, and the store's name for it.
    capability: (OperatorCapability, Power),
    action: OperatorAuditAction,
    account_id: &'a str,
    operation: &'a str,
    reason: &'a str,
    /// `None` for re-send links (no code step).
    code: Option<&'a str>,
    /// The request's other fields, fixed-encoded for the replay fingerprint.
    inputs: Vec<u8>,
    /// A reverse: the row it reverses (`planning/admin-controls.md` section 13).
    reverses: Option<OperatorAuditId>,
}

/// Runs one staff action: admission (replay, refusals, the fresh code), the effect through its
/// owner, then the proof consumed and the audit row and reason written together. An effect whose
/// outcome is unknown is recorded as unknown, which is final.
async fn staff_action<S: AccountStore, M: EmailSender, P: Ports, F, Fut>(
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

pub(super) async fn suspend<S: AccountStore, M: EmailSender, P: Ports>(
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

pub(super) async fn unsuspend<S: AccountStore, M: EmailSender, P: Ports>(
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

pub(super) async fn sign_out_everywhere<S: AccountStore, M: EmailSender, P: Ports>(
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

pub(super) async fn resend_link<S: AccountStore, M: EmailSender, P: Ports>(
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

pub(super) async fn revoke_account_session<S: AccountStore, M: EmailSender, P: Ports>(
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
    caller: df_customer::Authenticated,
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
                Err(super::ports::PortError::UnknownOutcome) => Err(ServiceError::Unknown),
                Err(super::ports::PortError::Unavailable) => Err(ServiceError::Unavailable),
                Err(error) => Ok(Effect::Refused(error.into())),
            }
        },
    )
    .await
}

pub(super) async fn hold_asset<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path((account_id, asset_id)): Path<(String, String)>,
    ApiBody(body): ApiBody<AdminAssetHoldRequest>,
) -> ApiResult<AdminActionView> {
    set_asset_hold(state, caller, account_id, asset_id, body, true).await
}

pub(super) async fn release_asset<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path((account_id, asset_id)): Path<(String, String)>,
    ApiBody(body): ApiBody<AdminAssetHoldRequest>,
) -> ApiResult<AdminActionView> {
    set_asset_hold(state, caller, account_id, asset_id, body, false).await
}

pub(super) async fn refund<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<RefundRequest>,
) -> ApiResult<AdminActionView> {
    let operator = operator(&state, &caller, OperatorCapability::Refund).await?;
    let reason = reason_of(&body.reason)?;
    let account = ids::account(&body.account_id)?;
    if account == operator.account {
        return Err(self_target_forbidden());
    }
    let operation = ids::operation(&body.operation)?;
    if body.amount_cents == 0 {
        return Err(refused(Refusal::AmountOutOfRange));
    }
    let outcome = state
        .ports
        .finance()
        .refund(
            act_of(&operator, &reason, operation),
            account,
            &body.lot_id,
            body.amount_cents,
        )
        .await?;
    audited(
        &state,
        &operator,
        AuditAction::Refund,
        OperatorAuditTarget::Account(account),
        reason,
        operation,
        outcome,
    )
    .await
}

pub(super) async fn goodwill_credit<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<GoodwillCreditRequest>,
) -> ApiResult<AdminActionView> {
    let operator = operator(&state, &caller, OperatorCapability::GoodwillCredit).await?;
    let reason = reason_of(&body.reason)?;
    let account = ids::account(&body.account_id)?;
    if account == operator.account {
        return Err(self_target_forbidden());
    }
    let operation = ids::operation(&body.operation)?;
    if body.support_case.trim().is_empty() {
        return Err(refused(Refusal::SupportCaseRequired));
    }
    if body.amount_cents == 0 || body.amount_cents > MAX_GOODWILL_CREDIT_CENTS {
        return Err(refused(Refusal::AmountOutOfRange));
    }
    let outcome = state
        .ports
        .finance()
        .goodwill_credit(
            act_of(&operator, &reason, operation),
            account,
            body.amount_cents,
            body.support_case.trim(),
        )
        .await?;
    audited(
        &state,
        &operator,
        AuditAction::GoodwillCredit,
        OperatorAuditTarget::Account(account),
        reason,
        operation,
        outcome,
    )
    .await
}

/// The operator's list and search of account review rows (#1974): `account` (hex id), `refund`
/// (`<payment>:<refund id>`), `all` (resolved too), `limit`, and a cursor of the last row seen
/// (`after_at_ms`, `after_processor`, `after_refund`, all or none). It reads every account's rows,
/// never only the recent accounts the account list shows.
#[derive(Deserialize)]
pub(super) struct AccountReviewsQuery {
    #[serde(default)]
    account: Option<String>,
    #[serde(default)]
    refund: Option<String>,
    #[serde(default)]
    all: bool,
    #[serde(default)]
    limit: Option<u32>,
    #[serde(default)]
    after_at_ms: Option<u64>,
    #[serde(default)]
    after_processor: Option<String>,
    #[serde(default)]
    after_refund: Option<String>,
}

/// The default and largest page of account review rows.
const ACCOUNT_REVIEW_PAGE: u32 = 200;

pub(super) async fn account_reviews<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
    query: Result<Query<AccountReviewsQuery>, QueryRejection>,
) -> ApiResult<Vec<AccountReviewView>> {
    operator(&state, &caller, OperatorCapability::SupportInspect).await?;
    let Query(query) = query.map_err(|_| ApiFailure::of(ErrorCode::Invalid))?;
    let account = query.account.as_deref().map(ids::account).transpose()?;
    let after = match (query.after_at_ms, query.after_processor, query.after_refund) {
        (Some(at), Some(processor), Some(refund_ref)) => Some((at, processor, refund_ref)),
        (None, None, None) => None,
        _ => return Err(ApiFailure::of(ErrorCode::Invalid)),
    };
    let limit = query.limit.unwrap_or(ACCOUNT_REVIEW_PAGE);
    if limit == 0 || limit > ACCOUNT_REVIEW_PAGE {
        return Err(ApiFailure::of(ErrorCode::Invalid));
    }
    let search = AccountReviewSearch {
        account,
        refund_ref: query.refund.filter(|refund| !refund.trim().is_empty()),
        include_resolved: query.all,
        after,
        limit,
    };
    reply(state.ports.finance().account_reviews(search).await?)
}

pub(super) async fn disputes<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
) -> ApiResult<Vec<DisputeRow>> {
    operator(&state, &caller, OperatorCapability::SupportInspect).await?;
    reply(state.ports.finance().disputes().await?)
}

pub(super) async fn dispute_evidence<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(dispute_id): Path<String>,
    ApiBody(body): ApiBody<ReasonRequest>,
) -> ApiResult<AdminActionView> {
    let operator = operator(&state, &caller, OperatorCapability::DisputeResponse).await?;
    let reason = reason_of(&body.reason)?;
    let operation = ids::operation(&body.operation)?;
    let outcome = state
        .ports
        .finance()
        .dispute_evidence(act_of(&operator, &reason, operation), &dispute_id)
        .await?;
    audited(
        &state,
        &operator,
        AuditAction::DisputeEvidence,
        reference(&dispute_id)?,
        reason,
        operation,
        outcome,
    )
    .await
}

pub(super) async fn reconciliation<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
) -> ApiResult<ReconciliationView> {
    operator(&state, &caller, OperatorCapability::SupportInspect).await?;
    reply(state.ports.finance().reconciliation().await?)
}

pub(super) async fn providers<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
) -> ApiResult<Vec<ProviderRow>> {
    operator(&state, &caller, OperatorCapability::SupportInspect).await?;
    reply(state.ports.finance().providers().await?)
}

async fn switch_provider<S: AccountStore, M: EmailSender, P: Ports>(
    state: AppApiState<S, M, P>,
    caller: Authenticated,
    provider_id: String,
    body: ReasonRequest,
    switch: ProviderSwitch,
) -> ApiResult<AdminActionView> {
    let operator = operator(&state, &caller, OperatorCapability::ProviderControl).await?;
    let reason = reason_of(&body.reason)?;
    let operation = ids::operation(&body.operation)?;
    let outcome = state
        .ports
        .finance()
        .switch_provider(act_of(&operator, &reason, operation), &provider_id, switch)
        .await?;
    let action = match switch {
        ProviderSwitch::Pause => AuditAction::ProviderPaused,
        ProviderSwitch::Resume => AuditAction::ProviderResumed,
    };
    audited(
        &state,
        &operator,
        action,
        reference(&provider_id)?,
        reason,
        operation,
        outcome,
    )
    .await
}

pub(super) async fn pause_provider<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(provider_id): Path<String>,
    ApiBody(body): ApiBody<ReasonRequest>,
) -> ApiResult<AdminActionView> {
    switch_provider(state, caller, provider_id, body, ProviderSwitch::Pause).await
}

pub(super) async fn resume_provider<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(provider_id): Path<String>,
    ApiBody(body): ApiBody<ReasonRequest>,
) -> ApiResult<AdminActionView> {
    switch_provider(state, caller, provider_id, body, ProviderSwitch::Resume).await
}

pub(super) async fn review_queue<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
) -> ApiResult<Vec<ReviewItem>> {
    operator(&state, &caller, OperatorCapability::ContentReview).await?;
    reply(state.ports.review().pending().await?)
}

pub(super) async fn decide_review<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(item_id): Path<String>,
    ApiBody(body): ApiBody<ReviewDecisionRequest>,
) -> ApiResult<AdminActionView> {
    let operator = operator(&state, &caller, OperatorCapability::ContentReview).await?;
    let reason = reason_of(&body.reason)?;
    let operation = ids::operation(&body.operation)?;
    let outcome = state
        .ports
        .review()
        .decide(
            act_of(&operator, &reason, operation),
            &item_id,
            body.decision,
        )
        .await?;
    let action = match body.decision {
        ReviewDecision::Approve => AuditAction::ReviewApproved,
        ReviewDecision::Reject => AuditAction::ReviewRejected,
    };
    let target = reference(&item_id)?;
    audited(
        &state, &operator, action, target, reason, operation, outcome,
    )
    .await
}

pub(super) async fn audit<S: AccountStore, M: EmailSender, P: Ports>(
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
pub(super) async fn reverse_action<S: AccountStore, M: EmailSender, P: Ports>(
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
                                == Some(df_customer::AccountStatus::Active) =>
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
/// The target's account status now, for a retried effect that must tell whether its first attempt
/// applied.
async fn status_now<S: AccountStore, M: EmailSender, P: Ports>(
    state: &AppApiState<S, M, P>,
    account: AccountId,
) -> Result<Option<df_customer::AccountStatus>, ServiceError> {
    Ok(state
        .service
        .account_for_staff(account)
        .await?
        .map(|record| record.status))
}

fn holder_reason(reason: &str, requested_on: &str, checked_by: HolderCheck) -> String {
    let check = match checked_by {
        HolderCheck::ReplyFromEmailOfRecord => "reply from the email of record",
    };
    format!(
        "{} (requested {requested_on}; holder confirmed by {check})",
        reason.trim()
    )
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

pub(super) async fn reset_profile<S: AccountStore, M: EmailSender, P: Ports>(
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
                        Err(super::ports::PortError::Unavailable) => {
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
                            Err(super::ports::PortError::UnknownOutcome) => {
                                return Err(ServiceError::Unknown);
                            }
                            Err(super::ports::PortError::Unavailable) => {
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
                    Err(super::ports::PortError::UnknownOutcome) => {
                        return Err(ServiceError::Unknown);
                    }
                    Err(super::ports::PortError::Unavailable) => {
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

pub(super) async fn delete_account<S: AccountStore, M: EmailSender, P: Ports>(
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
                && status_now(state_ref, scope.target).await?
                    == Some(df_customer::AccountStatus::Active)
            {
                return Err(ServiceError::Unknown);
            }
            // Money and hosted campaigns first: nothing outstanding is lost to a deletion.
            match super::customer::closure_blockers(state_ref, scope.target).await {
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

pub(super) async fn restore_account<S: AccountStore, M: EmailSender, P: Ports>(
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
                                == Some(df_customer::AccountStatus::Active) =>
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

pub(super) async fn delete_child_account<S: AccountStore, M: EmailSender, P: Ports>(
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
                && status_now(state_ref, scope.target).await?
                    == Some(df_customer::AccountStatus::Closed)
            {
                return Ok(Effect::Applied(ActionOutcome::Done));
            }
            // Money first: what a child's account holds is settled before it goes (refund
            // handling is counsel's, #2022); nothing outstanding is lost to a deletion.
            match super::customer::closure_blockers(state_ref, scope.target).await {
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

pub(super) async fn clear_signup_flag<S: AccountStore, M: EmailSender, P: Ports>(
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

/// The address of an access request or an erasure, parsed: one that does not parse is `Invalid`,
/// never "no record", so a reply to the data subject is never built on a typo.
fn record_address(text: &str) -> Result<String, ApiFailure> {
    df_customer::EmailAddress::parse(text)
        .map(|address| address.normalized().to_owned())
        .map_err(|_| ApiFailure::of(ErrorCode::Invalid))
}

/// A data-subject access request: what is kept about an address after a suspended account was
/// deleted. Every lookup is audited (without the address).
pub(super) async fn suspension_record<S: AccountStore, M: EmailSender, P: Ports>(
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
pub(super) async fn erase_suspension_record<S: AccountStore, M: EmailSender, P: Ports>(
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TablesQuery {
    #[serde(default)]
    health: Option<String>,
    #[serde(default)]
    q: Option<String>,
}

pub(super) async fn tables<S: AccountStore, M: EmailSender, P: Ports>(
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

pub(super) async fn table_detail<S: AccountStore, M: EmailSender, P: Ports>(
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

pub(super) async fn restart_table<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(session_id): Path<String>,
    ApiBody(body): ApiBody<TableActionRequest>,
) -> ApiResult<AdminActionView> {
    run_table_action(&state, caller, session_id, TableAction::Restart, body).await
}

pub(super) async fn stop_table<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(session_id): Path<String>,
    ApiBody(body): ApiBody<TableActionRequest>,
) -> ApiResult<AdminActionView> {
    run_table_action(&state, caller, session_id, TableAction::Stop, body).await
}

pub(super) async fn close_table<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(session_id): Path<String>,
    ApiBody(body): ApiBody<TableActionRequest>,
) -> ApiResult<AdminActionView> {
    run_table_action(&state, caller, session_id, TableAction::Close, body).await
}

/// Admin view of the configured profit margin in basis points (`2_000` = 20.00%).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PricingMarginView {
    pub profit_margin_bps: u32,
    pub default_margin_bps: u32,
    pub max_margin_bps: u32,
}

/// Request body for `POST /app/api/admin/pricing/margin`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UpdatePricingMarginRequest {
    profit_margin_bps: u32,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    operation: String,
}

/// `GET /app/api/admin/pricing/margin`: reads the current profit margin (operators only).
pub(super) async fn pricing_margin<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
) -> ApiResult<PricingMarginView> {
    let _operator = operator(&state, &caller, OperatorCapability::SupportInspect).await?;
    reply(PricingMarginView {
        profit_margin_bps: state.profit_margin_bps(),
        default_margin_bps: df_commerce::margin::DEFAULT_PROFIT_MARGIN_BPS,
        max_margin_bps: df_commerce::margin::MAX_PROFIT_MARGIN_BPS,
    })
}

/// `POST /app/api/admin/pricing/margin`: dynamically updates the profit margin (`0..=10_000` bps).
pub(super) async fn set_pricing_margin<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    ApiBody(body): ApiBody<UpdatePricingMarginRequest>,
) -> ApiResult<PricingMarginView> {
    let operator = operator(&state, &caller, OperatorCapability::ProviderControl).await?;
    let reason = reason_of(&body.reason)?;
    let operation = ids::operation(&body.operation)?;
    if body.profit_margin_bps > df_commerce::margin::MAX_PROFIT_MARGIN_BPS {
        return Err(ApiFailure::of(ErrorCode::Invalid));
    }
    let previous = state.profit_margin_bps();
    let target = reference(&format!(
        "pricing_margin:{previous}->{}",
        body.profit_margin_bps
    ))?;
    let recorded = state
        .ports
        .operators()
        .append_audit_outcome(AuditEntry {
            caller: operator.caller,
            operator_label: operator.label.clone(),
            action: AuditAction::Other,
            target,
            reason: reason.clone(),
            operation,
        })
        .await
        .map_err(audit_failure)?;
    if matches!(recorded, AuditAppendOutcome::Recorded(_)) {
        let _ = state
            .set_profit_margin_bps(body.profit_margin_bps)
            .map_err(|_| ApiFailure::of(ErrorCode::Invalid))?;
        df_observe::record_audit_line(
            "app_api.admin",
            format!(
                "ADMIN margin_updated operator={} previous_bps={previous} profit_margin_bps={} \
                 reason={reason:?}",
                ids::account_text(operator.account),
                body.profit_margin_bps
            ),
        );
    }
    reply(PricingMarginView {
        profit_margin_bps: state.profit_margin_bps(),
        default_margin_bps: df_commerce::margin::DEFAULT_PROFIT_MARGIN_BPS,
        max_margin_bps: df_commerce::margin::MAX_PROFIT_MARGIN_BPS,
    })
}
