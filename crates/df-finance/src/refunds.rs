//! Refund and dispute service operations (planning/finance-ledger-research.md 14, FIN-05):
//! processor dispatch is leased durably under the refund locks before any external call.
//! Paid observations survive intervening disputes as reconciliation receipts (REF-02).

use serde_json::json;

use df_commerce::digest::business_key;
use df_commerce::dispute::{
    DisputeCloseRequest, DisputeOpenRequest, DisputeOutcome, DisputeRefusal, plan_dispute_close,
    plan_dispute_open,
};
use df_commerce::finance_ids::{
    EntryId, EventId, LotId, OperationKey, PayerId, RefundId, RefundLotId,
};
use df_commerce::funding::LotState;
use df_commerce::hold_back::{
    AccountReviewRow, ReviewReason, ReviewResolutionRequest, ReviewStatus, plan_review_resolution,
};
use df_commerce::ledger::CurrencyTag;
use df_commerce::plan::{ChangeKind, EventKind, FinancePlan, Row, RowChange};
use df_commerce::refund::{
    RefundLotSnapshot, RefundPaidRequest, RefundPolicy, RefundRefusal, RefundRequest,
    plan_refund_observed, plan_refund_paid, plan_refund_request, plan_refund_returned,
};

use crate::ports::{FencePort, MediaPort, MemberPort, RefundCall, RefundProcessor};
use crate::service::{Committed, FinanceError, FinanceService, bad_sql};
use crate::wire::{
    event_json, parse_dispute_snapshot, parse_refund_lot_snapshot, parse_refund_request_snapshot,
};

/// What an operator decides for one review row (see `FinanceService::resolve_account_review`).
#[derive(Clone, Debug)]
pub struct ReviewResolution {
    /// The caller's operation id: a retry of the same decision with the same id applies once.
    pub operation: OperationKey,
    /// How much of the open shortfall the resolution covers.
    pub covered_micro_dollars: u64,
    /// How much held-back credit returns to the wallet; at most what is covered.
    pub release_micro_dollars: u64,
    /// The operator who decided.
    pub actor_id: [u8; 16],
    /// The support case the operator acts under.
    pub case_ref: String,
    /// The approver, when one is needed; never the operator.
    pub approver_id: Option<[u8; 16]>,
}

/// The most review rows one read returns.
pub const REVIEW_PAGE_LIMIT: u32 = 200;

/// Which review rows the operator's list reads (see `FinanceService::account_reviews`).
#[derive(Clone, Debug, Default)]
pub struct ReviewQuery {
    /// Only this payer's rows.
    pub payer: Option<PayerId>,
    /// Only the row of this processor refund (`<payment>:<refund id>`, `legacy:<payment>`, or a
    /// loss's dispute reference).
    pub refund_ref: Option<String>,
    /// Resolved rows too, not only open ones.
    pub include_resolved: bool,
    /// Continue after this row: its `(raised_at_ms, processor, refund_ref)`.
    pub after: Option<(i64, String, String)>,
    /// At most this many rows (1 to [`REVIEW_PAGE_LIMIT`]).
    pub limit: u32,
}

/// Why reading or resolving review rows did not complete, in the finance owner's own terms: no
/// driver type crosses the crate boundary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReviewError {
    /// The decision is refused: out of range for the review, a release a correction review does
    /// not allow, or an operation that already committed another decision (`ResolutionConflict`).
    Refused(DisputeRefusal),
    /// The database refused the posting: its SQLSTATE and message (`42501` when the connection
    /// does not act as `df_finance_operator`, `FN004` for an equation).
    Boundary { sqlstate: String, detail: String },
    /// The lot or the review moved meanwhile: read again and retry.
    Stale,
    /// The database did not answer; a resolution's outcome is unknown: retry the same operation.
    Unavailable,
    /// A stored row does not read as a review.
    InvalidRecord,
}

impl From<FinanceError> for ReviewError {
    fn from(error: FinanceError) -> Self {
        match error {
            FinanceError::Dispute(refusal) => Self::Refused(refusal),
            FinanceError::Boundary { sqlstate, detail } => Self::Boundary { sqlstate, detail },
            FinanceError::Stale => Self::Stale,
            FinanceError::Wire(_) => Self::InvalidRecord,
            _ => Self::Unavailable,
        }
    }
}

impl std::fmt::Display for ReviewError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(refusal) => {
                write!(
                    formatter,
                    "the ledger refused the review decision ({refusal:?})"
                )
            }
            Self::Boundary { sqlstate, detail } => {
                write!(
                    formatter,
                    "the database refused the posting ({sqlstate}): {detail}"
                )
            }
            Self::Stale => formatter.write_str("the lot or the review moved meanwhile"),
            Self::Unavailable => formatter.write_str("the finance database did not answer"),
            Self::InvalidRecord => formatter.write_str("a stored row does not read as a review"),
        }
    }
}

impl std::error::Error for ReviewError {}

impl ReviewError {
    /// The SQLSTATE of a database refusal, if that is what this is.
    pub fn sqlstate(&self) -> Option<&str> {
        match self {
            Self::Boundary { sqlstate, .. } => Some(sqlstate),
            _ => None,
        }
    }
}

