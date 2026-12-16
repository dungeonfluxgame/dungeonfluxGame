//! OpenAI / ChatGPT Images API backend (`DF_IMAGERY_BACKEND=openai`) and moderation/error
//! mapping.

use std::time::Duration;

use axum::http::StatusCode;
use futures_util::future::BoxFuture;

use df_providers::{
    IMAGE_EDIT_MAXIMUM_PROMPT_CHARACTERS, OPENAI_IMAGE_BACKEND, OPENAI_IMAGE_DEFAULT_BASE_URL,
    OPENAI_IMAGE_DEFAULT_MODEL, OpenAiImageCause, OpenAiImageClient, OpenAiImageConfig,
    OpenAiImageError, OpenAiImageInput, OpenAiImageRequest,
};

use super::forge::png_size;
use super::{
    BackendError, BackendLimits, BackendTuning, ImageBackend, OPENAI_BASE_URL_VARIABLE,
    OPENAI_KEY_VARIABLES, OPENAI_MODEL_VARIABLE,
};
use crate::imagegen::limits::MAXIMUM_PICTURES;
use crate::imagegen::model::{BackendRequest, GeneratedImage};

/// OpenAI / ChatGPT Images API backend (`DF_IMAGERY_BACKEND=openai`, default `gpt-image-1`).
/// Uses `/images/generations` when no base/reference pictures are attached, and `/images/edits`
/// (multipart `image[]`) when editing a base pose or conditioning on references.
pub struct OpenAiImageBackend {
    client: Result<OpenAiImageClient, OpenAiImageError>,
    tuning: BackendTuning,
}

impl OpenAiImageBackend {
    /// Builds from the process's installed credentials (or dev `OPENAI_API_KEY`) and optional
    /// `DF_IMAGERY_OPENAI_MODEL` / `DF_IMAGERY_OPENAI_BASE_URL` overrides.
    pub fn from_environment() -> Self {
        Self::with_overrides(None, None)
    }

    /// Builds with explicit optional `model` and `base_url` overrides.
    pub fn with_overrides(model: Option<&str>, base_url: Option<&str>) -> Self {
        let model = model
            .map(str::to_owned)
            .or_else(|| crate::environment::text(OPENAI_MODEL_VARIABLE))
            .unwrap_or_else(|| OPENAI_IMAGE_DEFAULT_MODEL.to_owned());
        let base_url = base_url
            .map(str::to_owned)
            .or_else(|| crate::environment::text(OPENAI_BASE_URL_VARIABLE))
            .unwrap_or_else(|| OPENAI_IMAGE_DEFAULT_BASE_URL.to_owned());
        let api_key = openai_image_key();
        let client = match api_key {
            Some(key) => {
                OpenAiImageConfig::new(key.as_str(), model, base_url).map(OpenAiImageClient::new)
            }
            None => Err(OpenAiImageError::new(
                OpenAiImageCause::InvalidConfig,
                "no OpenAI image API key configured (set OPENAI_API_KEY or install Image key)",
            )),
        };
        Self {
            client,
            tuning: BackendTuning::default(),
        }
    }

    /// Builds directly around a validated [`OpenAiImageClient`] (useful for tests).
    pub fn new(client: OpenAiImageClient) -> Self {
        Self {
            client: Ok(client),
            tuning: BackendTuning::default(),
        }
    }

    #[must_use]
    pub fn with_tuning(mut self, tuning: BackendTuning) -> Self {
        self.tuning = tuning;
        self
    }

    fn client(&self) -> Result<&OpenAiImageClient, BackendError> {
        self.client
            .as_ref()
            .map_err(|error| BackendError::Unaccepted {
                detail: error.to_string(),
            })
    }
}

fn openai_image_key() -> Option<zeroize::Zeroizing<String>> {
    use df_campaign::table_link::descriptor::ProviderCapability;
    if (cfg!(feature = "dev-surfaces") || crate::credentials::env_credentials_enabled())
        && let Some(key) = crate::environment::first_text(&OPENAI_KEY_VARIABLES)
    {
        return Some(zeroize::Zeroizing::new(key));
    }
    crate::credentials::key(ProviderCapability::Image)
}

