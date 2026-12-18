//! Request payload builders, output metadata verification, and queue URL confinement.

use std::{net::SocketAddr, time::Duration};

use serde_json::{Value, json};

use df_provider_api::CheckedModalityRequest;
use df_types::UsageUnit;

use crate::ProviderRequestId;
use crate::media_container::{EncodedMediaFacts, MediaTimebase};
use crate::native_http::{MAXIMUM_BODY_BYTES, NativeHttpResponse};
use crate::output_fetch::{MAXIMUM_LOCATOR_BYTES, fal_output_locator, strict_fal_locator};
use crate::text_schema::{TextSchemaLimits, parse_unique_json};

use super::models::{
    MAXIMUM_CLIP_DURATION, MAXIMUM_INLINE_REFERENCE_BYTES, SEEDANCE_ASPECT_RATIOS, SeedanceInput,
    SeedanceTier, WanReferenceFamily,
};
use super::types::{
    ExpectedMedia, FalMediaCause, FalMediaError, FalReferenceFrame, FalSoundProfile,
    FalVideoProfile, error,
};

pub(super) struct OutputFile {
    pub(super) locator: String,
    pub(super) metadata: Value,
}

pub(super) fn output_files(
    value: &Value,
    expected: &ExpectedMedia,
    id: &ProviderRequestId,
) -> Result<Vec<OutputFile>, FalMediaError> {
    let items: Vec<&Value> = match expected {
        ExpectedMedia::Video(_) => vec![
            value
                .get("video")
                .ok_or_else(|| error(FalMediaCause::Metadata, Some(id)))?,
        ],
        ExpectedMedia::Sound(_, _) => vec![
            value
                .get("audio")
                .ok_or_else(|| error(FalMediaCause::Metadata, Some(id)))?,
        ],
    };
    let mut files = Vec::with_capacity(items.len());
    for item in items {
        let locator = item
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| error(FalMediaCause::Metadata, Some(id)))?;
        let content_type = item.get("content_type").filter(|value| !value.is_null());
        let content_type_ok = match content_type {
            None => expected.content_type_optional(),
            Some(named) => named.as_str() == Some(expected.mime()),
        };
        if !item.is_object()
            || locator.len() > MAXIMUM_LOCATOR_BYTES
            || !fal_output_locator(locator)
            || !content_type_ok
            || files
                .iter()
                .any(|file: &OutputFile| file.locator == locator)
        {
            return Err(error(FalMediaCause::Metadata, Some(id)));
        }
        files.push(OutputFile {
            locator: locator.to_owned(),
            metadata: item.clone(),
        });
    }
    Ok(files)
}

/// Whether two frame sizes have the same aspect ratio, within two percent, and the first is
/// at least 320 pixels on its short side.
pub(super) fn same_frame_shape(actual: (u32, u32), requested: (u32, u32)) -> bool {
    let (width, height) = (u64::from(actual.0), u64::from(actual.1));
    let (requested_width, requested_height) = (u64::from(requested.0), u64::from(requested.1));
    if width.min(height) < 320 || requested_width == 0 || requested_height == 0 {
        return false;
    }
    // width / height against requested_width / requested_height, cross-multiplied.
    let left = width * requested_height;
    let right = height * requested_width;
    left.abs_diff(right) * 50 <= right
}

