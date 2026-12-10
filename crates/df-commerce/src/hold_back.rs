//! Credit kept back after an external refund larger than the available credit (owner decision
//! 2026-11-30, #1974; planning/finance-ledger-research.md 14.4 and 16.14).
//!
//! `external_refund::plan_external_refund` leaves the allocated and reserved credit of a lot alone,
//! so a table in play keeps its funded pot, and records the part of the refund the company absorbed
//! on the lot (`held_back_owed_micro_dollars`) and on a review row. The database books credit that
//! later returns to the lot's available key, by any path, to `purchased_held_back` up to that
//! amount (the `held_back` entry, written by `finance.hold_back_sweep` at the end of every
//! `commit_event`). Held-back credit leaves in two ways: an operator resolves the review with
//! [`plan_review_resolution`], which releases it to the wallet, or a dispute loss extinguishes it
//! (`dispute::plan_dispute_close`); a corrected loss gives it back to held-back
//! (`dispute_correction`). The database accepts an operator's resolution only through
//! `finance.resolve_account_review`, which only the operator role may call (equation HB9).
//!
//! The database keeps one balance per lot (equation HB13, migration 0080): the open part of the
//! lot's external-refund reviews equals its held-back credit plus what it still owes. So a dispute
//! loss that extinguishes held-back credit settles that much of the open reviews in the same
//! posting, as the system with reason `dispute_lost` ([`settle_reviews_for_loss`]), and a
//! correction that gives held-back credit back reopens as much ([`reopen_reviews_for_correction`]).

use crate::digest::business_key;
use crate::dispute::{DisputeRefusal, DisputeSnapshot};
use crate::finance_ids::{EntryId, EventId, LotId, OperationKey, PayerId};
use crate::funding::LotClass;
use crate::keys::Keys;
use crate::ledger::{
    Actor, Correlation, EntryKind, EntryReason, ExternalRefKind, JournalEntry, Line, StreamKind,
};
use crate::plan::{ChangeKind, EventKind, FinancePlan, Row, RowChange};

/// The state of a review row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewStatus {
    /// Some of the shortfall is not yet resolved by an operator.
    Open,
    /// An operator resolved the whole shortfall.
    Resolved,
}

impl ReviewStatus {
    /// The code stored in `finance.account_review.status`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Resolved => "resolved",
        }
    }

    /// The status a stored code names, `None` for any other text.
    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "open" => Some(Self::Open),
            "resolved" => Some(Self::Resolved),
            _ => None,
        }
    }
}

/// Why a review row was raised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewReason {
    /// An external refund larger than the available credit: the company absorbed the shortfall,
    /// which is held back from credit the lot later frees.
    ExternalRefundOverAvailable,
    /// A corrected dispute gave back cash its booked losses do not account for; the cash was
    /// booked as a recovered loss and an operator reviews it. Nothing is owed or held back for it.
    DisputeCorrectionUnbooked,
}

impl ReviewReason {
    /// The code stored in `finance.account_review.reason`.
    pub fn label(self) -> &'static str {
        match self {
            Self::ExternalRefundOverAvailable => "external_refund_over_available",
            Self::DisputeCorrectionUnbooked => "dispute_correction_unbooked",
        }
    }

    /// The reason a stored code names, `None` for any other text.
    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "external_refund_over_available" => Some(Self::ExternalRefundOverAvailable),
            "dispute_correction_unbooked" => Some(Self::DisputeCorrectionUnbooked),
            _ => None,
        }
    }
}

/// One `finance.account_review` row: an external refund the available credit could not cover, or
/// a dispute correction an operator reviews.
#[derive(Debug, Clone)]
pub struct AccountReviewRow {
    /// The processor that paid the refund.
    pub processor: String,
    /// The processor refund, as `<payment>:<refund id>`; one row per processor refund. The row an
    /// upgrade or an older build's posting raised for a payment's earlier bookings, which the
    /// journal cannot attribute to a refund id, is `legacy:<payment>`. A correction review is keyed
    /// by the loss's dispute reference.
    pub refund_ref: String,
    /// Why the row was raised.
    pub reason: ReviewReason,
    /// The payer whose credit the refund drew on.
    pub payer: PayerId,
    /// The purchased lot the refund was paid against.
    pub lot: LotId,
    /// The part of the refund the company absorbed (the sum over the refund's bookings).
    pub shortfall_micro_dollars: u64,
    /// How much of the shortfall an operator has resolved.
    pub resolved_micro_dollars: u64,
    /// Whether the whole shortfall is resolved.
    pub status: ReviewStatus,
    /// When the refund was observed and the row raised.
    pub raised_at_ms: i64,
    /// The row's compare-and-set revision.
    pub revision: i64,
}

