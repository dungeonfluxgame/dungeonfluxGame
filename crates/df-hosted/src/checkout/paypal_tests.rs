//! Loopback PayPal and owned scratch PostgreSQL databases exercise the payment boundary.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    body::Body,
    extract::{Form, Path, State},
    http::{HeaderMap, Request, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures::FutureExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use df_persistence::{
    account_closure::TimeoutPolicy, account_store::PostgresAccountStore,
    postgres_tls::PostgresTransport,
};
use df_portal::app_api::ports::{CheckoutPort, PortError};
use df_types::{AccountId, CheckoutId, OperationId};

use super::{
    Checkout,
    paypal_provider::{Capture, Provider},
    paypal_settings::Settings,
};
use crate::{
    config::{ConfigError, Profile},
    database::Connection,
    finance::Finance,
};

const ORIGIN: &str = "http://127.0.0.1:8099";
fn account() -> AccountId {
    AccountId::from_bytes(&[71; 16]).unwrap()
}
fn operation(value: u8) -> OperationId {
    OperationId::from_bytes(&[value; 16]).unwrap()
}

#[derive(Default)]
struct Calls {
    rows: Mutex<Vec<(String, Value)>>,
    orders: Mutex<BTreeMap<String, Value>>,
    capture_change: Mutex<Option<(&'static str, Value)>>,
    reply: Mutex<Option<(StatusCode, String)>>,
    hold: Mutex<Option<String>>,
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

impl Calls {
    async fn record(&self, path: &str, body: Value) {
        self.rows.lock().unwrap().push((path.to_owned(), body));
        let held = self.hold.lock().unwrap().as_deref() == Some(path);
        if held {
            self.entered.notify_one();
            self.release.notified().await;
        }
    }
    fn count(&self, path: &str) -> usize {
        self.rows
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == path)
            .count()
    }
}

struct Fake {
    endpoint: String,
    calls: Arc<Calls>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Fake {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Fake {
    async fn new() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let calls = Arc::new(Calls::default());
        let app = Router::new()
            .route("/v1/oauth2/token", post(token))
            .route("/v2/checkout/orders", post(create))
            .route("/v2/checkout/orders/{id}/capture", post(capture))
            .route("/v2/checkout/orders/{id}", get(inspect))
            .route("/v2/payments/captures/{id}", get(lookup_capture))
            .route("/v1/checkout/sessions", post(stripe_session))
            .route("/v1/notifications/verify-webhook-signature", post(verify))
            .with_state(Arc::clone(&calls));
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Self {
            endpoint,
            calls,
            task,
        }
    }
    fn settings(&self) -> Settings {
        let mut settings = settings(&[]).unwrap().unwrap();
        settings.endpoint = Some(self.endpoint.clone());
        settings
    }
    fn event(&self, operation: &str, id: &str) -> Value {
        let order = self
            .calls
            .orders
            .lock()
            .unwrap()
            .get(&format!("O{operation}"))
            .unwrap()
            .clone();
        let mut resource = order["purchase_units"][0]["payments"]["captures"][0].clone();
        resource["supplementary_data"] =
            json!({"related_ids":{"order_id":format!("O{operation}")}});
        resource.as_object_mut().unwrap().remove("custom_id");
        json!({"id":id,"event_type":"PAYMENT.CAPTURE.COMPLETED","resource":resource})
    }
}

async fn token(
    State(calls): State<Arc<Calls>>,
    headers: HeaderMap,
    Form(body): Form<BTreeMap<String, String>>,
) -> Response {
    assert!(
        headers["authorization"]
            .to_str()
            .unwrap()
            .starts_with("Basic ")
    );
    assert_eq!(body["grant_type"], "client_credentials");
    calls.record("token", json!(body)).await;
    if let Some((status, body)) = calls.reply.lock().unwrap().clone() {
        return (status, [("location", "/v2/checkout/orders")], body).into_response();
    }
    Json(json!({"access_token":"fake-token","token_type":"Bearer","expires_in":3600}))
        .into_response()
}
async fn create(
    State(calls): State<Arc<Calls>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    assert_eq!(headers["authorization"], "Bearer fake-token");
    let operation = body["purchase_units"][0]["custom_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(headers["paypal-request-id"], operation);
    assert_eq!(body["intent"], "CAPTURE");
    assert_eq!(body["purchase_units"][0]["amount"]["currency_code"], "USD");
    assert_eq!(
        body["application_context"]["return_url"],
        format!("{ORIGIN}/app/api/payments/paypal/return?checkout={operation}")
    );
    assert_eq!(
        body["application_context"]["cancel_url"],
        format!("{ORIGIN}/app/api/payments/paypal/cancel?checkout={operation}")
    );
    assert_eq!(body["purchase_units"][0].as_object().unwrap().len(), 2);
    calls.record("create", body.clone()).await;
    if let Some((status, body)) = calls.reply.lock().unwrap().clone() {
        return (status, [("location", "/v2/checkout/orders")], body).into_response();
    }
    let order_id = format!("O{operation}");
    let amount = body["purchase_units"][0]["amount"].clone();
    calls
        .orders
        .lock()
        .unwrap()
        .entry(order_id.clone())
        .or_insert(json!({
            "id":order_id,"status":"COMPLETED","purchase_units":[{
                "custom_id":operation,"amount":amount,
                "payments": {"captures": [{
                    "id": format!("C{operation}"),
                    "status": "COMPLETED",
                    "amount": amount,
                    "custom_id": operation
                }]}
            }]
        }));
    Json(json!({
        "id": order_id,
        "status": "CREATED",
        "links": [{
            "rel": "payer-action",
            "href": format!("https://www.sandbox.paypal.com/checkoutnow?token={order_id}")
        }]
    }))
    .into_response()
}
async fn capture(
    State(calls): State<Arc<Calls>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    assert_eq!(headers["prefer"], "return=representation");
    let order = calls.orders.lock().unwrap().get(&id).unwrap().clone();
    assert_eq!(
        headers["paypal-request-id"],
        format!(
            "c-{}",
            order["purchase_units"][0]["custom_id"].as_str().unwrap()
        )
    );
    calls.record("capture", json!({"order":id})).await;
    order_response(&calls, &id)
}
/// A working Stripe session create, so a second processor can really take a request.
async fn stripe_session(Form(form): Form<BTreeMap<String, String>>) -> Response {
    let operation = form["metadata[operation_id]"].clone();
    Json(json!({
        "id": format!("cs_test_{operation}"),
        "url": format!("https://checkout.stripe.com/c/pay/{operation}"),
        "livemode": false
    }))
    .into_response()
}
async fn lookup_capture(State(calls): State<Arc<Calls>>, Path(id): Path<String>) -> Response {
    calls.record("lookup_capture", json!({"capture":id})).await;
    let orders = calls.orders.lock().unwrap();
    for (order_id, order) in orders.iter() {
        let capture = &order["purchase_units"][0]["payments"]["captures"][0];
        if capture["id"] == id.as_str() {
            let mut capture = capture.clone();
            capture["supplementary_data"] = json!({"related_ids":{"order_id":order_id}});
            return Json(capture).into_response();
        }
    }
    StatusCode::NOT_FOUND.into_response()
}
async fn inspect(State(calls): State<Arc<Calls>>, Path(id): Path<String>) -> Response {
    calls.record("inspect", json!({"order":id})).await;
    order_response(&calls, &id)
}
fn order_response(calls: &Calls, id: &str) -> Response {
    let mut order = calls.orders.lock().unwrap().get(id).unwrap().clone();
    if let Some((pointer, value)) = calls.capture_change.lock().unwrap().clone() {
        *order.pointer_mut(pointer).unwrap() = value;
    }
    Json(order).into_response()
}
async fn verify(State(calls): State<Arc<Calls>>, Json(body): Json<Value>) -> Json<Value> {
    assert_eq!(body["webhook_id"], "fake-webhook");
    assert_eq!(body["auth_algo"], "SHA256withRSA");
    assert!(body.get("webhook_event").is_some());
    calls.record("verify", body.clone()).await;
    Json(
        json!({"verification_status":match body["transmission_sig"].as_str() {
            Some("verified-fixture") => "SUCCESS",
            Some("odd-verdict") => "PENDING",
            _ => "FAILURE",
        }}),
    )
}

fn settings(overrides: &[(&str, &str)]) -> Result<Option<Settings>, ConfigError> {
    let mut values = BTreeMap::from([
        ("DF_PAYPAL_ENV", "sandbox"),
        ("DF_PAYPAL_CLIENT_ID", "fake-client"),
        ("DF_PAYPAL_CLIENT_SECRET", "fake-secret"),
        ("DF_PAYPAL_WEBHOOK_ID", "fake-webhook"),
    ]);
    values.extend(overrides.iter().copied());
    Settings::parse(&|key| values.get(key).map(|value| (*value).to_owned()))
}

struct Fixture {
    admin: Connection,
    name: String,
    config: tokio_postgres::Config,
}
impl Fixture {
    async fn new() -> Self {
        let admin = Connection::open(
            &"host=127.0.0.1 port=55911 user=postgres dbname=postgres"
                .parse()
                .unwrap(),
            &PostgresTransport::PlaintextLoopbackOnly,
        )
        .await
        .unwrap();
        let name = format!(
            "paypaltopup_{}",
            &df_customer::SecretToken::generate().unwrap().text()[..16]
        );
        admin
            .client
            .batch_execute(&format!("CREATE DATABASE {name} TEMPLATE template0"))
            .await
            .unwrap();
        let config = format!("host=127.0.0.1 port=55911 user=postgres dbname={name}")
            .parse()
            .unwrap();
        Self {
            admin,
            name,
            config,
        }
    }
    async fn connection(&self) -> Connection {
        Connection::open(&self.config, &PostgresTransport::PlaintextLoopbackOnly)
            .await
            .unwrap()
    }
    async fn checkout(&self, fake: &Fake) -> Checkout {
        let accounts = PostgresAccountStore::open(
            self.config.clone(),
            PostgresTransport::PlaintextLoopbackOnly,
            2,
            TimeoutPolicy::NotChecked,
        )
        .await
        .unwrap()
        .with_email_grant_key(std::sync::Arc::new(df_customer::EmailGrantKey::new(
            [7; 32],
        )));
        let mut connection = self.connection().await;
        crate::database::migrate(&mut connection).await.unwrap();
        crate::database::migrate(&mut connection).await.unwrap();
        connection
            .client
            .execute(
                "INSERT INTO accounts.account(\
                 account_id,email_normalized,email_display,email_verified_at_ms,status,\
                 credential_generation,created_at_ms\
                 ) VALUES($1,'paypal@example.test','paypal@example.test',1,'active',1,1) \
                 ON CONFLICT DO NOTHING",
                &[&&account().as_bytes()[..]],
            )
            .await
            .unwrap();
        let finance = Finance::new(connection, accounts).unwrap();
        Checkout::configured(
            Profile::Demo,
            self.connection().await,
            finance,
            None,
            ORIGIN,
            policy(),
        )
        .await
        .unwrap()
        .with_paypal(self.connection().await, Some(fake.settings()), ORIGIN)
        .unwrap()
    }
    async fn balance(&self) -> (i64, i64) {
        let row = self
            .connection()
            .await
            .client
            .query_one(
                "SELECT count(*),coalesce(sum(original_micro_dollars),0)::bigint \
                 FROM finance.funding_lot WHERE processor='paypal_sandbox'",
                &[],
            )
            .await
            .unwrap();
        (row.get(0), row.get(1))
    }
    async fn finish(self) {
        assert!(
            self.name.starts_with("paypaltopup_")
                && self
                    .name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        );
        self.admin
            .client
            .batch_execute(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
            .await
            .unwrap();
    }
}
async fn with_fixture(test: impl for<'a> AsyncFnOnce(&'a Fixture, &'a Fake)) {
    let fixture = Fixture::new().await;
    let fake = Fake::new().await;
    let result = std::panic::AssertUnwindSafe(test(&fixture, &fake))
        .catch_unwind()
        .await;
    fake.task.abort();
    fixture.finish().await;
    if let Err(payload) = result {
        std::panic::resume_unwind(payload);
    }
}
async fn start(checkout: &Checkout, n: u8) -> super::CheckoutCreated {
    checkout
        .create(account(), 2000, operation(n), None)
        .await
        .unwrap()
}
async fn return_to(app: &Router, id: &str) -> StatusCode {
    app.clone()
        .oneshot(
            Request::get(format!(
                "/app/api/payments/paypal/return?checkout={id}&token=O{id}"
            ))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap()
        .status()
}
fn format_rfc3339_utc(unix_s: u64) -> String {
    let days = (unix_s / 86_400) as i64;
    let secs = unix_s % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!(
        "{year:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3_600,
        (secs % 3_600) / 60,
        secs % 60
    )
}

fn now_rfc3339_utc() -> String {
    let now_s = df_customer::Clock::now_ms(&df_customer::SystemClock) / 1000;
    format_rfc3339_utc(now_s)
}

async fn deliver(app: &Router, event: Value, signature: &str) -> StatusCode {
    app.clone()
        .oneshot(
            Request::post("/app/api/payments/paypal/webhook")
                .header("content-type", "application/json")
                .header("paypal-auth-algo", "SHA256withRSA")
                .header(
                    "paypal-cert-url",
                    "https://api.sandbox.paypal.com/cert/fake",
                )
                .header("paypal-transmission-id", "fixture-transmission")
                .header("paypal-transmission-time", now_rfc3339_utc())
                .header("paypal-transmission-sig", signature)
                .body(Body::from(event.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
}

#[test]
fn paypal_config_requires_paired_credentials_and_guards_live_on_every_profile() {
    assert!(Settings::parse(&|_| None).unwrap().is_none());
    assert!(settings(&[]).unwrap().unwrap().is_test_mode);
    assert!(
        settings(&[("DF_PAYPAL_ENV", "")])
            .unwrap()
            .unwrap()
            .is_test_mode
    );
    for (key, value) in [
        ("DF_PAYPAL_ENV", "invalid"),
        ("DF_PAYPAL_CLIENT_ID", ""),
        ("DF_PAYPAL_CLIENT_SECRET", ""),
        ("DF_PAYPAL_LIVE", "yes"),
        ("DF_PAYPAL_ENV", "live"),
    ] {
        assert!(settings(&[(key, value)]).is_err(), "{key}");
    }
    assert!(
        !settings(&[("DF_PAYPAL_ENV", "live"), ("DF_PAYPAL_LIVE", "true")])
            .unwrap()
            .unwrap()
            .is_test_mode
    );
    assert!(matches!(
        settings(&[("DF_PAYPAL_WEBHOOK_ID", "")]),
        Err(ConfigError::Missing("DF_PAYPAL_WEBHOOK_ID"))
    ));
    // Live needs its own flag on every profile, development included.
    assert!(matches!(
        Settings::parse(&|key| match key {
            "DF_PAYPAL_ENV" => Some("live".to_owned()),
            "DF_PAYPAL_CLIENT_ID" | "DF_PAYPAL_CLIENT_SECRET" | "DF_PAYPAL_WEBHOOK_ID" => {
                Some("fixture".to_owned())
            }
            _ => None,
        }),
        Err(ConfigError::Invalid("DF_PAYPAL_LIVE"))
    ));
    assert!(matches!(
        Settings::parse(&|key| match key {
            "DF_PAYPAL_ENV" => Some("live".to_owned()),
            "DF_PAYPAL_LIVE" => Some("true".to_owned()),
            "DF_PAYPAL_CLIENT_ID" | "DF_PAYPAL_CLIENT_SECRET" => Some("fixture".to_owned()),
            _ => None,
        }),
        Err(ConfigError::Missing("DF_PAYPAL_WEBHOOK_ID"))
    ));
    assert!(
        !Settings::parse(&|key| match key {
            "DF_PAYPAL_ENV" | "DF_PAYPAL_LIVE" => Some(
                if key == "DF_PAYPAL_ENV" {
                    "live"
                } else {
                    "true"
                }
                .to_owned(),
            ),
            "DF_PAYPAL_CLIENT_ID" | "DF_PAYPAL_CLIENT_SECRET" | "DF_PAYPAL_WEBHOOK_ID" => {
                Some("fixture".to_owned())
            }
            _ => None,
        })
        .unwrap()
        .unwrap()
        .is_test_mode
    );
}

#[tokio::test]
async fn paypal_tokens_cached_and_requests_never_retry_redirect_or_accept_huge_replies() {
    let fake = Fake::new().await;
    let provider = Provider::new(fake.settings(), ORIGIN).unwrap();
    provider.create(&"01".repeat(16), 2000).await.unwrap();
    provider.create(&"02".repeat(16), 2000).await.unwrap();
    assert_eq!(fake.calls.count("token"), 1);
    provider.expire_token().await;
    provider.create(&"04".repeat(16), 2000).await.unwrap();
    assert_eq!(fake.calls.count("token"), 2);
    for (status, body) in [
        (StatusCode::TEMPORARY_REDIRECT, "".to_owned()),
        (StatusCode::SERVICE_UNAVAILABLE, "".to_owned()),
        (StatusCode::OK, "x".repeat(65_537)),
    ] {
        *fake.calls.reply.lock().unwrap() = Some((status, body));
        assert!(provider.create(&"03".repeat(16), 2000).await.is_err());
    }
    assert_eq!(fake.calls.count("create"), 6);
}

#[tokio::test]
async fn paypal_return_and_webhook_replays_credit_exactly_once_across_restart() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = start(&checkout, 1).await;
        assert_eq!(start(&checkout, 1).await, created);
        assert_eq!(fixture.balance().await, (0, 0));
        let id = CheckoutId::from_hex(&created.checkout_id).unwrap();
        assert_eq!(
            checkout.status(account(), id).await.unwrap().status,
            super::CheckoutStatus::Pending
        );
        let app = super::router(checkout.clone());
        assert_eq!(
            return_to(&app, &created.checkout_id).await,
            StatusCode::SEE_OTHER
        );
        assert_eq!(
            return_to(&app, &created.checkout_id).await,
            StatusCode::SEE_OTHER
        );
        assert_eq!(fake.calls.count("capture"), 1);
        let event = fake.event(&created.checkout_id, "WH-return");
        let (first, second) = tokio::join!(
            deliver(&app, event.clone(), "verified-fixture"),
            deliver(&app, event, "verified-fixture")
        );
        assert_eq!((first, second), (StatusCode::OK, StatusCode::OK));
        assert_eq!(fixture.balance().await, (1, 20_000_000));
        assert_eq!(
            fixture
                .checkout(fake)
                .await
                .status(account(), id)
                .await
                .unwrap()
                .status,
            super::CheckoutStatus::Paid
        );
        assert_eq!(
            checkout
                .status(AccountId::from_bytes(&[99; 16]).unwrap(), id)
                .await,
            Err(PortError::NotFound)
        );
    })
    .await;
}

#[tokio::test]
async fn paypal_webhook_only_capture_is_verified_and_credits_once_without_custom_id_in_event() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = start(&checkout, 2).await;
        let app = super::router(checkout.clone());
        let event = fake.event(&created.checkout_id, "WH-only");
        assert_eq!(
            deliver(&app, event.clone(), "invalid").await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(fixture.balance().await, (0, 0));
        assert_eq!(
            deliver(&app, event.clone(), "verified-fixture").await,
            StatusCode::OK
        );
        assert_eq!(
            deliver(&app, event, "verified-fixture").await,
            StatusCode::OK
        );
        assert_eq!(
            return_to(&app, &created.checkout_id).await,
            StatusCode::SEE_OTHER
        );
        assert_eq!(fake.calls.count("capture"), 0);
        assert_eq!(fixture.balance().await, (1, 20_000_000));
    })
    .await;
}

#[tokio::test]
async fn paypal_receipt_field_mismatches_refuse_return_and_verified_webhook() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = start(&checkout, 3).await;
        let app = super::router(checkout.clone());
        // `(field PayPal changed, return page, webhook)`: a payment that does not match the receipt
        // is refused outright; one PayPal has not finished is a wait, never a failure.
        for (pointer, value, returned, webhook) in [
            (
                "/purchase_units/0/payments/captures/0/amount/value",
                json!("19.99"),
                StatusCode::BAD_REQUEST,
                StatusCode::BAD_REQUEST,
            ),
            (
                "/purchase_units/0/payments/captures/0/amount/currency_code",
                json!("EUR"),
                StatusCode::BAD_REQUEST,
                StatusCode::BAD_REQUEST,
            ),
            (
                "/purchase_units/0/custom_id",
                json!("00".repeat(16)),
                StatusCode::BAD_REQUEST,
                StatusCode::BAD_REQUEST,
            ),
            (
                "/purchase_units/0/payments/captures/0/status",
                json!("PENDING"),
                StatusCode::SEE_OTHER,
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (
                "/purchase_units/0/payments/captures/0/status",
                json!("DECLINED"),
                StatusCode::BAD_REQUEST,
                StatusCode::BAD_REQUEST,
            ),
            (
                "/status",
                json!("APPROVED"),
                StatusCode::SEE_OTHER,
                StatusCode::BAD_REQUEST,
            ),
            (
                "/id",
                json!("FOREIGN"),
                StatusCode::BAD_REQUEST,
                StatusCode::BAD_REQUEST,
            ),
        ] {
            *fake.calls.capture_change.lock().unwrap() = Some((pointer, value));
            assert_eq!(
                return_to(&app, &created.checkout_id).await,
                returned,
                "{pointer}"
            );
            assert_eq!(
                deliver(
                    &app,
                    fake.event(&created.checkout_id, "WH-mismatch"),
                    "verified-fixture"
                )
                .await,
                webhook,
                "{pointer}"
            );
            assert_eq!(fixture.balance().await, (0, 0));
        }
        *fake.calls.capture_change.lock().unwrap() = None;
        let mut event = fake.event(&created.checkout_id, "WH-mismatch");
        event["resource"]["custom_id"] = json!("00".repeat(16));
        assert_eq!(
            deliver(&app, event, "verified-fixture").await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(fixture.balance().await, (0, 0));
    })
    .await;
}

#[tokio::test]
async fn paypal_cancellation_and_denial_mark_and_a_reversal_writes_the_purchase_off() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = start(&checkout, 4).await;
        let app = super::router(checkout.clone());
        // PayPal says the customer approved: a cancel link proves nothing and nothing is marked.
        let cancel = |app: &Router| {
            app.clone().oneshot(
                Request::get(format!(
                    "/app/api/payments/paypal/cancel?checkout={}",
                    created.checkout_id
                ))
                .body(Body::empty())
                .unwrap(),
            )
        };
        assert_eq!(cancel(&app).await.unwrap().status(), StatusCode::SEE_OTHER);
        let id = CheckoutId::from_hex(&created.checkout_id).unwrap();
        assert_eq!(
            checkout.status(account(), id).await.unwrap().status,
            super::CheckoutStatus::Pending
        );
        // PayPal says the order still awaits approval: only now is it cancelled.
        fake.calls
            .orders
            .lock()
            .unwrap()
            .get_mut(&format!("O{}", created.checkout_id))
            .unwrap()["status"] = json!("CREATED");
        let response = app
            .clone()
            .oneshot(
                Request::get(format!(
                    "/app/api/payments/paypal/cancel?checkout={}",
                    created.checkout_id
                ))
                .body(Body::empty())
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            checkout
                .status(
                    account(),
                    CheckoutId::from_hex(&created.checkout_id).unwrap()
                )
                .await
                .unwrap()
                .status,
            super::CheckoutStatus::Cancelled
        );
        // A cancelled mark never blocks a payment PayPal completes later.
        fake.calls
            .orders
            .lock()
            .unwrap()
            .get_mut(&format!("O{}", created.checkout_id))
            .unwrap()["status"] = json!("COMPLETED");
        assert_eq!(
            deliver(
                &app,
                fake.event(&created.checkout_id, "WH-cancel-paid"),
                "verified-fixture"
            )
            .await,
            StatusCode::OK
        );
        for kind in ["DENIED", "REVERSED"] {
            let mut event = fake.event(&created.checkout_id, &format!("WH-{kind}"));
            event["event_type"] = json!(format!("PAYMENT.CAPTURE.{kind}"));
            event["resource"]["status"] = json!(kind);
            assert_eq!(
                deliver(&app, event, "verified-fixture").await,
                StatusCode::OK
            );
        }
        // The confirmed reversal wrote the whole purchase off and the checkout is no longer paid.
        assert_eq!(fixture.balance().await, (1, 20_000_000));
        let charged_back: i64 = fixture
            .connection()
            .await
            .client
            .query_one(
                "SELECT coalesce(sum(charged_back_micro_dollars),0)::bigint \
                 FROM finance.funding_lot WHERE processor='paypal_sandbox'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(charged_back, 20_000_000);
        assert_eq!(
            checkout
                .status(
                    account(),
                    CheckoutId::from_hex(&created.checkout_id).unwrap()
                )
                .await
                .unwrap()
                .status,
            super::CheckoutStatus::Failed
        );
    })
    .await;
}

#[tokio::test]
async fn paypal_http_calls_release_the_database_lock_and_account_capacity_is_shared() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let paypal = checkout.paypal.as_ref().unwrap();
        let limit = unlimited();
        for path in ["token", "create"] {
            *fake.calls.hold.lock().unwrap() = Some(path.to_owned());
            let request = paypal.create(
                account(),
                2000,
                operation(if path == "token" { 10 } else { 11 }),
                &limit,
            );
            let observe = async {
                tokio::time::timeout(Duration::from_secs(3), fake.calls.entered.notified())
                    .await
                    .unwrap();
                let connection =
                    tokio::time::timeout(Duration::from_secs(1), paypal.connection.acquire())
                        .await
                        .unwrap()
                        .unwrap();
                connection.client.simple_query("SELECT 1").await.unwrap();
                drop(connection);
                fake.calls.release.notify_one();
            };
            let (result, ()) = tokio::join!(request, observe);
            result.unwrap();
        }
        *fake.calls.hold.lock().unwrap() = None;
        let created = start(&checkout, 12).await;
        let app = super::router(checkout.clone());
        for path in ["capture", "verify", "inspect"] {
            *fake.calls.hold.lock().unwrap() = Some(path.to_owned());
            let request = async {
                if path == "capture" {
                    return_to(&app, &created.checkout_id).await
                } else {
                    deliver(
                        &app,
                        fake.event(&created.checkout_id, &format!("WH-lock-{path}")),
                        "verified-fixture",
                    )
                    .await
                }
            };
            let observe = async {
                tokio::time::timeout(Duration::from_secs(3), fake.calls.entered.notified())
                    .await
                    .unwrap();
                let connection =
                    tokio::time::timeout(Duration::from_secs(1), paypal.connection.acquire())
                        .await
                        .unwrap()
                        .unwrap();
                connection.client.simple_query("SELECT 1").await.unwrap();
                drop(connection);
                fake.calls.release.notify_one();
            };
            let (status, ()) = tokio::join!(request, observe);
            assert!(status.is_success() || status.is_redirection());
        }
        *fake.calls.hold.lock().unwrap() = None;
        let first =
            super::stripe::claim_creation(&paypal.creations, *account().as_bytes(), [91; 16])
                .unwrap();
        let second =
            super::stripe::claim_creation(&paypal.creations, *account().as_bytes(), [92; 16])
                .unwrap();
        assert!(matches!(
            paypal
                .create(account(), 2000, operation(13), &unlimited())
                .await,
            Err(PortError::Throttled)
        ));
        drop((first, second));
        assert!(
            paypal
                .create(account(), 2000, operation(13), &unlimited())
                .await
                .is_ok()
        );
    })
    .await;
}