pub(super) fn validate_output(
    expected: &ExpectedMedia,
    metadata: &Value,
    facts: EncodedMediaFacts,
    id: &ProviderRequestId,
) -> Result<u128, FalMediaError> {
    let mismatch = || error(FalMediaCause::Metadata, Some(id));
    match (expected, facts) {
        (
            ExpectedMedia::Video(p),
            EncodedMediaFacts::Mp4 {
                width,
                height,
                frames,
                timebase,
            },
        ) => {
            // The supplier may return a smaller or larger frame than the profile asks for (720p
            // for a 1080p request): the shape must match, not the exact size.
            if !same_frame_shape((width, height), (p.width, p.height))
                || !duration_in(timebase, p.accepted_duration_min, p.accepted_duration_max)
                || optional_u64_mismatch(metadata, "width", u64::from(width))
                || optional_u64_mismatch(metadata, "height", u64::from(height))
                || optional_u64_mismatch(metadata, "num_frames", frames)
                || optional_number_mismatch(
                    metadata,
                    "duration",
                    timebase.ticks as f64 / f64::from(timebase.ticks_per_second),
                    DURATION_METADATA_TOLERANCE,
                )
                || optional_number_mismatch(
                    metadata,
                    "fps",
                    frames as f64 * f64::from(timebase.ticks_per_second) / timebase.ticks as f64,
                    FPS_METADATA_TOLERANCE,
                )
            {
                return Err(mismatch());
            }
            timebase
                .milliseconds_ceil()
                .map_err(|failure| error(FalMediaCause::Container(failure.cause), Some(id)))
        }
        (
            ExpectedMedia::Sound(p, loops),
            EncodedMediaFacts::PcmWave {
                sample_rate,
                channels,
                bits_per_sample,
                frames,
                timebase,
            },
        ) => {
            if (sample_rate, channels, bits_per_sample)
                != (p.sample_rate, p.channels, p.bits_per_sample)
                || !duration_in(timebase, p.accepted_duration_min, p.accepted_duration_max)
                || loops.is_some_and(|v| v.first >= v.end_exclusive || v.end_exclusive > frames)
                || optional_number_mismatch(
                    metadata,
                    "duration",
                    timebase.ticks as f64 / f64::from(timebase.ticks_per_second),
                    DURATION_METADATA_TOLERANCE,
                )
            {
                return Err(mismatch());
            }
            timebase
                .milliseconds_ceil()
                .map_err(|failure| error(FalMediaCause::Container(failure.cause), Some(id)))
        }
        _ => Err(mismatch()),
    }
}

/// Builds a WAN video submission body with the safety checker unconditionally enabled.
pub(super) fn wan_video_body(prompt: &str, profile: &FalVideoProfile, image_url: &str) -> Value {
    json!({
        "prompt": prompt,
        "image_url": image_url,
        "duration": profile.duration_seconds.to_string(),
        "resolution": profile.resolution,
        "seed": profile.seed,
        "enable_safety_checker": true,
        "enable_prompt_expansion": profile.prompt_expansion,
    })
}

/// Builds a HappyWan, Wan 3.0, or Wan 2.7 multi-image Reference-to-Video submission body with
/// the safety checker unconditionally enabled.
pub(super) fn wan_reference_body(
    prompt: &str,
    profile: &FalVideoProfile,
    frames: &[FalReferenceFrame],
    family: WanReferenceFamily,
) -> Result<Value, FalMediaError> {
    let aspect_ratio = family
        .aspect_ratios()
        .iter()
        .find(|(_, width, height)| {
            same_frame_shape((profile.width, profile.height), (*width, *height))
        })
        .map(|(key, _, _)| *key)
        .ok_or_else(|| error(FalMediaCause::Profile, None))?;
    let locators: Vec<&str> = frames.iter().map(|frame| frame.locator.as_str()).collect();
    let body = match family {
        WanReferenceFamily::HappyWan => json!({
            "prompt": prompt,
            "reference_image_urls": locators,
            "resolution": profile.resolution,
            "aspect_ratio": aspect_ratio,
            "duration": profile.duration_seconds,
            "audio": true,
            "enable_safety_checker": true,
        }),
        WanReferenceFamily::Wan3 => json!({
            "prompt": prompt,
            "reference_image_urls": locators,
            "resolution": profile.resolution,
            "aspect_ratio": aspect_ratio,
            "duration": profile.duration_seconds,
            "audio": true,
            "enable_prompt_expansion": profile.prompt_expansion,
            "enable_safety_checker": true,
        }),
        WanReferenceFamily::Wan27 => json!({
            "prompt": prompt,
            "reference_image_urls": locators,
            "resolution": profile.resolution,
            "aspect_ratio": aspect_ratio,
            "duration": profile.duration_seconds,
            "multi_shots": false,
            "enable_safety_checker": true,
        }),
    };
    Ok(body)
}

/// Builds a sound submission body with the safety checker unconditionally enabled.
pub(super) fn sound_body(intent: &str, profile: &FalSoundProfile) -> Value {
    json!({
        "prompt": intent,
        "seconds_total": profile.duration_seconds,
        "num_inference_steps": profile.steps,
        "seed": profile.seed,
        "enable_safety_checker": true,
    })
}

