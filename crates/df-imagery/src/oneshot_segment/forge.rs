//! One segmentation of one picture through the owner's local Forge studio (SAM 3.1), with the
//! same request, masks and errors as the fal door.
//!
//! Forge saves a segmentation as one PNG of the kept matches, not one mask per match, and it keeps
//! the `top` k matches by score. So the scan stages the picture once and asks for the top 1, which
//! also says how many matches there are, then the top 2, 3 and so on; match k is the pixels of the
//! top k that are not in the top k - 1 (where two matches overlap, the better one keeps the
//! pixels). SAM's inference on one staged picture is deterministic, so the rankings agree. It is
//! one Forge job per instance, each a couple of seconds once the model is loaded, and the scan asks
//! for at most as many as Forge reports scores for (20).
//!
//! A picture with no match fails in Forge with the engine's own answer, so it is a `Failure`, as
//! a fal refusal is. Nothing is retried; a job Forge reports as interrupted is `Unknown` and stays
//! for Forge's Recovery panel.

use std::io::Cursor;
use std::time::{Duration, Instant};

use df_providers::{
    ForgeCause, ForgeClient, ForgeEngine, ForgeError, ForgeJobKind, ForgeMedia, NativeHttpCause,
    SendState,
};
use df_types::saturating_millis;
use image::{ImageFormat, ImageReader, Limits};

use super::{
    AnalysisMask, AnalysisMaskRun, AnalysisMaskSet, AnalysisUnit, MAXIMUM_MASKS, MAXIMUM_TIMEOUT,
    SegmentCause, SegmentError, SegmentPhases, SegmentRequest, Segmented,
};
use crate::output::MAXIMUM_OUTPUT_PIXELS;

/// The match confidence Forge keeps a match above (its default, which its own scans use).
const CONFIDENCE: f64 = 0.5;
/// A mask pixel above this grey level is the match (Forge writes white on black).
const MASK_THRESHOLD: u8 = 127;
/// Largest width or height admitted for a Forge mask PNG, in pixels.
const MAX_MASK_DIMENSION_PX: u32 = 16_384;
/// Hard cap on decoder allocations for one Forge mask PNG (128 MiB).
const MAX_MASK_DECODE_ALLOC_BYTES: u64 = 128 * 1024 * 1024;
/// Cumulative decoded pixel byte budget across all mask frames of one scan (256 MiB).
const MAX_CUMULATIVE_MASK_DECODE_BYTES: u64 = 256 * 1024 * 1024;

/// Scans `request.source` through `client` within `timeout` and answers the masks at the picture's
/// size with the time each phase took: staging the picture, the first job, and the rest.
pub async fn segment_with_forge(
    client: &ForgeClient,
    request: SegmentRequest,
    timeout: Duration,
) -> Result<Segmented, SegmentError> {
    // Forge segments by the prompt's own word only: a noun of the caller's is refused unsent.
    if !(1..=MAXIMUM_MASKS).contains(&request.maximum_masks)
        || timeout.is_zero()
        || timeout > MAXIMUM_TIMEOUT
        || request.noun.is_some()
    {
        return Err(SegmentError::unsent(SegmentCause::Configuration));
    }
    let until = tokio::time::Instant::now() + timeout;
    let started = Instant::now();
    let unsent = |error: ForgeError| SegmentError {
        cause: cause_of(error.cause),
        send_state: SendState::Unsent,
    };
    client
        .prepare(ForgeEngine::Segmentation, until)
        .await
        .map_err(unsent)?;
    let reference = client
        .stage_reference(&request.source, until)
        .await
        .map_err(unsent)?;
    let prepare_ms = saturating_millis(started.elapsed());
    let sent = |error: ForgeError| SegmentError {
        cause: cause_of(error.cause),
        send_state: SendState::KnownSent,
    };
    let job = |top: u32| {
        serde_json::json!({
            "prompt": request.prompt.key(),
            "references": [reference.as_str()],
            "output": "mask",
            "confidence": CONFIDENCE,
            "select": "top",
            "max_instances": top,
        })
    };
    let started = Instant::now();
    let first = client
        .render(ForgeJobKind::Segmentation, job(1), until)
        .await
        .map_err(sent)?;
    let malformed = SegmentError {
        cause: SegmentCause::Malformed,
        send_state: SendState::KnownSent,
    };
    let matches = first.matches.ok_or(malformed)?;
    let wanted = request
        .maximum_masks
        .min(matches.found)
        .min(u32::try_from(matches.scores.len()).unwrap_or(u32::MAX));
    let mut remaining_budget = MAX_CUMULATIVE_MASK_DECODE_BYTES;
    let (mut previous, next_budget) = mask_pixels(
        client
            .asset(&first.output, ForgeMedia::Png, until)
            .await
            .map_err(sent)?,
        None,
        remaining_budget,
    )
    .await
    .ok_or(malformed)?;
    remaining_budget = next_budget;
    let submit_ms = saturating_millis(started.elapsed());
    let started = Instant::now();
    let mut instances = vec![instance(0, &matches.scores, None, &previous).ok_or(malformed)?];
    for top in 2..=wanted {
        let render = client
            .render(ForgeJobKind::Segmentation, job(top), until)
            .await
            .map_err(sent)?;
        let (current, next_budget) = mask_pixels(
            client
                .asset(&render.output, ForgeMedia::Png, until)
                .await
                .map_err(sent)?,
            Some((previous.width, previous.height)),
            remaining_budget,
        )
        .await
        .ok_or(malformed)?;
        remaining_budget = next_budget;
        instances
            .push(instance(top - 1, &matches.scores, Some(&previous), &current).ok_or(malformed)?);
        previous = current;
    }
    let masks = AnalysisMaskSet {
        prompt: request.prompt,
        width_px: previous.width,
        height_px: previous.height,
        instances,
    };
    masks.validate().map_err(|_| malformed)?;
    Ok(Segmented {
        masks,
        phases: SegmentPhases {
            prepare_ms,
            submit_ms,
            resume_ms: saturating_millis(started.elapsed()),
        },
    })
}