/// What resolving a review did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReviewResolutionOutcome {
    /// The decision was committed now.
    Applied(Committed),
    /// The same operation had already committed this decision; nothing was applied again.
    Replayed,
    /// The review was already fully resolved by another operation; nothing was applied.
    AlreadyResolved,
}

/// What paying one refund lot concluded.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RefundPayOutcome {
    Paid {
        processor_refund_ref: String,
    },
    Unknown,
    KnownFailure,
    AlreadyPaid,
    BlockedByDispute,
    /// Confirmed cash retained in a durable receipt after the lot stopped being payable.
    ReconciliationRequired {
        processor_refund_ref: String,
    },
}

enum RefundClaim {
    Dispatch {
        owner: [u8; 16],
        amount_micro_dollars: u64,
        lease_until_ms: i64,
    },
    Complete(RefundPayOutcome),
}

/// Maximum refund lots per single journal entry (2 lines per lot <= 64-line journal bound).
const MAX_REFUND_LOTS: usize = 32;

/// Computes the total processor refund payout for a refund lot (`principal + tax`), matching the
/// `ProcessorClearing` credit posted by `plan_refund_paid`, and refusing any sub-cent remainder.
fn refund_payout_micro_dollars(snapshot: &RefundLotSnapshot) -> Result<u64, FinanceError> {
    let payout = snapshot
        .principal_micro_dollars
        .checked_add(snapshot.tax_micro_dollars)
        .ok_or(FinanceError::Refund(RefundRefusal::Arithmetic))?;
    if !payout.is_multiple_of(df_commerce::refund::CENT_MICRO_DOLLARS) {
        return Err(FinanceError::Refund(RefundRefusal::Arithmetic));
    }
    Ok(payout)
}

impl<F: FencePort, M: MediaPort, S: MemberPort> FinanceService<F, M, S> {
    /// 14.1: requests a refund of unspent purchased credit, newest lots first, enforcing the
    /// standard 14-day untouched-pack refund policy.
    /// Idempotent by `(payer, operation)`: a retry returns the first refund's id.
    pub async fn request_refund(
        &mut self,
        payer: PayerId,
        operation: OperationKey,
        amount_micro_dollars: u64,
        currency: CurrencyTag,
    ) -> Result<RefundId, FinanceError> {
        self.request_refund_with_policy(
            payer,
            operation,
            amount_micro_dollars,
            currency,
            RefundPolicy::StandardFourteenDayUntouched,
        )
        .await
    }

    /// Same as [`Self::request_refund`], with an explicit [`RefundPolicy`] so operator defect or
    /// shutdown remedies can override the 14-day untouched-pack constraint.
    pub async fn request_refund_with_policy(
        &mut self,
        payer: PayerId,
        operation: OperationKey,
        amount_micro_dollars: u64,
        currency: CurrencyTag,
        policy: RefundPolicy,
    ) -> Result<RefundId, FinanceError> {
        let refund = RefundId::from_array(self.id());
        let event_id = EventId::from_array(self.id());
        let entry_id = EntryId::from_array(self.id());
        let refund_lot_pool: Vec<RefundLotId> = (0..MAX_REFUND_LOTS)
            .map(|_| RefundLotId::from_array(self.id()))
            .collect();
        let now_ms = self.clock.now_ms();
        let args = json!({"payer": payer.hex(), "operation": operation.hex()});
        let mut chosen = refund;
        self.run_flow("refund_request", args, |document| {
            let snapshot = parse_refund_request_snapshot(document, payer, currency)?;
            if let Some(existing) = snapshot.existing_refund {
                chosen = existing;
                return Ok(None);
            }
            let lot_count = snapshot.lots.len().min(MAX_REFUND_LOTS);
            let request = RefundRequest {
                event_id,
                entry_id,
                refund,
                refund_lot_ids: refund_lot_pool[..lot_count].to_vec(),
                operation,
                amount_micro_dollars,
                policy,
                now_ms,
            };
            match plan_refund_request(&snapshot, &request) {
                Ok(Some(plan)) => Ok(Some(plan)),
                Ok(None) => Ok(None),
                Err(refusal) => Err(FinanceError::Refund(refusal)),
            }
        })
        .await?;
        Ok(chosen)
    }

    /// Drives one refund lot through the processor. The idempotency key is the refund
    /// lot id, so the retry after a timeout pays at most once (REF-02).
    pub async fn pay_refund_lot<P: RefundProcessor>(
        &mut self,
        refund_lot: RefundLotId,
        processor: &P,
    ) -> Result<RefundPayOutcome, FinanceError> {
        let (owner, amount_micro_dollars, lease_until_ms) =
            match self.claim_refund_lot(refund_lot).await? {
                RefundClaim::Dispatch {
                    owner,
                    amount_micro_dollars,
                    lease_until_ms,
                } => (owner, amount_micro_dollars, lease_until_ms),
                RefundClaim::Complete(outcome) => return Ok(outcome),
            };
        let remaining_ms = lease_until_ms
            .checked_sub(self.clock.now_ms())
            .and_then(|remaining| u64::try_from(remaining).ok())
            .filter(|remaining| *remaining > 0);
        let Some(remaining_ms) = remaining_ms else {
            return Ok(RefundPayOutcome::Unknown);
        };
        // Cancellation leaves the durable unknown claim. Expiry permits only the same processor
        // key.
        let call = tokio::time::timeout(
            std::time::Duration::from_millis(self.config.port_deadline_ms.min(remaining_ms)),
            processor.refund(&refund_lot.hex(), amount_micro_dollars),
        )
        .await
        .unwrap_or(RefundCall::Unknown);
        if let RefundCall::Paid {
            processor_refund_ref,
        } = &call
        {
            self.record_paid_observation(refund_lot, amount_micro_dollars, processor_refund_ref)
                .await?;
        }
        self.observe_refund_call(refund_lot, owner, call).await
    }

