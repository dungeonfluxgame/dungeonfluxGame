//! OpenAI Images API client (`gpt-image-1` / ChatGPT image generation and edit pipeline).
//!
//! Calls `POST {base_url}/images/generations` when no base/reference pictures are attached, and
//! `POST {base_url}/images/edits` (multipart/form-data with `image[]` parts) when editing a base
//! picture or conditioning on reference pictures. Respects the crate's OpenAI safety kill switches
//! (`DISABLE_OPENAI_API_VARIABLE`, `CODEX_MODE_VARIABLE`), disables redirects and proxies, and
//! never logs or leaks credentials.

use std::fmt;
use std::time::Duration;

use base64::Engine as _;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::Value;

use crate::native_http::{
    CODEX_MODE_VARIABLE, DISABLE_OPENAI_API_VARIABLE, MAXIMUM_BODY_BYTES, MAXIMUM_EXCHANGE_TIME,
    ProviderLimits, hardened_client_builder, is_valid_credential,
};

/// The backend selector key for `DF_IMAGERY_BACKEND=openai`.
pub const OPENAI_IMAGE_BACKEND: &str = "openai";
/// Default ChatGPT/OpenAI image generation model.
pub const OPENAI_IMAGE_DEFAULT_MODEL: &str = "gpt-image-2.6-flare";
/// Default OpenAI API base URL (overridable for local fakes or proxies).
pub const OPENAI_IMAGE_DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
/// Multipart boundary prefix (ASCII, safe against random PNG bytes).
const MULTIPART_BOUNDARY: &str = "----DungeonFluxOpenAiImageBoundary7f3a9c2e";

/// Configuration for [`OpenAiImageClient`].
#[derive(Clone, PartialEq, Eq)]
pub struct OpenAiImageConfig {
    api_key: String,
    model: String,
    base_url: String,
}

impl fmt::Debug for OpenAiImageConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OpenAiImageConfig")
            .field("api_key", &"<redacted>")
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .finish()
    }
}

impl OpenAiImageConfig {
    /// Builds and validates a configuration. `base_url` must be `https://...` or loopback
    /// `http://`.
    pub fn new(
        api_key: impl Into<String>,
        model: impl Into<String>,
        base_url: impl Into<String>,
    ) -> Result<Self, OpenAiImageError> {
        let api_key = api_key.into();
        if !is_valid_credential(&api_key) {
            return Err(OpenAiImageError::new(
                OpenAiImageCause::InvalidConfig,
                "OpenAI image API key is missing or contains invalid characters",
            ));
        }
        let model = model.into().trim().to_owned();
        if model.is_empty() {
            return Err(OpenAiImageError::new(
                OpenAiImageCause::InvalidConfig,
                "OpenAI image model name must not be empty",
            ));
        }
        let base_url = base_url.into().trim().trim_end_matches('/').to_owned();
        let allowed_scheme = base_url.starts_with("https://")
            || base_url.starts_with("http://127.0.0.1:")
            || base_url.starts_with("http://localhost:")
            || base_url.starts_with("http://[::1]:");
        if !allowed_scheme {
            return Err(OpenAiImageError::new(
                OpenAiImageCause::InvalidConfig,
                "OpenAI image base URL must use https:// (or loopback http:// for local tests)",
            ));
        }
        Ok(Self {
            api_key,
            model,
            base_url,
        })
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }
}

/// One input image attached to an OpenAI `/images/edits` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenAiImageInput {
    pub filename: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

/// Request sent to [`OpenAiImageClient::generate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenAiImageRequest {
    pub prompt: String,
    /// One of OpenAI's supported `gpt-image-1` sizes: `"1024x1024"`, `"1536x1024"`, `"1024x1536"`.
    pub size: String,
    /// Empty for text-to-image (`/images/generations`); non-empty for `/images/edits`.
    pub images: Vec<OpenAiImageInput>,
}

/// Output returned by [`OpenAiImageClient::generate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenAiImageOutput {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
}

/// Closed failure categories for OpenAI image calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenAiImageCause {
    InvalidConfig,
    BlockedByPolicy,
    InvalidRequest,
    Timeout,
    ApiStatus(u16),
    Transport,
    Malformed,
}