#[tokio::test]
async fn paypal_finance_commit_before_receipt_acknowledgement_is_repaired_once() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = start(&checkout, 15).await;
        checkout
            .finance
            .paypal_purchase(
                account(),
                2000,
                &created.checkout_id,
                true,
                &crate::finance::Facts::default(),
            )
            .await
            .unwrap();
        let app = super::router(checkout.clone());
        assert_eq!(
            return_to(&app, &created.checkout_id).await,
            StatusCode::SEE_OTHER
        );
        assert_eq!(fixture.balance().await, (1, 20_000_000));
        let id = CheckoutId::from_hex(&created.checkout_id).unwrap();
        assert_eq!(
            checkout.status(account(), id).await.unwrap().status,
            super::CheckoutStatus::Paid
        );
    })
    .await;
}

#[tokio::test]
async fn paypal_old_uncertain_creates_are_not_redispatched_and_capture_ids_cannot_rebind() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let first = start(&checkout, 16).await;
        let second = start(&checkout, 17).await;
        let app = super::router(checkout.clone());
        assert_eq!(
            return_to(&app, &first.checkout_id).await,
            StatusCode::SEE_OTHER
        );
        *fake.calls.capture_change.lock().unwrap() = Some((
            "/purchase_units/0/payments/captures/0/id",
            json!(format!("C{}", first.checkout_id)),
        ));
        assert_eq!(
            return_to(&app, &second.checkout_id).await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(fixture.balance().await, (1, 20_000_000));
        *fake.calls.capture_change.lock().unwrap() = None;
        fixture
            .connection()
            .await
            .client
            .execute(
                "UPDATE hosted.paypal_checkout SET paypal_order_id=NULL,redirect_url=NULL,\
                 created_at=clock_timestamp()-interval '7 hours' WHERE operation_id=$1",
                &[&&CheckoutId::from_hex(&second.checkout_id)
                    .unwrap()
                    .as_bytes()[..]],
            )
            .await
            .unwrap();
        assert!(matches!(
            checkout
                .paypal
                .as_ref()
                .unwrap()
                .create(account(), 2000, operation(17), &unlimited())
                .await,
            Err(PortError::Refused(
                df_account_app::wire::Refusal::CheckoutEnded
            ))
        ));
        assert_eq!(fake.calls.count("create"), 2);
    })
    .await;
}

