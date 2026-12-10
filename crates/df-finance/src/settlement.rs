//! Order-free settlement of a payment's processor-side reversals, in the same transaction as the
//! payment's posting (planning/finance-ledger-research.md 14, REF-03).
//!
//! The caller passes every refund and dispute fact it knows for one payment. The result depends
//! only on that set, never on the order the facts arrived in:
//! - what is taken back for good is `min(original, lost disputes + refunds)`; each taking is
//!   capped at what the lot still has, so the total is the same whichever came first;
//! - the lot is frozen exactly while some dispute is open and anything remains, by one hold the
//!   ledger keeps per lot (a ledger freeze covers the whole lot, so a second ledger dispute would
//!   let the first one's close release it);
//! - a purchase is posted and restricted in one transaction, so a payment with a known partial
//!   refund or open dispute is never spendable, not even for an instant or across a crash.
//!
//! A refund the processor already paid is booked by its own ledger event
//! (`df_commerce::external_refund`): it debits only the refunded amount from the lot's available
//! credit, never allocated or reserved credit, so a table being played keeps its funded pot. What
//! available credit cannot cover is booked at once as the company's cost, so the journal always
//! holds the whole cash returned. A lost dispute is written off through the dispute flow's loss
//! path.

use serde_json::json;
use tokio_postgres::Transaction;

use df_commerce::dispute::{DisputeCloseRequest, DisputeOpenRequest, DisputeOutcome};
use df_commerce::dispute_correction::DisputeCorrectionRequest;
use df_commerce::external_refund::{ExternalRefundRequest, booking_key};
use df_commerce::finance_ids::{EntryId, EventId, LotId};
use df_commerce::funding_flows::{
    FundingRefusal, PurchaseRequest, PurchaseSnapshot, plan_purchase,
};

use crate::ports::{FencePort, MediaPort, MemberPort};
use crate::service::{FinanceError, FinanceService, PurchaseCommand, bad_sql};

/// Where a processor dispute stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DisputeStage {
    /// Opened and not closed: the credit is held.
    Open,
    /// Closed against the seller: the disputed amount is gone.
    Lost,
    /// Closed in the seller's favour or withdrawn: nothing is taken.
    Released,
}

/// One dispute, by the processor's own dispute id.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisputeFact {
    pub id: String,
    pub micro_dollars: u64,
    pub stage: DisputeStage,
}

/// One refund by the processor's own refund id, as the cumulative amount that id has refunded.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefundFact {
    pub id: String,
    pub micro_dollars: u64,
}

/// Everything known about one payment's reversals. `processors` are the ledger keys the payment
/// may be posted under (the mode key and, in test mode, an older build's key).
#[derive(Clone, Copy, Debug)]
pub struct PaymentFacts<'a> {
    pub processors: &'a [&'a str],
    pub payment_ref: &'a str,
    pub disputes: &'a [DisputeFact],
    pub refunds: &'a [RefundFact],
}

/// What the ledger holds for a payment after settling.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Settled {
    /// Whether any lot exists for the payment.
    pub found: bool,
    /// What can still be spent or held, after refunds and lost disputes.
    pub remaining_micro_dollars: u64,
}

const HOLD: &str = "hold:";
const LOSS: &str = "loss:";
/// The reference an older build used for a refund write-off (`refund-<payment>:<taken>`).
const LEGACY_REFUND: &str = "refund-";

struct LedgerDispute {
    reference: String,
    status: String,
    micro_dollars: u64,
}

impl<F: FencePort, M: MediaPort, S: MemberPort> FinanceService<F, M, S> {
    /// Posts `purchase` (when given and not already applied) and reconciles the payment's lot to
    /// `facts`, all in one transaction.
    pub async fn settle_payment(
        &mut self,
        purchase: Option<PurchaseCommand<'_>>,
        facts: &PaymentFacts<'_>,
    ) -> Result<Settled, FinanceError> {
        self.settle_payment_with_reserved_query(purchase, facts, None)
            .await
    }

