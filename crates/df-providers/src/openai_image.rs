//! OpenAI Images API client (`gpt-image-1` / ChatGPT image generation and edit pipeline).
//!
//! Calls `POST {base_url}/images/generations` when no base/reference pictures are attached, and
//! `POST {base_url}/images/edits` (multipart/form-data with `image[]` parts) when editing a base
//! picture or conditioning on reference pictures. Respects the crate's OpenAI safety kill switches
//! (`DISABLE_OPENAI_API_VARIABLE`, `CODEX_MODE_VARIABLE`), disables redirects and proxies, and
//! never logs or leaks credentials.

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use base64::Engine as _;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::Value;

use crate::native_http::{
    CODEX_MODE_VARIABLE, DISABLE_OPENAI_API_VARIABLE, MAXIMUM_BODY_BYTES, MAXIMUM_CHUNKS,
    MAXIMUM_EXCHANGE_TIME, NativeHttpCause, ProviderLimits, hardened_client_builder,
    is_valid_credential, read_bounded_body,
};

/// The backend selector key for `DF_IMAGERY_BACKEND=openai`.
pub const OPENAI_IMAGE_BACKEND: &str = "openai";
/// Default ChatGPT/OpenAI image generation model.
pub const OPENAI_IMAGE_DEFAULT_MODEL: &str = "gpt-image-2.6-flare";
/// Default OpenAI API base URL (overridable for local fakes or proxies).
pub const OPENAI_IMAGE_DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
/// The sole remote host allowed to receive the OpenAI API credential.
const OPENAI_PRODUCTION_HOST: &str = "api.openai.com";
/// Prefix used when generating per-request multipart boundaries.
const MULTIPART_BOUNDARY_PREFIX: &str = "----DungeonFluxOpenAi";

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
    /// Builds and validates a configuration. `base_url` must be `https://api.openai.com/...`
    /// (default port 443) or a loopback URL for local tests, with no userinfo, query or fragment.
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
        let raw_base_url = base_url.into();
        let base_url = validate_base_url(&raw_base_url)?;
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
    client: Option<reqwest::Client>,
    max_response_bytes: usize,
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
        let client = match hardened_client_builder(&limits, https_only).build() {
            Ok(client) => Some(client),
            Err(error) => {
                df_observe::record_audit_line(
                    "PROVIDER",
                    format!(
                        "PROVIDER client_init_failed provider=openai_image https_only={https_only} \
                         error={error}"
                    ),
                );
                None
            }
        };
        Self {
            config,
            client,
            max_response_bytes: MAXIMUM_BODY_BYTES,
        }
    }

    #[cfg(test)]
    fn with_max_response_bytes(mut self, max_response_bytes: usize) -> Self {
        self.max_response_bytes = max_response_bytes;
        self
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
        let client = self.client.as_ref().ok_or_else(|| {
            OpenAiImageError::new(
                OpenAiImageCause::Transport,
                "http client configuration failed",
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
            let (boundary, body) = build_edits_multipart(
                &self.config.model,
                &request.prompt,
                &request.size,
                &request.images,
                MAXIMUM_BODY_BYTES,
            )?;
            (
                url,
                format!("multipart/form-data; boundary={boundary}"),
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
        let mut response = client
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
                    OpenAiImageError::new(OpenAiImageCause::Transport, "upstream request failed")
                }
            })?;
        let status = response.status();
        let bytes = read_bounded_response(&mut response, self.max_response_bytes).await?;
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

async fn read_bounded_response(
    response: &mut reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, OpenAiImageError> {
    if response
        .content_length()
        .is_some_and(|length| length > max_bytes as u64)
    {
        return Err(OpenAiImageError::new(
            OpenAiImageCause::Malformed,
            format!("OpenAI image response exceeded maximum size ({max_bytes} bytes)"),
        ));
    }
    read_bounded_body(response, max_bytes, MAXIMUM_CHUNKS)
        .await
        .map_err(|cause| match cause {
            NativeHttpCause::Deadline => {
                OpenAiImageError::new(OpenAiImageCause::Timeout, "reading response timed out")
            }
            NativeHttpCause::ResponseTooLarge | NativeHttpCause::TooManyChunks => {
                OpenAiImageError::new(
                    OpenAiImageCause::Malformed,
                    format!("OpenAI image response exceeded maximum size ({max_bytes} bytes)"),
                )
            }
            _ => OpenAiImageError::new(
                OpenAiImageCause::Transport,
                "upstream response body read failed",
            ),
        })
}

fn has_raw_userinfo(raw_url: &str) -> bool {
    let Some((_, rest)) = raw_url.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    authority.contains('@')
}

fn validate_base_url(raw_base_url: &str) -> Result<String, OpenAiImageError> {
    let trimmed = raw_base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() || has_raw_userinfo(trimmed) {
        return Err(OpenAiImageError::new(
            OpenAiImageCause::InvalidConfig,
            "OpenAI image base URL is invalid or contains userinfo",
        ));
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| {
        OpenAiImageError::new(
            OpenAiImageCause::InvalidConfig,
            "OpenAI image base URL is not a valid URL",
        )
    })?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.cannot_be_a_base()
    {
        return Err(OpenAiImageError::new(
            OpenAiImageCause::InvalidConfig,
            "OpenAI image base URL must not contain userinfo, query parameters, or fragments",
        ));
    }
    if is_loopback_url(&parsed) {
        return Ok(parsed.as_str().trim_end_matches('/').to_owned());
    }
    let allowed_remote = parsed.scheme() == "https"
        && parsed
            .host_str()
            .is_some_and(|host| host.eq_ignore_ascii_case(OPENAI_PRODUCTION_HOST))
        && parsed.port_or_known_default() == Some(443)
        && parsed.port().is_none_or(|port| port == 443);
    if !allowed_remote {
        return Err(OpenAiImageError::new(
            OpenAiImageCause::InvalidConfig,
            "OpenAI image base URL must use https://api.openai.com (or loopback for local tests)",
        ));
    }
    Ok(parsed.as_str().trim_end_matches('/').to_owned())
}

fn is_loopback_url(url: &reqwest::Url) -> bool {
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.cannot_be_a_base()
    {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if let Some(ipv6) = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    {
        return ipv6.parse::<Ipv6Addr>().is_ok_and(|ip| ip.is_loopback());
    }
    host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
}

fn is_loopback_base_url(base_url: &str) -> bool {
    let trimmed = base_url.trim();
    if has_raw_userinfo(trimmed) {
        return false;
    }
    reqwest::Url::parse(trimmed)
        .ok()
        .is_some_and(|url| is_loopback_url(&url))
}

/// Checks the crate's OpenAI kill switches for non-loopback endpoints.
fn check_openai_policy(base_url: &str) -> Result<(), OpenAiImageError> {
    let disabled_by = [DISABLE_OPENAI_API_VARIABLE, CODEX_MODE_VARIABLE]
        .into_iter()
        .find(|variable| {
            std::env::var(variable)
                .ok()
                .is_some_and(|value| value.eq_ignore_ascii_case("on") || value == "1")
        });
    check_openai_policy_with(base_url, disabled_by)
}

fn check_openai_policy_with(
    base_url: &str,
    disabled_by: Option<&'static str>,
) -> Result<(), OpenAiImageError> {
    if is_loopback_base_url(base_url) {
        return Ok(());
    }
    if let Some(variable) = disabled_by {
        return Err(OpenAiImageError::new(
            OpenAiImageCause::BlockedByPolicy,
            format!("OpenAI image calls are disabled by {variable}"),
        ));
    }
    Ok(())
}

/// Validates `mime_type` against the closed OpenAI image edit allowlist.
fn validated_image_mime(mime_type: &str) -> Result<&'static str, OpenAiImageError> {
    if mime_type.eq_ignore_ascii_case("image/png") {
        Ok("image/png")
    } else if mime_type.eq_ignore_ascii_case("image/jpeg") {
        Ok("image/jpeg")
    } else if mime_type.eq_ignore_ascii_case("image/webp") {
        Ok("image/webp")
    } else {
        Err(OpenAiImageError::new(
            OpenAiImageCause::InvalidRequest,
            "unsupported or invalid image MIME type",
        ))
    }
}

/// Generates a per-request random multipart boundary verified absent from every part.
fn generate_multipart_boundary(parts: &[&[u8]]) -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher as _, Hasher as _};

    loop {
        let state = RandomState::new();
        let mut text = String::from(MULTIPART_BOUNDARY_PREFIX);
        for round in 0..2u8 {
            let mut hasher = state.build_hasher();
            hasher.write_u8(round);
            text.push_str(&format!("{:016x}", hasher.finish()));
        }
        let needle = text.as_bytes();
        if !parts
            .iter()
            .any(|part| part.windows(needle.len()).any(|window| window == needle))
        {
            return text;
        }
    }
}

fn checked_multipart_len(
    boundary_len: usize,
    fields: &[(&str, &str)],
    images: &[(&OpenAiImageInput, &'static str)],
) -> Option<usize> {
    const FIELD_PREFIX: usize = b"\r\nContent-Disposition: form-data; name=\"".len();
    const FIELD_MIDDLE: usize = b"\"\r\n\r\n".len();
    const IMAGE_PREFIX: usize =
        b"\r\nContent-Disposition: form-data; name=\"image[]\"; filename=\"".len();
    const IMAGE_MIDDLE: usize = b"\"\r\nContent-Type: ".len();
    const HEADER_END: usize = b"\r\n\r\n".len();
    const CRLF: usize = b"\r\n".len();

    let mut total = 0usize;
    for (name, value) in fields {
        let part = 2usize
            .checked_add(boundary_len)?
            .checked_add(FIELD_PREFIX)?
            .checked_add(name.len())?
            .checked_add(FIELD_MIDDLE)?
            .checked_add(value.len())?
            .checked_add(CRLF)?;
        total = total.checked_add(part)?;
    }
    for (image, mime) in images {
        let part = 2usize
            .checked_add(boundary_len)?
            .checked_add(IMAGE_PREFIX)?
            .checked_add(image.filename.len())?
            .checked_add(IMAGE_MIDDLE)?
            .checked_add(mime.len())?
            .checked_add(HEADER_END)?
            .checked_add(image.bytes.len())?
            .checked_add(CRLF)?;
        total = total.checked_add(part)?;
    }
    // `--{boundary}--\r\n`
    total.checked_add(boundary_len)?.checked_add(6)
}

/// Builds a `multipart/form-data` payload for `POST /v1/images/edits`.
fn build_edits_multipart(
    model: &str,
    prompt: &str,
    size: &str,
    images: &[OpenAiImageInput],
    max_body_bytes: usize,
) -> Result<(String, Vec<u8>), OpenAiImageError> {
    use std::io::Write as _;

    let mut validated_images = Vec::with_capacity(images.len());
    for image in images {
        let mime = validated_image_mime(&image.mime_type)?;
        validated_images.push((image, mime));
    }
    let fields = [
        ("model", model),
        ("prompt", prompt),
        ("size", size),
        ("output_format", "png"),
    ];
    let mut parts: Vec<&[u8]> = Vec::with_capacity(fields.len() + validated_images.len() * 2);
    for (_, value) in fields {
        parts.push(value.as_bytes());
    }
    for (image, _) in &validated_images {
        parts.push(image.filename.as_bytes());
        parts.push(&image.bytes);
    }
    let boundary = generate_multipart_boundary(&parts);
    let estimated_bytes = checked_multipart_len(boundary.len(), &fields, &validated_images)
        .filter(|&bytes| bytes <= max_body_bytes)
        .ok_or_else(|| {
            OpenAiImageError::new(
                OpenAiImageCause::InvalidRequest,
                "image request body exceeds maximum size",
            )
        })?;
    let mut body = Vec::with_capacity(estimated_bytes);
    for (name, value) in fields {
        let _ = write!(
            body,
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n"
        );
        body.extend_from_slice(value.as_bytes());
        body.extend_from_slice(b"\r\n");
    }
    for (image, mime) in validated_images {
        let _ = write!(
            body,
            "--{boundary}\r\n\
             Content-Disposition: form-data; name=\"image[]\"; filename=\""
        );
        for byte in image.filename.bytes() {
            body.push(if byte.is_ascii_control() || matches!(byte, b'"' | b'\\') {
                b'_'
            } else {
                byte
            });
        }
        let _ = write!(body, "\"\r\nContent-Type: {mime}\r\n\r\n");
        body.extend_from_slice(&image.bytes);
        body.extend_from_slice(b"\r\n");
    }
    let _ = write!(body, "--{boundary}--\r\n");
    if body.len() > max_body_bytes {
        return Err(OpenAiImageError::new(
            OpenAiImageCause::InvalidRequest,
            "image request body exceeds maximum size",
        ));
    }
    Ok((boundary, body))
}

/// Maximum number of Unicode scalar values retained from an upstream error message.
const MAXIMUM_UPSTREAM_ERROR_CHARS: usize = 256;

fn is_credential_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'+' | b'/' | b'=')
}

fn scan_credential_token(bytes: &[u8], start: usize) -> usize {
    let mut end = start;
    while end < bytes.len() && is_credential_token_byte(bytes[end]) {
        end += 1;
    }
    while end > start && bytes[end - 1] == b'.' {
        end -= 1;
    }
    end
}

fn is_word_boundary_before(bytes: &[u8], index: usize) -> bool {
    index == 0 || (!bytes[index - 1].is_ascii_alphanumeric() && bytes[index - 1] != b'_')
}

fn starts_with_ignore_ascii_case(bytes: &[u8], index: usize, prefix: &[u8]) -> bool {
    index
        .checked_add(prefix.len())
        .and_then(|end| bytes.get(index..end))
        .is_some_and(|slice| slice.eq_ignore_ascii_case(prefix))
}

fn skip_spaces(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() && bytes[index] == b' ' {
        index += 1;
    }
    index
}

fn scrub_credentials(input: &str) -> String {
    const REDACTED: &str = "[redacted]";
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;

    while i < bytes.len() {
        if is_word_boundary_before(bytes, i) {
            // Scrub `Authorization: [Bearer|Basic] <token>` and `Authorization: <token>`.
            if starts_with_ignore_ascii_case(bytes, i, b"authorization") {
                let after_name = skip_spaces(bytes, i + b"authorization".len());
                if bytes.get(after_name) == Some(&b':') {
                    let val_start = skip_spaces(bytes, after_name + 1);
                    let token_start = if starts_with_ignore_ascii_case(bytes, val_start, b"bearer")
                        && bytes.get(val_start + b"bearer".len()) == Some(&b' ')
                    {
                        skip_spaces(bytes, val_start + b"bearer".len())
                    } else if starts_with_ignore_ascii_case(bytes, val_start, b"basic")
                        && bytes.get(val_start + b"basic".len()) == Some(&b' ')
                    {
                        skip_spaces(bytes, val_start + b"basic".len())
                    } else {
                        val_start
                    };
                    let token_end = scan_credential_token(bytes, token_start);
                    if token_end > token_start {
                        out.push_str("Authorization: ");
                        out.push_str(REDACTED);
                        i = token_end;
                        continue;
                    }
                }
            }

            // Scrub `Bearer <token>` (case-insensitive).
            if starts_with_ignore_ascii_case(bytes, i, b"bearer")
                && bytes.get(i + b"bearer".len()) == Some(&b' ')
            {
                let token_start = skip_spaces(bytes, i + b"bearer".len());
                let token_end = scan_credential_token(bytes, token_start);
                if token_end > token_start {
                    out.push_str(REDACTED);
                    i = token_end;
                    continue;
                }
            }

            // Scrub `sk-<token>` and `sk-proj-<token>` (case-insensitive).
            if starts_with_ignore_ascii_case(bytes, i, b"sk-") {
                let token_start = i + b"sk-".len();
                let token_end = scan_credential_token(bytes, token_start);
                if token_end > token_start {
                    out.push_str(REDACTED);
                    i = token_end;
                    continue;
                }
            }
        }

        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn sanitize_upstream_error_message(raw: &str) -> Option<String> {
    let mut normalized = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\r' | '\n' | '\t' => normalized.push(' '),
            c if (c as u32) < 0x20 || c == '\x7f' || c.is_control() => {}
            c => normalized.push(c),
        }
    }
    let scrubbed = scrub_credentials(&normalized);
    let truncated: String = scrubbed
        .chars()
        .take(MAXIMUM_UPSTREAM_ERROR_CHARS)
        .collect();
    let trimmed = truncated.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn extract_api_error(bytes: &[u8]) -> Option<String> {
    let envelope: Value = serde_json::from_slice(bytes).ok()?;
    let message = envelope.get("error")?.get("message")?.as_str()?;
    sanitize_upstream_error_message(message)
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

    #[test]
    fn config_and_policy_enforce_strict_origin_allowlist_and_block_userinfo_spoofs() {
        for accepted in [
            "https://api.openai.com/v1",
            "https://API.OPENAI.COM/v1/",
            "https://api.openai.com:443/v1",
            "http://127.0.0.1:8080/v1",
            "http://localhost:8080/v1",
            "http://[::1]:8080/v1",
            "https://127.0.0.1:8443/v1",
        ] {
            assert!(
                OpenAiImageConfig::new("sk-test", "gpt-image-1", accepted).is_ok(),
                "expected accepted URL: {accepted}"
            );
        }

        for rejected in [
            "http://127.0.0.1:80@evil.example/v1",
            "http://localhost:80@evil.example/v1",
            "https://user:pass@api.openai.com/v1",
            "https://@api.openai.com/v1",
            "http://@127.0.0.1:8080/v1",
            "https://evil.example/v1",
            "https://169.254.169.254/latest/meta-data",
            "https://api.openai.com.evil.example/v1",
            "https://api.openai.com:8443/v1",
            "http://api.openai.com/v1",
            "https://api.openai.com/v1?x=1",
            "https://api.openai.com/v1#frag",
            "http://127.0.0.1:8080/v1?x=1",
            "http://127.0.0.1:8080/v1#frag",
            "http://localhost.evil.example:8080/v1",
        ] {
            let err = match OpenAiImageConfig::new("sk-test", "gpt-image-1", rejected) {
                Err(err) => err,
                Ok(_) => panic!("expected rejected URL: {rejected}"),
            };
            assert_eq!(err.cause, OpenAiImageCause::InvalidConfig, "{rejected}");
        }

        assert!(!is_loopback_base_url("http://127.0.0.1:80@evil.example/v1"));
        assert!(!is_loopback_base_url("https://api.openai.com/v1"));
        assert!(is_loopback_base_url("http://127.0.0.1:8080/v1"));
        assert!(is_loopback_base_url("http://localhost:8080/v1"));
        assert!(is_loopback_base_url("http://[::1]:8080/v1"));

        let spoof_blocked = check_openai_policy_with(
            "http://127.0.0.1:80@evil.example/v1",
            Some(DISABLE_OPENAI_API_VARIABLE),
        )
        .expect_err("userinfo spoof must not bypass kill switch");
        assert_eq!(spoof_blocked.cause, OpenAiImageCause::BlockedByPolicy);

        let remote_blocked =
            check_openai_policy_with("https://api.openai.com/v1", Some(CODEX_MODE_VARIABLE))
                .expect_err("codex mode must block remote OpenAI");
        assert_eq!(remote_blocked.cause, OpenAiImageCause::BlockedByPolicy);

        assert!(
            check_openai_policy_with(
                "http://127.0.0.1:8080/v1",
                Some(DISABLE_OPENAI_API_VARIABLE),
            )
            .is_ok()
        );
    }

    #[tokio::test]
    async fn generate_rejects_oversized_content_length_and_streamed_responses() {
        // 1. Declared Content-Length exceeding MAXIMUM_BODY_BYTES is rejected immediately.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = socket.read(&mut buf).await;
            let oversized_len = MAXIMUM_BODY_BYTES + 1;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                 Content-Length: {oversized_len}\r\nConnection: close\r\n\r\n"
            );
            let _ = socket.write_all(reply.as_bytes()).await;
        });
        let client = OpenAiImageClient::new(
            OpenAiImageConfig::new("sk-test-key", "gpt-image-1", format!("http://{addr}/v1"))
                .unwrap(),
        );
        let request = OpenAiImageRequest {
            prompt: "A silver shield".to_owned(),
            size: "1024x1024".to_owned(),
            images: Vec::new(),
        };
        let err = client
            .generate(&request, Duration::from_secs(5))
            .await
            .expect_err("oversized Content-Length must fail");
        assert_eq!(err.cause, OpenAiImageCause::Malformed);
        let _ = server.await;

        // 2. Streamed body without Content-Length exceeding max_response_bytes is rejected cleanly.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = socket.read(&mut buf).await;
            let header = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                          Connection: close\r\n\r\n";
            let _ = socket.write_all(header.as_bytes()).await;
            let _ = socket.write_all(&vec![b'a'; 512]).await;
        });
        let client = OpenAiImageClient::new(
            OpenAiImageConfig::new("sk-test-key", "gpt-image-1", format!("http://{addr}/v1"))
                .unwrap(),
        )
        .with_max_response_bytes(128);
        let err = client
            .generate(&request, Duration::from_secs(5))
            .await
            .expect_err("oversized streamed body must fail");
        assert_eq!(err.cause, OpenAiImageCause::Malformed);
        let _ = server.await;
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

    #[test]
    fn edits_multipart_uses_unique_boundary_avoiding_payload_collisions() {
        let images = vec![OpenAiImageInput {
            filename: "base.png".to_owned(),
            mime_type: "image/png".to_owned(),
            bytes: TINY_PNG.to_vec(),
        }];
        let prompt = "Injected ----DungeonFluxOpenAiImageBoundary7f3a9c2e\r\n--end";
        let (first_boundary, first_body) =
            build_edits_multipart("gpt-image-1", prompt, "1024x1024", &images, 16_384).unwrap();
        let (second_boundary, _) =
            build_edits_multipart("gpt-image-1", prompt, "1024x1024", &images, 16_384).unwrap();
        assert_ne!(first_boundary, second_boundary);
        assert!(!prompt.contains(&first_boundary));
        assert!(
            !TINY_PNG
                .windows(first_boundary.len())
                .any(|w| w == first_boundary.as_bytes())
        );
        let needle = format!("--{first_boundary}");
        let occurrences = first_body
            .windows(needle.len())
            .filter(|w| *w == needle.as_bytes())
            .count();
        // 4 text fields + 1 image part + 1 closing delimiter = 6 boundary markers.
        assert_eq!(occurrences, 6);
    }

    #[test]
    fn edits_multipart_rejects_crlf_and_unknown_mime_types() {
        for bad_mime in [
            "image/png\r\nX-Injected: yes",
            "image/png\nX-Injected: yes",
            "image/png\r",
            "image/svg+xml",
            "text/plain",
            "image/png; charset=utf-8",
            "",
        ] {
            let images = vec![OpenAiImageInput {
                filename: "base.png".to_owned(),
                mime_type: bad_mime.to_owned(),
                bytes: TINY_PNG.to_vec(),
            }];
            let err = build_edits_multipart("gpt-image-1", "test", "1024x1024", &images, 16_384)
                .expect_err("bad MIME must be rejected");
            assert_eq!(err.cause, OpenAiImageCause::InvalidRequest, "{bad_mime:?}");
        }
        for (raw, canonical) in [
            ("image/png", "image/png"),
            ("IMAGE/JPEG", "image/jpeg"),
            ("Image/WebP", "image/webp"),
        ] {
            let images = vec![OpenAiImageInput {
                filename: "base.img".to_owned(),
                mime_type: raw.to_owned(),
                bytes: TINY_PNG.to_vec(),
            }];
            let (_, body) =
                build_edits_multipart("gpt-image-1", "test", "1024x1024", &images, 16_384)
                    .expect("allowed MIME must succeed");
            let header = format!("Content-Type: {canonical}\r\n\r\n");
            assert!(
                body.windows(header.len()).any(|w| w == header.as_bytes()),
                "expected canonical header for {raw}"
            );
        }
    }

    #[test]
    fn edits_multipart_rejects_oversized_body_before_allocation() {
        let images = vec![OpenAiImageInput {
            filename: "base.png".to_owned(),
            mime_type: "image/png".to_owned(),
            bytes: vec![0u8; 256],
        }];
        let err = build_edits_multipart("gpt-image-1", "test", "1024x1024", &images, 200)
            .expect_err("body exceeding cap must fail before allocation");
        assert_eq!(err.cause, OpenAiImageCause::InvalidRequest);
    }

    #[test]
    fn extract_api_error_strips_control_chars_and_truncates_utf8_safely_to_256_chars() {
        let raw = serde_json::json!({
            "error": {
                "message": "bad\x00\x1b[31m\r\nrequest\twith\x07controls\x7f"
            }
        })
        .to_string();
        assert_eq!(
            extract_api_error(raw.as_bytes()).as_deref(),
            Some("bad[31m  request withcontrols")
        );

        // Multi-byte UTF-8 input longer than 256 chars must truncate at a char boundary.
        let long_utf8 = "é".repeat(300);
        let payload = serde_json::json!({ "error": { "message": long_utf8 } }).to_string();
        let extracted = extract_api_error(payload.as_bytes()).unwrap();
        assert_eq!(extracted.chars().count(), MAXIMUM_UPSTREAM_ERROR_CHARS);
        assert!(extracted.chars().all(|c| c == 'é'));

        // Control-only message yields None so caller falls back to HTTP status.
        let empty = serde_json::json!({ "error": { "message": "\x00\r\n\t\x7f" } }).to_string();
        assert_eq!(extract_api_error(empty.as_bytes()), None);
    }

    #[test]
    fn extract_api_error_scrubs_bearer_tokens_api_keys_and_authorization_values() {
        let payload = serde_json::json!({
            "error": {
                "message": concat!(
                    "Invalid credential Bearer sk-secret123 ",
                    "and key sk-proj-abc123XYZ rejected."
                )
            }
        })
        .to_string();
        let extracted = extract_api_error(payload.as_bytes()).unwrap();
        assert!(!extracted.contains("sk-secret123"), "{extracted}");
        assert!(!extracted.contains("sk-proj-abc123XYZ"), "{extracted}");
        assert_eq!(
            extracted,
            "Invalid credential [redacted] and key [redacted] rejected."
        );

        // Case-insensitive Authorization header values and standalone Bearer tokens are scrubbed.
        let auth_payload = serde_json::json!({
            "error": {
                "message": concat!(
                    "Header authorization: Bearer tok_live_987 and ",
                    "Authorization: raw_secret_42 and bearer my-jwt.body.sig failed"
                )
            }
        })
        .to_string();
        let auth_extracted = extract_api_error(auth_payload.as_bytes()).unwrap();
        assert!(!auth_extracted.contains("tok_live_987"), "{auth_extracted}");
        assert!(
            !auth_extracted.contains("raw_secret_42"),
            "{auth_extracted}"
        );
        assert!(
            !auth_extracted.contains("my-jwt.body.sig"),
            "{auth_extracted}"
        );
        assert_eq!(
            auth_extracted,
            "Header Authorization: [redacted] and Authorization: [redacted] and [redacted] failed"
        );

        // Credentials straddling the 256-char truncation point are scrubbed before truncation.
        let padded = format!("{} Bearer sk-secret123", "x".repeat(250));
        let padded_payload = serde_json::json!({ "error": { "message": padded } }).to_string();
        let padded_extracted = extract_api_error(padded_payload.as_bytes()).unwrap();
        assert!(
            !padded_extracted.contains("sk-secret123"),
            "{padded_extracted}"
        );
        assert!(!padded_extracted.contains("Bearer"), "{padded_extracted}");
        assert!(padded_extracted.ends_with("[reda"), "{padded_extracted}");

        // Mid-word `sk-` substrings in ordinary English words are not falsely redacted.
        let benign = serde_json::json!({
            "error": {
                "message": "disk-space exhausted on task-1"
            }
        })
        .to_string();
        assert_eq!(
            extract_api_error(benign.as_bytes()).as_deref(),
            Some("disk-space exhausted on task-1")
        );
    }

    #[tokio::test]
    async fn transport_and_client_errors_use_closed_static_details_without_raw_reqwest_leakage() {
        let request = OpenAiImageRequest {
            prompt: "A painted dungeon hallway".to_owned(),
            size: "1024x1024".to_owned(),
            images: Vec::new(),
        };

        // Missing/unbuilt HTTP client reports a closed static string.
        let broken_client = OpenAiImageClient {
            config: OpenAiImageConfig::new("sk-test-key", "gpt-image-1", "http://127.0.0.1:9/v1")
                .unwrap(),
            client: None,
            max_response_bytes: MAXIMUM_BODY_BYTES,
        };
        let err = broken_client
            .generate(&request, Duration::from_secs(2))
            .await
            .unwrap_err();
        assert_eq!(err.cause, OpenAiImageCause::Transport);
        assert_eq!(err.detail, "http client configuration failed");

        // Immediate connection reset from a peer reports a closed static string with no
        // reqwest/hyper URL or socket diagnostics.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_addr = listener.local_addr().unwrap();
        let closer = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                drop(stream);
            }
        });
        let client = OpenAiImageClient::new(
            OpenAiImageConfig::new(
                "sk-test-key",
                "gpt-image-1",
                format!("http://{closed_addr}/v1"),
            )
            .unwrap(),
        );
        let err = client
            .generate(&request, Duration::from_secs(5))
            .await
            .unwrap_err();
        let _ = closer.await;
        assert_eq!(err.cause, OpenAiImageCause::Transport);
        assert_eq!(err.detail, "upstream request failed");
        assert!(!err.detail.contains(&closed_addr.to_string()));
    }
}