impl AccountReviewRow {
    /// The part of the shortfall no operator has resolved yet; `None` for a row whose resolved
    /// amount exceeds its shortfall (a malformed row, refused rather than wrapped).
    pub fn open_micro_dollars(&self) -> Option<u64> {
        self.shortfall_micro_dollars
            .checked_sub(self.resolved_micro_dollars)
    }
}

/// An operator's resolution of one review row.
#[derive(Debug, Clone)]
pub struct ReviewResolutionRequest {
    /// The event of this resolution.
    pub event_id: EventId,
    /// The release entry, when the resolution releases credit.
    pub entry_id: EntryId,
    /// The caller's operation: a retry with the same id applies nothing again.
    pub operation_id: OperationKey,
    /// The review row's processor.
    pub processor: String,
    /// The review row's processor refund.
    pub refund_ref: String,
    /// How much of the open shortfall this resolution covers; the part of it that the release below
    /// does not return stops being owed as hold-back.
    pub covered_micro_dollars: u64,
    /// How much held-back credit goes back to the wallet; at most what is covered and held back.
    pub release_micro_dollars: u64,
    /// The operator who decided.
    pub actor_id: [u8; 16],
    /// The support case the operator acted under.
    pub case_ref: String,
    /// The approver, when one is needed; never the operator.
    pub approver_id: Option<[u8; 16]>,
    /// When the operator decided.
    pub now_ms: i64,
}