/// A decoded mask: which pixels, row by row, are the matches.
struct MaskPixels {
    width: u32,
    height: u32,
    on: Vec<bool>,
}

/// Decodes one mask PNG with bounded dimensions, allocation and cumulative pixel budget.
fn decode_mask_png(
    png: &[u8],
    expected_dimensions: Option<(u32, u32)>,
    remaining_budget_bytes: &mut u64,
) -> Option<MaskPixels> {
    if image::guess_format(png).ok()? != ImageFormat::Png {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_MASK_DIMENSION_PX);
    limits.max_image_height = Some(MAX_MASK_DIMENSION_PX);
    limits.max_alloc = Some(MAX_MASK_DECODE_ALLOC_BYTES);

    let mut probe = ImageReader::with_format(Cursor::new(png), ImageFormat::Png);
    probe.limits(limits.clone());
    let (width, height) = probe.into_dimensions().ok()?;
    if width == 0 || height == 0 || width > MAX_MASK_DIMENSION_PX || height > MAX_MASK_DIMENSION_PX
    {
        return None;
    }
    if let Some(expected) = expected_dimensions
        && (width, height) != expected
    {
        return None;
    }
    let pixels = u64::from(width).checked_mul(u64::from(height))?;
    if pixels > MAXIMUM_OUTPUT_PIXELS {
        return None;
    }
    let frame_bytes = pixels.checked_mul(4)?;
    *remaining_budget_bytes = remaining_budget_bytes.checked_sub(frame_bytes)?;

    let mut reader = ImageReader::with_format(Cursor::new(png), ImageFormat::Png);
    reader.limits(limits);
    let grey = reader.decode().ok()?.to_luma8();
    let (decoded_width, decoded_height) = grey.dimensions();
    if (decoded_width, decoded_height) != (width, height) {
        return None;
    }
    let on = grey
        .into_raw()
        .into_iter()
        .map(|level| level > MASK_THRESHOLD)
        .collect();
    Some(MaskPixels { width, height, on })
}

/// Decodes a mask PNG on the blocking pool; `None` for one that does not read or exceeds bounds.
async fn mask_pixels(
    png: Vec<u8>,
    expected_dimensions: Option<(u32, u32)>,
    mut remaining_budget_bytes: u64,
) -> Option<(MaskPixels, u64)> {
    tokio::task::spawn_blocking(move || {
        let pixels = decode_mask_png(&png, expected_dimensions, &mut remaining_budget_bytes)?;
        Some((pixels, remaining_budget_bytes))
    })
    .await
    .ok()
    .flatten()
}

