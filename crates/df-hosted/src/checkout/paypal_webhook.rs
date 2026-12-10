//! PayPal verifies every notification remotely before a capture may reach FinanceService.

use std::{
    collections::{HashMap, VecDeque},
    net::{IpAddr, Ipv4Addr},
    sync::{Arc, Mutex},
};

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
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::{
    Checkout,
    paypal::{Completion, Fact, Paypal, order_refunds, verified_capture},
    paypal_provider::{Capture, Dispute, Refund, cents, validate_webhook_headers},
    provider::Error,
    settlement::{self, Recorded},
};
use crate::finance::DisputeStage;

const MAX_CONCURRENT_VERIFICATIONS: usize = 16;
const MAX_CONCURRENT_VERIFICATIONS_PER_IP: usize = 2;
const MAX_CONCURRENT_RETURNS: usize = 16;
const MAX_CONCURRENT_CANCELS: usize = 16;
const RATE_WINDOW_MS: u64 = 60_000;
const MAX_TRACKED_IPS: usize = 4_096;
const WEBHOOK_PER_IP_PER_MINUTE: usize = 30;
const WEBHOOK_VERIFIED_GLOBAL_PER_MINUTE: usize = 240;
const RETURN_PER_IP_PER_MINUTE: usize = 20;
const RETURN_GLOBAL_PER_MINUTE: usize = 120;
const CANCEL_PER_IP_PER_MINUTE: usize = 20;
const CANCEL_GLOBAL_PER_MINUTE: usize = 120;

#[derive(Default)]
struct WindowLimiter {
    global: VecDeque<u64>,
    per_ip: HashMap<IpAddr, VecDeque<u64>>,
}

impl WindowLimiter {
    fn admit_per_ip(&mut self, ip: Option<IpAddr>, now_ms: u64, per_ip_limit: usize) -> bool {
        let cutoff = now_ms.saturating_sub(RATE_WINDOW_MS);
        let key = ip.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        if self.per_ip.len() >= MAX_TRACKED_IPS && !self.per_ip.contains_key(&key) {
            self.per_ip.retain(|_, entries| {
                while entries.front().is_some_and(|&ts| ts <= cutoff) {
                    entries.pop_front();
                }
                !entries.is_empty()
            });
            if self.per_ip.len() >= MAX_TRACKED_IPS {
                return false;
            }
        }
        let bucket = self.per_ip.entry(key).or_default();
        while bucket.front().is_some_and(|&ts| ts <= cutoff) {
            bucket.pop_front();
        }
        if bucket.len() >= per_ip_limit {
            return false;
        }
        bucket.push_back(now_ms);
        true
    }

    fn admit_global(&mut self, now_ms: u64, global_limit: usize) -> bool {
        let cutoff = now_ms.saturating_sub(RATE_WINDOW_MS);
        while self.global.front().is_some_and(|&ts| ts <= cutoff) {
            self.global.pop_front();
        }
        if self.global.len() >= global_limit {
            return false;
        }
        self.global.push_back(now_ms);
        true
    }
}

struct VerifyPermit {
    _global: OwnedSemaphorePermit,
    in_flight: Arc<Mutex<HashMap<IpAddr, usize>>>,
    ip: IpAddr,
}

impl Drop for VerifyPermit {
    fn drop(&mut self) {
        if let Ok(mut in_flight) = self.in_flight.lock()
            && let Some(count) = in_flight.get_mut(&self.ip)
        {
            if *count <= 1 {
                in_flight.remove(&self.ip);
            } else {
                *count -= 1;
            }
        }
    }
}

struct PaypalRouteGuard {
    verify_slots: Arc<Semaphore>,
    verify_per_ip: Arc<Mutex<HashMap<IpAddr, usize>>>,
    return_slots: Arc<Semaphore>,
    cancel_slots: Arc<Semaphore>,
    webhook_limits: Mutex<WindowLimiter>,
    return_limits: Mutex<WindowLimiter>,
    cancel_limits: Mutex<WindowLimiter>,
}

