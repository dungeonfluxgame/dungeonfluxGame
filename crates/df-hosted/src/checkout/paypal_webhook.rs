//! PayPal verifies every notification remotely before a capture may reach FinanceService.

use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, Uri},
    response::Redirect,
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::Value;

use super::{
    Checkout,
    paypal::{Completion, Fact, Paypal, order_refunds, verified_capture},
    paypal_provider::{Capture, Dispute, Refund, cents},
    provider::Error,
    settlement::{self, Recorded},
};
use crate::finance::DisputeStage;

pub(super) fn router(checkout: Checkout) -> Router {
    Router::new()
        .route("/app/api/payments/paypal/webhook", post(receive))
        .route("/app/api/payments/paypal/return", get(return_page))
        .route("/app/api/payments/paypal/cancel", get(cancel_page))
        .layer(DefaultBodyLimit::max(262_144))
        .with_state(checkout)
}

fn query(uri: &Uri) -> Result<(df_types::CheckoutId, Option<String>), StatusCode> {
    let fields: Vec<_> = uri
        .query()
        .ok_or(StatusCode::BAD_REQUEST)?
        .split('&')
        .collect();
    let mut operations = fields
        .iter()
        .filter_map(|field| field.strip_prefix("checkout="));
    let operation = operations.next().ok_or(StatusCode::BAD_REQUEST)?;
    if operations.next().is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let operation =
        df_types::CheckoutId::from_hex(operation).map_err(|_| StatusCode::BAD_REQUEST)?;
    let mut tokens = fields
        .iter()
        .filter_map(|field| field.strip_prefix("token="));
    let order = tokens.next().map(str::to_owned);
    if tokens.next().is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok((operation, order))
}

fn destination(operation: df_types::CheckoutId) -> Redirect {
    Redirect::to(&format!(
        "/app/credit/return?checkout={}",
        df_commerce::finance_ids::hex(operation.as_bytes())
    ))
}

/// The answer to a notification: 503 for what may pass (PayPal retries every non-2xx answer, up
/// to its own limit) and 400 for what is wrong with the notification itself, from the error's type.
fn refusal(error: &Error) -> StatusCode {
    error.audit_for("paypal");
    if matches!(error, Error::Mismatch | Error::Rejected) {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    }
}

async fn return_page(State(checkout): State<Checkout>, uri: Uri) -> Result<Redirect, StatusCode> {
    let paypal = checkout
        .paypal
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let (operation, order) = query(&uri)?;
    let order = order.ok_or(StatusCode::BAD_REQUEST)?;
    // A payment PayPal has not finished (pending capture, an unfinished approval) or an error that
    // may pass leaves the checkout pending: the sweep and the webhooks finish it, and the customer
    // is not shown a failure for a wait. Only a mismatch is refused.
    if let Err(error) = paypal.complete(operation, &order, &checkout.finance).await {
        error.audit_for("paypal");
        if matches!(error, Error::Mismatch) {
            return Err(StatusCode::BAD_REQUEST);
        }
    }
    Ok(destination(operation))
}

async fn cancel_page(State(checkout): State<Checkout>, uri: Uri) -> Result<Redirect, StatusCode> {
    let paypal = checkout
        .paypal
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let (operation, _) = query(&uri)?;
    // PayPal's reading of the order decides whether this is a cancellation; if it cannot be read
    // the checkout stays pending and the customer still returns to it.
    if let Err(error) = paypal.cancel(operation).await {
        error.audit_for("paypal");
        if matches!(error, Error::Mismatch) {
            return Err(StatusCode::BAD_REQUEST);
        }
    }
    Ok(destination(operation))
}

#[derive(Deserialize)]
struct Event {
    id: String,
    event_type: String,
    resource: Value,
}