    async fn claim_refund_lot(
        &mut self,
        refund_lot: RefundLotId,
    ) -> Result<RefundClaim, FinanceError> {
        let args = json!({"refund_lot": refund_lot.hex()});
        let claim = self.id();
        let event_id = EventId::from_array(self.id());
        let deadline_ms = self.config.port_deadline_ms;
        let transaction = Self::start(&mut self.client).await?;
        let document = Self::lock(&transaction, "refund_lot", args).await?;
        let now_ms = self.clock.now_ms();
        let lease_until_ms = now_ms
            .checked_add(
                i64::try_from(deadline_ms)
                    .map_err(|_| FinanceError::Refund(RefundRefusal::Arithmetic))?,
            )
            .and_then(|value| value.checked_add(1_000))
            .ok_or(FinanceError::Refund(RefundRefusal::Arithmetic))?;
        let mut amount_micro_dollars = 0;
        let mut stopped = None;
        let plan = (|document: &serde_json::Value| {
            let snapshot = parse_refund_lot_snapshot(document)?.ok_or(FinanceError::Stale)?;
            if snapshot.state == "paid" {
                stopped = Some(RefundPayOutcome::AlreadyPaid);
                return Ok(None);
            }
            if document
                .get("paid_observation")
                .is_some_and(|value| !value.is_null())
            {
                return Err(FinanceError::Refund(RefundRefusal::RefundLotNotPayable));
            }
            if snapshot.state == "blocked_by_dispute"
                || matches!(snapshot.lot_state, LotState::Frozen | LotState::ChargedBack)
            {
                stopped = Some(RefundPayOutcome::BlockedByDispute);
                return Ok(None);
            }
            if !matches!(snapshot.state.as_str(), "pending" | "unknown")
                || document["refund_lot"]["payout_method"].as_str() != Some("processor")
            {
                return Err(FinanceError::Refund(RefundRefusal::RefundLotNotPayable));
            }
            if document["outbox"]["lease_until_ms"]
                .as_i64()
                .is_some_and(|until| until > now_ms)
            {
                return Err(FinanceError::Stale);
            }
            amount_micro_dollars = refund_payout_micro_dollars(&snapshot)?;
            let mut plan = plan_refund_observed(&snapshot, event_id, true, now_ms)
                .map_err(FinanceError::Refund)?
                .unwrap_or_else(|| FinancePlan::new(event_id, EventKind::RefundUnknown));
            plan.changes
                .retain(|change| change.kind != ChangeKind::RefundOutboxUpdate);
            plan.changes.push(RowChange::update(
                ChangeKind::RefundOutboxUpdate,
                Row::new()
                    .bytes("refund_lot_id", refund_lot.as_bytes())
                    .bytes("claimed_by", &claim)
                    .int("lease_until_ms", lease_until_ms)
                    .int("attempts", snapshot.outbox_attempts + 1)
                    .int("next_attempt_at_ms", now_ms),
                snapshot.outbox_revision,
            ));
            Ok(Some(plan))
        })(&document)?;
        if let Some(plan) = plan {
            Self::commit_plan(&transaction, &plan).await?;
            transaction.commit().await?;
        } else {
            transaction.rollback().await?;
        }
        Ok(match stopped {
            Some(outcome) => RefundClaim::Complete(outcome),
            None => RefundClaim::Dispatch {
                owner: claim,
                amount_micro_dollars,
                lease_until_ms,
            },
        })
    }

    async fn record_paid_observation(
        &mut self,
        refund_lot: RefundLotId,
        principal_micro_dollars: u64,
        processor_refund_ref: &str,
    ) -> Result<(), FinanceError> {
        let event_id = EventId::from_array(self.id());
        let operation = OperationKey::from_array(self.id());
        let now_ms = self.clock.now_ms();
        let transaction = self.begin().await?;
        // This receipt lock never waits for disputed funding or refund rows.
        transaction
            .query_one(
                "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
                &[&format!("finance.refund_paid:{}", refund_lot.hex())],
            )
            .await?;
        let existing = transaction
            .query_opt(
                "SELECT outcome::text FROM finance.operation_receipt \
             WHERE namespace = 'refund_processor_paid' AND principal = $1 \
               AND outcome ->> 'processor_refund_ref' = $2 LIMIT 1",
                &[&refund_lot.as_bytes().to_vec(), &processor_refund_ref],
            )
            .await?;
        if let Some(existing) = existing {
            let observation: serde_json::Value =
                serde_json::from_str(&existing.get::<_, String>(0))
                    .map_err(|error| crate::service::bad_sql(&error.to_string()))?;
            if observation["principal_micro_dollars"].as_u64() != Some(principal_micro_dollars) {
                return Err(crate::service::bad_sql(
                    "conflicting refund paid observation amount",
                ));
            }
            transaction.rollback().await?;
            return Ok(());
        }
        let mut plan = FinancePlan::new(event_id, EventKind::RefundUnknown);
        plan.changes.push(paid_receipt(
            refund_lot,
            operation,
            principal_micro_dollars,
            processor_refund_ref,
            now_ms,
        ));
        Self::commit_plan(&transaction, &plan).await?;
        transaction.commit().await?;
        Ok(())
    }

