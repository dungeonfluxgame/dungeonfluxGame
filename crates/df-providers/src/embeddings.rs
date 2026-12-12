//! Text embeddings for the story memory: one bounded `POST /v1/embeddings` per batch through the
//! shared native transport (no redirects, no proxy, no resend; the credential, the texts and the
//! vectors are never logged or placed in errors). The model is the caller's: the story memory
//! stores 1536-dimension vectors, so only a model that can return that width is accepted, and the
//! request always asks for it.

use std::{fmt, net::SocketAddr, time::Duration};

use serde_json::{Value, json};

use df_knowledge::memory::{EmbeddingPort, MemoryError, MemoryFuture, StorageCause};

use crate::native_http::{NativeHttp, is_loopback_socket, is_valid_credential};
use crate::{HttpRequest, NativeHttpCause, ProviderLimits, refusal_may_be_billed};

const LIVE_ENDPOINT: &str = "https://api.openai.com/v1/embeddings";
/// The width of every vector this adapter returns.
pub const EMBEDDING_DIMENSIONS: usize = 1536;
/// The default model.
pub const EMBEDDING_MODEL_SMALL: &str = "text-embedding-3-small";
/// The most texts of one call.
pub const EMBEDDING_MAXIMUM_INPUTS: usize = 64;
/// The longest text of one call, in characters (about 2000 tokens, far under the model's cap).
pub const EMBEDDING_MAXIMUM_INPUT_CHARACTERS: usize = 8000;
/// The largest request body sent, in bytes. A full batch is 64 texts of 8000 characters; at up
/// to six JSON bytes per character (an escaped control character) that is about 3 MB, which the
/// old 1 MiB refused after local validation had accepted it.
const MAXIMUM_REQUEST_BYTES: usize = 16 * 1024 * 1024;
/// The largest answer kept, in bytes (a full batch of vectors is about 2 MB of JSON).
const MAXIMUM_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
/// The models that take a `dimensions` argument and so can return 1536 values.
const MODELS: [&str; 2] = ["text-embedding-3-small", "text-embedding-3-large"];

/// Where the adapter sends calls.
pub struct EmbeddingConfig {
    fixture: Option<SocketAddr>,
}

impl EmbeddingConfig {
    pub fn live() -> Self {
        Self { fixture: None }
    }

    /// A literal loopback socket for tests.
    pub fn loopback_fixture(address: SocketAddr) -> Result<Self, EmbeddingError> {
        if !is_loopback_socket(address) {
            return Err(EmbeddingError::InvalidRequest);
        }
        Ok(Self {
            fixture: Some(address),
        })
    }
}

/// Why no vectors came back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbeddingError {
    /// The request failed local validation and nothing was sent.
    InvalidRequest,
    Unauthorized,
    RateLimited,
    Provider(u16),
    Transport(NativeHttpCause),
    /// The answer was not one finite vector of the right width per text.
    Output,
}

impl EmbeddingError {
    /// Whether the request left this machine (and so may have been billed). A transport refusal
    /// counts as sent unless the transport refused it before sending (an oversized body, a
    /// disabled provider, an invalid endpoint or configuration).
    pub const fn was_sent(self) -> bool {
        match self {
            Self::InvalidRequest => false,
            Self::Transport(cause) => refusal_may_be_billed(cause),
            _ => true,
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::Unauthorized => "unauthorized",
            Self::RateLimited => "rate_limited",
            Self::Provider(_) => "provider_error",
            Self::Transport(_) => "transport",
            Self::Output => "bad_output",
        }
    }
}

impl fmt::Display for EmbeddingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.key())
    }
}

impl std::error::Error for EmbeddingError {}

/// One answered batch.
#[derive(Clone, PartialEq)]
pub struct EmbeddingBatch {
    /// One vector per input, in input order.
    pub vectors: Vec<Vec<f32>>,
    /// The supplier-reported input tokens, when it reported them.
    pub prompt_tokens: Option<u64>,
    /// The model identifier the supplier answered with.
    pub model: String,
}

