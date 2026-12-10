//! Disputes and chargebacks (planning/finance-ledger-research.md 14.2, 16.10): opening a
//! dispute freezes only the disputed lot's available and unreserved allocated balances.
//! Reserved shares stay reserved and other payers' lots are never named, so no charge can
//! shift to another contributor (REF-03). A loss extinguishes frozen funds first, then
//! whole pending refund lots, then books the rest as chargeback loss; it never goes negative.

use crate::digest::business_key;
use crate::finance_ids::{AllocationId, EntryId, EventId, PayerId, RefundLotId};
use crate::funding::{LotClass, LotState};
use crate::keys::Keys;
use crate::ledger::{
    Actor, Correlation, CurrencyTag, EntryKind, EntryReason, EntryRefusal, ExternalRefKind,
    JournalEntry, Line, StreamKind,
};
use crate::plan::{ChangeKind, EventKind, FinancePlan, PlanRefusal, Row, RowChange};
use crate::snapshot::LotRow;

/// Why a dispute flow refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisputeRefusal {
    AlreadyOpen,
    NotOpen,
    LotNotPurchased,
    Arithmetic,
    /// An operator resolved a review row the lot does not have.
    ReviewUnknown,
    /// A review resolution covers more than is open, releases more than is held back, or lowers
    /// the owed hold-back by more than the lot owes.
    ResolutionOutOfRange,
    /// The operation of a review resolution already committed a different decision.
    ResolutionConflict,
    /// Restoring credit would push the payer's total credit liability balance above the
    /// closed-loop balance ceiling (FinCEN / Florida Ch. 560).
    BalanceCapExceeded,
    Entry(EntryRefusal),
    Plan(PlanRefusal),
}

impl From<EntryRefusal> for DisputeRefusal {
    fn from(refusal: EntryRefusal) -> Self {
        Self::Entry(refusal)
    }
}
impl From<PlanRefusal> for DisputeRefusal {
    fn from(refusal: PlanRefusal) -> Self {
        Self::Plan(refusal)
    }
}

/// One allocation's unreserved balance on the disputed lot.
#[derive(Debug, Clone)]
pub struct DisputeAllocation {
    pub allocation: AllocationId,
    pub allocated_micro_dollars: u64,
    pub returned_micro_dollars: u64,
    pub revision: i64,
}

/// One pending refund lot on the disputed lot.
#[derive(Debug, Clone)]
pub struct DisputeRefundLot {
    pub refund_lot: RefundLotId,
    pub principal_micro_dollars: u64,
    pub state: String,
    pub object_revision: i64,
    pub revision: i64,
}

/// What a dispute flow read under its locks.
#[derive(Debug, Clone)]
pub struct DisputeSnapshot {
    pub payer: PayerId,
    pub currency: CurrencyTag,
    pub lot: LotRow,
    pub available_micro_dollars: u64,
    pub frozen_micro_dollars: u64,
    /// The lot's `purchased_held_back` balance: credit kept back after an external refund.
    pub held_back_micro_dollars: u64,
    /// The lot's review rows, oldest key first.
    pub reviews: Vec<crate::hold_back::AccountReviewRow>,
    /// What the dispute the flow names settled on each review, net of its corrections' reopening.
    pub dispute_settlements: Vec<crate::hold_back::DisputeSettlement>,
    pub allocations: Vec<DisputeAllocation>,
    pub refund_lots: Vec<DisputeRefundLot>,
    pub dispute_exists: bool,
    pub dispute_open: bool,
    pub dispute_revision: i64,
    pub disputed_micro_dollars: u64,
    pub payment_ref: Option<String>,
    pub payment_disputed_micro_dollars: u64,
    pub payment_object_revision: i64,
    pub payment_revision: i64,
    /// Payer's authoritative total credit liability across all lot-scoped liability buckets
    /// (`2110`, `2120`, `2130`, `2140`, `2150`, `2160`, `2210`, `2220`, `2230`, `2500`).
    pub payer_liability_micro_dollars: u64,
    /// Configured per-account balance cap in micro-dollars, hard-clamped to
    /// [`crate::margin::FINCEN_CLOSED_LOOP_MAX_MICRO_USD`].
    pub balance_cap_micro_dollars: u64,
}

