//! Native complete-JSON OpenAI Responses profile, observed 2026-10-11.
//! Wire source: <https://developers.openai.com/api/docs/guides/structured-outputs>
//! and <https://developers.openai.com/api/reference/cli/resources/responses/methods/create>.
//! Output and supplier token counters are candidates, never invoice or publication authority.

use std::{fmt, future::Future, net::SocketAddr};

use serde::{Serialize, Serializer, ser::SerializeMap};
use serde_json::Value;

use df_model::checkpoint::ExecutionMode;
use df_provider_api::{
    ProviderEvent, ProviderRequestId as EventRequestId, RequestBasis, RequestError,
    RequestIdentity, RequestOwnerState, TextEvent, TextEventKind, TextRequest, TextSemantics,
};
use df_types::{Usage, UsageUnit};

use crate::http_contract::lowercase_hex;
use crate::native_http::{
    BoundedRequestBody, NativeHttp, is_literal_localhost, is_valid_credential,
};
use crate::text_schema::parse_unique_json;
use crate::{
    HttpRequest, NativeHttpCause, NativeHttpLimits, ProviderFailureClass, ProviderRequestId,
    TextOutputSchema, TextSchemaError,
};

const RESPONSES_ENDPOINT: &str = "https://api.openai.com/v1/responses";
/// The longest model identifier accepted, in bytes.
const MAXIMUM_MODEL_BYTES: usize = 128;
/// The longest Responses id (`resp_...`) accepted, in bytes.
const MAXIMUM_RESPONSE_ID_BYTES: usize = 256;

/// Explicit caller-selected model and checked schema; there is no default model.
/// The native owner must qualify the model's availability, exact returned model
/// identifier, rights and spend before dispatch. This value supplies none of them.
#[derive(Clone, PartialEq, Eq)]
pub struct TextProviderConfig {
    model: String,
    schema: TextOutputSchema,
    maximum_output_tokens: u32,
    reasoning_effort: Option<ReasoningEffort>,
}

/// How much hidden reasoning the model may spend before it writes. Reasoning tokens count
/// against `max_output_tokens`, so a short creative answer should ask for little of it.
/// The request carries the setting only when the caller chose one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReasoningEffort {
    /// No hidden reasoning. GPT-6 models accept `none` and reject `minimal`; suited to short
    /// judgement or rewriting tasks, not to anything that computes.
    None,
    Minimal,
    Low,
    Medium,
    High,
}

impl ReasoningEffort {
    fn wire_name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

impl TextProviderConfig {
    pub fn new(
        model: &str,
        schema: TextOutputSchema,
        maximum_output_tokens: u32,
    ) -> Result<Self, TextResponseError> {
        if model.is_empty()
            || model.len() > MAXIMUM_MODEL_BYTES
            || !model.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':')
            })
            || maximum_output_tokens == 0
        {
            return Err(TextResponseError::InvalidConfiguration);
        }
        Ok(Self {
            model: model.to_owned(),
            schema,
            maximum_output_tokens,
            reasoning_effort: None,
        })
    }

    /// Requests a reasoning effort; without this call the request omits the setting and the
    /// supplier's default applies.
    #[must_use]
    pub fn with_reasoning_effort(mut self, effort: ReasoningEffort) -> Self {
        self.reasoning_effort = Some(effort);
        self
    }
}

impl fmt::Debug for TextProviderConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TextProviderConfig")
            .finish_non_exhaustive()
    }
}

/// Safe failure facts. Retained usage is supplier-reported, not verified billing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextResponseError {
    UnregisteredRoute,
    InvalidConfiguration,
    InvalidCredential,
    InvalidInput,
    ModeDoesNotDispatch,
    SchemaConfigurationMismatch,
    Owner(RequestError),
    Transport(NativeHttpCause),
    /// The supplier rejected the request because the account's quota or credit is exhausted
    /// (HTTP 429 with `insufficient_quota`, `billing_hard_limit_reached`, or
    /// `credit_balance_exhausted`). Distinct from transient HTTP 429 rate limits.
    QuotaExhausted,
    Supplier(ProviderFailureClass),
    Contract {
        cause: TextContractCause,
        usage: Option<Box<TextTokenUsage>>,
    },
    UsageExceeded(Box<TextTokenUsage>),
    /// Captured IDs survive failure for same-attempt lookup, never as retry or
    /// billing authority. Their own Debug implementation redacts supplier data.
    Observed {
        failure: Box<TextResponseError>,
        provider_request_id: Option<ProviderRequestId>,
        transport_request_id: Option<ProviderRequestId>,
        usage: Option<Box<TextTokenUsage>>,
    },
}

