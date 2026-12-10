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
//! for (`unbooked_micro_dollars`, or a part the lot no longer counts as extinguished) is booked as
//! a recovered loss and raises a `dispute_correction_unbooked` review row for an operator.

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
#[derive(Debug, Clone)]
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
    /// chargeback-loss expense in its own entry (`unbooked_entry_id`) and raised as a review row an
    /// operator resolves; it never changes what the lot counts as charged back.
    pub unbooked_micro_dollars: u64,
    /// The entry of the unbooked part, when there is one.
    pub unbooked_entry_id: EntryId,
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
    let restored = credit
        .checked_add(held_back)
        .ok_or(DisputeRefusal::Arithmetic)?;
    if restored > 0 {
        let effective_cap =
            crate::margin::clamped_balance_cap_micro_usd(snapshot.balance_cap_micro_dollars);
        let projected = snapshot
            .payer_liability_micro_dollars
            .checked_add(restored)
            .ok_or(DisputeRefusal::BalanceCapExceeded)?;
        if projected > effective_cap {
            return Err(DisputeRefusal::BalanceCapExceeded);
        }
    }
    // The explained parts reduce what the lot counts as charged back, never below zero; what
    // they cannot account for (beyond what the lot counts as extinguished or charged back, or
    // `unbooked_micro_dollars`) is booked apart as a recovered loss and reviewed, and leaves the
    // lot's counters to the losses that took it.
    let loss = request.restore_loss_micro_dollars.min(
        snapshot
            .lot
            .charged_back_micro_dollars
            .saturating_sub(restored),
    );
    let explained = restored
        .checked_add(loss)
        .ok_or(DisputeRefusal::Arithmetic)?;
    let beyond_explained = [
        request.restore_credit_micro_dollars - credit,
        request.restore_held_back_micro_dollars - held_back,
        request.restore_loss_micro_dollars - loss,
        request.unbooked_micro_dollars,
    ];
    let unbooked = beyond_explained
        .into_iter()
        .try_fold(0_u64, u64::checked_add)
        .ok_or(DisputeRefusal::Arithmetic)?;
    if explained == 0 && unbooked == 0 {
        return Ok(None);
    }
    let keys = Keys::new(snapshot.currency);
    let charged_back = snapshot
        .lot
        .charged_back_micro_dollars
        .saturating_sub(explained);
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
            .uint("extinguished_micro_dollars", extinguished - restored),
        snapshot.lot.revision,
    ));
    if held_back > 0 {
        let (reopened, not_reopened) = crate::hold_back::reopen_reviews_for_correction(
            snapshot,
            request.event_id,
            &request.dispute_ref,
            held_back,
            request.now_ms,
        )?;
        plan.changes.extend(reopened);
        // Held-back credit no settlement of this dispute stood for (a loss booked before reviews
        // were settled) gets a review row of its own, so it stays releasable.
        if not_reopened > 0 {
            plan.changes.push(review_raise(
                snapshot,
                request,
                &format!("{}:held_back", request.dispute_ref),
                ReviewReason::ExternalRefundOverAvailable,
                not_reopened,
            )?);
        }
    }
    if unbooked > 0 {
        plan.changes.push(review_raise(
            snapshot,
            request,
            &request.dispute_ref,
            ReviewReason::DisputeCorrectionUnbooked,
            unbooked,
        )?);
    }
    let anchor = (
        ExternalRefKind::ProcessorDispute,
        format!("{}|{}", request.processor, request.dispute_ref),
    );
    if explained > 0 {
        let mut lines = vec![Line::debit(keys.clearing(&request.processor), explained)?];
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
            external_ref: Some(anchor.clone()),
            stream: (StreamKind::Payer, *snapshot.payer.as_bytes()),
            effective_at_ms: request.now_ms,
            reason: EntryReason::DisputeResolved,
            actor: Actor::System,
            correlation: Correlation::default(),
            lines,
        });
    }
    if unbooked > 0 {
        // Its own entry: the recovered loss the loss's parts cannot account for.
        plan.entries.push(JournalEntry {
            entry_id: request.unbooked_entry_id,
            kind: EntryKind::DisputeRecovery,
            business_key: business_key(
                "dispute_correction_unbooked",
                &[
                    request.processor.as_bytes(),
                    request.dispute_ref.as_bytes(),
                    request.correction_key.as_bytes(),
                ],
            ),
            external_ref: Some(anchor),
            stream: (StreamKind::Payer, *snapshot.payer.as_bytes()),
            effective_at_ms: request.now_ms,
            reason: EntryReason::DisputeResolved,
            actor: Actor::System,
            correlation: Correlation::default(),
            lines: vec![
                Line::debit(keys.clearing(&request.processor), unbooked)?,
                Line::credit(keys.chargeback_loss(&request.processor), unbooked)?,
            ],
        });
    }
    plan.check().map_err(DisputeRefusal::Plan)?;
    Ok(Some(plan))
}

