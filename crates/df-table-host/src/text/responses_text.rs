//! The host's one raw text egress: a `df-ai` [`TextBackend`] over OpenAI's Responses API.
//!
//! This is a private composition adapter in the sense of the text architecture: it is reached only
//! through the durable text service the host composes (`text::TextRuntime`), owns the endpoint, the
//! bearer header and the wire shapes, and nothing else in the host builds a model request. It sends
//! a request's instructions, its facts as JSON and its pictures in order (each after its label) as
//! one user turn with a strict JSON-schema answer format, and maps the exchange to a
//! [`TextOutcome`] with the same table as `df-hosted`'s support backends. It never retries or
//! resends; credentials and content never reach a log.

use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use df_ai::text::{
    TextBackend, TextOutcome, TextReceipt, TextRequest, TextUsage, UnavailableReason,
};
use df_providers::{HttpRequest, NativeHttp, NativeHttpCause, ProviderLimits};

use super::limits::MAXIMUM_RESPONSES_OUTPUT_TOKENS;
use super::{facts_text, usage_from};

/// OpenAI's Responses endpoint.
const RESPONSES_ENDPOINT: &str = "https://api.openai.com/v1/responses";
/// The operation the transport's `PROVIDER exchange` line names for a text call, which carries
/// the exchange's status, cause and supplier request id.
pub const EXCHANGE_OPERATION: &str = "text_responses";

/// A Responses key: shared by the routes made from one choice, wiped when the last is dropped.
#[derive(Clone)]
pub struct RouteKey(Arc<Zeroizing<String>>);

impl RouteKey {
    /// The key text, for the one call that sends it.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl From<Zeroizing<String>> for RouteKey {
    fn from(key: Zeroizing<String>) -> Self {
        Self(Arc::new(key))
    }
}

impl From<String> for RouteKey {
    fn from(key: String) -> Self {
        Self::from(Zeroizing::new(key))
    }
}

/// The model and key a Responses backend sends with.
#[derive(Clone)]
pub struct ResponsesRoute {
    pub model: String,
    /// Never logged.
    pub key: RouteKey,
}

impl std::fmt::Debug for ResponsesRoute {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ResponsesRoute")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

/// A Responses backend; without a route every request is `Unavailable(Configuration)`.
pub struct ResponsesTextBackend {
    route: Option<ResponsesRoute>,
}

impl ResponsesTextBackend {
    pub fn new(route: Option<ResponsesRoute>) -> Self {
        Self { route }
    }
}

/// Optional env override for OpenAI Responses `reasoning.effort` (`none`, `low`, `medium`,
/// `high`, or `default` to omit).
const RESPONSES_REASONING_EFFORT_ENV: &str = "DF_TEXT_RESPONSES_REASONING_EFFORT";

fn is_reasoning_capable_model(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    lower.starts_with("gpt-6")
        || lower.starts_with("gpt-5")
        || lower.starts_with("o1")
        || lower.starts_with("o3")
        || lower.starts_with("o4")
}

fn reasoning_effort_for(model: &str, output_name: &str) -> Option<&'static str> {
    if !is_reasoning_capable_model(model) {
        return None;
    }
    if let Ok(raw) = std::env::var(RESPONSES_REASONING_EFFORT_ENV) {
        return match raw.trim().to_ascii_lowercase().as_str() {
            "none" => Some("none"),
            "low" => Some("low"),
            "medium" => Some("medium"),
            "high" => Some("high"),
            "off" | "default" => None,
            _ => Some("low"),
        };
    }
    let lower_model = model.trim().to_ascii_lowercase();
    let is_fast_secondary = matches!(
        output_name,
        "npc_epistemic_reply" | "canon_harvest" | "semantic_verifier"
    );
    if is_fast_secondary && lower_model.starts_with("gpt-6") {
        // GPT-6 models accept `"none"` (rejecting `"minimal"`), cutting 5-12s off Pass 2 NPC
        // dialogue, canon harvesting, and semantic verification without degrading prose.
        Some("none")
    } else {
        // Match Codex's `model_reasoning_effort="low"` default so interactive turns and story
        // plotting do not spend 15-25s in hidden medium reasoning (`BL-28`).
        Some("low")
    }
}

