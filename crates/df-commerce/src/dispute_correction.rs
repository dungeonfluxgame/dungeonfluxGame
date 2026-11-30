//! A dispute's outcome corrected after the loss was booked (planning/finance-ledger-research.md
//! 14.2): the processor reverses or reduces a loss it had decided. The cash that comes back is
//! booked by a compensating `dispute_correction` entry against the loss's own dispute, never an
//! edit of the first. What that one loss took from credit (`restore_credit_micro_dollars`) returns
//! to the payer's available credit; what it took from held-back credit
//! (`restore_held_back_micro_dollars`, #1974) returns to held-back, never to the spendable wallet,
//! because its cash already went back to the payer; what it found already consumed
//! (`restore_loss_micro_dollars`) returns to the chargeback-loss expense it was booked to, because
//! consumed service cannot be given back as credit. All come from the loss itself, never from the
//! lot's totals, so another dispute's loss on the same lot is never touched. What the loss took
//! from a pending refund (the refund was cancelled by the loss) returns as available credit too.
//!
//! A correction never blocks the payment's settlement: cash the loss's own parts cannot account
//! for (`unbooked_micro_dollars`, or a part the lot no longer counts as extinguished) is booked as a
//! recovered loss and raises a `dispute_correction_unbooked` review row for an operator.

use crate::digest::business_key;
use crate::dispute::{DisputeRefusal, DisputeSnapshot};
use crate::finance_ids::{EntryId, EventId};
use crate::funding::{LotClass, LotState};
use crate::hold_back::{ReviewReason, ReviewStatus};
use crate::keys::Keys;
use crate::ledger::{
    Actor, Correlation, EntryKind, EntryReason, ExternalRefKind, JournalEntry, Line, StreamKind,
};
use crate::plan::{ChangeKind, EventKind, FinancePlan, Row, RowChange};

/// One correction of the loss booked under `dispute_ref`.
#[derive(Clone, Debug)]
pub struct DisputeCorrectionRequest {
    pub event_id: EventId,
    pub entry_id: EntryId,
    pub processor: String,
    /// The loss's own dispute reference, against which the entry is anchored.
    pub dispute_ref: String,
    /// Names this correction uniquely (the amount already restored on that loss), so a replay
    /// books nothing twice.
    pub correction_key: String,
    /// What that loss took from credit and the correction returns to the payer.
    pub restore_credit_micro_dollars: u64,
    /// What that loss took from held-back credit and the correction returns to held-back.
    pub restore_held_back_micro_dollars: u64,
    /// What that loss found consumed and the correction returns to the chargeback-loss expense.
    pub restore_loss_micro_dollars: u64,
    /// Cash the processor gave back that the loss's own parts do not account for: booked to the
    /// chargeback-loss expense and raised as a review row an operator resolves.
    pub unbooked_micro_dollars: u64,
    pub now_ms: i64,
}