impl fmt::Display for TextResponseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnregisteredRoute => formatter.write_str("the text route is not registered"),
            Self::InvalidConfiguration => formatter.write_str("the text provider is misconfigured"),
            Self::InvalidCredential => formatter.write_str("the text credential is invalid"),
            Self::InvalidInput => formatter.write_str("the text input is invalid"),
            Self::ModeDoesNotDispatch => formatter.write_str("this mode does not dispatch text"),
            Self::SchemaConfigurationMismatch => {
                formatter.write_str("the output schema does not match the configuration")
            }
            Self::Owner(cause) => write!(formatter, "the request owner refused it ({cause:?})"),
            Self::Transport(cause) => write!(formatter, "the text call failed: {cause}"),
            Self::QuotaExhausted => {
                formatter.write_str("the text supplier quota is exhausted (insufficient_quota)")
            }
            Self::Supplier(class) => write!(formatter, "the text supplier failed ({class:?})"),
            Self::Contract { cause, .. } => {
                write!(formatter, "the text answer broke its contract ({cause:?})")
            }
            Self::UsageExceeded(_) => formatter.write_str("the text usage exceeded its bound"),
            Self::Observed { failure, .. } => failure.fmt(formatter),
        }
    }
}

impl std::error::Error for TextResponseError {}

/// Why a supplier answer broke the text response contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextContractCause {
    Json,
    Usage,
    Identity,
    Status,
    Schema,
    Output,
    Refusal,
}

impl TextResponseError {
    /// The failure itself, without the supplier facts an `Observed` wrapper adds.
    pub fn failure(&self) -> &Self {
        match self {
            Self::Observed { failure, .. } => failure.failure(),
            _ => self,
        }
    }
    pub fn provider_request_id(&self) -> Option<&ProviderRequestId> {
        match self {
            Self::Observed {
                provider_request_id,
                ..
            } => provider_request_id.as_ref(),
            _ => None,
        }
    }
    pub fn transport_request_id(&self) -> Option<&ProviderRequestId> {
        match self {
            Self::Observed {
                transport_request_id,
                ..
            } => transport_request_id.as_ref(),
            _ => None,
        }
    }
    pub fn supplier_usage(&self) -> Option<TextTokenUsage> {
        match self {
            Self::Observed { usage, .. } | Self::Contract { usage, .. } => {
                usage.as_deref().copied()
            }
            Self::UsageExceeded(usage) => Some(**usage),
            _ => None,
        }
    }
    pub fn failure_class(&self) -> ProviderFailureClass {
        match self {
            Self::Owner(RequestError::Cancelled) => ProviderFailureClass::Cancelled,
            Self::Owner(RequestError::DeadlineExceeded) => ProviderFailureClass::Deadline,
            Self::Owner(_)
            | Self::Contract { .. }
            | Self::UsageExceeded(_)
            | Self::SchemaConfigurationMismatch => ProviderFailureClass::Contract,
            Self::Transport(failure) => failure.failure_class(),
            Self::QuotaExhausted => ProviderFailureClass::Denied,
            Self::Supplier(failure) => *failure,
            Self::Observed { failure, .. } => failure.failure_class(),
            _ => ProviderFailureClass::InvalidRequest,
        }
    }
}

/// Exact final supplier counters. Absence of cache-write metadata remains None.
/// These counters retain overruns and reasoning/cache categories without settling money.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextTokenUsage {
    pub input_tokens: u128,
    pub output_tokens: u128,
    pub total_tokens: u128,
    pub cached_input_tokens: u128,
    pub cache_write_tokens: Option<u128>,
    pub reasoning_output_tokens: u128,
}

/// Validated complete response provenance. Construction is private to the actual
/// decoder. It is not verified billing, rights, or permission to publish content.
#[derive(Clone)]
pub struct TextResponseObservation {
    pub(crate) identity: RequestIdentity,
    pub(crate) provider_request_id: ProviderRequestId,
    usage: TextTokenUsage,
}

impl TextResponseObservation {
    pub fn identity(&self) -> RequestIdentity {
        self.identity
    }
    pub fn provider_request_id(&self) -> &ProviderRequestId {
        &self.provider_request_id
    }
    pub fn supplier_usage(&self) -> TextTokenUsage {
        self.usage
    }
}

impl fmt::Debug for TextResponseObservation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TextResponseObservation")
            .field("usage", &self.usage)
            .finish_non_exhaustive()
    }
}

