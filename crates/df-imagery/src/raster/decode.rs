//! Bounded decode of authorized bytes with digest and orientation checks.
//!
//! Sizes are probed from the container header before any pixel allocation.
//! EXIF orientation is normalized once, before recipe coordinates apply, and
//! all other metadata is left behind because only pixels cross the decode.

use std::io::Cursor;

use image::{ImageDecoder, ImageFormat, ImageReader, RgbaImage};
use sha2::{Digest, Sha256};

use super::RasterError;
use super::bounds::{LiveBudget, rgba_bytes};
use super::geometry::{
    flip_horizontal, flip_vertical, rotate_90_clockwise, rotate_180, rotate_270_counter_clockwise,
};
use crate::request::{AssetDigest, SourceRef};

/// Resolves one pin through the injected bytes and verifies its digest and
/// input bound before the caller decodes.
pub(crate) fn resolve_verified(
    resolve: super::ResolveBytes<'_>,
    source: &SourceRef,
    budget: &LiveBudget,
) -> Result<Vec<u8>, RasterError> {
    let bytes = resolve(source)?;
    budget.check_input_len(bytes.len() as u64)?;
    verify_digest(&bytes, &source.digest)?;
    Ok(bytes)
}

fn verify_digest(bytes: &[u8], expected: &AssetDigest) -> Result<(), RasterError> {
    let actual: [u8; 32] = Sha256::digest(bytes).into();
    if &actual != expected.as_bytes() {
        return Err(RasterError::DigestMismatch);
    }
    Ok(())
}

/// Sniffs the container; only the formats the pinned encoder round-trips are
/// accepted, everything else is an explicit refusal rather than a guess.
pub(crate) fn sniff_format(bytes: &[u8]) -> Result<ImageFormat, RasterError> {
    match image::guess_format(bytes).map_err(|_| RasterError::UnsupportedFormat)? {
        format @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP) => Ok(format),
        _ => Err(RasterError::UnsupportedFormat),
    }
}

/// Readonly header facts after the same JPEG-only orientation policy used by the executor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceHeader {
    pub dimensions: crate::Dimensions,
    pub has_alpha: bool,
}

/// Why a source header could not be read; no variant carries bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceHeaderError {
    UnsupportedFormat,
    UnsupportedColorProfile,
    DecodeFailed,
    InvalidDimensions,
}

impl std::fmt::Display for SourceHeaderError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedFormat => formatter.write_str("the source format is not supported"),
            Self::UnsupportedColorProfile => {
                formatter.write_str("the source color profile is not supported")
            }
            Self::DecodeFailed => formatter.write_str("the source header could not be decoded"),
            Self::InvalidDimensions => formatter.write_str("the source dimensions are invalid"),
        }
    }
}

impl std::error::Error for SourceHeaderError {}

/// Hard cap on header probe side length (16-bit container side ceiling; total pixel and byte
/// budgets are enforced immediately afterward via `Dimensions::new` / `LiveBudget::check_pixels`).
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