impl OpenAiImageCause {
    pub fn key(self) -> &'static str {
        match self {
            Self::InvalidConfig => "invalid_config",
            Self::BlockedByPolicy => "blocked_by_policy",
            Self::InvalidRequest => "invalid_request",
            Self::Timeout => "timeout",
            Self::ApiStatus(_) => "api_status",
            Self::Transport => "transport",
            Self::Malformed => "malformed",
        }
    }
}

/// Error returned by [`OpenAiImageClient`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenAiImageError {
    pub cause: OpenAiImageCause,
    pub detail: String,
}

impl OpenAiImageError {
    pub fn new(cause: OpenAiImageCause, detail: impl Into<String>) -> Self {
        Self {
            cause,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for OpenAiImageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.cause.key(), self.detail)
    }
}

impl std::error::Error for OpenAiImageError {}

/// Native HTTP client for the OpenAI Images API (`gpt-image-1`).
#[derive(Debug, Clone)]
pub struct OpenAiImageClient {
    config: OpenAiImageConfig,
    client: Result<reqwest::Client, String>,
}

impl OpenAiImageClient {
    pub fn new(config: OpenAiImageConfig) -> Self {
        let limits = ProviderLimits::new(
            MAXIMUM_EXCHANGE_TIME,
            MAXIMUM_BODY_BYTES,
            MAXIMUM_BODY_BYTES,
        )
        .build();
        let https_only = !is_loopback_base_url(&config.base_url);
        let client = hardened_client_builder(&limits, https_only)
            .build()
            .map_err(|error| error.to_string());
        Self { config, client }
    }

    pub fn config(&self) -> &OpenAiImageConfig {
        &self.config
    }

    /// Generates or edits one PNG image within `deadline`.
    pub async fn generate(
        &self,
        request: &OpenAiImageRequest,
        deadline: Duration,
    ) -> Result<OpenAiImageOutput, OpenAiImageError> {
        check_openai_policy(&self.config.base_url)?;
        if request.prompt.trim().is_empty() {
            return Err(OpenAiImageError::new(
                OpenAiImageCause::InvalidRequest,
                "image prompt must not be empty",
            ));
        }
        if request.prompt.chars().count() > crate::IMAGE_EDIT_MAXIMUM_PROMPT_CHARACTERS {
            return Err(OpenAiImageError::new(
                OpenAiImageCause::InvalidRequest,
                "image prompt exceeds OpenAI maximum length",
            ));
        }
        let client = self.client.as_ref().map_err(|error| {
            OpenAiImageError::new(
                OpenAiImageCause::Transport,
                format!("HTTP client failed: {error}"),
            )
        })?;
        let auth =
            HeaderValue::from_str(&format!("Bearer {}", self.config.api_key)).map_err(|_| {
                OpenAiImageError::new(
                    OpenAiImageCause::InvalidConfig,
                    "OpenAI API key could not be encoded as a Bearer header",
                )
            })?;
        let (url, content_type, body) = if request.images.is_empty() {
            let url = format!("{}/images/generations", self.config.base_url);
            let payload = serde_json::json!({
                "model": self.config.model,
                "prompt": request.prompt,
                "size": request.size,
                "output_format": "png",
                "n": 1,
            });
            let body = serde_json::to_vec(&payload).map_err(|error| {
                OpenAiImageError::new(
                    OpenAiImageCause::InvalidRequest,
                    format!("could not serialize request: {error}"),
                )
            })?;
            (url, "application/json".to_owned(), body)
        } else {
            let url = format!("{}/images/edits", self.config.base_url);
            let body = build_edits_multipart(
                &self.config.model,
                &request.prompt,
                &request.size,
                &request.images,
            );
            (
                url,
                format!("multipart/form-data; boundary={MULTIPART_BOUNDARY}"),
                body,
            )
        };
        if body.len() > MAXIMUM_BODY_BYTES {
            return Err(OpenAiImageError::new(
                OpenAiImageCause::InvalidRequest,
                "image request body exceeds maximum size",
            ));
        }
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, auth);
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_str(&content_type).map_err(|_| {
                OpenAiImageError::new(OpenAiImageCause::InvalidRequest, "invalid content type")
            })?,
        );
        let response = client
            .post(&url)
            .timeout(deadline)
            .headers(headers)
            .body(body)
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() {
                    OpenAiImageError::new(OpenAiImageCause::Timeout, "OpenAI image call timed out")
                } else {
                    OpenAiImageError::new(
                        OpenAiImageCause::Transport,
                        format!("OpenAI image request failed: {error}"),
                    )
                }
            })?;
        let status = response.status();
        let bytes = response.bytes().await.map_err(|error| {
            if error.is_timeout() {
                OpenAiImageError::new(OpenAiImageCause::Timeout, "reading response timed out")
            } else {
                OpenAiImageError::new(
                    OpenAiImageCause::Transport,
                    format!("reading OpenAI response failed: {error}"),
                )
            }
        })?;
        if !status.is_success() {
            let message = extract_api_error(&bytes).unwrap_or_else(|| status.to_string());
            return Err(OpenAiImageError::new(
                OpenAiImageCause::ApiStatus(status.as_u16()),
                message,
            ));
        }
        parse_image_response(&bytes)
    }
}