    /// Same as [`Self::settle_payment`], additionally querying `reserved_micro_dollars_sql`
    /// (taking `$1` = 16-byte payer id, returning `bigint` micro-dollars of reserved headroom such
    /// as unclosed checkout receipts) before restoring credit on dispute corrections.
    pub async fn settle_payment_with_reserved_query(
        &mut self,
        purchase: Option<PurchaseCommand<'_>>,
        facts: &PaymentFacts<'_>,
        reserved_micro_dollars_sql: Option<&str>,
    ) -> Result<Settled, FinanceError> {
        let now_ms = self.clock.now_ms();
        let balance_cap = self.config.account_balance_cap_micro_dollars;
        let mut ids: Vec<[u8; 16]> = (0..8 * (facts.disputes.len() + facts.refunds.len() + 4))
            .map(|_| self.ids.next_id())
            .collect();
        let mut next = move || ids.pop().ok_or_else(|| bad_sql("settlement ids exhausted"));
        let transaction = Self::start(&mut self.client).await?;
        if let Some(command) = purchase {
            let request = PurchaseRequest {
                event_id: EventId::from_array(next()?),
                lot: LotId::from_array(next()?),
                entry_id: EntryId::from_array(next()?),
                payer: command.payer,
                processor: command.processor.to_owned(),
                payment_ref: command.payment_ref.to_owned(),
                charge_ref: None,
                currency: command.currency,
                amount_micro_dollars: command.amount_micro_dollars,
                now_ms,
            };
            let snapshot = Self::lock(
                &transaction,
                "purchase",
                json!({
                    "payer": command.payer.hex(),
                    "processor": command.processor,
                    "payment_ref": command.payment_ref,
                }),
            )
            .await?;
            let present = |key: &str| snapshot.get(key).is_some_and(|value| !value.is_null());
            let current_balance_micro_dollars =
                crate::service::query_payer_liability_micro_dollars(&transaction, command.payer)
                    .await?;
            let state = PurchaseSnapshot {
                payer_exists: present("payer"),
                payment_state_exists: present("payment_state"),
                current_balance_micro_dollars,
                balance_cap_micro_dollars: balance_cap,
            };
            match plan_purchase(state, &request) {
                Ok(plan) => {
                    Self::commit_plan(&transaction, &plan).await?;
                }
                Err(FundingRefusal::AlreadyApplied) => {}
                Err(refusal) => return Err(FinanceError::Funding(refusal)),
            }
        }
        let keys: Vec<String> = facts
            .processors
            .iter()
            .map(|key| (*key).to_owned())
            .collect();
        let lots = transaction
            .query(
                "SELECT lot_id, processor FROM finance.funding_lot \
                 WHERE processor = ANY($1) AND payment_ref = $2 ORDER BY processor",
                &[&keys, &facts.payment_ref],
            )
            .await?;
        let Some(row) = lots.first() else {
            transaction.commit().await?;
            return Ok(Settled {
                found: false,
                remaining_micro_dollars: 0,
            });
        };
        if lots.len() > 1 {
            return Err(bad_sql("one payment is posted under two ledger keys"));
        }
        let lot_bytes: Vec<u8> = row.try_get(0)?;
        let lot = LotId::from_array(
            lot_bytes
                .try_into()
                .map_err(|_| bad_sql("funding lot id"))?,
        );
        let processor: String = row.try_get(1)?;
        let ledger = Self::ledger_disputes(&transaction, lot, &processor).await?;
        let (original, charged_back, refunded) = Self::lot_numbers(&transaction, lot).await?;
        let (losses, corrections) =
            Self::loss_work(&transaction, lot, &processor, facts, &ledger).await?;
        let is_open = facts
            .disputes
            .iter()
            .any(|dispute| dispute.stage == DisputeStage::Open);
        let mut holds: Vec<String> = ledger
            .iter()
            .filter(|dispute| dispute.status == "open")
            .map(|dispute| dispute.reference.clone())
            .collect();
        let legacy_written = checked_total(
            ledger
                .iter()
                .filter(|entry| {
                    entry.status == "lost"
                        && entry
                            .reference
                            .starts_with(&format!("{LEGACY_REFUND}{}:", facts.payment_ref))
                })
                .map(|entry| entry.micro_dollars),
        )?;
        let unfunded = Self::unfunded_refunds(&transaction, &processor, facts.payment_ref).await?;
        let pending_refunds = Self::pending_refunds(
            &transaction,
            lot,
            &processor,
            facts,
            checked_total([refunded, unfunded, legacy_written].into_iter())?,
        )
        .await?;
        let has_loss_work = (losses.iter().any(|(_, micro)| *micro > 0)
            && charged_back + refunded < original)
            || !corrections.is_empty();
        // Thaw before taking a loss: closing the loss's own dispute would otherwise release the
        // hold's frozen funds. The hold is reopened below, in this same transaction.
        if has_loss_work || !is_open {
            for reference in holds.drain(..) {
                Self::close_hold(&transaction, lot, &processor, reference, now_ms, &mut next)
                    .await?;
            }
        }
        // A corrected outcome gives back what the loss took, as a compensating entry, before any
        // new loss is booked against what is then available.
        for correction in corrections {
            let request = DisputeCorrectionRequest {
                event_id: EventId::from_array(next()?),
                entry_id: EntryId::from_array(next()?),
                processor: processor.clone(),
                dispute_ref: correction.reference,
                correction_key: correction.key,
                restore_credit_micro_dollars: correction.credit,
                restore_held_back_micro_dollars: correction.held_back,
                unbooked_micro_dollars: correction.unbooked,
                unbooked_entry_id: EntryId::from_array(next()?),
                restore_loss_micro_dollars: correction.loss,
                now_ms,
            };
            Self::correct_dispute_in(
                &transaction,
                lot,
                &request,
                balance_cap,
                reserved_micro_dollars_sql,
            )
            .await?;
        }
        if has_loss_work {
            let (_, charged_back, refunded) = Self::lot_numbers(&transaction, lot).await?;
            let mut taken = charged_back + refunded;
            for (reference, micro) in losses {
                let take = micro.min(original.saturating_sub(taken));
                if take == 0 {
                    continue;
                }
                let open = DisputeOpenRequest {
                    event_id: EventId::from_array(next()?),
                    freeze_entry_id: EntryId::from_array(next()?),
                    withheld_entry_id: EntryId::from_array(next()?),
                    processor: processor.clone(),
                    dispute_ref: reference.clone(),
                    disputed_micro_dollars: take,
                    fee_micro_dollars: 0,
                    now_ms,
                };
                Self::open_dispute_in(&transaction, lot, &open).await?;
                let close = DisputeCloseRequest {
                    event_id: EventId::from_array(next()?),
                    entry_id: EntryId::from_array(next()?),
                    processor: processor.clone(),
                    dispute_ref: reference,
                    outcome: DisputeOutcome::Lost {
                        disputed_micro_dollars: take,
                    },
                    now_ms,
                };
                Self::close_dispute_in(&transaction, lot, &close).await?;
                taken += take;
            }
        }
        // A refund waits while a hold has the whole lot frozen (nothing can be spent meanwhile);
        // it is booked as soon as the hold ends: what available credit covers against the lot, the
        // rest as the company's cost. Each processor refund is booked under its own id, so each
        // has its own review row when the available credit could not cover it.
        if holds.is_empty() {
            for pending in pending_refunds {
                let request = ExternalRefundRequest {
                    event_id: EventId::from_array(next()?),
                    entry_id: EntryId::from_array(next()?),
                    processor: processor.clone(),
                    refund_ref: pending.refund_ref,
                    booked_before_micro_dollars: pending.booked_before,
                    amount_micro_dollars: pending.amount,
                    now_ms,
                };
                Self::external_refund_in(&transaction, lot, &request).await?;
            }
        }
        let (original, charged_back, refunded) = Self::lot_numbers(&transaction, lot).await?;
        let remaining = original.saturating_sub(charged_back.saturating_add(refunded));
        // The hold covers exactly what the open disputes dispute, capped at what remains; when
        // that changes the hold is replaced, so the processor's withheld balance never goes stale.
        let desired = (is_open && remaining > 0).then(|| {
            checked_total(
                facts
                    .disputes
                    .iter()
                    .filter(|dispute| dispute.stage == DisputeStage::Open)
                    .map(|dispute| dispute.micro_dollars),
            )
            .map(|open| open.min(remaining).max(1))
        });
        let desired = desired.transpose()?;
        let current: Vec<&LedgerDispute> = ledger
            .iter()
            .filter(|dispute| holds.contains(&dispute.reference))
            .collect();
        let keeps = matches!(
            (&current[..], desired),
            ([hold], Some(amount)) if hold.micro_dollars == amount
        );
        if !keeps {
            for reference in holds.drain(..) {
                Self::close_hold(&transaction, lot, &processor, reference, now_ms, &mut next)
                    .await?;
            }
            if let Some(amount) = desired {
                let earlier = ledger
                    .iter()
                    .filter(|dispute| dispute.reference.starts_with(HOLD))
                    .count();
                let open = DisputeOpenRequest {
                    event_id: EventId::from_array(next()?),
                    freeze_entry_id: EntryId::from_array(next()?),
                    withheld_entry_id: EntryId::from_array(next()?),
                    processor: processor.clone(),
                    dispute_ref: format!("{HOLD}{}:{earlier}", facts.payment_ref),
                    disputed_micro_dollars: amount,
                    fee_micro_dollars: 0,
                    now_ms,
                };
                Self::open_dispute_in(&transaction, lot, &open).await?;
            }
        }
        transaction.commit().await?;
        Ok(Settled {
            found: true,
            remaining_micro_dollars: remaining,
        })
    }

