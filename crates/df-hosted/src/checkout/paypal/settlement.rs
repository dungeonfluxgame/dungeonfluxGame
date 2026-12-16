//! PayPal webhook event deduplication, capture crediting, and dispute/refund fact settlement.

use df_portal::app_api::ports::PortError;
use df_types::{AccountId, CheckoutId};

use super::{Fact, Paypal, pool_error};
use crate::{
    checkout::{
        Processor,
        paypal_provider::{Capture, Order, cents, dollars, valid_id},
        provider::Error,
        settlement::{self, Receipt},
    },
    finance::Finance,
};

impl Paypal {
    /// Claims a `CHECKOUT.ORDER.APPROVED` webhook event in `hosted.paypal_event` before issuing
    /// outbound capture/inspect calls. Returns `Ok(true)` if the caller should proceed, `Ok(false)`
    /// if this exact event was already completed (deduplicated replay), or `Err(Error::Mismatch)`
    /// if the event id is already bound to a different checkout/order/kind.
    pub(in crate::checkout) async fn claim_approved_event(
        &self,
        event: &str,
        operation: CheckoutId,
        order_id: &str,
    ) -> Result<bool, Error> {
        let mut connection = self.connection.acquire().await.map_err(pool_error)?;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(Error::Database)?;
        let row = transaction
            .query_one(
                "INSERT INTO hosted.paypal_event(event_id,operation_id,capture_id,event_kind) \
                 VALUES($1,$2,$3,'APPROVED') \
                 ON CONFLICT(event_id) DO UPDATE SET event_id=excluded.event_id \
                 RETURNING operation_id,capture_id,event_kind,credited",
                &[&event, &&operation.as_bytes()[..], &order_id],
            )
            .await
            .map_err(Error::Database)?;
        if row.try_get::<_, Vec<u8>>(0).map_err(Error::Database)? != operation.as_bytes()
            || row.try_get::<_, String>(1).map_err(Error::Database)? != order_id
            || row.try_get::<_, String>(2).map_err(Error::Database)? != "APPROVED"
        {
            return Err(Error::Mismatch);
        }
        let credited: bool = row.try_get(3).map_err(Error::Database)?;
        transaction.commit().await.map_err(Error::Database)?;
        Ok(!credited)
    }

    /// Marks an already-claimed webhook event row in `hosted.paypal_event` as completed so
    /// subsequent replays are deduplicated without outbound PayPal calls.
    pub(in crate::checkout) async fn mark_event_credited(&self, event: &str) -> Result<(), Error> {
        let connection = self.connection.acquire().await.map_err(pool_error)?;
        connection
            .client
            .execute(
                "UPDATE hosted.paypal_event SET credited=true WHERE event_id=$1",
                &[&event],
            )
            .await
            .map_err(Error::Database)?;
        Ok(())
    }

    /// Checks whether a `PAYMENT.CAPTURE.COMPLETED` event id is already recorded in
    /// `hosted.paypal_event` before issuing outbound `provider.inspect`. Returns `Ok(true)` if
    /// processing should continue, `Ok(false)` if this exact event was already completed, or
    /// `Err(Error::Mismatch)` if the event id belongs to another operation/capture/kind.
    pub(in crate::checkout) async fn check_completed_event(
        &self,
        event: &str,
        operation: CheckoutId,
        capture_id: &str,
    ) -> Result<bool, Error> {
        let connection = self.connection.acquire().await.map_err(pool_error)?;
        let row = connection
            .client
            .query_opt(
                "SELECT operation_id,capture_id,event_kind,credited \
                 FROM hosted.paypal_event WHERE event_id=$1",
                &[&event],
            )
            .await
            .map_err(Error::Database)?;
        let Some(row) = row else {
            return Ok(true);
        };
        if row.try_get::<_, Vec<u8>>(0).map_err(Error::Database)? != operation.as_bytes()
            || row.try_get::<_, String>(1).map_err(Error::Database)? != capture_id
            || row.try_get::<_, String>(2).map_err(Error::Database)? != "COMPLETED"
        {
            return Err(Error::Mismatch);
        }
        let credited: bool = row.try_get(3).map_err(Error::Database)?;
        Ok(!credited)
    }