#[tokio::test]
async fn paypal_webhook_ids_cannot_move_to_another_receipt_and_missing_verifier_refuses() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let first = start(&checkout, 20).await;
        let second = start(&checkout, 21).await;
        let app = super::router(checkout.clone());
        assert_eq!(
            deliver(
                &app,
                fake.event(&first.checkout_id, "WH-bound"),
                "verified-fixture"
            )
            .await,
            StatusCode::OK
        );
        assert_eq!(
            deliver(
                &app,
                fake.event(&second.checkout_id, "WH-bound"),
                "verified-fixture"
            )
            .await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(fixture.balance().await, (1, 20_000_000));
        // The adapter is shared with the checkout's processor list, so build one without a
        // verifier.
        let mut settings = fake.settings();
        settings.webhook_id = None;
        let without_verifier = Checkout::configured(
            Profile::Demo,
            fixture.connection().await,
            checkout.finance.clone(),
            None,
            ORIGIN,
            policy(),
        )
        .await
        .unwrap()
        .with_paypal(fixture.connection().await, Some(settings), ORIGIN)
        .unwrap();
        let missing_app = super::router(without_verifier);
        assert_eq!(
            deliver(
                &missing_app,
                fake.event(&second.checkout_id, "WH-missing"),
                "verified-fixture"
            )
            .await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(fixture.balance().await, (1, 20_000_000));
    })
    .await;
}

#[tokio::test]
async fn paypal_return_is_mounted_in_the_real_hosted_composition_with_fake_configuration() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = start(&checkout, 22).await;
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../artifacts/tmp/agents/PAYPALTOPUP")
            .join(&fixture.name);
        std::fs::create_dir_all(root.join("bundle")).unwrap();
        std::fs::write(
            root.join("bundle/index.html"),
            "<!doctype html><title>PayPal fixture</title>",
        )
        .unwrap();
        crate::runtime::write_adventure_pictures(&root.join("bundle"));
        let values = BTreeMap::from([
            ("DF_PROFILE", "development".to_owned()),
            ("DF_TRIAL_EMAIL_HMAC_KEY", "33".repeat(32)),
            ("DF_CAMPAIGN_IP_KEY", "11".repeat(32)),
            ("DF_CAMPAIGN_CODE_KEY", "22".repeat(32)),
            ("DF_GAMEPLAY_PUBLIC_URL", ORIGIN.to_owned()),
            ("DF_GAMEPLAY_DATABASE_TLS", "loopback-plaintext".to_owned()),
            (
                "DF_PORTAL_DATABASE_URL",
                format!(
                    "host=127.0.0.1 port=55911 user=postgres dbname={}",
                    fixture.name
                ),
            ),
            (
                "DF_PORTAL_BUNDLE_DIR",
                root.join("bundle").to_string_lossy().into_owned(),
            ),
            (
                "DF_PORTAL_OUTBOX",
                root.join("outbox").to_string_lossy().into_owned(),
            ),
            ("DF_PAYPAL_ENV", "sandbox".to_owned()),
            ("DF_PAYPAL_CLIENT_ID", "fake-client".to_owned()),
            ("DF_PAYPAL_CLIENT_SECRET", "fake-secret".to_owned()),
            ("DF_PAYPAL_WEBHOOK_ID", "fake-webhook".to_owned()),
        ]);
        let mut config = crate::config::Config::parse(|key| {
            if key == "DF_CUSTOMER_PRICES" {
                Some(
                    crate::database::approved_test_catalog()
                        .to_string_lossy()
                        .into_owned(),
                )
            } else {
                values.get(key).cloned()
            }
        })
        .unwrap();
        assert!(config.paypal.as_ref().unwrap().is_test_mode);
        config.paypal.as_mut().unwrap().endpoint = Some(fake.endpoint.clone());
        let hosted = crate::runtime::Hosted::open(config).await.unwrap();
        assert_eq!(
            return_to(&hosted.router(), &created.checkout_id).await,
            StatusCode::SEE_OTHER
        );
        assert_eq!(fixture.balance().await, (1, 20_000_000));
        hosted.shutdown().await;
    })
    .await;
}

#[tokio::test]
async fn paypal_and_stripe_share_account_capacity_and_cannot_change_an_existing_request() {
    with_fixture(async |fixture, fake| {
        let initial = fixture.checkout(fake).await;
        let mut stripe_settings = super::Settings::parse(&|key| match key {
            "DF_STRIPE_SECRET_KEY" => Some("sk_test_paypal_fixture".to_owned()),
            "DF_STRIPE_WEBHOOK_SECRET" => Some("whsec_paypal_fixture".to_owned()),
            _ => None,
        })
        .unwrap()
        .unwrap();
        stripe_settings.endpoint = Some(format!("{}stripe-should-not-run", fake.endpoint));
        let checkout = Checkout::configured(
            Profile::Demo,
            fixture.connection().await,
            initial.finance.clone(),
            Some(stripe_settings),
            ORIGIN,
            policy(),
        )
        .await
        .unwrap()
        .with_paypal(fixture.connection().await, Some(fake.settings()), ORIGIN)
        .unwrap();
        assert!(checkout.offers().is_test_mode);
        let stripe = checkout.stripe.as_ref().unwrap();
        let paypal = checkout.paypal.as_ref().unwrap();
        assert!(Arc::ptr_eq(
            &paypal.creations,
            &checkout.stripe.as_ref().unwrap().creations
        ));
        let first =
            super::stripe::claim_creation(&paypal.creations, *account().as_bytes(), [81; 16])
                .unwrap();
        let second =
            super::stripe::claim_creation(&paypal.creations, *account().as_bytes(), [82; 16])
                .unwrap();
        assert_eq!(
            stripe
                .create(account(), 2000, operation(83), &unlimited())
                .await,
            Err(PortError::Throttled)
        );
        drop((first, second));
        paypal
            .create(account(), 2000, operation(84), &unlimited())
            .await
            .unwrap();
        assert_eq!(
            paypal
                .create(account(), 1000, operation(84), &unlimited())
                .await,
            Err(PortError::Forbidden)
        );
        assert_eq!(fake.calls.count("create"), 1);
    })
    .await;
}

fn policy() -> df_auth::throttle::ThrottlePolicy {
    df_customer::Tunables::default().policy(df_customer::ThrottleScope::CheckoutPerAccount)
}

fn unlimited() -> super::creation_limit::CreationLimit {
    super::creation_limit::CreationLimit::new(df_auth::throttle::ThrottlePolicy {
        limit: u32::MAX,
        window: std::time::Duration::from_secs(3600),
    })
}

#[tokio::test]
async fn an_operation_stays_with_the_processor_that_took_it_after_a_processor_switch() {
    with_fixture(async |fixture, fake| {
        let initial = fixture.checkout(fake).await;
        let mut stripe_settings = super::Settings::parse(&|key| match key {
            "DF_STRIPE_SECRET_KEY" => Some("sk_test_paypal_fixture".to_owned()),
            "DF_STRIPE_WEBHOOK_SECRET" => Some("whsec_paypal_fixture".to_owned()),
            _ => None,
        })
        .unwrap()
        .unwrap();
        stripe_settings.endpoint = Some(format!("{}stripe-should-not-run", fake.endpoint));
        let checkout = Checkout::configured(
            Profile::Demo,
            fixture.connection().await,
            initial.finance.clone(),
            Some(stripe_settings),
            ORIGIN,
            policy(),
        )
        .await
        .unwrap()
        .with_paypal(fixture.connection().await, Some(fake.settings()), ORIGIN)
        .unwrap();
        // An earlier Stripe create left a receipt whose outcome is unknown (no URL stored).
        fixture
            .connection()
            .await
            .client
            .execute(
                "INSERT INTO hosted.stripe_checkout(\
                 operation_id,account_id,request_id,amount_cents,currency,is_test_mode\
                 ) VALUES($1,$2,$3,2000,'usd',true)",
                &[
                    &&[9u8; 16][..],
                    &&account().as_bytes()[..],
                    &&operation(90).as_bytes()[..],
                ],
            )
            .await
            .unwrap();
        fixture
            .connection()
            .await
            .client
            .execute(
                "INSERT INTO hosted.checkout_provider(\
                 account_id,request_id,provider,amount_cents) VALUES($1,$2,'stripe',2000)",
                &[&&account().as_bytes()[..], &&operation(90).as_bytes()[..]],
            )
            .await
            .unwrap();
        // Replaying it with PayPal selected, even with another amount, never starts a PayPal order.
        // The replay goes to Stripe, which never reaches its processor here, so the outcome is
        // unknown; a changed amount is refused outright. Neither starts a PayPal order.
        assert_eq!(
            checkout.create(account(), 2000, operation(90), None).await,
            Err(PortError::UnknownOutcome)
        );
        assert_eq!(
            checkout.create(account(), 1000, operation(90), None).await,
            Err(PortError::Forbidden)
        );
        assert_eq!(fake.calls.count("create"), 0);
        // Two instances with different selections (one starts checkouts with Stripe, the other with
        // PayPal, both really able to) take the same new operation at once: the account lock and
        // the claim row let exactly one receipt exist, whichever instance wins, and the loser is
        // told to retry and then replays to the winner's checkout.
        for number in 91..96 {
            let left = both_processors(fixture, fake).await;
            let right = both_processors(fixture, fake).await;
            let (first, second) = tokio::join!(
                left.create(account(), 2000, operation(number), Some("stripe")),
                right.create(account(), 2000, operation(number), Some("paypal")),
            );
            let winner = match (first, second) {
                (Ok(created), Err(PortError::Busy)) | (Err(PortError::Busy), Ok(created)) => {
                    created
                }
                (Ok(first), Ok(second)) => {
                    assert_eq!(first, second);
                    first
                }
                other => panic!("one instance wins and the other is told to retry: {other:?}"),
            };
            assert_eq!(
                left.create(account(), 2000, operation(number), Some("stripe"))
                    .await,
                Ok(winner.clone())
            );
            assert_eq!(
                right
                    .create(account(), 2000, operation(number), Some("paypal"))
                    .await,
                Ok(winner)
            );
            let rows: i64 = fixture
                .connection()
                .await
                .client
                .query_one(
                    "SELECT (SELECT count(*) FROM hosted.stripe_checkout WHERE request_id=$1) \
                          + (SELECT count(*) FROM hosted.paypal_checkout WHERE request_id=$1)",
                    &[&&operation(number).as_bytes()[..]],
                )
                .await
                .unwrap()
                .get(0);
            assert_eq!(rows, 1);
        }
    })
    .await;
}

/// A checkout with Stripe and PayPal both working against the fake, starting new checkouts with
/// `creates`.
async fn both_processors(fixture: &Fixture, fake: &Fake) -> Checkout {
    let initial = fixture.checkout(fake).await;
    let mut stripe_settings = super::Settings::parse(&|key| match key {
        "DF_STRIPE_SECRET_KEY" => Some("sk_test_paypal_fixture".to_owned()),
        "DF_STRIPE_WEBHOOK_SECRET" => Some("whsec_paypal_fixture".to_owned()),
        _ => None,
    })
    .unwrap()
    .unwrap();
    stripe_settings.endpoint = Some(format!("{}v1/checkout/sessions", fake.endpoint));
    Checkout::configured(
        Profile::Demo,
        fixture.connection().await,
        initial.finance.clone(),
        Some(stripe_settings),
        ORIGIN,
        policy(),
    )
    .await
    .unwrap()
    .with_paypal(fixture.connection().await, Some(fake.settings()), ORIGIN)
    .unwrap()
}