impl PaypalRouteGuard {
    fn new() -> Self {
        Self {
            verify_slots: Arc::new(Semaphore::new(MAX_CONCURRENT_VERIFICATIONS)),
            verify_per_ip: Arc::new(Mutex::new(HashMap::new())),
            return_slots: Arc::new(Semaphore::new(MAX_CONCURRENT_RETURNS)),
            cancel_slots: Arc::new(Semaphore::new(MAX_CONCURRENT_CANCELS)),
            webhook_limits: Mutex::new(WindowLimiter::default()),
            return_limits: Mutex::new(WindowLimiter::default()),
            cancel_limits: Mutex::new(WindowLimiter::default()),
        }
    }

    /// Pre-authentication webhook rate limit: strictly per-IP only, never charging the shared
    /// global verified bucket so forged traffic from attacker IPs cannot starve legitimate PayPal
    /// webhook deliveries.
    fn admit_webhook_pre_auth(&self, ip: Option<IpAddr>, now_ms: u64) -> bool {
        self.webhook_limits
            .lock()
            .map(|mut limiter| limiter.admit_per_ip(ip, now_ms, WEBHOOK_PER_IP_PER_MINUTE))
            .unwrap_or(false)
    }

    /// Post-authentication global webhook budget, charged only after PayPal verifies the webhook
    /// signature.
    fn admit_webhook_verified(&self, now_ms: u64) -> bool {
        self.webhook_limits
            .lock()
            .map(|mut limiter| limiter.admit_global(now_ms, WEBHOOK_VERIFIED_GLOBAL_PER_MINUTE))
            .unwrap_or(false)
    }

    /// Acquires one concurrency slot for PayPal webhook verification, bounded both per-IP and
    /// globally so a handful of attacker IPs cannot exhaust all global verification slots.
    fn try_acquire_verify_permit(&self, ip: Option<IpAddr>) -> Option<VerifyPermit> {
        let key = ip.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        let mut in_flight = self.verify_per_ip.lock().ok()?;
        let active = in_flight.get(&key).copied().unwrap_or(0);
        if active >= MAX_CONCURRENT_VERIFICATIONS_PER_IP {
            return None;
        }
        if active == 0 && in_flight.len() >= MAX_TRACKED_IPS {
            return None;
        }
        let global = self.verify_slots.clone().try_acquire_owned().ok()?;
        in_flight.insert(key, active + 1);
        Some(VerifyPermit {
            _global: global,
            in_flight: Arc::clone(&self.verify_per_ip),
            ip: key,
        })
    }

    /// Pre-lookup `/return` rate limit: strictly per-IP only, never charging the shared global
    /// budget until the checkout `(operation_id, paypal_order_id)` is confirmed unsettled in the
    /// database.
    fn admit_return_pre_lookup(&self, ip: Option<IpAddr>, now_ms: u64) -> bool {
        self.return_limits
            .lock()
            .map(|mut limiter| limiter.admit_per_ip(ip, now_ms, RETURN_PER_IP_PER_MINUTE))
            .unwrap_or(false)
    }

    /// Global `/return` budget charged only for valid, unsettled checkouts before acquiring an
    /// outbound PayPal concurrency slot.
    fn admit_return_global(&self, now_ms: u64) -> bool {
        self.return_limits
            .lock()
            .map(|mut limiter| limiter.admit_global(now_ms, RETURN_GLOBAL_PER_MINUTE))
            .unwrap_or(false)
    }

    /// Pre-lookup `/cancel` rate limit: strictly per-IP only, never charging the shared global
    /// budget until the checkout `operation_id` is confirmed unsettled in the database.
    fn admit_cancel_pre_lookup(&self, ip: Option<IpAddr>, now_ms: u64) -> bool {
        self.cancel_limits
            .lock()
            .map(|mut limiter| limiter.admit_per_ip(ip, now_ms, CANCEL_PER_IP_PER_MINUTE))
            .unwrap_or(false)
    }

    /// Global `/cancel` budget charged only for valid, unsettled checkouts before acquiring an
    /// outbound PayPal concurrency slot.
    fn admit_cancel_global(&self, now_ms: u64) -> bool {
        self.cancel_limits
            .lock()
            .map(|mut limiter| limiter.admit_global(now_ms, CANCEL_GLOBAL_PER_MINUTE))
            .unwrap_or(false)
    }
}

#[derive(Clone)]
struct PaypalRouteState {
    checkout: Checkout,
    guard: Arc<PaypalRouteGuard>,
}