    pub(in crate::checkout) async fn credit(
        &self,
        operation: CheckoutId,
        order_id: &str,
        capture: &Capture,
        refunds: &[(String, u64, Option<String>)],
        event: Option<&str>,
        finance: &Finance,
    ) -> Result<(), Error> {
        if !is_captured(&capture.status) || !valid_id(&capture.id) {
            return Err(Error::Mismatch);
        }
        let reference = df_commerce::finance_ids::hex(operation.as_bytes());
        if capture
            .custom_id
            .as_ref()
            .is_some_and(|id| id != &reference)
        {
            return Err(Error::Mismatch);
        }
        // Serializes receipt settlement; cancellation rolls back this acknowledgement, while
        // Finance repairs its separate durable commit via the canonical processor/operation
        // business key.
        let mut connection = self.connection.acquire().await.map_err(pool_error)?;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(Error::Database)?;
        let row = transaction
            .query_opt(
                "SELECT account_id,amount_cents,currency,is_test_mode,paypal_order_id,capture_id,\
                 paid,capture_marker,closed,on_hold FROM hosted.paypal_checkout \
                 WHERE operation_id=$1 FOR UPDATE",
                &[&&operation.as_bytes()[..]],
            )
            .await
            .map_err(Error::Database)?
            .ok_or(Error::Mismatch)?;
        let cents: i32 = row.try_get(1).map_err(Error::Database)?;
        let cents = u32::try_from(cents).map_err(|_| Error::Mismatch)?;
        let previous_capture: Option<String> = row.try_get(5).map_err(Error::Database)?;
        let marker: Option<String> = row.try_get(7).map_err(Error::Database)?;
        let closed: bool = row.try_get(8).map_err(Error::Database)?;
        let on_hold: bool = row.try_get(9).map_err(Error::Database)?;
        if capture.amount.value != dollars(cents)
            || capture.amount.currency_code
                != row.try_get::<_, String>(2).map_err(Error::Database)?
            || row.try_get::<_, bool>(3).map_err(Error::Database)? != self.provider.is_test_mode()
            || row
                .try_get::<_, Option<String>>(4)
                .map_err(Error::Database)?
                .as_deref()
                != Some(order_id)
            || previous_capture
                .as_deref()
                .is_some_and(|id| id != capture.id)
            || marker.as_deref() == Some("DENIED")
        {
            return Err(Error::Mismatch);
        }
        if let Some(event) = event {
            bind_event(&transaction, event, operation, &capture.id, "COMPLETED").await?;
        }
        let paid: bool = row.try_get(6).map_err(Error::Database)?;
        if !paid && closed && on_hold {
            if let Some(event) = event {
                transaction
                    .execute(
                        "UPDATE hosted.paypal_event SET credited=true WHERE event_id=$1",
                        &[&event],
                    )
                    .await
                    .map_err(Error::Database)?;
            }
            transaction.commit().await.map_err(Error::Database)?;
            return Ok(());
        }
        let updated_capture = transaction
            .execute(
                "UPDATE hosted.paypal_checkout SET capture_id=$2 WHERE operation_id=$1 \
                 AND NOT EXISTS(\
                     SELECT 1 FROM hosted.paypal_checkout \
                     WHERE capture_id=$2 AND operation_id<>$1\
                 )",
                &[&&operation.as_bytes()[..], &capture.id],
            )
            .await
            .map_err(Error::Database)?;
        if updated_capture != 1 {
            return Err(Error::Mismatch);
        }
        let receipt = self.receipt(operation, cents);
        // The refunds PayPal already reports on this very order are facts of the receipt before
        // anything is posted, so a capture that was refunded is never credited in full. They are
        // read on every completion, including a replay for a receipt already paid.
        for (refund, refunded, time) in refunds {
            settlement::record_refund(
                &transaction,
                &receipt,
                refund,
                *refunded,
                false,
                time.as_deref(),
            )
            .await?;
        }
        if paid {
            let settled = match settlement::reconcile(&transaction, finance, &receipt).await {
                Ok(settled) => settled,
                Err(Error::BalanceCapExceeded) => {
                    // Terminal balance-cap collision during replay reconciliation: flag `on_hold`
                    // for operator remediation, mark the webhook event credited so retries stop,
                    // and commit before returning terminal `BalanceCapExceeded` (200 OK).
                    transaction
                        .execute(
                            "UPDATE hosted.paypal_checkout SET on_hold = true \
                             WHERE operation_id=$1",
                            &[&&operation.as_bytes()[..]],
                        )
                        .await
                        .map_err(Error::Database)?;
                    if let Some(event) = event {
                        transaction
                            .execute(
                                "UPDATE hosted.paypal_event SET credited=true WHERE event_id=$1",
                                &[&event],
                            )
                            .await
                            .map_err(Error::Database)?;
                    }
                    transaction.commit().await.map_err(Error::Database)?;
                    df_observe::record_audit_line(
                        "hosted.paypal_replay_reconcile_balance_cap_exceeded",
                        format!(
                            "SPEND paypal_replay_reconcile_balance_cap_exceeded \
                             operation={reference} capture={} cents={cents} \
                             action=operator_review_required",
                            capture.id
                        ),
                    );
                    return Err(Error::BalanceCapExceeded);
                }
                Err(error) => return Err(error),
            };
            if settled.ledger.found {
                Self::write_flags(
                    &transaction,
                    operation,
                    true,
                    settled.is_taken_back(),
                    settled.is_held,
                )
                .await?;
            }
        }
        if !paid {
            // The posting commits together with every refund and dispute already recorded for
            // this receipt, so the credit is never spendable before they apply.
            let account: Vec<u8> = row.try_get(0).map_err(Error::Database)?;
            let facts = settlement::facts(&transaction, &receipt).await?;
            let ledger = match finance
                .paypal_purchase(
                    AccountId::from_bytes(&account).map_err(|_| Error::Mismatch)?,
                    cents,
                    &reference,
                    self.provider.is_test_mode(),
                    &facts,
                )
                .await
            {
                Ok(ledger) => ledger,
                Err(PortError::Refused(df_account_app::wire::Refusal::AmountOutOfRange)) => {
                    // Terminal balance-cap collision at settlement: keep `paid = false` (no credit
                    // granted), close `replayable` (`closed = true`) and flag `on_hold = true` for
                    // operator refund/remediation, and mark `hosted.paypal_event.credited = true`
                    // so signed replays deduplicate without redundant outbound PayPal API calls.
                    transaction
                        .execute(
                            "UPDATE hosted.paypal_checkout \
                             SET paid = false, closed = true, on_hold = true \
                             WHERE operation_id=$1",
                            &[&&operation.as_bytes()[..]],
                        )
                        .await
                        .map_err(Error::Database)?;
                    if let Some(event) = event {
                        transaction
                            .execute(
                                "UPDATE hosted.paypal_event SET credited=true WHERE event_id=$1",
                                &[&event],
                            )
                            .await
                            .map_err(Error::Database)?;
                    }
                    transaction.commit().await.map_err(Error::Database)?;
                    df_observe::record_audit_line(
                        "hosted.paypal_settlement_balance_cap_exceeded",
                        format!(
                            "SPEND paypal_settlement_balance_cap_exceeded operation={reference} \
                             capture={} cents={cents} action=operator_review_required",
                            capture.id
                        ),
                    );
                    return Err(Error::BalanceCapExceeded);
                }
                Err(err) => return Err(Error::Finance(err)),
            };
            let settled = settlement::Settled::of(ledger, &facts);
            if !settled.ledger.found {
                return Err(Error::Finance(PortError::Unavailable));
            }
            Self::write_flags(
                &transaction,
                operation,
                true,
                settled.is_taken_back(),
                settled.is_held,
            )
            .await?;
        }
        if let Some(event) = event {
            transaction
                .execute(
                    "UPDATE hosted.paypal_event SET credited=true WHERE event_id=$1",
                    &[&event],
                )
                .await
                .map_err(Error::Database)?;
        }
        transaction.commit().await.map_err(Error::Database)?;
        df_observe::record_audit_line(
            "hosted.paypal_credited",
            format!(
                "SPEND paypal_credited operation={reference} capture={} replay={paid}",
                capture.id
            ),
        );
        Ok(())
    }