/// Resolves part or all of a review: releases `release_micro_dollars` of the lot's held-back credit
/// to available, lowers the lot's owed hold-back by the covered amount the release did not return,
/// moves the review row and records the operator's decision (actor, case, amounts, operation).
/// A release of nothing posts no entry. A correction review (`DisputeCorrectionUnbooked`) holds
/// nothing back: it resolves without a release and leaves the owed amount alone. `Ok(None)` for a
/// review that is already resolved. All arithmetic is checked: a malformed row is refused, never
/// wrapped.
pub fn plan_review_resolution(
    snapshot: &DisputeSnapshot,
    request: &ReviewResolutionRequest,
) -> Result<Option<FinancePlan>, DisputeRefusal> {
    if snapshot.lot.class != LotClass::Purchased {
        return Err(DisputeRefusal::LotNotPurchased);
    }
    let review = snapshot
        .reviews
        .iter()
        .find(|row| row.processor == request.processor && row.refund_ref == request.refund_ref)
        .ok_or(DisputeRefusal::ReviewUnknown)?;
    if review.status == ReviewStatus::Resolved {
        return Ok(None);
    }
    let open = review
        .open_micro_dollars()
        .ok_or(DisputeRefusal::ResolutionOutOfRange)?;
    let holds_back = review.reason == ReviewReason::ExternalRefundOverAvailable;
    if !holds_back && request.release_micro_dollars > 0 {
        return Err(DisputeRefusal::ResolutionOutOfRange);
    }
    let owed_drop = if holds_back {
        request
            .covered_micro_dollars
            .checked_sub(request.release_micro_dollars)
            .ok_or(DisputeRefusal::ResolutionOutOfRange)?
    } else {
        0
    };
    if request.covered_micro_dollars == 0
        || request.covered_micro_dollars > open
        || request.release_micro_dollars > snapshot.held_back_micro_dollars
        || owed_drop > snapshot.lot.held_back_owed_micro_dollars
    {
        return Err(DisputeRefusal::ResolutionOutOfRange);
    }
    let resolved = review
        .resolved_micro_dollars
        .checked_add(request.covered_micro_dollars)
        .ok_or(DisputeRefusal::Arithmetic)?;
    let owed = snapshot
        .lot
        .held_back_owed_micro_dollars
        .checked_sub(owed_drop)
        .ok_or(DisputeRefusal::ResolutionOutOfRange)?;
    let done = resolved == review.shortfall_micro_dollars;
    let keys = Keys::new(snapshot.currency);
    let event_kind = if request.release_micro_dollars > 0 {
        EventKind::HeldBackReleased
    } else {
        EventKind::AccountReviewResolved
    };
    let mut plan = FinancePlan::new(request.event_id, event_kind);
    if holds_back {
        plan.changes.push(RowChange::update(
            ChangeKind::FundingLotRefundUpdate,
            Row::new()
                .bytes("lot_id", snapshot.lot.lot.as_bytes())
                .uint("held_back_owed_micro_dollars", owed),
            snapshot.lot.revision,
        ));
    }
    let status = if done {
        ReviewStatus::Resolved
    } else {
        ReviewStatus::Open
    };
    let mut review_row = Row::new()
        .text("processor", &review.processor)
        .text("refund_ref", &review.refund_ref)
        .uint("resolved_micro_dollars", resolved)
        .text("status", status.label());
    if done {
        review_row = review_row.int("resolved_at_ms", request.now_ms);
    }
    plan.changes.push(RowChange::update(
        ChangeKind::AccountReviewUpdate,
        review_row,
        review.revision,
    ));
    plan.changes.push(RowChange::insert(
        ChangeKind::AccountReviewResolutionInsert,
        Row::new()
            .bytes("operation_id", request.operation_id.as_bytes())
            .text("processor", &review.processor)
            .text("refund_ref", &review.refund_ref)
            .text("actor_kind", "operator")
            .text("reason", "operator_decision")
            .bytes("actor_id", &request.actor_id)
            .text("case_ref", &request.case_ref)
            .opt_bytes(
                "approver_id",
                request.approver_id.as_ref().map(|id| &id[..]),
            )
            .uint("covered_micro_dollars", request.covered_micro_dollars)
            .uint("released_micro_dollars", request.release_micro_dollars)
            .int("resolved_at_ms", request.now_ms),
    ));
    if request.release_micro_dollars > 0 {
        plan.entries.push(JournalEntry {
            entry_id: request.entry_id,
            kind: EntryKind::HeldBackRelease,
            business_key: business_key(
                "held_back_release",
                &[
                    request.processor.as_bytes(),
                    request.refund_ref.as_bytes(),
                    &resolved.to_be_bytes(),
                ],
            ),
            external_ref: Some((ExternalRefKind::SupportCase, request.case_ref.clone())),
            stream: (StreamKind::Payer, *snapshot.payer.as_bytes()),
            effective_at_ms: request.now_ms,
            reason: EntryReason::HeldBackReleased,
            actor: Actor::Operator {
                actor_id: request.actor_id,
                case_ref: request.case_ref.clone(),
                approver_id: request.approver_id,
            },
            correlation: Correlation::default(),
            lines: vec![
                Line::debit(
                    keys.held_back(snapshot.payer, snapshot.lot.lot),
                    request.release_micro_dollars,
                )?,
                Line::credit(
                    keys.available(LotClass::Purchased, snapshot.payer, snapshot.lot.lot),
                    request.release_micro_dollars,
                )?,
            ],
        });
    }
    plan.check().map_err(DisputeRefusal::Plan)?;
    Ok(Some(plan))
}

/// Which way the system moves the open part of a lot's reviews.
#[derive(Clone, Copy)]
enum SystemMove {
    /// A dispute loss extinguished held-back credit: settle as much of the open shortfall.
    Settle,
    /// A correction gave held-back credit back: reopen as much of what was resolved.
    Reopen,
}

/// What one dispute's losses settled on one review row, net of what its corrections reopened: the
/// most a correction of that dispute may reopen there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisputeSettlement {
    /// The review row's processor.
    pub processor: String,
    /// The review row's processor refund.
    pub refund_ref: String,
    /// What the dispute settled there and its corrections have not reopened.
    pub micro_dollars: u64,
}

/// The review changes of a dispute loss (`dispute_ref`) that extinguished `amount` of the lot's
/// held-back credit: that much of the open external-refund reviews is settled, newest key first,
/// each with a resolution row of the system (reason `dispute_lost`, the dispute named, nothing
/// released). The database's balance (HB13) then still holds: open reviews = held-back + owed.
pub fn settle_reviews_for_loss(
    snapshot: &DisputeSnapshot,
    event_id: EventId,
    dispute_ref: &str,
    amount: u64,
    now_ms: i64,
) -> Result<Vec<RowChange>, DisputeRefusal> {
    let (changes, remaining) = system_review_changes(
        snapshot,
        event_id,
        dispute_ref,
        amount,
        now_ms,
        SystemMove::Settle,
    )?;
    if remaining > 0 {
        // The reviews no longer balance the lot's held-back credit: the database would refuse.
        return Err(DisputeRefusal::Arithmetic);
    }
    Ok(changes)
}

