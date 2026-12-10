//! One segmentation of one picture through the fal SAM backend (SAM 3.1 by default), with no
//! journal, no database and no durable job.
//!
//! The durable service is the way the game asks for analyses it will keep; this is the direct door
//! for a developer tool that wants the layout of a single picture now, beside `oneshot` for
//! generation. It builds the same supplier request the service's segmentation stage builds (the
//! picture prepared as a scene plate, one noun prompt, fal's queue submit, GET-only polling to
//! completion) and reads the answer with the same parser, so its masks are the service's masks:
//! zero-based runs over the prepared picture's size, which is the source size up to a long side
//! of 2560 pixels.
//!
//! It never prices anything, never retries and never falls back to another provider: a refusal,
//! a timeout or a malformed answer comes back as a typed `SegmentError` and the caller decides.
//! The credential is passed in by the caller and never logged; nothing here reads the environment.
//!
//! `segment` is `Send`, so a host awaits it on its own task; hashing, decoding and preparing the
//! picture run on a blocking thread.
//!
//! `segment_with_forge` (`forge`) is the same door through the owner's local Forge studio: the
//! same request, mask set, phases and typed error, from Forge's SAM 3.1 engine.

mod forge;

pub use self::forge::segment_with_forge;

use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use df_providers::SendState;
use df_types::saturating_millis;

use crate::backends::analysis::standalone::{
    PreparedSegmentation, SegmentationInput, parse_segmentation,
};
use crate::config::{AnalysisPreparationLimits, SegmentationProvider, SegmentationRoute};
use crate::listed::listed_enum;
use crate::request::{AssetDigest, SourceRef};
use crate::runtime::RuntimeError;
use crate::service::analysis_types::SegmentationPreparation;
pub use crate::service::analysis_types::{
    AnalysisMask, AnalysisMaskRun, AnalysisMaskSet, AnalysisUnit, SegmentationPrompt,
};
use crate::{AccountHandle, ApiEndpoint, ModelName};

/// fal's queue origin.
pub const DEFAULT_ENDPOINT: &str = "https://queue.fal.run";
/// The owner's segmentation model.
pub const DEFAULT_MODEL: &str = "fal-ai/sam-3-1/image-rle";
/// The most instances one scan returns (the supplier contract's bound).
pub const MAXIMUM_MASKS: u32 = 32;
/// The largest JSON answer read from a segmentation scan, in bytes (16 MiB).
pub const MAXIMUM_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
/// The longest a scan may take: the native HTTP client's own ceiling.
pub const MAXIMUM_TIMEOUT: Duration = df_providers::MAXIMUM_EXCHANGE_TIME;
/// The most decoded picture memory the preparation may use, in bytes.
pub const MAXIMUM_DECODED_BYTES: u64 = 512 * 1024 * 1024;
/// The largest prepared picture, in bytes.
pub const MAXIMUM_PICTURE_BYTES: u64 = 64 * 1024 * 1024;
/// The largest supplier request, in bytes: the native HTTP client's own ceiling (a lossless
/// widening; `usize` is at most 64 bits on every supported target).
pub const MAXIMUM_REQUEST_BYTES: u64 = df_providers::MAXIMUM_BODY_BYTES as u64;

/// Where to send the scan and with what key.
#[derive(Clone)]
pub struct SegmentConfig {
    /// The supplier origin, such as `https://queue.fal.run`.
    pub endpoint: String,
    /// The model path, such as `fal-ai/sam-3-1/image-rle`.
    pub model: String,
    /// The supplier key. Never logged.
    pub credential: String,
    /// The absolute limit for submit and polling together.
    pub timeout: Duration,
}

impl std::fmt::Debug for SegmentConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SegmentConfig")
            .field("endpoint", &self.endpoint)
            .field("model", &self.model)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