    async fn close_hold(
        transaction: &Transaction<'_>,
        lot: LotId,
        processor: &str,
        reference: String,
        now_ms: i64,
        next: &mut impl FnMut() -> Result<[u8; 16], FinanceError>,
    ) -> Result<(), FinanceError> {
        let request = DisputeCloseRequest {
            event_id: EventId::from_array(next()?),
            entry_id: EntryId::from_array(next()?),
            processor: processor.to_owned(),
            dispute_ref: reference,
            outcome: DisputeOutcome::Won,
            now_ms,
        };
        Self::close_dispute_in(transaction, lot, &request).await?;
        Ok(())
    }

    /// `(original, charged back, refunded)` of the lot, in micro-dollars.
    async fn lot_numbers(
        transaction: &Transaction<'_>,
        lot: LotId,
    ) -> Result<(u64, u64, u64), FinanceError> {
        let lot_bytes = &lot.as_bytes()[..];
        let row = transaction
            .query_one(
                "SELECT original_micro_dollars, charged_back_micro_dollars, refunded_micro_dollars \
                 FROM finance.funding_lot WHERE lot_id = $1",
                &[&lot_bytes],
            )
            .await?;
        let number = |index: usize| -> Result<u64, FinanceError> {
            u64::try_from(row.try_get::<_, i64>(index)?).map_err(|_| bad_sql("negative amount"))
        };
        Ok((number(0)?, number(1)?, number(2)?))
    }