fn is_loopback_base_url(base_url: &str) -> bool {
    base_url.starts_with("http://127.0.0.1:")
        || base_url.starts_with("http://localhost:")
        || base_url.starts_with("http://[::1]:")
}

/// Checks the crate's OpenAI kill switches for non-loopback endpoints.
fn check_openai_policy(base_url: &str) -> Result<(), OpenAiImageError> {
    if is_loopback_base_url(base_url) {
        return Ok(());
    }
    for variable in [DISABLE_OPENAI_API_VARIABLE, CODEX_MODE_VARIABLE] {
        if std::env::var(variable)
            .ok()
            .is_some_and(|value| value.eq_ignore_ascii_case("on") || value == "1")
        {
            return Err(OpenAiImageError::new(
                OpenAiImageCause::BlockedByPolicy,
                format!("OpenAI image calls are disabled by {variable}"),
            ));
        }
    }
    Ok(())
}

/// Builds a `multipart/form-data` payload for `POST /v1/images/edits`.
fn build_edits_multipart(
    model: &str,
    prompt: &str,
    size: &str,
    images: &[OpenAiImageInput],
) -> Vec<u8> {
    use std::io::Write as _;

    let estimated_bytes = 512
        + model.len()
        + prompt.len()
        + size.len()
        + images
            .iter()
            .map(|image| image.bytes.len() + image.filename.len() + image.mime_type.len() + 192)
            .sum::<usize>();
    let mut body = Vec::with_capacity(estimated_bytes);
    let push_field = |buf: &mut Vec<u8>, name: &str, value: &str| {
        let _ = write!(
            buf,
            "--{MULTIPART_BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n"
        );
        buf.extend_from_slice(value.as_bytes());
        buf.extend_from_slice(b"\r\n");
    };
    push_field(&mut body, "model", model);
    push_field(&mut body, "prompt", prompt);
    push_field(&mut body, "size", size);
    push_field(&mut body, "output_format", "png");
    for image in images {
        let _ = write!(
            body,
            "--{MULTIPART_BOUNDARY}\r\n\
             Content-Disposition: form-data; name=\"image[]\"; filename=\""
        );
        for byte in image.filename.bytes() {
            body.push(if matches!(byte, b'"' | b'\r' | b'\n') {
                b'_'
            } else {
                byte
            });
        }
        let _ = write!(body, "\"\r\nContent-Type: {}\r\n\r\n", image.mime_type);
        body.extend_from_slice(&image.bytes);
        body.extend_from_slice(b"\r\n");
    }
    let _ = write!(body, "--{MULTIPART_BOUNDARY}--\r\n");
    body
}

fn extract_api_error(bytes: &[u8]) -> Option<String> {
    let envelope: Value = serde_json::from_slice(bytes).ok()?;
    envelope
        .get("error")?
        .get("message")?
        .as_str()
        .map(str::to_owned)
}