/// One picture to scan.
#[derive(Debug, Clone)]
pub struct SegmentRequest {
    /// The picture's bytes (PNG, JPEG or WebP).
    pub source: Vec<u8>,
    /// The one noun the supplier looks for.
    pub prompt: SegmentationPrompt,
    /// Words to look for in place of the prompt's own word (a thing a player named, up to 64
    /// characters), when given: fal's SAM takes any noun phrase. Forge's segmentation takes only
    /// the prompt's word, so it refuses them.
    pub noun: Option<String>,
    /// 1 to `MAXIMUM_MASKS`.
    pub maximum_masks: u32,
}

listed_enum! {
    keyed
    /// Why a scan did not give masks. The supplier causes keep the runtime's cause instead of
    /// one "supplier" or "timeout" bucket.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SegmentCause {
        /// The endpoint, model, key or limits are not usable.
        Configuration,
        /// The picture could not be read or prepared within the limits.
        Picture,
        /// The supplier refused the request.
        Refused,
        /// The supplier rate-limited the key.
        RateLimited,
        /// The supplier quota is exhausted or blocks the call.
        Quota,
        /// The supplier's outcome is unknown.
        Unknown,
        /// The supplier failed.
        Failure,
        /// The time limit passed before the answer.
        Expired,
        /// The scan was cancelled before the answer.
        Cancelled,
        /// The answer did not have the contract's shape.
        Malformed,
    }
}

impl SegmentCause {
    /// A short stable name for a log line.
    pub fn key(self) -> &'static str {
        match self {
            Self::Configuration => "configuration",
            Self::Picture => "picture",
            Self::Refused => "refused",
            Self::RateLimited => "rate_limited",
            Self::Quota => "quota",
            Self::Unknown => "unknown",
            Self::Failure => "failure",
            Self::Expired => "expired",
            Self::Cancelled => "cancelled",
            Self::Malformed => "malformed",
        }
    }

    fn from_runtime(error: &RuntimeError) -> Self {
        match error {
            RuntimeError::InvalidConfiguration | RuntimeError::CredentialUnavailable => {
                Self::Configuration
            }
            RuntimeError::SourceDenied | RuntimeError::UnsupportedCapability => Self::Picture,
            RuntimeError::ProviderRefused => Self::Refused,
            RuntimeError::SupplierRateLimited => Self::RateLimited,
            RuntimeError::SupplierQuotaExhausted | RuntimeError::QuotaBlocked { .. } => Self::Quota,
            RuntimeError::ProviderUnknown => Self::Unknown,
            RuntimeError::SupplierFailure(_) => Self::Failure,
            RuntimeError::Expired => Self::Expired,
            RuntimeError::Cancelled => Self::Cancelled,
            _ => Self::Malformed,
        }
    }
}

/// Why a scan did not give masks, and how far its request got toward the supplier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentError {
    pub cause: SegmentCause,
    pub send_state: SendState,
}

impl SegmentError {
    /// A refusal before anything was sent.
    const fn unsent(cause: SegmentCause) -> Self {
        Self {
            cause,
            send_state: SendState::Unsent,
        }
    }

    /// A runtime failure at a point the request had reached `send_state`.
    fn from_runtime(error: &RuntimeError, send_state: SendState) -> Self {
        Self {
            cause: SegmentCause::from_runtime(error),
            send_state,
        }
    }

    /// The cause's key, for a log line.
    pub fn key(self) -> &'static str {
        self.cause.key()
    }
}

impl std::fmt::Display for SegmentError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "the scan gave no masks: {} ({})",
            self.cause.key(),
            self.send_state.key()
        )
    }
}

impl std::error::Error for SegmentError {}

/// How long each phase of a scan took, in milliseconds: preparing the picture, the supplier's
/// submit, and polling to the answer (with reading it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentPhases {
    pub prepare_ms: u64,
    pub submit_ms: u64,
    pub resume_ms: u64,
}

/// A scan's masks and its phase timings.
#[derive(Debug, Clone, PartialEq)]
pub struct Segmented {
    pub masks: AnalysisMaskSet,
    pub phases: SegmentPhases,
}