#[tokio::test]
async fn a_reversal_writes_off_a_purchase_whose_receipt_was_never_marked_paid_under_the_old_key() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = start(&checkout, 92).await;
        // An older build committed the posting under the plain `paypal` key and stopped before
        // marking the receipt paid.
        checkout
            .finance
            .paypal_purchase(
                account(),
                2000,
                &created.checkout_id,
                false,
                &crate::finance::Facts::default(),
            )
            .await
            .unwrap();
        let app = super::router(checkout.clone());
        let mut event = fake.event(&created.checkout_id, "WH-REV-LEGACY");
        event["event_type"] = json!("PAYMENT.CAPTURE.REVERSED");
        event["resource"]["status"] = json!("REVERSED");
        assert_eq!(
            deliver(&app, event.clone(), "verified-fixture").await,
            StatusCode::OK
        );
        // A duplicate delivery is idempotent.
        assert_eq!(
            deliver(&app, event, "verified-fixture").await,
            StatusCode::OK
        );
        let charged_back: i64 = fixture
            .connection()
            .await
            .client
            .query_one(
                "SELECT coalesce(sum(charged_back_micro_dollars),0)::bigint \
                 FROM finance.funding_lot WHERE processor='paypal'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(charged_back, 20_000_000);
    })
    .await;
}

/// A faithful in-memory PayPal Orders gateway: an order is created, approved by the customer,
/// then captured once; a second capture is refused as PayPal refuses it. `fail_captures` makes the
/// next captures fail the way a transient processor error does.
#[derive(Default)]
struct FakeOrders {
    orders: std::sync::Mutex<Vec<FakeOrder>>,
    fail_captures: std::sync::atomic::AtomicU32,
    /// The status captures complete with: unset is `COMPLETED`; `PENDING` models an e-check.
    capture_status: std::sync::Mutex<Option<&'static str>>,
    /// An HTTP status the verifier call fails with.
    verify_status: std::sync::Mutex<Option<u16>>,
    /// The seller-protection status captures report: unset is `NOT_ELIGIBLE`.
    seller_protection: std::sync::Mutex<Option<&'static str>>,
    verify_calls: std::sync::atomic::AtomicU32,
    capture_calls: std::sync::atomic::AtomicU32,
    inspect_calls: std::sync::atomic::AtomicU32,
}

struct FakeOrder {
    id: String,
    operation: String,
    cents: u32,
    approved: bool,
    is_void: bool,
    capture: Option<String>,
    /// Refunds PayPal reports on the order, as `(id, value)` in USD.
    refunds: Vec<(String, String)>,
}

impl FakeOrders {
    fn approve(&self, order: &str) {
        for fake in self.orders.lock().unwrap().iter_mut() {
            if fake.id == order {
                fake.approved = true;
            }
        }
    }

    fn only_order(&self) -> String {
        self.orders.lock().unwrap()[0].id.clone()
    }

    fn order_of(&self, operation: &str) -> String {
        self.orders
            .lock()
            .unwrap()
            .iter()
            .find(|order| order.operation == operation)
            .unwrap()
            .id
            .clone()
    }

    fn add_refund(&self, order: &str, id: &str, value: &str) {
        for fake in self.orders.lock().unwrap().iter_mut() {
            if fake.id == order {
                fake.refunds.push((id.to_owned(), value.to_owned()));
            }
        }
    }

    fn void(&self, order: &str) {
        for fake in self.orders.lock().unwrap().iter_mut() {
            if fake.id == order {
                fake.is_void = true;
            }
        }
    }

    fn remove(&self, order: &str) {
        self.orders.lock().unwrap().retain(|fake| fake.id != order);
    }

    fn set_seller_protection(&self, status: Option<&'static str>) {
        *self.seller_protection.lock().unwrap() = status;
    }

    fn set_capture_status(&self, status: Option<&'static str>) {
        *self.capture_status.lock().unwrap() = status;
    }

    fn order_json(&self, order: &FakeOrder) -> Value {
        let status = self.capture_status.lock().unwrap().unwrap_or("COMPLETED");
        let protection = self
            .seller_protection
            .lock()
            .unwrap()
            .unwrap_or("NOT_ELIGIBLE");
        let amount =
            json!({"currency_code": "USD", "value": super::paypal_provider::dollars(order.cents)});
        let captures = order.capture.as_ref().map_or_else(Vec::new, |id| {
            vec![
                json!({"id": id, "status": status, "amount": amount, "custom_id": order.operation,
                        "seller_protection": {"status": protection},
                        "supplementary_data": {"related_ids": {"order_id": order.id}}}),
            ]
        });
        let refunds: Vec<Value> = order
            .refunds
            .iter()
            .map(|(id, value)| {
                json!({"id": id, "status": "COMPLETED",
                       "amount": {"currency_code": "USD", "value": value}})
            })
            .collect();
        json!({"id": order.id,
               "status": if order.is_void {
                   "VOIDED"
               } else if order.capture.is_some() {
                   "COMPLETED"
               } else if order.approved {
                   "APPROVED"
               } else {
                   "CREATED"
               },
               "purchase_units": [{"custom_id": order.operation, "amount": amount,
                                   "payments": {"captures": captures, "refunds": refunds}}],
               "links": []})
    }

    fn read(&self, id: &str) -> Result<super::paypal_provider::Order, super::provider::Error> {
        let orders = self.orders.lock().unwrap();
        let order = orders
            .iter()
            .find(|order| order.id == id)
            .ok_or(super::provider::Error::Rejected)?;
        serde_json::from_value(self.order_json(order)).map_err(|_| super::provider::Error::Response)
    }
}

impl super::processor::OrderGateway for FakeOrders {
    fn is_test_mode(&self) -> bool {
        true
    }

    fn create<'a>(
        &'a self,
        operation: &'a str,
        cents: u32,
    ) -> super::processor::Boxed<'a, Result<(String, String), super::provider::Error>> {
        Box::pin(async move {
            let mut orders = self.orders.lock().unwrap();
            let id = format!("FAKEORDER{}", orders.len() + 1);
            orders.push(FakeOrder {
                id: id.clone(),
                operation: operation.to_owned(),
                cents,
                approved: false,
                is_void: false,
                capture: None,
                refunds: Vec::new(),
            });
            let url = format!("https://www.sandbox.paypal.com/checkoutnow?token={id}");
            Ok((id, url))
        })
    }

    fn capture<'a>(
        &'a self,
        order: &'a str,
        _operation: &'a str,
    ) -> super::processor::Boxed<'a, Result<super::paypal_provider::Order, super::provider::Error>>
    {
        Box::pin(async move {
            self.capture_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self
                .fail_captures
                .fetch_update(
                    std::sync::atomic::Ordering::SeqCst,
                    std::sync::atomic::Ordering::SeqCst,
                    |left| left.checked_sub(1),
                )
                .is_ok()
            {
                return Err(super::provider::Error::Response);
            }
            {
                let mut orders = self.orders.lock().unwrap();
                let fake = orders
                    .iter_mut()
                    .find(|fake| fake.id == order)
                    .ok_or(super::provider::Error::Rejected)?;
                if !fake.approved || fake.is_void || fake.capture.is_some() {
                    return Err(super::provider::Error::Rejected);
                }
                fake.capture = Some(format!("CAP{}", fake.id));
            }
            self.read(order)
        })
    }

    fn inspect<'a>(
        &'a self,
        order: &'a str,
    ) -> super::processor::Boxed<'a, Result<super::paypal_provider::Order, super::provider::Error>>
    {
        Box::pin(async move {
            self.inspect_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.read(order)
        })
    }

    fn lookup_capture<'a>(
        &'a self,
        capture: &'a str,
    ) -> super::processor::Boxed<'a, Result<Capture, super::provider::Error>> {
        Box::pin(async move {
            let orders = self.orders.lock().unwrap();
            let order = orders
                .iter()
                .find(|order| order.capture.as_deref() == Some(capture))
                .ok_or(super::provider::Error::Rejected)?;
            let order = self.order_json(order);
            serde_json::from_value(order["purchase_units"][0]["payments"]["captures"][0].clone())
                .map_err(|_| super::provider::Error::Response)
        })
    }

    fn verify<'a>(
        &'a self,
        headers: &'a axum::http::HeaderMap,
        _raw_body: &'a [u8],
    ) -> super::processor::Boxed<'a, Result<(), super::provider::Error>> {
        Box::pin(async move {
            self.verify_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if let Some(status) = *self.verify_status.lock().unwrap() {
                return Err(super::provider::Error::from_status(
                    axum::http::StatusCode::from_u16(status).unwrap(),
                ));
            }
            match headers
                .get("paypal-transmission-sig")
                .and_then(|value| value.to_str().ok())
            {
                Some("verified-fixture") => Ok(()),
                _ => Err(super::provider::Error::Mismatch),
            }
        })
    }
}

async fn fake_orders_checkout(
    fixture: &Fixture,
    fake: &Fake,
) -> (Checkout, Arc<FakeOrders>, String) {
    let initial = fixture.checkout(fake).await;
    let gateway = Arc::new(FakeOrders::default());
    let checkout = Checkout::configured(
        Profile::Demo,
        fixture.connection().await,
        initial.finance.clone(),
        None,
        ORIGIN,
        policy(),
    )
    .await
    .unwrap()
    .with_paypal_gateway(fixture.connection().await, gateway.clone());
    let created = checkout
        .create(account(), 2000, operation(70), None)
        .await
        .unwrap();
    let order = gateway.only_order();
    gateway.approve(&order);
    (checkout, gateway, created.checkout_id)
}

#[tokio::test]
async fn an_approved_order_whose_capture_failed_is_captured_by_the_sweep_without_the_customer() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let operation = CheckoutId::from_hex(&id).unwrap();
        // The customer returns, but the processor errors on capture: the order stays pending.
        gateway
            .fail_captures
            .store(1, std::sync::atomic::Ordering::SeqCst);
        let paypal = checkout.paypal.as_ref().unwrap();
        assert!(
            paypal
                .complete(operation, &order, &checkout.finance)
                .await
                .is_err()
        );
        assert_eq!(
            checkout.status(account(), operation).await.unwrap().status,
            super::CheckoutStatus::Pending
        );
        assert_eq!(fixture.balance().await, (0, 0));
        // Capture started more than a minute ago and never finished: the sweep retries it.
        fixture
            .connection()
            .await
            .client
            .execute(
                "UPDATE hosted.paypal_checkout \
                 SET capture_started_at = clock_timestamp() - interval '2 minutes'",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(checkout.sweep(10).await, 1);
        assert_eq!(
            checkout.status(account(), operation).await.unwrap().status,
            super::CheckoutStatus::Paid
        );
        assert_eq!(fixture.balance().await, (1, 20_000_000));
        // Nothing is left to retry.
        assert_eq!(checkout.sweep(10).await, 0);
    })
    .await;
}

#[tokio::test]
async fn an_order_approved_notification_captures_an_order_the_customer_never_returned_for() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout.clone());
        let event = json!({"id": "WH-APPROVED", "event_type": "CHECKOUT.ORDER.APPROVED",
                           "resource": {"id": order}});
        assert_eq!(
            deliver(&app, event, "verified-fixture").await,
            StatusCode::OK
        );
        assert_eq!(
            checkout
                .status(account(), CheckoutId::from_hex(&id).unwrap())
                .await
                .unwrap()
                .status,
            super::CheckoutStatus::Paid
        );
        assert_eq!(fixture.balance().await, (1, 20_000_000));
        // An unverified notification is refused and captures nothing further.
        let forged = json!({"id": "WH-FORGED", "event_type": "CHECKOUT.ORDER.APPROVED",
                            "resource": {"id": order}});
        assert_eq!(
            deliver(&app, forged, "forged").await,
            StatusCode::BAD_REQUEST
        );
    })
    .await;
}

// Settlement: pending captures, recovery without a cutoff, cancellation, refunds, disputes.

async fn status_of(checkout: &Checkout, id: &str) -> super::CheckoutStatus {
    checkout
        .status(account(), CheckoutId::from_hex(id).unwrap())
        .await
        .unwrap()
        .status
}