/// The Responses body of `request`: instructions as the system text, then one user turn with the
/// facts and each picture after its label, and a strict schema for the answer.
pub fn body(request: &TextRequest, model: &str) -> Value {
    let mut content = vec![json!({
        "type": "input_text",
        "text": facts_text(request),
    })];
    for image in &request.images {
        content.push(json!({"type": "input_text", "text": format!("{}:", image.label)}));
        let image_url = format!(
            "data:{};base64,{}",
            image.media_type.mime(),
            STANDARD.encode(&image.bytes)
        );
        content.push(json!({
            "type": "input_image",
            "image_url": image_url,
            "detail": "low",
        }));
    }
    let mut payload = json!({
        "model": model,
        "store": false,
        "instructions": request.instructions,
        "input": [{ "role": "user", "content": content }],
        "max_output_tokens": MAXIMUM_RESPONSES_OUTPUT_TOKENS,
        "text": { "format": {
            "type": "json_schema",
            "name": request.output_name,
            "strict": true,
            "schema": request.output_schema,
        }},
    });
    if let Some(effort) = reasoning_effort_for(model, &request.output_name)
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("reasoning".to_owned(), json!({ "effort": effort }));
    }
    payload
}

fn token_count(value: &Value, pointer: &str) -> Option<u64> {
    value.pointer(pointer)?.as_u64()
}

/// The supplier's tokens; unreported categories stay unknown, never zero.
pub fn usage(response: &Value) -> Option<TextUsage> {
    usage_from(
        token_count(response, "/usage/total_tokens"),
        token_count(response, "/usage/input_tokens"),
        token_count(response, "/usage/output_tokens"),
        token_count(response, "/usage/input_tokens_details/cached_tokens"),
        token_count(response, "/usage/output_tokens_details/reasoning_tokens"),
    )
}

/// The completed reply's single output text, parsed as a JSON object.
pub fn answer(response: &Value) -> Option<Value> {
    if response.get("status")?.as_str()? != "completed" {
        return None;
    }
    let texts: Vec<&str> = response
        .get("output")?
        .as_array()?
        .iter()
        .filter_map(|message| message.get("content")?.as_array())
        .flatten()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("output_text"))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect();
    let [text] = texts.as_slice() else {
        return None;
    };
    serde_json::from_str::<Value>(text)
        .ok()
        .filter(Value::is_object)
}

/// The exchange's outcome, with the table `df-hosted`'s support backends use: 401 or 403 is an
/// authentication refusal, a 400, 404 or 429 whose error says the model is missing or the
/// account has no credit or quota a configuration refusal, any other 4xx or 5xx an invalid
/// result, a 2xx body that is not the expected answer invalid, and anything else (never served) a
/// configuration refusal.
pub fn receipt(status: u16, body: &[u8]) -> TextReceipt {
    match status {
        401 | 403 => TextOutcome::Unavailable(UnavailableReason::Authentication).into(),
        200..=299 => match serde_json::from_slice::<Value>(body) {
            Err(_) => TextOutcome::Invalid.into(),
            Ok(response) => TextReceipt {
                outcome: answer(&response).map_or(TextOutcome::Invalid, TextOutcome::Answered),
                usage: usage(&response),
            },
        },
        400 | 404 | 429 if account_cannot_serve(body) => {
            TextOutcome::Unavailable(UnavailableReason::Configuration).into()
        }
        400..=599 => TextOutcome::Invalid.into(),
        _ => TextOutcome::Unavailable(UnavailableReason::Configuration).into(),
    }
}

/// Closed classification of an OpenAI HTTP 429 response body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TooManyRequestsKind {
    /// The account has no remaining quota or credit (`insufficient_quota`,
    /// `credit_balance_exhausted`, `billing_hard_limit_reached`); waiting will not clear it.
    QuotaExhausted,
    /// A transient rate limit (`rate_limit_exceeded` or generic 429); retrying later may work.
    RateLimited,
}

impl TooManyRequestsKind {
    /// Stable audit label distinguishing exhausted quota from transient rate limiting.
    pub const fn key(self) -> &'static str {
        match self {
            Self::QuotaExhausted => "insufficient_quota",
            Self::RateLimited => "rate_limited",
        }
    }
}

/// The structured error codes that indicate the OpenAI account has exhausted its quota or credit.
const QUOTA_EXHAUSTED_CODES: [&str; 3] = [
    "insufficient_quota",
    "credit_balance_exhausted",
    "billing_hard_limit_reached",
];

/// Classifies an HTTP 429 response body as either quota exhaustion or transient rate limiting.
pub fn classify_too_many_requests(body: &[u8]) -> TooManyRequestsKind {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return TooManyRequestsKind::RateLimited;
    };
    let quota_exhausted = ["/error/code", "/error/type"].iter().any(|place| {
        value
            .pointer(place)
            .and_then(Value::as_str)
            .is_some_and(|code| QUOTA_EXHAUSTED_CODES.contains(&code))
    });
    if quota_exhausted {
        TooManyRequestsKind::QuotaExhausted
    } else {
        TooManyRequestsKind::RateLimited
    }
}