/// The Seedance 2 request body: the profile's resolution, duration and aspect ratio, and its
/// pictures as `input` takes them. The codec is H.264, the one video codec the container check
/// accepts; audio is on (an AAC track, which Seedance's clips may carry) and costs the same.
pub(super) fn seedance_body(
    prompt: &str,
    profile: &FalVideoProfile,
    frames: &[FalReferenceFrame],
    input: SeedanceInput,
    tier: SeedanceTier,
) -> Result<Value, FalMediaError> {
    let aspect_ratio = SEEDANCE_ASPECT_RATIOS
        .iter()
        .find(|(_, width, height)| {
            same_frame_shape((profile.width, profile.height), (*width, *height))
        })
        .map(|(key, _, _)| *key)
        .ok_or_else(|| error(FalMediaCause::Profile, None))?;
    let mut body = json!({
        "prompt": prompt,
        "resolution": profile.resolution,
        "duration": profile.duration_seconds.to_string(),
        "aspect_ratio": aspect_ratio,
        "generate_audio": true,
        "codec": "H264",
    });
    if tier == SeedanceTier::V25 {
        body["output_format"] = json!("mp4");
        if input == SeedanceInput::References {
            body["task"] = json!("reference");
        }
    }
    match (input, frames) {
        (SeedanceInput::FirstFrame, [first]) => body["image_url"] = json!(first.locator),
        (SeedanceInput::FirstFrame, [first, end]) => {
            body["image_url"] = json!(first.locator);
            body["end_image_url"] = json!(end.locator);
        }
        (SeedanceInput::References, _) => {
            let locators: Vec<&str> = frames.iter().map(|frame| frame.locator.as_str()).collect();
            body["image_urls"] = json!(locators);
        }
        (SeedanceInput::FirstFrame, _) => return Err(error(FalMediaCause::Reference, None)),
    }
    Ok(body)
}

/// A reference frame is a fal.media locator (at most 8192 bytes), or an inline JPEG or PNG (and
/// WebP where the endpoint takes it) the queue accepts as a data URI. The inline form is bounded
/// by the frame's declared byte length, and it is base64 only, so nothing else can ride in the
/// field.
pub(super) fn reference_locator_ok(locator: &str, takes_webp: bool) -> bool {
    let inline = locator
        .strip_prefix("data:image/jpeg;base64,")
        .or_else(|| locator.strip_prefix("data:image/png;base64,"))
        .or_else(|| {
            takes_webp
                .then(|| locator.strip_prefix("data:image/webp;base64,"))
                .flatten()
        });
    match inline {
        Some(data) => {
            !data.is_empty()
                && data.len() <= MAXIMUM_INLINE_REFERENCE_BYTES
                && data
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='))
        }
        None => locator.len() <= MAXIMUM_LOCATOR_BYTES && strict_fal_locator(locator),
    }
}

fn optional_u64_mismatch(value: &Value, field: &str, expected: u64) -> bool {
    value
        .get(field)
        .is_some_and(|v| v.as_u64() != Some(expected))
}

/// Tolerance for reported container `duration` (seconds) against the video track clock: MP4
/// muxers report `max(video_duration, audio_duration)`, where AAC frame padding can exceed the
/// video track by a few 21–23 ms frames (e.g. `4.04` s container vs `4.00` s video track on
/// Wan 3.0), and suppliers round floats to 6 decimal places (e.g. `4.041667`).
const DURATION_METADATA_TOLERANCE: f64 = 0.1;
/// Tolerance for reported `fps` rounded by supplier JSON formatting.
const FPS_METADATA_TOLERANCE: f64 = 1e-3;

fn optional_number_mismatch(value: &Value, field: &str, expected: f64, tolerance: f64) -> bool {
    value.get(field).is_some_and(|v| {
        v.as_f64()
            .is_none_or(|observed| !observed.is_finite() || (observed - expected).abs() > tolerance)
    })
}

pub(super) fn valid_interval(minimum: Duration, maximum: Duration) -> bool {
    !minimum.is_zero() && minimum <= maximum && maximum <= MAXIMUM_CLIP_DURATION
}

fn duration_in(time: MediaTimebase, minimum: Duration, maximum: Duration) -> bool {
    let actual = u128::from(time.ticks) * 1_000_000_000;
    let scale = u128::from(time.ticks_per_second);
    scale > 0 && actual >= minimum.as_nanos() * scale && actual <= maximum.as_nanos() * scale
}

pub(super) fn validate_prompt(prompt: &str, maximum: usize) -> Result<(), FalMediaError> {
    if prompt.trim().is_empty() || prompt.len() > maximum * 4 || prompt.chars().count() > maximum {
        return Err(error(FalMediaCause::Payload, None));
    }
    Ok(())
}