/// The review changes of a correction of `dispute_ref` that gave `amount` of held-back credit back:
/// what that same dispute's losses settled (`DisputeSnapshot::dispute_settlements`) is reopened,
/// newest key first, each with a resolution row of the system (reason `dispute_corrected`). An
/// operator's resolution and another dispute's settlement are never reopened. Returns the changes
/// and the part of `amount` no settlement of this dispute could take back.
pub fn reopen_reviews_for_correction(
    snapshot: &DisputeSnapshot,
    event_id: EventId,
    dispute_ref: &str,
    amount: u64,
    now_ms: i64,
) -> Result<(Vec<RowChange>, u64), DisputeRefusal> {
    system_review_changes(
        snapshot,
        event_id,
        dispute_ref,
        amount,
        now_ms,
        SystemMove::Reopen,
    )
}

fn system_review_changes(
    snapshot: &DisputeSnapshot,
    event_id: EventId,
    dispute_ref: &str,
    amount: u64,
    now_ms: i64,
    direction: SystemMove,
) -> Result<(Vec<RowChange>, u64), DisputeRefusal> {
    let mut remaining = amount;
    let mut changes = Vec::new();
    for review in snapshot.reviews.iter().rev() {
        if remaining == 0 {
            break;
        }
        if review.reason != ReviewReason::ExternalRefundOverAvailable {
            continue;
        }
        let room = match direction {
            SystemMove::Settle => review
                .open_micro_dollars()
                .ok_or(DisputeRefusal::Arithmetic)?,
            SystemMove::Reopen => snapshot
                .dispute_settlements
                .iter()
                .find(|settled| {
                    settled.processor == review.processor && settled.refund_ref == review.refund_ref
                })
                .map_or(0, |settled| settled.micro_dollars)
                .min(review.resolved_micro_dollars),
        };
        let take = remaining.min(room);
        if take == 0 {
            continue;
        }
        remaining -= take;
        let (resolved, reason) = match direction {
            SystemMove::Settle => (
                review
                    .resolved_micro_dollars
                    .checked_add(take)
                    .ok_or(DisputeRefusal::Arithmetic)?,
                "dispute_lost",
            ),
            SystemMove::Reopen => (review.resolved_micro_dollars - take, "dispute_corrected"),
        };
        let done = resolved == review.shortfall_micro_dollars;
        changes.push(RowChange::update(
            ChangeKind::AccountReviewUpdate,
            Row::new()
                .text("processor", &review.processor)
                .text("refund_ref", &review.refund_ref)
                .uint("resolved_micro_dollars", resolved)
                .text(
                    "status",
                    if done {
                        ReviewStatus::Resolved
                    } else {
                        ReviewStatus::Open
                    }
                    .label(),
                )
                .opt_int("resolved_at_ms", done.then_some(now_ms)),
            review.revision,
        ));
        let operation = business_key(
            "review_system_resolution",
            &[
                event_id.as_bytes(),
                review.processor.as_bytes(),
                review.refund_ref.as_bytes(),
            ],
        );
        changes.push(RowChange::insert(
            ChangeKind::AccountReviewResolutionInsert,
            Row::new()
                .bytes("operation_id", &operation[..16])
                .text("processor", &review.processor)
                .text("refund_ref", &review.refund_ref)
                .text("actor_kind", "system")
                .text("reason", reason)
                .text("dispute_ref", dispute_ref)
                .opt_bytes("actor_id", None)
                .opt_text("case_ref", None)
                .opt_bytes("approver_id", None)
                .uint("covered_micro_dollars", take)
                .uint("released_micro_dollars", 0)
                .int("resolved_at_ms", now_ms),
        ));
    }
    Ok((changes, remaining))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::funding::LotState;
    use crate::ledger::CurrencyTag;
    use crate::snapshot::LotRow;

    fn snapshot(review: AccountReviewRow, owed: u64, held_back: u64) -> DisputeSnapshot {
        let payer = PayerId::from_array([2; 16]);
        let lot = LotId::from_array([1; 16]);
        DisputeSnapshot {
            payer,
            currency: CurrencyTag::USD,
            lot: LotRow {
                lot,
                payer,
                class: LotClass::Purchased,
                promo_source: None,
                processor: Some("fake".to_owned()),
                tax_jurisdiction: None,
                currency: CurrencyTag::USD,
                state: LotState::Active,
                original_micro_dollars: 20,
                consumed_micro_dollars: 0,
                refunded_micro_dollars: 0,
                charged_back_micro_dollars: 0,
                extinguished_micro_dollars: 0,
                held_back_owed_micro_dollars: owed,
                created_at_ms: 1,
                revision: 1,
            },
            available_micro_dollars: 0,
            frozen_micro_dollars: 0,
            held_back_micro_dollars: held_back,
            reviews: vec![review],
            dispute_settlements: Vec::new(),
            allocations: Vec::new(),
            refund_lots: Vec::new(),
            dispute_exists: false,
            dispute_open: false,
            dispute_revision: 1,
            disputed_micro_dollars: 0,
            payment_ref: Some("pay_1".to_owned()),
            payment_disputed_micro_dollars: 0,
            payment_object_revision: 1,
            payment_revision: 1,
            payer_liability_micro_dollars: 0,
            balance_cap_micro_dollars: crate::margin::DEFAULT_PILOT_BALANCE_CAP_MICRO_USD,
        }
    }

    fn review(shortfall: u64, resolved: u64) -> AccountReviewRow {
        AccountReviewRow {
            processor: "fake".to_owned(),
            refund_ref: "pay_1:re_1".to_owned(),
            payer: PayerId::from_array([2; 16]),
            lot: LotId::from_array([1; 16]),
            reason: ReviewReason::ExternalRefundOverAvailable,
            shortfall_micro_dollars: shortfall,
            resolved_micro_dollars: resolved,
            status: ReviewStatus::Open,
            raised_at_ms: 1,
            revision: 1,
        }
    }

    fn request(covered: u64, release: u64) -> ReviewResolutionRequest {
        ReviewResolutionRequest {
            event_id: EventId::from_array([3; 16]),
            entry_id: EntryId::from_array([4; 16]),
            operation_id: OperationKey::from_array([5; 16]),
            processor: "fake".to_owned(),
            refund_ref: "pay_1:re_1".to_owned(),
            covered_micro_dollars: covered,
            release_micro_dollars: release,
            actor_id: [6; 16],
            case_ref: "case-1974".to_owned(),
            approver_id: None,
            now_ms: 10,
        }
    }

    #[test]
    fn a_review_resolved_beyond_its_shortfall_is_refused_without_wrapping() {
        let refused = plan_review_resolution(&snapshot(review(7, 9), 7, 0), &request(1, 0));
        assert_eq!(refused.err(), Some(DisputeRefusal::ResolutionOutOfRange));
    }

    #[test]
    fn a_release_larger_than_the_cover_or_an_owed_drop_beyond_the_debt_is_refused() {
        let larger_release = plan_review_resolution(&snapshot(review(7, 0), 7, 7), &request(3, 4));
        assert_eq!(
            larger_release.err(),
            Some(DisputeRefusal::ResolutionOutOfRange)
        );
        let beyond_debt = plan_review_resolution(&snapshot(review(7, 0), 2, 0), &request(3, 0));
        assert_eq!(
            beyond_debt.err(),
            Some(DisputeRefusal::ResolutionOutOfRange)
        );
    }

    #[test]
    fn a_resolution_records_the_operator_decision_with_its_operation() {
        let plan = plan_review_resolution(&snapshot(review(7, 0), 7, 3), &request(5, 3))
            .expect("plan")
            .expect("open review");
        let recorded = plan
            .changes
            .iter()
            .find(|change| change.kind == ChangeKind::AccountReviewResolutionInsert)
            .expect("resolution row");
        assert_eq!(
            recorded.row.get("operation_id"),
            Some(&crate::plan::Value::Bytes(vec![5; 16]))
        );
        assert_eq!(
            recorded.row.get("covered_micro_dollars"),
            Some(&crate::plan::Value::Int(5))
        );
        assert_eq!(plan.entries.len(), 1, "the release posts one entry");
    }
}