/// Scans one picture and returns its masks at the prepared picture's size, with the time each
/// phase took.
pub async fn segment(
    config: &SegmentConfig,
    request: SegmentRequest,
) -> Result<Segmented, SegmentError> {
    let configuration = SegmentError::unsent(SegmentCause::Configuration);
    if !(1..=MAXIMUM_MASKS).contains(&request.maximum_masks)
        || config.timeout.is_zero()
        || config.timeout > MAXIMUM_TIMEOUT
    {
        return Err(configuration);
    }
    let route = SegmentationRoute {
        provider: SegmentationProvider::Fal,
        account: AccountHandle::new("oneshot-segment").map_err(|_| configuration)?,
        model: ModelName::new(&config.model).map_err(|_| configuration)?,
        endpoint: ApiEndpoint::new(&config.endpoint).map_err(|_| configuration)?,
    };
    let (prompt, maximum_masks) = (request.prompt, request.maximum_masks);
    let (timeout, credential) = (config.timeout, config.credential.clone());
    let started = Instant::now();
    let mut prepared =
        tokio::task::spawn_blocking(move || prepare(&request, &route, timeout, &credential))
            .await
            // A preparation that panicked never produced a picture to send.
            .map_err(|_| SegmentError::unsent(SegmentCause::Picture))??;
    let prepare_ms = saturating_millis(started.elapsed());
    let (width_px, height_px) = (prepared.width_px, prepared.height_px);
    let started = Instant::now();
    // A failed submit may have reached the supplier: only an answer says it did.
    let raw = prepared
        .submit()
        .await
        .map_err(|error| SegmentError::from_runtime(&error, submit_send_state(&error)))?;
    let submit_ms = saturating_millis(started.elapsed());
    // From here the supplier has answered the submit.
    let answered = |cause| SegmentError {
        cause,
        send_state: SendState::KnownSent,
    };
    if raw.status == RATE_LIMITED_STATUS {
        return Err(answered(SegmentCause::RateLimited));
    }
    let failed = |error: RuntimeError| answered(SegmentCause::from_runtime(&error));
    let checkpoint = prepared.checkpoint(&raw).map_err(failed)?;
    let started = Instant::now();
    let answer = prepared.resume(&checkpoint).await.map_err(failed)?;
    if answer.status == RATE_LIMITED_STATUS {
        return Err(answered(SegmentCause::RateLimited));
    }
    let value = parse_segmentation_json(&answer.body).map_err(answered)?;
    let masks = parse_segmentation(&value, prompt, width_px, height_px, maximum_masks)
        .map_err(|_| answered(SegmentCause::Malformed))?;
    Ok(Segmented {
        masks,
        phases: SegmentPhases {
            prepare_ms,
            submit_ms,
            resume_ms: saturating_millis(started.elapsed()),
        },
    })
}

/// The HTTP status a supplier rate limit answers with.
const RATE_LIMITED_STATUS: u16 = 429;
/// Maximum JSON nesting depth accepted in a segmentation response.
const MAXIMUM_JSON_DEPTH: usize = 16;
/// Maximum JSON nodes accepted in a segmentation response.
const MAXIMUM_JSON_NODES: usize = 262_144;

/// Parses a segmentation response JSON body under strict byte, depth, node, and unique-key caps.
fn parse_segmentation_json(bytes: &[u8]) -> Result<serde_json::Value, SegmentCause> {
    df_providers::parse_unique_json(
        bytes,
        df_providers::TextSchemaLimits {
            maximum_schema_bytes: MAXIMUM_RESPONSE_BYTES,
            maximum_depth: MAXIMUM_JSON_DEPTH,
            maximum_nodes: MAXIMUM_JSON_NODES,
        },
    )
    .map_err(|_| SegmentCause::Malformed)
}

/// How far a submit that returned no answer got: refused before sending, or possibly sent.
fn submit_send_state(error: &RuntimeError) -> SendState {
    match error {
        RuntimeError::Disabled | RuntimeError::InvalidRecord => SendState::Unsent,
        _ => SendState::PossiblySent,
    }
}