/// A review row a correction raises: the row `refund_ref` names, raised by `amount` and open again,
/// or a new one of `reason` on the lot.
fn review_raise(
    snapshot: &DisputeSnapshot,
    request: &DisputeCorrectionRequest,
    refund_ref: &str,
    reason: ReviewReason,
    amount: u64,
) -> Result<RowChange, DisputeRefusal> {
    let existing = snapshot
        .reviews
        .iter()
        .find(|row| row.processor == request.processor && row.refund_ref == refund_ref);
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
                        .checked_add(amount)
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
                .text("refund_ref", refund_ref)
                .bytes("payer_account_id", snapshot.payer.as_bytes())
                .bytes("lot_id", snapshot.lot.lot.as_bytes())
                .text("reason", reason.label())
                .uint("shortfall_micro_dollars", amount)
                .int("raised_at_ms", request.now_ms),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finance_ids::{LotId, PayerId};
    use crate::ledger::CurrencyTag;
    use crate::margin::{
        DEFAULT_PILOT_BALANCE_CAP_MICRO_USD, FINCEN_CLOSED_LOOP_MAX_MICRO_USD, MICRO_USD_PER_DOLLAR,
    };
    use crate::snapshot::LotRow;

    fn snapshot_with_balance(liability: u64, cap: u64) -> DisputeSnapshot {
        let payer = PayerId::from_array([4; 16]);
        let lot = LotId::from_array([5; 16]);
        DisputeSnapshot {
            payer,
            currency: CurrencyTag::USD,
            lot: LotRow {
                lot,
                payer,
                class: LotClass::Purchased,
                promo_source: None,
                processor: Some("stripe".to_owned()),
                tax_jurisdiction: None,
                currency: CurrencyTag::USD,
                state: LotState::Active,
                original_micro_dollars: 50 * MICRO_USD_PER_DOLLAR,
                consumed_micro_dollars: 0,
                refunded_micro_dollars: 0,
                charged_back_micro_dollars: 50 * MICRO_USD_PER_DOLLAR,
                extinguished_micro_dollars: 50 * MICRO_USD_PER_DOLLAR,
                held_back_owed_micro_dollars: 0,
                created_at_ms: 1,
                revision: 1,
            },
            available_micro_dollars: 0,
            frozen_micro_dollars: 0,
            held_back_micro_dollars: 0,
            reviews: Vec::new(),
            dispute_settlements: Vec::new(),
            allocations: Vec::new(),
            refund_lots: Vec::new(),
            dispute_exists: true,
            dispute_open: false,
            dispute_revision: 1,
            disputed_micro_dollars: 50 * MICRO_USD_PER_DOLLAR,
            payment_ref: Some("pay_1".to_owned()),
            payment_disputed_micro_dollars: 50 * MICRO_USD_PER_DOLLAR,
            payment_object_revision: 1,
            payment_revision: 1,
            payer_liability_micro_dollars: liability,
            balance_cap_micro_dollars: cap,
        }
    }

    fn request(restore_credit: u64) -> DisputeCorrectionRequest {
        DisputeCorrectionRequest {
            event_id: EventId::from_array([1; 16]),
            entry_id: EntryId::from_array([2; 16]),
            processor: "stripe".to_owned(),
            dispute_ref: "dp_1".to_owned(),
            correction_key: "corr_1".to_owned(),
            restore_credit_micro_dollars: restore_credit,
            restore_held_back_micro_dollars: 0,
            restore_loss_micro_dollars: 0,
            unbooked_micro_dollars: 0,
            unbooked_entry_id: EntryId::from_array([3; 16]),
            now_ms: 100,
        }
    }

    #[test]
    fn dispute_correction_refuses_when_restoring_credit_exceeds_pilot_or_fincen_cap() {
        let pilot = DEFAULT_PILOT_BALANCE_CAP_MICRO_USD;
        let at_pilot = snapshot_with_balance(pilot - 5 * MICRO_USD_PER_DOLLAR, pilot);
        assert!(plan_dispute_correction(&at_pilot, &request(5 * MICRO_USD_PER_DOLLAR)).is_ok());
        assert_eq!(
            plan_dispute_correction(&at_pilot, &request(6 * MICRO_USD_PER_DOLLAR)),
            Err(DisputeRefusal::BalanceCapExceeded)
        );

        let hard = FINCEN_CLOSED_LOOP_MAX_MICRO_USD;
        let misconfigured_cap = 5_000 * MICRO_USD_PER_DOLLAR;
        let at_hard = snapshot_with_balance(hard, misconfigured_cap);
        assert_eq!(
            plan_dispute_correction(&at_hard, &request(MICRO_USD_PER_DOLLAR)),
            Err(DisputeRefusal::BalanceCapExceeded)
        );
    }
}