    async fn observe_refund_call(
        &mut self,
        refund_lot: RefundLotId,
        owner: [u8; 16],
        call: RefundCall,
    ) -> Result<RefundPayOutcome, FinanceError> {
        let event_id = EventId::from_array(self.id());
        let entry_id = EntryId::from_array(self.id());
        let now_ms = self.clock.now_ms();
        let mut reconciliation_required = false;
        self.run_flow(
            "refund_lot",
            json!({"refund_lot": refund_lot.hex()}),
            |document| {
                let (plan, needs_review) = plan_refund_completion(
                    document, refund_lot, owner, &call, event_id, entry_id, now_ms,
                )?;
                reconciliation_required = needs_review;
                Ok(plan)
            },
        )
        .await?;
        match call {
            RefundCall::Paid {
                processor_refund_ref,
            } if reconciliation_required => Ok(RefundPayOutcome::ReconciliationRequired {
                processor_refund_ref,
            }),
            RefundCall::Paid {
                processor_refund_ref,
            } => Ok(RefundPayOutcome::Paid {
                processor_refund_ref,
            }),
            RefundCall::Unknown => Ok(RefundPayOutcome::Unknown),
            RefundCall::KnownFailure => Ok(RefundPayOutcome::KnownFailure),
        }
    }

    /// Returns a failed refund lot to spendable credit (14.1).
    pub async fn return_refund_to_credit(
        &mut self,
        refund_lot: RefundLotId,
    ) -> Result<Option<Committed>, FinanceError> {
        let event_id = EventId::from_array(self.id());
        let entry_id = EntryId::from_array(self.id());
        let now_ms = self.clock.now_ms();
        self.run_flow(
            "refund_lot",
            json!({"refund_lot": refund_lot.hex()}),
            |document| {
                let Some(snapshot) = parse_refund_lot_snapshot(document)? else {
                    return Err(FinanceError::Stale);
                };
                if document
                    .get("paid_observation")
                    .is_some_and(|value| !value.is_null())
                {
                    return Err(FinanceError::Refund(RefundRefusal::RefundLotNotPayable));
                }
                plan_refund_returned(&snapshot, event_id, entry_id, now_ms)
                    .map_err(FinanceError::Refund)
            },
        )
        .await
    }

    /// The review rows still open for a payer, oldest first: external refunds the available credit
    /// could not cover, which an operator resolves with [`Self::resolve_account_review`].
    pub async fn open_account_reviews(
        &self,
        payer: PayerId,
    ) -> Result<Vec<AccountReviewRow>, ReviewError> {
        self.account_reviews(&ReviewQuery {
            payer: Some(payer),
            refund_ref: None,
            include_resolved: false,
            after: None,
            limit: REVIEW_PAGE_LIMIT,
        })
        .await
    }

    /// One page of review rows for the operator's list and search, oldest first, across every
    /// account: filtered by payer, by processor refund (`refund_ref`, exact) and by status, and
    /// continued after a row's `(raised_at_ms, processor, refund_ref)`. A `limit` above
    /// [`REVIEW_PAGE_LIMIT`] reads that many.
    pub async fn account_reviews(
        &self,
        query: &ReviewQuery,
    ) -> Result<Vec<AccountReviewRow>, ReviewError> {
        self.read_account_reviews(query)
            .await
            .map_err(ReviewError::from)
    }

    async fn read_account_reviews(
        &self,
        query: &ReviewQuery,
    ) -> Result<Vec<AccountReviewRow>, FinanceError> {
        let payer = query.payer.map(|payer| payer.as_bytes().to_vec());
        let (after_at, after_processor, after_ref) = match &query.after {
            Some((at, processor, refund_ref)) => (
                Some(*at),
                Some(processor.as_str()),
                Some(refund_ref.as_str()),
            ),
            None => (None, None, None),
        };
        let limit = i64::from(query.limit.clamp(1, REVIEW_PAGE_LIMIT));
        let rows = self
            .client
            .query(
                "SELECT processor, refund_ref, payer_account_id, lot_id, shortfall_micro_dollars, \
                        resolved_micro_dollars, status, revision, raised_at_ms, reason \
                   FROM finance.account_review \
                  WHERE ($1::bytea IS NULL OR payer_account_id = $1) \
                    AND ($2::text IS NULL OR refund_ref = $2) \
                    AND ($3 OR status = 'open') \
                    AND ($4::bigint IS NULL \
                         OR (raised_at_ms, processor, refund_ref) > ($4, $5::text, $6::text)) \
                  ORDER BY raised_at_ms, processor, refund_ref \
                  LIMIT $7",
                &[
                    &payer,
                    &query.refund_ref,
                    &query.include_resolved,
                    &after_at,
                    &after_processor,
                    &after_ref,
                    &limit,
                ],
            )
            .await?;
        rows.iter()
            .map(|row| {
                let id = |index: usize| -> Result<Vec<u8>, FinanceError> {
                    Ok(row.try_get::<_, Vec<u8>>(index)?)
                };
                let amount = |index: usize| -> Result<u64, FinanceError> {
                    u64::try_from(row.try_get::<_, i64>(index)?)
                        .map_err(|_| bad_sql("negative review amount"))
                };
                let status: String = row.try_get(6)?;
                let reason: String = row.try_get(9)?;
                Ok(AccountReviewRow {
                    processor: row.try_get(0)?,
                    refund_ref: row.try_get(1)?,
                    reason: ReviewReason::from_label(&reason)
                        .ok_or_else(|| bad_sql("review reason"))?,
                    payer: PayerId::from_slice(&id(2)?).ok_or_else(|| bad_sql("review payer"))?,
                    lot: LotId::from_slice(&id(3)?).ok_or_else(|| bad_sql("review lot"))?,
                    shortfall_micro_dollars: amount(4)?,
                    resolved_micro_dollars: amount(5)?,
                    status: ReviewStatus::from_label(&status)
                        .ok_or_else(|| bad_sql("review status"))?,
                    revision: row.try_get(7)?,
                    raised_at_ms: row.try_get(8)?,
                })
            })
            .collect()
    }