    async fn ledger_disputes(
        transaction: &Transaction<'_>,
        lot: LotId,
        processor: &str,
    ) -> Result<Vec<LedgerDispute>, FinanceError> {
        let lot_bytes = &lot.as_bytes()[..];
        let mut disputes = Vec::new();
        for row in transaction
            .query(
                "SELECT dispute_ref, status, disputed_micro_dollars FROM finance.dispute \
                 WHERE lot_id = $1 AND processor = $2 ORDER BY dispute_ref",
                &[&lot_bytes, &processor],
            )
            .await?
        {
            let micro: i64 = row.try_get(2)?;
            disputes.push(LedgerDispute {
                reference: row.try_get(0)?,
                status: row.try_get(1)?,
                micro_dollars: u64::try_from(micro).map_err(|_| bad_sql("negative dispute"))?,
            });
        }
        Ok(disputes)
    }
}

/// The sum of provider-derived amounts; a sum that does not fit is refused, never wrapped.
fn checked_total(mut amounts: impl Iterator<Item = u64>) -> Result<u64, FinanceError> {
    amounts
        .try_fold(0_u64, u64::checked_add)
        .ok_or_else(|| bad_sql("settlement amounts overflow"))
}

/// One correction to book against a loss: what to give back to credit, to held-back credit and to
/// the loss expense.
struct Correction {
    reference: String,
    credit: u64,
    held_back: u64,
    loss: u64,
    /// Cash the loss's parts do not account for: booked as a recovered loss and reviewed.
    unbooked: u64,
    key: String,
}

/// What one booked loss took, from its own entry, and what corrections already gave back of it.
struct LossParts {
    reference: String,
    credit: u64,
    held_back: u64,
    consumed: u64,
    given_credit: u64,
    given_held_back: u64,
    given_consumed: u64,
}

impl LossParts {
    /// The key of the next correction of this loss: what was already given back. A loss without
    /// held-back credit keeps the key an older build gave it.
    fn correction_key(&self) -> String {
        if self.held_back == 0 {
            format!("{}:{}", self.given_credit, self.given_consumed)
        } else {
            format!(
                "{}:{}:{}",
                self.given_credit, self.given_consumed, self.given_held_back
            )
        }
    }
}

/// One booking of a processor refund still to make: the refund, the cash of it already booked,
/// and the cash to book now.
struct PendingRefund {
    refund_ref: String,
    booked_before: u64,
    amount: u64,
}

impl<F: FencePort, M: MediaPort, S: MemberPort> FinanceService<F, M, S> {
    /// A processor refund's reference in the ledger: its id under its payment, so one id seen on
    /// two payments (a test, a processor that reuses ids) never shares a booking.
    fn refund_ref(facts: &PaymentFacts<'_>, refund: &RefundFact) -> String {
        format!("{}:{}", facts.payment_ref, refund.id)
    }