impl fmt::Debug for EmbeddingBatch {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EmbeddingBatch")
            .field("vectors", &self.vectors.len())
            .field("prompt_tokens", &self.prompt_tokens)
            .finish_non_exhaustive()
    }
}

pub struct NativeEmbeddingProvider {
    endpoint: String,
    credential: String,
    model: String,
    default_deadline: Duration,
    http: NativeHttp,
}

impl fmt::Debug for NativeEmbeddingProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeEmbeddingProvider")
            .finish_non_exhaustive()
    }
}

impl NativeEmbeddingProvider {
    /// `total_timeout` bounds each call, including the response body.
    pub fn new(
        config: EmbeddingConfig,
        credential: &str,
        model: &str,
        total_timeout: Duration,
    ) -> Result<Self, EmbeddingError> {
        if !is_valid_credential(credential) || !MODELS.contains(&model) {
            return Err(EmbeddingError::InvalidRequest);
        }
        let limits =
            ProviderLimits::new(total_timeout, MAXIMUM_REQUEST_BYTES, MAXIMUM_RESPONSE_BYTES)
                .build();
        let http = NativeHttp::new(limits, config.fixture.is_some())
            .map_err(|_| EmbeddingError::InvalidRequest)?;
        Ok(Self {
            endpoint: config.fixture.map_or_else(
                || LIVE_ENDPOINT.to_owned(),
                |address| format!("http://{address}/v1/embeddings"),
            ),
            credential: credential.to_owned(),
            model: model.to_owned(),
            default_deadline: total_timeout,
            http,
        })
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    /// The vectors of `inputs`, in order. One call, never retried.
    pub async fn embed(
        &self,
        inputs: &[String],
        deadline: Duration,
    ) -> Result<EmbeddingBatch, EmbeddingError> {
        let body = request_body(&self.model, inputs)?;
        let request = HttpRequest::bearer_native(
            &self.endpoint,
            &self.credential,
            "application/json".to_owned(),
            body,
        )
        .with_operation("embeddings");
        let response = self
            .http
            .execute(request, deadline, std::future::pending())
            .await
            .map_err(|failure| EmbeddingError::Transport(failure.cause))?;
        match response.status {
            200 => {}
            401 | 403 => return Err(EmbeddingError::Unauthorized),
            429 => return Err(EmbeddingError::RateLimited),
            status => return Err(EmbeddingError::Provider(status)),
        }
        parse_response(&response.body, inputs.len())
    }

    /// Embeds a batch of texts through the [`EmbeddingPort`] error contract, preserving `None`
    /// slots for blank entries and splitting large inputs into bounded provider batches.
    pub async fn embed_texts(&self, texts: &[&str]) -> Result<Vec<Option<Vec<f32>>>, MemoryError> {
        let mut results: Vec<Option<Vec<f32>>> = vec![None; texts.len()];
        let non_empty: Vec<(usize, String)> = texts
            .iter()
            .enumerate()
            .filter(|(_, text)| !text.trim().is_empty())
            .map(|(index, text)| (index, (*text).to_owned()))
            .collect();
        for chunk in non_empty.chunks(EMBEDDING_MAXIMUM_INPUTS) {
            let inputs: Vec<String> = chunk.iter().map(|(_, text)| text.clone()).collect();
            let batch = self
                .embed(&inputs, self.default_deadline)
                .await
                .map_err(map_embedding_error)?;
            for ((index, _), vector) in chunk.iter().zip(batch.vectors) {
                if vector.len() != EMBEDDING_DIMENSIONS {
                    return Err(MemoryError::InvalidEmbeddingDimensions {
                        expected: EMBEDDING_DIMENSIONS,
                        actual: vector.len(),
                    });
                }
                if let Some(slot) = results.get_mut(*index) {
                    *slot = Some(vector);
                }
            }
        }
        Ok(results)
    }

    fn run_blocking<T, F>(&self, future: F) -> Result<T, MemoryError>
    where
        T: Send,
        F: std::future::Future<Output = Result<T, MemoryError>> + Send,
    {
        let execute = move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| MemoryError::Storage {
                    cause: StorageCause::BackendUnavailable,
                    detail: format!("embedding runtime init failed: {error}"),
                })?;
            runtime.block_on(future)
        };
        if tokio::runtime::Handle::try_current().is_ok() {
            std::thread::scope(|scope| {
                scope
                    .spawn(execute)
                    .join()
                    .map_err(|_| MemoryError::Storage {
                        cause: StorageCause::BackendUnavailable,
                        detail: "embedding worker thread panicked".to_owned(),
                    })?
            })
        } else {
            execute()
        }
    }
}