/// Hashes, decodes and prepares the picture as a scene plate, on a blocking thread.
fn prepare(
    request: &SegmentRequest,
    route: &SegmentationRoute,
    timeout: Duration,
    credential: &str,
) -> Result<PreparedSegmentation, SegmentError> {
    let source_digest: [u8; 32] = Sha256::digest(&request.source).into();
    let picture = SegmentError::unsent(SegmentCause::Picture);
    let pin = SourceRef {
        asset: df_assets::AssetId::from_bytes(&source_digest[..16]).map_err(|_| picture)?,
        digest: AssetDigest::from_bytes(source_digest),
        audience: df_assets::Audience::PublicStatic,
    };
    let preparation = AnalysisPreparationLimits {
        max_picture_bytes: MAXIMUM_PICTURE_BYTES,
        max_request_bytes: MAXIMUM_REQUEST_BYTES,
        ..Default::default()
    };
    PreparedSegmentation::prepare(
        SegmentationInput {
            source: &request.source,
            source_pin: &pin,
            prompt: request.prompt,
            noun: request.noun.as_deref(),
            preparation_recipe: SegmentationPreparation::ScenePlate,
            maximum_masks: request.maximum_masks,
            route,
            preparation: &preparation,
            max_decoded_bytes: MAXIMUM_DECODED_BYTES,
            timeout,
            maximum_response_bytes: MAXIMUM_RESPONSE_BYTES,
        },
        credential,
    )
    .map_err(|error| match error {
        RuntimeError::InvalidRecord | RuntimeError::SourceDenied => picture,
        // Preparation refuses limits the HTTP client cannot take as an unsupported capability.
        RuntimeError::UnsupportedCapability => SegmentError::unsent(SegmentCause::Configuration),
        other => SegmentError::from_runtime(&other, SendState::Unsent),
    })
}

/// Whether `noun` can be looked for in place of a prompt's own word ([`SegmentRequest::noun`]):
/// some words, at most 64 characters, no control characters.
pub fn is_noun(noun: &str) -> bool {
    crate::backends::analysis::standalone::is_noun(noun)
}

/// The SHA-256 of a picture's bytes as lowercase hex: the identity a layout is bound to.
pub fn picture_sha256(bytes: &[u8]) -> String {
    crate::lower_hex(&Sha256::digest(bytes))
}

/// The box and the head point of one instance, in pixels of its mask set's picture: `left` and
/// `top` inclusive, `right` and `bottom` exclusive; the head point is the mean column of the
/// mask's topmost rows, on its top row (just above the crown for a person).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InstanceGeometry {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
    pub head_x: f32,
    pub head_y: u32,
}