/// Schema-qualified JSON after final owner validation. Access remains explicit;
/// Debug never exposes the candidate to private-data diagnostics.
pub struct ValidatedTextOutput(Value);

impl ValidatedTextOutput {
    pub fn json(&self) -> &Value {
        &self.0
    }
}

impl fmt::Debug for ValidatedTextOutput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ValidatedTextOutput([REDACTED])")
    }
}

/// Real native adapter. One submit future owns one request and never resends it.
pub struct NativeTextProvider {
    config: TextProviderConfig,
    credential: String,
    endpoint: String,
    http: NativeHttp,
}

impl fmt::Debug for NativeTextProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeTextProvider")
            .finish_non_exhaustive()
    }
}

type TextBasis<Context> = RequestBasis<TextSemantics<Context, TextOutputSchema>>;

/// Complete supplier observation held until the same original request passes
/// current owner validation. Borrowing prevents substitution of another request.
pub struct PreparedTextResponse<'a, Context> {
    request: &'a TextRequest<Context, TextOutputSchema>,
    provider_request_id: ProviderRequestId,
    transport_request_id: Option<ProviderRequestId>,
    usage: TextTokenUsage,
    output: ValidatedTextOutput,
}

impl<Context> fmt::Debug for PreparedTextResponse<'_, Context> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PreparedTextResponse")
            .field("usage", &self.usage)
            .finish_non_exhaustive()
    }
}

impl<Context: Eq> PreparedTextResponse<'_, Context> {
    pub fn observation(&self) -> TextResponseObservation {
        TextResponseObservation {
            identity: self.request.checked().binding().identity,
            provider_request_id: self.provider_request_id.clone(),
            usage: self.usage,
        }
    }
    pub fn supplier_usage(&self) -> TextTokenUsage {
        self.usage
    }
    pub fn provider_request_id(&self) -> &ProviderRequestId {
        &self.provider_request_id
    }
    pub fn transport_request_id(&self) -> Option<&str> {
        self.transport_request_id
            .as_ref()
            .map(ProviderRequestId::as_str)
    }

    /// The caller supplies a fresh owner observation at consumption. Candidate
    /// precedes Completed only after exact current basis/mode/schema validation.
    /// Replaying these events cannot authorize publication, billing or a resend.
    /// Both events describe the same final counter; they are not additive usage.
    pub fn complete(
        self,
        owner: RequestOwnerState<'_, TextBasis<Context>>,
    ) -> Result<[TextEvent<ProviderRequestId, ValidatedTextOutput>; 2], TextResponseError> {
        self.request
            .checked()
            .validate_current(owner)
            .map_err(|error| TextResponseError::Observed {
                failure: Box::new(TextResponseError::Owner(error)),
                provider_request_id: Some(self.provider_request_id.clone()),
                transport_request_id: self.transport_request_id.clone(),
                usage: Some(Box::new(self.usage)),
            })?;
        let usage = Usage::new(self.usage.total_tokens, UsageUnit::Token);
        let identity = self.request.checked().binding().identity;
        Ok([
            ProviderEvent {
                provider_request_id: EventRequestId(self.provider_request_id.clone()),
                usage,
                kind: TextEventKind::Candidate(self.output),
            },
            ProviderEvent {
                provider_request_id: EventRequestId(self.provider_request_id),
                usage,
                kind: TextEventKind::Completed { identity },
            },
        ])
    }
}

impl NativeTextProvider {
    pub(crate) fn new(
        config: TextProviderConfig,
        credential: &str,
        limits: NativeHttpLimits,
    ) -> Result<Self, TextResponseError> {
        Self::construct(
            config,
            credential,
            limits,
            RESPONSES_ENDPOINT.to_owned(),
            false,
        )
    }

    /// Scoped faithful HTTP fixture construction. Only a captured literal
    /// loopback IP/port is accepted; path is fixed, no DNS or production fallback.
    /// This deliberately separate constructor never rewrites a production factory.
    pub fn for_loopback_fixture(mut self, address: SocketAddr) -> Result<Self, TextResponseError> {
        if !is_literal_localhost(address) {
            return Err(TextResponseError::Transport(
                NativeHttpCause::InvalidEndpoint,
            ));
        }
        self.http = NativeHttp::new(self.http.limits(), true)
            .map_err(|failure| TextResponseError::Transport(failure.cause))?;
        self.endpoint = format!("http://{address}/v1/responses");
        Ok(self)
    }