impl EmbeddingPort for NativeEmbeddingProvider {
    fn dimensions(&self) -> usize {
        EMBEDDING_DIMENSIONS
    }

    fn embed(&self, text: &str) -> Result<Option<Vec<f32>>, MemoryError> {
        if text.trim().is_empty() {
            return Ok(None);
        }
        let mut batch = self.run_blocking(self.embed_texts(&[text]))?;
        Ok(batch.pop().flatten())
    }

    fn embed_batch(&self, texts: &[&str]) -> Result<Vec<Option<Vec<f32>>>, MemoryError> {
        if texts.iter().all(|text| text.trim().is_empty()) {
            return Ok(vec![None; texts.len()]);
        }
        self.run_blocking(self.embed_texts(texts))
    }

    fn embed_async<'a>(&'a self, text: &'a str) -> MemoryFuture<'a, Option<Vec<f32>>> {
        if text.trim().is_empty() {
            return Box::pin(async { Ok(None) });
        }
        let input = text.to_owned();
        Box::pin(async move {
            let batch = self
                .embed(&[input], self.default_deadline)
                .await
                .map_err(map_embedding_error)?;
            let Some(vector) = batch.vectors.into_iter().next() else {
                return Ok(None);
            };
            if vector.len() != EMBEDDING_DIMENSIONS {
                return Err(MemoryError::InvalidEmbeddingDimensions {
                    expected: EMBEDDING_DIMENSIONS,
                    actual: vector.len(),
                });
            }
            Ok(Some(vector))
        })
    }
}

fn map_embedding_error(error: EmbeddingError) -> MemoryError {
    let cause = match error {
        EmbeddingError::InvalidRequest => StorageCause::Serialization,
        EmbeddingError::Unauthorized => StorageCause::PermissionDenied,
        EmbeddingError::RateLimited
        | EmbeddingError::Provider(_)
        | EmbeddingError::Transport(_) => StorageCause::BackendUnavailable,
        EmbeddingError::Output => StorageCause::Deserialization,
    };
    MemoryError::Storage {
        cause,
        detail: error.key().to_owned(),
    }
}

fn request_body(model: &str, inputs: &[String]) -> Result<Vec<u8>, EmbeddingError> {
    if inputs.is_empty()
        || inputs.len() > EMBEDDING_MAXIMUM_INPUTS
        || inputs.iter().any(|text| {
            text.trim().is_empty() || text.chars().count() > EMBEDDING_MAXIMUM_INPUT_CHARACTERS
        })
    {
        return Err(EmbeddingError::InvalidRequest);
    }
    serde_json::to_vec(&json!({
        "model": model,
        "input": inputs,
        "dimensions": EMBEDDING_DIMENSIONS,
        "encoding_format": "float",
    }))
    .map_err(|_| EmbeddingError::InvalidRequest)
}