/// `mask` cut down to its figure: the one 8-connected piece holding the head point (the mean
/// column of the topmost `head_rows` rows, on the top row), or the piece nearest to it when none
/// holds it. Separate pieces elsewhere in the picture are dropped, so the box, the head point and
/// the PNG taken from the result all agree. `None` for an empty mask or runs that do not fit the
/// picture.
pub fn figure_of(
    set: &AnalysisMaskSet,
    mask: &AnalysisMask,
    head_rows: u32,
) -> Option<AnalysisMask> {
    let rows = df_providers::MaskRows::from_runs(
        set.width_px,
        set.height_px,
        mask.runs
            .iter()
            .map(|run| df_providers::MaskRun {
                start: run.start,
                length: run.length,
            })
            .collect(),
    )
    .ok()?;
    let (head_x, head_y) = rows.top_centre(head_rows)?;
    let width = usize::try_from(set.width_px).ok()?;
    let height = usize::try_from(set.height_px).ok()?;
    let mut labels = vec![0u32; width.checked_mul(height)?];
    for run in &mask.runs {
        let start = usize::try_from(run.start).ok()?;
        labels[start..start + usize::try_from(run.length).ok()?].fill(u32::MAX);
    }
    let mut components = 0u32;
    let mut pending = Vec::new();
    for seed in 0..labels.len() {
        if labels[seed] != u32::MAX {
            continue;
        }
        components += 1;
        labels[seed] = components;
        pending.push(seed);
        while let Some(at) = pending.pop() {
            let (x, y) = (at % width, at / width);
            for ny in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                    let next = ny * width + nx;
                    if labels[next] == u32::MAX {
                        labels[next] = components;
                        pending.push(next);
                    }
                }
            }
        }
    }
    let head_column = (head_x.round().max(0.0) as usize).min(width - 1);
    let head_row = usize::try_from(head_y).ok()?.min(height - 1);
    let held = labels[head_row * width + head_column];
    let kept = if held != 0 {
        held
    } else {
        let squared = |at: usize| {
            let dx = (at % width).abs_diff(head_column) as u64;
            let dy = (at / width).abs_diff(head_row) as u64;
            dx * dx + dy * dy
        };
        let nearest = (0..labels.len())
            .filter(|&at| labels[at] != 0)
            .min_by_key(|&at| squared(at))?;
        labels[nearest]
    };
    let mut runs: Vec<AnalysisMaskRun> = Vec::new();
    for (at, _) in labels
        .iter()
        .enumerate()
        .filter(|(_, label)| **label == kept)
    {
        let at = u32::try_from(at).ok()?;
        match runs.last_mut() {
            Some(run) if run.start + run.length == at => run.length += 1,
            _ => runs.push(AnalysisMaskRun {
                start: at,
                length: 1,
            }),
        }
    }
    Some(AnalysisMask {
        index: mask.index,
        score: mask.score,
        runs,
    })
}

/// The geometry of `mask` in `set`, or `None` for an empty or unreadable mask. `head_rows` is how
/// many of the topmost rows are averaged for the head point.
pub fn instance_geometry(
    set: &AnalysisMaskSet,
    mask: &AnalysisMask,
    head_rows: u32,
) -> Option<InstanceGeometry> {
    let rows = df_providers::MaskRows::from_runs(
        set.width_px,
        set.height_px,
        mask.runs
            .iter()
            .map(|run| df_providers::MaskRun {
                start: run.start,
                length: run.length,
            })
            .collect(),
    )
    .ok()?;
    let bounds = rows.bounds()?;
    let (head_x, head_y) = rows.top_centre(head_rows)?;
    Some(InstanceGeometry {
        left: bounds.left,
        top: bounds.top,
        right: bounds.right,
        bottom: bounds.bottom,
        head_x,
        head_y,
    })
}

/// Hard ceiling on either side of a rendered mask data URL, in pixels.
const MAXIMUM_IMAGE_SIDE_PX: u32 = 8_192;
/// Hard ceiling on total pixels in a rendered mask data URL.
const MAXIMUM_IMAGE_PIXELS: u64 = crate::output::MAXIMUM_OUTPUT_PIXELS;

