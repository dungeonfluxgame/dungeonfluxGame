//! Native FAL media provider submission, live pricing, and queue HTTP transport.

use std::{fmt, future::Future, time::Duration};

use serde_json::{Value, json};

use df_model::checkpoint::{AssetKind, ExecutionMode};
use df_provider_api::{CheckedModalityRequest, RequestBasis, RequestOwnerState};
use df_types::UsageUnit;

use crate::media_container::{EncodedMediaFacts, Mp4Audio, inspect_mp4, inspect_mp4_tracks};
use crate::native_http::{NativeHttp, NativeHttpResponse, is_valid_credential};
use crate::native_media_fetch::{MAXIMUM_MEDIA_HEADER_BYTES, NativeMediaFetch};
use crate::output_fetch::is_bounded_image_size;
use crate::{HttpMethod, HttpRequest, NativeHttpLimits, ProviderRequestId};

use super::job::FalMediaJob;
use super::models::{
    FalMediaFamily, KLING_O1_IMAGE_TO_VIDEO, MAXIMUM_CLIP_DURATION, MAXIMUM_REFERENCE_FRAME_BYTES,
    MAXIMUM_SEEDANCE_25_PROMPT_CHARACTERS, MAXIMUM_SEEDANCE_25_REFERENCES,
    MAXIMUM_SEEDANCE_REFERENCES, MAXIMUM_SOUND_PROMPT_CHARACTERS, MAXIMUM_SOUND_STEPS,
    MAXIMUM_VIDEO_PROMPT_CHARACTERS, SEEDANCE_25_SECONDS, SEEDANCE_SECONDS, SeedanceInput,
    SeedanceTier, WanReferenceFamily, seedance,
};
use super::payload::{
    confined_url, parse_json, reference_locator_ok, request_id_of, seedance_body, sound_body,
    valid_interval, validate_declared, validate_prompt, wan_reference_body, wan_video_body,
};
use super::types::{
    ExpectedMedia, FalMediaCause, FalMediaConfig, FalMediaError, FalSoundBasis, FalSoundJob,
    FalSoundRequest, FalVideoBasis, FalVideoJob, FalVideoRequest, error, http_facts,
};

/// One fal queue call: it fixes the method and the `operation=` label of its audit line.
#[derive(Clone, Copy)]
pub(super) enum QueueCall {
    Submit,
    Status,
    Cancel,
    Result,
}

impl QueueCall {
    const fn method(self) -> HttpMethod {
        match self {
            Self::Submit => HttpMethod::Post,
            Self::Status | Self::Result => HttpMethod::Get,
            Self::Cancel => HttpMethod::Put,
        }
    }

    const fn key(self) -> &'static str {
        match self {
            Self::Submit => "submit",
            Self::Status => "status",
            Self::Cancel => "cancel",
            Self::Result => "result",
        }
    }
}

pub struct NativeFalMediaProvider {
    pub(super) config: FalMediaConfig,
    pub(super) credential: String,
    pub(super) http: NativeHttp,
    pub(super) fetch: NativeMediaFetch,
}

impl fmt::Debug for NativeFalMediaProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeFalMediaProvider")
            .finish_non_exhaustive()
    }
}

impl NativeFalMediaProvider {
    /// Inspect a retained video with the same bounded container checks as acquired outputs.
    /// This does not decode frames, contact the supplier or mint an asset reference.
    pub fn inspect_video(bytes: &[u8]) -> Result<EncodedMediaFacts, FalMediaError> {
        inspect_mp4(bytes).map_err(|cause| error(FalMediaCause::Container(cause), None))
    }

    /// [`Self::inspect_video`] for a Seedance clip, which may also carry one AAC audio track:
    /// the video's facts and whether the audio track is there.
    pub fn inspect_seedance_video(
        bytes: &[u8],
    ) -> Result<(EncodedMediaFacts, bool), FalMediaError> {
        inspect_mp4_tracks(bytes, Mp4Audio::Allowed)
            .map_err(|cause| error(FalMediaCause::Container(cause), None))
    }