/// Inspects bounded container headers without decoding pixels or granting source authority.
pub fn source_header(bytes: &[u8]) -> Result<SourceHeader, SourceHeaderError> {
    let format = sniff_format(bytes).map_err(|_| SourceHeaderError::UnsupportedFormat)?;
    if has_icc_profile(bytes, format) {
        return Err(SourceHeaderError::UnsupportedColorProfile);
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(header_probe_limits());
    let decoder = reader
        .into_decoder()
        .map_err(|_| SourceHeaderError::DecodeFailed)?;
    let (mut width_px, mut height_px) = decoder.dimensions();
    if format == ImageFormat::Jpeg && (5..=8).contains(&parse_exif_orientation(bytes)) {
        std::mem::swap(&mut width_px, &mut height_px);
    }
    Ok(SourceHeader {
        dimensions: crate::Dimensions::new(width_px, height_px)
            .map_err(|_| SourceHeaderError::InvalidDimensions)?,
        has_alpha: decoder.color_type().has_alpha(),
    })
}

/// Decodes authorized bytes to the canonical working RGBA raster. Header
/// dimensions bound the allocation; corrupt pixels fail without a default.
/// Embedded ICC profiles are refused instead of silently discarded because
/// no converter is pinned; sRGB inputs without a profile proceed.
pub(crate) fn decode_bounded(bytes: &[u8], budget: &LiveBudget) -> Result<RgbaImage, RasterError> {
    decode_bounded_beside(bytes, budget, 0)
}

/// [`decode_bounded`] while `resident_bytes` of earlier rasters stay alive: the decoded raster
/// must fit beside them, checked from the header before any pixel is allocated.
pub(crate) fn decode_bounded_beside(
    bytes: &[u8],
    budget: &LiveBudget,
    resident_bytes: u64,
) -> Result<RgbaImage, RasterError> {
    let format = sniff_format(bytes)?;
    if has_icc_profile(bytes, format) {
        return Err(RasterError::UnsupportedColorProfile);
    }
    let mut probe = ImageReader::with_format(Cursor::new(bytes), format);
    probe.limits(header_probe_limits());
    let decoder = probe
        .into_decoder()
        .map_err(|_| RasterError::DecodeFailed)?;
    let (width_px, height_px) = decoder.dimensions();
    let decoded_bytes = decoder.total_bytes();
    let color_type = decoder.color_type();
    budget.check_pixels(width_px, height_px)?;
    let working_bytes = rgba_bytes(width_px, height_px);
    // `.into_rgba8()` moves `Rgba8` without copying; other formats (e.g., 16-bit RGBA or RGB)
    // hold both the decoded buffer and the converted RGBA8 raster simultaneously.
    let conversion_peak = if color_type == image::ColorType::Rgba8 {
        decoded_bytes.max(working_bytes)
    } else {
        decoded_bytes.saturating_add(working_bytes)
    };
    let orientation = if format == ImageFormat::Jpeg {
        parse_exif_orientation(bytes)
    } else {
        1
    };
    let peak_bytes = if orientation != 1 {
        conversion_peak.max(working_bytes.saturating_mul(2))
    } else {
        conversion_peak
    };
    budget.check_retained(resident_bytes, peak_bytes)?;

    let mut limits = image::Limits::default();
    limits.max_image_width = Some(width_px);
    limits.max_image_height = Some(height_px);
    // Cap decoder allocation to the admitted decoded buffer plus row-filter/header overhead.
    limits.max_alloc = Some(
        decoded_bytes
            .saturating_add(u64::from(height_px))
            .saturating_add(64 * 1024),
    );
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|_| RasterError::DecodeFailed)?;
    let mut rgba = decoded.into_rgba8();
    if orientation != 1 {
        rgba = apply_orientation(rgba, orientation);
    }
    Ok(rgba)
}

/// Detects an embedded ICC profile without converting it. PNG `iCCP`, JPEG
/// APP2 `ICC_PROFILE`, and WebP `ICCP` chunks all refuse; anything
/// unparseable is treated as no profile rather than a decode failure.
pub(crate) fn has_icc_profile(bytes: &[u8], format: ImageFormat) -> bool {
    match format {
        ImageFormat::Png => has_png_iccp(bytes),
        ImageFormat::Jpeg => has_jpeg_icc(bytes),
        ImageFormat::WebP => has_webp_iccp(bytes),
        _ => false,
    }
}

fn has_png_iccp(bytes: &[u8]) -> bool {
    const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 8 || &bytes[..8] != SIGNATURE {
        return false;
    }
    let mut pos = 8_usize;
    while let Some(header_end) = pos.checked_add(8) {
        if header_end > bytes.len() {
            break;
        }
        let Ok(len) = usize::try_from(u32::from_be_bytes([
            bytes[pos],
            bytes[pos + 1],
            bytes[pos + 2],
            bytes[pos + 3],
        ])) else {
            return false;
        };
        let kind = &bytes[pos + 4..header_end];
        if kind == b"iCCP" {
            return true;
        }
        let Some(next) = len
            .checked_add(4)
            .and_then(|payload_and_crc| header_end.checked_add(payload_and_crc))
        else {
            return false;
        };
        if next <= pos || next > bytes.len() {
            return false;
        }
        if kind == b"IEND" {
            return false;
        }
        pos = next;
    }
    false
}

/// JPEG start-of-image marker.
const JPEG_START_OF_IMAGE: [u8; 2] = [0xFF, 0xD8];
/// JPEG end-of-image marker byte.
const JPEG_END_OF_IMAGE: u8 = 0xD9;
/// JPEG start-of-scan marker byte; header segments end here.
const JPEG_START_OF_SCAN: u8 = 0xDA;
/// APP1 carries EXIF.
const JPEG_APP1: u8 = 0xE1;
/// APP2 carries an ICC profile.
const JPEG_APP2: u8 = 0xE2;

