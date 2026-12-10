//! Shared OTEL conventions, experimental transport spans, and native bounded capture.
use opentelemetry::trace::{Span, SpanContext, SpanId, TraceFlags, TraceId, TraceState, Tracer};
use opentelemetry::{Context, KeyValue, global};

/// OTEL instrumentation scope of every operation span this crate starts.
const OPERATION_TRACER_SCOPE: &str = "df-observe.transport-fixture";
/// Length of a W3C `traceparent` version 00 value: `00-<32 hex>-<16 hex>-<2 hex>`.
const TRACE_PARENT_LENGTH: usize = 55;

/// Shared content-free operation identity, also used by browser PHONE diagnostics.
pub fn operation_hash(bytes: &[u8]) -> u64 {
    presentation::local_identity(&capture::lower_hex(bytes))
}

/// Seat identifiers use one diagnostic hash across native and browser records.
pub fn seat_hash(bytes: &[u8]) -> u64 {
    operation_hash(bytes)
}

/// Synchronous owner correlation. Async callers pass explicit fields at their boundary.
#[derive(Clone, Default)]
pub struct AuditContext {
    /// `operation_hash` of the operation being served.
    pub operation: Option<u64>,
    /// `seat_hash` of the acting seat.
    pub seat: Option<u64>,
    /// Diagnostic hash of the room.
    pub room: Option<u64>,
    /// Table revision label, such as `1:4`.
    pub revision: Option<String>,
}
thread_local! {
    static AUDIT_CONTEXT: std::cell::RefCell<AuditContext> =
        std::cell::RefCell::new(AuditContext::default());
    static AUDIT_FORWARDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
static AUDIT_SINK: std::sync::OnceLock<fn(&'static str, String)> = std::sync::OnceLock::new();
/// Audit lines that reached no sink: recorded before one was installed, or re-entered from
/// inside the sink itself.
static UNDELIVERED_AUDIT_LINES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Restore correlation even when an owner returns early or unwinds.
pub struct AuditScope(AuditContext, std::marker::PhantomData<std::rc::Rc<()>>);
impl Drop for AuditScope {
    fn drop(&mut self) {
        AUDIT_CONTEXT.with_borrow_mut(|context| *context = std::mem::take(&mut self.0));
    }
}
/// The correlation in force on this thread, owned, so asynchronous work can capture it at dispatch
/// and re-enter it with `audit_scope` when it later emits its audit lines.
pub fn current_audit_context() -> AuditContext {
    AUDIT_CONTEXT.with_borrow(Clone::clone)
}

/// Set correlation for synchronous work on the current thread only.
/// Never hold this guard across `.await`, including local browser futures: another task
/// may run on the same thread. Capture owned AuditContext for asynchronous dispatch instead.
pub fn audit_scope(context: AuditContext) -> AuditScope {
    AuditScope(
        AUDIT_CONTEXT.with_borrow_mut(|current| std::mem::replace(current, context)),
        std::marker::PhantomData,
    )
}

/// Install the application audit/timeline bridge once, before admission. The sink is
/// process-wide and set once: `true` when `sink` became it, `false` when an earlier sink already
/// is and keeps the lines.
pub fn install_audit_sink(sink: fn(&'static str, String)) -> bool {
    AUDIT_SINK.set(sink).is_ok()
}

/// How many audit lines reached no sink since the process started. Such a line is counted, never
/// printed: one recorded before a sink was installed, or one recorded from inside the sink.
pub fn undelivered_audit_lines() -> u64 {
    UNDELIVERED_AUDIT_LINES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Replaces ASCII/Unicode control characters (including CR, LF, NUL, and TAB) and Unicode line
/// separators (`U+2028`, `U+2029`) so untrusted text can never split an audit record onto a forged
/// second line.
pub(crate) fn sanitize_audit_text(text: &str) -> std::borrow::Cow<'_, str> {
    let needs_escape = |ch: char| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}');
    if !text.chars().any(needs_escape) {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut sanitized = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\r' => sanitized.push_str("\\r"),
            '\n' => sanitized.push_str("\\n"),
            '\t' => sanitized.push_str("\\t"),
            '\u{2028}' => sanitized.push_str("\\u2028"),
            '\u{2029}' => sanitized.push_str("\\u2029"),
            c if c.is_control() => sanitized.push('_'),
            c => sanitized.push(c),
        }
    }
    std::borrow::Cow::Owned(sanitized)
}

/// Add explicit missing-context markers rather than silently attaching stale identities.
pub fn audit_line(line: String) -> String {
    use std::fmt::Write;

    enum AuditValue<'a> {
        Str(&'a str),
        Num(u64),
    }

    impl std::fmt::Display for AuditValue<'_> {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::Str(value) => formatter.write_str(value),
                Self::Num(value) => write!(formatter, "{value}"),
            }
        }
    }

    let mut line = match sanitize_audit_text(&line) {
        std::borrow::Cow::Borrowed(_) => line,
        std::borrow::Cow::Owned(sanitized) => sanitized,
    };
    AUDIT_CONTEXT.with_borrow(|context| {
        let mut operation_hash = None;
        let mut seat_hash = None;
        let mut elapsed_ms = None;
        let mut duration_ms = None;
        let mut commit_ms = None;
        let mut has_op = false;
        let mut has_seat = false;
        let mut has_room = false;
        let mut has_rev = false;
        let mut has_ms = false;
        for field in line.split_ascii_whitespace() {
            let Some((key, value)) = field.split_once('=') else {
                continue;
            };
            match key {
                "op" => has_op = true,
                "seat" => has_seat = true,
                "room" => has_room = true,
                "rev" => has_rev = true,
                "ms" => has_ms = true,
                "operation_hash" if operation_hash.is_none() => {
                    operation_hash = value.parse::<u64>().ok();
                }
                "seat_hash" if seat_hash.is_none() => {
                    seat_hash = value.parse::<u64>().ok();
                }
                "elapsed_ms" if elapsed_ms.is_none() => {
                    elapsed_ms = value.parse::<u64>().ok();
                }
                "duration_ms" if duration_ms.is_none() => {
                    duration_ms = value.parse::<u64>().ok();
                }
                "commit_ms" if commit_ms.is_none() => {
                    commit_ms = value.parse::<u64>().ok();
                }
                _ => {}
            }
        }
        let operation = operation_hash
            .or(context.operation)
            .map_or(AuditValue::Str("none"), AuditValue::Num);
        let seat = seat_hash
            .or(context.seat)
            .map_or(AuditValue::Str("none"), AuditValue::Num);
        let room = context
            .room
            .map_or(AuditValue::Str("none"), AuditValue::Num);
        let sanitized_revision = context.revision.as_deref().map(sanitize_audit_text);
        let revision = sanitized_revision
            .as_deref()
            .map_or(AuditValue::Str("none"), AuditValue::Str);
        let elapsed = elapsed_ms
            .or(duration_ms)
            .or(commit_ms)
            .map_or(AuditValue::Str("unmeasured"), AuditValue::Num);
        for (present, key, value) in [
            (has_op, "op", operation),
            (has_seat, "seat", seat),
            (has_room, "room", room),
            (has_rev, "rev", revision),
            (has_ms, "ms", elapsed),
        ] {
            if !present {
                // Writing into a `String` cannot fail.
                let _infallible = write!(line, " {key}={value}");
            }
        }
    });
    line
}

