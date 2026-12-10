//! One durable settlement boundary per receipt, shared by every processor.
//!
//! Every refund and dispute event is first recorded as a fact keyed by the processor's own id
//! (`hosted.checkout_refund`, `hosted.checkout_dispute`), then the ledger is reconciled to all the
//! facts of the receipt (`Finance::settle_purchase`), inside the transaction that holds the
//! receipt's row lock. The facts are order-free and idempotent, so the order of delivery, replays
//! and races between processes cannot make the receipt and the ledger diverge: a close delivered
//! before its open is stored final and the late open changes nothing, and the ledger takes back
//! `min(purchase, lost disputes + refunds)` whichever came first. A purchase is posted together
//! with the restrictions its facts already carry, in one ledger transaction, so a credit with a
//! known reversal is never spendable.

use tokio_postgres::Transaction;

use df_types::CheckoutId;

use super::{Processor, provider::Error};
use crate::finance::{DisputeFact, DisputeStage, Facts, Finance, Ledger, RefundFact};

/// The receipt being settled. `keys` are the ledger processor keys its payment may be posted
/// under (the mode key and, in test mode, the key an older build used).
pub(super) struct Receipt<'a> {
    pub(super) processor: Processor,
    pub(super) operation: CheckoutId,
    pub(super) cents: u32,
    pub(super) keys: &'a [&'a str],
}

/// What reconciling the ledger to the receipt's facts found.
pub(super) struct Settled {
    pub(super) ledger: Ledger,
    /// A dispute is open: the credit is frozen until it closes.
    pub(super) is_held: bool,
}

impl Settled {
    /// Nothing is left to spend: every lot was taken back (or none was ever posted for a purchase
    /// whose reversal was already known).
    pub(super) fn is_taken_back(&self) -> bool {
        self.ledger.found && self.ledger.remaining_micro_dollars == 0
    }
}

/// The provider's own times for a fact: when it last changed (orders a dispute's stages and a
/// refund against them) and when a dispute was opened.
#[derive(Debug, Clone, Default)]
pub(super) struct Timing {
    pub(super) changed: Option<String>,
    pub(super) opened: Option<String>,
}

/// What a provider reported about a dispute: one of the ledger's stages, or a case closed without
/// a decision because a replacement case exists (PayPal's `NONE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Recorded {
    Stage(DisputeStage),
    /// Held until a case opened after it is recorded for the same receipt; that case then carries
    /// the hold and decides it, so a replaced case never holds for good nor twice.
    Replaced,
}

/// Records a dispute at `stage`. A dispute moves from open to a final stage once and never back;
/// a final stage delivered first is kept and the late open only marks that it was seen. With
/// `authoritative` (PayPal), the provider's own update time orders the deliveries: a later one
/// replaces an earlier one, and an older or replayed one never overwrites a newer; without times
/// a later final stage replaces an earlier final one. Returns `Mismatch` when the dispute id
/// already belongs to another receipt.
pub(super) async fn record_dispute(
    transaction: &Transaction<'_>,
    receipt: &Receipt<'_>,
    dispute_id: &str,
    cents: u64,
    stage: Recorded,
    authoritative: bool,
    timing: &Timing,
) -> Result<(), Error> {
    let amount = i64::try_from(cents).map_err(|_| Error::Mismatch)?;
    let (state, opened) = match stage {
        Recorded::Stage(DisputeStage::Open) => ("open", true),
        Recorded::Stage(DisputeStage::Lost) => ("lost", false),
        Recorded::Stage(DisputeStage::Released) => ("released", false),
        Recorded::Replaced => ("replaced", false),
    };
    let row = transaction
        .query_one(
            "INSERT INTO hosted.checkout_dispute(\
             processor,dispute_id,operation_id,amount_cents,state,opened,provider_time,opened_time\
             ) VALUES($1,$2,$3,$4,$5,$6,$8,$9) \
             ON CONFLICT(processor,dispute_id) DO UPDATE SET \
               opened = checkout_dispute.opened OR excluded.opened, \
               opened_time = coalesce(checkout_dispute.opened_time, excluded.opened_time), \
               state = CASE \
                 WHEN $7 AND checkout_dispute.provider_time IS NOT NULL \
                      AND excluded.provider_time IS NOT NULL \
                   THEN CASE WHEN excluded.provider_time >= checkout_dispute.provider_time \
                             THEN excluded.state ELSE checkout_dispute.state END \
                 WHEN checkout_dispute.state = 'open' OR ($7 AND excluded.state <> 'open') \
                   THEN excluded.state ELSE checkout_dispute.state END, \
               amount_cents = CASE \
                 WHEN $7 AND checkout_dispute.provider_time IS NOT NULL \
                      AND excluded.provider_time IS NOT NULL \
                   THEN CASE WHEN excluded.provider_time >= checkout_dispute.provider_time \
                             THEN excluded.amount_cents ELSE checkout_dispute.amount_cents END \
                 WHEN checkout_dispute.state = 'open' OR ($7 AND excluded.state <> 'open') \
                   THEN excluded.amount_cents ELSE checkout_dispute.amount_cents END, \
               provider_time = CASE \
                 WHEN excluded.provider_time IS NOT NULL \
                      AND (checkout_dispute.provider_time IS NULL \
                           OR excluded.provider_time >= checkout_dispute.provider_time) \
                   THEN excluded.provider_time ELSE checkout_dispute.provider_time END \
             RETURNING operation_id",
            &[
                &receipt.processor.name(),
                &dispute_id,
                &&receipt.operation.as_bytes()[..],
                &amount,
                &state,
                &opened,
                &authoritative,
                &timing.changed,
                &timing.opened,
            ],
        )
        .await
        .map_err(Error::Database)?;
    let owner: Vec<u8> = row.try_get(0).map_err(Error::Database)?;
    if owner != receipt.operation.as_bytes() {
        return Err(Error::Mismatch);
    }
    Ok(())
}

