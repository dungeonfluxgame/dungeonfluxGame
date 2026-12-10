//! Bounded authenticated Orders v2 calls; provider URLs and tokens never reach the client.

use std::time::{Duration, Instant};

use axum::http::HeaderMap;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use super::{paypal_settings::Settings, provider::Error};

/// Maximum decoded provider response, including token and signature responses.
const MAXIMUM_RESPONSE_BYTES: usize = 65_536;

pub(super) struct Provider {
    client: reqwest::Client,
    endpoint: reqwest::Url,
    pub(super) settings: Settings,
    origin: String,
    token: tokio::sync::Mutex<Option<Token>>,
}

struct Token {
    value: String,
    refresh_at: Instant,
}

#[derive(Deserialize)]
struct AccessToken {
    access_token: String,
    token_type: String,
    expires_in: u64,
}

#[derive(Deserialize)]
pub(super) struct Order {
    pub(super) id: String,
    pub(super) status: String,
    #[serde(default)]
    pub(super) purchase_units: Vec<PurchaseUnit>,
    #[serde(default)]
    links: Vec<Link>,
}

#[derive(Deserialize)]
pub(super) struct PurchaseUnit {
    #[serde(default)]
    pub(super) custom_id: String,
    pub(super) amount: Option<Amount>,
    pub(super) payments: Option<Payments>,
}

#[derive(Deserialize)]
pub(super) struct Payments {
    pub(super) captures: Vec<Capture>,
    /// What PayPal has refunded from the captures, as the order reports it.
    #[serde(default)]
    pub(super) refunds: Vec<OrderRefund>,
}

#[derive(Deserialize)]
pub(super) struct OrderRefund {
    pub(super) id: String,
    pub(super) status: String,
    pub(super) amount: Amount,
    #[serde(default)]
    pub(super) create_time: Option<String>,
}

#[derive(Clone, Deserialize)]
pub(super) struct Capture {
    pub(super) id: String,
    pub(super) status: String,
    pub(super) amount: Amount,
    pub(super) custom_id: Option<String>,
    pub(super) supplementary_data: Option<SupplementaryData>,
    /// Whether PayPal's seller protection covers this capture.
    #[serde(default)]
    pub(super) seller_protection: Option<SellerProtection>,
}

#[derive(Clone, Deserialize)]
pub(super) struct SellerProtection {
    pub(super) status: String,
}

#[derive(Clone, PartialEq, Eq, Deserialize)]
pub(super) struct Amount {
    pub(super) currency_code: String,
    pub(super) value: String,
}

#[derive(Clone, Deserialize)]
pub(super) struct SupplementaryData {
    pub(super) related_ids: RelatedIds,
}

#[derive(Clone, Deserialize)]
pub(super) struct RelatedIds {
    pub(super) order_id: String,
}

#[derive(Deserialize)]
struct Link {
    rel: String,
    href: String,
}

/// A refund resource (`PAYMENT.CAPTURE.REFUNDED`): it names the refund, and the capture it
/// refunds only through its `up` link.
#[derive(Deserialize)]
pub(super) struct Refund {
    pub(super) id: String,
    pub(super) status: String,
    pub(super) amount: Amount,
    #[serde(default)]
    pub(super) create_time: Option<String>,
    #[serde(default)]
    links: Vec<Link>,
}

impl Refund {
    /// The id of the capture this refund returns money from, read from the `up` link
    /// (`.../v2/payments/captures/{id}`).
    pub(super) fn capture_id(&self) -> Option<&str> {
        let link = self.links.iter().find(|link| link.rel == "up")?;
        let id = link.href.rsplit('/').next()?;
        valid_id(id).then_some(id)
    }
}

/// A dispute resource (`CUSTOMER.DISPUTE.*`).
#[derive(Deserialize)]
pub(super) struct Dispute {
    pub(super) dispute_id: String,
    #[serde(default)]
    pub(super) create_time: Option<String>,
    #[serde(default)]
    pub(super) update_time: Option<String>,
    pub(super) dispute_amount: Option<Amount>,
    #[serde(default)]
    pub(super) disputed_transactions: Vec<DisputedTransaction>,
    pub(super) dispute_outcome: Option<DisputeOutcome>,
}