/// Audit delivery is independent of whether OTEL has a provider or samples the span. A line that
/// finds no sink is counted in `undelivered_audit_lines`.
pub fn record_audit_line(event: &'static str, line: String) {
    let line = audit_line(line);
    let Some(sink) = AUDIT_SINK.get() else {
        count_undelivered_audit_line();
        return;
    };
    AUDIT_FORWARDING.with(|forwarding| {
        if forwarding.replace(true) {
            // The sink itself recorded a line; forwarding it would recurse.
            count_undelivered_audit_line();
            return;
        }
        struct ForwardingReset<'a>(&'a std::cell::Cell<bool>);
        impl Drop for ForwardingReset<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let _reset = ForwardingReset(forwarding);
        sink(event, line);
    });
}

fn count_undelivered_audit_line() {
    UNDELIVERED_AUDIT_LINES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Correlation is diagnostic provenance, never authorization.
#[derive(Clone)]
pub struct OperationContext {
    /// W3C `traceparent` text; malformed or empty values start a new root.
    pub trace_parent: String,
    /// Build label admitted with the request.
    pub build: String,
}

fn parent(context: &OperationContext) -> Context {
    use opentelemetry::trace::TraceContextExt;
    // Version 00 has one fixed shape. Reject before traversing untrusted metadata.
    if context.trace_parent.len() != TRACE_PARENT_LENGTH {
        return Context::new();
    }
    let mut parts = context.trace_parent.split('-');
    if let (Some("00"), Some(trace), Some(span), Some(flags), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) && trace.len() == 32
        && span.len() == 16
        && flags.len() == 2
        && [trace, span, flags]
            .iter()
            .all(|part| capture::is_lower_hex(part))
        && let (Ok(trace), Ok(span), Ok(flags)) = (
            TraceId::from_hex(trace),
            SpanId::from_hex(span),
            u8::from_str_radix(flags, 16),
        )
        && trace != TraceId::INVALID
        && span != SpanId::INVALID
    {
        return Context::new().with_remote_span_context(SpanContext::new(
            trace,
            span,
            TraceFlags::new(flags),
            true,
            TraceState::default(),
        ));
    }
    Context::new()
}
/// Owned OTEL operation span. Drop records abandonment unless its owner finishes it.
pub struct OperationSpan {
    span: global::BoxedSpan,
    finished: bool,
    build: String,
    method: &'static str,
    audit: AuditContext,
    #[cfg(not(target_arch = "wasm32"))]
    started: std::time::Instant,
}
/// Begin an operation using explicit correlation across asynchronous dispatch.
pub fn begin(context: &OperationContext, method: &'static str) -> OperationSpan {
    begin_with_tracer(&global::tracer(OPERATION_TRACER_SCOPE), context, method)
}
fn begin_with_tracer(
    tracer: &global::BoxedTracer,
    context: &OperationContext,
    method: &'static str,
) -> OperationSpan {
    OperationSpan::new(
        tracer.start_with_context(method, &parent(context)),
        context,
        method,
    )
}
impl OperationSpan {
    /// Own a started span with the admitted build and this thread's audit correlation.
    fn new(mut span: global::BoxedSpan, context: &OperationContext, method: &'static str) -> Self {
        span.set_attribute(KeyValue::new("fixture.build", context.build.clone()));
        Self {
            span,
            finished: false,
            build: context.build.clone(),
            method,
            audit: current_audit_context(),
            #[cfg(not(target_arch = "wasm32"))]
            started: std::time::Instant::now(),
        }
    }
    /// Attach a structured event with caller-selected safe provenance, never private payloads.
    pub fn event(&mut self, name: &'static str, attributes: &[(&'static str, String)]) {
        self.span.add_event(
            name,
            attributes
                .iter()
                .map(|(key, value)| KeyValue::new(*key, value.clone()))
                .collect(),
        );
    }
    /// Finish exactly once with a safe classification and actual observed byte count.
    pub fn finish(&mut self, status: &str, bytes: usize) {
        self.end(status, Some(bytes), true);
    }
    /// Finish without inventing a byte count when measurement is unavailable.
    pub fn finish_unmeasured(&mut self, status: &str) {
        self.end(status, None, true);
    }
    /// Finish a span only after its fact was already emitted through the shared audit sink.
    /// This explicit path avoids recursion without discarding ordinary `recorded` outcomes.
    pub fn finish_audit_record(&mut self) {
        self.end("recorded", None, false);
    }
    fn end(&mut self, status: &str, bytes: Option<usize>, emit_audit: bool) {
        if self.finished {
            return;
        }
        // OTEL integer attributes are signed. An unrepresentable observation is
        // unmeasured rather than a wrapped or fabricated byte count.
        let bytes = bytes.and_then(|bytes| i64::try_from(bytes).ok());
        self.span
            .set_attribute(KeyValue::new("rpc.status", status.to_owned()));
        self.span
            .set_attribute(KeyValue::new("rpc.bytes.measured", bytes.is_some()));
        if let Some(bytes) = bytes {
            self.span.set_attribute(KeyValue::new("rpc.bytes", bytes));
        }
        self.span.end();
        self.finished = true;
        // Audit-line spans explicitly opt out; ordinary classifications, including
        // "recorded", must remain visible even with no SDK or an unsampled trace.
        if emit_audit && !AUDIT_FORWARDING.with(std::cell::Cell::get) {
            #[cfg(not(target_arch = "wasm32"))]
            let elapsed = self.started.elapsed().as_millis();
            #[cfg(target_arch = "wasm32")]
            let elapsed = "unmeasured";
            let _scope = audit_scope(self.audit.clone());
            let line = match bytes {
                Some(bytes) => format!(
                    "OUTCOME operation={} outcome={status} ms={elapsed} bytes={bytes}",
                    self.method,
                ),
                None => format!(
                    "OUTCOME operation={} outcome={status} ms={elapsed} bytes=unmeasured",
                    self.method,
                ),
            };
            record_audit_line(self.method, line);
        }
    }
}