/// The browser coming back from PayPal for `order`.
async fn return_for(app: &Router, id: &str, order: &str) -> StatusCode {
    app.clone()
        .oneshot(
            Request::get(format!(
                "/app/api/payments/paypal/return?checkout={id}&token={order}"
            ))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap()
        .status()
}

async fn cancel_for(app: &Router, id: &str) -> StatusCode {
    app.clone()
        .oneshot(
            Request::get(format!("/app/api/payments/paypal/cancel?checkout={id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
}

/// Makes every approval seen so far `age` old, as if the customer had approved that long ago.
async fn backdate(fixture: &Fixture, age: &str) {
    fixture
        .connection()
        .await
        .client
        .execute(
            &format!(
                "UPDATE hosted.paypal_checkout \
                 SET capture_started_at = clock_timestamp() - interval '{age}' \
                 WHERE capture_started_at IS NOT NULL"
            ),
            &[],
        )
        .await
        .unwrap();
}

/// `(charged back in micro-dollars, state)` of the sandbox lot posted for `checkout`.
async fn lot_of(fixture: &Fixture, checkout: &str) -> (i64, String) {
    let row = fixture
        .connection()
        .await
        .client
        .query_one(
            "SELECT coalesce(sum(charged_back_micro_dollars + refunded_micro_dollars),0)::bigint, \
             coalesce(min(state),'none') \
             FROM finance.funding_lot WHERE processor='paypal_sandbox' AND payment_ref=$1",
            &[&checkout],
        )
        .await
        .unwrap();
    (row.get(0), row.get(1))
}

fn refund_event(event: &str, refund: &str, value: &str, status: &str, capture: &str) -> Value {
    json!({"id": event, "event_type": "PAYMENT.CAPTURE.REFUNDED", "resource": {
    "id": refund, "status": status,
    "amount": {"currency_code": "USD", "value": value},
    "links": [
        {
            "rel": "self",
            "href": format!("https://api.sandbox.paypal.com/v2/payments/refunds/{refund}")
        },
        {
            "rel": "up",
            "href": format!("https://api.sandbox.paypal.com/v2/payments/captures/{capture}")
        },
    ]}})
}

fn dispute_event(
    event: &str,
    kind: &str,
    dispute: &str,
    capture: &str,
    outcome: Option<&str>,
) -> Value {
    let mut resource = json!({
        "dispute_id": dispute,
        "dispute_amount": {"currency_code": "USD", "value": "20.00"},
        "disputed_transactions": [{"seller_transaction_id": capture}],
    });
    if let Some(code) = outcome {
        resource["dispute_outcome"] = json!({"outcome_code": code});
        if code == "RESOLVED_WITH_PAYOUT" {
            resource["dispute_outcome"]["amount_refunded"] =
                json!({"currency_code": "USD", "value": "5.00"});
        }
    }
    json!({"id": event, "event_type": format!("CUSTOMER.DISPUTE.{kind}"), "resource": resource})
}

/// A second approved checkout on the same fake gateway.
async fn another_order(
    checkout: &Checkout,
    gateway: &FakeOrders,
    number: u8,
    approve: bool,
) -> (String, String) {
    let created = checkout
        .create(account(), 2000, operation(number), None)
        .await
        .unwrap();
    let order = gateway.order_of(&created.checkout_id);
    if approve {
        gateway.approve(&order);
    }
    (created.checkout_id, order)
}

#[tokio::test]
async fn a_pending_capture_is_a_wait_not_a_failure_and_completes_later() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout.clone());
        gateway.set_capture_status(Some("PENDING"));
        // The customer is not shown a failure for a wait, and nothing is credited yet.
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        assert_eq!(fixture.balance().await, (0, 0));
        assert_eq!(
            status_of(&checkout, &id).await,
            super::CheckoutStatus::Pending
        );
        // PayPal's notification of a still pending capture is retried, not refused.
        let capture = format!("CAP{order}");
        let pending = json!({"id": "WH-pending", "event_type": "PAYMENT.CAPTURE.COMPLETED",
            "resource": {"id": capture, "status": "COMPLETED",
                "amount": {"currency_code": "USD", "value": "20.00"},
                "supplementary_data": {"related_ids": {"order_id": order}}}});
        assert_eq!(
            deliver(&app, pending.clone(), "verified-fixture").await,
            StatusCode::SERVICE_UNAVAILABLE
        );
        // It completes with no age limit: the sweep finishes what was approved a month ago.
        gateway.set_capture_status(None);
        backdate(fixture, "30 days").await;
        assert_eq!(checkout.sweep(10).await, 1);
        assert_eq!(status_of(&checkout, &id).await, super::CheckoutStatus::Paid);
        assert_eq!(fixture.balance().await, (1, 20_000_000));
    })
    .await;
}

#[tokio::test]
async fn an_approved_order_is_captured_by_the_sweep_however_old_the_approval_is() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let operation = CheckoutId::from_hex(&id).unwrap();
        let paypal = checkout.paypal.as_ref().unwrap();
        gateway
            .fail_captures
            .store(2, std::sync::atomic::Ordering::SeqCst);
        assert!(
            paypal
                .complete(operation, &order, &checkout.finance)
                .await
                .is_err()
        );
        // Six hours, then eight days: PayPal still has the order approved, so it is still captured.
        backdate(fixture, "6 hours").await;
        assert_eq!(checkout.sweep(10).await, 1);
        assert_eq!(
            status_of(&checkout, &id).await,
            super::CheckoutStatus::Pending
        );
        backdate(fixture, "8 days").await;
        assert_eq!(checkout.sweep(10).await, 1);
        assert_eq!(status_of(&checkout, &id).await, super::CheckoutStatus::Paid);
        assert_eq!(fixture.balance().await, (1, 20_000_000));
    })
    .await;
}

#[tokio::test]
async fn a_backlog_larger_than_a_pass_drains_in_rotation_and_no_order_is_left_behind() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, first) = fake_orders_checkout(fixture, fake).await;
        let (second, _) = another_order(&checkout, &gateway, 71, true).await;
        let (third, _) = another_order(&checkout, &gateway, 72, true).await;
        let paypal = checkout.paypal.as_ref().unwrap();
        gateway
            .fail_captures
            .store(1000, std::sync::atomic::Ordering::SeqCst);
        for id in [&first, &second, &third] {
            let operation = CheckoutId::from_hex(id).unwrap();
            let order = gateway.order_of(id);
            assert!(
                paypal
                    .complete(operation, &order, &checkout.finance)
                    .await
                    .is_err()
            );
        }
        backdate(fixture, "10 days").await;
        // Stuck orders still rotate: three passes of one order reach all three, none twice.
        for _ in 0..3 {
            assert_eq!(checkout.sweep(1).await, 1);
        }
        let tried: i64 = fixture
            .connection()
            .await
            .client
            .query_one(
                "SELECT count(DISTINCT last_swept_at) FROM hosted.paypal_checkout \
                 WHERE last_swept_at IS NOT NULL",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(tried, 3);
        // Once PayPal answers, a pass takes two and the next takes the one left.
        gateway
            .fail_captures
            .store(0, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(checkout.sweep(2).await, 2);
        assert_eq!(checkout.sweep(2).await, 1);
        assert_eq!(fixture.balance().await, (3, 60_000_000));
    })
    .await;
}

#[tokio::test]
async fn cancellation_is_decided_by_paypals_view_of_the_order_and_never_blocks_payment() {
    with_fixture(async |fixture, fake| {
        // PayPal says the customer approved: the cancel link marks nothing and the payment settles.
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let app = super::router(checkout.clone());
        assert_eq!(cancel_for(&app, &id).await, StatusCode::SEE_OTHER);
        assert_eq!(
            status_of(&checkout, &id).await,
            super::CheckoutStatus::Pending
        );
        assert_eq!(
            return_for(&app, &id, &gateway.only_order()).await,
            StatusCode::SEE_OTHER
        );
        assert_eq!(status_of(&checkout, &id).await, super::CheckoutStatus::Paid);
        // PayPal says the order still awaits approval: cancelled, and a later approval still pays.
        let (late, order) = another_order(&checkout, &gateway, 71, false).await;
        assert_eq!(cancel_for(&app, &late).await, StatusCode::SEE_OTHER);
        assert_eq!(
            status_of(&checkout, &late).await,
            super::CheckoutStatus::Cancelled
        );
        gateway.approve(&order);
        assert_eq!(return_for(&app, &late, &order).await, StatusCode::SEE_OTHER);
        assert_eq!(
            status_of(&checkout, &late).await,
            super::CheckoutStatus::Paid
        );
        // A voided order is closed and leaves the sweep.
        let (voided, order) = another_order(&checkout, &gateway, 72, false).await;
        gateway.void(&order);
        assert_eq!(
            return_for(&app, &voided, &order).await,
            StatusCode::SEE_OTHER
        );
        assert_eq!(
            status_of(&checkout, &voided).await,
            super::CheckoutStatus::Cancelled
        );
        backdate(fixture, "1 hour").await;
        // Only the two paid receipts are asked after (for refunds); the voided order is closed.
        assert_eq!(checkout.sweep(10).await, 2);
    })
    .await;
}

#[tokio::test]
async fn verifier_failures_are_retried_or_refused_by_their_typed_status() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, _) = fake_orders_checkout(fixture, fake).await;
        let app = super::router(checkout.clone());
        let event =
            json!({"id": "WH-verify", "event_type": "PAYMENT.CAPTURE.COMPLETED", "resource": {}});
        for (failure, expected) in [
            (429, StatusCode::SERVICE_UNAVAILABLE),
            (500, StatusCode::SERVICE_UNAVAILABLE),
            (503, StatusCode::SERVICE_UNAVAILABLE),
            (400, StatusCode::SERVICE_UNAVAILABLE),
            (401, StatusCode::SERVICE_UNAVAILABLE),
            (403, StatusCode::SERVICE_UNAVAILABLE),
            (404, StatusCode::SERVICE_UNAVAILABLE),
        ] {
            *gateway.verify_status.lock().unwrap() = Some(failure);
            assert_eq!(
                deliver(&app, event.clone(), "verified-fixture").await,
                expected,
                "{failure}"
            );
        }
        *gateway.verify_status.lock().unwrap() = None;
        assert_eq!(
            deliver(&app, event, "forged").await,
            StatusCode::BAD_REQUEST
        );
    })
    .await;
}

#[tokio::test]
async fn partial_refunds_that_sum_to_the_purchase_take_it_back_exactly_once() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout.clone());
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        let capture = format!("CAP{order}");
        let refund = |event: &str, id: &str, value: &str, status: &str| {
            refund_event(event, id, value, status, &capture)
        };
        assert_eq!(
            deliver(
                &app,
                refund("WH-R1", "R1", "5.00", "COMPLETED"),
                "verified-fixture"
            )
            .await,
            StatusCode::OK
        );
        assert_eq!(lot_of(fixture, &id).await.0, 5_000_000);
        assert_eq!(status_of(&checkout, &id).await, super::CheckoutStatus::Paid);
        // A replay under a new event id, and a refund that has not completed, change nothing.
        for event in [
            refund("WH-R1b", "R1", "5.00", "COMPLETED"),
            refund("WH-R3", "R3", "1.00", "PENDING"),
        ] {
            assert_eq!(
                deliver(&app, event, "verified-fixture").await,
                StatusCode::OK
            );
        }
        assert_eq!(lot_of(fixture, &id).await.0, 5_000_000);
        // The second refund brings the total to the whole purchase.
        assert_eq!(
            deliver(
                &app,
                refund("WH-R2", "R2", "15.00", "COMPLETED"),
                "verified-fixture"
            )
            .await,
            StatusCode::OK
        );
        assert_eq!(lot_of(fixture, &id).await.0, 20_000_000);
        assert_eq!(
            status_of(&checkout, &id).await,
            super::CheckoutStatus::Failed
        );
    })
    .await;
}

#[tokio::test]
async fn a_refund_delivered_before_the_credit_means_the_credit_is_never_posted() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout.clone());
        // PayPal captured the order; our receipt has not learned of it yet.
        super::processor::OrderGateway::capture(&*gateway, &order, &id)
            .await
            .unwrap();
        let capture = format!("CAP{order}");
        assert_eq!(
            deliver(
                &app,
                refund_event("WH-early", "R9", "20.00", "COMPLETED", &capture),
                "verified-fixture"
            )
            .await,
            StatusCode::OK
        );
        assert_eq!(fixture.balance().await, (0, 0));
        // The browser and the completed notification find the checkout already over.
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        assert_eq!(fixture.balance().await, (0, 0));
        assert_eq!(
            status_of(&checkout, &id).await,
            super::CheckoutStatus::Failed
        );
    })
    .await;
}

#[tokio::test]
async fn disputes_hold_then_settle_in_any_order_without_diverging_from_the_ledger() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout.clone());
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        let capture = format!("CAP{order}");
        let send = |event: Value| deliver(&app, event, "verified-fixture");
        assert_eq!(
            send(dispute_event("WH-d1", "CREATED", "PP-D-1", &capture, None)).await,
            StatusCode::OK
        );
        assert_eq!(
            status_of(&checkout, &id).await,
            super::CheckoutStatus::OnHold
        );
        assert_eq!(lot_of(fixture, &id).await, (0, "frozen".to_owned()));
        // An outcome that does not say who keeps the money is refused and the hold stays.
        assert_eq!(
            send(dispute_event(
                "WH-d2",
                "RESOLVED",
                "PP-D-1",
                &capture,
                Some("OUTCOME_NOT_SAID")
            ))
            .await,
            StatusCode::BAD_REQUEST
        );
        // A dispute amount PayPal sends in another currency is refused, never read as the whole
        // purchase.
        let mut foreign = dispute_event("WH-d2b", "CREATED", "PP-D-X", &capture, None);
        foreign["resource"]["dispute_amount"] = json!({"currency_code": "EUR", "value": "20.00"});
        assert_eq!(send(foreign).await, StatusCode::BAD_REQUEST);
        assert_eq!(
            status_of(&checkout, &id).await,
            super::CheckoutStatus::OnHold
        );
        // The seller wins: released, and a replay of the open (new id) never holds it again.
        assert_eq!(
            send(dispute_event(
                "WH-d3",
                "RESOLVED",
                "PP-D-1",
                &capture,
                Some("RESOLVED_SELLER_FAVOUR")
            ))
            .await,
            StatusCode::OK
        );
        assert_eq!(
            send(dispute_event("WH-d4", "CREATED", "PP-D-1", &capture, None)).await,
            StatusCode::OK
        );
        assert_eq!(status_of(&checkout, &id).await, super::CheckoutStatus::Paid);
        assert_eq!(lot_of(fixture, &id).await, (0, "active".to_owned()));
        // A loss delivered before its open writes the purchase off, and the late open changes
        // nothing.
        assert_eq!(
            send(dispute_event(
                "WH-d5",
                "RESOLVED",
                "PP-D-2",
                &capture,
                Some("RESOLVED_BUYER_FAVOUR")
            ))
            .await,
            StatusCode::OK
        );
        assert_eq!(
            send(dispute_event("WH-d6", "CREATED", "PP-D-2", &capture, None)).await,
            StatusCode::OK
        );
        assert_eq!(lot_of(fixture, &id).await.0, 20_000_000);
        assert_eq!(
            status_of(&checkout, &id).await,
            super::CheckoutStatus::Failed
        );
    })
    .await;
}