    /// The refund bookings still to make, in refund id order. A processor refund books under its
    /// own id first and each later growth under `<id>:+<cash booked before>`
    /// (`external_refund::booking_key`); this lookup walks the same chain, so a growth already
    /// booked is this refund's and is never booked again or credited to another id.
    /// `already_journaled` is the cash the payment's lot already carries (taken from it, booked as
    /// cost, or written off by an older build). What no refund's own chain books is attributed by
    /// provenance ([`attribute_earlier_cash`]), never by id order: a refund this ledger paid by its
    /// processor refund id, and each older-build booking under the payment alone by its amount.
    /// A refund an older build booked grows under the payment's `legacy:<payment>` chain and
    /// raises that review; a refund nothing earlier accounts for books under its own id and has
    /// its own review. While any earlier cash cannot be attributed, what is still unbooked is
    /// booked once under the `legacy:<payment>` chain (that review, never a refund's own), less
    /// that cash, so nothing is booked twice and the operator sees it on the legacy review.
    async fn pending_refunds(
        transaction: &Transaction<'_>,
        lot: LotId,
        processor: &str,
        facts: &PaymentFacts<'_>,
        already_journaled: u64,
    ) -> Result<Vec<PendingRefund>, FinanceError> {
        let mut refunds: Vec<&RefundFact> = facts.refunds.iter().collect();
        refunds.sort_by(|left, right| left.id.cmp(&right.id));
        let mut chain_keys = Vec::new();
        let mut booked_by_id = Vec::with_capacity(refunds.len());
        for refund in &refunds {
            booked_by_id.push(
                Self::booked_under(
                    transaction,
                    processor,
                    &Self::refund_ref(facts, refund),
                    &mut chain_keys,
                )
                .await?,
            );
        }
        let legacy_ref = format!("legacy:{}", facts.payment_ref);
        let mut legacy_booked =
            Self::booked_under(transaction, processor, &legacy_ref, &mut chain_keys).await?;
        let older =
            Self::older_bookings(transaction, processor, facts.payment_ref, &chain_keys).await?;
        let paid = Self::paid_refunds(transaction, lot).await?;
        // Cash no booking above names (an older build's write-offs): one more earlier amount.
        let named = checked_total(
            booked_by_id
                .iter()
                .copied()
                .chain([legacy_booked])
                .chain(older.iter().copied())
                .chain(paid.iter().map(|(_, cash)| *cash)),
        )?;
        let mut earlier = older;
        if already_journaled > named {
            earlier.push(already_journaled - named);
        }
        let ids: Vec<&str> = refunds.iter().map(|refund| refund.id.as_str()).collect();
        let mut needs: Vec<u64> = refunds
            .iter()
            .zip(&booked_by_id)
            .map(|(refund, booked)| refund.micro_dollars.saturating_sub(*booked))
            .collect();
        let (older_booked, mut unattributed) =
            attribute_earlier_cash(&ids, &mut needs, &paid, &earlier);
        // The legacy chain books the growth of the refunds an older build booked.
        let mut legacy_left = legacy_booked;
        for (need, booked_by_older) in needs.iter_mut().zip(&older_booked) {
            if *booked_by_older {
                let take = (*need).min(legacy_left);
                *need -= take;
                legacy_left -= take;
            }
        }
        unattributed = unattributed
            .checked_add(legacy_left)
            .ok_or_else(|| bad_sql("settlement amounts overflow"))?;
        let mut pending = Vec::new();
        if unattributed > 0 {
            let still = checked_total(needs.iter().copied())?.saturating_sub(unattributed);
            if still > 0 {
                pending.push(PendingRefund {
                    refund_ref: legacy_ref,
                    booked_before: legacy_booked,
                    amount: still,
                });
            }
            return Ok(pending);
        }
        for ((refund, booked), (need, booked_by_older)) in refunds
            .iter()
            .zip(booked_by_id)
            .zip(needs.into_iter().zip(older_booked))
        {
            if need == 0 {
                continue;
            }
            if booked_by_older {
                pending.push(PendingRefund {
                    refund_ref: legacy_ref.clone(),
                    booked_before: legacy_booked,
                    amount: need,
                });
                legacy_booked = legacy_booked
                    .checked_add(need)
                    .ok_or_else(|| bad_sql("settlement amounts overflow"))?;
            } else {
                pending.push(PendingRefund {
                    refund_ref: Self::refund_ref(facts, refund),
                    booked_before: booked,
                    amount: need,
                });
            }
        }
        Ok(pending)
    }

    /// The cash already booked under `refund_ref`'s chain (`external_refund::booking_key`); the
    /// keys it found are added to `keys`.
    async fn booked_under(
        transaction: &Transaction<'_>,
        processor: &str,
        refund_ref: &str,
        keys: &mut Vec<[u8; 32]>,
    ) -> Result<u64, FinanceError> {
        let mut booked = 0_u64;
        loop {
            let key = booking_key(processor, refund_ref, booked);
            let row = transaction
                .query_one(
                    "SELECT coalesce(sum(abs(l.amount_micro_dollars)), 0)::bigint \
                       FROM finance.journal_entry e \
                       JOIN finance.journal_line l ON l.entry_id = e.entry_id \
                       JOIN finance.account_key k ON k.key_id = l.key_id \
                      WHERE e.kind = 'external_refund' AND e.business_key = $1 \
                        AND k.code = 1100",
                    &[&&key[..]],
                )
                .await?;
            let cash = u64::try_from(row.try_get::<_, i64>(0)?)
                .map_err(|_| bad_sql("negative booked refund"))?;
            if cash == 0 {
                return Ok(booked);
            }
            keys.push(key);
            booked = booked
                .checked_add(cash)
                .ok_or_else(|| bad_sql("settlement amounts overflow"))?;
        }
    }

