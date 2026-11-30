//! A refund the processor already paid, observed by the ledger (planning/finance-ledger-research.md
//! 14.4, 16.14). The cash is gone, so the journal records all of it: the part available credit can
//! cover is debited from `purchased_available` and recorded on the lot (`refunded`); the rest
//! (cash already returned for credit that is allocated, reserved or consumed) is debited to
//! `refunds_of_consumed_service`, the company's cost of a refund it cannot take back from the
//! payer's wallet, and the processor clearing account is credited the whole. Allocated and
//! reserved credit is never touched, so a table being played keeps its funded pot; the unfunded
//! part is the company's, recorded once and never again.
//!
//! Owner decision 2026-11-30 (#1974): a game in progress is never cut off, so the credit the table
//! later frees is kept back, not returned to the spendable wallet. The unfunded part is recorded
//! on the lot as still to be held back (`held_back_owed_micro_dollars`, consumed by the database's
//! `finance.hold_back_sweep` at the end of every posting), and the processor refund's own review
//! row is raised (or raised again, when the same refund grows) in the same event. The database
//! refuses an absorbed refund without both (equations HB7 and HB8, migration 0077).

use crate::digest::business_key;
use crate::dispute::{DisputeRefusal, DisputeSnapshot};
use crate::finance_ids::{EntryId, EventId};
use crate::funding::LotClass;
use crate::hold_back::ReviewStatus;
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
    /// The processor refund, the same for every booking of it (its review row's key).
    pub refund_ref: String,
    /// The cash of this refund already in the journal; 0 for its first booking. A later booking
    /// books the refund's growth under its own key (see [`booking_key`]).
    pub booked_before_micro_dollars: u64,
    /// The cash the processor returned that is not yet in the journal.
    pub amount_micro_dollars: u64,
    pub now_ms: i64,
}

/// The business key of one booking of a processor refund: the refund itself for its first
/// booking, `<refund_ref>:+<cash booked before>` for each later growth. The settlement's lookup
/// walks the same chain, so a booked growth is always recognized as this refund's.
pub fn booking_key(
    processor: &str,
    refund_ref: &str,
    booked_before_micro_dollars: u64,
) -> [u8; 32] {
    if booked_before_micro_dollars == 0 {
        business_key(
            "external_refund",
            &[processor.as_bytes(), refund_ref.as_bytes()],
        )
    } else {
        business_key(
            "external_refund",
            &[
                processor.as_bytes(),
                format!("{refund_ref}:+{booked_before_micro_dollars}").as_bytes(),
            ],
        )
    }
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
    let mut lot_update = Row::new().bytes("lot_id", snapshot.lot.lot.as_bytes());
    if funded > 0 {
        lines.push(Line::debit(
            keys.available(LotClass::Purchased, snapshot.payer, snapshot.lot.lot),
            funded,
        )?);
        lot_update = lot_update.uint(
            "refunded_micro_dollars",
            snapshot
                .lot
                .refunded_micro_dollars
                .checked_add(funded)
                .ok_or(DisputeRefusal::Arithmetic)?,
        );
    }
    if unfunded > 0 {
        lines.push(Line::debit(keys.refunds_of_consumed_service(), unfunded)?);
        lot_update = lot_update.uint(
            "held_back_owed_micro_dollars",
            snapshot
                .lot
                .held_back_owed_micro_dollars
                .checked_add(unfunded)
                .ok_or(DisputeRefusal::Arithmetic)?,
        );
        // The refund's own row; else the payment's `legacy:<payment>` row, which stands for every
        // refund of a payment an older build booked (its journal names the payment, never the
        // refund), so a refund that grows across the rollout keeps one review; else a new row.
        let legacy = format!("legacy:{payment_ref}");
        let review = snapshot
            .reviews
            .iter()
            .find(|row| row.processor == request.processor && row.refund_ref == request.refund_ref)
            .or_else(|| {
                snapshot
                    .reviews
                    .iter()
                    .find(|row| row.processor == request.processor && row.refund_ref == legacy)
            });
        plan.changes.push(match review {
            // The same processor refund grew: its row carries the larger shortfall, open again.
            Some(review) => RowChange::update(
                ChangeKind::AccountReviewUpdate,
                Row::new()
                    .text("processor", &review.processor)
                    .text("refund_ref", &review.refund_ref)
                    .uint(
                        "shortfall_micro_dollars",
                        review
                            .shortfall_micro_dollars
                            .checked_add(unfunded)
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
                    .text("refund_ref", &request.refund_ref)
                    .bytes("payer_account_id", snapshot.payer.as_bytes())
                    .bytes("lot_id", snapshot.lot.lot.as_bytes())
                    .text("reason", "external_refund_over_available")
                    .uint("shortfall_micro_dollars", unfunded)
                    .int("raised_at_ms", request.now_ms),
            ),
        });
    }
    if funded > 0 || unfunded > 0 {
        plan.changes.push(RowChange::update(
            ChangeKind::FundingLotRefundUpdate,
            lot_update,
            snapshot.lot.revision,
        ));
    }
    lines.push(Line::credit(
        keys.clearing(&request.processor),
        request.amount_micro_dollars,
    )?);
    plan.entries.push(JournalEntry {
        entry_id: request.entry_id,
        kind: EntryKind::ExternalRefund,
        business_key: booking_key(
            &request.processor,
            &request.refund_ref,
            request.booked_before_micro_dollars,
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