#[tokio::test]
async fn paypal_recovers_an_interrupted_checkout_and_admits_no_receipt_for_a_proposed_version() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let operation_id = operation(61);
        let first = checkout
            .create(account(), 2000, operation_id, None)
            .await
            .unwrap();
        // The provider's answer was lost: the receipt exists, its page was never stored.
        let mut connection = fixture.connection().await;
        connection
            .client
            .execute(
                "UPDATE hosted.paypal_checkout SET paypal_order_id=NULL, redirect_url=NULL",
                &[],
            )
            .await
            .unwrap();
        super::tests::publish_proposed_version(&mut connection).await;
        let recovered = checkout
            .create(account(), 2000, operation_id, None)
            .await
            .unwrap();
        assert_eq!(recovered.checkout_id, first.checkout_id);
        // A request with no receipt is refused inside the adapter's transaction.
        let refused = checkout.processors[0]
            .create(account(), 2000, operation(62), &checkout.creation_limit)
            .await;
        assert_eq!(refused, Err(PortError::Forbidden));
        let receipts: i64 = connection
            .client
            .query_one(
                "SELECT count(*) FROM hosted.paypal_checkout WHERE request_id=$1",
                &[&&operation(62).as_bytes()[..]],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(receipts, 0);
    })
    .await;
}

#[tokio::test]
async fn an_issued_checkout_replays_after_its_processor_is_no_longer_configured() {
    with_fixture(async |fixture, fake| {
        let both = both_processors(fixture, fake).await;
        let created = both
            .create(account(), 2000, operation(80), Some("stripe"))
            .await
            .unwrap();
        assert!(
            created
                .redirect_url
                .starts_with("https://checkout.stripe.com/")
        );
        // The next deployment runs PayPal alone: the Stripe checkout still replays and reports.
        let paypal_only = fixture.checkout(fake).await;
        assert_eq!(
            paypal_only
                .create(account(), 2000, operation(80), None)
                .await,
            Ok(created.clone())
        );
        assert_eq!(
            paypal_only
                .create(account(), 1000, operation(80), None)
                .await,
            Err(PortError::Forbidden)
        );
        assert_eq!(
            status_of(&paypal_only, &created.checkout_id).await,
            super::CheckoutStatus::Pending
        );
    })
    .await;
}

#[tokio::test]
async fn a_refunded_capture_is_credited_net_and_a_payout_loses_only_what_the_seller_funded() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout.clone());
        // PayPal already reports a $5 refund on the order when the return recovers the capture:
        // the credit is posted net of it, in the same step, never in full.
        gateway.set_capture_status(Some("PARTIALLY_REFUNDED"));
        gateway.add_refund(&order, "RF-1", "5.00");
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        assert_eq!(status_of(&checkout, &id).await, super::CheckoutStatus::Paid);
        assert_eq!(lot_of(fixture, &id).await, (5_000_000, "active".to_owned()));
        let capture = format!("CAP{order}");
        let send = |event: Value| deliver(&app, event, "verified-fixture");
        // A payout out of the seller's own funds loses the amount PayPal names.
        assert_eq!(
            send(dispute_event(
                "WH-p1",
                "RESOLVED",
                "PP-D-P",
                &capture,
                Some("RESOLVED_WITH_PAYOUT")
            ))
            .await,
            StatusCode::OK
        );
        assert_eq!(
            lot_of(fixture, &id).await,
            (10_000_000, "active".to_owned())
        );
        // A payout PayPal funded under seller protection loses the seller nothing.
        gateway.set_seller_protection(Some("ELIGIBLE"));
        assert_eq!(
            send(dispute_event(
                "WH-p2",
                "RESOLVED",
                "PP-D-Q",
                &capture,
                Some("RESOLVED_WITH_PAYOUT")
            ))
            .await,
            StatusCode::OK
        );
        assert_eq!(
            lot_of(fixture, &id).await,
            (10_000_000, "active".to_owned())
        );
        // A split the dispute does not state is refused and the hold stays.
        gateway.set_seller_protection(Some("PARTIALLY_ELIGIBLE"));
        assert_eq!(
            send(dispute_event(
                "WH-p3",
                "RESOLVED",
                "PP-D-R",
                &capture,
                Some("RESOLVED_WITH_PAYOUT")
            ))
            .await,
            StatusCode::BAD_REQUEST
        );
        // A closure with no outcome keeps the money with the seller, and a later resolution of the
        // same dispute is the last word.
        assert_eq!(
            send(dispute_event(
                "WH-p4",
                "RESOLVED",
                "PP-D-S",
                &capture,
                Some("NONE")
            ))
            .await,
            StatusCode::OK
        );
        // `NONE` closes the case without a decision (a replacement case exists): still held.
        assert_eq!(
            lot_of(fixture, &id).await,
            (10_000_000, "frozen".to_owned())
        );
        assert_eq!(
            send(dispute_event(
                "WH-p5",
                "RESOLVED",
                "PP-D-S",
                &capture,
                Some("RESOLVED_BUYER_FAVOUR")
            ))
            .await,
            StatusCode::OK
        );
        // The whole $20 dispute is lost, capped at the $10 the lot still has.
        assert_eq!(
            lot_of(fixture, &id).await,
            (20_000_000, "charged_back".to_owned())
        );
    })
    .await;
}

#[tokio::test]
async fn a_cancellation_that_raced_an_approval_never_hides_the_order_from_the_sweep() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let operation = CheckoutId::from_hex(&id).unwrap();
        let paypal = checkout.paypal.as_ref().unwrap();
        // The approval is seen and its capture fails, leaving the order for the sweep.
        gateway
            .fail_captures
            .store(1, std::sync::atomic::Ordering::SeqCst);
        assert!(
            paypal
                .complete(operation, &order, &checkout.finance)
                .await
                .is_err()
        );
        // A cancellation that read the order before the approval arrives afterwards: it neither
        // marks the receipt cancelled nor clears what the sweep selects by.
        assert!(
            !paypal
                .apply_cancellation(operation, "CREATED")
                .await
                .unwrap()
        );
        assert_eq!(
            status_of(&checkout, &id).await,
            super::CheckoutStatus::Pending
        );
        backdate(fixture, "5 minutes").await;
        assert_eq!(checkout.sweep(10).await, 1);
        assert_eq!(status_of(&checkout, &id).await, super::CheckoutStatus::Paid);
    })
    .await;
}

#[tokio::test]
async fn the_sweep_finds_an_approval_and_a_refund_whose_notifications_never_arrived() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        // The customer approved, but neither the return nor the approval notification came.
        // Age the receipt past the sweep's settling pause.
        fixture
            .connection()
            .await
            .client
            .execute(
                "UPDATE hosted.paypal_checkout \
                 SET created_at = clock_timestamp() - interval '10 minutes'",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(checkout.sweep(10).await, 1);
        assert_eq!(status_of(&checkout, &id).await, super::CheckoutStatus::Paid);
        assert_eq!(fixture.balance().await, (1, 20_000_000));
        // PayPal refunded $5 and the refund notification was lost: the next hourly pass finds it.
        gateway.add_refund(&order, "RF-LOST", "5.00");
        fixture
            .connection()
            .await
            .client
            .execute(
                "UPDATE hosted.paypal_checkout \
                 SET last_swept_at = clock_timestamp() - interval '2 hours'",
                &[],
            )
            .await
            .unwrap();
        backdate(fixture, "10 minutes").await;
        assert_eq!(checkout.sweep(10).await, 1);
        assert_eq!(lot_of(fixture, &id).await.0, 5_000_000);
        // Asking again changes nothing.
        fixture
            .connection()
            .await
            .client
            .execute(
                "UPDATE hosted.paypal_checkout \
                 SET last_swept_at = clock_timestamp() - interval '2 hours'",
                &[],
            )
            .await
            .unwrap();
        backdate(fixture, "10 minutes").await;
        assert_eq!(checkout.sweep(10).await, 1);
        assert_eq!(lot_of(fixture, &id).await.0, 5_000_000);
    })
    .await;
}

#[tokio::test]
async fn a_voided_unapproved_order_is_closed_by_the_sweep_and_leaves_it() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, _) = fake_orders_checkout(fixture, fake).await;
        let (late, order) = another_order(&checkout, &gateway, 73, false).await;
        gateway.void(&order);
        fixture
            .connection()
            .await
            .client
            .execute(
                "UPDATE hosted.paypal_checkout \
                 SET created_at = clock_timestamp() - interval '10 minutes'",
                &[],
            )
            .await
            .unwrap();
        checkout.sweep(10).await;
        assert_eq!(
            status_of(&checkout, &late).await,
            super::CheckoutStatus::Cancelled
        );
        let closed: bool = fixture
            .connection()
            .await
            .client
            .query_one(
                "SELECT closed FROM hosted.paypal_checkout WHERE operation_id=$1",
                &[&&CheckoutId::from_hex(&late).unwrap().as_bytes()[..]],
            )
            .await
            .unwrap()
            .get(0);
        assert!(closed);
    })
    .await;
}

#[tokio::test]
async fn a_credit_whose_receipt_was_never_acknowledged_still_takes_a_later_partial_refund() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout.clone());
        // The ledger posted the purchase, then the host stopped before the receipt's own commit:
        // the receipt still says unpaid.
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        fixture
            .connection()
            .await
            .client
            .execute(
                "UPDATE hosted.paypal_checkout SET paid = false, capture_marker = NULL",
                &[],
            )
            .await
            .unwrap();
        // A $5 refund notification arrives first: it reaches the lot, not the unpaid flag.
        let capture = format!("CAP{order}");
        assert_eq!(
            deliver(
                &app,
                refund_event("WH-crash", "R-CRASH", "5.00", "COMPLETED", &capture),
                "verified-fixture"
            )
            .await,
            StatusCode::OK
        );
        assert_eq!(lot_of(fixture, &id).await.0, 5_000_000);
        // The receipt follows the ledger, and the completion that replays later changes nothing.
        assert_eq!(status_of(&checkout, &id).await, super::CheckoutStatus::Paid);
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        assert_eq!(lot_of(fixture, &id).await.0, 5_000_000);
        assert_eq!(fixture.balance().await, (1, 20_000_000));
    })
    .await;
}

#[tokio::test]
async fn the_customer_chooses_between_the_configured_processors_and_none_is_guessed() {
    use df_account_app::wire::Refusal;
    with_fixture(async |fixture, fake| {
        let both = both_processors(fixture, fake).await;
        let offered: Vec<String> = both
            .offers()
            .methods
            .into_iter()
            .map(|method| method.id)
            .collect();
        assert_eq!(offered, ["stripe", "paypal"]);
        // Two ways to pay and no choice: refused, nothing started.
        assert_eq!(
            both.create(account(), 2000, operation(60), None).await,
            Err(PortError::Refused(Refusal::MethodNotChosen))
        );
        assert_eq!(
            both.create(account(), 2000, operation(60), Some("bank"))
                .await,
            Err(PortError::Refused(Refusal::MethodNotChosen))
        );
        // The chosen processor handles that checkout.
        let card = both
            .create(account(), 2000, operation(61), Some("stripe"))
            .await
            .unwrap();
        assert!(
            card.redirect_url
                .starts_with("https://checkout.stripe.com/")
        );
        let paypal = both
            .create(account(), 2000, operation(62), Some("paypal"))
            .await
            .unwrap();
        assert!(paypal.redirect_url.contains("paypal.com"));
        // A replay of an issued checkout needs no choice and keeps its processor.
        assert_eq!(
            both.create(account(), 2000, operation(62), None).await,
            Ok(paypal.clone())
        );
        assert_eq!(
            both.create(account(), 2000, operation(62), Some("stripe"))
                .await,
            Ok(paypal)
        );
    })
    .await;
}

#[tokio::test]
async fn with_no_processor_configured_checkout_offers_nothing_and_refuses_to_create() {
    with_fixture(async |fixture, fake| {
        let initial = fixture.checkout(fake).await;
        let none = Checkout::configured(
            Profile::Demo,
            fixture.connection().await,
            initial.finance.clone(),
            None,
            ORIGIN,
            policy(),
        )
        .await
        .unwrap();
        assert!(none.offers().methods.is_empty());
        assert_eq!(
            none.create(account(), 2000, operation(63), None).await,
            Err(PortError::Unavailable)
        );
        let app = super::router(none);
        for request in [
            Request::post("/app/api/payments/stripe/webhook")
                .body(Body::from("{}"))
                .unwrap(),
            Request::post("/app/api/payments/paypal/webhook")
                .body(Body::from("{}"))
                .unwrap(),
            Request::get(format!(
                "/app/api/payments/paypal/return?checkout={}&token=O1",
                "aa".repeat(16)
            ))
            .body(Body::empty())
            .unwrap(),
        ] {
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        }
    })
    .await;
}

#[tokio::test]
async fn a_verifier_verdict_that_is_not_a_verdict_is_retried_and_only_failure_is_a_forgery() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let app = super::router(checkout);
        let event = json!({"id": "WH-odd", "event_type": "UNHANDLED.FIXTURE", "resource": {}});
        assert_eq!(
            deliver(&app, event.clone(), "odd-verdict").await,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            deliver(&app, event.clone(), "forged").await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            deliver(&app, event, "verified-fixture").await,
            StatusCode::OK
        );
    })
    .await;
}

#[tokio::test]
async fn a_refunded_capture_with_no_refund_list_is_never_credited_as_if_nothing_was_refunded() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout.clone());
        // PARTIALLY_REFUNDED with no refunds listed: the amount is not stated, so nothing posts.
        gateway.set_capture_status(Some("PARTIALLY_REFUNDED"));
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        assert_eq!(fixture.balance().await, (0, 0));
        assert_eq!(
            status_of(&checkout, &id).await,
            super::CheckoutStatus::Pending
        );
        // REFUNDED with no refunds listed was refunded in whole: the lot is never spendable.
        gateway.set_capture_status(Some("REFUNDED"));
        backdate(fixture, "5 minutes").await;
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        assert_eq!(
            lot_of(fixture, &id).await,
            (20_000_000, "active".to_owned())
        );
        assert_eq!(
            status_of(&checkout, &id).await,
            super::CheckoutStatus::Failed
        );
    })
    .await;
}