    /// The cash of each external-refund booking of the payment that none of `known` names (an
    /// older build's, under the payment alone), oldest first.
    async fn older_bookings(
        transaction: &Transaction<'_>,
        processor: &str,
        payment_ref: &str,
        known: &[[u8; 32]],
    ) -> Result<Vec<u64>, FinanceError> {
        let rows = transaction
            .query(
                "SELECT e.business_key, coalesce(sum(abs(l.amount_micro_dollars)), 0)::bigint \
                   FROM finance.journal_entry e \
                   JOIN finance.journal_line l ON l.entry_id = e.entry_id \
                   JOIN finance.account_key k ON k.key_id = l.key_id \
                  WHERE e.kind = 'external_refund' AND e.external_ref = $1 AND k.code = 1100 \
                  GROUP BY e.entry_id, e.business_key, e.global_seq ORDER BY e.global_seq",
                &[&format!("{processor}|{payment_ref}")],
            )
            .await?;
        let mut older = Vec::new();
        for row in rows {
            let key: Vec<u8> = row.try_get(0)?;
            if known.iter().any(|known| known[..] == key[..]) {
                continue;
            }
            older.push(
                u64::try_from(row.try_get::<_, i64>(1)?)
                    .map_err(|_| bad_sql("negative booked refund"))?,
            );
        }
        Ok(older)
    }

    /// The refunds this ledger paid on the lot, by the processor refund id the processor gave
    /// them.
    async fn paid_refunds(
        transaction: &Transaction<'_>,
        lot: LotId,
    ) -> Result<Vec<(String, u64)>, FinanceError> {
        let rows = transaction
            .query(
                "SELECT processor_refund_ref, sum(principal_micro_dollars)::bigint \
                   FROM finance.refund_lot \
                  WHERE lot_id = $1 AND state = 'paid' AND processor_refund_ref IS NOT NULL \
                  GROUP BY processor_refund_ref ORDER BY processor_refund_ref",
                &[&&lot.as_bytes()[..]],
            )
            .await?;
        rows.iter()
            .map(|row| {
                Ok((
                    row.try_get(0)?,
                    u64::try_from(row.try_get::<_, i64>(1)?)
                        .map_err(|_| bad_sql("negative refund"))?,
                ))
            })
            .collect()
    }

    /// The cash of external refunds already journaled as the company's cost (the part available
    /// credit could not cover), so it is never booked again.
    async fn unfunded_refunds(
        transaction: &Transaction<'_>,
        processor: &str,
        payment_ref: &str,
    ) -> Result<u64, FinanceError> {
        let row = transaction
            .query_one(
                "SELECT coalesce(sum(abs(l.amount_micro_dollars)), 0)::bigint \
                   FROM finance.journal_entry e \
                   JOIN finance.journal_line l ON l.entry_id = e.entry_id \
                   JOIN finance.account_key k ON k.key_id = l.key_id \
                  WHERE e.kind = 'external_refund' AND e.external_ref = $1 AND k.code = 4190",
                &[&format!("{processor}|{payment_ref}")],
            )
            .await?;
        u64::try_from(row.try_get::<_, i64>(0)?).map_err(|_| bad_sql("negative unfunded refunds"))
    }

    /// What one booked loss took from credit and what it found consumed, from its own entry:
    /// `(credit, held back, consumed)`. Credit is the frozen funds the loss extinguished (the
    /// frozen debit less what it released back) plus the pending refunds it cancelled (its
    /// `refund_payable` debit); held back is the held-back credit it extinguished; consumed is
    /// what it booked to the chargeback-loss expense. The four parts sum to the loss.
    async fn loss_parts(
        transaction: &Transaction<'_>,
        lot: LotId,
        processor: &str,
        reference: &str,
    ) -> Result<(u64, u64, u64), FinanceError> {
        let lot_bytes = &lot.as_bytes()[..];
        let rows = transaction
            .query(
                "SELECT k.code::int, coalesce(sum(abs(l.amount_micro_dollars)), 0)::bigint \
                   FROM finance.journal_entry e \
                   JOIN finance.journal_line l ON l.entry_id = e.entry_id \
                   JOIN finance.account_key k ON k.key_id = l.key_id \
                  WHERE e.kind = 'dispute_lost' AND e.external_ref = $1 \
                    AND (k.lot_id = $2 OR k.code = 5500) \
                  GROUP BY k.code",
                &[&format!("{processor}|{reference}"), &lot_bytes],
            )
            .await?;
        let (mut frozen, mut released, mut payable, mut held_back, mut consumed) =
            (0_u64, 0_u64, 0_u64, 0_u64, 0_u64);
        for row in rows {
            let code: i32 = row.try_get(0)?;
            let amount = u64::try_from(row.try_get::<_, i64>(1)?)
                .map_err(|_| bad_sql("negative loss line"))?;
            match code {
                2140 => frozen = amount,
                2110 => released = amount,
                2160 => held_back = amount,
                2500 => payable = amount,
                5500 => consumed = amount,
                _ => {}
            }
        }
        let credit = frozen
            .checked_add(payable)
            .ok_or_else(|| bad_sql("loss parts overflow"))?
            .saturating_sub(released);
        Ok((credit, held_back, consumed))
    }

