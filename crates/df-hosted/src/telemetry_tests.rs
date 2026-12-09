use std::sync::{Arc, Mutex};

use axum::{
    Extension, Router,
    http::{Request, StatusCode},
    middleware::from_fn_with_state,
    routing::{any, get, post},
};
use http_body_util::BodyExt;
use tower::ServiceExt;

use df_observe::{
    Durability, IngestReceipt, PendingReceipt, Signal, TelemetryError, TelemetryIngress,
};

use super::*;
const TRACE: &str = "11111111111111111111111111111111";
const TRACEPARENT: &str = "00-11111111111111111111111111111111-2222222222222222-01";

#[derive(Debug, Default)]
struct Collected {
    bytes: Mutex<Vec<Vec<u8>>>,
}
impl TelemetryIngress for Collected {
    fn submit(&self, _signal: Signal, bytes: &[u8]) -> Result<PendingReceipt, TelemetryError> {
        self.bytes.lock().unwrap().push(bytes.to_vec());
        let (sender, receipt) = PendingReceipt::channel();
        sender
            .send(Ok(IngestReceipt {
                durability: Durability::Committed,
                spool_position: 1,
                committed_watermark: 1,
                records: 1,
            }))
            .unwrap();
        Ok(receipt)
    }
}
#[derive(Debug)]
struct Failing;
impl TelemetryIngress for Failing {
    fn submit(&self, _signal: Signal, _bytes: &[u8]) -> Result<PendingReceipt, TelemetryError> {
        Err(TelemetryError::Capacity)
    }
}
#[derive(Debug, Default)]
struct Delayed {
    replies: Mutex<Vec<std::sync::mpsc::Sender<Result<IngestReceipt, TelemetryError>>>>,
}
impl TelemetryIngress for Delayed {
    fn submit(&self, _signal: Signal, _bytes: &[u8]) -> Result<PendingReceipt, TelemetryError> {
        let (sender, receipt) = PendingReceipt::channel();
        self.replies.lock().unwrap().push(sender);
        Ok(receipt)
    }
}
fn pipeline(ingress: Arc<dyn TelemetryIngress>) -> Arc<HostedTelemetry> {
    df_observe::install_audit_sink(forward_audit);
    Arc::new(HostedTelemetry::from_ingress(ingress).unwrap())
}
async fn echo(Extension(id): Extension<CorrelationId>) -> String {
    id.0
}
fn app(telemetry: Arc<HostedTelemetry>) -> Router {
    Router::new()
        .route("/app/items/{id}", get(echo))
        .route(
            "/app/api/payments/stripe/webhook",
            post(|| async { StatusCode::OK }),
        )
        .route("/method", any(|| async { StatusCode::NO_CONTENT }))
        .layer(from_fn_with_state(telemetry, observe))
}
fn contains(bytes: &[u8], text: &str) -> bool {
    bytes
        .windows(text.len())
        .any(|window| window == text.as_bytes())
}
async fn body(response: Response) -> String {
    String::from_utf8(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap()
}
fn request(uri: &str) -> Request<axum::body::Body> {
    Request::get(uri).body(axum::body::Body::empty()).unwrap()
}
struct Root(std::path::PathBuf);
impl Root {
    fn new() -> Self {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("artifacts/tmp/agents/OBSEXPORT/data");
        std::fs::create_dir_all(&base).unwrap();
        Self(base.join(format!(
            "fixture-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        )))
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        if self.0.exists() {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

#[tokio::test]
async fn correlation_propagates_request_response_and_malformed_input_is_never_echoed() {
    let telemetry = pipeline(Arc::new(Collected::default()));
    let router = app(telemetry);
    let response = router
        .clone()
        .oneshot(
            Request::get("/app/items/abc")
                .header("traceparent", TRACEPARENT)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.headers()["x-correlation-id"], TRACE);
    assert!(
        response.headers()["traceparent"]
            .to_str()
            .unwrap()
            .starts_with(&format!("00-{TRACE}-"))
    );
    assert_eq!(body(response).await, TRACE);
    for malformed in [
        "secret@example.com",
        "00-00000000000000000000000000000000-2222222222222222-01",
        "00-11111111111111111111111111111111-0000000000000000-01",
    ] {
        let response = router
            .clone()
            .oneshot(
                Request::get("/app/items/abc")
                    .header("traceparent", malformed)
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let generated = response.headers()["x-correlation-id"]
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(generated.len(), 32);
        assert_ne!(generated, malformed);
        assert_eq!(body(response).await, generated);
    }
}

#[tokio::test]
async fn metrics_export_only_route_templates_fixed_unmatched_and_bounded_methods() {
    let ingress = Arc::new(Collected::default());
    let telemetry = pipeline(ingress.clone());
    let router = app(telemetry);
    for path in [
        "/app/items/shorttoken?email=person@example.com",
        "/secret",
        "/person%40example.com",
        "/abcdefghijklmnopqrstuvwxyz",
        "/x?token=abc",
    ] {
        router.clone().oneshot(request(path)).await.unwrap();
    }
    router
        .oneshot(
            Request::builder()
                .method("SECRET_METHOD")
                .uri("/method")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let bytes = ingress.bytes.lock().unwrap();
    assert!(bytes.iter().any(|bytes| contains(bytes, "/app/items/{id}")));
    assert!(bytes.iter().any(|bytes| contains(bytes, "unmatched")));
    assert!(bytes.iter().any(|bytes| contains(bytes, "OTHER")));
    assert!(
        bytes
            .iter()
            .any(|bytes| contains(bytes, "metric.request_count")
                && contains(bytes, "metric.duration_ms"))
    );
    for secret in [
        "shorttoken",
        "person@example.com",
        "%40",
        "abcdefghijklmnopqrstuvwxyz",
        "SECRET_METHOD",
        "token=abc",
    ] {
        assert!(
            !bytes.iter().any(|bytes| contains(bytes, secret)),
            "leaked {secret}"
        );
    }
}

#[tokio::test]
async fn audit_redaction_fails_closed_for_emails_tokens_queries_and_unknown_text_fields() {
    let ingress = Arc::new(Collected::default());
    let telemetry = pipeline(ingress.clone());
    telemetry.record_audit(
        "test.audit",
        "AUTH email=person@example.com authorization=Bearer abc token=short \
         url=/reset/abc?token=secret arbitrary=opaque_credential elapsed_ms=17",
        None,
    );
    let bytes = ingress.bytes.lock().unwrap();
    assert_eq!(bytes.len(), 1);
    assert!(contains(&bytes[0], "test.audit"));
    assert!(contains(&bytes[0], "audit.elapsed_ms"));
    assert!(contains(&bytes[0], "audit.payload_redacted"));
    for secret in [
        "person@example.com",
        "Bearer",
        "Bearer abc",
        "short",
        "/reset",
        "secret",
        "opaque_credential",
    ] {
        assert!(!contains(&bytes[0], secret), "leaked {secret}");
    }
}

#[tokio::test]
async fn admission_failure_does_not_block_requests_and_emits_independent_diagnostic() {
    let telemetry = pipeline(Arc::new(Failing));
    let response = tokio::time::timeout(
        Duration::from_secs(1),
        app(telemetry.clone()).oneshot(request("/app/items/x")),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(telemetry.failures() >= 2);
}

#[tokio::test]
async fn post_admission_receipt_failure_is_visible_without_changing_http_outcome() {
    let ingress = Arc::new(Delayed::default());
    let telemetry = pipeline(ingress.clone());
    let response = app(telemetry.clone())
        .oneshot(request("/app/items/x"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(telemetry.failures(), 0);
    for reply in ingress.replies.lock().unwrap().drain(..) {
        reply.send(Err(TelemetryError::Io)).unwrap();
    }
    assert_eq!(telemetry.failures(), 2);
}

#[tokio::test]
async fn pending_receipts_are_bounded_and_full_export_never_stalls_a_request() {
    let ingress = Arc::new(Delayed::default());
    let telemetry = pipeline(ingress);
    for _ in 0..MAXIMUM_PENDING_RECEIPTS {
        telemetry.emit_log("test.pending", Severity::Info, Vec::new(), None);
    }
    let response = app(telemetry.clone())
        .oneshot(request("/app/items/x"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(telemetry.failures() >= 2);
    assert_eq!(
        telemetry
            .capture
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .pending
            .len(),
        MAXIMUM_PENDING_RECEIPTS
    );
}

#[tokio::test]
async fn payment_and_webhook_measurements_are_exported_from_authoritative_events() {
    let ingress = Arc::new(Collected::default());
    let telemetry = pipeline(ingress.clone());
    telemetry.record_audit(
        "hosted.purchase_posted",
        "SPEND purchase account=secret",
        None,
    );
    telemetry.record_audit(
        "hosted.purchase_posted",
        "SPEND purchase_replayed account=secret",
        None,
    );
    telemetry.record_audit(
        "hosted.stripe_failed",
        "SPEND stripe_failed error=secret",
        None,
    );
    telemetry.record_audit(
        "account.pool_checkout_failed",
        "ACCOUNT elapsed_ms=12",
        None,
    );
    app(telemetry)
        .oneshot(
            Request::post("/app/api/payments/stripe/webhook")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let bytes = ingress.bytes.lock().unwrap();
    for expected in [
        "payment.purchase",
        "posted",
        "replayed",
        "payment.provider",
        "database.pool.checkout",
        "hosted.webhook",
        "accepted",
        "metric.count",
    ] {
        assert!(
            bytes.iter().any(|bytes| contains(bytes, expected)),
            "missing {expected}"
        );
    }
    assert!(!bytes.iter().any(|bytes| contains(bytes, "secret")));
}

/// One attribute value of an exported log record.
#[derive(Debug, PartialEq, Eq)]
enum Attribute {
    Text(String),
    Bool(bool),
    Int(i64),
}

/// The varint at the start of `bytes` and the rest.
fn varint(bytes: &[u8]) -> (u64, &[u8]) {
    let mut value = 0_u64;
    for (index, byte) in bytes.iter().enumerate() {
        value |= u64::from(byte & 0x7f) << (7 * index);
        if byte & 0x80 == 0 {
            return (value, &bytes[index + 1..]);
        }
    }
    panic!("a truncated varint");
}

/// The fields of one protobuf message as `(number, wire type, bytes or value)`.
fn fields(mut bytes: &[u8]) -> Vec<(u64, Vec<u8>, u64)> {
    let mut found = Vec::new();
    while !bytes.is_empty() {
        let (key, rest) = varint(bytes);
        bytes = rest;
        match key & 7 {
            0 => {
                let (value, rest) = varint(bytes);
                bytes = rest;
                found.push((key >> 3, Vec::new(), value));
            }
            2 => {
                let (length, rest) = varint(bytes);
                let length = usize::try_from(length).unwrap();
                found.push((key >> 3, rest[..length].to_vec(), 0));
                bytes = &rest[length..];
            }
            1 => {
                found.push((key >> 3, bytes[..8].to_vec(), 0));
                bytes = &bytes[8..];
            }
            5 => {
                found.push((key >> 3, bytes[..4].to_vec(), 0));
                bytes = &bytes[4..];
            }
            other => panic!("wire type {other}"),
        }
    }
    found
}

/// Every log record of an OTLP logs export as its event name (`df.operation`) and attributes.
fn log_records(export: &[u8]) -> Vec<(String, Vec<(String, Attribute)>)> {
    let mut records = Vec::new();
    for (_, resource_logs, _) in fields(export).into_iter().filter(|field| field.0 == 1) {
        for (_, scope_logs, _) in fields(&resource_logs).into_iter().filter(|f| f.0 == 2) {
            for (_, record, _) in fields(&scope_logs).into_iter().filter(|f| f.0 == 2) {
                let mut attributes = Vec::new();
                for (_, pair, _) in fields(&record).into_iter().filter(|f| f.0 == 6) {
                    let parts = fields(&pair);
                    let key = parts.iter().find(|part| part.0 == 1).unwrap();
                    let value = parts.iter().find(|part| part.0 == 2).unwrap();
                    let value = fields(&value.1);
                    let value = value.first().unwrap();
                    let attribute = match value.0 {
                        1 => Attribute::Text(String::from_utf8(value.1.clone()).unwrap()),
                        2 => Attribute::Bool(value.2 == 1),
                        3 => Attribute::Int(i64::try_from(value.2).unwrap()),
                        other => panic!("value kind {other}"),
                    };
                    attributes.push((String::from_utf8(key.1.clone()).unwrap(), attribute));
                }
                let event = attributes
                    .iter()
                    .find_map(|(key, value)| match (key.as_str(), value) {
                        ("df.operation", Attribute::Text(text)) => Some(text.clone()),
                        _ => None,
                    })
                    .unwrap_or_default();
                records.push((event, attributes));
            }
        }
    }
    records
}

fn attribute<'a>(attributes: &'a [(String, Attribute)], name: &str) -> Option<&'a Attribute> {
    attributes
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

#[tokio::test]
async fn trial_and_deletion_audit_lines_are_exported_as_typed_fields_on_their_own_records() {
    let ingress = Arc::new(Collected::default());
    let telemetry = pipeline(ingress.clone());
    telemetry.record_audit(
        "hosted.trial_decision",
        "SPEND trial_decision account=secret outcome=ledger_refused_email",
        None,
    );
    telemetry.record_audit(
        "hosted.trial_worker_failed",
        "HOSTED trial_worker_failed account=secret attempt=3 error=unavailable",
        None,
    );
    telemetry.record_audit(
        "hosted.trial_decision",
        "SPEND trial_decision account=secret outcome=person@example.test",
        None,
    );
    telemetry.record_audit(
        "account.provider_user_deleted",
        "ACCOUNT provider_user_deleted account=secret provider=workos provider_user=deleted \
         unlinked=true",
        None,
    );
    telemetry.record_audit(
        "account.provider_user_deleted",
        "ACCOUNT provider_user_deleted account=secret provider=workos provider_user=unknown \
         unlinked=false",
        None,
    );
    let exports = ingress.bytes.lock().unwrap();
    let records: Vec<_> = exports
        .iter()
        .flat_map(|bytes| log_records(bytes))
        .collect();
    let of = |event: &str| -> Vec<&Vec<(String, Attribute)>> {
        records
            .iter()
            .filter(|(name, _)| name == event)
            .map(|(_, attributes)| attributes)
            .collect()
    };
    let text = |value: &str| Some(Attribute::Text(value.to_owned()));
    let decisions = of("hosted.trial_decision");
    assert_eq!(decisions.len(), 2);
    assert_eq!(
        attribute(decisions[0], "trial.outcome"),
        text("ledger_refused_email").as_ref()
    );
    assert_eq!(
        attribute(decisions[1], "trial.outcome"),
        text("unclassified").as_ref(),
        "free text never passes through"
    );
    let failed = of("hosted.trial_worker_failed");
    assert_eq!(failed.len(), 1);
    assert_eq!(
        attribute(failed[0], "audit.attempt"),
        Some(&Attribute::Int(3))
    );
    assert_eq!(
        attribute(failed[0], "trial.error"),
        text("unavailable").as_ref()
    );
    assert!(attribute(decisions[0], "audit.attempt").is_none());
    let deletions = of("account.provider_user_deleted");
    assert_eq!(deletions.len(), 2);
    assert_eq!(
        attribute(deletions[0], "account.provider_user"),
        text("deleted").as_ref()
    );
    assert_eq!(
        attribute(deletions[0], "account.unlinked"),
        text("true").as_ref()
    );
    assert_eq!(
        attribute(deletions[1], "account.provider_user"),
        text("unknown").as_ref()
    );
    assert_eq!(
        attribute(deletions[1], "account.unlinked"),
        text("false").as_ref()
    );
    assert!(!exports.iter().any(|bytes| contains(bytes, "secret")));
    assert!(
        !exports
            .iter()
            .any(|bytes| contains(bytes, "person@example.test"))
    );
}

async fn async_audit(
    Extension(id): Extension<CorrelationId>,
    Extension(context): Extension<RequestContext>,
) -> String {
    df_observe::record_audit_line("test.before", "AUTH email=person@example.com".to_owned());
    tokio::task::yield_now().await;
    let dispatched = tokio::spawn(async move {
        context
            .scope(async {
                tokio::task::yield_now().await;
                df_observe::record_audit_line("test.dispatched", "AUTH token=secret".to_owned());
            })
            .await
    });
    dispatched.await.unwrap();
    df_observe::record_audit_line("test.after", "AUTH query=?secret".to_owned());
    id.0
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sqlite_correlation_survives_interleaved_awaits_and_explicit_owned_dispatch() {
    let root = Root::new();
    let telemetry = Arc::new(HostedTelemetry::open_at(&root.0).unwrap());
    df_observe::install_audit_sink(forward_audit);
    let router = Router::new()
        .route("/audit", get(async_audit))
        .layer(from_fn_with_state(telemetry.clone(), observe));
    let first = Request::get("/audit")
        .header("traceparent", TRACEPARENT)
        .body(axum::body::Body::empty())
        .unwrap();
    let second = Request::get("/audit")
        .header(
            "traceparent",
            "00-33333333333333333333333333333333-4444444444444444-01",
        )
        .body(axum::body::Body::empty())
        .unwrap();
    let (first, second) = tokio::join!(router.clone().oneshot(first), router.oneshot(second));
    assert_eq!(body(first.unwrap()).await, TRACE);
    assert_eq!(
        body(second.unwrap()).await,
        "33333333333333333333333333333333"
    );
    telemetry.shutdown();
    let mut reader = df_telemetry::DiagnosticReader::open(&root.0).unwrap();
    assert!(reader.verify_write_denied().unwrap());
    for trace in [[0x11; 16], [0x33; 16]] {
        let page = reader
            .query(
                &df_telemetry::QueryFilter {
                    trace: Some(trace),
                    ..Default::default()
                },
                0,
                100,
            )
            .unwrap();
        assert_eq!(page.records.len(), 5);
        assert_eq!(
            page.records
                .iter()
                .filter(|record| record.signal == Signal::Spans)
                .count(),
            1
        );
        for event in [
            "test.before",
            "test.after",
            "test.dispatched",
            "hosted.request",
            "df-portal-hosted",
        ] {
            assert!(
                page.records
                    .iter()
                    .any(|record| contains(&record.otlp, event)),
                "missing {event}"
            );
        }
        for secret in [
            "person@example.com",
            "token=secret",
            "?secret",
            "synthetic-native",
        ] {
            assert!(
                !page
                    .records
                    .iter()
                    .any(|record| contains(&record.otlp, secret)),
                "leaked {secret}"
            );
        }
    }
    drop(reader);
    drop(telemetry);
}

#[test]
fn global_shared_operation_spans_reach_sqlite_without_private_payloads() {
    use opentelemetry::trace::{Span, Tracer};
    let root = Root::new();
    let telemetry = HostedTelemetry::open(Some(&root.0));
    let mut operation = df_observe::begin(
        &df_observe::OperationContext {
            trace_parent: TRACEPARENT.to_owned(),
            build: "private-build-token".to_owned(),
        },
        "test.operation",
    );
    operation.event(
        "test.private",
        &[("email", "person@example.com".to_owned())],
    );
    operation.finish_unmeasured("complete");
    drop(operation);
    let context = SpanContext::new(
        TraceId::from_bytes([0x11; 16]),
        SpanId::from_bytes([0x22; 8]),
        TraceFlags::SAMPLED,
        true,
        TraceState::from_key_value([("private", "credential-sentinel-private")]).unwrap(),
    );
    let mut direct = opentelemetry::global::tracer("private-scope").start_with_context(
        "private-name",
        &Context::new().with_remote_span_context(context.clone()),
    );
    direct.add_link(context, vec![KeyValue::new("email", "person@example.com")]);
    direct.end();
    telemetry.shutdown();
    let mut reader = df_telemetry::DiagnosticReader::open(&root.0).unwrap();
    let page = reader
        .query(
            &df_telemetry::QueryFilter {
                trace: Some([0x11; 16]),
                ..Default::default()
            },
            0,
            100,
        )
        .unwrap();
    assert_eq!(page.records.len(), 2);
    assert_eq!(page.records[0].signal, Signal::Spans);
    assert!(contains(&page.records[0].otlp, "hosted.operation"));
    assert!(contains(&page.records[0].otlp, "hosted.event"));
    assert!(contains(&page.records[0].otlp, "event.payload_redacted"));
    assert!(!contains(&page.records[0].otlp, "person@example.com"));
    assert!(!contains(&page.records[0].otlp, "private-build-token"));
    for secret in [
        "credential-sentinel-private",
        "private-scope",
        "private-name",
        "person@example.com",
    ] {
        assert!(
            !page
                .records
                .iter()
                .any(|record| contains(&record.otlp, secret)),
            "leaked {secret}"
        );
    }
    drop(reader);
    drop(telemetry);
}

#[test]
fn dispatched_work_is_dropped_inside_its_request_context() {
    /// Records, when dropped, whether a request context was entered on this thread.
    struct Probe(Arc<Mutex<Vec<bool>>>);
    impl Drop for Probe {
        fn drop(&mut self) {
            self.0
                .lock()
                .unwrap()
                .push(CURRENT.with_borrow(Option::is_some));
        }
    }
    fn work(probe: Probe) -> df_portal::app_api::DispatchedWork {
        Box::pin(async move {
            let _probe = probe;
            std::future::pending::<()>().await;
        })
    }
    let context = RequestContext {
        telemetry: Arc::new(HostedTelemetry::disabled()),
        span: SpanContext::new(
            TraceId::from_bytes([0x11; 16]),
            SpanId::from_bytes([0x22; 8]),
            TraceFlags::SAMPLED,
            true,
            TraceState::default(),
        ),
    };
    let seen = Arc::new(Mutex::new(Vec::new()));
    // Cancelled before it ever ran.
    drop(context.clone().dispatched(work(Probe(Arc::clone(&seen)))));
    // Cancelled while suspended, after one poll.
    let mut suspended = context.dispatched(work(Probe(Arc::clone(&seen))));
    let mut task = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(suspended.as_mut().poll(&mut task).is_pending());
    assert!(
        CURRENT.with_borrow(Option::is_none),
        "nothing is held across the suspension"
    );
    drop(suspended);
    assert_eq!(*seen.lock().unwrap(), [true, true]);
    assert!(CURRENT.with_borrow(Option::is_none));
}

#[test]
fn disabled_audit_pipeline_emits_redacted_independent_fallback_instead_of_losing_logs() {
    let telemetry = HostedTelemetry::disabled();
    telemetry.record_audit(
        "test.disabled",
        "AUTH email=person@example.com token=secret",
        None,
    );
    assert_eq!(telemetry.fallback_events.load(Ordering::Relaxed), 1);
    assert_eq!(telemetry.failures(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn healthy_parallel_requests_export_every_log_and_span_without_contention_loss() {
    let ingress = Arc::new(Collected::default());
    let telemetry = pipeline(ingress.clone());
    let router = app(telemetry.clone());
    let mut requests = tokio::task::JoinSet::new();
    for _ in 0..32 {
        let router = router.clone();
        requests.spawn(async move { router.oneshot(request("/app/items/x")).await.unwrap() });
    }
    while let Some(response) = requests.join_next().await {
        assert_eq!(response.unwrap().status(), StatusCode::OK);
    }
    assert_eq!(ingress.bytes.lock().unwrap().len(), 64);
    assert_eq!(telemetry.failures(), 0);
}

#[test]
fn emergency_fallback_keeps_only_validated_correlation_identifiers() {
    let context = parse_traceparent(TRACEPARENT).unwrap();
    let line = fallback_line("test.failure", Some(&context));
    assert!(line.contains(&format!("trace={TRACE}")));
    assert!(line.contains("span=2222222222222222"));
    assert!(line.contains("payload=redacted"));
    let invalid = SpanContext::empty_context();
    assert!(fallback_line("test.failure", Some(&invalid)).contains("trace=none span=none"));
}

#[tokio::test]
async fn ledger_and_account_record_failures_keep_their_cause_and_sqlstate() {
    let ingress = Arc::new(Collected::default());
    let telemetry = pipeline(ingress.clone());
    telemetry.record_audit(
        "hosted.finance_unavailable",
        "HOSTED finance_unavailable cause=database sqlstate=55P03",
        None,
    );
    telemetry.record_audit(
        "hosted.finance_unavailable",
        "HOSTED finance_unavailable cause=funding_deadline",
        None,
    );
    telemetry.record_audit(
        "hosted.account_records_failed",
        "HOSTED account_records_failed cause=person@example.test sqlstate=person@example.test",
        None,
    );
    let exports = ingress.bytes.lock().unwrap();
    let records: Vec<_> = exports
        .iter()
        .flat_map(|bytes| log_records(bytes))
        .collect();
    let text = |value: &str| Some(Attribute::Text(value.to_owned()));
    let finance: Vec<_> = records
        .iter()
        .filter(|(name, _)| name == "hosted.finance_unavailable")
        .map(|(_, attributes)| attributes)
        .collect();
    assert_eq!(finance.len(), 2);
    assert_eq!(
        attribute(finance[0], "failure.cause"),
        text("database").as_ref()
    );
    assert_eq!(
        attribute(finance[0], "failure.sqlstate"),
        text("55P03").as_ref()
    );
    assert_eq!(
        attribute(finance[1], "failure.cause"),
        text("funding_deadline").as_ref()
    );
    assert_eq!(
        attribute(finance[1], "failure.sqlstate"),
        text("none").as_ref()
    );
    let records_failed: Vec<_> = records
        .iter()
        .filter(|(name, _)| name == "hosted.account_records_failed")
        .map(|(_, attributes)| attributes)
        .collect();
    assert_eq!(
        attribute(records_failed[0], "failure.cause"),
        text("unclassified").as_ref(),
        "free text never passes through"
    );
    assert_eq!(
        attribute(records_failed[0], "failure.sqlstate"),
        text("none").as_ref()
    );
}