#[derive(Deserialize)]
pub(super) struct DisputedTransaction {
    /// The merchant's transaction: the capture id of a checkout payment.
    pub(super) seller_transaction_id: String,
    /// What was charged in that transaction, when the dispute names it.
    pub(super) gross_amount: Option<Amount>,
}

#[derive(Deserialize)]
pub(super) struct DisputeOutcome {
    pub(super) outcome_code: String,
    /// What PayPal paid the buyer out of the seller's funds, when the outcome says so.
    pub(super) amount_refunded: Option<Amount>,
}

/// A decimal USD amount as whole cents: `"20.00"` is 2000. `None` for any other currency or shape.
pub(super) fn cents(amount: &Amount) -> Option<u64> {
    if amount.currency_code != "USD" {
        return None;
    }
    let (whole, fraction) = amount.value.split_once('.').unwrap_or((&amount.value, "0"));
    if whole.is_empty()
        || fraction.is_empty()
        || fraction.len() > 2
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let fraction_bytes = fraction.as_bytes();
    let tens = u64::from(fraction_bytes[0] - b'0');
    let ones = fraction_bytes
        .get(1)
        .map_or(0, |&byte| u64::from(byte - b'0'));
    let fraction = tens * 10 + ones;
    whole
        .parse::<u64>()
        .ok()?
        .checked_mul(100)?
        .checked_add(fraction)
}

pub(super) fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 64 && value.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

pub(super) fn dollars(cents: u32) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

/// Maximum allowed skew (seconds) between PayPal's `paypal-transmission-time` header and our
/// clock, matching Stripe's 300-second webhook replay window.
pub(super) const WEBHOOK_REPLAY_WINDOW_SECS: u64 = 300;

/// Validated PayPal webhook headers required before any outbound verification API call.
pub(super) struct WebhookHeaders<'a> {
    pub(super) auth_algo: &'a str,
    pub(super) cert_url: &'a str,
    pub(super) transmission_id: &'a str,
    pub(super) transmission_sig: &'a str,
    pub(super) transmission_time: &'a str,
}

/// Strictly validates PayPal's `paypal-cert-url` against the exact HTTPS origin allowlist
/// (`api.sandbox.paypal.com` in sandbox/test mode, `api.paypal.com` in live mode) with no port,
/// userinfo, query, fragment, or path traversal.
pub(super) fn validate_cert_url(cert_url: &str, is_test_mode: bool) -> Result<(), Error> {
    let url = reqwest::Url::parse(cert_url).map_err(|_| Error::Mismatch)?;
    let expected_host = if is_test_mode {
        "api.sandbox.paypal.com"
    } else {
        "api.paypal.com"
    };
    let path = url.path();
    if url.scheme() != "https"
        || url.host_str() != Some(expected_host)
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || path.len() <= 1
        || !path.starts_with('/')
        || path.contains("..")
        || cert_url.contains('\\')
        || cert_url.contains("%2e")
        || cert_url.contains("%2E")
        || cert_url.contains("%2f")
        || cert_url.contains("%2F")
    {
        return Err(Error::Mismatch);
    }
    Ok(())
}

/// Parses an RFC 3339 timestamp (`YYYY-MM-DDTHH:MM:SS[.fff](Z|+HH:MM|-HH:MM)`) into Unix seconds.
pub(super) fn parse_rfc3339_utc_seconds(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    if !matches!(bytes[10], b'T' | b't') {
        return None;
    }
    let digits = |start: usize, len: usize| -> Option<u32> {
        let slice = text.get(start..start + len)?;
        if !slice.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        slice.parse().ok()
    };
    let year = digits(0, 4)?;
    let month = digits(5, 2)?;
    let day = digits(8, 2)?;
    let hour = digits(11, 2)?;
    let minute = digits(14, 2)?;
    let second = digits(17, 2)?;
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if !(1..=max_day).contains(&day) {
        return None;
    }
    let mut rest = text.get(19..)?;
    if let Some(after_dot) = rest.strip_prefix('.') {
        let frac_len = after_dot.bytes().take_while(u8::is_ascii_digit).count();
        if frac_len == 0 || frac_len > 9 {
            return None;
        }
        rest = after_dot.get(frac_len..)?;
    }
    let offset_secs: i64 = if rest == "Z" || rest == "z" {
        0
    } else if rest.len() == 6 && rest.as_bytes()[3] == b':' {
        let sign = match rest.as_bytes()[0] {
            b'+' => 1_i64,
            b'-' => -1_i64,
            _ => return None,
        };
        let tz_h = rest.get(1..3)?.parse::<u32>().ok()?;
        let tz_m = rest.get(4..6)?.parse::<u32>().ok()?;
        if tz_h > 23 || tz_m > 59 {
            return None;
        }
        sign * (i64::from(tz_h) * 3600 + i64::from(tz_m) * 60)
    } else {
        return None;
    };
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let m = u64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + u64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    let local_secs = days
        .checked_mul(86_400)?
        .checked_add(i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second))?;
    let utc_secs = local_secs.checked_sub(offset_secs)?;
    u64::try_from(utc_secs).ok()
}

