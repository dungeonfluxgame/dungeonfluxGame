//! Operator summary, account search, and detailed account inspection endpoints.

use axum::extract::{Path, Query, State, rejection::QueryRejection};
use serde::Deserialize;

use df_account_app::wire::{
    AdminAccountDetail, AdminAccountRow, AdminSummary, AuditAction, AuditRow, ClosureState,
    DeviceSession, DisputeRow, ErrorCode, OperatorCapability, SignInMethod, Standing,
    SuspensionView,
};
use df_customer::operator_contract::OperatorAuditTarget;
use df_customer::{AccountStatus, AccountStore, EmailSender, RecentAccount};

use crate::app_api::{
    customer,
    guard::{ApiFailure, ApiResult, SignedIn, reply},
    ids,
    ports::{
        AssetsPort, AuditEntry, CampaignDirectory, FinancePort, OperatorDirectory, PortError,
        Ports, ReviewQueue,
    },
    state::AppApiState,
};

use super::common::operator;

pub(in crate::app_api) async fn summary<S: AccountStore, M: EmailSender, P: Ports>(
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

/// A billing read for the console: its value, or `None` (and `missing` set) when finance answers
/// unavailable, so the account part still shows and the page says billing data is unavailable
/// (`planning/admin-controls.md` section 3). Any other error stands.
fn billing<T>(read: Result<T, PortError>, missing: &mut bool) -> Result<Option<T>, ApiFailure> {
    match read {
        Ok(value) => Ok(Some(value)),
        Err(PortError::Unavailable) => {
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
pub(in crate::app_api) struct AccountsQuery {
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
pub(in crate::app_api) async fn accounts<S: AccountStore, M: EmailSender, P: Ports>(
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

pub(in crate::app_api) async fn account<S: AccountStore, M: EmailSender, P: Ports>(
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
    let disputes: Vec<DisputeRow> = billing(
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
                device: customer::device_kind(session.device),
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
            customer::closure_blockers(&state, id)
                .await
                .map_err(|_| PortError::Unavailable),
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