    fn construct(
        config: TextProviderConfig,
        credential: &str,
        limits: NativeHttpLimits,
        endpoint: String,
        fixture: bool,
    ) -> Result<Self, TextResponseError> {
        if !is_valid_credential(credential) {
            return Err(TextResponseError::InvalidCredential);
        }
        let http = NativeHttp::new(limits, fixture)
            .map_err(|failure| TextResponseError::Transport(failure.cause))?;
        Ok(Self {
            config,
            credential: credential.to_owned(),
            endpoint,
            http,
        })
    }

    /// Sends exactly once in Live mode, consumes bounded HTTP chunks through EOF,
    /// and withholds all raw text until JSON/schema/status/usage checks succeed.
    /// Cancellation must belong to this admitted job; cancelling a receipt wait
    /// is not cancellation of the accepted provider job or evidence of unused spend.
    pub async fn submit<'a, Context: Eq>(
        &self,
        request: &'a TextRequest<Context, TextOutputSchema>,
        owner: RequestOwnerState<'_, TextBasis<Context>>,
        cancellation: impl Future<Output = ()>,
    ) -> Result<PreparedTextResponse<'a, Context>, TextResponseError> {
        let elapsed = owner.elapsed;
        request
            .checked()
            .validate_current(owner)
            .map_err(TextResponseError::Owner)?;
        let binding = request.checked().binding();
        if binding.mode != ExecutionMode::Live {
            return Err(TextResponseError::ModeDoesNotDispatch);
        }
        if binding.semantic_basis.semantic.output_schema != self.config.schema {
            return Err(TextResponseError::SchemaConfigurationMismatch);
        }
        let limits = request.checked().limits();
        if limits.max_usage().unit() != UsageUnit::Token
            || u128::from(self.config.maximum_output_tokens) > limits.max_tokens()
        {
            return Err(TextResponseError::InvalidConfiguration);
        }
        let input = std::str::from_utf8(request.checked().payload())
            .map_err(|_| TextResponseError::InvalidInput)?;
        if input.trim().is_empty() {
            return Err(TextResponseError::InvalidInput);
        }
        let maximum_body_bytes = self.http.limits().maximum_request_bytes;
        if input.len() > maximum_body_bytes {
            return Err(TextResponseError::Transport(
                NativeHttpCause::RequestTooLarge,
            ));
        }
        let metadata = request_metadata(binding.identity);
        let format = self.config.schema.format();
        let mut body =
            BoundedRequestBody::with_capacity(input.len().saturating_add(512), maximum_body_bytes);
        let wire_body = WireResponsesRequest {
            model: &self.config.model,
            input,
            max_output_tokens: self.config.maximum_output_tokens,
            format: &format,
            metadata: &metadata,
            reasoning_effort: self.config.reasoning_effort,
        };
        serde_json::to_writer(&mut body, &wire_body)
            .map_err(|_| TextResponseError::Transport(NativeHttpCause::RequestTooLarge))?;
        let mapped = HttpRequest::responses(&self.endpoint, &self.credential, body.into_bytes());
        let response = self
            .http
            .execute(
                mapped,
                binding.deadline.saturating_sub(elapsed),
                cancellation,
            )
            .await
            .map_err(|failure| {
                observed(
                    TextResponseError::Transport(failure.cause),
                    None,
                    failure.transport_request_id,
                )
            })?;
        if (500..=599).contains(&response.status) {
            let parsed = parse_unique_json(&response.body, self.config.schema.limits()).ok();
            let captured_response_id = parsed
                .as_ref()
                .and_then(response_id)
                .and_then(|id| ProviderRequestId::new(id).ok());
            let class = parsed
                .as_ref()
                .map_or(ProviderFailureClass::Unavailable, |json| {
                    classify_supplier_status(response.status, json)
                });
            return Err(observed(
                TextResponseError::Supplier(class),
                captured_response_id,
                response.transport_request_id,
            ));
        }
        let json =
            parse_unique_json(&response.body, self.config.schema.limits()).map_err(|_| {
                observed(
                    contract(TextContractCause::Json, None),
                    None,
                    response.transport_request_id.clone(),
                )
            })?;
        let captured_response_id =
            response_id(&json).and_then(|id| ProviderRequestId::new(id).ok());
        let failure = |error| {
            observed(
                error,
                captured_response_id.clone(),
                response.transport_request_id.clone(),
            )
        };
        if response.status != 200 {
            if response.status == 429 {
                record_429_classification(&json, response.transport_request_id.as_ref());
                if is_insufficient_quota(&json) {
                    return Err(failure(TextResponseError::QuotaExhausted));
                }
            }
            return Err(failure(TextResponseError::Supplier(
                classify_supplier_status(response.status, &json),
            )));
        }
        let usage =
            parse_usage(&json).ok_or_else(|| failure(contract(TextContractCause::Usage, None)))?;
        if usage.total_tokens > limits.max_tokens()
            || usage.total_tokens > limits.max_usage().quantity()
            || usage.output_tokens > u128::from(self.config.maximum_output_tokens)
        {
            return Err(failure(TextResponseError::UsageExceeded(Box::new(usage))));
        }
        if json.get("object").and_then(Value::as_str) != Some("response")
            || json.get("model").and_then(Value::as_str) != Some(self.config.model.as_str())
            || json.get("metadata") != Some(&metadata)
        {
            return Err(failure(contract(TextContractCause::Identity, Some(usage))));
        }
        let id = response_id(&json)
            .ok_or_else(|| failure(contract(TextContractCause::Identity, Some(usage))))?;
        let provider_request_id = ProviderRequestId::new(id)
            .map_err(|_| failure(contract(TextContractCause::Identity, Some(usage))))?;
        if json.get("status").and_then(Value::as_str) != Some("completed")
            || json.get("error").is_some_and(|value| !value.is_null())
            || json
                .get("incomplete_details")
                .is_some_and(|value| !value.is_null())
        {
            return Err(failure(contract(TextContractCause::Status, Some(usage))));
        }
        if json
            .get("text")
            .and_then(|text| text.get("format"))
            .map(without_null_description)
            != Some(self.config.schema.format())
        {
            return Err(failure(contract(TextContractCause::Schema, Some(usage))));
        }
        let output = parse_output(&json, &self.config.schema)
            .map_err(|cause| failure(contract(cause, Some(usage))))?;
        Ok(PreparedTextResponse {
            request,
            provider_request_id,
            transport_request_id: response.transport_request_id,
            usage,
            output: ValidatedTextOutput(output),
        })
    }
}