pub(super) fn validate_declared<Semantic>(
    request: &CheckedModalityRequest<Semantic>,
    duration: Duration,
    unit: UsageUnit,
) -> Result<(), FalMediaError> {
    let usage = request.usage();
    if usage.tokens() != 0
        || usage.duration() != duration
        || usage.usage().unit() != unit
        || usage.usage().quantity() != duration.as_millis()
        || request.limits().max_usage().unit() != unit
    {
        return Err(error(FalMediaCause::Profile, None));
    }
    Ok(())
}

/// The queue request id a reply names, when it is a valid one.
pub(super) fn request_id_of(value: &Value) -> Option<ProviderRequestId> {
    value
        .get("request_id")
        .and_then(Value::as_str)
        .filter(|id| valid_id(id))
        .and_then(|id| ProviderRequestId::new(id).ok())
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// Maximum admitted length of a fal queue callback URL.
const MAXIMUM_QUEUE_URL_BYTES: usize = 2_048;

/// Strips the permitted queue origin (`https://queue.fal.run`, or the configured loopback fixture
/// origin in tests) from `url`, returning the leading-slash path.
fn strip_queue_origin(url: &str, fixture_api: Option<SocketAddr>) -> Option<&str> {
    if let Some(rest) = url.strip_prefix("https://queue.fal.run")
        && rest.starts_with('/')
    {
        return Some(rest);
    }
    if let Some(address) = fixture_api {
        let prefix = format!("http://{address}");
        if let Some(rest) = url.strip_prefix(&prefix)
            && rest.starts_with('/')
        {
            return Some(rest);
        }
    }
    None
}

/// Whether `url` is this request on fal's queue host (or the configured loopback fixture in tests):
/// `<origin>/<model-or-base-app>/requests/<id>`, then nothing or the expected `suffix`.
/// Enforces max length (`<= 2_048`), rejects `%`, `\`, control chars, userinfo, queries,
/// fragments, and dot path segments (`.` / `..`), and binds the path prefix to `model`.
pub(super) fn queue_url_confined(
    url: &str,
    id: &ProviderRequestId,
    suffix: Option<&str>,
    model: &str,
    fixture_api: Option<SocketAddr>,
) -> bool {
    if url.is_empty()
        || url.len() > MAXIMUM_QUEUE_URL_BYTES
        || url.bytes().any(|b| !(0x21..=0x7e).contains(&b))
        || url.contains(['?', '#', '\\', '%', '@'])
    {
        return false;
    }
    let Some(raw_path) = strip_queue_origin(url, fixture_api) else {
        return false;
    };
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return false;
    }
    let tail = &raw_path[1..];
    if tail
        .split('/')
        .any(|part| part.is_empty() || matches!(part, "." | ".."))
    {
        return false;
    }
    let Some((app, rest)) = tail.rsplit_once("/requests/") else {
        return false;
    };
    let base_model = model.split('/').take(2).collect::<Vec<_>>().join("/");
    if app != model && app != base_model {
        return false;
    }
    match suffix {
        Some(expected) => rest == format!("{}/{expected}", id.as_str()),
        None => rest == id.as_str() || rest == format!("{}/response", id.as_str()),
    }
}

/// The queue URL a reply names in `field`, when it is confined to this request (see
/// [`queue_url_confined`]; a `suffix` of `None` is the result URL).
pub(super) fn confined_url(
    value: &Value,
    field: &str,
    suffix: Option<&str>,
    id: &ProviderRequestId,
    model: &str,
    fixture_api: Option<SocketAddr>,
) -> Result<String, FalMediaError> {
    let url = value
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| error(FalMediaCause::QueueUrls, Some(id)))?;
    if !queue_url_confined(url, id, suffix, model, fixture_api) {
        return Err(error(FalMediaCause::QueueUrls, Some(id)));
    }
    Ok(url.to_owned())
}

pub(super) fn queue_path(
    url: &str,
    fixture_api: Option<SocketAddr>,
) -> Result<&str, FalMediaError> {
    strip_queue_origin(url, fixture_api).ok_or_else(|| error(FalMediaCause::QueueUrls, None))
}

pub(super) fn parse_json(
    response: &NativeHttpResponse,
    id: Option<&ProviderRequestId>,
) -> Result<Value, FalMediaError> {
    parse_unique_json(
        &response.body,
        TextSchemaLimits {
            maximum_schema_bytes: MAXIMUM_BODY_BYTES,
            maximum_depth: 32,
            maximum_nodes: 65_536,
        },
    )
    .map_err(|_| {
        error(
            FalMediaCause::Json,
            id.or(response.transport_request_id.as_ref()),
        )
    })
}
