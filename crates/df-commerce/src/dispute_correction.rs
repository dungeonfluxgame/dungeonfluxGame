//! A dispute's outcome corrected after the loss was booked (planning/finance-ledger-research.md
//! 14.2): the processor reverses or reduces a loss it had decided. The cash that comes back is
//! booked by a compensating `dispute_correction` entry against the loss's own dispute, never an
//! edit of the first. What that one loss took from credit (`restore_credit_micro_dollars`) returns
//! to the payer's available credit; what it took from held-back credit
//! (`restore_held_back_micro_dollars`, #1974) returns to held-back, never to the spendable wallet,
//! because its cash already went back to the payer; what it found already consumed
//! (`restore_loss_micro_dollars`) returns to the chargeback-loss expense it was booked to, because
//! consumed service cannot be given back as credit. All come from the loss itself, never from the
//! lot's totals, so another dispute's loss on the same lot is never touched.

use crate::digest::business_key;
use crate::dispute::{DisputeRefusal, DisputeSnapshot};
use crate::finance_ids::{EntryId, EventId};
use crate::funding::{LotClass, LotState};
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
    let credit = request
        .restore_credit_micro_dollars
        .min(snapshot.lot.extinguished_micro_dollars);
    // Held-back credit the lot no longer counts as extinguished cannot come back: refused, never
    // booked short.
    let held_back = request.restore_held_back_micro_dollars;
    if held_back > snapshot.lot.extinguished_micro_dollars - credit {
        return Err(DisputeRefusal::CorrectionUnbooked);
    }
    let loss = request.restore_loss_micro_dollars;
    let restored = credit
        .checked_add(held_back)
        .ok_or(DisputeRefusal::Arithmetic)?;
    let total = restored
        .checked_add(loss)
        .ok_or(DisputeRefusal::Arithmetic)?;
    if total == 0 || total > snapshot.lot.charged_back_micro_dollars {
        return if total == 0 {
            Ok(None)
        } else {
            Err(DisputeRefusal::Arithmetic)
        };
    }
    let keys = Keys::new(snapshot.currency);
    let charged_back = snapshot.lot.charged_back_micro_dollars - total;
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
