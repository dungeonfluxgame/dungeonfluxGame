//! Fixed legacy focus-mask rasterization over an authorized segmentation observation.
//! Run projection and encoded Gray Gaussian blur preserve the existing display-mask bytes.

use std::{io::Cursor, mem::size_of};

use image::{GrayImage, ImageReader, Luma, Rgba, RgbaImage};

use super::{CancelCheck, RasterError, ResolveBytes, bounds::LiveBudget, decode};
use crate::transform::SEGMENTATION_MASK_CONTRACT_REVISION;
use crate::{AnalysisMask, AnalysisMaskSet, ImageAnalysisResult, TransformSource};

/// Largest accepted segmentation mask axis; larger observations are refused as unresolvable.
const MAXIMUM_MASK_AXIS_PX: u32 = 8192;
/// The legacy focus mask fits the longer source axis to this many pixels.
const FOCUS_MASK_FIT_PX: u32 = 768;
/// Legacy feather: Gaussian sigma as a share of the rendered mask height.
const FEATHER_SIGMA_HEIGHT_SHARE: f32 = 0.005;
/// Smallest legacy feather sigma, in pixels.
const MINIMUM_FEATHER_SIGMA_PX: f32 = 0.5;
/// Hard cap on header probe side length (16-bit container side ceiling; total pixel
/// budgets are enforced immediately afterward via `Dimensions::new`).
const MAX_PROBE_SIDE_PX: u32 = 65_535;
/// Hard cap on decoder allocations during header probing (128 MiB).
const MAX_PROBE_ALLOC_BYTES: u64 = 128 * 1024 * 1024;

fn header_probe_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_PROBE_SIDE_PX);
    limits.max_image_height = Some(MAX_PROBE_SIDE_PX);
    limits.max_alloc = Some(MAX_PROBE_ALLOC_BYTES);
    limits
}

fn probe_source_dimensions(
    bytes: &[u8],
    format: image::ImageFormat,
) -> Result<(u32, u32), RasterError> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(header_probe_limits());
    reader
        .into_dimensions()
        .map_err(|_| RasterError::DecodeFailed)
}

pub(super) fn retained_bytes(result: &ImageAnalysisResult) -> Result<u64, RasterError> {
    let ImageAnalysisResult::Segmentation { masks, .. } = result else {
        return Err(RasterError::ResolveFailed);
    };
    let mut bytes = capacity_bytes::<AnalysisMaskSet>(masks.capacity())?;
    for set in masks {
        bytes = bytes
            .checked_add(capacity_bytes::<AnalysisMask>(set.instances.capacity())?)
            .ok_or(RasterError::ResolveFailed)?;
        for mask in &set.instances {
            bytes = bytes
                .checked_add(capacity_bytes::<crate::AnalysisMaskRun>(
                    mask.runs.capacity(),
                )?)
                .ok_or(RasterError::ResolveFailed)?;
        }
    }
    Ok(bytes)
}

fn capacity_bytes<T>(capacity: usize) -> Result<u64, RasterError> {
    capacity
        .checked_mul(size_of::<T>())
        .and_then(|bytes| u64::try_from(bytes).ok())
        .ok_or(RasterError::ResolveFailed)
}

pub(super) fn load(
    source: &TransformSource,
    result: &ImageAnalysisResult,
    resolve: ResolveBytes<'_>,
    budget: &LiveBudget,
    check_cancel: CancelCheck<'_>,
) -> Result<RgbaImage, RasterError> {
    let TransformSource::SegmentationMask {
        analyzed,
        prompt,
        mask_index,
        contract_revision,
        ..
    } = source
    else {
        return Err(RasterError::ResolveFailed);
    };
    let ImageAnalysisResult::Segmentation {
        source: result_source,
        contract_revision: result_revision,
        masks,
    } = result
    else {
        return Err(RasterError::ResolveFailed);
    };
    if analyzed != result_source
        || *contract_revision != SEGMENTATION_MASK_CONTRACT_REVISION
        || result_revision != contract_revision
    {
        return Err(RasterError::ResolveFailed);
    }
    let mut selected_sets = masks.iter().filter(|set| set.prompt == *prompt);
    let set = selected_sets.next().ok_or(RasterError::ResolveFailed)?;
    if selected_sets.next().is_some() {
        return Err(RasterError::ResolveFailed);
    }
    let mut selected_masks = set
        .instances
        .iter()
        .filter(|mask| mask.index == *mask_index);
    let mask = selected_masks.next().ok_or(RasterError::ResolveFailed)?;
    if selected_masks.next().is_some() {
        return Err(RasterError::ResolveFailed);
    }
    validate_runs(set, mask)?;
    let bytes = decode::resolve_verified(resolve, analyzed, budget)?;
    let format = decode::sniff_format(&bytes)?;
    if decode::has_icc_profile(&bytes, format) {
        return Err(RasterError::UnsupportedColorProfile);
    }
    let (source_width_px, source_height_px) = probe_source_dimensions(&bytes, format)?;
    // Source pixels are never allocated: only their intrinsic dimensions enter the recipe.
    crate::Dimensions::new(source_width_px, source_height_px).map_err(|_| {
        RasterError::DecodedTooLarge {
            pixels: u64::from(source_width_px) * u64::from(source_height_px),
        }
    })?;
    drop(bytes);
    render(
        set,
        mask,
        source_width_px,
        source_height_px,
        budget,
        check_cancel,
    )
}

