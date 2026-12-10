//! A cheap check that a generated picture shows something. An image model asked for a painting
//! sometimes returns only the blank surface it was to be painted on: a flat rectangle with a pale
//! edge. Such a picture has almost no variation of light across its middle and almost no edges
//! there, which this measures on a small copy of the picture; it judges nothing about what a
//! picture shows, only that it is not empty.

use std::io::Cursor;

use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView, ImageFormat, ImageReader, Limits};

use crate::output::MAXIMUM_OUTPUT_PIXELS;

/// The longer side of the copy that is measured, in pixels.
const MEASURED_SIDE_PX: u32 = 128;
/// The middle of the picture that is measured, in percent of each side: the edge, where a blank
/// surface shows its margin, is left out.
const CENTRAL_PERCENT: u32 = 60;
/// Largest width or height admitted for a checked image, in pixels.
const MAX_IMAGE_DIMENSION_PX: u32 = 16_384;
/// Hard cap on decoder allocations when measuring a picture (128 MiB).
const MAX_DECODE_ALLOC_BYTES: u64 = 128 * 1024 * 1024;
/// A picture whose light varies by no more than this (the standard deviation of luminance, 0 to 255
/// scale) across its middle may be blank.
pub const BLANK_MAXIMUM_DEVIATION: f32 = 6.0;
/// A picture whose neighbouring pixels differ by no more than this on average (0 to 255 scale)
/// across its middle may be blank.
pub const BLANK_MAXIMUM_EDGE_ENERGY: f32 = 1.5;

/// What was measured of the middle of a picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PictureStats {
    /// The standard deviation of luminance, 0 to 255 scale.
    pub luminance_deviation: f32,
    /// The mean absolute difference between neighbouring pixels, 0 to 255 scale.
    pub edge_energy: f32,
}

impl PictureStats {
    /// Whether the middle of the picture has too little variation and too few edges to show
    /// anything: both are at or below their bounds.
    pub fn is_near_blank(&self) -> bool {
        self.luminance_deviation <= BLANK_MAXIMUM_DEVIATION
            && self.edge_energy <= BLANK_MAXIMUM_EDGE_ENERGY
    }
}

/// The picture is not one that decodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureCheckError;

impl std::fmt::Display for PictureCheckError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the picture does not decode")
    }
}

impl std::error::Error for PictureCheckError {}

fn decode_bounded(bytes: &[u8]) -> Result<DynamicImage, PictureCheckError> {
    let format = match image::guess_format(bytes).map_err(|_| PictureCheckError)? {
        format @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP) => format,
        _ => return Err(PictureCheckError),
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION_PX);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION_PX);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);

    let mut probe = ImageReader::with_format(Cursor::new(bytes), format);
    probe.limits(limits.clone());
    let (width, height) = probe.into_dimensions().map_err(|_| PictureCheckError)?;
    if width == 0
        || height == 0
        || width > MAX_IMAGE_DIMENSION_PX
        || height > MAX_IMAGE_DIMENSION_PX
    {
        return Err(PictureCheckError);
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or(PictureCheckError)?;
    if pixels > MAXIMUM_OUTPUT_PIXELS {
        return Err(PictureCheckError);
    }

    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    reader.decode().map_err(|_| PictureCheckError)
}

/// The variation of light and the edges across the middle of the encoded picture `bytes`.
pub fn measure_picture(bytes: &[u8]) -> Result<PictureStats, PictureCheckError> {
    let picture = decode_bounded(bytes)?;
    let small = picture.resize(MEASURED_SIDE_PX, MEASURED_SIDE_PX, FilterType::Triangle);
    let (width, height) = small.dimensions();
    let margin = |side: u32| side * (100 - CENTRAL_PERCENT) / 200;
    let (left, top) = (margin(width), margin(height));
    let (inner_width, inner_height) = (width - 2 * left, height - 2 * top);
    let middle = small
        .crop_imm(left, top, inner_width.max(1), inner_height.max(1))
        .to_luma8();
    let (columns, rows) = middle.dimensions();
    let count = (u64::from(columns) * u64::from(rows)) as f32;
    let sum: f32 = middle.pixels().map(|pixel| f32::from(pixel.0[0])).sum();
    let mean = sum / count;
    let variance: f32 = middle
        .pixels()
        .map(|pixel| (f32::from(pixel.0[0]) - mean).powi(2))
        .sum::<f32>()
        / count;
    let (mut edges, mut pairs) = (0.0_f32, 0.0_f32);
    for y in 0..rows {
        for x in 0..columns {
            let here = f32::from(middle.get_pixel(x, y).0[0]);
            if x + 1 < columns {
                edges += (here - f32::from(middle.get_pixel(x + 1, y).0[0])).abs();
                pairs += 1.0;
            }
            if y + 1 < rows {
                edges += (here - f32::from(middle.get_pixel(x, y + 1).0[0])).abs();
                pairs += 1.0;
            }
        }
    }
    Ok(PictureStats {
        luminance_deviation: variance.sqrt(),
        edge_energy: if pairs > 0.0 { edges / pairs } else { 0.0 },
    })
}

#[cfg(test)]
mod bounded_decode_tests {
    use image::{Rgb, RgbImage};

    use super::*;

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
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(RgbImage::from_pixel(1, 1, Rgb([0, 0, 0])))
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        let mut bytes = out.into_inner();
        bytes[16..20].copy_from_slice(&width.to_be_bytes());
        bytes[20..24].copy_from_slice(&height.to_be_bytes());
        let crc = png_crc32(&bytes[12..29]);
        bytes[29..33].copy_from_slice(&crc.to_be_bytes());
        bytes
    }

    #[test]
    fn measure_picture_rejects_bomb_headers_and_unlisted_formats_before_decode() {
        assert_eq!(
            measure_picture(&spoofed_png_dimensions(10_000, 10_000)),
            Err(PictureCheckError)
        );
        assert_eq!(
            measure_picture(&spoofed_png_dimensions(20_000, 1)),
            Err(PictureCheckError)
        );
        assert_eq!(
            measure_picture(b"GIF89a\x01\x00\x01\x00\x00\x00\x00;"),
            Err(PictureCheckError)
        );
    }
}