/// Match `index` (zero-based, best first): the pixels of `current` not in `previous`, as runs.
fn instance(
    index: u32,
    scores: &[f32],
    previous: Option<&MaskPixels>,
    current: &MaskPixels,
) -> Option<AnalysisMask> {
    let score = AnalysisUnit::new(*scores.get(usize::try_from(index).ok()?)?).ok()?;
    let mut runs: Vec<AnalysisMaskRun> = Vec::new();
    for (at, &on) in current.on.iter().enumerate() {
        let taken = previous.is_some_and(|previous| previous.on.get(at) == Some(&true));
        if !on || taken {
            continue;
        }
        let at = u32::try_from(at).ok()?;
        match runs.last_mut() {
            Some(run) if run.start + run.length == at => run.length += 1,
            _ => runs.push(AnalysisMaskRun {
                start: at,
                length: 1,
            }),
        }
    }
    Some(AnalysisMask { index, score, runs })
}

/// The scan's cause of a Forge failure.
fn cause_of(cause: ForgeCause) -> SegmentCause {
    match cause {
        ForgeCause::InvalidConfiguration => SegmentCause::Configuration,
        ForgeCause::InvalidRequest => SegmentCause::Picture,
        ForgeCause::Rejected
        | ForgeCause::EngineUnavailable
        | ForgeCause::JobNeedsAttention
        | ForgeCause::QueueWaitingMemory
        | ForgeCause::QueueInterrupted
        | ForgeCause::QueueNeedsAttention => SegmentCause::Refused,
        ForgeCause::Transport(NativeHttpCause::Deadline) | ForgeCause::Deadline => {
            SegmentCause::Expired
        }
        ForgeCause::Transport(NativeHttpCause::Cancelled) | ForgeCause::JobCancelled => {
            SegmentCause::Cancelled
        }
        ForgeCause::JobInterrupted => SegmentCause::Unknown,
        ForgeCause::Malformed => SegmentCause::Malformed,
        ForgeCause::Transport(_)
        | ForgeCause::Failed
        | ForgeCause::JobFailed
        | ForgeCause::Session => SegmentCause::Failure,
    }
}

#[cfg(test)]
mod forge_tests;

#[cfg(test)]
mod bounded_decode_tests {
    use image::{DynamicImage, GrayImage, Luma};

    use super::*;

    fn mask_png(width: u32, height: u32, level: u8) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageLuma8(GrayImage::from_pixel(width, height, Luma([level])))
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    fn png_crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0_u32;
        for byte in bytes {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb8_8320 & (0_u32.wrapping_sub(crc & 1)));
            }
        }
        !crc
    }

    fn spoofed_png_dimensions(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = mask_png(1, 1, 255);
        bytes[16..20].copy_from_slice(&width.to_be_bytes());
        bytes[20..24].copy_from_slice(&height.to_be_bytes());
        let crc = png_crc32(&bytes[12..29]);
        bytes[29..33].copy_from_slice(&crc.to_be_bytes());
        bytes
    }

    #[test]
    fn decode_mask_png_enforces_header_bounds_format_and_cumulative_budget() {
        let mut budget = MAX_CUMULATIVE_MASK_DECODE_BYTES;
        let valid = mask_png(2, 2, 255);
        let decoded = decode_mask_png(&valid, None, &mut budget).unwrap();
        assert_eq!((decoded.width, decoded.height), (2, 2));
        assert_eq!(decoded.on, vec![true; 4]);
        assert_eq!(budget, MAX_CUMULATIVE_MASK_DECODE_BYTES - 16);

        // Oversized pixel count and oversized side are rejected from the header before decode.
        assert!(
            decode_mask_png(&spoofed_png_dimensions(10_000, 10_000), None, &mut budget).is_none()
        );
        assert!(decode_mask_png(&spoofed_png_dimensions(20_000, 1), None, &mut budget).is_none());

        // Non-PNG format (JPEG) is rejected.
        let mut jpeg = Cursor::new(Vec::new());
        let rgb = image::RgbImage::from_pixel(2, 2, image::Rgb([255, 255, 255]));
        DynamicImage::ImageRgb8(rgb)
            .write_to(&mut jpeg, ImageFormat::Jpeg)
            .unwrap();
        assert!(decode_mask_png(&jpeg.into_inner(), None, &mut budget).is_none());

        // Mismatched dimensions against frame 1 are rejected before decode.
        assert!(decode_mask_png(&valid, Some((4, 4)), &mut budget).is_none());

        // Cumulative pixel budget rejects additional frames once exhausted.
        let mut tight_budget = 24_u64;
        assert!(decode_mask_png(&valid, Some((2, 2)), &mut tight_budget).is_some());
        assert_eq!(tight_budget, 8);
        assert!(decode_mask_png(&valid, Some((2, 2)), &mut tight_budget).is_none());
    }
}