#[tokio::test]
async fn a_completion_replayed_for_a_paid_receipt_applies_a_refund_seen_since() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout.clone());
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        assert_eq!(fixture.balance().await, (1, 20_000_000));
        // PayPal now reports a $5 refund on the order; the completion is replayed.
        gateway.add_refund(&order, "RF-LATE", "5.00");
        let capture = format!("CAP{order}");
        let completed = json!({"id": "WH-replay", "event_type": "PAYMENT.CAPTURE.COMPLETED",
            "resource": {"id": capture, "status": "COMPLETED",
                "amount": {"currency_code": "USD", "value": "20.00"},
                "supplementary_data": {"related_ids": {"order_id": order}}}});
        assert_eq!(
            deliver(&app, completed, "verified-fixture").await,
            StatusCode::OK
        );
        assert_eq!(lot_of(fixture, &id).await.0, 5_000_000);
    })
    .await;
}

#[tokio::test]
async fn a_disputes_principal_is_the_disputed_amount_not_the_transactions_gross() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout.clone());
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        let capture = format!("CAP{order}");
        let mut event = dispute_event(
            "WH-gross",
            "RESOLVED",
            "PP-D-GROSS",
            &capture,
            Some("RESOLVED_BUYER_FAVOUR"),
        );
        event["resource"]["dispute_amount"] = json!({"currency_code": "USD", "value": "5.00"});
        event["resource"]["disputed_transactions"][0]["gross_amount"] =
            json!({"currency_code": "USD", "value": "20.00"});
        assert_eq!(
            deliver(&app, event, "verified-fixture").await,
            StatusCode::OK
        );
        assert_eq!(lot_of(fixture, &id).await, (5_000_000, "active".to_owned()));
    })
    .await;
}

#[tokio::test]
async fn corrected_paypal_outcome_restores_credit_and_revised_loss_adjusts_difference() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout.clone());
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        let capture = format!("CAP{order}");
        let resolve = |event: &str, amount: &str, code: &str| {
            let mut event = dispute_event(event, "RESOLVED", "PP-D-FIX", &capture, Some(code));
            event["resource"]["dispute_amount"] = json!({"currency_code": "USD", "value": amount});
            deliver(&app, event, "verified-fixture")
        };
        assert_eq!(
            resolve("WH-f1", "10.00", "RESOLVED_BUYER_FAVOUR").await,
            StatusCode::OK
        );
        assert_eq!(lot_of(fixture, &id).await.0, 10_000_000);
        // The loss is revised down to $4, then up to $6, then the dispute is decided for the
        // seller.
        assert_eq!(
            resolve("WH-f2", "4.00", "RESOLVED_BUYER_FAVOUR").await,
            StatusCode::OK
        );
        assert_eq!(lot_of(fixture, &id).await.0, 4_000_000);
        assert_eq!(
            resolve("WH-f3", "6.00", "RESOLVED_BUYER_FAVOUR").await,
            StatusCode::OK
        );
        assert_eq!(lot_of(fixture, &id).await.0, 6_000_000);
        assert_eq!(
            resolve("WH-f4", "6.00", "RESOLVED_SELLER_FAVOUR").await,
            StatusCode::OK
        );
        assert_eq!(lot_of(fixture, &id).await, (0, "active".to_owned()));
        assert_eq!(status_of(&checkout, &id).await, super::CheckoutStatus::Paid);
    })
    .await;
}

#[tokio::test]
async fn an_open_disputes_revised_amount_moves_the_hold_with_it() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout.clone());
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        let capture = format!("CAP{order}");
        for (event, amount, expected) in
            [("WH-o1", "5.00", 5_000_000), ("WH-o2", "8.00", 8_000_000)]
        {
            let mut open = dispute_event(event, "CREATED", "PP-D-OPEN", &capture, None);
            open["resource"]["dispute_amount"] = json!({"currency_code": "USD", "value": amount});
            assert_eq!(
                deliver(&app, open, "verified-fixture").await,
                StatusCode::OK
            );
            assert_eq!(held_micro(fixture).await, expected);
        }
    })
    .await;
}

/// What the ledger's one open dispute (the hold) is for.
async fn held_micro(fixture: &Fixture) -> i64 {
    fixture
        .connection()
        .await
        .client
        .query_one(
            "SELECT disputed_micro_dollars::bigint FROM finance.dispute WHERE status = 'open'",
            &[],
        )
        .await
        .unwrap()
        .get::<_, i64>(0)
}

/// A dispute event as PayPal stamps it: created at `opened`, last changed at `changed`.
fn timed_dispute(
    event: &str,
    kind: &str,
    dispute: &str,
    capture: &str,
    outcome: Option<&str>,
    amount: &str,
    times: (&str, &str),
) -> Value {
    let (opened, changed) = times;
    let mut event = dispute_event(event, kind, dispute, capture, outcome);
    event["resource"]["dispute_amount"] = json!({"currency_code": "USD", "value": amount});
    event["resource"]["create_time"] = json!(opened);
    event["resource"]["update_time"] = json!(changed);
    event
}

#[tokio::test]
async fn an_older_or_replayed_paypal_delivery_never_overwrites_a_newer_outcome() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout.clone());
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        let capture = format!("CAP{order}");
        let send = |event: Value| deliver(&app, event, "verified-fixture");
        let opened = "2026-11-01T10:00:00Z";
        // Lost at 10:30, then decided for the seller at 11:00: the later one stands.
        assert_eq!(
            send(timed_dispute(
                "WH-t1",
                "RESOLVED",
                "PP-D-T",
                &capture,
                Some("RESOLVED_BUYER_FAVOUR"),
                "5.00",
                (opened, "2026-11-01T10:30:00Z"),
            ))
            .await,
            StatusCode::OK
        );
        assert_eq!(lot_of(fixture, &id).await.0, 5_000_000);
        assert_eq!(
            send(timed_dispute(
                "WH-t2",
                "RESOLVED",
                "PP-D-T",
                &capture,
                Some("RESOLVED_SELLER_FAVOUR"),
                "5.00",
                (opened, "2026-11-01T11:00:00Z"),
            ))
            .await,
            StatusCode::OK
        );
        assert_eq!(lot_of(fixture, &id).await.0, 0);
        // The earlier loss delivered again, and an older creation: neither undoes the newer
        // outcome.
        assert_eq!(
            send(timed_dispute(
                "WH-t3",
                "RESOLVED",
                "PP-D-T",
                &capture,
                Some("RESOLVED_BUYER_FAVOUR"),
                "5.00",
                (opened, "2026-11-01T10:30:00Z"),
            ))
            .await,
            StatusCode::OK
        );
        assert_eq!(
            send(timed_dispute(
                "WH-t4",
                "CREATED",
                "PP-D-T",
                &capture,
                None,
                "5.00",
                (opened, opened),
            ))
            .await,
            StatusCode::OK
        );
        assert_eq!(lot_of(fixture, &id).await, (0, "active".to_owned()));
        // `NONE` closes the case without a decision (a replacement case exists): still held.
        assert_eq!(
            send(timed_dispute(
                "WH-t5",
                "RESOLVED",
                "PP-D-N",
                &capture,
                Some("NONE"),
                "5.00",
                (opened, "2026-11-02T10:00:00Z"),
            ))
            .await,
            StatusCode::OK
        );
        assert_eq!(
            status_of(&checkout, &id).await,
            super::CheckoutStatus::OnHold
        );
    })
    .await;
}

#[tokio::test]
async fn a_case_replaced_without_a_decision_holds_only_until_its_replacement_decides() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout.clone());
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        let capture = format!("CAP{order}");
        let send = |event: Value| deliver(&app, event, "verified-fixture");
        let (first, second) = ("2026-11-01T10:00:00Z", "2026-11-02T10:00:00Z");
        // The first case closes without a decision: until its replacement is recorded it holds.
        for (event, outcome, changed) in [("WH-r1", None, first), ("WH-r2", Some("NONE"), second)] {
            let kind = if outcome.is_some() {
                "RESOLVED"
            } else {
                "CREATED"
            };
            let delivery = timed_dispute(
                event,
                kind,
                "PP-D-OLD",
                &capture,
                outcome,
                "5.00",
                (first, changed),
            );
            assert_eq!(send(delivery).await, StatusCode::OK);
        }
        assert_eq!(
            status_of(&checkout, &id).await,
            super::CheckoutStatus::OnHold
        );
        // The replacement holds in its place and is decided for the seller: nothing stays held.
        let replacement = timed_dispute(
            "WH-r3",
            "CREATED",
            "PP-D-NEW",
            &capture,
            None,
            "5.00",
            (second, second),
        );
        assert_eq!(send(replacement).await, StatusCode::OK);
        assert_eq!(
            status_of(&checkout, &id).await,
            super::CheckoutStatus::OnHold
        );
        let decided = timed_dispute(
            "WH-r4",
            "RESOLVED",
            "PP-D-NEW",
            &capture,
            Some("RESOLVED_SELLER_FAVOUR"),
            "5.00",
            (second, "2026-11-03T10:00:00Z"),
        );
        assert_eq!(send(decided).await, StatusCode::OK);
        assert_eq!(status_of(&checkout, &id).await, super::CheckoutStatus::Paid);
        assert_eq!(lot_of(fixture, &id).await, (0, "active".to_owned()));
    })
    .await;
}

#[tokio::test]
async fn a_refund_that_resolves_a_dispute_is_one_debit_not_two() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout.clone());
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        let capture = format!("CAP{order}");
        // A $5 dispute opened at 10:00; the merchant refunds $5 at 10:20 to resolve it; the case
        // closes at 10:30 in the buyer's favour for the same $5.
        assert_eq!(
            deliver(
                &app,
                timed_dispute(
                    "WH-o1",
                    "CREATED",
                    "PP-D-O",
                    &capture,
                    None,
                    "5.00",
                    ("2026-11-01T10:00:00Z", "2026-11-01T10:00:00Z"),
                ),
                "verified-fixture"
            )
            .await,
            StatusCode::OK
        );
        let mut refund = refund_event("WH-o2", "RF-O", "5.00", "COMPLETED", &capture);
        refund["resource"]["create_time"] = json!("2026-11-01T10:20:00Z");
        assert_eq!(
            deliver(&app, refund, "verified-fixture").await,
            StatusCode::OK
        );
        assert_eq!(
            deliver(
                &app,
                timed_dispute(
                    "WH-o3",
                    "RESOLVED",
                    "PP-D-O",
                    &capture,
                    Some("RESOLVED_BUYER_FAVOUR"),
                    "5.00",
                    ("2026-11-01T10:00:00Z", "2026-11-01T10:30:00Z"),
                ),
                "verified-fixture"
            )
            .await,
            StatusCode::OK
        );
        assert_eq!(lot_of(fixture, &id).await, (5_000_000, "active".to_owned()));
        // A refund made before the dispute was opened is other money: both are debited.
        let mut earlier = refund_event("WH-o4", "RF-EARLY", "3.00", "COMPLETED", &capture);
        earlier["resource"]["create_time"] = json!("2026-10-01T10:00:00Z");
        assert_eq!(
            deliver(&app, earlier, "verified-fixture").await,
            StatusCode::OK
        );
        assert_eq!(lot_of(fixture, &id).await.0, 8_000_000);
    })
    .await;
}

#[tokio::test]
async fn a_paid_return_reads_the_order_and_applies_a_refund_made_since() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout.clone());
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        assert_eq!(lot_of(fixture, &id).await.0, 0);
        gateway.add_refund(&order, "RF-SINCE", "4.00");
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        assert_eq!(lot_of(fixture, &id).await.0, 4_000_000);
    })
    .await;
}