async fn receive(State(checkout): State<Checkout>, headers: HeaderMap, body: Bytes) -> StatusCode {
    let Some(paypal) = checkout.paypal.as_ref() else {
        return StatusCode::SERVICE_UNAVAILABLE;
    };
    let Ok(value) = serde_json::from_slice::<Value>(&body) else {
        return StatusCode::BAD_REQUEST;
    };
    if let Err(error) = paypal.provider.verify(&headers, &value).await {
        // Only PayPal's own verdict that the signature does not match refuses the notification.
        // Anything else (the verifier unreachable, our credentials refused, an unreadable reply)
        // is ours to fix: PayPal must retry, not drop the event.
        if matches!(error, Error::Mismatch) {
            df_observe::record_audit_line(
                "hosted.paypal_signature_refused",
                "SPEND paypal_refused error=signature".to_owned(),
            );
            return StatusCode::BAD_REQUEST;
        }
        error.audit_for("paypal");
        return StatusCode::SERVICE_UNAVAILABLE;
    }
    let Ok(event) = serde_json::from_value::<Event>(value) else {
        return StatusCode::BAD_REQUEST;
    };
    if event.id.is_empty() || event.id.len() > 255 {
        return StatusCode::BAD_REQUEST;
    }
    match settle(paypal, &checkout, event).await {
        Ok(()) => StatusCode::OK,
        Err(error) => refusal(&error),
    }
}