    /// The receipt of `operation`, for settlement.
    fn receipt(&self, operation: CheckoutId, cents: u32) -> Receipt<'static> {
        Receipt {
            processor: Processor::PAYPAL,
            operation,
            cents,
            keys: if self.provider.is_test_mode() {
                &["paypal_sandbox", "paypal"]
            } else {
                &["paypal"]
            },
        }
    }

    /// Writes the receipt flags settlement decided: `is_credited` before the money was taken back,
    /// `is_taken_back` once nothing is left (a whole refund, reversal or lost dispute), and whether
    /// a dispute holds what remains.
    async fn write_flags(
        transaction: &tokio_postgres::Transaction<'_>,
        operation: CheckoutId,
        is_credited: bool,
        is_taken_back: bool,
        is_held: bool,
    ) -> Result<(), Error> {
        transaction
            .execute(
                "UPDATE hosted.paypal_checkout SET paid = $2 AND NOT $3, \
                 capture_marker = CASE WHEN $3 THEN 'REVERSED' ELSE capture_marker END, \
                 on_hold = $4 AND $2 AND NOT $3 WHERE operation_id=$1",
                &[
                    &&operation.as_bytes()[..],
                    &is_credited,
                    &is_taken_back,
                    &is_held,
                ],
            )
            .await
            .map_err(Error::Database)?;
        Ok(())
    }

    /// The checkout that owns `capture`: the receipt that recorded it, else the one whose order
    /// PayPal says the capture belongs to (a refund or dispute can arrive before the receipt has
    /// the capture, and `order_hint` is only used when the event names it). `None` for a capture
    /// of another business on the same PayPal account.
    async fn operation_for_capture(
        &self,
        capture: &str,
        order_hint: Option<&str>,
    ) -> Result<Option<CheckoutId>, Error> {
        if !valid_id(capture) {
            return Err(Error::Mismatch);
        }
        {
            let connection = self.connection.acquire().await.map_err(pool_error)?;
            let known = connection
                .client
                .query_opt(
                    "SELECT operation_id FROM hosted.paypal_checkout \
                     WHERE capture_id=$1 AND is_test_mode=$2",
                    &[&capture, &self.provider.is_test_mode()],
                )
                .await
                .map_err(Error::Database)?;
            if let Some(row) = known {
                let operation: Vec<u8> = row.try_get(0).map_err(Error::Database)?;
                return CheckoutId::from_bytes(&operation)
                    .map(Some)
                    .map_err(|_| Error::Mismatch);
            }
        }
        let order = match order_hint {
            Some(order) => order.to_owned(),
            None => {
                self.provider
                    .lookup_capture(capture)
                    .await?
                    .supplementary_data
                    .ok_or(Error::Mismatch)?
                    .related_ids
                    .order_id
            }
        };
        self.operation_for_order(&order).await
    }

    /// Applies one processor fact about `capture` to its receipt: the fact is recorded under the
    /// receipt's row lock and, if the purchase is credited, the ledger is reconciled to all the
    /// receipt's facts in the same transaction, so the order of events, replays and races between
    /// processes cannot leave the receipt and the ledger apart. A fact that arrives before the
    /// credit waits in its record and is applied before the credit becomes spendable (`credit`).
    pub(in crate::checkout) async fn settle_fact(
        &self,
        finance: &Finance,
        event: &str,
        capture: &str,
        order_hint: Option<&str>,
        fact: Fact,
    ) -> Result<(), Error> {
        let Some(operation) = self.operation_for_capture(capture, order_hint).await? else {
            df_observe::record_audit_line(
                "hosted.paypal_fact_foreign",
                format!("SPEND paypal_fact_foreign kind={}", fact.kind()),
            );
            return Ok(());
        };
        let mut connection = self.connection.acquire().await.map_err(pool_error)?;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(Error::Database)?;
        let row = transaction
            .query_opt(
                "SELECT amount_cents,is_test_mode,paid,capture_id \
                 FROM hosted.paypal_checkout WHERE operation_id=$1 FOR UPDATE",
                &[&&operation.as_bytes()[..]],
            )
            .await
            .map_err(Error::Database)?
            .ok_or(Error::Mismatch)?;
        let cents: i32 = row.try_get(0).map_err(Error::Database)?;
        let cents = u32::try_from(cents).map_err(|_| Error::Mismatch)?;
        let known_capture: Option<String> = row.try_get(3).map_err(Error::Database)?;
        if row.try_get::<_, bool>(1).map_err(Error::Database)? != self.provider.is_test_mode()
            || known_capture
                .as_deref()
                .is_some_and(|known| known != capture)
        {
            return Err(Error::Mismatch);
        }
        bind_event(&transaction, event, operation, capture, fact.kind()).await?;
        let receipt = self.receipt(operation, cents);
        match &fact {
            Fact::Denied => {
                transaction
                    .execute(
                        "UPDATE hosted.paypal_checkout \
                         SET capture_marker=coalesce(capture_marker,'DENIED') \
                         WHERE operation_id=$1",
                        &[&&operation.as_bytes()[..]],
                    )
                    .await
                    .map_err(Error::Database)?;
            }
            Fact::Refunded {
                refund,
                cents,
                time,
            } => {
                settlement::record_refund(
                    &transaction,
                    &receipt,
                    refund,
                    *cents,
                    false,
                    time.as_deref(),
                )
                .await?;
            }
            Fact::Dispute {
                dispute,
                cents: disputed,
                stage,
                timing,
            } => {
                let whole = u64::from(receipt.cents);
                settlement::record_dispute(
                    &transaction,
                    &receipt,
                    dispute,
                    disputed.unwrap_or(whole),
                    *stage,
                    true,
                    timing,
                )
                .await?;
            }
        }
        // The fact is committed on its own before the ledger is touched. Finance commits in its own
        // transaction, so a fact that only existed in this one could be rolled back after the
        // ledger had already acted on it, and the next settlement would undo what it did.
        transaction.commit().await.map_err(Error::Database)?;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(Error::Database)?;
        let paid: bool = transaction
            .query_one(
                "SELECT paid FROM hosted.paypal_checkout WHERE operation_id=$1 FOR UPDATE",
                &[&&operation.as_bytes()[..]],
            )
            .await
            .map_err(Error::Database)?
            .try_get(0)
            .map_err(Error::Database)?;
        if !matches!(fact, Fact::Denied) {
            let settled = match settlement::reconcile(&transaction, finance, &receipt).await {
                Ok(settled) => settled,
                Err(Error::BalanceCapExceeded) => {
                    // Terminal balance-cap collision on dispute reversal/correction: flag `on_hold`
                    // for operator remediation and commit so PayPal stops 503 retry storms.
                    transaction
                        .execute(
                            "UPDATE hosted.paypal_checkout SET on_hold = true \
                             WHERE operation_id=$1",
                            &[&&operation.as_bytes()[..]],
                        )
                        .await
                        .map_err(Error::Database)?;
                    transaction.commit().await.map_err(Error::Database)?;
                    df_observe::record_audit_line(
                        "hosted.paypal_reconcile_balance_cap_exceeded",
                        format!(
                            "SPEND paypal_reconcile_balance_cap_exceeded operation={} \
                             status={} action=operator_review_required",
                            df_commerce::finance_ids::hex(operation.as_bytes()),
                            fact.kind()
                        ),
                    );
                    return Err(Error::BalanceCapExceeded);
                }
                Err(error) => return Err(error),
            };
            if settled.ledger.found {
                // A lot exists whether or not the acknowledgement of its posting ever committed
                // (the posting and the receipt are two commits), so the credit is real and the
                // flags follow the ledger; the fact is applied either way, never left waiting.
                Self::write_flags(
                    &transaction,
                    operation,
                    true,
                    settled.is_taken_back(),
                    settled.is_held,
                )
                .await?;
            } else if paid {
                return Err(Error::Finance(PortError::Unavailable));
            } else if settlement::facts(&transaction, &receipt)
                .await?
                .is_wholly_reversed(receipt.cents)
            {
                // Nothing was credited and nothing now will be: the checkout failed.
                Self::write_flags(&transaction, operation, false, true, false).await?;
            }
        }
        transaction.commit().await.map_err(Error::Database)?;
        df_observe::record_audit_line(
            "hosted.paypal_marked",
            format!(
                "SPEND paypal_marked operation={} status={}",
                df_commerce::finance_ids::hex(operation.as_bytes()),
                fact.kind()
            ),
        );
        Ok(())
    }
}