#[derive(Debug, Clone)]
pub struct DisputeOpenRequest {
    pub event_id: EventId,
    pub freeze_entry_id: EntryId,
    pub withheld_entry_id: EntryId,
    pub processor: String,
    pub dispute_ref: String,
    pub disputed_micro_dollars: u64,
    pub fee_micro_dollars: u64,
    pub now_ms: i64,
}

/// 14.2, opened: the lot freezes; its available and unreserved allocated funds move to
/// `purchased_frozen`, pending refund lots block, and the processor's withdrawal posts.
/// Only this lot's keys are named. `Ok(None)` for a dispute already recorded.
pub fn plan_dispute_open(
    snapshot: &DisputeSnapshot,
    request: &DisputeOpenRequest,
) -> Result<Option<FinancePlan>, DisputeRefusal> {
    if snapshot.lot.processor.as_deref() != Some(request.processor.as_str()) {
        return Err(DisputeRefusal::LotNotPurchased);
    }
    if snapshot.dispute_exists {
        return Ok(None);
    }
    let processor = snapshot
        .lot
        .processor
        .as_deref()
        .ok_or(DisputeRefusal::LotNotPurchased)?;
    if snapshot.lot.class != LotClass::Purchased {
        return Err(DisputeRefusal::LotNotPurchased);
    }
    let keys = Keys::new(snapshot.currency);
    let mut plan = FinancePlan::new(request.event_id, EventKind::DisputeOpened);
    plan.changes.push(RowChange::insert(
        ChangeKind::DisputeInsert,
        Row::new()
            .text("processor", &request.processor)
            .text("dispute_ref", &request.dispute_ref)
            .bytes("lot_id", snapshot.lot.lot.as_bytes())
            .uint("disputed_micro_dollars", request.disputed_micro_dollars)
            .text("status", "open")
            .uint("fee_micro_dollars", request.fee_micro_dollars)
            .int("opened_at_ms", request.now_ms),
    ));
    plan.changes
        .push(RowChange::key(&keys.frozen(snapshot.lot.lot)));
    plan.changes
        .push(RowChange::key(&keys.dispute_withheld(processor)));
    plan.changes
        .push(RowChange::key(&keys.processing_fees(processor)));
    plan.changes
        .push(RowChange::key(&keys.chargeback_loss(processor)));
    let freeze_total = snapshot.allocations.iter().try_fold(
        snapshot.available_micro_dollars,
        |sum, allocation| {
            sum.checked_add(allocation.allocated_micro_dollars)
                .ok_or(DisputeRefusal::Arithmetic)
        },
    )?;
    if freeze_total > 0 {
        let mut lines = Vec::new();
        if snapshot.available_micro_dollars > 0 {
            lines.push(Line::debit(
                keys.available(LotClass::Purchased, snapshot.payer, snapshot.lot.lot),
                snapshot.available_micro_dollars,
            )?);
        }
        for allocation in &snapshot.allocations {
            if allocation.allocated_micro_dollars == 0 {
                continue;
            }
            lines.push(Line::debit(
                keys.allocated(LotClass::Purchased, allocation.allocation, snapshot.lot.lot),
                allocation.allocated_micro_dollars,
            )?);
            plan.changes.push(RowChange::update(
                ChangeKind::AllocationUpdate,
                Row::new()
                    .bytes("allocation_id", allocation.allocation.as_bytes())
                    .uint(
                        "returned_micro_dollars",
                        allocation
                            .returned_micro_dollars
                            .checked_add(allocation.allocated_micro_dollars)
                            .ok_or(DisputeRefusal::Arithmetic)?,
                    ),
                allocation.revision,
            ));
        }
        lines.push(Line::credit(keys.frozen(snapshot.lot.lot), freeze_total)?);
        plan.entries.push(JournalEntry {
            entry_id: request.freeze_entry_id,
            kind: EntryKind::DisputeFreeze,
            business_key: business_key(
                "dispute_freeze",
                &[request.processor.as_bytes(), request.dispute_ref.as_bytes()],
            ),
            external_ref: Some((
                ExternalRefKind::ProcessorDispute,
                format!("{}|{}", request.processor, request.dispute_ref),
            )),
            stream: (StreamKind::Payer, *snapshot.payer.as_bytes()),
            effective_at_ms: request.now_ms,
            reason: EntryReason::DisputeOpened,
            actor: Actor::System,
            correlation: Correlation::default(),
            lines,
        });
    }
    plan.changes.push(RowChange::update(
        ChangeKind::FundingLotDisputeUpdate,
        Row::new()
            .bytes("lot_id", snapshot.lot.lot.as_bytes())
            .text("state", "frozen"),
        snapshot.lot.revision,
    ));
    for refund_lot in &snapshot.refund_lots {
        if matches!(
            refund_lot.state.as_str(),
            "pending" | "unknown" | "manual_pending"
        ) {
            plan.changes.push(RowChange::update(
                ChangeKind::RefundLotUpdate,
                Row::new()
                    .bytes("refund_lot_id", refund_lot.refund_lot.as_bytes())
                    .text("state", "blocked_by_dispute")
                    .int("object_revision", refund_lot.object_revision + 1)
                    .int("updated_at_ms", request.now_ms),
                refund_lot.revision,
            ));
        }
    }
    if let Some(payment_ref) = &snapshot.payment_ref {
        plan.changes.push(RowChange::update(
            ChangeKind::ProcessorPaymentStateUpdate,
            Row::new()
                .text("processor", processor)
                .text("payment_ref", payment_ref)
                .text("dispute_ref", &request.dispute_ref)
                .text("dispute_status", "open")
                .uint("disputed_micro_dollars", request.disputed_micro_dollars)
                .int("object_revision", snapshot.payment_object_revision + 1)
                .int("applied_at_ms", request.now_ms),
            snapshot.payment_revision,
        ));
    }
    let mut withheld_lines = vec![
        Line::debit(
            keys.dispute_withheld(processor),
            request.disputed_micro_dollars,
        )?,
        Line::credit(
            keys.clearing(processor),
            request
                .disputed_micro_dollars
                .checked_add(request.fee_micro_dollars)
                .ok_or(DisputeRefusal::Arithmetic)?,
        )?,
    ];
    if request.fee_micro_dollars > 0 {
        withheld_lines.insert(
            1,
            Line::debit(keys.processing_fees(processor), request.fee_micro_dollars)?,
        );
    }
    plan.entries.push(JournalEntry {
        entry_id: request.withheld_entry_id,
        kind: EntryKind::DisputeWithheld,
        business_key: business_key(
            "dispute_withheld",
            &[request.processor.as_bytes(), request.dispute_ref.as_bytes()],
        ),
        external_ref: Some((
            ExternalRefKind::ProcessorDispute,
            format!("{}|{}", request.processor, request.dispute_ref),
        )),
        stream: (StreamKind::Platform, *snapshot.payer.as_bytes()),
        effective_at_ms: request.now_ms,
        reason: EntryReason::DisputeOpened,
        actor: Actor::System,
        correlation: Correlation::default(),
        lines: withheld_lines,
    });
    plan.check().map_err(DisputeRefusal::Plan)?;
    Ok(Some(plan))
}