fn parse_image_response(bytes: &[u8]) -> Result<OpenAiImageOutput, OpenAiImageError> {
    let parsed: Value = serde_json::from_slice(bytes).map_err(|error| {
        OpenAiImageError::new(
            OpenAiImageCause::Malformed,
            format!("OpenAI image response JSON could not be read: {error}"),
        )
    })?;
    let b64 = parsed
        .get("data")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .find_map(|item| item.get("b64_json").and_then(Value::as_str))
        })
        .ok_or_else(|| {
            OpenAiImageError::new(
                OpenAiImageCause::Malformed,
                "OpenAI image response contained no b64_json image",
            )
        })?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|error| {
            OpenAiImageError::new(
                OpenAiImageCause::Malformed,
                format!("OpenAI image base64 could not be decoded: {error}"),
            )
        })?;
    if decoded.is_empty() {
        return Err(OpenAiImageError::new(
            OpenAiImageCause::Malformed,
            "OpenAI image response decoded to zero bytes",
        ));
    }
    let usage = parsed.get("usage");
    Ok(OpenAiImageOutput {
        bytes: decoded,
        mime_type: "image/png".to_owned(),
        input_tokens: usage
            .and_then(|u| u.get("input_tokens"))
            .and_then(Value::as_u64),
        output_tokens: usage
            .and_then(|u| u.get("output_tokens"))
            .and_then(Value::as_u64),
    })
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    const TINY_PNG: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xde,
    ];

    async fn mock_openai_server(
        status: u16,
        body: String,
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 65_536];
            let read = socket.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..read]).into_owned();
            let reply = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
            req
        });
        (format!("http://{addr}/v1"), handle)
    }

    #[test]
    fn config_rejects_empty_key_and_non_https_remote_url() {
        assert!(OpenAiImageConfig::new("", "gpt-image-1", "https://api.openai.com/v1").is_err());
        assert!(OpenAiImageConfig::new("sk-test", "gpt-image-1", "http://example.com/v1").is_err());
        assert!(
            OpenAiImageConfig::new("sk-test", "gpt-image-1", "http://127.0.0.1:9999/v1").is_ok()
        );
    }

    #[tokio::test]
    async fn generate_calls_generations_endpoint_and_decodes_png() {
        let encoded = base64::engine::general_purpose::STANDARD.encode(TINY_PNG);
        let body = serde_json::json!({
            "data": [{ "b64_json": encoded }],
            "usage": { "input_tokens": 42, "output_tokens": 1200 }
        })
        .to_string();
        let (base_url, handle) = mock_openai_server(200, body).await;
        let client = OpenAiImageClient::new(
            OpenAiImageConfig::new("sk-test-key", "gpt-image-1", base_url).unwrap(),
        );
        let output = client
            .generate(
                &OpenAiImageRequest {
                    prompt: "An orc fighter in painted fantasy style".to_owned(),
                    size: "1024x1536".to_owned(),
                    images: Vec::new(),
                },
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert_eq!(output.bytes, TINY_PNG);
        assert_eq!(output.input_tokens, Some(42));
        assert_eq!(output.output_tokens, Some(1200));
        let received = handle.await.unwrap();
        assert!(received.starts_with("POST /v1/images/generations HTTP/1.1"));
    }

    #[tokio::test]
    async fn generate_with_images_calls_edits_multipart_endpoint() {
        let encoded = base64::engine::general_purpose::STANDARD.encode(TINY_PNG);
        let body = serde_json::json!({ "data": [{ "b64_json": encoded }] }).to_string();
        let (base_url, handle) = mock_openai_server(200, body).await;
        let client = OpenAiImageClient::new(
            OpenAiImageConfig::new("sk-test-key", "gpt-image-1", base_url).unwrap(),
        );
        let output = client
            .generate(
                &OpenAiImageRequest {
                    prompt: "Add a silver scar".to_owned(),
                    size: "1024x1536".to_owned(),
                    images: vec![OpenAiImageInput {
                        filename: "base.png".to_owned(),
                        mime_type: "image/png".to_owned(),
                        bytes: TINY_PNG.to_vec(),
                    }],
                },
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert_eq!(output.bytes, TINY_PNG);
        let received = handle.await.unwrap();
        assert!(received.starts_with("POST /v1/images/edits HTTP/1.1"));
        assert!(received.contains("multipart/form-data"));
        assert!(received.contains("name=\"image[]\""));
    }
}