/// Validates `paypal-transmission-time` is a valid RFC 3339 timestamp within `±300s` of `now_s`.
pub(super) fn validate_transmission_time(value: &str, now_s: u64) -> Result<(), Error> {
    let ts = parse_rfc3339_utc_seconds(value).ok_or(Error::Mismatch)?;
    if ts.abs_diff(now_s) > WEBHOOK_REPLAY_WINDOW_SECS {
        return Err(Error::Mismatch);
    }
    Ok(())
}

/// Validates all 5 PayPal webhook headers, `paypal-cert-url` origin, and `±300s` replay window
/// before any outbound verification call is issued.
pub(super) fn validate_webhook_headers(
    headers: &HeaderMap,
    is_test_mode: bool,
    now_s: u64,
) -> Result<WebhookHeaders<'_>, Error> {
    let header = |name| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .filter(|value| !value.is_empty() && value.len() <= 4096)
            .ok_or(Error::Mismatch)
    };
    let auth_algo = header("paypal-auth-algo")?;
    let cert_url = header("paypal-cert-url")?;
    let transmission_id = header("paypal-transmission-id")?;
    let transmission_sig = header("paypal-transmission-sig")?;
    let transmission_time = header("paypal-transmission-time")?;
    validate_cert_url(cert_url, is_test_mode)?;
    validate_transmission_time(transmission_time, now_s)?;
    Ok(WebhookHeaders {
        auth_algo,
        cert_url,
        transmission_id,
        transmission_sig,
        transmission_time,
    })
}

/// Builds the PayPal `verify-webhook-signature` JSON envelope while preserving the exact verbatim
/// webhook JSON bytes (`raw_body`) without re-serializing through `serde_json::Value`.
pub(super) fn build_verify_payload(
    headers: &WebhookHeaders<'_>,
    webhook_id: &str,
    raw_body: &[u8],
) -> Result<String, Error> {
    let raw_event = std::str::from_utf8(raw_body)
        .map_err(|_| Error::Mismatch)?
        .trim();
    if !raw_event.starts_with('{') || !raw_event.ends_with('}') {
        return Err(Error::Mismatch);
    }
    Ok(format!(
        "{{\"auth_algo\":{},\"cert_url\":{},\"transmission_id\":{},\
         \"transmission_sig\":{},\"transmission_time\":{},\"webhook_id\":{},\
         \"webhook_event\":{raw_event}}}",
        serde_json::to_string(headers.auth_algo).map_err(|_| Error::Mismatch)?,
        serde_json::to_string(headers.cert_url).map_err(|_| Error::Mismatch)?,
        serde_json::to_string(headers.transmission_id).map_err(|_| Error::Mismatch)?,
        serde_json::to_string(headers.transmission_sig).map_err(|_| Error::Mismatch)?,
        serde_json::to_string(headers.transmission_time).map_err(|_| Error::Mismatch)?,
        serde_json::to_string(webhook_id).map_err(|_| Error::Mismatch)?,
    ))
}