/// Whether a closed dispute was won or lost, and for how much the processor took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisputeOutcome {
    Won,
    Lost { disputed_micro_dollars: u64 },
}

#[derive(Debug, Clone)]
pub struct DisputeCloseRequest {
    pub event_id: EventId,
    pub entry_id: EntryId,
    pub processor: String,
    pub dispute_ref: String,
    pub outcome: DisputeOutcome,
    pub now_ms: i64,
}

/// 14.2, closed. Won returns frozen funds to available and unblocks refund lots. Lost
/// extinguishes in the fixed order and releases any frozen remainder; only this lot's
/// keys are named either way.
pub fn plan_dispute_close(
    snapshot: &DisputeSnapshot,
    request: &DisputeCloseRequest,
) -> Result<Option<FinancePlan>, DisputeRefusal> {
    if snapshot.lot.processor.as_deref() != Some(request.processor.as_str()) {
        return Err(DisputeRefusal::LotNotPurchased);
    }
    if !snapshot.dispute_open {
        return Ok(None);
    }
    let processor = snapshot
        .lot
        .processor
        .as_deref()
        .ok_or(DisputeRefusal::LotNotPurchased)?;
    let keys = Keys::new(snapshot.currency);
    let frozen = snapshot.frozen_micro_dollars;
    let mut plan = FinancePlan::new(request.event_id, EventKind::DisputeClosed);
    plan.changes.push(RowChange::update(
        ChangeKind::DisputeUpdate,
        Row::new()
            .text("processor", &request.processor)
            .text("dispute_ref", &request.dispute_ref)
            .text(
                "status",
                match request.outcome {
                    DisputeOutcome::Won => "won",
                    DisputeOutcome::Lost { .. } => "lost",
                },
            )
            .int("closed_at_ms", request.now_ms),
        snapshot.dispute_revision,
    ));
    let (kind, reason, lines, lot_state, charged_back, extinguished) = match request.outcome {
        DisputeOutcome::Won => {
            let mut lines = Vec::new();
            if frozen > 0 {
                lines.push(Line::debit(keys.frozen(snapshot.lot.lot), frozen)?);
                lines.push(Line::credit(
                    keys.available(LotClass::Purchased, snapshot.payer, snapshot.lot.lot),
                    frozen,
                )?);
            }
            if snapshot.disputed_micro_dollars > 0 {
                lines.push(Line::debit(
                    keys.clearing(processor),
                    snapshot.disputed_micro_dollars,
                )?);
                lines.push(Line::credit(
                    keys.dispute_withheld(processor),
                    snapshot.disputed_micro_dollars,
                )?);
            }
            (
                EntryKind::DisputeWon,
                EntryReason::DisputeResolved,
                lines,
                LotState::Active,
                snapshot.lot.charged_back_micro_dollars,
                snapshot.lot.extinguished_micro_dollars,
            )
        }
        DisputeOutcome::Lost {
            disputed_micro_dollars: taken,
        } => {
            let charged_back = snapshot
                .lot
                .charged_back_micro_dollars
                .checked_add(taken)
                .ok_or(DisputeRefusal::Arithmetic)?;
            let total_cash_out = charged_back
                .checked_add(snapshot.lot.refunded_micro_dollars)
                .ok_or(DisputeRefusal::Arithmetic)?;
            if total_cash_out > snapshot.lot.original_micro_dollars {
                return Err(DisputeRefusal::Arithmetic);
            }
            let x1 = frozen.min(taken);
            let mut remainder = taken - x1;
            let mut x2: u64 = 0;
            let mut released_from_refunds: u64 = 0;
            let mut cancelled_refund_lots: Vec<RefundLotId> = Vec::new();
            for refund_lot in &snapshot.refund_lots {
                if remainder == 0 {
                    break;
                }
                if matches!(
                    refund_lot.state.as_str(),
                    "pending"
                        | "unknown"
                        | "failed_review"
                        | "manual_pending"
                        | "blocked_by_dispute"
                ) {
                    let take = remainder.min(refund_lot.principal_micro_dollars);
                    if take == 0 {
                        continue;
                    }
                    let returned = refund_lot.principal_micro_dollars - take;
                    x2 = x2.checked_add(take).ok_or(DisputeRefusal::Arithmetic)?;
                    released_from_refunds = released_from_refunds
                        .checked_add(returned)
                        .ok_or(DisputeRefusal::Arithmetic)?;
                    remainder -= take;
                    cancelled_refund_lots.push(refund_lot.refund_lot);
                    plan.changes.push(RowChange::update(
                        ChangeKind::RefundLotUpdate,
                        Row::new()
                            .bytes("refund_lot_id", refund_lot.refund_lot.as_bytes())
                            .text("state", "cancelled_dispute_lost")
                            .int("object_revision", refund_lot.object_revision + 1)
                            .int("updated_at_ms", request.now_ms),
                        refund_lot.revision,
                    ));
                }
            }
            let lot_state = if total_cash_out >= snapshot.lot.original_micro_dollars {
                LotState::ChargedBack
            } else {
                LotState::Active
            };
            // Any remaining blocked refund lot that exceeds the lot's remaining refundable
            // capacity (original - consumed - refunded - new_charged_back) must be cancelled
            // (2500 -> 2110) rather than unblocked, preventing double recovery.
            if lot_state == LotState::Active {
                let mut remaining_refundable = snapshot.lot.original_micro_dollars.saturating_sub(
                    snapshot
                        .lot
                        .consumed_micro_dollars
                        .saturating_add(total_cash_out),
                );
                for refund_lot in &snapshot.refund_lots {
                    if refund_lot.state != "blocked_by_dispute"
                        || cancelled_refund_lots.contains(&refund_lot.refund_lot)
                    {
                        continue;
                    }
                    if refund_lot.principal_micro_dollars <= remaining_refundable {
                        remaining_refundable -= refund_lot.principal_micro_dollars;
                    } else {
                        released_from_refunds = released_from_refunds
                            .checked_add(refund_lot.principal_micro_dollars)
                            .ok_or(DisputeRefusal::Arithmetic)?;
                        cancelled_refund_lots.push(refund_lot.refund_lot);
                        plan.changes.push(RowChange::update(
                            ChangeKind::RefundLotUpdate,
                            Row::new()
                                .bytes("refund_lot_id", refund_lot.refund_lot.as_bytes())
                                .text("state", "cancelled_dispute_lost")
                                .int("object_revision", refund_lot.object_revision + 1)
                                .int("updated_at_ms", request.now_ms),
                            refund_lot.revision,
                        ));
                    }
                }
            }
            // Held-back credit has no cash behind it, so a loss consumes it after the frozen funds
            // and the pending refunds, before anything is booked as the company's loss.
            let xh = remainder.min(snapshot.held_back_micro_dollars);
            remainder -= xh;
            // The extinguished held-back credit settles as much of the lot's open reviews, as the
            // system, so no review is left open with nothing behind it.
            if xh > 0 {
                plan.changes
                    .extend(crate::hold_back::settle_reviews_for_loss(
                        snapshot,
                        request.event_id,
                        &request.dispute_ref,
                        xh,
                        request.now_ms,
                    )?);
            }
            let x3 = remainder;
            let refund_payable_debit = x2
                .checked_add(released_from_refunds)
                .ok_or(DisputeRefusal::Arithmetic)?;
            let released = (frozen - x1)
                .checked_add(released_from_refunds)
                .ok_or(DisputeRefusal::Arithmetic)?;
            let mut lines = Vec::new();
            if frozen > 0 {
                lines.push(Line::debit(keys.frozen(snapshot.lot.lot), frozen)?);
            }
            if refund_payable_debit > 0 {
                lines.push(Line::debit(
                    keys.refund_payable(snapshot.lot.lot),
                    refund_payable_debit,
                )?);
            }
            if xh > 0 {
                lines.push(Line::debit(
                    keys.held_back(snapshot.payer, snapshot.lot.lot),
                    xh,
                )?);
            }
            if x3 > 0 {
                lines.push(Line::debit(keys.chargeback_loss(processor), x3)?);
            }
            lines.push(Line::credit(keys.dispute_withheld(processor), taken)?);
            if released > 0 {
                lines.push(Line::credit(
                    keys.available(LotClass::Purchased, snapshot.payer, snapshot.lot.lot),
                    released,
                )?);
            }
            (
                EntryKind::DisputeLost,
                EntryReason::DisputeResolved,
                lines,
                lot_state,
                charged_back,
                snapshot
                    .lot
                    .extinguished_micro_dollars
                    .checked_add(x1 + x2 + xh)
                    .ok_or(DisputeRefusal::Arithmetic)?,
            )
        }
    };
    if lot_state == LotState::Active {
        let mut remaining_refundable = snapshot.lot.original_micro_dollars.saturating_sub(
            snapshot
                .lot
                .consumed_micro_dollars
                .saturating_add(snapshot.lot.refunded_micro_dollars)
                .saturating_add(charged_back),
        );
        for refund_lot in &snapshot.refund_lots {
            let cancelled = plan.changes.iter().any(|change| {
                change.kind == ChangeKind::RefundLotUpdate
                    && change.row.get("refund_lot_id")
                        == Some(&crate::plan::Value::Bytes(
                            refund_lot.refund_lot.as_bytes().to_vec(),
                        ))
            });
            if refund_lot.state == "blocked_by_dispute"
                && !cancelled
                && refund_lot.principal_micro_dollars <= remaining_refundable
            {
                remaining_refundable -= refund_lot.principal_micro_dollars;
                plan.changes.push(RowChange::update(
                    ChangeKind::RefundLotUpdate,
                    Row::new()
                        .bytes("refund_lot_id", refund_lot.refund_lot.as_bytes())
                        .text("state", "pending")
                        .int("object_revision", refund_lot.object_revision + 1)
                        .int("updated_at_ms", request.now_ms),
                    refund_lot.revision,
                ));
            }
        }
    }
    plan.changes.push(RowChange::update(
        ChangeKind::FundingLotDisputeUpdate,
        Row::new()
            .bytes("lot_id", snapshot.lot.lot.as_bytes())
            .text("state", lot_state_label(lot_state))
            .uint("charged_back_micro_dollars", charged_back)
            .uint("extinguished_micro_dollars", extinguished),
        snapshot.lot.revision,
    ));
    if let Some(payment_ref) = &snapshot.payment_ref {
        plan.changes.push(RowChange::update(
            ChangeKind::ProcessorPaymentStateUpdate,
            Row::new()
                .text("processor", processor)
                .text("payment_ref", payment_ref)
                .text(
                    "dispute_status",
                    match request.outcome {
                        DisputeOutcome::Won => "won",
                        DisputeOutcome::Lost { .. } => "lost",
                    },
                )
                .int("object_revision", snapshot.payment_object_revision + 1)
                .int("applied_at_ms", request.now_ms),
            snapshot.payment_revision,
        ));
    }
    if !lines.is_empty() {
        plan.entries.push(JournalEntry {
            entry_id: request.entry_id,
            kind,
            business_key: business_key(
                "dispute_close",
                &[request.processor.as_bytes(), request.dispute_ref.as_bytes()],
            ),
            external_ref: Some((
                ExternalRefKind::ProcessorDispute,
                format!("{}|{}", request.processor, request.dispute_ref),
            )),
            stream: (StreamKind::Payer, *snapshot.payer.as_bytes()),
            effective_at_ms: request.now_ms,
            reason,
            actor: Actor::System,
            correlation: Correlation::default(),
            lines,
        });
    }
    plan.check().map_err(DisputeRefusal::Plan)?;
    Ok(Some(plan))
}