/// Applies one verified notification. `Err` is what PayPal must retry or stop resending.
async fn settle(paypal: &Paypal, checkout: &Checkout, event: Event) -> Result<(), Error> {
    let finance = &checkout.finance;
    match event.event_type.as_str() {
        // The customer approved but may never have returned (closed the tab, or the return's
        // capture failed): capture now, idempotently, from the durable receipt.
        "CHECKOUT.ORDER.APPROVED" => approved(paypal, &event.resource, finance).await,
        "PAYMENT.CAPTURE.COMPLETED" => {
            let capture: Capture = decode(event.resource)?;
            completed(paypal, &event.id, capture, finance).await
        }
        "PAYMENT.CAPTURE.DENIED" | "PAYMENT.CAPTURE.DECLINED" => {
            let capture: Capture = decode(event.resource)?;
            let order = order_of(&capture);
            paypal
                .settle_fact(finance, &event.id, &capture.id, order, Fact::Denied)
                .await
        }
        "PAYMENT.CAPTURE.REVERSED" => {
            let capture: Capture = decode(event.resource)?;
            let order = order_of(&capture);
            // A reversal whose amount cannot be read is refused, never read as the whole purchase.
            let fact = Fact::Dispute {
                dispute: format!("reversal-{}", capture.id),
                cents: Some(cents(&capture.amount).ok_or(Error::Mismatch)?),
                stage: Recorded::Stage(DisputeStage::Lost),
                timing: settlement::Timing::default(),
            };
            paypal
                .settle_fact(finance, &event.id, &capture.id, order, fact)
                .await
        }
        "PAYMENT.CAPTURE.REFUNDED" => {
            let refund: Refund = decode(event.resource)?;
            // A refund that is not complete has returned no money yet.
            if refund.status != "COMPLETED" {
                return Ok(());
            }
            let capture = refund.capture_id().ok_or(Error::Mismatch)?.to_owned();
            let fact = Fact::Refunded {
                cents: cents(&refund.amount).ok_or(Error::Mismatch)?,
                time: refund.create_time.clone(),
                refund: refund.id,
            };
            paypal
                .settle_fact(finance, &event.id, &capture, None, fact)
                .await
        }
        // The customer's approval was withdrawn before a capture: nothing was taken, and the order
        // is asked about again by the sweep, so there is nothing to apply here. It is acknowledged
        // on purpose, not ignored by omission.
        "CHECKOUT.PAYMENT-APPROVAL.REVERSED" => Ok(()),
        "CUSTOMER.DISPUTE.CREATED" | "CUSTOMER.DISPUTE.UPDATED" | "CUSTOMER.DISPUTE.RESOLVED" => {
            let dispute: Dispute = decode(event.resource)?;
            if dispute.disputed_transactions.is_empty() {
                return Err(Error::Mismatch);
            }
            // An amount that is present but unreadable (another currency, a bad shape) is refused,
            // never replaced by the whole purchase. A missing one is the whole purchase.
            let disputed = dispute
                .dispute_amount
                .as_ref()
                .map(|amount| cents(amount).ok_or(Error::Mismatch))
                .transpose()?;
            // One dispute can name several transactions; each one that is ours is settled, the
            // rest are another business's and are acknowledged.
            let mut remaining = disputed.unwrap_or(0);
            for transaction in &dispute.disputed_transactions {
                let capture = &transaction.seller_transaction_id;
                // A dispute is open until its resolution; an update that carries an outcome is the
                // resolution (PayPal sends outcomes with `RESOLVED`, and amended ones on updates).
                let (stage, paid) = if event.event_type == "CUSTOMER.DISPUTE.CREATED"
                    || (event.event_type == "CUSTOMER.DISPUTE.UPDATED"
                        && dispute.dispute_outcome.is_none())
                {
                    (Recorded::Stage(DisputeStage::Open), None)
                } else {
                    resolved_stage(
                        paypal,
                        &dispute,
                        capture,
                        dispute.disputed_transactions.len(),
                    )
                    .await?
                };
                let gross = transaction
                    .gross_amount
                    .as_ref()
                    .map(|amount| cents(amount).ok_or(Error::Mismatch))
                    .transpose()?;
                // Each transaction has its own receipt, so a dispute over several is several facts.
                let id = if dispute.disputed_transactions.len() == 1 {
                    dispute.dispute_id.clone()
                } else {
                    format!("{}:{capture}", dispute.dispute_id)
                };
                // The principal is what is disputed, never the transaction's gross when a dispute
                // amount exists; a transaction smaller than the dispute caps it. A payout PayPal
                // names for the dispute is the amount.
                // One dispute amount over several transactions is allocated once, in order, so
                // no principal is debited twice.
                let principal = match (disputed, gross) {
                    (Some(_), gross) => {
                        let share = remaining.min(gross.unwrap_or(u64::MAX));
                        remaining -= share;
                        Some(share)
                    }
                    (None, gross) => gross,
                };
                let fact = Fact::Dispute {
                    cents: paid.or(principal),
                    dispute: id,
                    stage,
                    timing: settlement::Timing {
                        changed: dispute
                            .update_time
                            .clone()
                            .or_else(|| dispute.create_time.clone()),
                        opened: dispute.create_time.clone(),
                    },
                };
                paypal
                    .settle_fact(
                        finance,
                        &format!("{}:{capture}", event.id),
                        capture,
                        None,
                        fact,
                    )
                    .await?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn decode<T: serde::de::DeserializeOwned>(resource: Value) -> Result<T, Error> {
    serde_json::from_value(resource).map_err(|_| Error::Mismatch)
}

fn order_of(capture: &Capture) -> Option<&str> {
    capture
        .supplementary_data
        .as_ref()
        .map(|data| data.related_ids.order_id.as_str())
}

/// How a resolved dispute ended and what the seller lost, from PayPal's outcome code. An outcome
/// that does not say who keeps the money leaves the hold in place and is refused, so it is seen
/// and not guessed.
/// - `RESOLVED_BUYER_FAVOUR` and `ACCEPTED`: the seller loses the disputed amount.
/// - `RESOLVED_SELLER_FAVOUR`, `CANCELED_BY_BUYER` and `DENIED`: the seller keeps it. `NONE` closes
///   the case without a decision because a replacement case exists: it is `Replaced`, held until
///   the replacement (a case opened after it) is recorded and carries the hold instead.
/// - `RESOLVED_WITH_PAYOUT`: PayPal paid the buyer. Who funded it decides: a capture under
///   `ELIGIBLE` seller protection was funded by PayPal and the seller loses nothing; one that is
///   not eligible was funded by the seller, who loses the amount PayPal names (else the dispute's);
///   a partly eligible one is refused, because the split is not stated.
async fn resolved_stage(
    paypal: &Paypal,
    dispute: &Dispute,
    capture: &str,
    transactions: usize,
) -> Result<(Recorded, Option<u64>), Error> {
    let outcome = dispute.dispute_outcome.as_ref();
    match outcome.map(|outcome| outcome.outcome_code.as_str()) {
        Some("RESOLVED_BUYER_FAVOUR" | "ACCEPTED") => {
            Ok((Recorded::Stage(DisputeStage::Lost), None))
        }
        Some("RESOLVED_SELLER_FAVOUR" | "CANCELED_BY_BUYER" | "DENIED") => {
            Ok((Recorded::Stage(DisputeStage::Released), None))
        }
        // Closed without a decision because a replacement case exists: the money is still in
        // dispute, so the hold stays until the replacement is recorded, which then holds and
        // decides in its place.
        Some("NONE") => Ok((Recorded::Replaced, None)),
        Some("RESOLVED_WITH_PAYOUT") => {
            // Seller protection says whether PayPal funded the payout. Eligibility is stated per
            // capture and the payout amount per dispute, so only a single-transaction dispute can
            // be read, and a capture whose protection is not stated is refused, never taken as
            // funded by the seller.
            if transactions != 1 {
                return Err(Error::Mismatch);
            }
            let protection = paypal
                .provider
                .lookup_capture(capture)
                .await?
                .seller_protection;
            match protection
                .as_ref()
                .map(|protection| protection.status.as_str())
            {
                Some("ELIGIBLE") => Ok((Recorded::Stage(DisputeStage::Released), None)),
                Some("NOT_ELIGIBLE") => {
                    let paid = outcome
                        .and_then(|outcome| outcome.amount_refunded.as_ref())
                        .map(|amount| cents(amount).ok_or(Error::Mismatch))
                        .transpose()?;
                    Ok((Recorded::Stage(DisputeStage::Lost), paid))
                }
                _ => Err(Error::Mismatch),
            }
        }
        _ => Err(Error::Mismatch),
    }
}

async fn approved(
    paypal: &Paypal,
    resource: &Value,
    finance: &crate::finance::Finance,
) -> Result<(), Error> {
    let order = resource
        .get("id")
        .and_then(Value::as_str)
        .ok_or(Error::Mismatch)?;
    match paypal.operation_for_order(order).await? {
        Some(operation) => finished(paypal.complete(operation, order, finance).await?),
        None => Ok(()),
    }
}

/// A payment PayPal has not finished is retried by PayPal; a settled or closed one is done.
fn finished(completion: Completion) -> Result<(), Error> {
    match completion {
        Completion::Credited | Completion::Void => Ok(()),
        Completion::Pending => Err(Error::NotReady),
    }
}

async fn completed(
    paypal: &Paypal,
    event: &str,
    capture: Capture,
    finance: &crate::finance::Finance,
) -> Result<(), Error> {
    let order_id = &capture
        .supplementary_data
        .as_ref()
        .ok_or(Error::Mismatch)?
        .related_ids
        .order_id;
    // Real capture notifications may omit custom_id. Always inspect the authenticated order,
    // binding the notification's capture to its canonical server-created purchase unit.
    let order = paypal.provider.inspect(order_id).await?;
    let unit = order.purchase_units.first().ok_or(Error::Mismatch)?;
    let operation = df_types::CheckoutId::from_hex(&unit.custom_id).map_err(|_| Error::Mismatch)?;
    let Some(canonical) = verified_capture(&order, order_id, &unit.custom_id)? else {
        return Err(Error::NotReady);
    };
    if canonical.id != capture.id
        || canonical.amount != capture.amount
        || capture.status != "COMPLETED"
        || capture
            .custom_id
            .as_ref()
            .is_some_and(|id| id != &unit.custom_id)
    {
        return Err(Error::Mismatch);
    }
    paypal
        .credit(
            operation,
            order_id,
            canonical,
            &order_refunds(&order)?,
            Some(event),
            finance,
        )
        .await
}