pub(super) fn router(checkout: Checkout) -> Router {
    let state = PaypalRouteState {
        checkout,
        guard: Arc::new(PaypalRouteGuard::new()),
    };
    Router::new()
        .route("/app/api/payments/paypal/webhook", post(receive))
        .route("/app/api/payments/paypal/return", get(return_page))
        .route("/app/api/payments/paypal/cancel", get(cancel_page))
        .layer(DefaultBodyLimit::max(262_144))
        .with_state(state)
}

fn query(uri: &Uri) -> Result<(df_types::CheckoutId, Option<String>), StatusCode> {
    let query = uri.query().ok_or(StatusCode::BAD_REQUEST)?;
    let mut operation = None;
    let mut order = None;
    for field in query.split('&') {
        if let Some(value) = field.strip_prefix("checkout=") {
            if operation.replace(value).is_some() {
                return Err(StatusCode::BAD_REQUEST);
            }
        } else if let Some(value) = field.strip_prefix("token=")
            && order.replace(value).is_some()
        {
            return Err(StatusCode::BAD_REQUEST);
        }
    }
    let operation = operation.ok_or(StatusCode::BAD_REQUEST)?;
    let operation =
        df_types::CheckoutId::from_hex(operation).map_err(|_| StatusCode::BAD_REQUEST)?;
    Ok((operation, order.map(str::to_owned)))
}

fn destination(operation: df_types::CheckoutId) -> Redirect {
    Redirect::to(&format!(
        "/app/credit/return?checkout={}",
        df_commerce::finance_ids::hex(operation.as_bytes())
    ))
}

/// The answer to a notification: 200 for terminal balance-cap collisions (already recorded and
/// flagged `on_hold` for operator remediation so PayPal stops infinite 503 retry storms), 400 for
/// what is wrong with the notification itself, and 503 for transient errors PayPal should retry.
fn refusal(error: &Error) -> StatusCode {
    error.audit_for("paypal");
    if matches!(error, Error::BalanceCapExceeded) {
        StatusCode::OK
    } else if matches!(error, Error::Mismatch | Error::Rejected) {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    }
}

/// Result of the lightweight pre-global-budget database check for `/return` and `/cancel`.
enum CheckoutLookup {
    /// No matching checkout (or terminal capture mismatch): refuse 400 without charging global
    /// outbound budgets.
    Mismatch,
    /// Already paid, closed, reversed, or capture-started: redirect to the status page without
    /// charging global outbound budgets or calling PayPal.
    Settled,
    /// Valid unsettled checkout that legitimately needs outbound PayPal completion/inspection.
    Unsettled,
}

async fn lookup_return_checkout(
    paypal: &Paypal,
    operation: df_types::CheckoutId,
    order_id: &str,
) -> Result<CheckoutLookup, Error> {
    let connection = paypal
        .connection
        .acquire()
        .await
        .map_err(|error| match error {
            crate::database::DatabaseError::Query(cause) => Error::Database(cause),
            crate::database::DatabaseError::Connect
            | crate::database::DatabaseError::Migration { .. } => Error::Unavailable,
        })?;
    let Some(row) = connection
        .client
        .query_opt(
            "SELECT paid, closed, capture_marker FROM hosted.paypal_checkout \
             WHERE operation_id=$1 AND paypal_order_id=$2 AND is_test_mode=$3",
            &[
                &&operation.as_bytes()[..],
                &order_id,
                &paypal.provider.is_test_mode(),
            ],
        )
        .await
        .map_err(Error::Database)?
    else {
        return Ok(CheckoutLookup::Mismatch);
    };
    let paid: bool = row.try_get(0).map_err(Error::Database)?;
    let closed: bool = row.try_get(1).map_err(Error::Database)?;
    let capture_marker: Option<String> = row.try_get(2).map_err(Error::Database)?;
    if paid || closed || capture_marker.as_deref() == Some("REVERSED") {
        Ok(CheckoutLookup::Settled)
    } else if capture_marker.is_some() {
        Ok(CheckoutLookup::Mismatch)
    } else {
        Ok(CheckoutLookup::Unsettled)
    }
}