/// Records one refund. Stripe reports the charge's cumulative total under one id, so a larger
/// total raises the row; PayPal reports each refund under its own id, so the receipt's total is
/// the sum of rows. Either way a replay changes nothing.
pub(super) async fn record_refund(
    transaction: &Transaction<'_>,
    receipt: &Receipt<'_>,
    refund_id: &str,
    cents: u64,
    replace: bool,
    time: Option<&str>,
) -> Result<(), Error> {
    let amount = i64::try_from(cents).map_err(|_| Error::Mismatch)?;
    // A total only grows unless the provider's own current reading (`replace`) says otherwise: a
    // refund that failed or was canceled lowers it, and a stale lower total from an event that
    // arrived out of order never does.
    let row = transaction
        .query_one(
            "INSERT INTO hosted.checkout_refund(\
             processor,refund_id,operation_id,amount_cents,provider_time\
             ) VALUES($1,$2,$3,$4,$6) \
             ON CONFLICT(processor,refund_id) DO UPDATE SET \
               amount_cents = CASE WHEN $5 THEN excluded.amount_cents \
                                   ELSE GREATEST(checkout_refund.amount_cents, \
                                                 excluded.amount_cents) END, \
               provider_time = coalesce(checkout_refund.provider_time, excluded.provider_time) \
             RETURNING operation_id",
            &[
                &receipt.processor.name(),
                &refund_id,
                &&receipt.operation.as_bytes()[..],
                &amount,
                &replace,
                &time,
            ],
        )
        .await
        .map_err(Error::Database)?;
    let owner: Vec<u8> = row.try_get(0).map_err(Error::Database)?;
    if owner != receipt.operation.as_bytes() {
        return Err(Error::Mismatch);
    }
    Ok(())
}

/// The id prefix of a refund imported from the ledger by migration 0107.
const LEGACY_REFUND_PREFIX: &str = "ledger:";