/// The response's own `resp_...` id, when it is a well-formed one.
fn response_id(json: &Value) -> Option<&str> {
    json.get("id").and_then(Value::as_str).filter(|id| {
        id.starts_with("resp_")
            && id.len() <= MAXIMUM_RESPONSE_ID_BYTES
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    })
}

/// The live API echoes the requested format with an extra `"description": null`; any other
/// difference from the format that was sent still refuses the response.
fn without_null_description(format: &Value) -> Value {
    let mut format = format.clone();
    if let Some(object) = format.as_object_mut()
        && object.get("description").is_some_and(Value::is_null)
    {
        object.remove("description");
    }
    format
}

fn observed(
    failure: TextResponseError,
    provider_request_id: Option<ProviderRequestId>,
    transport_request_id: Option<ProviderRequestId>,
) -> TextResponseError {
    let usage = failure.supplier_usage();
    TextResponseError::Observed {
        failure: Box::new(failure),
        provider_request_id,
        transport_request_id,
        usage: usage.map(Box::new),
    }
}

fn contract(cause: TextContractCause, usage: Option<TextTokenUsage>) -> TextResponseError {
    TextResponseError::Contract {
        cause,
        usage: usage.map(Box::new),
    }
}

struct WireResponsesRequest<'a> {
    model: &'a str,
    input: &'a str,
    max_output_tokens: u32,
    format: &'a Value,
    metadata: &'a Value,
    reasoning_effort: Option<ReasoningEffort>,
}

impl Serialize for WireResponsesRequest<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let len = if self.reasoning_effort.is_some() {
            8
        } else {
            7
        };
        let mut map = serializer.serialize_map(Some(len))?;
        map.serialize_entry("model", self.model)?;
        map.serialize_entry("input", self.input)?;
        map.serialize_entry("stream", &false)?;
        map.serialize_entry("store", &false)?;
        map.serialize_entry("max_output_tokens", &self.max_output_tokens)?;
        map.serialize_entry(
            "text",
            &WireTextFormat {
                format: self.format,
            },
        )?;
        map.serialize_entry("metadata", self.metadata)?;
        if let Some(effort) = self.reasoning_effort {
            map.serialize_entry(
                "reasoning",
                &WireReasoning {
                    effort: effort.wire_name(),
                },
            )?;
        }
        map.end()
    }
}

struct WireTextFormat<'a> {
    format: &'a Value,
}

impl Serialize for WireTextFormat<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry("format", self.format)?;
        map.end()
    }
}

struct WireReasoning {
    effort: &'static str,
}

impl Serialize for WireReasoning {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry("effort", self.effort)?;
        map.end()
    }
}