/// Maps requested dimensions to the closest `gpt-image-1` supported size string.
fn openai_size(width_px: u32, height_px: u32) -> &'static str {
    if width_px > height_px {
        "1536x1024"
    } else if height_px > width_px {
        "1024x1536"
    } else {
        "1024x1024"
    }
}

/// Whether an OpenAI Images API error response is a provider safety/moderation refusal.
fn is_openai_moderation_error(status: u16, detail: &str) -> bool {
    if status != StatusCode::BAD_REQUEST.as_u16() {
        return false;
    }
    let lower = detail.to_ascii_lowercase();
    [
        "content_policy_violation",
        "moderation_blocked",
        "safety system",
        "safety policy",
        "safety filter",
        "content policy",
        "usage polic",
        "moderation system",
        "rejected by moderation",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

pub(in crate::imagegen) fn openai_error(error: OpenAiImageError) -> BackendError {
    match error.cause {
        OpenAiImageCause::Timeout => BackendError::Timeout,
        OpenAiImageCause::InvalidConfig
        | OpenAiImageCause::BlockedByPolicy
        | OpenAiImageCause::InvalidRequest => BackendError::Unaccepted {
            detail: error.to_string(),
        },
        OpenAiImageCause::Malformed => BackendError::Unreadable {
            kind: error.cause.key().to_owned(),
        },
        OpenAiImageCause::ApiStatus(status)
            if is_openai_moderation_error(status, &error.detail) =>
        {
            BackendError::ModerationBlocked
        }
        OpenAiImageCause::ApiStatus(_) | OpenAiImageCause::Transport => BackendError::ForgeFailed {
            detail: error.to_string(),
        },
    }
}

impl ImageBackend for OpenAiImageBackend {
    fn name(&self) -> &'static str {
        OPENAI_IMAGE_BACKEND
    }

    fn model_name(&self) -> &str {
        self.client
            .as_ref()
            .map_or(OPENAI_IMAGE_BACKEND, |client| client.config().model())
    }

    fn check(&self) -> Result<(), BackendError> {
        self.client().map(|_| ())
    }

    fn tuning(&self) -> BackendTuning {
        self.tuning
    }

    fn limits(&self) -> BackendLimits {
        BackendLimits {
            maximum_text_characters: Some(IMAGE_EDIT_MAXIMUM_PROMPT_CHARACTERS),
            maximum_negative_characters: None,
            maximum_pictures: MAXIMUM_PICTURES,
        }
    }

    fn generate<'a>(
        &'a self,
        request: &'a BackendRequest,
        deadline: Duration,
    ) -> BoxFuture<'a, Result<GeneratedImage, BackendError>> {
        Box::pin(async move {
            let client = self.client()?;
            self.limits().check_text(&request.text)?;
            let started = tokio::time::Instant::now();
            let (width_px, height_px) = self
                .tuning
                .size
                .map_or((request.width_px, request.height_px), |size| {
                    (size.width_px(), size.height_px())
                });
            let mut images = Vec::with_capacity(request.references.len() + 1);
            for (index, bytes) in request.base.iter().chain(&request.references).enumerate() {
                let mime_type = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                    "image/png"
                } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
                    "image/webp"
                } else {
                    "image/jpeg"
                };
                let ext = match mime_type {
                    "image/png" => "png",
                    "image/webp" => "webp",
                    _ => "jpg",
                };
                images.push(OpenAiImageInput {
                    filename: format!("input-{index}.{ext}"),
                    mime_type: mime_type.to_owned(),
                    bytes: bytes.clone(),
                });
            }
            let output = client
                .generate(
                    &OpenAiImageRequest {
                        prompt: request.text.clone(),
                        size: openai_size(width_px, height_px).to_owned(),
                        images,
                    },
                    deadline,
                )
                .await
                .map_err(openai_error)?;
            let (out_w, out_h) = png_size(&output.bytes).ok_or(BackendError::Unreadable {
                kind: "png_header".to_owned(),
            })?;
            Ok(GeneratedImage {
                sha256_hex: df_imagery::oneshot_segment::picture_sha256(&output.bytes),
                bytes: output.bytes,
                mime: output.mime_type,
                width_px: out_w,
                height_px: out_h,
                duration: started.elapsed(),
                input_tokens: output.input_tokens,
                output_tokens: output.output_tokens,
                cleanup: None,
            })
        })
    }
}