#[tokio::test]
async fn cancelled_but_capturable_paypal_order_still_counts_against_balance_cap() {
    with_fixture(async |fixture, fake| {
        let initial = fixture.checkout(fake).await;
        let gateway = Arc::new(FakeOrders::default());
        let checkout = Checkout::configured(
            Profile::Demo,
            fixture.connection().await,
            initial.finance.clone(),
            None,
            ORIGIN,
            policy(),
        )
        .await
        .unwrap()
        .with_paypal_gateway(fixture.connection().await, gateway.clone());
        let app = super::router(checkout.clone());

        // Create a $490.00 PayPal checkout (under the $500.00 pilot cap).
        let first = checkout
            .create(account(), 49_000, operation(91), None)
            .await
            .unwrap();
        let first_order = gateway.only_order();

        // Hit the cancel link while PayPal still reports the order unapproved (CREATED):
        // status becomes 'cancelled', but closed=false so the order can still be captured later.
        assert_eq!(
            cancel_for(&app, &first.checkout_id).await,
            StatusCode::SEE_OTHER
        );
        assert_eq!(
            status_of(&checkout, &first.checkout_id).await,
            super::CheckoutStatus::Cancelled
        );

        // Creating another $15.00 checkout must STILL be refused ($490 + $15 = $505 > $500).
        assert_eq!(
            checkout.create(account(), 1_500, operation(92), None).await,
            Err(PortError::Refused(
                df_account_app::wire::Refusal::AmountOutOfRange
            ))
        );

        // Once PayPal actually voids the order and cancel closes it (closed=true,
        // replayable=false), the $490 slot is freed and a new $15.00 checkout is admitted.
        gateway.void(&first_order);
        assert_eq!(
            cancel_for(&app, &first.checkout_id).await,
            StatusCode::SEE_OTHER
        );
        checkout
            .create(account(), 1_500, operation(93), None)
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test]
async fn paypal_webhook_rejects_stale_time_and_foreign_cert_url_before_outbound_verify() {
    use std::sync::atomic::Ordering;

    with_fixture(async |fixture, fake| {
        let (checkout, gateway, _id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout);
        let event = json!({
            "id": "WH-HARDEN-1",
            "event_type": "CHECKOUT.ORDER.APPROVED",
            "resource": {"id": order},
        });
        let now_s = df_customer::Clock::now_ms(&df_customer::SystemClock) / 1000;
        let stale_time = format_rfc3339_utc(now_s.saturating_sub(360));
        let fresh_time = format_rfc3339_utc(now_s);

        // Stale paypal-transmission-time (> 300s old) is rejected with 400 and 0 verify calls.
        let stale = app
            .clone()
            .oneshot(
                Request::post("/app/api/payments/paypal/webhook")
                    .header("content-type", "application/json")
                    .header("paypal-auth-algo", "SHA256withRSA")
                    .header(
                        "paypal-cert-url",
                        "https://api.sandbox.paypal.com/cert/fake",
                    )
                    .header("paypal-transmission-id", "tx-stale")
                    .header("paypal-transmission-time", stale_time)
                    .header("paypal-transmission-sig", "verified-fixture")
                    .body(Body::from(event.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stale.status(), StatusCode::BAD_REQUEST);
        assert_eq!(gateway.verify_calls.load(Ordering::SeqCst), 0);

        // Foreign paypal-cert-url is rejected with 400 and 0 verify calls.
        let foreign = app
            .clone()
            .oneshot(
                Request::post("/app/api/payments/paypal/webhook")
                    .header("content-type", "application/json")
                    .header("paypal-auth-algo", "SHA256withRSA")
                    .header("paypal-cert-url", "https://attacker.example/cert/fake")
                    .header("paypal-transmission-id", "tx-foreign")
                    .header("paypal-transmission-time", fresh_time)
                    .header("paypal-transmission-sig", "verified-fixture")
                    .body(Body::from(event.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(foreign.status(), StatusCode::BAD_REQUEST);
        assert_eq!(gateway.verify_calls.load(Ordering::SeqCst), 0);
    })
    .await;
}

#[tokio::test]
async fn replayed_order_approved_event_is_deduplicated_without_repeating_outbound_calls() {
    use std::sync::atomic::Ordering;

    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let order = gateway.only_order();
        let app = super::router(checkout.clone());
        let event = json!({
            "id": "WH-APPROVED-DEDUP",
            "event_type": "CHECKOUT.ORDER.APPROVED",
            "resource": {"id": order},
        });
        assert_eq!(
            deliver(&app, event.clone(), "verified-fixture").await,
            StatusCode::OK
        );
        assert_eq!(status_of(&checkout, &id).await, super::CheckoutStatus::Paid);
        let captures_after_first = gateway.capture_calls.load(Ordering::SeqCst);
        let inspects_after_first = gateway.inspect_calls.load(Ordering::SeqCst);
        assert!(captures_after_first > 0);

        // Replaying the identical CHECKOUT.ORDER.APPROVED event id must not trigger any further
        // capture or inspect calls.
        assert_eq!(
            deliver(&app, event, "verified-fixture").await,
            StatusCode::OK
        );
        assert_eq!(
            gateway.capture_calls.load(Ordering::SeqCst),
            captures_after_first
        );
        assert_eq!(
            gateway.inspect_calls.load(Ordering::SeqCst),
            inspects_after_first
        );
    })
    .await;
}

#[tokio::test]
async fn paypal_cancel_route_rate_limits_repeated_requests() {
    with_fixture(async |fixture, fake| {
        let (checkout, _gateway, id) = fake_orders_checkout(fixture, fake).await;
        let app = super::router(checkout);
        let mut saw_429 = false;
        for _ in 0..25 {
            if cancel_for(&app, &id).await == StatusCode::TOO_MANY_REQUESTS {
                saw_429 = true;
                break;
            }
        }
        assert!(saw_429, "expected cancel route to return 429 on flood");
    })
    .await;
}

#[tokio::test]
async fn balance_cap_collision_at_paypal_settlement_acknowledges_200_and_flags_on_hold() {
    with_fixture(async |fixture, fake| {
        let initial = fixture.checkout(fake).await;
        let gateway = Arc::new(FakeOrders::default());
        let checkout = Checkout::configured(
            Profile::Demo,
            fixture.connection().await,
            initial.finance.clone(),
            None,
            ORIGIN,
            policy(),
        )
        .await
        .unwrap()
        .with_paypal_gateway(fixture.connection().await, gateway.clone());
        let app = super::router(checkout.clone());

        // Start a $20 PayPal checkout while balance is $0, then push balance to $490 before
        // capture settlement arrives (simulating an external credit race).
        let created = checkout
            .create(account(), 2_000, operation(94), None)
            .await
            .unwrap();
        let order = gateway.only_order();
        gateway.approve(&order);

        checkout
            .finance
            .paypal_purchase(
                account(),
                49_000,
                "seed_490",
                true,
                &crate::finance::Facts::default(),
            )
            .await
            .unwrap();

        let event = json!({
            "id": "WH-CAP-COLLISION",
            "event_type": "CHECKOUT.ORDER.APPROVED",
            "resource": {"id": order},
        });
        // Webhook must return terminal 200 OK (not 503 retry storm), grant no excess credit,
        // and mark the checkout closed + on_hold for operator remediation.
        assert_eq!(
            deliver(&app, event.clone(), "verified-fixture").await,
            StatusCode::OK
        );
        assert_eq!(fixture.balance().await, (1, 490_000_000));
        let captures_after_collision = gateway
            .capture_calls
            .load(std::sync::atomic::Ordering::SeqCst);
        let inspects_after_collision = gateway
            .inspect_calls
            .load(std::sync::atomic::Ordering::SeqCst);
        // Replaying the terminal BalanceCapExceeded CHECKOUT.ORDER.APPROVED event must deduplicate
        // without triggering redundant outbound PayPal capture or inspect calls.
        assert_eq!(
            deliver(&app, event, "verified-fixture").await,
            StatusCode::OK
        );
        assert_eq!(
            gateway
                .capture_calls
                .load(std::sync::atomic::Ordering::SeqCst),
            captures_after_collision
        );
        assert_eq!(
            gateway
                .inspect_calls
                .load(std::sync::atomic::Ordering::SeqCst),
            inspects_after_collision
        );
        let op = CheckoutId::from_hex(&created.checkout_id).unwrap();
        let row = fixture
            .connection()
            .await
            .client
            .query_one(
                "SELECT paid, closed, on_hold, status FROM hosted.paypal_checkout \
                 WHERE operation_id=$1",
                &[&&op.as_bytes()[..]],
            )
            .await
            .unwrap();
        assert!(!row.get::<_, bool>(0));
        assert!(row.get::<_, bool>(1));
        assert!(row.get::<_, bool>(2));
        assert_eq!(row.get::<_, String>(3), "on_hold");
        assert_eq!(
            checkout.status(account(), op).await.unwrap().status,
            super::CheckoutStatus::OnHold
        );
    })
    .await;
}

#[tokio::test]
async fn paypal_capture_completed_balance_cap_collision_deduplicates_replays() {
    use std::sync::atomic::Ordering;

    with_fixture(async |fixture, fake| {
        let initial = fixture.checkout(fake).await;
        let gateway = Arc::new(FakeOrders::default());
        let checkout = Checkout::configured(
            Profile::Demo,
            fixture.connection().await,
            initial.finance.clone(),
            None,
            ORIGIN,
            policy(),
        )
        .await
        .unwrap()
        .with_paypal_gateway(fixture.connection().await, gateway.clone());
        let app = super::router(checkout.clone());

        let created = checkout
            .create(account(), 2_000, operation(96), None)
            .await
            .unwrap();
        let order = gateway.only_order();
        {
            let mut orders = gateway.orders.lock().unwrap();
            orders[0].approved = true;
            orders[0].capture = Some(format!("CAP{order}"));
        }
        checkout
            .finance
            .paypal_purchase(
                account(),
                49_000,
                "seed_490_completed",
                true,
                &crate::finance::Facts::default(),
            )
            .await
            .unwrap();

        let event = json!({
            "id": "WH-CAP-COMPLETED-DEDUP",
            "event_type": "PAYMENT.CAPTURE.COMPLETED",
            "resource": {
                "id": format!("CAP{order}"),
                "status": "COMPLETED",
                "amount": {"currency_code": "USD", "value": "20.00"},
                "supplementary_data": {"related_ids": {"order_id": order}},
            },
        });
        assert_eq!(
            deliver(&app, event.clone(), "verified-fixture").await,
            StatusCode::OK
        );
        let inspects_after_first = gateway.inspect_calls.load(Ordering::SeqCst);
        assert!(inspects_after_first > 0);

        // Replaying the same PAYMENT.CAPTURE.COMPLETED event must deduplicate before `inspect`.
        assert_eq!(
            deliver(&app, event, "verified-fixture").await,
            StatusCode::OK
        );
        assert_eq!(
            gateway.inspect_calls.load(Ordering::SeqCst),
            inspects_after_first
        );
        let op = CheckoutId::from_hex(&created.checkout_id).unwrap();
        assert_eq!(
            checkout.status(account(), op).await.unwrap().status,
            super::CheckoutStatus::OnHold
        );
    })
    .await;
}

#[tokio::test]
async fn sweep_closes_expired_unissued_and_abandoned_or_404_orders_and_settles_old_approved() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, approved_old_id) = fake_orders_checkout(fixture, fake).await;
        let (expired_unapproved_id, _expired_order) =
            another_order(&checkout, &gateway, 97, false).await;
        let (missing_404_id, missing_404_order) =
            another_order(&checkout, &gateway, 98, false).await;
        gateway.remove(&missing_404_order);

        let conn = fixture.connection().await;
        // Insert an unissued PayPal checkout older than the 5-hour idempotency window.
        let unissued_op = [99_u8; 16];
        conn.client
            .execute(
                "INSERT INTO hosted.paypal_checkout(\
                 operation_id,account_id,request_id,amount_cents,currency,is_test_mode,created_at\
                 ) VALUES($1,$2,$3,50000,'USD',true,clock_timestamp() - interval '6 hours')",
                &[
                    &&unissued_op[..],
                    &&account().as_bytes()[..],
                    &&[99_u8; 16][..],
                ],
            )
            .await
            .unwrap();
        // Backdate issued orders beyond 24 hours: the unapproved ones must close, while the
        // approved one must still capture and credit.
        conn.client
            .execute(
                "UPDATE hosted.paypal_checkout \
                 SET created_at = clock_timestamp() - interval '26 hours' \
                 WHERE paypal_order_id IS NOT NULL",
                &[],
            )
            .await
            .unwrap();

        assert!(checkout.sweep(10).await >= 4);

        for closed_op in [
            unissued_op,
            *CheckoutId::from_hex(&expired_unapproved_id)
                .unwrap()
                .as_bytes(),
            *CheckoutId::from_hex(&missing_404_id).unwrap().as_bytes(),
        ] {
            let row = conn
                .client
                .query_one(
                    "SELECT closed, replayable FROM hosted.paypal_checkout WHERE operation_id=$1",
                    &[&&closed_op[..]],
                )
                .await
                .unwrap();
            assert!(
                row.get::<_, bool>(0),
                "expected expired/404 row to be closed"
            );
            assert!(
                !row.get::<_, bool>(1),
                "expected expired/404 row to release replayable balance-cap exposure"
            );
        }
        assert_eq!(
            status_of(&checkout, &approved_old_id).await,
            super::CheckoutStatus::Paid
        );
        assert_eq!(fixture.balance().await, (1, 20_000_000));

        // Unissued Stripe receipts past the 23-hour idempotency window are also expired by sweep.
        let both = both_processors(fixture, fake).await;
        let stripe_unissued_op = [100_u8; 16];
        conn.client
            .execute(
                "INSERT INTO hosted.stripe_checkout(\
                 operation_id,account_id,request_id,amount_cents,currency,is_test_mode,created_at\
                 ) VALUES($1,$2,$3,50000,'usd',true,clock_timestamp() - interval '24 hours')",
                &[
                    &&stripe_unissued_op[..],
                    &&account().as_bytes()[..],
                    &&[100_u8; 16][..],
                ],
            )
            .await
            .unwrap();
        assert!(both.sweep(10).await >= 1);
        let stripe_row = conn
            .client
            .query_one(
                "SELECT expired, replayable FROM hosted.stripe_checkout WHERE operation_id=$1",
                &[&&stripe_unissued_op[..]],
            )
            .await
            .unwrap();
        assert!(stripe_row.get::<_, bool>(0));
        assert!(!stripe_row.get::<_, bool>(1));
    })
    .await;
}

#[tokio::test]
async fn paypal_return_does_not_stamp_unapproved_order_and_paid_return_skips_inspect() {
    with_fixture(async |fixture, fake| {
        let (checkout, gateway, id) = fake_orders_checkout(fixture, fake).await;
        let (unapproved_id, unapproved_order) = another_order(&checkout, &gateway, 95, false).await;
        let app = super::router(checkout.clone());

        // Visiting /return for an unapproved order must NOT stamp capture_started_at.
        assert_eq!(
            return_for(&app, &unapproved_id, &unapproved_order).await,
            StatusCode::SEE_OTHER
        );
        let unapproved_op = CheckoutId::from_hex(&unapproved_id).unwrap();
        let started: bool = fixture
            .connection()
            .await
            .client
            .query_one(
                "SELECT capture_started_at IS NOT NULL FROM hosted.paypal_checkout \
                 WHERE operation_id=$1",
                &[&&unapproved_op.as_bytes()[..]],
            )
            .await
            .unwrap()
            .get(0);
        assert!(
            !started,
            "unapproved order visit on /return must not stamp capture_started_at"
        );

        // Complete an approved order via /return, then replay /return on the already-paid receipt:
        // it must return immediately without outbound inspect or capture calls.
        let order = gateway.order_of(&id);
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        assert_eq!(status_of(&checkout, &id).await, super::CheckoutStatus::Paid);
        let inspects_before = gateway
            .inspect_calls
            .load(std::sync::atomic::Ordering::SeqCst);
        let captures_before = gateway
            .capture_calls
            .load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(return_for(&app, &id, &order).await, StatusCode::SEE_OTHER);
        assert_eq!(
            gateway
                .inspect_calls
                .load(std::sync::atomic::Ordering::SeqCst),
            inspects_before
        );
        assert_eq!(
            gateway
                .capture_calls
                .load(std::sync::atomic::Ordering::SeqCst),
            captures_before
        );
    })
    .await;
}