/// Every fact the receipt recorded, in the ledger's own units.
pub(super) async fn facts(
    transaction: &Transaction<'_>,
    receipt: &Receipt<'_>,
) -> Result<Facts, Error> {
    let operation = &receipt.operation.as_bytes()[..];
    let micro = |cents: i64| -> Result<u64, Error> {
        u64::try_from(cents)
            .map_err(|_| Error::Mismatch)?
            .checked_mul(10_000)
            .ok_or(Error::Mismatch)
    };
    let mut facts = Facts::default();
    let (mut legacy, mut provided) = (0_u64, 0_u64);
    let mut opened_at: Vec<Option<String>> = Vec::new();
    let mut replaced: Vec<bool> = Vec::new();
    let mut refund_times: Vec<Option<String>> = Vec::new();
    for row in transaction
        .query(
            "SELECT dispute_id,amount_cents,state,opened_time FROM hosted.checkout_dispute \n\
             WHERE processor=$1 AND operation_id=$2 ORDER BY dispute_id",
            &[&receipt.processor.name(), &operation],
        )
        .await
        .map_err(Error::Database)?
    {
        opened_at.push(row.try_get(3).map_err(Error::Database)?);
        let state: String = row.try_get(2).map_err(Error::Database)?;
        replaced.push(state == "replaced");
        facts.disputes.push(DisputeFact {
            id: row.try_get(0).map_err(Error::Database)?,
            micro_dollars: micro(row.try_get(1).map_err(Error::Database)?)?,
            stage: match state.as_str() {
                "open" | "replaced" => DisputeStage::Open,
                "lost" => DisputeStage::Lost,
                _ => DisputeStage::Released,
            },
        });
    }
    // A replaced case holds until its replacement, a case opened after it, is recorded; from then
    // on only the replacement holds and decides, whatever order the two were delivered in.
    for (index, (dispute, (is_replaced, opened))) in facts
        .disputes
        .iter_mut()
        .zip(replaced.iter().zip(&opened_at))
        .enumerate()
    {
        let (true, Some(opened)) = (*is_replaced, opened) else {
            continue;
        };
        if opened_at
            .iter()
            .enumerate()
            .any(|(other, time)| other != index && time.as_ref().is_some_and(|time| time > opened))
        {
            dispute.stage = DisputeStage::Released;
        }
    }
    for row in transaction
        .query(
            "SELECT refund_id,amount_cents,provider_time FROM hosted.checkout_refund \n\
             WHERE processor=$1 AND operation_id=$2 ORDER BY refund_id",
            &[&receipt.processor.name(), &operation],
        )
        .await
        .map_err(Error::Database)?
    {
        let id: String = row.try_get(0).map_err(Error::Database)?;
        let time: Option<String> = row.try_get(2).map_err(Error::Database)?;
        let micro_dollars = micro(row.try_get(1).map_err(Error::Database)?)?;
        if id.starts_with(LEGACY_REFUND_PREFIX) {
            legacy = legacy.checked_add(micro_dollars).ok_or(Error::Mismatch)?;
        } else {
            provided = provided.checked_add(micro_dollars).ok_or(Error::Mismatch)?;
            refund_times.push(time);
            facts.refunds.push(RefundFact { id, micro_dollars });
        }
    }
    // A refund an earlier build already wrote off was imported under a name of its own. When the
    // processor reports the same refund (a replay, a later cumulative total) it describes the same
    // money, so the imported amount only stands for what the processor's own facts do not yet
    // cover.
    if legacy > provided {
        facts.refunds.push(RefundFact {
            id: format!("{LEGACY_REFUND_PREFIX}remainder"),
            micro_dollars: legacy - provided,
        });
    }
    // One debit per money movement. A refund made after a dispute was opened is the merchant
    // resolving that dispute: the same money, already refunded, is not also lost to it. Each lost
    // dispute is reduced by the refunds made since it opened, each refund counted once.
    let mut refunded_since: Vec<(Option<&String>, u64)> = facts
        .refunds
        .iter()
        .zip(&refund_times)
        .map(|(refund, time)| (time.as_ref(), refund.micro_dollars))
        .collect();
    for (dispute, opened) in facts.disputes.iter_mut().zip(&opened_at) {
        let Some(opened) = opened else {
            continue;
        };
        if dispute.stage != DisputeStage::Lost {
            continue;
        }
        for (time, left) in &mut refunded_since {
            if *left == 0 || dispute.micro_dollars == 0 {
                continue;
            }
            if time.is_some_and(|time| time >= opened) {
                let covered = dispute.micro_dollars.min(*left);
                dispute.micro_dollars -= covered;
                *left -= covered;
            }
        }
    }
    Ok(facts)
}

impl Facts {
    /// Whether the facts end the whole purchase: refunds reaching its amount, or a lost dispute of
    /// all of it.
    pub(super) fn is_wholly_reversed(&self, cents: u32) -> bool {
        let whole = u64::from(cents) * 10_000;
        self.refunds
            .iter()
            .try_fold(0_u64, |sum, refund| sum.checked_add(refund.micro_dollars))
            .is_none_or(|total| total >= whole)
            || self.disputes.iter().any(|dispute| {
                dispute.stage == DisputeStage::Lost && dispute.micro_dollars >= whole
            })
    }
}

impl Settled {
    /// What the ledger reported for `facts`: a dispute is open while any fact says so.
    pub(super) fn of(ledger: Ledger, facts: &Facts) -> Self {
        Self {
            ledger,
            is_held: facts
                .disputes
                .iter()
                .any(|dispute| dispute.stage == DisputeStage::Open),
        }
    }
}

/// Maps a finance port error during settlement reconciliation so terminal closed-loop balance-cap
/// collisions become [`Error::BalanceCapExceeded`] (200 OK + `on_hold` for operator review)
/// instead of looping 503 retries forever.
fn map_finance_error(error: df_portal::app_api::ports::PortError) -> Error {
    if matches!(
        error,
        df_portal::app_api::ports::PortError::Refused(
            df_account_app::wire::Refusal::AmountOutOfRange
        )
    ) {
        Error::BalanceCapExceeded
    } else {
        Error::Finance(error)
    }
}

/// Reconciles the ledger to every fact of the receipt. The caller holds the receipt's row lock
/// (`SELECT ... FOR UPDATE` in `transaction`) until it commits the receipt flags this returns.
pub(super) async fn reconcile(
    transaction: &Transaction<'_>,
    finance: &Finance,
    receipt: &Receipt<'_>,
) -> Result<Settled, Error> {
    let facts = facts(transaction, receipt).await?;
    let ledger = finance
        .settle_purchase(
            receipt.keys,
            &df_commerce::finance_ids::hex(receipt.operation.as_bytes()),
            &facts,
        )
        .await
        .map_err(map_finance_error)?;
    Ok(Settled::of(ledger, &facts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use df_account_app::wire::Refusal;
    use df_portal::app_api::ports::PortError;

    #[test]
    fn reconcile_maps_amount_out_of_range_to_terminal_balance_cap_exceeded() {
        assert!(matches!(
            map_finance_error(PortError::Refused(Refusal::AmountOutOfRange)),
            Error::BalanceCapExceeded
        ));
        assert!(matches!(
            map_finance_error(PortError::Unavailable),
            Error::Finance(PortError::Unavailable)
        ));
    }
}