impl Drop for OperationSpan {
    fn drop(&mut self) {
        self.finish_unmeasured("abandoned");
    }
}
/// Record a bounded lifecycle event without recording payload bytes.
/// Browser sends trace context in generated RPC metadata; this fixture installs
/// an exporting SDK on the native side only.
pub fn record(context: &OperationContext, method: &'static str, status: &str, bytes: usize) {
    begin(context, method).finish(status, bytes);
}
#[cfg(not(target_arch = "wasm32"))]
mod fixture_telemetry;
#[cfg(not(target_arch = "wasm32"))]
pub use fixture_telemetry::FixtureTelemetry;

#[cfg(not(target_arch = "wasm32"))]
mod ingress;
#[cfg(not(target_arch = "wasm32"))]
pub use ingress::*;
#[cfg(not(target_arch = "wasm32"))]
mod producer;
#[cfg(not(target_arch = "wasm32"))]
pub use producer::{
    AnyValue, CapturedBatch, LogInput, NativeProducer, NativeSpanData, NativeTraceBridge, Severity,
    SpanInput,
};

mod dispatch_context;
pub use dispatch_context::{begin_dispatched, begin_dispatched_with_audit};

mod capture;
#[cfg_attr(
    target_arch = "wasm32",
    expect(
        dead_code,
        reason = "capture, ingress and fixture bounds serve native-only modules"
    )
)]
mod limits;
pub use capture::{CaptureKey, ProducerId, RecordId, Signal, SourceSequence, TelemetryError};
mod browser;
pub mod presentation;
pub use browser::{
    BrowserBuffer, BrowserLog, BufferError, BufferSnapshot, UploadCause, UploadLease,
};