/// The mask of one instance as a PNG data URL the size of its mask set's picture: white where the
/// instance is, fully transparent elsewhere, so a page can paint it with CSS `mask-image`. `None`
/// for a mask whose dimensions exceed safe bounds or whose runs do not fit the picture.
pub fn mask_data_url(set: &AnalysisMaskSet, mask: &AnalysisMask) -> Option<String> {
    use base64::Engine as _;
    if set.width_px == 0
        || set.height_px == 0
        || set.width_px > MAXIMUM_IMAGE_SIDE_PX
        || set.height_px > MAXIMUM_IMAGE_SIDE_PX
    {
        return None;
    }
    let total = u64::from(set.width_px).checked_mul(u64::from(set.height_px))?;
    if total > MAXIMUM_IMAGE_PIXELS {
        return None;
    }
    let byte_len = usize::try_from(total).ok()?.checked_mul(2)?;
    let mut pixels = vec![0u8; byte_len];
    for run in &mask.runs {
        let start = u64::from(run.start);
        let end = start.checked_add(u64::from(run.length))?;
        if end > total {
            return None;
        }
        for index in start..end {
            let at = usize::try_from(index).ok()?.checked_mul(2)?;
            pixels[at] = 255;
            pixels[at + 1] = 255;
        }
    }
    let image = image::GrayAlphaImage::from_raw(set.width_px, set.height_px, pixels)?;
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageLumaA8(image)
        .write_to(&mut out, image::ImageFormat::Png)
        .ok()?;
    Some(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(out.into_inner())
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(model: &str, credential: &str) -> SegmentConfig {
        SegmentConfig {
            endpoint: "http://127.0.0.1:9".to_owned(),
            model: model.to_owned(),
            credential: credential.to_owned(),
            timeout: Duration::from_secs(5),
        }
    }

    fn request(source: Vec<u8>, maximum_masks: u32) -> SegmentRequest {
        SegmentRequest {
            source,
            prompt: SegmentationPrompt::Person,
            noun: None,
            maximum_masks,
        }
    }

    fn png() -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(40, 20, image::Rgba([20, 40, 60, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[tokio::test]
    async fn a_mask_count_outside_the_contract_is_refused_before_any_call() {
        for count in [0, MAXIMUM_MASKS + 1] {
            let result = segment(&config(DEFAULT_MODEL, "key"), request(png(), count)).await;
            assert_eq!(
                result,
                Err(SegmentError::unsent(SegmentCause::Configuration))
            );
        }
    }

    #[tokio::test]
    async fn an_empty_key_is_refused_before_any_call() {
        let result = segment(&config(DEFAULT_MODEL, ""), request(png(), 8)).await;
        assert_eq!(
            result,
            Err(SegmentError::unsent(SegmentCause::Configuration))
        );
    }

    #[tokio::test]
    async fn bytes_that_are_not_a_picture_are_refused_before_any_call() {
        let result = segment(
            &config(DEFAULT_MODEL, "key"),
            request(b"not a picture".to_vec(), 8),
        )
        .await;
        assert_eq!(result, Err(SegmentError::unsent(SegmentCause::Picture)));
    }

    #[test]
    fn each_runtime_cause_keeps_its_own_key() {
        use crate::execution::FailureCause;
        let causes = [
            (RuntimeError::SupplierRateLimited, "rate_limited"),
            (RuntimeError::SupplierQuotaExhausted, "quota"),
            (
                RuntimeError::QuotaBlocked {
                    retry_at_ms: None,
                    notice: None,
                },
                "quota",
            ),
            (RuntimeError::ProviderUnknown, "unknown"),
            (
                RuntimeError::SupplierFailure(FailureCause::RateLimited),
                "failure",
            ),
            (RuntimeError::Expired, "expired"),
            (RuntimeError::Cancelled, "cancelled"),
            (RuntimeError::ProviderRefused, "refused"),
            (RuntimeError::InvalidConfiguration, "configuration"),
            (RuntimeError::SourceDenied, "picture"),
            (RuntimeError::InvalidRecord, "malformed"),
        ];
        for (error, key) in causes {
            let failure = SegmentError::from_runtime(&error, SendState::PossiblySent);
            assert_eq!(failure.key(), key, "{error:?}");
            assert_eq!(failure.send_state, SendState::PossiblySent);
        }
        for cause in SegmentCause::ALL {
            assert_eq!(SegmentCause::from_key(cause.key()), Some(*cause));
        }
    }

    #[test]
    fn a_submit_without_an_answer_is_possibly_sent_unless_refused_before_sending() {
        assert_eq!(
            submit_send_state(&RuntimeError::ProviderUnknown),
            SendState::PossiblySent
        );
        assert_eq!(
            submit_send_state(&RuntimeError::Expired),
            SendState::PossiblySent
        );
        assert_eq!(
            submit_send_state(&RuntimeError::Disabled),
            SendState::Unsent
        );
    }

    #[tokio::test]
    async fn a_rate_limited_submit_keeps_its_cause_and_says_it_was_sent() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut chunk = [0u8; 65_536];
            let header_end = loop {
                let count = stream.read(&mut chunk).unwrap();
                assert_ne!(count, 0);
                bytes.extend_from_slice(&chunk[..count]);
                if let Some(at) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                    break at + 4;
                }
            };
            let head = String::from_utf8_lossy(&bytes[..header_end]).to_ascii_lowercase();
            let length: usize = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .map_or(0, |value| value.trim().parse().unwrap());
            while bytes.len() < header_end + length {
                let count = stream.read(&mut chunk).unwrap();
                assert_ne!(count, 0);
                bytes.extend_from_slice(&chunk[..count]);
            }
            stream
                .write_all(
                    b"HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\n\
                      Content-Length: 2\r\nConnection: close\r\n\r\n{}",
                )
                .unwrap();
        });
        let mut fixture = config(DEFAULT_MODEL, "key");
        fixture.endpoint = format!("http://{address}");
        let result = segment(&fixture, request(png(), 8)).await;
        server.join().unwrap();
        assert_eq!(
            result,
            Err(SegmentError {
                cause: SegmentCause::RateLimited,
                send_state: SendState::KnownSent,
            })
        );
    }

    #[test]
    fn the_scan_future_can_move_between_worker_threads() {
        fn assert_send<T: Send>(_: &T) {}
        let config = config(DEFAULT_MODEL, "key");
        assert_send(&segment(&config, request(png(), 8)));
    }

    #[test]
    fn an_instance_has_its_box_and_the_middle_of_its_top_rows() {
        // A 10 by 6 picture; the mask covers columns 3..7 of row 1 and columns 2..8 of row 2.
        let set = AnalysisMaskSet {
            prompt: SegmentationPrompt::Person,
            width_px: 10,
            height_px: 6,
            instances: Vec::new(),
        };
        let mask = AnalysisMask {
            index: 0,
            score: AnalysisUnit::new(0.9).unwrap(),
            runs: vec![
                AnalysisMaskRun {
                    start: 13,
                    length: 4,
                },
                AnalysisMaskRun {
                    start: 22,
                    length: 6,
                },
            ],
        };
        let geometry = instance_geometry(&set, &mask, 1).unwrap();
        assert_eq!(
            (geometry.left, geometry.top, geometry.right, geometry.bottom),
            (2, 1, 8, 3)
        );
        assert_eq!(geometry.head_y, 1);
        assert!((geometry.head_x - 5.0).abs() < 0.01);
    }

    fn mask_of(runs: &[(u32, u32)]) -> (AnalysisMaskSet, AnalysisMask) {
        let set = AnalysisMaskSet {
            prompt: SegmentationPrompt::Person,
            width_px: 20,
            height_px: 10,
            instances: Vec::new(),
        };
        let mask = AnalysisMask {
            index: 0,
            score: AnalysisUnit::new(0.9).unwrap(),
            runs: runs
                .iter()
                .map(|&(start, length)| AnalysisMaskRun { start, length })
                .collect(),
        };
        (set, mask)
    }

    #[test]
    fn a_detached_blob_far_from_the_figure_is_dropped() {
        // The figure: columns 2..5 of rows 0 and 1. The blob: columns 17..19 of row 8.
        let (set, mask) = mask_of(&[(2, 3), (22, 3), (177, 2)]);
        let figure = figure_of(&set, &mask, 1).unwrap();
        assert_eq!(figure.runs.len(), 2);
        let geometry = instance_geometry(&set, &figure, 1).unwrap();
        assert_eq!(
            (geometry.left, geometry.top, geometry.right, geometry.bottom),
            (2, 0, 5, 2)
        );
    }

    #[test]
    fn a_single_piece_is_unchanged_and_diagonal_pixels_join() {
        // Row 0 columns 2..5, row 1 columns 5..7: they touch only at a corner.
        let (set, mask) = mask_of(&[(2, 3), (25, 2)]);
        assert_eq!(figure_of(&set, &mask, 1).unwrap(), mask);
    }

    #[test]
    fn a_head_point_outside_every_piece_keeps_the_nearest() {
        // Row 0 holds columns 0 and 19 only, so the head column 10 is in neither piece; the
        // right piece (columns 19 of rows 0 and 1) is 9 away and the left one 10.
        let (set, mask) = mask_of(&[(0, 1), (19, 1), (39, 1)]);
        let figure = figure_of(&set, &mask, 1).unwrap();
        assert_eq!(
            figure.runs,
            vec![
                AnalysisMaskRun {
                    start: 19,
                    length: 1
                },
                AnalysisMaskRun {
                    start: 39,
                    length: 1
                }
            ]
        );
    }

    #[test]
    fn a_mask_becomes_a_transparent_png_of_the_picture_size() {
        use base64::Engine as _;
        let set = AnalysisMaskSet {
            prompt: SegmentationPrompt::Person,
            width_px: 10,
            height_px: 6,
            instances: Vec::new(),
        };
        let mask = AnalysisMask {
            index: 0,
            score: AnalysisUnit::new(0.9).unwrap(),
            runs: vec![AnalysisMaskRun {
                start: 13,
                length: 4,
            }],
        };
        let url = mask_data_url(&set, &mask).unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(url.strip_prefix("data:image/png;base64,").unwrap())
            .unwrap();
        let picture = image::load_from_memory(&bytes).unwrap().to_luma_alpha8();
        assert_eq!(picture.dimensions(), (10, 6));
        assert_eq!(picture.get_pixel(3, 1).0, [255, 255]);
        assert_eq!(picture.get_pixel(7, 1).0[1], 0);
        assert_eq!(picture.get_pixel(0, 0).0[1], 0);
        let outside = AnalysisMask {
            runs: vec![AnalysisMaskRun {
                start: 58,
                length: 4,
            }],
            ..mask
        };
        assert_eq!(mask_data_url(&set, &outside), None);
    }

    #[test]
    fn the_config_never_prints_its_key() {
        let text = format!("{:?}", config(DEFAULT_MODEL, "very-secret-key"));
        assert!(!text.contains("very-secret-key"));
    }

    #[test]
    fn parse_segmentation_json_rejects_deep_nesting_duplicate_keys_and_oversized_bodies() {
        assert!(parse_segmentation_json(br#"{"rle":[],"scores":[]}"#).is_ok());

        // Duplicate keys must be rejected.
        assert_eq!(
            parse_segmentation_json(br#"{"rle":[],"rle":[]}"#),
            Err(SegmentCause::Malformed)
        );

        // Deeply nested JSON exceeding MAXIMUM_JSON_DEPTH must be rejected.
        let deep = format!("{}{}", "[".repeat(32), "]".repeat(32));
        assert_eq!(
            parse_segmentation_json(deep.as_bytes()),
            Err(SegmentCause::Malformed)
        );

        // Response cap is strictly bounded below 256 MiB (16 MiB).
        assert_eq!(MAXIMUM_RESPONSE_BYTES, 16 * 1024 * 1024);
    }

    #[test]
    fn mask_data_url_rejects_extreme_or_zero_dimensions_without_allocating() {
        let mask = AnalysisMask {
            index: 0,
            score: AnalysisUnit::new(0.9).unwrap(),
            runs: Vec::new(),
        };
        for (width_px, height_px) in [
            (0, 10),
            (10, 0),
            (u32::MAX, u32::MAX),
            (MAXIMUM_IMAGE_SIDE_PX + 1, 1),
            (1, MAXIMUM_IMAGE_SIDE_PX + 1),
            // 5,000 x 5,000 = 25,000,000 > MAXIMUM_IMAGE_PIXELS (20,000,000).
            (5_000, 5_000),
        ] {
            let set = AnalysisMaskSet {
                prompt: SegmentationPrompt::Person,
                width_px,
                height_px,
                instances: Vec::new(),
            };
            assert_eq!(
                mask_data_url(&set, &mask),
                None,
                "expected ({width_px}x{height_px}) to be refused before allocation"
            );
        }
    }
}
