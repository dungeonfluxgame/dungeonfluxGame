//! Operator finance, dispute, provider, content review, and pricing margin endpoints.

use axum::extract::{Path, Query, State, rejection::QueryRejection};
use serde::Deserialize;

use df_account_app::{
    api::ProviderSwitch,
    wire::{
        AccountReviewView, AdminActionView, ApiError, AuditAction, DisputeRow, ErrorCode,
        GoodwillCreditRequest, OperatorCapability, ProviderRow, ReasonRequest, ReconciliationView,
        RefundRequest, Refusal, ReviewDecision, ReviewDecisionRequest, ReviewItem,
    },
};
use df_customer::operator_contract::{OperatorAuditTarget, OperatorTargetReference};
use df_customer::{AccountStore, Authenticated, EmailSender};

use crate::app_api::{
    guard::{ApiBody, ApiFailure, ApiResult, SessionPost, SignedIn, reply},
    ids,
    ports::{
        AccountReviewSearch, AuditAppendOutcome, AuditEntry, FinancePort, OperatorDirectory, Ports,
        ReviewQueue,
    },
    state::AppApiState,
};

use super::{
    PricingMarginView,
    common::{act_of, audit_failure, audited, operator, reason_of, refused},
};

/// Maximum single goodwill credit in cents: the closed-loop pilot balance cap ($500, < $2,000).
const MAX_GOODWILL_CREDIT_CENTS: u32 =
    (df_commerce::margin::DEFAULT_PILOT_BALANCE_CAP_MICRO_USD / 10_000) as u32;

/// The default and largest page of account review rows.
const ACCOUNT_REVIEW_PAGE: u32 = 200;

fn self_target_forbidden() -> ApiFailure {
    ApiFailure::new(ApiError {
        code: ErrorCode::Forbidden,
        refusal: Some(Refusal::StaffActionOnSelf),
        reason: None,
    })
}

/// An outside owner's id (a dispute, provider or review item) as an audit target.
fn reference(id: &str) -> Result<OperatorAuditTarget, ApiFailure> {
    OperatorTargetReference::parse(id)
        .map(OperatorAuditTarget::Content)
        .map_err(|_| ApiFailure::of(ErrorCode::NotFound))
}

pub(in crate::app_api) async fn refund<S: AccountStore, M: EmailSender, P: Ports>(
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

pub(in crate::app_api) async fn goodwill_credit<S: AccountStore, M: EmailSender, P: Ports>(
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
pub(in crate::app_api) struct AccountReviewsQuery {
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

pub(in crate::app_api) async fn account_reviews<S: AccountStore, M: EmailSender, P: Ports>(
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

pub(in crate::app_api) async fn disputes<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
) -> ApiResult<Vec<DisputeRow>> {
    operator(&state, &caller, OperatorCapability::SupportInspect).await?;
    reply(state.ports.finance().disputes().await?)
}

pub(in crate::app_api) async fn dispute_evidence<S: AccountStore, M: EmailSender, P: Ports>(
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

pub(in crate::app_api) async fn reconciliation<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
) -> ApiResult<ReconciliationView> {
    operator(&state, &caller, OperatorCapability::SupportInspect).await?;
    reply(state.ports.finance().reconciliation().await?)
}

pub(in crate::app_api) async fn providers<S: AccountStore, M: EmailSender, P: Ports>(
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

pub(in crate::app_api) async fn pause_provider<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(provider_id): Path<String>,
    ApiBody(body): ApiBody<ReasonRequest>,
) -> ApiResult<AdminActionView> {
    switch_provider(state, caller, provider_id, body, ProviderSwitch::Pause).await
}

pub(in crate::app_api) async fn resume_provider<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(provider_id): Path<String>,
    ApiBody(body): ApiBody<ReasonRequest>,
) -> ApiResult<AdminActionView> {
    switch_provider(state, caller, provider_id, body, ProviderSwitch::Resume).await
}

pub(in crate::app_api) async fn review_queue<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
) -> ApiResult<Vec<ReviewItem>> {
    operator(&state, &caller, OperatorCapability::ContentReview).await?;
    reply(state.ports.review().pending().await?)
}

pub(in crate::app_api) async fn decide_review<S: AccountStore, M: EmailSender, P: Ports>(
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

/// Request body for `POST /app/api/admin/pricing/margin`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::app_api) struct UpdatePricingMarginRequest {
    profit_margin_bps: u32,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    operation: String,
}

/// `GET /app/api/admin/pricing/margin`: reads the current profit margin (operators only).
pub(in crate::app_api) async fn pricing_margin<S: AccountStore, M: EmailSender, P: Ports>(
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
pub(in crate::app_api) async fn set_pricing_margin<S: AccountStore, M: EmailSender, P: Ports>(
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
    let target = reference(&format!("pricing_margin:{}", body.profit_margin_bps))?;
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
        let previous = state.profit_margin_bps();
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