fn request_metadata(identity: RequestIdentity) -> Value {
    serde_json::json!({
        "df_operation": lowercase_hex(identity.operation.as_bytes()),
        "df_job": lowercase_hex(identity.job.as_bytes()),
        "df_generation": identity.generation.to_string(),
    })
}

fn parse_usage(json: &Value) -> Option<TextTokenUsage> {
    let usage = json.get("usage")?.as_object()?;
    if usage.keys().any(|key| {
        ![
            "input_tokens",
            "output_tokens",
            "total_tokens",
            "input_tokens_details",
            "output_tokens_details",
        ]
        .contains(&key.as_str())
    }) {
        return None;
    }
    let input = usage.get("input_tokens_details")?.as_object()?;
    let output = usage.get("output_tokens_details")?.as_object()?;
    if input
        .keys()
        .any(|key| !["cached_tokens", "cache_write_tokens"].contains(&key.as_str()))
        || output.keys().any(|key| key != "reasoning_tokens")
    {
        return None;
    }
    let number = |value: &Value| value.as_u64().map(u128::from);
    let input_tokens = number(usage.get("input_tokens")?)?;
    let output_tokens = number(usage.get("output_tokens")?)?;
    let total_tokens = number(usage.get("total_tokens")?)?;
    let cached_input_tokens = number(input.get("cached_tokens")?)?;
    let cache_write_tokens = match input.get("cache_write_tokens") {
        Some(value) => Some(number(value)?),
        None => None,
    };
    let reasoning_output_tokens = number(output.get("reasoning_tokens")?)?;
    if input_tokens.checked_add(output_tokens)? != total_tokens
        || cached_input_tokens.checked_add(cache_write_tokens.unwrap_or(0))? > input_tokens
        || reasoning_output_tokens > output_tokens
    {
        return None;
    }
    Some(TextTokenUsage {
        input_tokens,
        output_tokens,
        total_tokens,
        cached_input_tokens,
        cache_write_tokens,
        reasoning_output_tokens,
    })
}

fn parse_output(json: &Value, schema: &TextOutputSchema) -> Result<Value, TextContractCause> {
    let items = json
        .get("output")
        .and_then(Value::as_array)
        .ok_or(TextContractCause::Output)?;
    let mut text = None;
    for item in items {
        match item.get("type").and_then(Value::as_str) {
            Some("message")
                if item.get("role").and_then(Value::as_str) == Some("assistant")
                    && item.get("status").and_then(Value::as_str) == Some("completed") =>
            {
                let content = item
                    .get("content")
                    .and_then(Value::as_array)
                    .ok_or(TextContractCause::Output)?;
                for part in content {
                    match part.get("type").and_then(Value::as_str) {
                        Some("refusal") => return Err(TextContractCause::Refusal),
                        Some("output_text") if text.is_none() => {
                            if part.get("annotations").is_some_and(|value| {
                                value.as_array().is_none_or(|values| !values.is_empty())
                            }) {
                                return Err(TextContractCause::Output);
                            }
                            text = part.get("text").and_then(Value::as_str);
                            if text.is_none() {
                                return Err(TextContractCause::Output);
                            }
                        }
                        _ => return Err(TextContractCause::Output),
                    }
                }
            }
            // Reasoning is not published. Only the documented empty summary
            // profile is accepted; tools and other output families are refused.
            Some("reasoning")
                if item
                    .get("summary")
                    .and_then(Value::as_array)
                    .is_some_and(Vec::is_empty)
                    && item
                        .get("status")
                        .is_none_or(|status| status.as_str() == Some("completed")) => {}
            _ => return Err(TextContractCause::Output),
        }
    }
    let output = parse_unique_json(
        text.ok_or(TextContractCause::Output)?.as_bytes(),
        schema.limits(),
    )
    .map_err(|_| TextContractCause::Json)?;
    schema
        .validate_output(&output)
        .map_err(|error| match error {
            TextSchemaError::OutputMismatch => TextContractCause::Schema,
            _ => TextContractCause::Json,
        })?;
    Ok(output)
}

fn is_insufficient_quota(json: &Value) -> bool {
    let error = json.get("error");
    let code = error
        .and_then(|error| error.get("code"))
        .and_then(Value::as_str);
    let kind = error
        .and_then(|error| error.get("type"))
        .and_then(Value::as_str);
    [code, kind].into_iter().flatten().any(|reason| {
        matches!(
            reason,
            "insufficient_quota" | "billing_hard_limit_reached" | "credit_balance_exhausted"
        )
    })
}