/// The JPEG header segments before the scan, as `(marker, payload)`. Iteration ends at the
/// scan or end marker, a malformed length, or a segment past the input; never an error.
fn jpeg_header_segments(bytes: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    let is_jpeg = bytes.len() >= 4 && bytes[..2] == JPEG_START_OF_IMAGE;
    let mut pos = if is_jpeg { 2_usize } else { bytes.len() };
    std::iter::from_fn(move || {
        if pos + 4 > bytes.len() || bytes[pos] != 0xFF {
            return None;
        }
        let marker = bytes[pos + 1];
        if marker == JPEG_END_OF_IMAGE || marker == JPEG_START_OF_SCAN {
            return None;
        }
        let segment_len = usize::from(u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]));
        if segment_len < 2 {
            return None;
        }
        let data_start = pos + 4;
        let data_end = pos.checked_add(2)?.checked_add(segment_len)?;
        if data_end > bytes.len() {
            return None;
        }
        pos = data_end;
        Some((marker, &bytes[data_start..data_end]))
    })
}

fn has_jpeg_icc(bytes: &[u8]) -> bool {
    jpeg_header_segments(bytes)
        .any(|(marker, payload)| marker == JPEG_APP2 && payload.starts_with(b"ICC_PROFILE\0"))
}

fn has_webp_iccp(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return false;
    }
    let mut pos = 12_usize;
    while let Some(header_end) = pos.checked_add(8) {
        if header_end > bytes.len() {
            break;
        }
        let kind = &bytes[pos..pos + 4];
        let Ok(size) = usize::try_from(u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ])) else {
            return false;
        };
        if kind == b"ICCP" {
            return true;
        }
        let Some(padded) = size.checked_add(size % 2) else {
            return false;
        };
        let Some(next) = header_end.checked_add(padded) else {
            return false;
        };
        if next <= pos || next > bytes.len() {
            return false;
        }
        pos = next;
    }
    false
}

/// Reads the EXIF orientation tag (1..=8) from JPEG APP1 bytes; anything
/// unparseable or absent is the identity orientation, never a failure.
pub(crate) fn parse_exif_orientation(bytes: &[u8]) -> u8 {
    jpeg_header_segments(bytes)
        .filter(|(marker, _)| *marker == JPEG_APP1)
        .map(|(_, payload)| parse_exif_segment(payload))
        .find(|orientation| *orientation != 1)
        .unwrap_or(1)
}

fn parse_exif_segment(segment: &[u8]) -> u8 {
    const HEADER: &[u8] = b"Exif\0\0";
    if segment.len() < HEADER.len() + 8 || &segment[..HEADER.len()] != HEADER {
        return 1;
    }
    let tiff = &segment[HEADER.len()..];
    let little_endian = match &tiff[..2] {
        [0x49, 0x49] => true,
        [0x4D, 0x4D] => false,
        _ => return 1,
    };
    let read_u16 = |at: usize| -> Option<u16> {
        let pair: [u8; 2] = tiff.get(at..at + 2)?.try_into().ok()?;
        Some(if little_endian {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        })
    };
    let read_u32 = |at: usize| -> Option<u32> {
        let quad: [u8; 4] = tiff.get(at..at + 4)?.try_into().ok()?;
        Some(if little_endian {
            u32::from_le_bytes(quad)
        } else {
            u32::from_be_bytes(quad)
        })
    };
    if read_u16(2) != Some(42) {
        return 1;
    }
    let ifd_offset = read_u32(4).unwrap_or(0) as usize;
    let entry_count = read_u16(ifd_offset).unwrap_or(0) as usize;
    for index in 0..entry_count {
        let entry = ifd_offset
            .checked_add(2)
            .and_then(|at| at.checked_add(index * 12));
        let Some(entry) = entry else {
            return 1;
        };
        if read_u16(entry) != Some(0x0112) {
            continue;
        }
        // SHORT type with exactly one value: the value sits inline.
        if read_u16(entry + 2) != Some(3) || read_u32(entry + 4) != Some(1) {
            return 1;
        }
        let value = read_u16(entry + 8).unwrap_or(1);
        if (1..=8).contains(&value) {
            return value as u8;
        }
        return 1;
    }
    1
}

/// Applies an EXIF orientation to decoded pixels: 2 mirrors, 3 and 4 turn or
/// mirror, 5..=8 are the transposed forms. Orientation 1 is a no-op.
pub(crate) fn apply_orientation(image: RgbaImage, orientation: u8) -> RgbaImage {
    match orientation {
        2 => flip_horizontal(&image),
        3 => rotate_180(&image),
        4 => flip_vertical(&image),
        5 => flip_horizontal(&rotate_90_clockwise(&image)),
        6 => rotate_90_clockwise(&image),
        7 => flip_vertical(&rotate_90_clockwise(&image)),
        8 => rotate_270_counter_clockwise(&image),
        _ => image,
    }
}