/// The plan that books the correction; `Ok(None)` when there is nothing to return.
pub fn plan_dispute_correction(
    snapshot: &DisputeSnapshot,
    request: &DisputeCorrectionRequest,
) -> Result<Option<FinancePlan>, DisputeRefusal> {
    if snapshot.lot.processor.as_deref() != Some(request.processor.as_str())
        || snapshot.lot.class != LotClass::Purchased
        || !snapshot.dispute_exists
    {
        return Err(DisputeRefusal::LotNotPurchased);
    }
    let extinguished = snapshot.lot.extinguished_micro_dollars;
    let credit = request.restore_credit_micro_dollars.min(extinguished);
    let held_back = request
        .restore_held_back_micro_dollars
        .min(extinguished - credit);
    // What the lot no longer counts as extinguished cannot come back as credit: it is reviewed.
    let unbooked = (request.restore_credit_micro_dollars - credit)
        .checked_add(request.restore_held_back_micro_dollars - held_back)
        .and_then(|beyond| beyond.checked_add(request.unbooked_micro_dollars))
        .ok_or(DisputeRefusal::Arithmetic)?;
    let loss = request
        .restore_loss_micro_dollars
        .checked_add(unbooked)
        .ok_or(DisputeRefusal::Arithmetic)?;
    let restored = credit
        .checked_add(held_back)
        .ok_or(DisputeRefusal::Arithmetic)?;
    let total = restored
        .checked_add(loss)
        .ok_or(DisputeRefusal::Arithmetic)?;
    if total == 0 {
        return Ok(None);
    }
    let keys = Keys::new(snapshot.currency);
    // Cash beyond what the lot counts as charged back is the unbooked part reviewed above; the
    // counter never goes below zero and the correction is never refused for it.
    let charged_back = snapshot
        .lot
        .charged_back_micro_dollars
        .saturating_sub(total);
    let state = if snapshot.lot.state == LotState::ChargedBack
        && charged_back
            .checked_add(snapshot.lot.refunded_micro_dollars)
            .ok_or(DisputeRefusal::Arithmetic)?
            < snapshot.lot.original_micro_dollars
    {
        "active"
    } else {
        snapshot.lot.state.label()
    };
    let mut plan = FinancePlan::new(request.event_id, EventKind::DisputeCorrected);
    plan.changes
        .push(RowChange::key(&keys.clearing(&request.processor)));
    plan.changes
        .push(RowChange::key(&keys.chargeback_loss(&request.processor)));
    plan.changes.push(RowChange::update(
        ChangeKind::FundingLotDisputeUpdate,
        Row::new()
            .bytes("lot_id", snapshot.lot.lot.as_bytes())
            .text("state", state)
            .uint("charged_back_micro_dollars", charged_back)
            .uint(
                "extinguished_micro_dollars",
                snapshot.lot.extinguished_micro_dollars - restored,
            ),
        snapshot.lot.revision,
    ));
    if held_back > 0 {
        plan.changes
            .extend(crate::hold_back::reopen_reviews_for_correction(
                snapshot,
                request.event_id,
                held_back,
                request.now_ms,
            )?);
    }
    if unbooked > 0 {
        plan.changes
            .push(unbooked_review(snapshot, request, unbooked)?);
    }
    let mut lines = vec![Line::debit(keys.clearing(&request.processor), total)?];
    if credit > 0 {
        lines.push(Line::credit(
            keys.available(LotClass::Purchased, snapshot.payer, snapshot.lot.lot),
            credit,
        )?);
    }
    if held_back > 0 {
        lines.push(Line::credit(
            keys.held_back(snapshot.payer, snapshot.lot.lot),
            held_back,
        )?);
    }
    if loss > 0 {
        lines.push(Line::credit(
            keys.chargeback_loss(&request.processor),
            loss,
        )?);
    }
    plan.entries.push(JournalEntry {
        entry_id: request.entry_id,
        kind: EntryKind::DisputeCorrection,
        business_key: business_key(
            "dispute_correction",
            &[
                request.processor.as_bytes(),
                request.dispute_ref.as_bytes(),
                request.correction_key.as_bytes(),
            ],
        ),
        external_ref: Some((
            ExternalRefKind::ProcessorDispute,
            format!("{}|{}", request.processor, request.dispute_ref),
        )),
        stream: (StreamKind::Payer, *snapshot.payer.as_bytes()),
        effective_at_ms: request.now_ms,
        reason: EntryReason::DisputeResolved,
        actor: Actor::System,
        correlation: Correlation::default(),
        lines,
    });
    plan.check().map_err(DisputeRefusal::Plan)?;
    Ok(Some(plan))
}

/// The review row of cash a correction could not account for: the loss's own row, raised by
/// `unbooked` and open again, or a new one keyed by the loss's dispute reference.
fn unbooked_review(
    snapshot: &DisputeSnapshot,
    request: &DisputeCorrectionRequest,
    unbooked: u64,
) -> Result<RowChange, DisputeRefusal> {
    let existing = snapshot
        .reviews
        .iter()
        .find(|row| row.processor == request.processor && row.refund_ref == request.dispute_ref);
    Ok(match existing {
        Some(review) => RowChange::update(
            ChangeKind::AccountReviewUpdate,
            Row::new()
                .text("processor", &review.processor)
                .text("refund_ref", &review.refund_ref)
                .uint(
                    "shortfall_micro_dollars",
                    review
                        .shortfall_micro_dollars
                        .checked_add(unbooked)
                        .ok_or(DisputeRefusal::Arithmetic)?,
                )
                .text("status", ReviewStatus::Open.label())
                .opt_int("resolved_at_ms", None),
            review.revision,
        ),
        None => RowChange::insert(
            ChangeKind::AccountReviewInsert,
            Row::new()
                .text("processor", &request.processor)
                .text("refund_ref", &request.dispute_ref)
                .bytes("payer_account_id", snapshot.payer.as_bytes())
                .bytes("lot_id", snapshot.lot.lot.as_bytes())
                .text("reason", ReviewReason::DisputeCorrectionUnbooked.label())
                .uint("shortfall_micro_dollars", unbooked)
                .int("raised_at_ms", request.now_ms),
        ),
    })
}