fn parse_response(body: &[u8], expected: usize) -> Result<EmbeddingBatch, EmbeddingError> {
    let value: Value = serde_json::from_slice(body).map_err(|_| EmbeddingError::Output)?;
    let data = value
        .get("data")
        .and_then(Value::as_array)
        .filter(|data| data.len() == expected)
        .ok_or(EmbeddingError::Output)?;
    let mut vectors: Vec<Option<Vec<f32>>> = vec![None; expected];
    for item in data {
        let index = item
            .get("index")
            .and_then(Value::as_u64)
            .and_then(|index| usize::try_from(index).ok())
            .filter(|index| *index < expected)
            .ok_or(EmbeddingError::Output)?;
        let numbers = item
            .get("embedding")
            .and_then(Value::as_array)
            .filter(|numbers| numbers.len() == EMBEDDING_DIMENSIONS)
            .ok_or(EmbeddingError::Output)?;
        let mut vector = Vec::with_capacity(EMBEDDING_DIMENSIONS);
        for number in numbers {
            let number = number.as_f64().ok_or(EmbeddingError::Output)?;
            if !number.is_finite() {
                return Err(EmbeddingError::Output);
            }
            vector.push(number as f32);
        }
        if vectors[index].replace(vector).is_some() {
            return Err(EmbeddingError::Output);
        }
    }
    Ok(EmbeddingBatch {
        vectors: vectors
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or(EmbeddingError::Output)?,
        prompt_tokens: value
            .get("usage")
            .and_then(|usage| {
                usage
                    .get("prompt_tokens")
                    .or_else(|| usage.get("total_tokens"))
            })
            .and_then(Value::as_u64),
        model: value
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .chars()
            .take(64)
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_keys_are_stable_and_display_prints_the_key() {
        let keys = [
            (EmbeddingError::InvalidRequest, "invalid_request"),
            (EmbeddingError::Unauthorized, "unauthorized"),
            (EmbeddingError::RateLimited, "rate_limited"),
            (EmbeddingError::Provider(500), "provider_error"),
            (
                EmbeddingError::Transport(NativeHttpCause::Unknown),
                "transport",
            ),
            (EmbeddingError::Output, "bad_output"),
        ];
        for (error, key) in keys {
            assert_eq!(error.key(), key);
            assert_eq!(error.to_string(), key);
        }
    }

    #[test]
    fn disabled_provider_is_not_sent() {
        assert!(!EmbeddingError::Transport(NativeHttpCause::ProviderDisabled).was_sent());
        assert!(EmbeddingError::Transport(NativeHttpCause::Deadline).was_sent());
    }

    #[test]
    fn a_body_the_transport_refused_before_sending_was_not_sent() {
        assert!(!EmbeddingError::Transport(NativeHttpCause::RequestTooLarge).was_sent());
        assert!(!EmbeddingError::Transport(NativeHttpCause::InvalidLimits).was_sent());
    }

    #[test]
    fn a_full_batch_of_the_longest_escaped_texts_fits_the_request_bound() {
        let text = "\u{1}".repeat(EMBEDDING_MAXIMUM_INPUT_CHARACTERS);
        let inputs = vec![text; EMBEDDING_MAXIMUM_INPUTS];
        let body = request_body(EMBEDDING_MODEL_SMALL, &inputs).unwrap();
        assert!(
            body.len() > 1024 * 1024,
            "the batch exceeds the old 1 MiB bound"
        );
        assert!(body.len() <= MAXIMUM_REQUEST_BYTES);
    }

    fn answer(indexes: &[usize], width: usize) -> Vec<u8> {
        let data: Vec<Value> = indexes
            .iter()
            .map(|index| json!({"index": index, "embedding": vec![0.25_f64; width]}))
            .collect();
        serde_json::to_vec(&json!({
            "data": data,
            "model": "text-embedding-3-small",
            "usage": {"prompt_tokens": 17, "total_tokens": 17},
        }))
        .unwrap()
    }

    #[test]
    fn the_request_names_the_model_the_width_and_the_texts() {
        let body = request_body(
            EMBEDDING_MODEL_SMALL,
            &["Marek owns the warehouse.".to_owned()],
        )
        .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["model"], EMBEDDING_MODEL_SMALL);
        assert_eq!(value["dimensions"], 1536);
        assert_eq!(value["input"][0], "Marek owns the warehouse.");
    }

    #[test]
    fn empty_oversized_and_blank_inputs_are_refused_before_anything_is_sent() {
        assert_eq!(request_body("m", &[]), Err(EmbeddingError::InvalidRequest));
        assert_eq!(
            request_body("m", &["  ".to_owned()]),
            Err(EmbeddingError::InvalidRequest)
        );
        assert_eq!(
            request_body("m", &["x".repeat(EMBEDDING_MAXIMUM_INPUT_CHARACTERS + 1)]),
            Err(EmbeddingError::InvalidRequest)
        );
        let many = vec!["x".to_owned(); EMBEDDING_MAXIMUM_INPUTS + 1];
        assert_eq!(
            request_body("m", &many),
            Err(EmbeddingError::InvalidRequest)
        );
        assert!(!EmbeddingError::InvalidRequest.was_sent());
        assert!(EmbeddingError::Provider(500).was_sent());
    }

    #[test]
    fn an_answer_is_put_back_in_input_order_with_its_reported_tokens() {
        let batch = parse_response(&answer(&[1, 0], EMBEDDING_DIMENSIONS), 2).unwrap();
        assert_eq!(batch.vectors.len(), 2);
        assert_eq!(batch.prompt_tokens, Some(17));
        assert_eq!(batch.model, "text-embedding-3-small");
    }

    #[test]
    fn a_short_repeated_or_missing_vector_is_refused() {
        assert_eq!(
            parse_response(&answer(&[0], 3), 1).unwrap_err(),
            EmbeddingError::Output
        );
        assert_eq!(
            parse_response(&answer(&[0, 0], EMBEDDING_DIMENSIONS), 2).unwrap_err(),
            EmbeddingError::Output
        );
        assert_eq!(
            parse_response(&answer(&[0], EMBEDDING_DIMENSIONS), 2).unwrap_err(),
            EmbeddingError::Output
        );
        assert_eq!(
            parse_response(b"not json", 1).unwrap_err(),
            EmbeddingError::Output
        );
    }

    #[test]
    fn only_models_that_can_return_the_stored_width_are_accepted() {
        let config = || EmbeddingConfig::live();
        let second = Duration::from_secs(1);
        assert!(
            NativeEmbeddingProvider::new(config(), "key", "text-embedding-ada-002", second)
                .is_err()
        );
        assert!(NativeEmbeddingProvider::new(config(), "", EMBEDDING_MODEL_SMALL, second).is_err());
        assert!(
            NativeEmbeddingProvider::new(config(), "key", EMBEDDING_MODEL_SMALL, second).is_ok()
        );
    }

    fn spawn_loopback_fixture(
        status: u16,
        body: Vec<u8>,
    ) -> (SocketAddr, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let address = listener.local_addr().expect("local addr");
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept loopback client");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("read timeout");
            let mut buffer = Vec::new();
            let mut chunk = [0_u8; 4096];
            let mut content_length: Option<usize> = None;
            let mut header_end: Option<usize> = None;
            loop {
                let count = stream.read(&mut chunk).expect("read request");
                if count == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..count]);
                if header_end.is_none()
                    && let Some(pos) = buffer.windows(4).position(|window| window == b"\r\n\r\n")
                {
                    header_end = Some(pos + 4);
                    let headers = String::from_utf8_lossy(&buffer[..pos]);
                    for line in headers.lines() {
                        if let Some((name, value)) = line.split_once(':')
                            && name.trim().eq_ignore_ascii_case("content-length")
                        {
                            content_length = value.trim().parse::<usize>().ok();
                        }
                    }
                }
                if let Some(end) = header_end {
                    let expected = content_length.unwrap_or(0);
                    if buffer.len() >= end + expected {
                        break;
                    }
                }
            }
            write!(
                stream,
                "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .expect("write response headers");
            stream.write_all(&body).expect("write response body");
        });
        (address, handle)
    }

    #[tokio::test]
    async fn embedding_port_embed_texts_and_async_via_loopback_fixture() {
        let payload = answer(&[1, 0], EMBEDDING_DIMENSIONS);
        let (address, server) = spawn_loopback_fixture(200, payload);
        let config = EmbeddingConfig::loopback_fixture(address).expect("loopback config");
        let provider = NativeEmbeddingProvider::new(
            config,
            "test-token",
            EMBEDDING_MODEL_SMALL,
            Duration::from_secs(5),
        )
        .expect("provider");

        let port: &dyn EmbeddingPort = &provider;
        assert_eq!(port.dimensions(), EMBEDDING_DIMENSIONS);

        let batch = provider
            .embed_texts(&["Marek guards the pier.", "   ", "Lanterns burn blue."])
            .await
            .expect("embed_texts");
        server.join().expect("server thread");

        assert_eq!(batch.len(), 3);
        assert_eq!(batch[0].as_ref().map(Vec::len), Some(EMBEDDING_DIMENSIONS));
        assert!(batch[1].is_none(), "blank texts map cleanly to None");
        assert_eq!(batch[2].as_ref().map(Vec::len), Some(EMBEDDING_DIMENSIONS));
    }

    #[tokio::test]
    async fn embedding_port_embed_async_and_sync_batch_work_with_loopback_fixture() {
        let (address_async, server_async) =
            spawn_loopback_fixture(200, answer(&[0], EMBEDDING_DIMENSIONS));
        let provider_async = NativeEmbeddingProvider::new(
            EmbeddingConfig::loopback_fixture(address_async).expect("loopback config"),
            "test-token",
            EMBEDDING_MODEL_SMALL,
            Duration::from_secs(5),
        )
        .expect("provider");
        let port_async: &dyn EmbeddingPort = &provider_async;
        let single = port_async
            .embed_async("Salt lantern harbor")
            .await
            .expect("embed_async");
        server_async.join().expect("async server");
        assert_eq!(single.as_ref().map(Vec::len), Some(EMBEDDING_DIMENSIONS));
        assert_eq!(port_async.embed_async("   ").await.expect("blank"), None);

        let (address_sync, server_sync) =
            spawn_loopback_fixture(200, answer(&[0, 1], EMBEDDING_DIMENSIONS));
        let provider_sync = NativeEmbeddingProvider::new(
            EmbeddingConfig::loopback_fixture(address_sync).expect("loopback config"),
            "test-token",
            EMBEDDING_MODEL_SMALL,
            Duration::from_secs(5),
        )
        .expect("provider");
        let port_sync: &dyn EmbeddingPort = &provider_sync;
        let synced = port_sync
            .embed_batch(&["first fact", "", "second fact"])
            .expect("embed_batch");
        server_sync.join().expect("sync server");
        assert_eq!(synced.len(), 3);
        assert_eq!(synced[0].as_ref().map(Vec::len), Some(EMBEDDING_DIMENSIONS));
        assert!(synced[1].is_none());
        assert_eq!(synced[2].as_ref().map(Vec::len), Some(EMBEDDING_DIMENSIONS));
    }

    #[tokio::test]
    async fn embedding_port_maps_provider_errors_into_memory_error() {
        let (address, server) = spawn_loopback_fixture(401, b"{}".to_vec());
        let provider = NativeEmbeddingProvider::new(
            EmbeddingConfig::loopback_fixture(address).expect("loopback config"),
            "test-token",
            EMBEDDING_MODEL_SMALL,
            Duration::from_secs(5),
        )
        .expect("provider");
        let port: &dyn EmbeddingPort = &provider;
        let error = port
            .embed_async("secret harbor")
            .await
            .expect_err("unauthorized maps to MemoryError");
        server.join().expect("server");
        assert_eq!(
            error,
            MemoryError::Storage {
                cause: StorageCause::PermissionDenied,
                detail: "unauthorized".to_owned(),
            }
        );

        assert_eq!(
            map_embedding_error(EmbeddingError::Output),
            MemoryError::Storage {
                cause: StorageCause::Deserialization,
                detail: "bad_output".to_owned(),
            }
        );
        assert_eq!(
            map_embedding_error(EmbeddingError::RateLimited),
            MemoryError::Storage {
                cause: StorageCause::BackendUnavailable,
                detail: "rate_limited".to_owned(),
            }
        );
    }
}