    /// What corrections already gave back against one loss: `(credit, held back, consumed)`.
    async fn restored_parts(
        transaction: &Transaction<'_>,
        lot: LotId,
        processor: &str,
        reference: &str,
    ) -> Result<(u64, u64, u64), FinanceError> {
        let lot_bytes = &lot.as_bytes()[..];
        let rows = transaction
            .query(
                "SELECT k.code::int, coalesce(sum(abs(l.amount_micro_dollars)), 0)::bigint \
                   FROM finance.journal_entry e \
                   JOIN finance.journal_line l ON l.entry_id = e.entry_id \
                   JOIN finance.account_key k ON k.key_id = l.key_id \
                  WHERE e.kind IN ('dispute_correction', 'dispute_recovery') \
                    AND e.external_ref = $1 \
                    AND (k.lot_id = $2 OR k.code = 5500) \
                  GROUP BY k.code",
                &[&format!("{processor}|{reference}"), &lot_bytes],
            )
            .await?;
        let (mut credit, mut held_back, mut consumed) = (0_u64, 0_u64, 0_u64);
        for row in rows {
            let code: i32 = row.try_get(0)?;
            let amount = u64::try_from(row.try_get::<_, i64>(1)?)
                .map_err(|_| bad_sql("negative correction line"))?;
            match code {
                2110 => credit = amount,
                2160 => held_back = amount,
                5500 => consumed = amount,
                _ => {}
            }
        }
        Ok((credit, held_back, consumed))
    }

    /// What the lost and released disputes of `facts` still call for: the losses to book, as
    /// `(reference, amount)`, and the corrections to make. A dispute is compared with what the
    /// ledger holds for it net of what was already given back, so a revised outcome books only the
    /// difference and a replay books nothing; the first loss of a dispute is
    /// `loss:<payment>:<id>`, a larger revised loss adds `loss:<payment>:<id>:+<already booked>`.
    /// A correction is made per loss, from what that loss itself took (its own entry), newest
    /// first, so it never gives back what another dispute's loss took from the same lot: credit
    /// (frozen funds and pending refunds the loss took), then held-back credit, then the loss
    /// expense. Cash those parts cannot account for is never left unbooked and never blocks the
    /// payment: the newest loss's correction books it as a recovered loss and raises a review row
    /// for an operator (`Correction::unbooked`).
    async fn loss_work(
        transaction: &Transaction<'_>,
        lot: LotId,
        processor: &str,
        facts: &PaymentFacts<'_>,
        ledger: &[LedgerDispute],
    ) -> Result<(Vec<(String, u64)>, Vec<Correction>), FinanceError> {
        let mut disputes: Vec<&DisputeFact> = facts
            .disputes
            .iter()
            .filter(|dispute| dispute.stage != DisputeStage::Open)
            .collect();
        disputes.sort_by(|left, right| left.id.cmp(&right.id));
        let mut losses = Vec::new();
        let mut corrections = Vec::new();
        for dispute in disputes {
            // Ledger references are unique per processor, so each carries its payment's reference.
            let base = format!("{LOSS}{}:{}", facts.payment_ref, dispute.id);
            let extra = format!("{base}:+");
            let mut booked_refs: Vec<&LedgerDispute> = ledger
                .iter()
                .filter(|entry| {
                    entry.status == "lost"
                        && (entry.reference == base
                            || entry.reference.starts_with(&extra)
                            || entry.reference == dispute.id)
                })
                .collect();
            // Booking order: the first loss, then each `:+<booked so far>` by that amount.
            booked_refs.sort_by_key(|entry| {
                entry
                    .reference
                    .rsplit_once(":+")
                    .and_then(|(_, booked)| booked.parse::<u64>().ok())
                    .unwrap_or(0)
            });
            let booked = checked_total(booked_refs.iter().map(|entry| entry.micro_dollars))?;
            let mut parts = Vec::new();
            let mut restored_total = 0_u64;
            for entry in &booked_refs {
                let (credit, held_back, consumed) =
                    Self::loss_parts(transaction, lot, processor, &entry.reference).await?;
                let (given_credit, given_held_back, given_consumed) =
                    Self::restored_parts(transaction, lot, processor, &entry.reference).await?;
                restored_total = checked_total(
                    [
                        restored_total,
                        given_credit,
                        given_held_back,
                        given_consumed,
                    ]
                    .into_iter(),
                )?;
                parts.push(LossParts {
                    reference: entry.reference.clone(),
                    credit,
                    held_back,
                    consumed,
                    given_credit,
                    given_held_back,
                    given_consumed,
                });
            }
            let net = booked.saturating_sub(restored_total);
            let desired = if dispute.stage == DisputeStage::Lost {
                dispute.micro_dollars
            } else {
                0
            };
            if desired > net {
                let reference = if booked == 0 {
                    base
                } else {
                    format!("{extra}{booked}")
                };
                losses.push((reference, desired - net));
            } else if desired < net {
                let mut need = net - desired;
                let first = corrections.len();
                let newest = parts
                    .last()
                    .map(|part| (part.reference.clone(), part.correction_key()));
                // Newest loss first.
                for part in parts.into_iter().rev() {
                    if need == 0 {
                        break;
                    }
                    let back_credit = need.min(part.credit.saturating_sub(part.given_credit));
                    need -= back_credit;
                    let back_held_back =
                        need.min(part.held_back.saturating_sub(part.given_held_back));
                    need -= back_held_back;
                    let back_loss = need.min(part.consumed.saturating_sub(part.given_consumed));
                    need -= back_loss;
                    if back_credit + back_held_back + back_loss > 0 {
                        let key = part.correction_key();
                        corrections.push(Correction {
                            reference: part.reference,
                            credit: back_credit,
                            held_back: back_held_back,
                            loss: back_loss,
                            unbooked: 0,
                            key,
                        });
                    }
                }
                if need > 0 {
                    match corrections.get_mut(first) {
                        Some(correction) => correction.unbooked = need,
                        None => {
                            if let Some((reference, key)) = newest {
                                corrections.push(Correction {
                                    reference,
                                    credit: 0,
                                    held_back: 0,
                                    loss: 0,
                                    unbooked: need,
                                    key,
                                });
                            }
                        }
                    }
                }
            }
        }
        Ok((losses, corrections))
    }
}