impl Provider {
    pub(super) fn new(settings: Settings, origin: &str) -> Result<Self, Error> {
        let base = if settings.is_test_mode {
            "https://api-m.sandbox.paypal.com/"
        } else {
            "https://api-m.paypal.com/"
        };
        #[cfg(test)]
        let base = settings.endpoint.as_deref().unwrap_or(base);
        let endpoint = reqwest::Url::parse(base).map_err(|_| Error::Configuration)?;
        let origin_url = reqwest::Url::parse(origin).map_err(|_| Error::Configuration)?;
        if origin_url.host_str().is_none()
            || origin_url.query().is_some()
            || origin_url.fragment().is_some()
            || origin_url.path() != "/"
            || !origin_url.username().is_empty()
            || origin_url.password().is_some()
            || !matches!(origin_url.scheme(), "https" | "http")
        {
            return Err(Error::Configuration);
        }
        #[cfg(test)]
        if endpoint.scheme() != "https" {
            assert_eq!(endpoint.scheme(), "http");
            assert!(
                endpoint
                    .host_str()
                    .unwrap()
                    .parse::<std::net::IpAddr>()
                    .unwrap()
                    .is_loopback()
            );
        }
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(9))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .build()
            .map_err(Error::Transport)?;
        Ok(Self {
            client,
            endpoint,
            settings,
            origin: origin.trim_end_matches('/').to_owned(),
            token: tokio::sync::Mutex::new(None),
        })
    }

    #[cfg(test)]
    pub(super) async fn expire_token(&self) {
        if let Some(token) = self.token.lock().await.as_mut() {
            token.refresh_at = Instant::now();
        }
    }

    async fn token(&self) -> Result<String, Error> {
        // Serializes only token refresh; cancellation releases the lock and leaves the old cache.
        // No receipt/DB lock is held by callers during this bounded network call.
        let mut cached = self.token.lock().await;
        if let Some(token) = cached
            .as_ref()
            .filter(|token| Instant::now() < token.refresh_at)
        {
            return Ok(token.value.clone());
        }
        let started = Instant::now();
        let response = self
            .client
            .post(self.url("v1/oauth2/token")?)
            .basic_auth(&self.settings.client_id, Some(&self.settings.client_secret))
            .form(&[("grant_type", "client_credentials")])
            .send()
            .await
            .map_err(Error::Transport)?;
        let token: AccessToken = decode(response).await?;
        if token.access_token.is_empty()
            || token.token_type != "Bearer"
            || !(61..=86_400).contains(&token.expires_in)
        {
            return Err(Error::Response);
        }
        *cached = Some(Token {
            value: token.access_token.clone(),
            refresh_at: started + Duration::from_secs(token.expires_in - 60),
        });
        Ok(token.access_token)
    }

    fn url(&self, path: &str) -> Result<reqwest::Url, Error> {
        self.endpoint.join(path).map_err(|_| Error::Configuration)
    }

    async fn request<T: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        request_id: Option<&str>,
        body: Option<&Value>,
    ) -> Result<T, Error> {
        let token = self.token().await?;
        let mut request = self
            .client
            .request(method, self.url(path)?)
            .bearer_auth(token)
            .header("Prefer", "return=representation");
        if let Some(request_id) = request_id {
            request = request.header("PayPal-Request-Id", request_id);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        decode(request.send().await.map_err(Error::Transport)?).await
    }

    async fn request_raw_json<T: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        raw_json: String,
    ) -> Result<T, Error> {
        let token = self.token().await?;
        let request = self
            .client
            .request(method, self.url(path)?)
            .bearer_auth(token)
            .header("Prefer", "return=representation")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(raw_json);
        decode(request.send().await.map_err(Error::Transport)?).await
    }

    pub(super) async fn create(
        &self,
        operation: &str,
        cents: u32,
    ) -> Result<(String, String), Error> {
        let body = json!({
            "intent": "CAPTURE",
            "purchase_units": [{
                "custom_id": operation,
                "amount": {
                    "currency_code": "USD",
                    "value": dollars(cents)
                }
            }],
            "application_context": {
                "return_url": format!(
                    "{}/app/api/payments/paypal/return?checkout={operation}",
                    self.origin
                ),
                "cancel_url": format!(
                    "{}/app/api/payments/paypal/cancel?checkout={operation}",
                    self.origin
                ),
                "user_action": "PAY_NOW"
            }
        });
        let order: Order = self
            .request(
                reqwest::Method::POST,
                "v2/checkout/orders",
                Some(operation),
                Some(&body),
            )
            .await?;
        if !valid_id(&order.id)
            || !matches!(order.status.as_str(), "CREATED" | "PAYER_ACTION_REQUIRED")
        {
            return Err(Error::Response);
        }
        let link = order
            .links
            .into_iter()
            .find(|link| matches!(link.rel.as_str(), "payer-action" | "approve"))
            .ok_or(Error::Response)?;
        let url = reqwest::Url::parse(&link.href).map_err(|_| Error::Response)?;
        let host = if self.settings.is_test_mode {
            "www.sandbox.paypal.com"
        } else {
            "www.paypal.com"
        };
        if url.scheme() != "https"
            || url.host_str() != Some(host)
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
        {
            return Err(Error::Response);
        }
        Ok((order.id, link.href))
    }

    pub(super) async fn capture(&self, order: &str, operation: &str) -> Result<Order, Error> {
        if !valid_id(order) {
            return Err(Error::Mismatch);
        }
        self.request(
            reqwest::Method::POST,
            &format!("v2/checkout/orders/{order}/capture"),
            Some(&format!("c-{operation}")),
            Some(&json!({})),
        )
        .await
    }

    pub(super) async fn inspect(&self, order: &str) -> Result<Order, Error> {
        if !valid_id(order) {
            return Err(Error::Mismatch);
        }
        self.request(
            reqwest::Method::GET,
            &format!("v2/checkout/orders/{order}"),
            None,
            None,
        )
        .await
    }

    pub(super) async fn lookup_capture(&self, capture: &str) -> Result<Capture, Error> {
        if !valid_id(capture) {
            return Err(Error::Mismatch);
        }
        self.request(
            reqwest::Method::GET,
            &format!("v2/payments/captures/{capture}"),
            None,
            None,
        )
        .await
    }

    pub(super) async fn verify(&self, headers: &HeaderMap, raw_body: &[u8]) -> Result<(), Error> {
        let webhook_id = self.settings.webhook_id.as_ref().ok_or(Error::Mismatch)?;
        let now_s = df_customer::Clock::now_ms(&df_customer::SystemClock) / 1000;
        let validated = validate_webhook_headers(headers, self.settings.is_test_mode, now_s)?;
        let payload = build_verify_payload(&validated, webhook_id, raw_body)?;
        #[derive(Deserialize)]
        struct Verification {
            verification_status: String,
        }
        let verified: Verification = self
            .request_raw_json(
                reqwest::Method::POST,
                "v1/notifications/verify-webhook-signature",
                payload,
            )
            .await
            // A reply that cannot be read says nothing about the signature: it is retried.
            // Whatever the verifier answers that is not a verdict (an unreadable reply, a status
            // refusing our request or credentials) is ours to fix and PayPal must retry.
            .map_err(|error| match error {
                Error::Response | Error::Rejected => Error::Unavailable,
                other => other,
            })?;
        match verified.verification_status.as_str() {
            "SUCCESS" => {}
            // PayPal's own verdict that the signature does not match.
            "FAILURE" => return Err(Error::Mismatch),
            // Any other verdict says nothing about the signature: it is retried, never taken as a
            // forgery or as a pass.
            _ => return Err(Error::Unavailable),
        }
        Ok(())
    }
}