/// Closed classification key for OpenAI HTTP 429 responses: `"insufficient_quota"` when the
/// account is out of quota/credit, `"rate_limited"` for transient rate limits.
fn classify_429_label(json: &Value) -> &'static str {
    if is_insufficient_quota(json) {
        "insufficient_quota"
    } else {
        "rate_limited"
    }
}

fn format_429_audit_line(json: &Value, transport_request_id: Option<&ProviderRequestId>) -> String {
    let classification = classify_429_label(json);
    let request_id = transport_request_id.map_or("-", ProviderRequestId::as_str);
    format!(
        "PROVIDER text_429 provider=openai operation=text_responses status=429 \
         classification={classification} request_id={request_id}"
    )
}

fn record_429_classification(json: &Value, transport_request_id: Option<&ProviderRequestId>) {
    df_observe::record_audit_line(
        "PROVIDER",
        format_429_audit_line(json, transport_request_id),
    );
}

fn classify_supplier_status(status: u16, json: &Value) -> ProviderFailureClass {
    let error = json.get("error");
    let code = error
        .and_then(|error| error.get("code"))
        .and_then(Value::as_str);
    // An account with no credit or quota left: waiting does not clear it (as the image backend
    // in df-imagery).
    let out_of_credit = is_insufficient_quota(json);
    match status {
        400 | 422 => ProviderFailureClass::InvalidRequest,
        401 | 403 => ProviderFailureClass::Denied,
        429 if out_of_credit => ProviderFailureClass::Denied,
        429 if code == Some("rate_limit_exceeded") => ProviderFailureClass::Capacity,
        500..=599 => ProviderFailureClass::Unavailable,
        _ => ProviderFailureClass::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    use serde_json::json;

    use df_model::checkpoint::{Basis, ContentDigest, ExecutionMode, JobId};
    use df_provider_api::{
        RequestBasis, RequestBinding, RequestLimits, RequestModality, RequestOwnerState,
        RequestUsage,
    };
    use df_types::{
        LocaleTag, OperationId, RecoveryEpoch, RevisionLabel, RunId, SessionId, SessionRevision,
        Usage, UsageUnit,
    };

    use super::*;
    use crate::{CandidateRouteId, TextSchemaLimits, registered_text_provider};

    #[test]
    fn an_account_out_of_credit_is_denied_not_retried_as_capacity() {
        for error in [
            json!({"code": "credit_balance_exhausted", "type": "insufficient_quota"}),
            json!({"code": "insufficient_quota"}),
            json!({"code": "billing_hard_limit_reached"}),
            json!({"code": null, "type": "insufficient_quota"}),
        ] {
            assert_eq!(
                classify_supplier_status(429, &json!({ "error": error })),
                ProviderFailureClass::Denied
            );
        }
        assert_eq!(
            classify_supplier_status(429, &json!({"error": {"code": "rate_limit_exceeded"}})),
            ProviderFailureClass::Capacity
        );
        assert_eq!(
            classify_supplier_status(429, &json!({})),
            ProviderFailureClass::Unknown
        );
    }

    #[test]
    fn http_429_audit_classification_separates_insufficient_quota_from_rate_limited() {
        let quota = json!({
            "error": {
                "code": "insufficient_quota",
                "type": "insufficient_quota",
                "message": "You exceeded your current quota."
            }
        });
        assert_eq!(classify_429_label(&quota), "insufficient_quota");
        let quota_line = format_429_audit_line(&quota, None);
        assert!(
            quota_line.contains("classification=insufficient_quota"),
            "{quota_line}"
        );
        assert!(
            !quota_line.contains("You exceeded"),
            "must never leak raw supplier message: {quota_line}"
        );

        let rate = json!({"error": {"code": "rate_limit_exceeded", "type": "requests"}});
        assert_eq!(classify_429_label(&rate), "rate_limited");
        let rate_line = format_429_audit_line(&rate, None);
        assert!(
            rate_line.contains("classification=rate_limited"),
            "{rate_line}"
        );
    }

    async fn submit_wire_response(reply: Vec<u8>) -> TextResponseError {
        let schema = TextOutputSchema::new(
            "reply",
            concat!(
                r#"{"type":"object","properties":{"ok":{"type":"boolean"}},"#,
                r#""required":["ok"],"additionalProperties":false}"#,
            )
            .as_bytes(),
            TextSchemaLimits {
                maximum_schema_bytes: 4096,
                maximum_depth: 32,
                maximum_nodes: 2048,
            },
        )
        .unwrap();
        let make_binding = || RequestBinding {
            identity: RequestIdentity {
                basis: Basis {
                    session: SessionId::from_bytes(&[1; 16]).unwrap(),
                    run: RunId::from_bytes(&[2; 16]).unwrap(),
                    revision: SessionRevision::new(RecoveryEpoch::new(1).unwrap(), 2),
                },
                job: JobId::from_bytes(&[3; 16]).unwrap(),
                operation: OperationId::from_bytes(&[4; 16]).unwrap(),
                generation: 7,
            },
            semantic_basis: RequestBasis {
                modality: RequestModality::Text,
                source: ContentDigest([5; 32]),
                rights_revision: RevisionLabel::new(Some("rights")).unwrap(),
                output_format_revision: RevisionLabel::new(Some("format")).unwrap(),
                semantic: TextSemantics {
                    locale: LocaleTag::parse("en-US").unwrap(),
                    context: "context".to_owned(),
                    output_schema: schema.clone(),
                },
            },
            mode: ExecutionMode::Live,
            deadline: Duration::from_secs(2),
        };
        let current = make_binding();
        let owner = || RequestOwnerState {
            current: Some(&current),
            elapsed: Duration::ZERO,
            cancelled: false,
        };
        let request = TextRequest::new(
            make_binding(),
            b"hello",
            RequestUsage::new(1, Duration::ZERO, Usage::new(1, UsageUnit::Token)),
            RequestLimits::new(
                4096,
                100,
                Duration::from_secs(2),
                Usage::new(100, UsageUnit::Token),
            )
            .unwrap(),
            owner(),
        )
        .unwrap();
        let http_limits = NativeHttpLimits {
            connect_timeout: Duration::from_secs(2),
            read_timeout: Duration::from_secs(2),
            total_timeout: Duration::from_secs(2),
            maximum_request_bytes: 16_384,
            maximum_response_bytes: 16_384,
            maximum_header_bytes: 4096,
            maximum_chunks: 1024,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = socket.read(&mut buf);
            let _ = socket.write_all(&reply);
        });
        let provider = registered_text_provider(
            CandidateRouteId::OpenAiResponsesText,
            TextProviderConfig::new("gpt-5.4", schema, 50).unwrap(),
            "owned-key",
            http_limits,
        )
        .unwrap()
        .for_loopback_fixture(address)
        .unwrap();
        let error = provider
            .submit(&request, owner(), std::future::pending())
            .await
            .unwrap_err();
        server.join().unwrap();
        error
    }

    #[tokio::test(flavor = "current_thread")]
    async fn text_provider_classifies_429_insufficient_quota_as_quota_exhausted() {
        let body = serde_json::to_vec(&json!({
            "error": {
                "code": "insufficient_quota",
                "type": "insufficient_quota",
                "message": "quota exhausted"
            }
        }))
        .unwrap();
        let wire = format!(
            "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let mut reply = wire.into_bytes();
        reply.extend_from_slice(&body);
        let error = submit_wire_response(reply).await;
        assert!(matches!(error.failure(), TextResponseError::QuotaExhausted));
        assert_eq!(error.failure_class(), ProviderFailureClass::Denied);
        assert!(error.to_string().contains("insufficient_quota"), "{error}");
    }

    #[test]
    fn cloudflare_and_gateway_5xx_are_classified_as_unavailable() {
        for status in [500, 502, 503, 504, 520, 522, 524] {
            assert_eq!(
                classify_supplier_status(status, &Value::Null),
                ProviderFailureClass::Unavailable,
                "status {status} should be transient/unavailable"
            );
            assert_eq!(
                classify_supplier_status(status, &json!({})),
                ProviderFailureClass::Unavailable,
                "status {status} with empty JSON should be transient/unavailable"
            );
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn text_provider_treats_520_empty_and_5xx_html_responses_as_unavailable() {
        for wire_response in [
            "HTTP/1.1 520 Origin Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            concat!(
                "HTTP/1.1 522 Connection Timed Out\r\n",
                "Content-Type: text/html\r\nContent-Length: 13\r\n",
                "Connection: close\r\n\r\n<html></html>",
            ),
            concat!(
                "HTTP/1.1 524 A Timeout Occurred\r\n",
                "Content-Type: text/html; charset=utf-8\r\nContent-Length: 13\r\n",
                "Connection: close\r\n\r\n<html></html>",
            ),
        ] {
            let error = submit_wire_response(wire_response.as_bytes().to_vec()).await;
            assert_eq!(
                error.failure_class(),
                ProviderFailureClass::Unavailable,
                "response {wire_response:?} -> {error:?}"
            );
            assert!(matches!(
                error.failure(),
                TextResponseError::Supplier(ProviderFailureClass::Unavailable)
            ));
        }
    }
}
