//! Continuity-edit framing-preserving aspect normalization for delivered one-shot images.

use std::io::Cursor;

use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, ImageReader, Limits, imageops};

use crate::output::MAXIMUM_OUTPUT_PIXELS;

/// Aspect-ratio tolerance matching `df-table-host::imagegen::service::SHAPE_TOLERANCE_PERCENT`.
pub(super) const ASPECT_TOLERANCE_PERCENT: u64 = 3;

/// Maximum continuity-edit aspect drift (%) eligible for gentle framing-preserving normalization.
/// Larger drifts (e.g. a flipped orientation) stay untouched so the caller sees the reshape.
const MAXIMUM_NORMALIZE_ASPECT_DRIFT_PERCENT: u64 = 25;

/// Minimum long side (in pixels) before snapping an unmatched-base edit to a canonical native size.
const CANONICAL_SNAP_MINIMUM_LONG_SIDE_PX: u32 = 512;

/// Largest width or height admitted when normalizing a delivered edit artifact, in pixels.
const MAXIMUM_NORMALIZE_DIMENSION_PX: u32 = 16_384;

/// Hard cap on decoder allocations during edit aspect normalization (128 MiB).
const MAXIMUM_NORMALIZE_ALLOC_BYTES: u64 = 128 * 1024 * 1024;

pub(super) struct NormalizedEdit {
    pub(super) bytes: Vec<u8>,
    pub(super) mime: &'static str,
    pub(super) width_px: u32,
    pub(super) height_px: u32,
}

pub(super) fn within_aspect_tolerance(
    first: (u32, u32),
    second: (u32, u32),
    max_percent: u64,
) -> bool {
    if first.0 == 0 || first.1 == 0 || second.0 == 0 || second.1 == 0 {
        return false;
    }
    let across = u64::from(first.0) * u64::from(second.1);
    let down = u64::from(second.0) * u64::from(first.1);
    across.abs_diff(down) * 100 <= across.max(down) * max_percent
}

pub(super) fn should_normalize_edit_aspect(
    asked_px: (u32, u32),
    delivered_px: (u32, u32),
) -> bool {
    delivered_px.0 >= 4
        && delivered_px.1 >= 4
        && !within_aspect_tolerance(asked_px, delivered_px, ASPECT_TOLERANCE_PERCENT)
        && within_aspect_tolerance(
            asked_px,
            delivered_px,
            MAXIMUM_NORMALIZE_ASPECT_DRIFT_PERCENT,
        )
}

fn target_edit_dimensions(
    asked_px: (u32, u32),
    delivered_px: (u32, u32),
    base_px: (u32, u32),
) -> (u32, u32) {
    if within_aspect_tolerance(asked_px, base_px, ASPECT_TOLERANCE_PERCENT) {
        return base_px;
    }
    if delivered_px.0.max(delivered_px.1) >= CANONICAL_SNAP_MINIMUM_LONG_SIDE_PX {
        if within_aspect_tolerance(asked_px, (3, 2), ASPECT_TOLERANCE_PERCENT) {
            return (1536, 1024);
        }
        if within_aspect_tolerance(asked_px, (2, 3), ASPECT_TOLERANCE_PERCENT) {
            return (1024, 1536);
        }
        if within_aspect_tolerance(asked_px, (1, 1), ASPECT_TOLERANCE_PERCENT) {
            return (1024, 1024);
        }
    }
    let (_, _, crop_w, crop_h) = framing_preserving_crop(delivered_px, asked_px);
    (crop_w, crop_h)
}

/// Computes a gentle framing-preserving crop inside `delivered_px` matching `target_aspect`.
///
/// Horizontally wider outputs are center-cropped equally from left and right edges (preserving
/// 100% of vertical framing); vertically taller outputs use an upper-third anchor so headroom
/// above characters is preserved.
pub(super) fn framing_preserving_crop(
    delivered_px: (u32, u32),
    target_aspect: (u32, u32),
) -> (u32, u32, u32, u32) {
    let (src_w, src_h) = delivered_px;
    let (tgt_w, tgt_h) = target_aspect;
    let lhs = u64::from(src_w) * u64::from(tgt_h);
    let rhs = u64::from(tgt_w) * u64::from(src_h);
    if lhs > rhs {
        let wanted =
            (u64::from(src_h) * u64::from(tgt_w) + u64::from(tgt_h) / 2) / u64::from(tgt_h);
        let crop_w = u32::try_from(wanted).unwrap_or(src_w).clamp(1, src_w);
        ((src_w - crop_w) / 2, 0, crop_w, src_h)
    } else if lhs < rhs {
        let wanted =
            (u64::from(src_w) * u64::from(tgt_h) + u64::from(tgt_w) / 2) / u64::from(tgt_w);
        let crop_h = u32::try_from(wanted).unwrap_or(src_h).clamp(1, src_h);
        (0, (src_h - crop_h) / 3, src_w, crop_h)
    } else {
        (0, 0, src_w, src_h)
    }
}

pub(super) fn normalize_edit_aspect(
    bytes: &[u8],
    delivered_px: (u32, u32),
    asked_px: (u32, u32),
    base_px: (u32, u32),
) -> Result<NormalizedEdit, ()> {
    let format = match image::guess_format(bytes).map_err(|_| ())? {
        format @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP) => format,
        _ => return Err(()),
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAXIMUM_NORMALIZE_DIMENSION_PX);
    limits.max_image_height = Some(MAXIMUM_NORMALIZE_DIMENSION_PX);
    limits.max_alloc = Some(MAXIMUM_NORMALIZE_ALLOC_BYTES);

    let pixels = u64::from(delivered_px.0)
        .checked_mul(u64::from(delivered_px.1))
        .ok_or(())?;
    if pixels > MAXIMUM_OUTPUT_PIXELS {
        return Err(());
    }

    let (target_w, target_h) = target_edit_dimensions(asked_px, delivered_px, base_px);
    let target_pixels = u64::from(target_w)
        .checked_mul(u64::from(target_h))
        .ok_or(())?;
    if target_w == 0 || target_h == 0 || target_pixels > MAXIMUM_OUTPUT_PIXELS {
        return Err(());
    }

    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|_| ())?;
    if (decoded.width(), decoded.height()) != delivered_px {
        return Err(());
    }

    let (crop_x, crop_y, crop_w, crop_h) =
        framing_preserving_crop(delivered_px, (target_w, target_h));
    let has_alpha = decoded.color().has_alpha();
    let encoded_image = if has_alpha {
        let rgba = decoded.to_rgba8();
        let cropped = imageops::crop_imm(&rgba, crop_x, crop_y, crop_w, crop_h).to_image();
        let final_rgba = if (crop_w, crop_h) == (target_w, target_h) {
            cropped
        } else {
            imageops::resize(&cropped, target_w, target_h, FilterType::Lanczos3)
        };
        DynamicImage::ImageRgba8(final_rgba)
    } else {
        let rgb = decoded.to_rgb8();
        let cropped = imageops::crop_imm(&rgb, crop_x, crop_y, crop_w, crop_h).to_image();
        let final_rgb = if (crop_w, crop_h) == (target_w, target_h) {
            cropped
        } else {
            imageops::resize(&cropped, target_w, target_h, FilterType::Lanczos3)
        };
        DynamicImage::ImageRgb8(final_rgb)
    };

    let mut out = Cursor::new(Vec::new());
    encoded_image
        .write_to(&mut out, ImageFormat::Png)
        .map_err(|_| ())?;
    Ok(NormalizedEdit {
        bytes: out.into_inner(),
        mime: "image/png",
        width_px: target_w,
        height_px: target_h,
    })
}