    /// An operator resolves part or all of one review row: releases held-back credit to the
    /// wallet and stops owing the rest of the covered amount (`plan_review_resolution`), recording
    /// the actor, the case and the operation. The service's connection must act as
    /// `df_finance_operator`: the posting goes through `finance.resolve_account_review`, which no
    /// other role may call, and the database refuses a resolution posted any other way (HB9).
    /// A retry with the same operation after a lost acknowledgement answers `Replayed` and
    /// applies nothing; the same operation with another decision is refused.
    pub async fn resolve_account_review(
        &mut self,
        review: &AccountReviewRow,
        resolution: ReviewResolution,
    ) -> Result<ReviewResolutionOutcome, ReviewError> {
        self.post_review_resolution(review, resolution)
            .await
            .map_err(ReviewError::from)
    }

    async fn post_review_resolution(
        &mut self,
        review: &AccountReviewRow,
        resolution: ReviewResolution,
    ) -> Result<ReviewResolutionOutcome, FinanceError> {
        let request = ReviewResolutionRequest {
            event_id: EventId::from_array(self.id()),
            entry_id: EntryId::from_array(self.id()),
            operation_id: resolution.operation,
            processor: review.processor.clone(),
            refund_ref: review.refund_ref.clone(),
            covered_micro_dollars: resolution.covered_micro_dollars,
            release_micro_dollars: resolution.release_micro_dollars,
            actor_id: resolution.actor_id,
            case_ref: resolution.case_ref,
            approver_id: resolution.approver_id,
            now_ms: self.clock.now_ms(),
        };
        let transaction = Self::start(&mut self.client).await?;
        let document = Self::lock(
            &transaction,
            "dispute_open",
            json!({
                "lot": review.lot.hex(),
                "processor": review.processor,
                "dispute_ref": review.refund_ref,
            }),
        )
        .await?;
        let Some(snapshot) = parse_dispute_snapshot(&document)? else {
            return Err(FinanceError::Stale);
        };
        // Under the review's lock, an operation that already committed is a replay: the state it
        // left must not be resolved again.
        // The decision's whole identity is compared, as finance.resolve_account_review does:
        // refund, amounts, actor, case and approver. Any difference is a conflict.
        if let Some(row) = transaction
            .query_opt(
                "SELECT processor, refund_ref, covered_micro_dollars, released_micro_dollars, \
                        actor_kind, actor_id, case_ref, approver_id \
                   FROM finance.account_review_resolution WHERE operation_id = $1",
                &[&&request.operation_id.as_bytes()[..]],
            )
            .await?
        {
            let same = row.try_get::<_, String>(0)? == request.processor
                && row.try_get::<_, String>(1)? == request.refund_ref
                && u64::try_from(row.try_get::<_, i64>(2)?).ok()
                    == Some(request.covered_micro_dollars)
                && u64::try_from(row.try_get::<_, i64>(3)?).ok()
                    == Some(request.release_micro_dollars)
                && row.try_get::<_, String>(4)? == "operator"
                && row.try_get::<_, Option<Vec<u8>>>(5)?.as_deref() == Some(&request.actor_id[..])
                && row.try_get::<_, Option<String>>(6)?.as_deref()
                    == Some(request.case_ref.as_str())
                && row.try_get::<_, Option<Vec<u8>>>(7)?.as_deref()
                    == request.approver_id.as_ref().map(|id| &id[..]);
            transaction.rollback().await?;
            return if same {
                Ok(ReviewResolutionOutcome::Replayed)
            } else {
                Err(FinanceError::Dispute(DisputeRefusal::ResolutionConflict))
            };
        }
        let Some(plan) =
            plan_review_resolution(&snapshot, &request).map_err(FinanceError::Dispute)?
        else {
            transaction.rollback().await?;
            return Ok(ReviewResolutionOutcome::AlreadyResolved);
        };
        let text = event_json(&plan).to_string();
        let row = transaction
            .query_one(
                "SELECT finance.resolve_account_review($1::text::jsonb)::text",
                &[&text],
            )
            .await?;
        let document: String = row.try_get(0)?;
        let result: serde_json::Value =
            serde_json::from_str(&document).map_err(|error| bad_sql(&error.to_string()))?;
        if result.get("replayed").and_then(serde_json::Value::as_bool) == Some(true) {
            transaction.rollback().await?;
            return Ok(ReviewResolutionOutcome::Replayed);
        }
        let committed = Self::committed(&plan, &result)?;
        transaction.commit().await?;
        Ok(ReviewResolutionOutcome::Applied(committed))
    }