fn validate_runs(set: &AnalysisMaskSet, mask: &AnalysisMask) -> Result<(), RasterError> {
    if set.width_px == 0
        || set.height_px == 0
        || set.width_px > MAXIMUM_MASK_AXIS_PX
        || set.height_px > MAXIMUM_MASK_AXIS_PX
    {
        return Err(RasterError::ResolveFailed);
    }
    let pixels = u64::from(set.width_px) * u64::from(set.height_px);
    let mut end = 0;
    for run in &mask.runs {
        let start = u64::from(run.start);
        let next = start + u64::from(run.length);
        if run.length == 0 || start < end || next > pixels {
            return Err(RasterError::ResolveFailed);
        }
        end = next;
    }
    Ok(())
}

fn render(
    set: &AnalysisMaskSet,
    mask: &AnalysisMask,
    source_width_px: u32,
    source_height_px: u32,
    budget: &LiveBudget,
    check_cancel: CancelCheck<'_>,
) -> Result<RgbaImage, RasterError> {
    let fit_px = f64::from(FOCUS_MASK_FIT_PX);
    let scale = fit_px / f64::from(source_width_px.max(source_height_px).max(FOCUS_MASK_FIT_PX));
    // The fixed fit bounds both rounded dimensions by the fit, including thin sources.
    let width_px = (f64::from(source_width_px) * scale).round().max(1.0) as u32;
    let height_px = (f64::from(source_height_px) * scale).round().max(1.0) as u32;
    budget.check_pixels(width_px, height_px)?;
    budget.check_retained(0, workspace_bytes(width_px, height_px))?;
    check_cancel()?;
    let mut alpha = GrayImage::new(width_px, height_px);
    let source_stride = u64::from(set.width_px);
    for run in &mask.runs {
        let mut start = u64::from(run.start);
        let end = start + u64::from(run.length);
        while start < end {
            check_cancel()?;
            let row = start / source_stride;
            let row_end = ((row + 1) * source_stride).min(end);
            let from = start % source_stride;
            let to = row_end - row * source_stride;
            for y in
                project(row, height_px, set.height_px)?..project(row + 1, height_px, set.height_px)?
            {
                for x in
                    project(from, width_px, set.width_px)?..project(to, width_px, set.width_px)?
                {
                    alpha.put_pixel(x, y, Luma([255]));
                }
            }
            start = row_end;
        }
    }
    check_cancel()?;
    let blurred = image::imageops::blur(&alpha, feather_sigma_px(height_px));
    check_cancel()?;
    drop(alpha);
    let mut rgba = RgbaImage::new(width_px, height_px);
    for row in 0..height_px {
        check_cancel()?;
        for column in 0..width_px {
            rgba.put_pixel(
                column,
                row,
                Rgba([255, 255, 255, blurred.get_pixel(column, row)[0]]),
            );
        }
    }
    Ok(rgba)
}

fn project(pixel: u64, output_px: u32, input_px: u32) -> Result<u32, RasterError> {
    u32::try_from((pixel * u64::from(output_px) + u64::from(input_px / 2)) / u64::from(input_px))
        .map_err(|_| RasterError::ResolveFailed)
}

fn feather_sigma_px(height_px: u32) -> f32 {
    (height_px as f32 * FEATHER_SIGMA_HEIGHT_SHARE).max(MINIMUM_FEATHER_SIGMA_PX)
}

fn workspace_bytes(width_px: u32, height_px: u32) -> u64 {
    let pixels = u64::from(width_px) * u64::from(height_px);
    let sigma = feather_sigma_px(height_px);
    // image0.25.10 sample.rs:1237 derives an odd kernel. Fixed sigma <=3.84 gives <=23 taps.
    let mut kernel = (((((sigma - 0.8) / 0.3) + 1.0) * 2.0) + 1.0).max(3.0) as u64;
    if kernel.is_multiple_of(2) {
        kernel += 1;
    }
    let pad = (kernel / 2).max(1);
    // sample.rs:1435..1532: source Gray P, two f32 planes 8P, result Gray P.
    // filter_1d.rs:696..724 keeps two original/two scanned kernels and one replacement;
    // kernel<55 selects its ring queue: f32 padded row + width*kernel ring + kernel row slices.
    let gray_and_float_planes = pixels * (1 + 4 + 4 + 1);
    let kernels = kernel * 5 * 4;
    let padded_row = (u64::from(width_px) + 2 * pad) * 4;
    let ring = u64::from(width_px) * kernel * 4;
    let row_slices = kernel * size_of::<&[f32]>() as u64;
    gray_and_float_planes + kernels + padded_row + ring + row_slices
}

#[cfg(test)]
mod segmentation_tests;

#[cfg(test)]
mod header_probe_tests {
    use super::*;

    fn png_crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xffff_ffff_u32;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::from(&b"\x89PNG\r\n\x1a\n"[..]);
        let mut ihdr = Vec::with_capacity(17);
        ihdr.extend_from_slice(b"IHDR");
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(&ihdr);
        out.extend_from_slice(&png_crc32(&ihdr).to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(b"IDAT");
        out.extend_from_slice(&png_crc32(b"IDAT").to_be_bytes());
        out.extend_from_slice(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82]);
        out
    }

    #[test]
    fn oversized_header_dimensions_are_refused_by_probe_limits() {
        let wide = png_header(MAX_PROBE_SIDE_PX + 1, 16);
        assert_eq!(
            probe_source_dimensions(&wide, image::ImageFormat::Png),
            Err(RasterError::DecodeFailed)
        );
        let tall = png_header(16, MAX_PROBE_SIDE_PX + 1);
        assert_eq!(
            probe_source_dimensions(&tall, image::ImageFormat::Png),
            Err(RasterError::DecodeFailed)
        );
        let normal = png_header(64, 32);
        assert_eq!(
            probe_source_dimensions(&normal, image::ImageFormat::Png),
            Ok((64, 32))
        );
    }
}