async fn decode<T: DeserializeOwned>(mut response: reqwest::Response) -> Result<T, Error> {
    if !response.status().is_success() {
        return Err(Error::from_status(response.status()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(Error::Transport)? {
        if bytes.len() + chunk.len() > MAXIMUM_RESPONSE_BYTES {
            return Err(Error::Response);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Response)
}

impl super::processor::OrderGateway for Provider {
    fn is_test_mode(&self) -> bool {
        self.settings.is_test_mode
    }

    fn create<'a>(
        &'a self,
        operation: &'a str,
        cents: u32,
    ) -> super::processor::Boxed<'a, Result<(String, String), Error>> {
        Box::pin(Provider::create(self, operation, cents))
    }

    fn capture<'a>(
        &'a self,
        order: &'a str,
        operation: &'a str,
    ) -> super::processor::Boxed<'a, Result<Order, Error>> {
        Box::pin(Provider::capture(self, order, operation))
    }

    fn inspect<'a>(&'a self, order: &'a str) -> super::processor::Boxed<'a, Result<Order, Error>> {
        Box::pin(Provider::inspect(self, order))
    }

    fn lookup_capture<'a>(
        &'a self,
        capture: &'a str,
    ) -> super::processor::Boxed<'a, Result<Capture, Error>> {
        Box::pin(Provider::lookup_capture(self, capture))
    }

    fn verify<'a>(
        &'a self,
        headers: &'a HeaderMap,
        raw_body: &'a [u8],
    ) -> super::processor::Boxed<'a, Result<(), Error>> {
        Box::pin(Provider::verify(self, headers, raw_body))
    }
}