    pub(crate) fn new(
        config: FalMediaConfig,
        credential: &str,
        limits: NativeHttpLimits,
    ) -> Result<Self, FalMediaError> {
        if !is_valid_credential(credential)
            || limits.maximum_header_bytes > MAXIMUM_MEDIA_HEADER_BYTES
        {
            return Err(error(FalMediaCause::Profile, None));
        }
        let http = NativeHttp::new(limits, config.fixture_api.is_some())
            .map_err(|failure| error(FalMediaCause::Transport(failure.cause), None))?;
        let fetch = NativeMediaFetch::new(limits, config.pins.clone(), config.fixture_media)
            .map_err(|cause| error(FalMediaCause::Transport(cause), None))?;
        Ok(Self {
            config,
            credential: credential.to_owned(),
            http,
            fetch,
        })
    }

    pub async fn submit_video<'a>(
        &'a self,
        request: &'a FalVideoRequest,
        owner: RequestOwnerState<'_, FalVideoBasis>,
        cancellation: impl Future<Output = ()>,
    ) -> Result<FalVideoJob<'a>, FalMediaError> {
        let semantic = &request.checked().binding().semantic_basis.semantic;
        let p = &semantic.output_profile;
        let resolution_side = match p.resolution.as_str() {
            "480p" => 480,
            "720p" => 720,
            "1080p" => 1080,
            _ => 0,
        };
        let seedance_endpoint = seedance(&p.model);
        let wan_r2v = WanReferenceFamily::from_model(&p.model);
        let duration_ok = if let Some(family) = wan_r2v {
            family.duration_ok(p.duration_seconds)
        } else if let Some((_, tier)) = seedance_endpoint {
            match tier {
                SeedanceTier::V25 => SEEDANCE_25_SECONDS.contains(&p.duration_seconds),
                SeedanceTier::Standard | SeedanceTier::Fast => {
                    SEEDANCE_SECONDS.contains(&p.duration_seconds)
                }
            }
        } else {
            matches!(p.duration_seconds, 5 | 10)
        };
        let resolution_ok = resolution_side != 0
            && p.width.min(p.height) == resolution_side
            && wan_r2v.is_none_or(|family| family.resolution_ok(resolution_side))
            && !(seedance_endpoint.is_some_and(|(_, tier)| tier == SeedanceTier::Fast)
                && resolution_side > 720);
        if self.config.family != FalMediaFamily::Video
            || p.model != self.config.model()
            || !duration_ok
            || !resolution_ok
            || !is_bounded_image_size(p.width, p.height)
            || !valid_interval(p.accepted_duration_min, p.accepted_duration_max)
        {
            return Err(error(FalMediaCause::Profile, None));
        }
        let frames = semantic.reference_frames.as_slice();
        let Some(frame) = frames.first() else {
            return Err(error(FalMediaCause::Reference, None));
        };
        let most_frames = if let Some(family) = wan_r2v {
            family.max_references()
        } else {
            match seedance_endpoint {
                Some((SeedanceInput::References, SeedanceTier::V25)) => {
                    MAXIMUM_SEEDANCE_25_REFERENCES
                }
                Some((SeedanceInput::References, _)) => MAXIMUM_SEEDANCE_REFERENCES,
                Some((SeedanceInput::FirstFrame, _)) => 2,
                None if p.model == KLING_O1_IMAGE_TO_VIDEO => 2,
                None => 1,
            }
        };
        let takes_webp = seedance_endpoint.is_some() || wan_r2v.is_some();
        if frames.len() > most_frames
            || frames.iter().any(|frame| {
                frame.asset.kind != AssetKind::Image
                    || frame.asset.byte_length == 0
                    || frame.asset.byte_length > MAXIMUM_REFERENCE_FRAME_BYTES
                    || !reference_locator_ok(&frame.locator, takes_webp)
            })
        {
            return Err(error(FalMediaCause::Reference, None));
        }
        let max_prompt = if let Some(family) = wan_r2v {
            family.max_prompt_characters()
        } else if seedance_endpoint.is_some_and(|(_, tier)| tier == SeedanceTier::V25) {
            MAXIMUM_SEEDANCE_25_PROMPT_CHARACTERS
        } else {
            MAXIMUM_VIDEO_PROMPT_CHARACTERS
        };
        validate_prompt(&semantic.prompt, max_prompt)?;
        validate_declared(
            request.checked(),
            Duration::from_secs(u64::from(p.duration_seconds)),
            UsageUnit::VideoMillisecond,
        )?;
        // One reference loops back to itself; two references supply distinct bookends.
        // Kling's body has no resolution or seed fields.
        let body = if let Some(family) = wan_r2v {
            wan_reference_body(&semantic.prompt, p, frames, family)?
        } else if let Some((input, tier)) = seedance_endpoint {
            seedance_body(&semantic.prompt, p, frames, input, tier)?
        } else if p.model == KLING_O1_IMAGE_TO_VIDEO {
            let end = frames
                .last()
                .ok_or_else(|| error(FalMediaCause::Reference, None))?;
            json!({
                "prompt": semantic.prompt,
                "start_image_url": frame.locator,
                "end_image_url": end.locator,
                "duration": p.duration_seconds.to_string(),
            })
        } else {
            wan_video_body(&semantic.prompt, p, &frame.locator)
        };
        self.submit(
            request.checked(),
            owner,
            body,
            ExpectedMedia::Video(p.clone()),
            cancellation,
        )
        .await
    }

    pub async fn submit_sound<'a>(
        &'a self,
        request: &'a FalSoundRequest,
        owner: RequestOwnerState<'_, FalSoundBasis>,
        cancellation: impl Future<Output = ()>,
    ) -> Result<FalSoundJob<'a>, FalMediaError> {
        let semantic = &request.checked().binding().semantic_basis.semantic;
        let p = &semantic.output_profile;
        if self.config.family != FalMediaFamily::Sound
            || p.model != FalMediaFamily::Sound.model()
            || p.duration_seconds == 0
            || u64::from(p.duration_seconds) > MAXIMUM_CLIP_DURATION.as_secs()
            || p.steps == 0
            || p.steps > MAXIMUM_SOUND_STEPS
            || !(8000..=192000).contains(&p.sample_rate)
            || !matches!(p.channels, 1 | 2)
            || !matches!(p.bits_per_sample, 8 | 16 | 24 | 32)
            || !valid_interval(p.accepted_duration_min, p.accepted_duration_max)
            || semantic
                .loop_metadata
                .is_some_and(|v| v.first >= v.end_exclusive)
        {
            return Err(error(FalMediaCause::Profile, None));
        }
        validate_prompt(&semantic.intent, MAXIMUM_SOUND_PROMPT_CHARACTERS)?;
        validate_declared(
            request.checked(),
            Duration::from_secs(u64::from(p.duration_seconds)),
            UsageUnit::AudioMillisecond,
        )?;
        let body = sound_body(&semantic.intent, p);
        let expected = ExpectedMedia::Sound(p.clone(), semantic.loop_metadata);
        self.submit(request.checked(), owner, body, expected, cancellation)
            .await
    }

    async fn submit<'a, Semantic: Eq>(
        &'a self,
        request: &'a CheckedModalityRequest<Semantic>,
        owner: RequestOwnerState<'_, RequestBasis<Semantic>>,
        body: Value,
        expected: ExpectedMedia,
        cancellation: impl Future<Output = ()>,
    ) -> Result<FalMediaJob<'a, Semantic>, FalMediaError> {
        request
            .validate_current(RequestOwnerState {
                current: owner.current,
                elapsed: owner.elapsed,
                cancelled: owner.cancelled,
            })
            .map_err(|r| error(FalMediaCause::Owner(r), None))?;
        if request.binding().mode != ExecutionMode::Live {
            return Err(error(FalMediaCause::Profile, None));
        }
        let serialized =
            serde_json::to_vec(&body).map_err(|_| error(FalMediaCause::Payload, None))?;
        // The checked payload must be exactly the admitted typed request serialization.
        if !request.payload().is_empty() && request.payload() != serialized {
            return Err(error(FalMediaCause::Payload, None));
        }
        let path = format!("/{}", self.config.model());
        let response = self
            .execute(
                QueueCall::Submit,
                &path,
                serialized,
                request.binding().deadline.saturating_sub(owner.elapsed),
                cancellation,
                None,
            )
            .await?;
        let http = http_facts(&response, &self.credential);
        // A refused submit (a bad key, a rejected field, a server fault) is a status failure
        // whatever its body, so it is reported as one with the supplier's own words, not as a
        // queue reply that lost its identity.
        if !matches!(response.status, 200 | 202) {
            let named = parse_json(&response, None)
                .ok()
                .and_then(|value| request_id_of(&value));
            return Err(error(
                FalMediaCause::Status,
                named.as_ref().or(response.transport_request_id.as_ref()),
            )
            .with_http(&http));
        }
        let value = parse_json(&response, None).map_err(|failure| failure.with_http(&http))?;
        let id = request_id_of(&value).ok_or_else(|| {
            error(
                FalMediaCause::QueueIdentity,
                response.transport_request_id.as_ref(),
            )
            .with_http(&http)
        })?;
        // fal names a request under its endpoint's path, or under the owner and app that hold it
        // (`fal-ai/kling-video/requests/{id}` for `fal-ai/kling-video/o1/image-to-video`). Either
        // is this request on the queue host, so either is accepted; anything else is refused.
        let model = self.config.model();
        let fixture = self.config.fixture_api;
        let status = confined_url(&value, "status_url", Some("status"), &id, model, fixture)?;
        let result = confined_url(&value, "response_url", None, &id, model, fixture)?;
        let cancel = confined_url(&value, "cancel_url", Some("cancel"), &id, model, fixture)?;
        Ok(FalMediaJob {
            provider: self,
            request,
            id,
            status,
            result,
            cancel,
            expected,
            completed: false,
        })
    }

    /// The live unit price of a video endpoint in USD per second, from fal's pricing API. Read
    /// only: it sends no queue request and spends nothing. Anything but a USD per-second price
    /// for this endpoint is a `Pricing` refusal.
    pub async fn video_price_per_second(
        &self,
        deadline: Duration,
        cancellation: impl Future<Output = ()>,
    ) -> Result<f64, FalMediaError> {
        let model = self.config.model();
        let origin = self.config.fixture_api.map_or_else(
            || "https://api.fal.ai".to_owned(),
            |a| format!("http://{a}"),
        );
        let request = HttpRequest::fal_native(
            HttpMethod::Get,
            &format!("{origin}/v1/models/pricing?endpoint_id={model}"),
            &self.credential,
            Vec::new(),
        )
        .with_operation("pricing");
        let response = self
            .http
            .execute(request, deadline, cancellation)
            .await
            .map_err(|failure| error(FalMediaCause::Transport(failure.cause), None))?;
        let value = parse_json(&response, None)?;
        let price = value
            .get("prices")
            .and_then(Value::as_array)
            .and_then(|prices| {
                prices.iter().find(|entry| {
                    entry.get("endpoint_id").and_then(Value::as_str) == Some(model)
                        && entry.get("unit").and_then(Value::as_str) == Some("seconds")
                        && entry.get("currency").and_then(Value::as_str) == Some("USD")
                })
            })
            .and_then(|entry| entry.get("unit_price"))
            .and_then(Value::as_f64)
            .filter(|price| price.is_finite() && *price > 0.0);
        price.ok_or_else(|| error(FalMediaCause::Pricing, None))
    }

    pub(super) async fn execute(
        &self,
        call: QueueCall,
        path: &str,
        body: Vec<u8>,
        deadline: Duration,
        cancellation: impl Future<Output = ()>,
        id: Option<&ProviderRequestId>,
    ) -> Result<NativeHttpResponse, FalMediaError> {
        let origin = self.config.fixture_api.map_or_else(
            || "https://queue.fal.run".to_owned(),
            |a| format!("http://{a}"),
        );
        let request = HttpRequest::fal_native(
            call.method(),
            &format!("{origin}{path}"),
            &self.credential,
            body,
        )
        .with_operation(call.key());
        self.http
            .execute(request, deadline, cancellation)
            .await
            .map_err(|failure| {
                let mut value = error(FalMediaCause::Transport(failure.cause), id);
                if value.request_id.is_none() {
                    value.request_id = failure.transport_request_id;
                }
                value
            })
    }
}
