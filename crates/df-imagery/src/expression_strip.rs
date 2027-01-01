//! 3-panel full-body horizontal expression/talking strip slicing, chroma-key green-screen
//! removal with edge despill (plus border flood-fill fallback for neutral backdrops), and
//! foot-baseline normalization.
//!
//! A single `Purpose::Expression` image request can generate three variations of the same
//! character side by side on a flat chroma-key green screen (`#00FF00`). This module slices the
//! strip into three independent RGBA PNGs, keys out both the outer backdrop and enclosed interior
//! holes (such as arm-to-torso gaps) with soft alpha feathering and green-spill suppression, and
//! normalizes every pose to uniform dimensions with a shared foot baseline so swapping variations
//! or moods never pops character height or position.

use std::collections::VecDeque;
use std::fmt;
use std::io::Cursor;

use image::imageops::{self, FilterType};
use image::{DynamicImage, ImageFormat, ImageReader, Limits, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::output::MAXIMUM_OUTPUT_PIXELS;

/// Number of horizontal pose/expression variations per strip.
pub const STRIP_VARIATIONS: usize = 3;

/// Recommended flat chroma-key green screen hex color (`#00FF00`) used in generated expression
/// strips so both outer backdrops and enclosed interior limb/torso gaps key out cleanly.
pub const STUDIO_BACKDROP_HEX: &str = "#00FF00";

/// Largest width or height admitted for a strip or target frame, in pixels.
const MAX_IMAGE_DIMENSION_PX: u32 = 16_384;
/// Hard cap on decoder allocations when reading a strip image (128 MiB).
const MAX_DECODE_ALLOC_BYTES: u64 = 128 * 1024 * 1024;
/// Minimum alpha value treated as opaque foreground for bounding-box and coverage checks.
const FOREGROUND_ALPHA_THRESHOLD: u8 = 16;
/// Minimum green channel intensity required before a pixel can be keyed as chroma green, guarding
/// dark muted olives and browns on clothing from being punched out.
const CHROMA_GREEN_MIN_CHANNEL: u8 = 90;
/// Pixel radius around keyed/soft-keyed pixels where green edge despill is applied unconditionally.
const DESPILL_EDGE_RADIUS: u8 = 2;
/// Minimum `g - max(r, b)` excess on bright interior pixels before global despill suppresses spill.
const DESPILL_GLOBAL_EXCESS_MIN: u8 = 12;

/// Strategy used to remove the studio backdrop from each sliced expression strip panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackdropKeyMode {
    /// Global chroma-key green screen removal with soft alpha ramp and edge despill, catching
    /// both outer backdrops and enclosed interior holes. Falls back to border flood-fill if the
    /// sampled border is non-green.
    #[default]
    ChromaGreen,
    /// Legacy 4-connected border-seeded flood-fill with soft edge feathering for neutral
    /// non-green backdrops (such as `#E8E8E8`).
    BorderFloodFill,
}

/// Configuration for slicing, keying, and normalizing a 3-panel expression strip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExpressionStripOptions {
    /// Backdrop removal mode (`ChromaGreen` by default).
    pub key_mode: BackdropKeyMode,
    /// Minimum green channel dominance (`g - max(r, b)`) above which chroma-green keying begins.
    pub green_dominance_min: u8,
    /// Soft alpha transition width (in green-excess units) above `green_dominance_min` before
    /// reaching full transparency.
    pub green_softness: u8,
    /// Edge green-spill suppression strength (`0.0..=1.0`, default `1.0`), clamping residual green
    /// fringe toward `(r + b) / 2`.
    pub despill_strength: f32,
    /// Maximum Euclidean RGB distance from the sampled border backdrop color treated as pure
    /// background during border flood-fill.
    pub backdrop_tolerance: u8,
    /// Soft edge feathering radius (in pixels) around the flood-filled backdrop boundary.
    pub feather_radius: u8,
    /// Width of each normalized output PNG frame, in pixels.
    pub target_width: u32,
    /// Height of each normalized output PNG frame, in pixels.
    pub target_height: u32,
    /// Fraction of `target_height` (`0.0..=1.0`, default `0.94`) where the bottom of the
    /// character's feet are anchored.
    pub foot_baseline_ratio: f32,
    /// Fraction of `target_height` (`0.0..1.0`, default `0.04`) reserved above the character's
    /// head so tall poses never clip at the upper edge.
    pub top_margin_ratio: f32,
    /// Horizontal gutter trimmed from interior panel seams, in pixels.
    pub seam_trim_px: u32,
    /// Minimum fraction of foreground pixels in a panel (`0.0..=1.0`) required to treat the panel
    /// as non-empty.
    pub min_foreground_coverage: f32,
}

impl Default for ExpressionStripOptions {
    fn default() -> Self {
        Self {
            key_mode: BackdropKeyMode::ChromaGreen,
            green_dominance_min: 38,
            green_softness: 36,
            despill_strength: 1.0,
            backdrop_tolerance: 28,
            feather_radius: 2,
            target_width: 512,
            target_height: 768,
            foot_baseline_ratio: 0.94,
            top_margin_ratio: 0.04,
            seam_trim_px: 2,
            min_foreground_coverage: 0.005,
        }
    }
}