#[cfg(all(test, not(target_arch = "wasm32")))]
mod audit_tests {
    use super::*;
    static LINES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    fn sink(event: &'static str, line: String) {
        if event == "test.audit-terminal" {
            LINES.lock().unwrap().push(line);
        }
        let context = OperationContext {
            trace_parent: String::new(),
            build: "test".to_owned(),
        };
        begin(&context, "test.audit-record").finish_unmeasured("recorded");
    }
    #[test]
    fn terminal_audit_survives_no_sdk_and_keeps_dispatch_correlation_without_recursion() {
        assert!(install_audit_sink(sink));
        let context = OperationContext {
            trace_parent: String::new(),
            build: "test".to_owned(),
        };
        let owner = audit_scope(AuditContext {
            operation: Some(71),
            seat: Some(72),
            room: Some(73),
            revision: Some("1:4".to_owned()),
        });
        let mut operation = begin(&context, "test.audit-terminal");
        drop(owner);
        let _other = audit_scope(AuditContext {
            operation: Some(99),
            ..AuditContext::default()
        });
        operation.finish_unmeasured("retained");
        operation.finish_unmeasured("duplicate");
        let lines = LINES.lock().unwrap();
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        assert!(line.contains("outcome=retained"));
        assert!(line.contains("op=71 seat=72 room=73 rev=1:4"));
        assert!(!line.contains("op=99"));
        drop(lines);
        let parent_scope = audit_scope(AuditContext {
            operation: Some(81),
            seat: Some(82),
            room: Some(83),
            revision: Some("2:5".to_owned()),
        });
        let parent = begin(&context, "test.dispatch-parent");
        let dispatch = parent.capture_context();
        let audit = parent.capture_audit_context();
        drop(parent_scope);
        std::thread::spawn(move || {
            begin_dispatched_with_audit(&dispatch, &audit, "test.audit-terminal")
                .finish_unmeasured("worker-finished");
        })
        .join()
        .unwrap();
        let lines = LINES.lock().unwrap();
        assert_eq!(lines.len(), 2);
        assert!(lines[1].contains("outcome=worker-finished"));
        assert!(lines[1].contains("op=81 seat=82 room=83 rev=2:5"));
        drop(lines);
        begin(&context, "test.audit-terminal").finish_unmeasured("recorded");
        let lines = LINES.lock().unwrap();
        assert_eq!(lines.len(), 3);
        assert!(lines[2].contains("outcome=recorded"));
    }
    #[test]
    fn audit_scope_restores_context_and_explicit_fields_win() {
        let original = audit_line("TEST outcome=before".to_owned());
        {
            let _owner = audit_scope(AuditContext {
                operation: Some(7),
                ..AuditContext::default()
            });
            assert!(audit_line("TEST op=8 ms=4".to_owned()).contains("op=8 ms=4"));
            assert!(audit_line("TEST".to_owned()).contains("op=7"));
        }
        assert_eq!(audit_line("TEST outcome=before".to_owned()), original);
    }