/// Attributes cash already in the journal that no refund's own chain books to the refunds whose
/// still unbooked cash is `needs` (in `ids` order): a refund this ledger paid (`paid`, by
/// processor refund id) to that id; then each earlier amount (`earlier`, oldest first) to the one
/// refund it can only be: the only one whose unbooked cash is at least that amount. An amount is
/// never an identity: when two refunds could hold it (one grown since, another of the same size),
/// or none can, it is unattributed, and the settlement books what is unbooked on the legacy
/// review instead of guessing. Returns which refunds an older build booked and the unattributed
/// cash; `needs` falls by what is attributed.
fn attribute_earlier_cash(
    ids: &[&str],
    needs: &mut [u64],
    paid: &[(String, u64)],
    earlier: &[u64],
) -> (Vec<bool>, u64) {
    let mut unattributed = 0_u64;
    let mut amounts = Vec::with_capacity(earlier.len() + paid.len());
    for (id, cash) in paid {
        match ids.iter().position(|candidate| candidate == id) {
            Some(index) => {
                let take = (*cash).min(needs[index]);
                needs[index] -= take;
                unattributed = unattributed.saturating_add(cash - take);
            }
            None => amounts.push(*cash),
        }
    }
    amounts.extend_from_slice(earlier);
    let mut older_booked = vec![false; needs.len()];
    for amount in amounts {
        let could_be: Vec<usize> = (0..needs.len())
            .filter(|index| needs[*index] >= amount)
            .collect();
        match could_be.as_slice() {
            [index] => {
                let index = *index;
                needs[index] -= amount;
                older_booked[index] = true;
            }
            _ => unattributed = unattributed.saturating_add(amount),
        }
    }
    (older_booked, unattributed)
}

#[cfg(test)]
mod attribution_tests {
    use super::attribute_earlier_cash;

    #[test]
    fn an_older_booking_goes_to_the_one_refund_it_can_be_not_the_first_id() {
        // re_z $12 was booked before the cutover; re_a $3 is new and sorts first.
        let mut needs = [3, 12];
        let (older, unattributed) =
            attribute_earlier_cash(&["re_a", "re_z"], &mut needs, &[], &[12]);
        assert_eq!((needs, older, unattributed), ([3, 0], vec![false, true], 0));
    }

    #[test]
    fn a_booking_two_refunds_could_be_stays_unattributed() {
        let mut needs = [5, 5];
        let (older, unattributed) =
            attribute_earlier_cash(&["re_a", "re_b"], &mut needs, &[], &[5]);
        assert_eq!(
            (needs, older, unattributed),
            ([5, 5], vec![false, false], 5)
        );
        // A summed booking no single refund explains stays unattributed too.
        let mut needs = [3, 4];
        let (_, unattributed) = attribute_earlier_cash(&["re_a", "re_b"], &mut needs, &[], &[7]);
        assert_eq!((needs, unattributed), ([3, 4], 7));
    }

    #[test]
    fn an_equal_amount_is_no_identity_when_the_older_refund_has_grown_since() {
        // re_z was booked at $12 and has grown to $14; re_a arrives at $12: either could hold it.
        let mut needs = [12, 14];
        let (older, unattributed) =
            attribute_earlier_cash(&["re_a", "re_z"], &mut needs, &[], &[12]);
        assert_eq!(
            (needs, older, unattributed),
            ([12, 14], vec![false, false], 12)
        );
    }

    #[test]
    fn a_refund_this_ledger_paid_is_its_own_id_s_and_a_grown_one_is_matched_by_size() {
        let mut needs = [6, 14];
        let (older, unattributed) = attribute_earlier_cash(
            &["re_c", "re_g"],
            &mut needs,
            &[("re_c".to_owned(), 6)],
            &[12],
        );
        assert_eq!((needs, older, unattributed), ([0, 2], vec![false, true], 0));
    }
}