fn lot_state_label(state: LotState) -> &'static str {
    match state {
        LotState::Active => "active",
        LotState::Frozen => "frozen",
        LotState::ChargedBack => "charged_back",
        LotState::Closed => "closed",
        LotState::Forfeited => "forfeited",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finance_ids::LotId;
    use crate::ledger::AccountCode;
    use crate::plan::Value;

    fn sample_snapshot(
        original: u64,
        frozen: u64,
        refund_lots: Vec<DisputeRefundLot>,
    ) -> DisputeSnapshot {
        let payer = PayerId::from_array([1; 16]);
        let lot_id = LotId::from_array([2; 16]);
        DisputeSnapshot {
            payer,
            currency: CurrencyTag::USD,
            lot: LotRow {
                lot: lot_id,
                payer,
                class: LotClass::Purchased,
                promo_source: None,
                processor: Some("stripe".to_owned()),
                tax_jurisdiction: None,
                currency: CurrencyTag::USD,
                state: LotState::Frozen,
                original_micro_dollars: original,
                consumed_micro_dollars: 0,
                refunded_micro_dollars: 0,
                charged_back_micro_dollars: 0,
                extinguished_micro_dollars: 0,
                held_back_owed_micro_dollars: 0,
                created_at_ms: 1_000,
                revision: 2,
            },
            available_micro_dollars: 0,
            frozen_micro_dollars: frozen,
            held_back_micro_dollars: 0,
            reviews: Vec::new(),
            dispute_settlements: Vec::new(),
            allocations: Vec::new(),
            refund_lots,
            dispute_exists: true,
            dispute_open: true,
            dispute_revision: 1,
            disputed_micro_dollars: 99_000_000,
            payment_ref: Some("pay_100".to_owned()),
            payment_disputed_micro_dollars: 99_000_000,
            payment_object_revision: 1,
            payment_revision: 1,
            payer_liability_micro_dollars: original,
            balance_cap_micro_dollars: crate::margin::DEFAULT_PILOT_BALANCE_CAP_MICRO_USD,
        }
    }

    #[test]
    fn partial_dispute_loss_cancels_oversized_blocked_refund_and_prevents_double_recovery() {
        // $100 deposit with $100 blocked refund lot, then $99 partial dispute loss:
        // $99 of refund_payable (2500) extinguishes the loss and $1 returns to available (2110);
        // the $100 refund lot is cancelled (never unblocked to pending), so $199 out on $100 in
        // is impossible.
        let refund_lot_id = RefundLotId::from_array([3; 16]);
        let snapshot = sample_snapshot(
            100_000_000,
            0,
            vec![DisputeRefundLot {
                refund_lot: refund_lot_id,
                principal_micro_dollars: 100_000_000,
                state: "blocked_by_dispute".to_owned(),
                object_revision: 2,
                revision: 2,
            }],
        );
        let request = DisputeCloseRequest {
            event_id: EventId::from_array([4; 16]),
            entry_id: EntryId::from_array([5; 16]),
            processor: "stripe".to_owned(),
            dispute_ref: "dp_99".to_owned(),
            outcome: DisputeOutcome::Lost {
                disputed_micro_dollars: 99_000_000,
            },
            now_ms: 2_000,
        };
        let plan = plan_dispute_close(&snapshot, &request)
            .expect("partial loss must plan cleanly")
            .expect("plan emitted");

        let refund_updates: Vec<&RowChange> = plan
            .changes
            .iter()
            .filter(|change| change.kind == ChangeKind::RefundLotUpdate)
            .collect();
        assert_eq!(refund_updates.len(), 1);
        assert_eq!(
            refund_updates[0].row.get("state"),
            Some(&Value::Text("cancelled_dispute_lost".to_owned())),
            "oversized blocked refund lot must be cancelled, never unblocked"
        );

        let entry = &plan.entries[0];
        let debit_2500: i64 = entry
            .lines
            .iter()
            .filter(|line| line.key.code == AccountCode::RefundPayable)
            .map(|line| line.amount_micro_dollars)
            .sum();
        let credit_1150: i64 = entry
            .lines
            .iter()
            .filter(|line| line.key.code == AccountCode::DisputeFundsWithheld)
            .map(|line| line.amount_micro_dollars)
            .sum();
        let credit_2110: i64 = entry
            .lines
            .iter()
            .filter(|line| line.key.code == AccountCode::PurchasedAvailable)
            .map(|line| line.amount_micro_dollars)
            .sum();
        let debit_5500: i64 = entry
            .lines
            .iter()
            .filter(|line| line.key.code == AccountCode::ChargebackLoss)
            .map(|line| line.amount_micro_dollars)
            .sum();
        assert_eq!(debit_2500, 100_000_000);
        assert_eq!(credit_1150, -99_000_000);
        assert_eq!(credit_2110, -1_000_000);
        assert_eq!(debit_5500, 0);

        let lot_update = plan
            .changes
            .iter()
            .find(|change| change.kind == ChangeKind::FundingLotDisputeUpdate)
            .expect("funding lot update");
        assert_eq!(
            lot_update.row.get("charged_back_micro_dollars"),
            Some(&Value::Int(99_000_000))
        );
        assert_eq!(
            lot_update.row.get("extinguished_micro_dollars"),
            Some(&Value::Int(99_000_000))
        );
    }

    #[test]
    fn dispute_loss_refuses_charged_back_plus_refunded_over_original() {
        let mut snapshot = sample_snapshot(100_000_000, 0, Vec::new());
        snapshot.lot.refunded_micro_dollars = 50_000_000;
        let request = DisputeCloseRequest {
            event_id: EventId::from_array([6; 16]),
            entry_id: EntryId::from_array([7; 16]),
            processor: "stripe".to_owned(),
            dispute_ref: "dp_over".to_owned(),
            outcome: DisputeOutcome::Lost {
                disputed_micro_dollars: 50_000_001,
            },
            now_ms: 2_000,
        };
        assert_eq!(
            plan_dispute_close(&snapshot, &request),
            Err(DisputeRefusal::Arithmetic)
        );
    }
}
