//! The local Forge studio image backend (`DF_IMAGERY_BACKEND=forge`), its job body builder, PNG
//! header size reader, and Forge error mapping.

use std::time::Duration;

use futures_util::future::BoxFuture;
use serde_json::Value;

use df_providers::{
    FORGE_IMAGE_MAXIMUM_DESCRIPTION_CHARACTERS, FORGE_IMAGE_MAXIMUM_NEGATIVE_CHARACTERS,
    FORGE_IMAGE_MAXIMUM_SIDE_PX, FORGE_IMAGE_NEGATIVE_GUIDANCE, FORGE_IMAGE_SIDE_STEP_PX,
    ForgeCause, ForgeClient, ForgeEngine, ForgeError, ForgeJobKind, ForgeMedia, ForgePriority,
    NativeHttpCause,
};

use super::{BackendError, BackendLimits, BackendTuning, ImageBackend};
use crate::forge::{FORGE_BACKEND, ForgeSetupError};
use crate::imagegen::limits::MAXIMUM_PICTURES;
use crate::imagegen::model::{BackendRequest, GeneratedImage, Priority};

/// The Forge backend: Qwen Image 2.1 in the owner's local studio, one queued render per picture.
/// A base picture to edit is staged as the render's first reference and the references after it,
/// in order (Forge takes up to 10; the host attaches up to `MAXIMUM_PICTURES`). What the picture
/// must not show is the render's negative prompt. Forge takes sides in steps of
/// 32 pixels, so the requested size is rounded to the nearest it takes; the picture's own size is
/// what is reported. It never retries: a render Forge reports interrupted stays for Forge's
/// Recovery panel.
pub struct ForgeImageBackend {
    client: Result<ForgeClient, ForgeSetupError>,
    tuning: BackendTuning,
}

impl ForgeImageBackend {
    pub fn new(client: Result<ForgeClient, ForgeSetupError>) -> Self {
        Self {
            client,
            tuning: BackendTuning::default(),
        }
    }

    /// The backend with a size and steps that replace the request's shape and Forge's default.
    #[must_use]
    pub fn with_tuning(mut self, tuning: BackendTuning) -> Self {
        self.tuning = tuning;
        self
    }

    fn client(&self) -> Result<&ForgeClient, BackendError> {
        self.client
            .as_ref()
            .map_err(|error| BackendError::Unaccepted {
                detail: error.to_string(),
            })
    }
}

impl ImageBackend for ForgeImageBackend {
    fn name(&self) -> &'static str {
        FORGE_BACKEND
    }

    fn check(&self) -> Result<(), BackendError> {
        self.client().map(|_| ())
    }

    fn tuning(&self) -> BackendTuning {
        self.tuning
    }

    /// Forge's bounds on an image job's description and negative prompt, and the pictures the host
    /// attaches.
    fn limits(&self) -> BackendLimits {
        BackendLimits {
            maximum_text_characters: Some(FORGE_IMAGE_MAXIMUM_DESCRIPTION_CHARACTERS),
            maximum_negative_characters: Some(FORGE_IMAGE_MAXIMUM_NEGATIVE_CHARACTERS),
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
            let limits = self.limits();
            limits.check_text(&request.text)?;
            if let Some(negative) = &request.negative {
                limits.check_negative(negative)?;
            }
            let started = tokio::time::Instant::now();
            let until = started + deadline;
            client
                .prepare(ForgeEngine::Images, until)
                .await
                .map_err(forge_error)?;
            let mut references = Vec::with_capacity(request.references.len() + 1);
            for picture in request.base.iter().chain(&request.references) {
                let staged = client
                    .stage_reference(picture, until)
                    .await
                    .map_err(forge_error)?;
                references.push(staged.as_str().to_owned());
            }
            let body = forge_image_job(request, &references, self.tuning);
            // An emergency picture (a declared action) is put first in Forge's waiting line.
            let urgency = match request.priority {
                Priority::Normal => ForgePriority::Normal,
                Priority::Emergency => ForgePriority::Emergency,
            };
            let render = client
                .render_with(ForgeJobKind::Images, body, until, urgency)
                .await
                .map_err(forge_error)?;
            let bytes = client
                .asset(&render.output, ForgeMedia::Png, until)
                .await
                .map_err(forge_error)?;
            let (width_px, height_px) = png_size(&bytes).ok_or(BackendError::Unreadable {
                kind: "png_header".to_owned(),
            })?;
            Ok(GeneratedImage {
                sha256_hex: df_imagery::oneshot_segment::picture_sha256(&bytes),
                bytes,
                mime: "image/png".to_owned(),
                width_px,
                height_px,
                duration: started.elapsed(),
                input_tokens: None,
                output_tokens: None,
                cleanup: None,
            })
        })
    }
}

/// The body of Forge's image job for `request` with its staged `references`. A negative prompt
/// goes with the guidance that makes Forge apply it (`FORGE_IMAGE_NEGATIVE_GUIDANCE`); Forge
/// refuses either without the other. A `tuning` size replaces the request's own, and its steps
/// are sent as `num_inference_steps`; without them Forge's own default steps apply.
pub(in crate::imagegen) fn forge_image_job(
    request: &BackendRequest,
    references: &[String],
    tuning: BackendTuning,
) -> Value {
    let (width_px, height_px) = tuning
        .size
        .map_or((request.width_px, request.height_px), |size| {
            (size.width_px(), size.height_px())
        });
    let mut body = serde_json::json!({
        "prompt": request.text,
        "width": forge_side(width_px),
        "height": forge_side(height_px),
        "references": references,
    });
    if let Some(steps) = tuning.steps {
        body["num_inference_steps"] = Value::from(steps.get());
    }
    if let Some(negative) = &request.negative {
        body["negative_prompt"] = Value::from(negative.as_str());
        body["true_cfg_scale"] = Value::from(FORGE_IMAGE_NEGATIVE_GUIDANCE);
    }
    body
}

/// `side` rounded to the nearest side Forge takes.
fn forge_side(side: u32) -> u32 {
    let step = FORGE_IMAGE_SIDE_STEP_PX;
    (side.saturating_add(step / 2) / step * step).clamp(step, FORGE_IMAGE_MAXIMUM_SIDE_PX)
}

/// The width and height a PNG's header gives, or `None` for bytes that are not a PNG.
pub(super) fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") || png.get(12..16)? != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(png.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(png.get(20..24)?.try_into().ok()?);
    Some((width, height))
}

/// The backend error of a Forge failure.
fn forge_error(error: ForgeError) -> BackendError {
    match error.cause {
        ForgeCause::Deadline | ForgeCause::Transport(NativeHttpCause::Deadline) => {
            BackendError::Timeout
        }
        ForgeCause::JobInterrupted => BackendError::Interrupted,
        ForgeCause::InvalidConfiguration | ForgeCause::InvalidRequest => BackendError::Unaccepted {
            detail: error.to_string(),
        },
        ForgeCause::Malformed => BackendError::Unreadable {
            kind: error.cause.key().to_owned(),
        },
        cause => BackendError::ForgeFailed {
            detail: match error.reason {
                Some(reason) => format!("{}: {reason}", cause.key()),
                None => cause.key().to_owned(),
            },
        },
    }
}