impl ExpressionStripOptions {
    fn validate(&self) -> Result<(), ExpressionStripError> {
        if self.target_width == 0
            || self.target_height == 0
            || self.target_width > MAX_IMAGE_DIMENSION_PX
            || self.target_height > MAX_IMAGE_DIMENSION_PX
        {
            return Err(ExpressionStripError::DegenerateDimensions);
        }
        let target_pixels = u64::from(self.target_width)
            .checked_mul(u64::from(self.target_height))
            .ok_or(ExpressionStripError::DegenerateDimensions)?;
        if target_pixels > MAXIMUM_OUTPUT_PIXELS {
            return Err(ExpressionStripError::DegenerateDimensions);
        }
        if !self.foot_baseline_ratio.is_finite()
            || !self.top_margin_ratio.is_finite()
            || !self.min_foreground_coverage.is_finite()
            || !self.despill_strength.is_finite()
        {
            return Err(ExpressionStripError::DegenerateDimensions);
        }
        if self.top_margin_ratio < 0.0
            || self.foot_baseline_ratio <= self.top_margin_ratio
            || self.foot_baseline_ratio > 1.0
            || !(0.0..=1.0).contains(&self.min_foreground_coverage)
            || !(0.0..=1.0).contains(&self.despill_strength)
        {
            return Err(ExpressionStripError::DegenerateDimensions);
        }
        Ok(())
    }
}

/// One sliced, keyed, and foot-aligned RGBA pose frame extracted from a 3-panel strip.
#[derive(Clone, PartialEq)]
pub struct SlicedPoseFrame {
    /// Zero-based panel index (`0`, `1`, or `2`, left to right).
    pub index: u8,
    /// Encoded RGBA PNG bytes of the normalized frame.
    pub png_bytes: Vec<u8>,
    /// Output frame width in pixels.
    pub width: u32,
    /// Output frame height in pixels.
    pub height: u32,
    /// Normalized Y ratio (`0.0..=1.0`) of the anchored foot baseline within the output frame.
    pub foot_y_ratio: f32,
    /// Fraction (`0.0..=1.0`) of source panel pixels classified as character foreground.
    pub content_coverage: f32,
}

impl fmt::Debug for SlicedPoseFrame {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SlicedPoseFrame")
            .field("index", &self.index)
            .field("png_bytes_len", &self.png_bytes.len())
            .field("width", &self.width)
            .field("height", &self.height)
            .field("foot_y_ratio", &self.foot_y_ratio)
            .field("content_coverage", &self.content_coverage)
            .finish()
    }
}

/// Why an expression strip could not be sliced and normalized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpressionStripError {
    /// Input bytes are not a supported PNG, JPEG, or WebP image within decoder limits.
    InvalidImage,
    /// Strip dimensions or target frame options are zero, too narrow to slice, or out of range.
    DegenerateDimensions,
    /// Panel `panel` (`0..3`) contained no foreground or fell below `min_foreground_coverage`.
    EmptyPanel { panel: u8 },
    /// Encoding a normalized RGBA frame to PNG failed.
    EncodeFailed,
}

impl fmt::Display for ExpressionStripError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidImage => {
                formatter.write_str("the expression strip is not a valid image within limits")
            }
            Self::DegenerateDimensions => {
                formatter.write_str("the expression strip or target frame dimensions are invalid")
            }
            Self::EmptyPanel { panel } => {
                write!(
                    formatter,
                    "expression strip panel {panel} has insufficient foreground content"
                )
            }
            Self::EncodeFailed => {
                formatter.write_str("a normalized expression frame could not be encoded as PNG")
            }
        }
    }
}

impl std::error::Error for ExpressionStripError {}

/// Decodes a 3-panel horizontal expression strip, removes the backdrop via border flood-fill with
/// soft edge feathering, normalizes all three poses to uniform dimensions with a consistent foot
/// baseline, and encodes each frame as RGBA PNG bytes.
pub fn slice_expression_strip(
    strip_png: &[u8],
    opts: &ExpressionStripOptions,
) -> Result<[SlicedPoseFrame; STRIP_VARIATIONS], ExpressionStripError> {
    opts.validate()?;
    let decoded = decode_bounded(strip_png)?;
    let rgba = decoded.to_rgba8();
    let (width, height) = rgba.dimensions();
    if width < STRIP_VARIATIONS as u32 || height == 0 {
        return Err(ExpressionStripError::DegenerateDimensions);
    }

    let frame_0 = process_panel(&rgba, 0, opts)?;
    let frame_1 = process_panel(&rgba, 1, opts)?;
    let frame_2 = process_panel(&rgba, 2, opts)?;
    Ok([frame_0, frame_1, frame_2])
}

/// Builds a deterministic prompt for `Purpose::Expression` requesting a 3-panel horizontal
/// full-body character strip on a flat chroma-key green screen backdrop (`#00FF00`) with
/// identical scale, outfit, lighting, and foot baseline across all three variations.
pub fn build_expression_strip_prompt(
    character_summary: &str,
    mood_key: &str,
    variation_cues: [&str; STRIP_VARIATIONS],
) -> String {
    let summary = character_summary.trim();
    let mood = mood_key.trim();
    let cue_0 = variation_cues[0].trim();
    let cue_1 = variation_cues[1].trim();
    let cue_2 = variation_cues[2].trim();

    format!(
        "Photorealistic live-action 35mm cinema full-body 3-panel horizontal character expression \
         strip of the same real person standing side by side (left, center, right) in three subtle \
         talking/acting variations for mood '{mood}'. Character: {summary}. \
         Left panel: {cue_0}. Center panel: {cue_1}. Right panel: {cue_2}. \
         Strict layout requirements: head-to-toe full body with both feet fully visible and \
         aligned on the exact same horizontal ground baseline across all 3 panels; identical \
         character identity, practical weathered costume, realistic skin texture and pores, \
         proportions, scale, and neutral even studio lighting in all 3 panels; clean separation \
         between limbs and torso; solid, completely flat, evenly lit chroma-key green screen \
         background ({STUDIO_BACKDROP_HEX}) with zero floor shadows, zero cast shadows, zero \
         gradients, zero green bounce light or color spill on the character's outfit or skin, no \
         props, no panel borders, no divider lines, and no text or labels."
    )
}