/// The completed refunds PayPal reports on the order's purchase unit, as `(id, cents)`. A refund
/// whose amount cannot be read is refused. A capture PayPal says was refunded whose refund list is
/// missing or empty is never read as "no refunds": a fully `REFUNDED` capture counts as refunded
/// in whole, and a `PARTIALLY_REFUNDED` one, whose amount is not stated, is `NotReady` until the
/// refunds can be read (the webhook and the sweep retry), so credit is never posted past it.
pub(in crate::checkout) fn order_refunds(
    order: &Order,
) -> Result<Vec<(String, u64, Option<String>)>, Error> {
    let Some(payments) = order
        .purchase_units
        .first()
        .and_then(|unit| unit.payments.as_ref())
    else {
        return Ok(Vec::new());
    };
    let mut refunds = payments
        .refunds
        .iter()
        .filter(|refund| refund.status == "COMPLETED")
        .map(|refund| {
            Ok((
                refund.id.clone(),
                cents(&refund.amount).ok_or(Error::Mismatch)?,
                refund.create_time.clone(),
            ))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    if let Some(capture) = payments.captures.first() {
        match capture.status.as_str() {
            // Refunded in whole: whatever the list does not account for is refunded too.
            "REFUNDED" => {
                let whole = cents(&capture.amount).ok_or(Error::Mismatch)?;
                let listed = refunds
                    .iter()
                    .try_fold(0_u64, |sum, (_, refunded, _)| sum.checked_add(*refunded))
                    .ok_or(Error::Mismatch)?;
                if listed < whole {
                    refunds.push((
                        format!("capture-refunded:{}", capture.id),
                        whole - listed,
                        None,
                    ));
                }
            }
            "PARTIALLY_REFUNDED" if refunds.is_empty() => return Err(Error::NotReady),
            _ => {}
        }
    }
    Ok(refunds)
}

/// Whether a capture status means PayPal took the money (before or after any refund).
fn is_captured(status: &str) -> bool {
    matches!(status, "COMPLETED" | "PARTIALLY_REFUNDED" | "REFUNDED")
}

/// The verified capture of a completed order, or `None` while PayPal still reports it pending
/// (an e-check or a review: nothing is wrong, the capture completes later). Anything that does not
/// match the receipt, or a capture that ended without payment, is a mismatch.
pub(in crate::checkout) fn verified_capture<'a>(
    order: &'a Order,
    order_id: &str,
    operation: &str,
) -> Result<Option<&'a Capture>, Error> {
    if order.id != order_id || order.status != "COMPLETED" || order.purchase_units.len() != 1 {
        return Err(Error::Mismatch);
    }
    let unit = order.purchase_units.first().ok_or(Error::Mismatch)?;
    if unit.custom_id != operation {
        return Err(Error::Mismatch);
    }
    let captures = &unit.payments.as_ref().ok_or(Error::Mismatch)?.captures;
    if captures.len() != 1 {
        return Err(Error::Mismatch);
    }
    let capture = captures.first().ok_or(Error::Mismatch)?;
    if unit
        .amount
        .as_ref()
        .is_some_and(|amount| amount != &capture.amount)
    {
        return Err(Error::Mismatch);
    }
    match capture.status.as_str() {
        // A capture already refunded (in part or whole) was paid: the refunds are facts of their
        // own and settle against the credit this posts.
        "COMPLETED" | "PARTIALLY_REFUNDED" | "REFUNDED" => Ok(Some(capture)),
        "PENDING" => Ok(None),
        _ => Err(Error::Mismatch),
    }
}

async fn bind_event(
    transaction: &tokio_postgres::Transaction<'_>,
    event: &str,
    operation: CheckoutId,
    capture: &str,
    kind: &str,
) -> Result<(), Error> {
    let row = transaction
        .query_one(
            "INSERT INTO hosted.paypal_event(event_id,operation_id,capture_id,event_kind) \
             VALUES($1,$2,$3,$4) ON CONFLICT(event_id) DO UPDATE SET event_id=excluded.event_id \
             RETURNING operation_id,capture_id,event_kind",
            &[&event, &&operation.as_bytes()[..], &capture, &kind],
        )
        .await
        .map_err(Error::Database)?;
    if row.try_get::<_, Vec<u8>>(0).map_err(Error::Database)? != operation.as_bytes()
        || row.try_get::<_, String>(1).map_err(Error::Database)? != capture
        || row.try_get::<_, String>(2).map_err(Error::Database)? != kind
    {
        return Err(Error::Mismatch);
    }
    Ok(())
}