async fn lookup_cancel_checkout(
    paypal: &Paypal,
    operation: df_types::CheckoutId,
) -> Result<CheckoutLookup, Error> {
    let connection = paypal
        .connection
        .acquire()
        .await
        .map_err(|error| match error {
            crate::database::DatabaseError::Query(cause) => Error::Database(cause),
            crate::database::DatabaseError::Connect
            | crate::database::DatabaseError::Migration { .. } => Error::Unavailable,
        })?;
    let Some(row) = connection
        .client
        .query_opt(
            "SELECT paypal_order_id, paid, closed, capture_started_at IS NOT NULL \
             FROM hosted.paypal_checkout WHERE operation_id=$1",
            &[&&operation.as_bytes()[..]],
        )
        .await
        .map_err(Error::Database)?
    else {
        return Ok(CheckoutLookup::Mismatch);
    };
    let order: Option<String> = row.try_get(0).map_err(Error::Database)?;
    let paid: bool = row.try_get(1).map_err(Error::Database)?;
    let closed: bool = row.try_get(2).map_err(Error::Database)?;
    let capture_started: bool = row.try_get(3).map_err(Error::Database)?;
    if order.is_none() || paid || closed || capture_started {
        Ok(CheckoutLookup::Settled)
    } else {
        Ok(CheckoutLookup::Unsettled)
    }
}