fn decode_bounded(bytes: &[u8]) -> Result<DynamicImage, ExpressionStripError> {
    let format = match image::guess_format(bytes).map_err(|_| ExpressionStripError::InvalidImage)? {
        format @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP) => format,
        _ => return Err(ExpressionStripError::InvalidImage),
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION_PX);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION_PX);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);

    let mut probe = ImageReader::with_format(Cursor::new(bytes), format);
    probe.limits(limits.clone());
    let (width, height) = probe
        .into_dimensions()
        .map_err(|_| ExpressionStripError::InvalidImage)?;
    if width == 0
        || height == 0
        || width > MAX_IMAGE_DIMENSION_PX
        || height > MAX_IMAGE_DIMENSION_PX
    {
        return Err(ExpressionStripError::InvalidImage);
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or(ExpressionStripError::InvalidImage)?;
    if pixels > MAXIMUM_OUTPUT_PIXELS {
        return Err(ExpressionStripError::InvalidImage);
    }

    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    reader
        .decode()
        .map_err(|_| ExpressionStripError::InvalidImage)
}

fn process_panel(
    strip: &RgbaImage,
    panel_index: u8,
    opts: &ExpressionStripOptions,
) -> Result<SlicedPoseFrame, ExpressionStripError> {
    let (strip_width, strip_height) = strip.dimensions();
    let count = STRIP_VARIATIONS as u32;
    let idx = u32::from(panel_index);
    let band = strip_width / count;
    let raw_left = band * idx;
    let raw_width = if idx + 1 == count {
        strip_width - raw_left
    } else {
        band
    };
    if raw_width == 0 || strip_height == 0 {
        return Err(ExpressionStripError::DegenerateDimensions);
    }

    // Trim interior seam gutters without ever collapsing a narrow panel to zero width.
    let max_trim = raw_width.saturating_sub(1) / 2;
    let trim_left = if idx > 0 {
        opts.seam_trim_px.min(max_trim)
    } else {
        0
    };
    let trim_right = if idx + 1 < count {
        opts.seam_trim_px.min(max_trim)
    } else {
        0
    };
    let crop_left = raw_left + trim_left;
    let crop_width = raw_width.saturating_sub(trim_left + trim_right);
    if crop_width == 0 {
        return Err(ExpressionStripError::DegenerateDimensions);
    }

    let mut panel = imageops::crop_imm(strip, crop_left, 0, crop_width, strip_height).to_image();
    key_out_backdrop(&mut panel, opts);

    let (bbox, coverage) = foreground_bounds(&panel);
    let Some((min_x, min_y, max_x, max_y)) = bbox else {
        return Err(ExpressionStripError::EmptyPanel { panel: panel_index });
    };
    if coverage < opts.min_foreground_coverage {
        return Err(ExpressionStripError::EmptyPanel { panel: panel_index });
    }

    let bbox_w = max_x - min_x + 1;
    let bbox_h = max_y - min_y + 1;
    let cropped = imageops::crop_imm(&panel, min_x, min_y, bbox_w, bbox_h).to_image();

    let (canvas, foot_y_ratio) = normalize_to_foot_baseline(&cropped, opts);

    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(canvas)
        .write_to(&mut out, ImageFormat::Png)
        .map_err(|_| ExpressionStripError::EncodeFailed)?;

    Ok(SlicedPoseFrame {
        index: panel_index,
        png_bytes: out.into_inner(),
        width: opts.target_width,
        height: opts.target_height,
        foot_y_ratio,
        content_coverage: coverage,
    })
}