#[cfg(test)]
mod decode_budget_tests {
    use super::*;

    #[test]
    fn rgba16_png_charges_full_12_bytes_per_pixel_peak_before_decode() {
        let img16 = image::ImageBuffer::from_pixel(32, 32, image::Rgba([65_535u16, 0, 0, 65_535]));
        let mut encoded = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba16(img16)
            .write_to(&mut encoded, ImageFormat::Png)
            .unwrap();
        let bytes = encoded.into_inner();
        let peak_expected = 32 * 32 * 12;

        // 4 bytes/pixel (RGBA8) and even 8 bytes/pixel (RGBA16) are below the 12 Bpp peak.
        let mut limits = crate::ImageConfig::defaults().unwrap().transforms;
        limits.max_decoded_bytes = peak_expected - 1;
        let tight = LiveBudget::new(&limits).unwrap();
        assert_eq!(
            decode_bounded(&bytes, &tight),
            Err(RasterError::LiveBudgetExceeded {
                needed_bytes: peak_expected,
            })
        );

        // At the exact 12 Bpp peak budget, decoding succeeds cleanly.
        limits.max_decoded_bytes = peak_expected;
        let exact = LiveBudget::new(&limits).unwrap();
        let decoded = decode_bounded(&bytes, &exact).unwrap();
        assert_eq!(decoded.dimensions(), (32, 32));
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
    }

    #[test]
    fn icc_scanners_reject_u32_max_chunk_lengths_without_overflow_or_looping() {
        // Malformed PNG with u32::MAX chunk length followed by an embedded fake `iCCP` header
        // where a wrapping 32-bit `len + 4` would land (offset 8 + 8 + 3 = 19).
        let mut malformed_png = Vec::new();
        malformed_png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        malformed_png.extend_from_slice(&u32::MAX.to_be_bytes());
        malformed_png.extend_from_slice(b"tEXt");
        malformed_png.extend_from_slice(&[0u8; 3]);
        malformed_png.extend_from_slice(&0u32.to_be_bytes());
        malformed_png.extend_from_slice(b"iCCP");
        assert!(!has_icc_profile(&malformed_png, ImageFormat::Png));

        // Also test u32::MAX - 3 (lowest length that overflows 32-bit `len + 4`).
        let mut overflow_png = Vec::new();
        overflow_png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        overflow_png.extend_from_slice(&(u32::MAX - 3).to_be_bytes());
        overflow_png.extend_from_slice(b"tEXt");
        overflow_png.extend_from_slice(&0u32.to_be_bytes());
        overflow_png.extend_from_slice(b"iCCP");
        assert!(!has_icc_profile(&overflow_png, ImageFormat::Png));

        // Malformed WebP with u32::MAX chunk length followed by an embedded fake `ICCP` header
        // where a wrapping 32-bit `size + (size % 2)` would land (offset 12 + 8 + 0 = 20).
        let mut malformed_webp = Vec::new();
        malformed_webp.extend_from_slice(b"RIFF");
        malformed_webp.extend_from_slice(&32u32.to_le_bytes());
        malformed_webp.extend_from_slice(b"WEBP");
        malformed_webp.extend_from_slice(b"VP8X");
        malformed_webp.extend_from_slice(&u32::MAX.to_le_bytes());
        malformed_webp.extend_from_slice(b"ICCP");
        malformed_webp.extend_from_slice(&0u32.to_le_bytes());
        assert!(!has_icc_profile(&malformed_webp, ImageFormat::WebP));

        // Positive controls: well-formed PNG `iCCP` and WebP `ICCP` chunks are still detected.
        let mut valid_png = Vec::new();
        valid_png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        valid_png.extend_from_slice(&0u32.to_be_bytes());
        valid_png.extend_from_slice(b"iCCP");
        valid_png.extend_from_slice(&0u32.to_be_bytes());
        assert!(has_icc_profile(&valid_png, ImageFormat::Png));

        let mut valid_webp = Vec::new();
        valid_webp.extend_from_slice(b"RIFF");
        valid_webp.extend_from_slice(&12u32.to_le_bytes());
        valid_webp.extend_from_slice(b"WEBP");
        valid_webp.extend_from_slice(b"ICCP");
        valid_webp.extend_from_slice(&0u32.to_le_bytes());
        assert!(has_icc_profile(&valid_webp, ImageFormat::WebP));
    }
}
