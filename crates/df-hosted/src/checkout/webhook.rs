//! Stripe signatures cover the raw bytes; only verified paid sessions can reach finance.

use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, Uri},
    response::Redirect,
    routing::{get, post},
};
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use sha2::Sha256;

use super::Checkout;
use super::provider::Error;

pub(crate) fn router(checkout: Checkout) -> Router {
    Router::new()
        .route("/app/api/payments/stripe/webhook", post(receive))
        .route("/app/funds", get(return_page))
        .layer(DefaultBodyLimit::max(262_144))
        .with_state(checkout)
}

async fn return_page(uri: Uri) -> Result<Redirect, StatusCode> {
    let operation = uri
        .query()
        .and_then(|query| {
            query
                .split('&')
                .find_map(|field| field.strip_prefix("checkout="))
        })
        .ok_or(StatusCode::BAD_REQUEST)?;
    let operation =
        df_types::CheckoutId::from_hex(operation).map_err(|_| StatusCode::BAD_REQUEST)?;
    Ok(Redirect::to(&format!(
        "/app/credit/return?checkout={}",
        df_commerce::finance_ids::hex(operation.as_bytes())
    )))
}

#[derive(Deserialize)]
struct Event {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    data: serde_json::Value,
}

#[derive(Deserialize)]
pub(super) struct PaidSession {
    pub(super) id: String,
    pub(super) amount_total: i64,
    pub(super) currency: String,
    pub(super) livemode: bool,
    pub(super) mode: String,
    pub(super) metadata: Metadata,
    /// The payment intent, kept so a later refund or dispute event finds this receipt.
    #[serde(default)]
    pub(super) payment_intent: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Metadata {
    pub(super) operation_id: String,
}

async fn receive(State(checkout): State<Checkout>, headers: HeaderMap, body: Bytes) -> StatusCode {
    let Some(stripe) = &checkout.stripe else {
        return StatusCode::SERVICE_UNAVAILABLE;
    };
    let now_s = df_customer::Clock::now_ms(&df_customer::SystemClock) / 1000;
    let signature = headers
        .get("stripe-signature")
        .and_then(|value| value.to_str().ok());
    if !signature.is_some_and(|signature| stripe.gateway.verifies(signature, &body, now_s)) {
        df_observe::record_audit_line(
            "hosted.stripe_signature_refused",
            "SPEND stripe_refused error=signature".to_owned(),
        );
        return StatusCode::BAD_REQUEST;
    }
    let Ok(mut event) = serde_json::from_slice::<Event>(&body) else {
        return StatusCode::BAD_REQUEST;
    };
    // A well-signed event this handler does not act on is acknowledged so the processor stops
    // retrying it; only the events it acts on must carry an object.
    // A refund that failed or was canceled lowers what was taken back: the payment is read again.
    if matches!(
        event.kind.as_str(),
        "charge.refund.updated" | "refund.updated" | "refund.failed"
    ) {
        let Some(object) = event.data.get("object") else {
            return StatusCode::BAD_REQUEST;
        };
        return reversal_status(stripe.refresh_from_refund(&checkout.finance, object).await);
    }
    if !matches!(
        event.kind.as_str(),
        "checkout.session.completed"
            | "checkout.session.expired"
            | "charge.refunded"
            | "charge.dispute.created"
            | "charge.dispute.closed"
    ) {
        return StatusCode::OK;
    }
    let Some(object) = event.data.get("object") else {
        return StatusCode::BAD_REQUEST;
    };
    if matches!(
        event.kind.as_str(),
        "charge.refunded" | "charge.dispute.created" | "charge.dispute.closed"
    ) {
        return take_back(stripe, &checkout.finance, &event.kind, object).await;
    }
    if event.kind == "checkout.session.expired" {
        let Some(operation) = object
            .get("metadata")
            .and_then(|metadata| metadata.get("operation_id"))
            .and_then(serde_json::Value::as_str)
            .and_then(|operation| df_types::CheckoutId::from_hex(operation).ok())
        else {
            return StatusCode::OK;
        };
        return match stripe.expire(operation).await {
            Ok(()) => StatusCode::OK,
            Err(error) => {
                error.audit();
                StatusCode::SERVICE_UNAVAILABLE
            }
        };
    }
    if event.kind != "checkout.session.completed" {
        return StatusCode::OK;
    }
    if object
        .get("payment_status")
        .and_then(serde_json::Value::as_str)
        != Some("paid")
    {
        return StatusCode::OK;
    }
    if event.id.is_empty() || event.id.len() > 255 {
        return StatusCode::BAD_REQUEST;
    }
    let Some(object) = event
        .data
        .as_object_mut()
        .and_then(|data| data.remove("object"))
    else {
        return StatusCode::BAD_REQUEST;
    };
    let Ok(session) = serde_json::from_value::<PaidSession>(object) else {
        return StatusCode::BAD_REQUEST;
    };
    match stripe.credit(&event.id, session, &checkout.finance).await {
        Ok(()) => StatusCode::OK,
        Err(Error::BalanceCapExceeded) => {
            // Terminal balance-cap refusal already committed the webhook event and flagged the
            // receipt on_hold for operator remediation; acknowledge so Stripe stops retrying.
            StatusCode::OK
        }
        Err(error) => {
            error.audit();
            match error {
                Error::Mismatch => StatusCode::BAD_REQUEST,
                _ => StatusCode::SERVICE_UNAVAILABLE,
            }
        }
    }
}

/// A refund, a dispute opening or a dispute closing reaches `Stripe::take_back`, which records it
/// as a fact of the receipt and reconciles the ledger to the receipt's facts in one step, the same
/// settlement a PayPal refund or dispute uses.
async fn take_back(
    stripe: &super::stripe::Stripe,
    finance: &crate::finance::Finance,
    kind: &str,
    object: &serde_json::Value,
) -> StatusCode {
    let kind = match kind {
        "charge.refunded" => "refunded",
        "charge.dispute.created" => "dispute_created",
        _ => "dispute_closed",
    };
    reversal_status(stripe.take_back(finance, kind, object).await)
}

/// Maps a refund or dispute webhook settlement result to an HTTP status: terminal
/// `BalanceCapExceeded` collisions are audited and acknowledged `200 OK` (already flagged
/// `on_hold` for operator remediation so Stripe stops infinite 503 retry storms).
fn reversal_status(result: Result<(), Error>) -> StatusCode {
    match result {
        Ok(()) => StatusCode::OK,
        Err(Error::BalanceCapExceeded) => {
            Error::BalanceCapExceeded.audit();
            StatusCode::OK
        }
        Err(error) => {
            error.audit();
            match error {
                Error::Mismatch => StatusCode::BAD_REQUEST,
                _ => StatusCode::SERVICE_UNAVAILABLE,
            }
        }
    }
}

pub(super) fn verify(secret: &str, header: &str, body: &[u8], now_s: u64) -> bool {
    let mut timestamp = None;
    for field in header.split(',') {
        if let Some(value) = field.strip_prefix("t=") {
            if timestamp.is_some() {
                return false;
            }
            timestamp = Some(value);
        }
    }
    let Some(timestamp) = timestamp else {
        return false;
    };
    let Ok(timestamp_s) = timestamp.parse::<u64>() else {
        return false;
    };
    if now_s.abs_diff(timestamp_s) > 300 {
        return false;
    }
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(timestamp.as_bytes());
    mac.update(b".");
    mac.update(body);
    header
        .split(',')
        .filter_map(|field| field.strip_prefix("v1="))
        .any(|signature| {
            let Some(signature) = df_commerce::finance_ids::unhex(signature) else {
                return false;
            };
            mac.clone().verify_slice(&signature).is_ok()
        })
}

#[cfg(test)]
pub(super) fn signature(secret: &str, body: &[u8], timestamp: u64) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    format!(
        "t={timestamp},v1={}",
        df_commerce::finance_ids::hex(&mac.finalize().into_bytes())
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_cover_raw_bytes_accept_rotation_and_reject_stale_or_future_deliveries() {
        let body = br#"{ "fixture": true }"#;
        let signed = signature("whsec_fixture", body, 1_000);
        assert!(verify("whsec_fixture", &signed, body, 1_300));
        assert!(verify(
            "whsec_fixture",
            &format!("v1={},{}", "00".repeat(32), signed),
            body,
            1_000
        ));
        assert!(!verify("whsec_fixture", &signed, body, 1_301));
        assert!(!verify("whsec_fixture", &signed, body, 699));
        assert!(!verify("whsec_fixture", &signed, b"{}", 1_000));
        assert!(!verify("whsec_wrong", &signed, body, 1_000));
        assert!(!verify(
            "whsec_fixture",
            &signed.replace("t=1000", "t=01000"),
            body,
            1_000
        ));
        assert!(!verify(
            "whsec_fixture",
            &format!("t=1000,{signed}"),
            body,
            1_000
        ));
    }

    #[test]
    fn refund_webhook_maps_terminal_balance_cap_exceeded_to_ok() {
        assert_eq!(reversal_status(Ok(())), StatusCode::OK);
        assert_eq!(
            reversal_status(Err(Error::BalanceCapExceeded)),
            StatusCode::OK
        );
        assert_eq!(
            reversal_status(Err(Error::Mismatch)),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            reversal_status(Err(Error::Unavailable)),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
}