/// Samples the median RGB color of opaque pixels along the top, left, and right panel borders.
/// Returns `None` when the border is already fully transparent.
fn sample_border_backdrop(panel: &RgbaImage) -> Option<[u8; 3]> {
    let (w, h) = panel.dimensions();
    let capacity = (w as usize) + 2 * (h.saturating_sub(1) as usize);
    let mut rs = Vec::with_capacity(capacity);
    let mut gs = Vec::with_capacity(capacity);
    let mut bs = Vec::with_capacity(capacity);

    let mut push_if_opaque = |px: &Rgba<u8>| {
        if px.0[3] >= FOREGROUND_ALPHA_THRESHOLD {
            rs.push(px.0[0]);
            gs.push(px.0[1]);
            bs.push(px.0[2]);
        }
    };

    for x in 0..w {
        push_if_opaque(panel.get_pixel(x, 0));
    }
    for y in 1..h {
        push_if_opaque(panel.get_pixel(0, y));
        if w > 1 {
            push_if_opaque(panel.get_pixel(w - 1, y));
        }
    }

    if rs.is_empty() {
        return None;
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    let mid = rs.len() / 2;
    Some([rs[mid], gs[mid], bs[mid]])
}

#[inline]
fn rgb_distance_sq(px: [u8; 4], bg: [u8; 3]) -> i32 {
    let dr = i32::from(px[0]) - i32::from(bg[0]);
    let dg = i32::from(px[1]) - i32::from(bg[1]);
    let db = i32::from(px[2]) - i32::from(bg[2]);
    dr * dr + dg * dg + db * db
}

#[inline]
fn is_chroma_green_backdrop(rgb: [u8; 3], opts: &ExpressionStripOptions) -> bool {
    let max_rb = rgb[0].max(rgb[2]);
    let green_excess = rgb[1].saturating_sub(max_rb);
    rgb[1] >= CHROMA_GREEN_MIN_CHANNEL && green_excess >= opts.green_dominance_min
}

/// Dispatches backdrop removal to global chroma-key green removal + edge despill or legacy
/// border-seeded flood-fill based on `opts.key_mode` and the sampled border color.
fn key_out_backdrop(panel: &mut RgbaImage, opts: &ExpressionStripOptions) {
    let (w, h) = panel.dimensions();
    if (w as usize) * (h as usize) == 0 {
        return;
    }

    let backdrop_rgb = sample_border_backdrop(panel);
    match opts.key_mode {
        BackdropKeyMode::ChromaGreen => {
            let use_chroma = backdrop_rgb.is_none_or(|rgb| is_chroma_green_backdrop(rgb, opts));
            if use_chroma {
                key_out_chroma_green(panel, opts);
            } else {
                key_out_border_flood_fill(panel, backdrop_rgb, opts);
            }
        }
        BackdropKeyMode::BorderFloodFill => {
            key_out_border_flood_fill(panel, backdrop_rgb, opts);
        }
    }
}

/// Removes saturated chroma-green pixels across the entire panel (catching both outer backdrop
/// and enclosed interior holes like arm-to-torso gaps), then despills residual green fringe along
/// keyed edges so silhouettes render cleanly over dark scenes with zero green halo.
fn key_out_chroma_green(panel: &mut RgbaImage, opts: &ExpressionStripOptions) {
    let (w, h) = panel.dimensions();
    let total = (w as usize) * (h as usize);
    let min_dom = u16::from(opts.green_dominance_min);
    let softness = u16::from(opts.green_softness);
    let hard_cut = min_dom + softness;

    let mut keyed_mask = vec![false; total];

    // Pass 1: Global chroma-green alpha keying with smoothstep edge ramp.
    for y in 0..h {
        let row = (y as usize) * (w as usize);
        for x in 0..w {
            let idx = row + (x as usize);
            let px = panel.get_pixel_mut(x, y);
            if px.0[3] == 0 {
                keyed_mask[idx] = true;
                continue;
            }
            let r = px.0[0];
            let g = px.0[1];
            let b = px.0[2];
            let max_rb = r.max(b);
            let green_excess = u16::from(g.saturating_sub(max_rb));

            if g >= CHROMA_GREEN_MIN_CHANNEL && green_excess > min_dom {
                if softness == 0 || green_excess >= hard_cut {
                    // Zero RGB too so Lanczos3 resampling never bleeds neon green into edges.
                    px.0 = [0, 0, 0, 0];
                } else {
                    let t =
                        (f32::from(green_excess - min_dom) / f32::from(softness)).clamp(0.0, 1.0);
                    let smooth = t * t * (3.0 - 2.0 * t);
                    let alpha_scale = (1.0 - smooth).clamp(0.0, 1.0);
                    let new_alpha =
                        (f32::from(px.0[3]) * alpha_scale).round().clamp(0.0, 255.0) as u8;
                    if new_alpha == 0 {
                        px.0 = [0, 0, 0, 0];
                    } else {
                        px.0[3] = new_alpha;
                    }
                }
                keyed_mask[idx] = true;
            }
        }
    }

    let strength = opts.despill_strength.clamp(0.0, 1.0);
    if strength <= 0.0 {
        return;
    }

    // Pass 2: Distance ring around keyed/soft-keyed pixels for targeted silhouette despill.
    let mut dist = vec![u8::MAX; total];
    let mut ring = VecDeque::new();
    for y in 0..h {
        let row = (y as usize) * (w as usize);
        for x in 0..w {
            let idx = row + (x as usize);
            if keyed_mask[idx] {
                dist[idx] = 0;
                continue;
            }
            let touches_keyed = (x > 0 && keyed_mask[idx - 1])
                || (x + 1 < w && keyed_mask[idx + 1])
                || (y > 0 && keyed_mask[idx - (w as usize)])
                || (y + 1 < h && keyed_mask[idx + (w as usize)]);
            if touches_keyed {
                dist[idx] = 1;
                ring.push_back((x, y));
            }
        }
    }

    while let Some((x, y)) = ring.pop_front() {
        let idx = (y as usize) * (w as usize) + (x as usize);
        let d = dist[idx];
        if d >= DESPILL_EDGE_RADIUS {
            continue;
        }
        let next_d = d + 1;
        let neighbors = [
            x.checked_sub(1).map(|nx| (nx, y)),
            (x + 1 < w).then_some((x + 1, y)),
            y.checked_sub(1).map(|ny| (x, ny)),
            (y + 1 < h).then_some((x, y + 1)),
        ];
        for (nx, ny) in neighbors.into_iter().flatten() {
            let nidx = (ny as usize) * (w as usize) + (nx as usize);
            if dist[nidx] > next_d {
                dist[nidx] = next_d;
                ring.push_back((nx, ny));
            }
        }
    }

    // Pass 3: Suppress residual green spill by clamping `g` toward `(r + b) / 2`.
    for y in 0..h {
        let row = (y as usize) * (w as usize);
        for x in 0..w {
            let idx = row + (x as usize);
            let px = panel.get_pixel_mut(x, y);
            if px.0[3] == 0 {
                continue;
            }
            let r = px.0[0];
            let g = px.0[1];
            let b = px.0[2];
            let max_rb = r.max(b);
            if g <= max_rb {
                continue;
            }
            let green_excess = g - max_rb;
            let near_edge = dist[idx] <= DESPILL_EDGE_RADIUS;
            if near_edge
                || (g >= CHROMA_GREEN_MIN_CHANNEL && green_excess > DESPILL_GLOBAL_EXCESS_MIN)
            {
                let neutral_g = 0.5 * (f32::from(r) + f32::from(b));
                let suppressed = f32::from(g) - (f32::from(g) - neutral_g) * strength;
                px.0[1] = suppressed.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// Removes the outer backdrop by 4-connected BFS flood-fill from all four panel edges, then
/// applies a color-aware soft alpha feather within `opts.feather_radius` of the cutout boundary.
fn key_out_border_flood_fill(
    panel: &mut RgbaImage,
    backdrop_rgb: Option<[u8; 3]>,
    opts: &ExpressionStripOptions,
) {
    let (w, h) = panel.dimensions();
    let total = (w as usize) * (h as usize);
    if total == 0 {
        return;
    }

    let tol = i32::from(opts.backdrop_tolerance);
    let tol_sq = tol * tol;

    let is_backdrop = |px: [u8; 4]| -> bool {
        if px[3] < FOREGROUND_ALPHA_THRESHOLD {
            return true;
        }
        backdrop_rgb.is_some_and(|bg| rgb_distance_sq(px, bg) <= tol_sq)
    };

    let mut bg_mask = vec![false; total];
    let mut queue = VecDeque::new();

    let seed = |x: u32, y: u32, bg_mask: &mut [bool], queue: &mut VecDeque<(u32, u32)>| {
        let idx = (y as usize) * (w as usize) + (x as usize);
        if !bg_mask[idx] && is_backdrop(panel.get_pixel(x, y).0) {
            bg_mask[idx] = true;
            queue.push_back((x, y));
        }
    };

    for x in 0..w {
        seed(x, 0, &mut bg_mask, &mut queue);
        if h > 1 {
            seed(x, h - 1, &mut bg_mask, &mut queue);
        }
    }
    for y in 1..h.saturating_sub(1) {
        seed(0, y, &mut bg_mask, &mut queue);
        if w > 1 {
            seed(w - 1, y, &mut bg_mask, &mut queue);
        }
    }

    while let Some((x, y)) = queue.pop_front() {
        let neighbors = [
            x.checked_sub(1).map(|nx| (nx, y)),
            (x + 1 < w).then_some((x + 1, y)),
            y.checked_sub(1).map(|ny| (x, ny)),
            (y + 1 < h).then_some((x, y + 1)),
        ];
        for (nx, ny) in neighbors.into_iter().flatten() {
            let nidx = (ny as usize) * (w as usize) + (nx as usize);
            if !bg_mask[nidx] && is_backdrop(panel.get_pixel(nx, ny).0) {
                bg_mask[nidx] = true;
                queue.push_back((nx, ny));
            }
        }
    }

    // Zero out alpha on all flood-filled backdrop pixels.
    for y in 0..h {
        let row = (y as usize) * (w as usize);
        for x in 0..w {
            if bg_mask[row + (x as usize)] {
                panel.get_pixel_mut(x, y).0[3] = 0;
            }
        }
    }

    // Soft color-aware edge feathering along the cutout boundary.
    let feather_radius = opts.feather_radius;
    if feather_radius == 0 {
        return;
    }
    let Some(bg) = backdrop_rgb else {
        return;
    };

    let mut dist = vec![u8::MAX; total];
    let mut ring = VecDeque::new();
    for y in 0..h {
        let row = (y as usize) * (w as usize);
        for x in 0..w {
            let idx = row + (x as usize);
            if bg_mask[idx] {
                continue;
            }
            let touches_bg = (x > 0 && bg_mask[idx - 1])
                || (x + 1 < w && bg_mask[idx + 1])
                || (y > 0 && bg_mask[idx - (w as usize)])
                || (y + 1 < h && bg_mask[idx + (w as usize)]);
            if touches_bg {
                dist[idx] = 1;
                ring.push_back((x, y));
            }
        }
    }

    while let Some((x, y)) = ring.pop_front() {
        let idx = (y as usize) * (w as usize) + (x as usize);
        let d = dist[idx];
        if d >= feather_radius {
            continue;
        }
        let next_d = d + 1;
        let neighbors = [
            x.checked_sub(1).map(|nx| (nx, y)),
            (x + 1 < w).then_some((x + 1, y)),
            y.checked_sub(1).map(|ny| (x, ny)),
            (y + 1 < h).then_some((x, y + 1)),
        ];
        for (nx, ny) in neighbors.into_iter().flatten() {
            let nidx = (ny as usize) * (w as usize) + (nx as usize);
            if !bg_mask[nidx] && dist[nidx] > next_d {
                dist[nidx] = next_d;
                ring.push_back((nx, ny));
            }
        }
    }

    let soft_tol = f32::from(opts.backdrop_tolerance) * 2.0 + 24.0;
    let hard_tol = f32::from(opts.backdrop_tolerance);
    let band_span = (soft_tol - hard_tol).max(1.0);
    let radius_denom = f32::from(feather_radius) + 1.0;

    for y in 0..h {
        let row = (y as usize) * (w as usize);
        for x in 0..w {
            let d = dist[row + (x as usize)];
            if d == u8::MAX || d > feather_radius {
                continue;
            }
            let px = panel.get_pixel_mut(x, y);
            let color_dist = (rgb_distance_sq(px.0, bg) as f32).sqrt();
            if color_dist >= soft_tol {
                continue;
            }
            let color_t = ((color_dist - hard_tol) / band_span).clamp(0.0, 1.0);
            let spatial_t = f32::from(d) / radius_denom;
            let alpha_scale = (1.0 - (1.0 - color_t) * (1.0 - spatial_t)).clamp(0.0, 1.0);
            let new_alpha = (f32::from(px.0[3]) * alpha_scale).round().clamp(0.0, 255.0) as u8;
            px.0[3] = new_alpha;
        }
    }
}

/// Computes the tight bounding box `(min_x, min_y, max_x, max_y)` of opaque foreground pixels and
/// their coverage ratio over the panel.
fn foreground_bounds(panel: &RgbaImage) -> (Option<(u32, u32, u32, u32)>, f32) {
    let (w, h) = panel.dimensions();
    let total = u64::from(w) * u64::from(h);
    if total == 0 {
        return (None, 0.0);
    }

    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0_u32;
    let mut max_y = 0_u32;
    let mut count = 0_u64;

    for y in 0..h {
        for x in 0..w {
            if panel.get_pixel(x, y).0[3] >= FOREGROUND_ALPHA_THRESHOLD {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
                count += 1;
            }
        }
    }

    if count == 0 {
        (None, 0.0)
    } else {
        let coverage = (count as f64 / total as f64) as f32;
        (Some((min_x, min_y, max_x, max_y)), coverage)
    }
}

/// Proportionally scales `cropped` into a transparent `target_width x target_height` canvas,
/// horizontally centered with the bottom of the bounding box anchored to `foot_baseline_ratio`.
fn normalize_to_foot_baseline(
    cropped: &RgbaImage,
    opts: &ExpressionStripOptions,
) -> (RgbaImage, f32) {
    let (src_w, src_h) = cropped.dimensions();
    let target_w = opts.target_width;
    let target_h = opts.target_height;

    let foot_y = (opts.foot_baseline_ratio * target_h as f32)
        .round()
        .clamp(1.0, target_h as f32) as u32;
    let top_y = (opts.top_margin_ratio * target_h as f32)
        .round()
        .clamp(0.0, foot_y.saturating_sub(1) as f32) as u32;
    let avail_h = foot_y.saturating_sub(top_y).max(1);
    let avail_w = target_w.max(1);

    let scale = (avail_w as f32 / src_w as f32).min(avail_h as f32 / src_h as f32);
    let scaled_w = ((src_w as f32 * scale).round() as u32).clamp(1, target_w);
    let scaled_h = ((src_h as f32 * scale).round() as u32).clamp(1, foot_y);

    let resized = imageops::resize(cropped, scaled_w, scaled_h, FilterType::Lanczos3);

    let paste_x = target_w.saturating_sub(scaled_w) / 2;
    let paste_y = foot_y.saturating_sub(scaled_h);

    let mut canvas = RgbaImage::from_pixel(target_w, target_h, Rgba([0, 0, 0, 0]));
    for y in 0..scaled_h {
        for x in 0..scaled_w {
            canvas.put_pixel(paste_x + x, paste_y + y, *resized.get_pixel(x, y));
        }
    }

    let foot_y_ratio = foot_y as f32 / target_h as f32;
    (canvas, foot_y_ratio)
}

#[cfg(test)]
mod tests {
    use image::{Rgb, RgbImage};

    use super::*;

    const BG_RGB: [u8; 3] = [0xE8, 0xE8, 0xE8];
    const BG_RGBA: Rgba<u8> = Rgba([0xE8, 0xE8, 0xE8, 255]);
    const GREEN_RGBA: Rgba<u8> = Rgba([0x00, 0xFF, 0x00, 255]);

    fn encode_rgba_png(img: &RgbaImage) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(img.clone())
            .write_to(&mut out, ImageFormat::Png)
            .expect("encode synthetic RGBA PNG");
        out.into_inner()
    }

    fn encode_rgb_png(img: &RgbImage) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(img.clone())
            .write_to(&mut out, ImageFormat::Png)
            .expect("encode synthetic RGB PNG");
        out.into_inner()
    }

    fn decode_rgba(bytes: &[u8]) -> RgbaImage {
        image::load_from_memory(bytes)
            .expect("decode output PNG")
            .to_rgba8()
    }

    /// Draws a filled rectangle inside panel `panel_idx` of a 3-panel RGBA strip.
    fn fill_panel_rect(
        img: &mut RgbaImage,
        panel_idx: u32,
        panel_w: u32,
        x0: u32,
        y0: u32,
        w: u32,
        h: u32,
        color: Rgba<u8>,
    ) {
        let ox = panel_idx * panel_w;
        for y in y0..(y0 + h) {
            for x in x0..(x0 + w) {
                img.put_pixel(ox + x, y, color);
            }
        }
    }

    fn bottom_opaque_y(img: &RgbaImage) -> Option<u32> {
        let (w, h) = img.dimensions();
        for y in (0..h).rev() {
            for x in 0..w {
                if img.get_pixel(x, y).0[3] >= FOREGROUND_ALPHA_THRESHOLD {
                    return Some(y);
                }
            }
        }
        None
    }

    #[test]
    fn slices_three_distinct_panels_into_uniform_transparent_pngs() {
        let panel_w = 120;
        let panel_h = 180;
        let mut strip = RgbaImage::from_pixel(panel_w * 3, panel_h, BG_RGBA);

        let colors = [
            Rgba([200, 40, 40, 255]),
            Rgba([40, 180, 60, 255]),
            Rgba([40, 70, 210, 255]),
        ];
        for (idx, color) in colors.into_iter().enumerate() {
            fill_panel_rect(&mut strip, idx as u32, panel_w, 35, 25, 50, 130, color);
        }

        let opts = ExpressionStripOptions {
            target_width: 128,
            target_height: 192,
            ..ExpressionStripOptions::default()
        };
        let frames = slice_expression_strip(&encode_rgba_png(&strip), &opts)
            .expect("valid 3-panel strip should slice cleanly");

        for (i, frame) in frames.iter().enumerate() {
            assert_eq!(frame.index, i as u8);
            assert_eq!(frame.width, 128);
            assert_eq!(frame.height, 192);
            assert!(frame.content_coverage > 0.2);

            let decoded = decode_rgba(&frame.png_bytes);
            assert_eq!(decoded.dimensions(), (128, 192));
            // Corners must be fully transparent after backdrop removal.
            assert_eq!(decoded.get_pixel(0, 0).0[3], 0);
            assert_eq!(decoded.get_pixel(127, 0).0[3], 0);
            assert_eq!(decoded.get_pixel(0, 191).0[3], 0);
            assert_eq!(decoded.get_pixel(127, 191).0[3], 0);
            // Center of the character must remain opaque and retain its panel color.
            let center = decoded.get_pixel(64, 96).0;
            assert_eq!(center[3], 255);
            match i {
                0 => assert!(center[0] > 150 && center[1] < 80),
                1 => assert!(center[1] > 140 && center[0] < 80),
                2 => assert!(center[2] > 150 && center[0] < 80),
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn border_flood_fill_preserves_interior_backdrop_colored_pixels() {
        // Use an RGB (no alpha channel) PNG to also cover 24-bit RGB strip inputs.
        let panel_w = 120;
        let panel_h = 180;
        let mut strip = RgbImage::from_pixel(panel_w * 3, panel_h, Rgb(BG_RGB));

        for panel_idx in 0..3_u32 {
            let ox = panel_idx * panel_w;
            // Solid dark tunic shell (outer silhouette).
            for y in 20..160 {
                for x in 25..95 {
                    strip.put_pixel(ox + x, y, Rgb([30, 35, 45]));
                }
            }
            // Interior crest painted in the EXACT same #E8E8E8 color as the studio backdrop.
            for y in 65..115 {
                for x in 45..75 {
                    strip.put_pixel(ox + x, y, Rgb(BG_RGB));
                }
            }
        }

        let opts = ExpressionStripOptions {
            key_mode: BackdropKeyMode::BorderFloodFill,
            target_width: 128,
            target_height: 192,
            ..ExpressionStripOptions::default()
        };
        let frames = slice_expression_strip(&encode_rgb_png(&strip), &opts)
            .expect("RGB strip should slice and preserve interior backdrop-colored crest");

        for frame in &frames {
            let decoded = decode_rgba(&frame.png_bytes);
            // Outer backdrop is transparent.
            assert_eq!(decoded.get_pixel(2, 2).0[3], 0);
            // Center of the enclosed #E8E8E8 crest must remain fully opaque and gray.
            let center = decoded.get_pixel(64, 92).0;
            assert_eq!(
                center[3], 255,
                "interior pixel matching backdrop color must not be punched out"
            );
            assert!(
                center[0] >= 220 && center[1] >= 220 && center[2] >= 220,
                "interior crest color should remain intact, got {center:?}"
            );
        }
    }

    #[test]
    fn different_vertical_offsets_normalize_to_identical_foot_baseline() {
        let panel_w = 120;
        let panel_h = 200;
        let mut strip = RgbaImage::from_pixel(panel_w * 3, panel_h, BG_RGBA);

        // Panel 0: character near top (feet at y=120).
        fill_panel_rect(
            &mut strip,
            0,
            panel_w,
            35,
            10,
            50,
            110,
            Rgba([160, 80, 50, 255]),
        );
        // Panel 1: character centered (feet at y=160).
        fill_panel_rect(
            &mut strip,
            1,
            panel_w,
            35,
            50,
            50,
            110,
            Rgba([160, 80, 50, 255]),
        );
        // Panel 2: character near bottom (feet at y=195).
        fill_panel_rect(
            &mut strip,
            2,
            panel_w,
            35,
            85,
            50,
            110,
            Rgba([160, 80, 50, 255]),
        );

        let opts = ExpressionStripOptions {
            target_width: 128,
            target_height: 200,
            foot_baseline_ratio: 0.94,
            ..ExpressionStripOptions::default()
        };
        let frames = slice_expression_strip(&encode_rgba_png(&strip), &opts)
            .expect("strip with varied vertical offsets should normalize");

        let expected_foot_y = (0.94_f32 * 200.0).round() as u32;
        assert_eq!(frames[0].foot_y_ratio, frames[1].foot_y_ratio);
        assert_eq!(frames[1].foot_y_ratio, frames[2].foot_y_ratio);

        for frame in &frames {
            let decoded = decode_rgba(&frame.png_bytes);
            let actual_bottom = bottom_opaque_y(&decoded).expect("frame has foreground");
            assert_eq!(
                actual_bottom,
                expected_foot_y - 1,
                "panel {} feet should land on exact baseline row",
                frame.index
            );
        }
    }

    #[test]
    fn empty_panel_returns_typed_empty_panel_error() {
        let panel_w = 120;
        let panel_h = 180;
        let mut strip = RgbaImage::from_pixel(panel_w * 3, panel_h, BG_RGBA);

        // Populate panel 0 and panel 2, leave panel 1 completely blank (solid backdrop).
        fill_panel_rect(
            &mut strip,
            0,
            panel_w,
            35,
            25,
            50,
            130,
            Rgba([180, 50, 50, 255]),
        );
        fill_panel_rect(
            &mut strip,
            2,
            panel_w,
            35,
            25,
            50,
            130,
            Rgba([50, 50, 180, 255]),
        );

        let err =
            slice_expression_strip(&encode_rgba_png(&strip), &ExpressionStripOptions::default())
                .expect_err("blank center panel must return EmptyPanel");
        assert_eq!(err, ExpressionStripError::EmptyPanel { panel: 1 });
    }

    #[test]
    fn invalid_image_and_degenerate_options_return_typed_errors() {
        assert_eq!(
            slice_expression_strip(b"not an image", &ExpressionStripOptions::default()),
            Err(ExpressionStripError::InvalidImage)
        );

        let tiny = RgbaImage::from_pixel(2, 10, BG_RGBA);
        assert_eq!(
            slice_expression_strip(&encode_rgba_png(&tiny), &ExpressionStripOptions::default()),
            Err(ExpressionStripError::DegenerateDimensions)
        );

        let bad_opts = ExpressionStripOptions {
            target_width: 0,
            ..ExpressionStripOptions::default()
        };
        assert_eq!(
            slice_expression_strip(&encode_rgba_png(&tiny), &bad_opts),
            Err(ExpressionStripError::DegenerateDimensions)
        );
    }

    #[test]
    fn prompt_builder_includes_studio_backdrop_and_all_three_variations() {
        let prompt = build_expression_strip_prompt(
            "human ranger in weathered green cloak",
            "determined",
            [
                "chin raised, hand resting on bowstring",
                "leaning slightly forward, speaking intently",
                "shoulders squared, calm resolute gaze",
            ],
        );
        assert!(prompt.contains(STUDIO_BACKDROP_HEX));
        assert!(prompt.contains("chroma-key green screen"));
        assert!(prompt.contains("determined"));
        assert!(prompt.contains("human ranger in weathered green cloak"));
        assert!(prompt.contains("chin raised, hand resting on bowstring"));
        assert!(prompt.contains("leaning slightly forward, speaking intently"));
        assert!(prompt.contains("shoulders squared, calm resolute gaze"));
        assert!(prompt.contains("head-to-toe full body"));
    }

    #[test]
    fn chroma_green_keys_enclosed_interior_holes_and_preserves_white_and_dark_garments() {
        let panel_w = 120;
        let panel_h = 180;
        let mut strip = RgbaImage::from_pixel(panel_w * 3, panel_h, GREEN_RGBA);

        let dark_coat = Rgba([0x18, 0x18, 0x18, 255]);
        let white_cuff = Rgba([0xFF, 0xFF, 0xFF, 255]);

        for panel_idx in 0..3_u32 {
            // Outer dark coat silhouette (x: 20..100, y: 20..160).
            fill_panel_rect(&mut strip, panel_idx, panel_w, 20, 20, 80, 140, dark_coat);
            // Enclosed interior #00FF00 green-screen hole (arm-to-torso gap).
            fill_panel_rect(&mut strip, panel_idx, panel_w, 42, 55, 36, 50, GREEN_RGBA);
            // Bright white shirt cuff inside the coat (x: 25..40, y: 120..145).
            fill_panel_rect(&mut strip, panel_idx, panel_w, 25, 120, 15, 25, white_cuff);
        }

        let opts = ExpressionStripOptions {
            target_width: 120,
            target_height: 180,
            seam_trim_px: 0,
            ..ExpressionStripOptions::default()
        };
        let frames = slice_expression_strip(&encode_rgba_png(&strip), &opts)
            .expect("green-screen strip should slice and key interior holes");

        for frame in &frames {
            let decoded = decode_rgba(&frame.png_bytes);
            // Outer backdrop corners must be fully transparent.
            assert_eq!(decoded.get_pixel(0, 0).0[3], 0);
            assert_eq!(decoded.get_pixel(119, 0).0[3], 0);
            // Enclosed interior arm-to-torso green hole must be 100% transparent.
            let hole_center = decoded.get_pixel(60, 80).0;
            assert_eq!(
                hole_center[3], 0,
                "enclosed green hole must be keyed to transparent, got {hole_center:?}"
            );
            // Dark coat shoulder above the hole must stay 100% opaque and dark.
            let coat_px = decoded.get_pixel(60, 27).0;
            assert_eq!(coat_px[3], 255, "dark coat must remain opaque");
            assert!(
                coat_px[0] <= 35 && coat_px[1] <= 35 && coat_px[2] <= 35,
                "dark coat color should remain intact, got {coat_px:?}"
            );
            // White shirt cuff must stay 100% opaque and pure white.
            let cuff_px = decoded.get_pixel(28, 137).0;
            assert_eq!(cuff_px[3], 255, "white shirt cuff must remain opaque");
            assert!(
                cuff_px[0] >= 245 && cuff_px[1] >= 245 && cuff_px[2] >= 245,
                "white shirt cuff should stay pure white, got {cuff_px:?}"
            );
        }
    }

    #[test]
    fn chroma_green_despills_silhouette_edge_fringe_with_zero_green_halo() {
        let mut panel = RgbaImage::from_pixel(80, 80, GREEN_RGBA);
        let dark_coat = Rgba([28, 28, 32, 255]);
        let dark_green_fringe = Rgba([22, 76, 24, 255]);
        let light_green_fringe = Rgba([196, 242, 198, 255]);

        // Solid dark torso in the center.
        for y in 20..60 {
            for x in 20..60 {
                panel.put_pixel(x, y, dark_coat);
            }
        }
        // 1px dark green-spill fringe along top edge, 1px bright green-spill fringe along bottom.
        for x in 20..60 {
            panel.put_pixel(x, 19, dark_green_fringe);
            panel.put_pixel(x, 60, light_green_fringe);
        }

        let opts = ExpressionStripOptions::default();
        key_out_backdrop(&mut panel, &opts);

        // Outer green backdrop is keyed out and RGB-zeroed.
        assert_eq!(panel.get_pixel(0, 0).0, [0, 0, 0, 0]);

        // Every remaining visible pixel must have zero green halo (`g <= r.max(b)`).
        let top_edge = panel.get_pixel(40, 19).0;
        assert_eq!(top_edge[3], 255);
        assert!(
            top_edge[1] <= top_edge[0].max(top_edge[2]),
            "dark fringe pixel must be despilled, got {top_edge:?}"
        );

        let bottom_edge = panel.get_pixel(40, 60).0;
        assert!(
            bottom_edge[3] > 0 && bottom_edge[3] < 255,
            "soft-ramp fringe pixel should be smoothly feathered, got {bottom_edge:?}"
        );
        assert!(
            bottom_edge[1] <= bottom_edge[0].max(bottom_edge[2]),
            "light fringe pixel must be despilled with zero green halo, got {bottom_edge:?}"
        );
    }

    #[test]
    fn backdrop_key_mode_deserializes_from_lua_snake_case_names() {
        let chroma: BackdropKeyMode =
            serde_json::from_str("\"chroma_green\"").expect("parse chroma_green");
        let flood: BackdropKeyMode =
            serde_json::from_str("\"border_flood_fill\"").expect("parse border_flood_fill");
        assert_eq!(chroma, BackdropKeyMode::ChromaGreen);
        assert_eq!(flood, BackdropKeyMode::BorderFloodFill);
    }
}