    /// 14.2: opens a dispute on one lot; only that lot's funds freeze (REF-03).
    pub async fn open_dispute(
        &mut self,
        lot: LotId,
        processor: &str,
        dispute_ref: &str,
        disputed_micro_dollars: u64,
        fee_micro_dollars: u64,
    ) -> Result<Option<Committed>, FinanceError> {
        let request = DisputeOpenRequest {
            event_id: EventId::from_array(self.id()),
            freeze_entry_id: EntryId::from_array(self.id()),
            withheld_entry_id: EntryId::from_array(self.id()),
            processor: processor.to_owned(),
            dispute_ref: dispute_ref.to_owned(),
            disputed_micro_dollars,
            fee_micro_dollars,
            now_ms: self.clock.now_ms(),
        };
        let transaction = Self::start(&mut self.client).await?;
        let committed = Self::open_dispute_in(&transaction, lot, &request).await?;
        transaction.commit().await?;
        Ok(committed)
    }

    /// 14.2: closes an open dispute as won or lost for the given taken amount.
    pub async fn close_dispute(
        &mut self,
        lot: LotId,
        processor: &str,
        dispute_ref: &str,
        outcome: DisputeOutcome,
    ) -> Result<Option<Committed>, FinanceError> {
        let request = DisputeCloseRequest {
            event_id: EventId::from_array(self.id()),
            entry_id: EntryId::from_array(self.id()),
            processor: processor.to_owned(),
            dispute_ref: dispute_ref.to_owned(),
            outcome,
            now_ms: self.clock.now_ms(),
        };
        let transaction = Self::start(&mut self.client).await?;
        let committed = Self::close_dispute_in(&transaction, lot, &request).await?;
        transaction.commit().await?;
        Ok(committed)
    }

    /// [`Self::open_dispute`] inside a transaction the caller owns, so a purchase and its
    /// restrictions can commit together.
    pub(crate) async fn open_dispute_in(
        transaction: &tokio_postgres::Transaction<'_>,
        lot: LotId,
        request: &DisputeOpenRequest,
    ) -> Result<Option<Committed>, FinanceError> {
        let document = Self::lock(
            transaction,
            "dispute_open",
            json!({
                "lot": lot.hex(),
                "processor": request.processor,
                "dispute_ref": request.dispute_ref,
            }),
        )
        .await?;
        let Some(snapshot) = parse_dispute_snapshot(&document)? else {
            return Err(FinanceError::Stale);
        };
        match plan_dispute_open(&snapshot, request).map_err(FinanceError::Dispute)? {
            Some(plan) => Ok(Some(Self::commit_plan(transaction, &plan).await?)),
            None => Ok(None),
        }
    }

    /// Books a refund the processor already paid, inside a transaction the caller owns: debits
    /// what the lot's available credit can cover and records it on the lot. `Ok(None)` when the
    /// observation was already booked or nothing is available to take. The lock is the lot's
    /// dispute flow (the same rows), so no other flow changes the lot meanwhile.
    pub(crate) async fn external_refund_in(
        transaction: &tokio_postgres::Transaction<'_>,
        lot: LotId,
        request: &df_commerce::external_refund::ExternalRefundRequest,
    ) -> Result<Option<Committed>, FinanceError> {
        let key = df_commerce::external_refund::booking_key(
            &request.processor,
            &request.refund_ref,
            request.booked_before_micro_dollars,
        );
        let document = Self::lock(
            transaction,
            "dispute_open",
            json!({
                "lot": lot.hex(),
                "processor": request.processor,
                "dispute_ref": request.refund_ref,
            }),
        )
        .await?;
        let booked = transaction
            .query_opt(
                "SELECT 1 FROM finance.journal_entry WHERE business_key = $1",
                &[&&key[..]],
            )
            .await?
            .is_some();
        if booked {
            return Ok(None);
        }
        let Some(snapshot) = parse_dispute_snapshot(&document)? else {
            return Err(FinanceError::Stale);
        };
        match df_commerce::external_refund::plan_external_refund(&snapshot, request)
            .map_err(FinanceError::Dispute)?
        {
            Some(plan) => Ok(Some(Self::commit_plan(transaction, &plan).await?)),
            None => Ok(None),
        }
    }