    #[test]
    fn audit_line_neutralizes_crlf_and_control_char_injection() {
        let _owner = audit_scope(AuditContext {
            operation: Some(42),
            revision: Some("1:2\r\nFORGED".to_owned()),
            ..AuditContext::default()
        });
        let raw = "BATTLE file_refused level=arena\r\nFAKE\u{2028}L2\u{2029}L3 event=admin\t\x00"
            .to_owned();
        let line = audit_line(raw);
        assert!(!line.contains('\n'), "newline must be stripped: {line:?}");
        assert!(!line.contains('\r'), "CR must be stripped: {line:?}");
        assert!(!line.contains('\0'), "NUL must be stripped: {line:?}");
        assert!(!line.contains('\t'), "TAB must be stripped: {line:?}");
        assert!(
            !line.contains('\u{2028}'),
            "U+2028 must be stripped: {line:?}"
        );
        assert!(
            !line.contains('\u{2029}'),
            "U+2029 must be stripped: {line:?}"
        );
        assert!(line.contains("\\r\\nFAKE\\u2028L2\\u2029L3"));
        assert!(line.contains("rev=1:2\\r\\nFORGED"));
        assert!(line.contains("op=42"));
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod diagnostics;
#[cfg(not(target_arch = "wasm32"))]
pub use diagnostics::{
    DiagnosticHealth, DiagnosticRecord, DiagnosticSink, DiagnosticTrace, NativeDiagnosticSink,
};