async fn return_page(
    State(state): State<PaypalRouteState>,
    df_portal::ClientInfo(client): df_portal::ClientInfo,
    uri: Uri,
) -> Result<Redirect, StatusCode> {
    let checkout = &state.checkout;
    let paypal = checkout
        .paypal
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let (operation, order) = query(&uri)?;
    let order = order.ok_or(StatusCode::BAD_REQUEST)?;
    let now_ms = df_customer::Clock::now_ms(&df_customer::SystemClock);
    if !state.guard.admit_return_pre_lookup(client.ip, now_ms) {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    match lookup_return_checkout(paypal, operation, &order).await {
        Ok(CheckoutLookup::Mismatch) => return Err(StatusCode::BAD_REQUEST),
        Ok(CheckoutLookup::Settled) => return Ok(destination(operation)),
        Err(error) => {
            error.audit_for("paypal");
            return Ok(destination(operation));
        }
        Ok(CheckoutLookup::Unsettled) => {}
    }
    if !state.guard.admit_return_global(now_ms) {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    let Ok(_permit) = state.guard.return_slots.clone().try_acquire_owned() else {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    };
    // A payment PayPal has not finished (pending capture, an unfinished approval) or an error that
    // may pass leaves the checkout pending: the sweep and the webhooks finish it, and the customer
    // is not shown a failure for a wait. Only a mismatch is refused.
    if let Err(error) = paypal
        .complete_from_return(operation, &order, &checkout.finance)
        .await
    {
        error.audit_for("paypal");
        if matches!(error, Error::Mismatch) {
            return Err(StatusCode::BAD_REQUEST);
        }
    }
    Ok(destination(operation))
}

async fn cancel_page(
    State(state): State<PaypalRouteState>,
    df_portal::ClientInfo(client): df_portal::ClientInfo,
    uri: Uri,
) -> Result<Redirect, StatusCode> {
    let paypal = state
        .checkout
        .paypal
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let (operation, _) = query(&uri)?;
    let now_ms = df_customer::Clock::now_ms(&df_customer::SystemClock);
    if !state.guard.admit_cancel_pre_lookup(client.ip, now_ms) {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    match lookup_cancel_checkout(paypal, operation).await {
        Ok(CheckoutLookup::Mismatch) => return Err(StatusCode::BAD_REQUEST),
        Ok(CheckoutLookup::Settled) => return Ok(destination(operation)),
        Err(error) => {
            error.audit_for("paypal");
            return Ok(destination(operation));
        }
        Ok(CheckoutLookup::Unsettled) => {}
    }
    if !state.guard.admit_cancel_global(now_ms) {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    let Ok(_permit) = state.guard.cancel_slots.clone().try_acquire_owned() else {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    };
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

async fn receive(
    State(state): State<PaypalRouteState>,
    df_portal::ClientInfo(client): df_portal::ClientInfo,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    let checkout = &state.checkout;
    let Some(paypal) = checkout.paypal.as_ref() else {
        return StatusCode::SERVICE_UNAVAILABLE;
    };
    // Parse and validate the event shape, PayPal certificate origin allowlist, and ±300s
    // transmission-time replay window BEFORE issuing any outbound PayPal verification call.
    let Ok(event) = serde_json::from_slice::<Event>(&body) else {
        return StatusCode::BAD_REQUEST;
    };
    if event.id.is_empty() || event.id.len() > 255 {
        return StatusCode::BAD_REQUEST;
    }
    let now_ms = df_customer::Clock::now_ms(&df_customer::SystemClock);
    let now_s = now_ms / 1000;
    if validate_webhook_headers(&headers, paypal.provider.is_test_mode(), now_s).is_err() {
        df_observe::record_audit_line(
            "hosted.paypal_signature_refused",
            "SPEND paypal_refused error=header_validation".to_owned(),
        );
        return StatusCode::BAD_REQUEST;
    }
    if !state.guard.admit_webhook_pre_auth(client.ip, now_ms) {
        return StatusCode::TOO_MANY_REQUESTS;
    }
    let Some(permit) = state.guard.try_acquire_verify_permit(client.ip) else {
        return StatusCode::TOO_MANY_REQUESTS;
    };
    let verified = paypal.provider.verify(&headers, &body).await;
    drop(permit);
    if let Err(error) = verified {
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
    if !state.guard.admit_webhook_verified(now_ms) {
        return StatusCode::TOO_MANY_REQUESTS;
    }
    match settle(paypal, checkout, event).await {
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
        "CHECKOUT.ORDER.APPROVED" => approved(paypal, &event.id, &event.resource, finance).await,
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
    event_id: &str,
    resource: &Value,
    finance: &crate::finance::Finance,
) -> Result<(), Error> {
    let order = resource
        .get("id")
        .and_then(Value::as_str)
        .ok_or(Error::Mismatch)?;
    let Some(operation) = paypal.operation_for_order(order).await? else {
        return Ok(());
    };
    if !paypal
        .claim_approved_event(event_id, operation, order)
        .await?
    {
        return Ok(());
    }
    match paypal.complete(operation, order, finance).await {
        Ok(completion) => {
            finished(completion)?;
            paypal.mark_event_credited(event_id).await
        }
        Err(Error::BalanceCapExceeded) => {
            // Terminal balance-cap hold already committed; mark event handled so signed replays
            // within the replay window deduplicate without redundant outbound PayPal API calls.
            paypal.mark_event_credited(event_id).await?;
            Err(Error::BalanceCapExceeded)
        }
        Err(error) => Err(error),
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
    if let Some(operation) = paypal.operation_for_order(order_id).await?
        && !paypal
            .check_completed_event(event, operation, &capture.id)
            .await?
    {
        return Ok(());
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkout::paypal_provider::{
        build_verify_payload, parse_rfc3339_utc_seconds, validate_cert_url,
        validate_transmission_time,
    };

    #[test]
    fn cert_url_enforces_exact_paypal_https_origin_and_blocks_traversal() {
        assert!(
            validate_cert_url(
                "https://api.sandbox.paypal.com/v1/notifications/certs/CERT",
                true
            )
            .is_ok()
        );
        assert!(
            validate_cert_url("https://api.paypal.com/v1/notifications/certs/CERT", false).is_ok()
        );

        for (bad, is_test) in [
            ("https://api.paypal.com/v1/notifications/certs/CERT", true),
            (
                "https://api.sandbox.paypal.com/v1/notifications/certs/CERT",
                false,
            ),
            ("http://api.paypal.com/v1/notifications/certs/CERT", false),
            ("https://evil.example/v1/notifications/certs/CERT", false),
            ("https://api.paypal.com.evil.example/cert", false),
            ("https://user@api.paypal.com/cert", false),
            ("https://api.paypal.com:8443/cert", false),
            ("https://api.paypal.com/cert?x=1", false),
            ("https://api.paypal.com/cert#frag", false),
            ("https://api.paypal.com/../secret", false),
            ("https://api.paypal.com/%2e%2e/secret", false),
            ("https://api.paypal.com/", false),
        ] {
            assert!(
                validate_cert_url(bad, is_test).is_err(),
                "expected cert_url refusal for {bad} (test={is_test})"
            );
        }
    }

    #[test]
    fn transmission_time_enforces_rfc3339_and_300s_replay_window() {
        assert_eq!(parse_rfc3339_utc_seconds("1970-01-01T00:00:00Z"), Some(0));
        let base = parse_rfc3339_utc_seconds("2026-10-25T12:00:00Z").unwrap();
        assert_eq!(
            parse_rfc3339_utc_seconds("2026-10-25T12:00:00.123Z"),
            Some(base)
        );
        assert_eq!(
            parse_rfc3339_utc_seconds("2026-10-25T14:00:00+02:00"),
            Some(base)
        );
        assert!(validate_transmission_time("2026-10-25T12:00:00Z", base).is_ok());
        assert!(validate_transmission_time("2026-10-25T12:00:00Z", base + 300).is_ok());
        assert!(validate_transmission_time("2026-10-25T12:00:00Z", base - 300).is_ok());
        // Stale (> 300s old) or too far in the future (> 300s ahead) must be refused.
        assert!(validate_transmission_time("2026-10-25T12:00:00Z", base + 301).is_err());
        assert!(validate_transmission_time("2026-10-25T12:00:00Z", base - 301).is_err());
        assert!(validate_transmission_time("not-a-timestamp", base).is_err());
        assert!(validate_transmission_time("2026-02-29T00:00:00Z", base).is_err());
    }

    #[test]
    fn verify_payload_preserves_exact_raw_json_body_bytes() {
        let now_s = parse_rfc3339_utc_seconds("2026-10-25T12:00:00Z").unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("paypal-auth-algo", "SHA256withRSA".parse().unwrap());
        headers.insert(
            "paypal-cert-url",
            "https://api.sandbox.paypal.com/cert/1".parse().unwrap(),
        );
        headers.insert("paypal-transmission-id", "tx-1".parse().unwrap());
        headers.insert("paypal-transmission-sig", "sig-1".parse().unwrap());
        headers.insert(
            "paypal-transmission-time",
            "2026-10-25T12:00:00Z".parse().unwrap(),
        );
        let validated = validate_webhook_headers(&headers, true, now_s).unwrap();
        // Non-alphabetical key order and 1.00 float formatting that Value would alter.
        let raw = br#"{"z_field": 1.00, "id": "WH-1", "a_field": true}"#;
        let payload = build_verify_payload(&validated, "WHID-1", raw).unwrap();
        let expected_fragment =
            r#""webhook_event":{"z_field": 1.00, "id": "WH-1", "a_field": true}"#;
        assert!(payload.contains(expected_fragment), "payload={payload}");
        let parsed: Value = serde_json::from_str(&payload).expect("valid JSON envelope");
        assert_eq!(parsed["webhook_id"], "WHID-1");
        assert_eq!(parsed["webhook_event"]["id"], "WH-1");
    }

    #[test]
    fn route_guard_rate_limits_webhook_return_and_cancel_routes() {
        let guard = PaypalRouteGuard::new();
        let ip = Some(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 7)));
        for _ in 0..CANCEL_PER_IP_PER_MINUTE {
            assert!(guard.admit_cancel_pre_lookup(ip, 10_000));
        }
        assert!(!guard.admit_cancel_pre_lookup(ip, 10_000));
        // Recovers once the 60s window passes.
        assert!(guard.admit_cancel_pre_lookup(ip, 70_001));

        for _ in 0..RETURN_PER_IP_PER_MINUTE {
            assert!(guard.admit_return_pre_lookup(ip, 10_000));
        }
        assert!(!guard.admit_return_pre_lookup(ip, 10_000));
        assert!(guard.admit_return_pre_lookup(ip, 70_001));

        for _ in 0..WEBHOOK_PER_IP_PER_MINUTE {
            assert!(guard.admit_webhook_pre_auth(ip, 10_000));
        }
        assert!(!guard.admit_webhook_pre_auth(ip, 10_000));
        assert!(guard.admit_webhook_pre_auth(ip, 70_001));
    }

    #[test]
    fn invalid_return_and_cancel_flood_from_multiple_ips_cannot_exhaust_global_budget() {
        let guard = PaypalRouteGuard::new();
        let now_ms = 30_000;
        let legit_ip = Some(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 99)));

        // Ten distinct attacker IPs flood random invalid checkout IDs up to their per-IP caps
        // (200 total requests each, exceeding both RETURN_GLOBAL_PER_MINUTE = 120 and
        // CANCEL_GLOBAL_PER_MINUTE = 120). Because invalid checkouts fail pre-lookup before
        // charging global limits, the shared global budgets remain untouched.
        for octet in 1..=10_u8 {
            let attacker = Some(IpAddr::V4(Ipv4Addr::new(203, 0, 113, octet)));
            for _ in 0..RETURN_PER_IP_PER_MINUTE {
                assert!(guard.admit_return_pre_lookup(attacker, now_ms));
            }
            assert!(!guard.admit_return_pre_lookup(attacker, now_ms));
            for _ in 0..CANCEL_PER_IP_PER_MINUTE {
                assert!(guard.admit_cancel_pre_lookup(attacker, now_ms));
            }
            assert!(!guard.admit_cancel_pre_lookup(attacker, now_ms));
        }

        // Legitimate customer returning/cancelling an unsettled checkout still passes per-IP and
        // global admission and acquires concurrency permits without starvation.
        assert!(guard.admit_return_pre_lookup(legit_ip, now_ms));
        assert!(guard.admit_return_global(now_ms));
        assert!(guard.return_slots.clone().try_acquire_owned().is_ok());

        assert!(guard.admit_cancel_pre_lookup(legit_ip, now_ms));
        assert!(guard.admit_cancel_global(now_ms));
        assert!(guard.cancel_slots.clone().try_acquire_owned().is_ok());
    }

    #[test]
    fn forged_webhooks_from_multiple_attacker_ips_cannot_starve_legitimate_paypal_ip() {
        let guard = PaypalRouteGuard::new();
        let now_ms = 20_000;
        let legit_ip = Some(IpAddr::V4(Ipv4Addr::new(173, 0, 81, 1)));

        // Ten distinct attacker IPs exhaust their per-IP pre-auth budgets (300 total forged
        // attempts, exceeding WEBHOOK_VERIFIED_GLOBAL_PER_MINUTE = 240) and four attacker IPs
        // simultaneously saturate their per-IP verification concurrency permits.
        let mut held_attacker_permits = Vec::new();
        for octet in 1..=10_u8 {
            let attacker = Some(IpAddr::V4(Ipv4Addr::new(203, 0, 113, octet)));
            for _ in 0..WEBHOOK_PER_IP_PER_MINUTE {
                assert!(guard.admit_webhook_pre_auth(attacker, now_ms));
            }
            assert!(!guard.admit_webhook_pre_auth(attacker, now_ms));
            if octet <= 4 {
                for _ in 0..MAX_CONCURRENT_VERIFICATIONS_PER_IP {
                    held_attacker_permits.push(
                        guard
                            .try_acquire_verify_permit(attacker)
                            .expect("attacker within per-IP concurrency limit"),
                    );
                }
                assert!(
                    guard.try_acquire_verify_permit(attacker).is_none(),
                    "attacker IP must be capped at MAX_CONCURRENT_VERIFICATIONS_PER_IP"
                );
            }
        }

        // Legitimate PayPal IP still passes pre-auth rate limit, acquires a verify permit, and
        // is admitted to the post-auth global verified quota (never starved by forged traffic).
        assert!(guard.admit_webhook_pre_auth(legit_ip, now_ms));
        let legit_permit = guard
            .try_acquire_verify_permit(legit_ip)
            .expect("legitimate PayPal IP must still acquire verify slot");
        assert!(guard.admit_webhook_verified(now_ms));

        drop(legit_permit);
        drop(held_attacker_permits);
        // Dropping permits releases per-IP tracking cleanly.
        let attacker_one = Some(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 1)));
        assert!(guard.try_acquire_verify_permit(attacker_one).is_some());
    }

    #[test]
    fn refusal_maps_balance_cap_exceeded_to_terminal_200_ok() {
        assert_eq!(refusal(&Error::BalanceCapExceeded), StatusCode::OK);
        assert_eq!(refusal(&Error::Mismatch), StatusCode::BAD_REQUEST);
        assert_eq!(
            refusal(&Error::Unavailable),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
}