    /// Returns what a corrected dispute outcome gives back, inside a transaction the caller owns:
    /// books the compensating entry against the loss's own dispute. `Ok(None)` when it was
    /// already booked or the loss took no credit that can be returned.
    pub(crate) async fn correct_dispute_in(
        transaction: &tokio_postgres::Transaction<'_>,
        lot: LotId,
        request: &df_commerce::dispute_correction::DisputeCorrectionRequest,
        balance_cap_micro_dollars: u64,
        reserved_micro_dollars_sql: Option<&str>,
    ) -> Result<Option<Committed>, FinanceError> {
        let key = business_key(
            "dispute_correction",
            &[
                request.processor.as_bytes(),
                request.dispute_ref.as_bytes(),
                request.correction_key.as_bytes(),
            ],
        );
        let document = Self::lock(
            transaction,
            "dispute_close",
            json!({
                "lot": lot.hex(),
                "processor": request.processor,
                "dispute_ref": request.dispute_ref,
            }),
        )
        .await?;
        let booked = transaction
            .query_opt(
                "SELECT 1 FROM finance.journal_entry WHERE business_key = $1",
                &[&&key[..]],
            )
            .await?
            .is_some();
        if booked {
            return Ok(None);
        }
        let Some(mut snapshot) = parse_dispute_snapshot(&document)? else {
            return Err(FinanceError::Stale);
        };
        let liability =
            crate::service::query_payer_liability_micro_dollars(transaction, snapshot.payer)
                .await?;
        let reserved = crate::service::query_reserved_micro_dollars(
            transaction,
            snapshot.payer,
            reserved_micro_dollars_sql,
        )
        .await?;
        snapshot.payer_liability_micro_dollars = liability.saturating_add(reserved);
        snapshot.balance_cap_micro_dollars = balance_cap_micro_dollars;
        match df_commerce::dispute_correction::plan_dispute_correction(&snapshot, request)
            .map_err(FinanceError::Dispute)?
        {
            Some(plan) => Ok(Some(Self::commit_plan(transaction, &plan).await?)),
            None => Ok(None),
        }
    }

    /// [`Self::close_dispute`] inside a transaction the caller owns.
    pub(crate) async fn close_dispute_in(
        transaction: &tokio_postgres::Transaction<'_>,
        lot: LotId,
        request: &DisputeCloseRequest,
    ) -> Result<Option<Committed>, FinanceError> {
        let document = Self::lock(
            transaction,
            "dispute_close",
            json!({
                "lot": lot.hex(),
                "processor": request.processor,
                "dispute_ref": request.dispute_ref,
            }),
        )
        .await?;
        let Some(snapshot) = parse_dispute_snapshot(&document)? else {
            return Err(FinanceError::Stale);
        };
        let Some(mut plan) =
            plan_dispute_close(&snapshot, request).map_err(FinanceError::Dispute)?
        else {
            return Ok(None);
        };
        restore_manual_refunds(&document, &mut plan)?;
        Ok(Some(Self::commit_plan(transaction, &plan).await?))
    }
}

fn plan_refund_completion(
    document: &serde_json::Value,
    refund_lot: RefundLotId,
    owner: [u8; 16],
    call: &RefundCall,
    event_id: EventId,
    entry_id: EntryId,
    now_ms: i64,
) -> Result<(Option<FinancePlan>, bool), FinanceError> {
    let snapshot = parse_refund_lot_snapshot(document)?.ok_or(FinanceError::Stale)?;
    if !matches!(call, RefundCall::Paid { .. })
        && document
            .get("paid_observation")
            .is_some_and(|value| !value.is_null())
    {
        let reconciliation_required =
            document["paid_observation"]["outcome"]["reconciliation_required"]
                .as_bool()
                .ok_or_else(|| {
                    crate::service::bad_sql("refund paid receipt reconciliation flag")
                })?;
        return Ok((None, reconciliation_required));
    }
    if let RefundCall::Paid {
        processor_refund_ref,
    } = call
        && snapshot.state == "paid"
        && document["refund_lot"]["processor_refund_ref"].as_str() != Some(processor_refund_ref)
    {
        return Ok((None, true));
    }
    let owns_claim = document["outbox"]["claimed_by"].as_str()
        == Some(format!("\\x{}", df_commerce::finance_ids::hex(&owner)).as_str());
    let reconciliation_required = false;
    let mut plan = match call {
        RefundCall::Paid {
            processor_refund_ref,
        } => {
            let request = RefundPaidRequest {
                event_id,
                entry_id,
                processor_refund_ref: processor_refund_ref.clone(),
                now_ms,
            };
            match plan_refund_paid(&snapshot, &request) {
                Ok(Some(plan)) => plan,
                Ok(None) => return Ok((None, false)),
                Err(RefundRefusal::BlockedByDispute | RefundRefusal::RefundLotNotPayable) => {
                    return Ok((None, true));
                }
                Err(refusal) => return Err(FinanceError::Refund(refusal)),
            }
        }
        RefundCall::KnownFailure | RefundCall::Unknown => {
            if !owns_claim || !matches!(snapshot.state.as_str(), "pending" | "unknown") {
                return Ok((None, false));
            }
            plan_refund_observed(&snapshot, event_id, *call == RefundCall::Unknown, now_ms)
                .map_err(FinanceError::Refund)?
                .unwrap_or_else(|| FinancePlan::new(event_id, EventKind::RefundUnknown))
        }
    };
    if owns_claim && !matches!(call, RefundCall::Paid { .. }) {
        plan.changes
            .retain(|change| change.kind != ChangeKind::RefundOutboxUpdate);
        plan.changes.push(RowChange::update(
            ChangeKind::RefundOutboxUpdate,
            Row::new()
                .bytes("refund_lot_id", refund_lot.as_bytes())
                .opt_bytes("claimed_by", None)
                .opt_int("lease_until_ms", None)
                .int("attempts", snapshot.outbox_attempts)
                .int("next_attempt_at_ms", now_ms),
            snapshot.outbox_revision,
        ));
    }
    Ok((Some(plan), reconciliation_required))
}

