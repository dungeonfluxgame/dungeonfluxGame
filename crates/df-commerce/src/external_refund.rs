//! A refund the processor already paid, observed by the ledger (planning/finance-ledger-research.md
//! 14.4, 16.14). The cash is gone, so the journal records all of it: the part available credit can
//! cover is debited from `purchased_available` and recorded on the lot (`refunded`); the rest
//! (cash already returned for credit that is allocated, reserved or consumed) is debited to
//! `refunds_of_consumed_service`, the company's cost of a refund it cannot take back from the
//! payer's wallet, and the processor clearing account is credited the whole. Allocated and
//! reserved credit is never touched, so a table being played keeps its funded pot; the unfunded
//! part is the company's, recorded once and never again.

use crate::digest::business_key;
use crate::dispute::{DisputeRefusal, DisputeSnapshot};
use crate::finance_ids::{EntryId, EventId};
use crate::funding::LotClass;
use crate::keys::Keys;
use crate::ledger::{
    Actor, Correlation, EntryKind, EntryReason, ExternalRefKind, JournalEntry, Line, StreamKind,
};
use crate::plan::{ChangeKind, EventKind, FinancePlan, Row, RowChange};

/// One observation of a processor refund: `refund_ref` names it uniquely for the processor.
#[derive(Clone, Debug)]
pub struct ExternalRefundRequest {
    pub event_id: EventId,
    pub entry_id: EntryId,
    pub processor: String,
    pub refund_ref: String,
    /// The cash the processor returned that is not yet in the journal.
    pub amount_micro_dollars: u64,
    pub now_ms: i64,
}

/// The plan that books the whole refund: what available credit covers against the lot, the rest as
/// the company's cost. `Ok(None)` only for a refund of nothing.
pub fn plan_external_refund(
    snapshot: &DisputeSnapshot,
    request: &ExternalRefundRequest,
) -> Result<Option<FinancePlan>, DisputeRefusal> {
    if snapshot.lot.processor.as_deref() != Some(request.processor.as_str())
        || snapshot.lot.class != LotClass::Purchased
    {
        return Err(DisputeRefusal::LotNotPurchased);
    }
    if request.amount_micro_dollars == 0 {
        return Ok(None);
    }
    // The entry is anchored to the processor's payment, which names the payer's stream.
    let payment_ref = snapshot
        .payment_ref
        .as_deref()
        .ok_or(DisputeRefusal::LotNotPurchased)?;
    let funded = request
        .amount_micro_dollars
        .min(snapshot.available_micro_dollars);
    let unfunded = request.amount_micro_dollars - funded;
    let keys = Keys::new(snapshot.currency);
    let mut plan = FinancePlan::new(request.event_id, EventKind::ExternalRefundApplied);
    plan.changes
        .push(RowChange::key(&keys.clearing(&request.processor)));
    let mut lines = Vec::new();
    if funded > 0 {
        lines.push(Line::debit(
            keys.available(LotClass::Purchased, snapshot.payer, snapshot.lot.lot),
            funded,
        )?);
        plan.changes.push(RowChange::update(
            ChangeKind::FundingLotRefundUpdate,
            Row::new()
                .bytes("lot_id", snapshot.lot.lot.as_bytes())
                .uint(
                    "refunded_micro_dollars",
                    snapshot
                        .lot
                        .refunded_micro_dollars
                        .checked_add(funded)
                        .ok_or(DisputeRefusal::Arithmetic)?,
                ),
            snapshot.lot.revision,
        ));
    }
    if unfunded > 0 {
        lines.push(Line::debit(keys.refunds_of_consumed_service(), unfunded)?);
    }
    lines.push(Line::credit(
        keys.clearing(&request.processor),
        request.amount_micro_dollars,
    )?);
    plan.entries.push(JournalEntry {
        entry_id: request.entry_id,
        kind: EntryKind::ExternalRefund,
        business_key: business_key(
            "external_refund",
            &[request.processor.as_bytes(), request.refund_ref.as_bytes()],
        ),
        external_ref: Some((
            ExternalRefKind::ProcessorRefund,
            format!("{}|{payment_ref}", request.processor),
        )),
        stream: (StreamKind::Payer, *snapshot.payer.as_bytes()),
        effective_at_ms: request.now_ms,
        reason: EntryReason::RefundPaid,
        actor: Actor::System,
        correlation: Correlation::default(),
        lines,
    });
    plan.check().map_err(DisputeRefusal::Plan)?;
    Ok(Some(plan))
}