/// Whether an error body says, by `error.code` or `error.type`, that the account cannot serve the
/// question (missing model or exhausted quota/credit).
fn account_cannot_serve(body: &[u8]) -> bool {
    if classify_too_many_requests(body) == TooManyRequestsKind::QuotaExhausted {
        return true;
    }
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    ["/error/code", "/error/type"].iter().any(|place| {
        value
            .pointer(place)
            .and_then(Value::as_str)
            .is_some_and(|code| code == "model_not_found")
    })
}

fn format_429_audit_line(model: &str, body: &[u8], request_id: Option<&str>) -> String {
    let kind = classify_too_many_requests(body);
    let request_id = request_id.unwrap_or("-");
    format!(
        "PROVIDER text_429 provider=openai operation={EXCHANGE_OPERATION} model={model} \
         status=429 classification={} request_id={request_id}",
        kind.key()
    )
}

fn failure(cause: NativeHttpCause) -> TextOutcome {
    match cause {
        NativeHttpCause::Deadline => TextOutcome::Deadline,
        NativeHttpCause::Cancelled => TextOutcome::Unavailable(UnavailableReason::Interrupted),
        NativeHttpCause::InvalidLimits
        | NativeHttpCause::InvalidConfiguration
        | NativeHttpCause::InvalidEndpoint
        | NativeHttpCause::InvalidCredential
        | NativeHttpCause::ProviderDisabled
        | NativeHttpCause::RequestTooLarge => {
            TextOutcome::Unavailable(UnavailableReason::Configuration)
        }
        // The request may have been served: the result is unknown and is never resent.
        _ => TextOutcome::Unknown,
    }
}

impl TextBackend for ResponsesTextBackend {
    async fn complete(&self, request: &TextRequest) -> TextReceipt {
        let Some(route) = &self.route else {
            return TextOutcome::Unavailable(UnavailableReason::Configuration).into();
        };
        let Ok(bytes) = serde_json::to_vec(&body(request, &route.model)) else {
            return TextOutcome::Unavailable(UnavailableReason::Configuration).into();
        };
        let deadline = request.deadline.min(df_providers::MAXIMUM_EXCHANGE_TIME);
        let Ok(http) = NativeHttp::new(
            ProviderLimits::new(
                deadline,
                df_providers::MAXIMUM_BODY_BYTES,
                df_providers::MAXIMUM_BODY_BYTES,
            )
            .build(),
            false,
        ) else {
            return TextOutcome::Unavailable(UnavailableReason::Configuration).into();
        };
        let call = HttpRequest::bearer_native(
            RESPONSES_ENDPOINT,
            route.key.as_str(),
            "application/json".to_owned(),
            bytes,
        )
        .with_operation(EXCHANGE_OPERATION);
        match http.execute(call, deadline, std::future::pending()).await {
            Ok(response) => {
                if response.status == 429 {
                    let request_id = response.transport_request_id.as_ref().map(|id| id.as_str());
                    df_observe::record_audit_line(
                        "PROVIDER",
                        format_429_audit_line(&route.model, &response.body, request_id),
                    );
                }
                receipt(response.status, &response.body)
            }
            Err(error) => failure(error.cause).into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_429_distinguishes_insufficient_quota_from_rate_limited() {
        for quota_body in [
            br#"{"error":{"code":"insufficient_quota","type":"insufficient_quota"}}"#.as_slice(),
            br#"{"error":{"code":"credit_balance_exhausted","type":"insufficient_quota"}}"#
                .as_slice(),
            br#"{"error":{"code":"billing_hard_limit_reached"}}"#.as_slice(),
            br#"{"error":{"code":null,"type":"insufficient_quota"}}"#.as_slice(),
        ] {
            assert_eq!(
                classify_too_many_requests(quota_body),
                TooManyRequestsKind::QuotaExhausted
            );
            let line = format_429_audit_line("gpt-5.4", quota_body, Some("req_1"));
            assert!(line.contains("classification=insufficient_quota"), "{line}");
            assert!(!line.contains("classification=rate_limited"), "{line}");
            assert_eq!(
                receipt(429, quota_body).outcome,
                TextOutcome::Unavailable(UnavailableReason::Configuration)
            );
        }

        for rate_body in [
            br#"{"error":{"code":"rate_limit_exceeded","type":"requests"}}"#.as_slice(),
            br#"{"error":{"code":"requests_per_minute"}}"#.as_slice(),
            b"not json".as_slice(),
        ] {
            assert_eq!(
                classify_too_many_requests(rate_body),
                TooManyRequestsKind::RateLimited
            );
            let line = format_429_audit_line("gpt-5.4", rate_body, Some("req_2"));
            assert!(line.contains("classification=rate_limited"), "{line}");
            assert_eq!(receipt(429, rate_body).outcome, TextOutcome::Invalid);
        }
    }
}