fn paid_receipt(
    refund_lot: RefundLotId,
    operation: OperationKey,
    principal_micro_dollars: u64,
    processor_refund_ref: &str,
    now_ms: i64,
) -> RowChange {
    // A matching paid journal entry resolves this immutable observation; until then it needs
    // review.
    let outcome = json!({"processor_refund_ref": processor_refund_ref,
        "principal_micro_dollars": principal_micro_dollars,
        "state": "awaiting_posting", "reconciliation_required": true});
    RowChange::insert(
        ChangeKind::OperationReceiptInsert,
        Row::new()
            .text("namespace", "refund_processor_paid")
            .bytes("principal", refund_lot.as_bytes())
            .bytes("operation_id", operation.as_bytes())
            .bytes(
                "fingerprint",
                &business_key(
                    "refund_processor_paid",
                    &[refund_lot.as_bytes(), processor_refund_ref.as_bytes()],
                ),
            )
            .json("outcome", &outcome.to_string())
            .bytes("result_ref", refund_lot.as_bytes())
            .int("created_at_ms", now_ms),
    )
}

fn restore_manual_refunds(
    document: &serde_json::Value,
    plan: &mut FinancePlan,
) -> Result<(), FinanceError> {
    let refund_lots = document["refund_lots"]
        .as_array()
        .ok_or_else(|| crate::service::bad_sql("refund lots"))?;
    for change in &mut plan.changes {
        if change.kind != ChangeKind::RefundLotUpdate
            || change.row.get("state") != Some(&df_commerce::plan::Value::Text("pending".into()))
        {
            continue;
        }
        let is_manual = refund_lots.iter().any(|lot| {
            lot["payout_method"].as_str() == Some("manual")
                && lot["refund_lot_id"]
                    .as_str()
                    .and_then(|value| value.strip_prefix("\\x"))
                    .and_then(RefundLotId::from_hex)
                    .is_some_and(|id| {
                        change.row.get("refund_lot_id")
                            == Some(&df_commerce::plan::Value::Bytes(id.as_bytes().to_vec()))
                    })
        });
        if is_manual {
            change.row = std::mem::take(&mut change.row).text("state", "manual_pending");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use df_commerce::ledger::AccountCode;

    fn taxed_snapshot(principal: u64, tax: u64) -> RefundLotSnapshot {
        RefundLotSnapshot {
            payer: PayerId::from_array([1; 16]),
            currency: CurrencyTag::USD,
            refund: RefundId::from_array([2; 16]),
            refund_state: "pending".to_owned(),
            refund_revision: 1,
            refund_lot: RefundLotId::from_array([3; 16]),
            lot: LotId::from_array([4; 16]),
            lot_state: LotState::Active,
            lot_original_micro_dollars: principal,
            lot_refunded_micro_dollars: 0,
            lot_charged_back_micro_dollars: 0,
            lot_revision: 1,
            principal_micro_dollars: principal,
            tax_micro_dollars: tax,
            tax_jurisdiction: (tax > 0).then(|| "US-FL".to_owned()),
            processor: Some("stripe".to_owned()),
            state: "pending".to_owned(),
            object_revision: 1,
            revision: 1,
            siblings_paid: true,
            payment_ref: Some("pay_taxed".to_owned()),
            payment_refunded_total_micro_dollars: 0,
            payment_object_revision: 1,
            payment_revision: 1,
            outbox_attempts: 0,
            outbox_revision: 1,
        }
    }

    #[test]
    fn taxed_refund_payout_matches_clearing_credit_and_rejects_overflow() {
        let snapshot = taxed_snapshot(20_000_000, 1_400_000);
        let payout = refund_payout_micro_dollars(&snapshot).expect("principal + tax");
        assert_eq!(payout, 21_400_000);

        let plan = plan_refund_paid(
            &snapshot,
            &RefundPaidRequest {
                event_id: EventId::from_array([5; 16]),
                entry_id: EntryId::from_array([6; 16]),
                processor_refund_ref: "re_taxed".to_owned(),
                now_ms: 1_700_000_000_000,
            },
        )
        .expect("taxed refund plan")
        .expect("plan emitted");
        let clearing_credit = plan.entries[0]
            .lines
            .iter()
            .find(|line| line.key.code == AccountCode::ProcessorClearing)
            .expect("clearing credit line");
        assert_eq!(clearing_credit.amount_micro_dollars.unsigned_abs(), payout);

        let overflow = taxed_snapshot(u64::MAX, 1);
        assert!(matches!(
            refund_payout_micro_dollars(&overflow),
            Err(FinanceError::Refund(RefundRefusal::Arithmetic))
        ));
    }

    #[test]
    fn refund_payout_rejects_sub_cent_remainders() {
        let sub_cent_tax = taxed_snapshot(3_330_000, 233_100);
        assert!(matches!(
            refund_payout_micro_dollars(&sub_cent_tax),
            Err(FinanceError::Refund(RefundRefusal::Arithmetic))
        ));

        let sub_cent_principal = taxed_snapshot(3_330_001, 230_000);
        assert!(matches!(
            refund_payout_micro_dollars(&sub_cent_principal),
            Err(FinanceError::Refund(RefundRefusal::Arithmetic))
        ));

        let whole_cent = taxed_snapshot(3_330_000, 230_000);
        assert_eq!(refund_payout_micro_dollars(&whole_cent).unwrap(), 3_560_000);
    }
}
