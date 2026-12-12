//! Pure-Rust server-side composite cast contact sheet builder (`ALPHA-134` Phase 2).
//!
//! Collapses up to 10 active cast references (seated heroes and room NPCs) into a single
//! borderless, text-free PNG contact sheet so image generation backends with tight input-image
//! caps receive the entire cast in one attachment. Multi-view turnaround sheets are sliced to a
//! single view before head-safe cover-cropping into an adaptive grid.
//!
//! Pure pixels only: zero network calls, zero filesystem I/O, and bounded image-bomb decode
//! limits matching `crate::sheet_view`.

use std::fmt;
use std::io::Cursor;

use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, ImageReader, Limits, Rgb, RgbImage, RgbaImage, imageops};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::output::MAXIMUM_OUTPUT_PIXELS;
use crate::sheet_view::{SHEET_VIEWS, SheetView};

/// Format revision folded into every deterministic contact sheet cache key.
pub const CAST_SHEET_REVISION: u32 = 1;

/// Maximum number of cast members placed on one contact sheet (6 heroes + 4 NPCs).
pub const MAXIMUM_CAST_ENTRIES: usize = 10;

/// Default 3:2 landscape contact sheet width in pixels (used for 2 to 10 cast members).
pub const DEFAULT_SHEET_WIDTH_PX: u32 = 1536;

/// Default 3:2 landscape contact sheet height in pixels (used for 2 to 10 cast members).
pub const DEFAULT_SHEET_HEIGHT_PX: u32 = 1024;

/// Square contact sheet side length in pixels when compositing a single cast member.
pub const SINGLE_SHEET_SIDE_PX: u32 = 1024;

/// Default gutter width in pixels separating tiles and framing the outer edge.
pub const DEFAULT_GUTTER_PX: u32 = 16;

/// Maximum allowed gutter width in pixels.
pub const MAXIMUM_GUTTER_PX: u32 = 128;

/// Default neutral dark charcoal matte background (`#222226`) with zero color cast.
pub const DEFAULT_BACKGROUND_RGB: [u8; 3] = [34, 34, 38];

/// Alternative neutral studio light-grey matte (`#D8D8D8`) matching Look Studio sheets.
pub const STUDIO_MATTE_RGB: [u8; 3] = [216, 216, 216];

/// Explicit prompt direction replacing generic reference guidance when a cast sheet is attached.
pub const CAST_SHEET_REFERENCE_DIRECTION: &str = concat!(
    "The attached cast sheet is a multi-person identity catalog arranged left-to-right, ",
    "top-to-bottom on a neutral matte ground. Use each tile ONLY for that person's face, hair, ",
    "build, age, and clothing inside ONE single continuous live-action scene; NEVER copy the ",
    "sheet's grid layout, split-screen panels, studio background, or posed lineup.",
);

/// Negative / avoid terms that prevent contact-sheet grids or panel borders from bleeding into
/// generated scene plates.
pub const CAST_SHEET_AVOID_TERMS: [&str; 6] = [
    "split screen",
    "collage",
    "contact sheet",
    "grid layout",
    "panel border",
    "character lineup",
];

/// Largest width or height admitted for any cast input image, in pixels.
const MAXIMUM_INPUT_DIMENSION_PX: u32 = 16_384;

/// Hard cap on decoder allocations per input image (128 MiB).
const MAXIMUM_DECODE_ALLOC_BYTES: u64 = 128 * 1024 * 1024;

/// Multi-view turnaround sheet aspect threshold (`width * 2 >= height * 3`), matching `sheet_view`.
const MULTI_VIEW_ASPECT_RATIO: (u32, u32) = (3, 2);

/// Whether a cast member is a player-seated hero or a room NPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CastRole {
    Hero,
    Npc,
}

impl CastRole {
    pub const ALL: [Self; 2] = [Self::Hero, Self::Npc];

    /// Closed lowercase key matching the serialized representation.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Hero => "hero",
            Self::Npc => "npc",
        }
    }

    /// Parses a closed lowercase key produced by [`Self::key`].
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.key() == key)
    }
}

/// One character reference fed into the composite cast sheet builder.
#[derive(Clone, PartialEq, Eq)]
pub struct CastEntry {
    /// Non-name visual descriptor or caller label bound to the output slot.
    pub label: String,
    /// Whether this character is a seated hero or a room NPC.
    pub role: CastRole,
    /// Encoded PNG, JPEG, or WebP bytes for this character's reference or portrait.
    pub image_bytes: Vec<u8>,
}

impl fmt::Debug for CastEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CastEntry")
            .field("label", &self.label)
            .field("role", &self.role)
            .field("image_bytes_len", &self.image_bytes.len())
            .finish()
    }
}

/// Configuration knobs for [`build_cast_sheet_with_options`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CastSheetOptions {
    /// View extracted when an input is a wide 3-view turnaround sheet (`ref-*.png`).
    pub tile_view: SheetView,
    /// Background RGB color for outer margins, gutters, and alpha compositing.
    pub background_rgb: [u8; 3],
    /// Gutter size in pixels between tiles and around the outer canvas edge.
    pub gutter_px: u32,
    /// When `true`, corrupt or bomb inputs are skipped instead of aborting the whole sheet.
    pub skip_corrupt: bool,
}

impl Default for CastSheetOptions {
    fn default() -> Self {
        Self {
            tile_view: SheetView::ThreeQuarter,
            background_rgb: DEFAULT_BACKGROUND_RGB,
            gutter_px: DEFAULT_GUTTER_PX,
            skip_corrupt: true,
        }
    }
}

/// Placement metadata for one character tile inside a [`CastSheet`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CastSlot {
    /// Label carried from the originating [`CastEntry`].
    pub label: String,
    /// Role carried from the originating [`CastEntry`].
    pub role: CastRole,
    /// Zero-based row-major index in the placed sheet.
    pub slot_index: usize,
    /// Zero-based grid column.
    pub column: u32,
    /// Zero-based grid row.
    pub row: u32,
    /// Human-readable positional label for prompt binding (e.g. `"top-left"`, `"top-center"`).
    pub position: String,
    /// Tile left edge inside the sheet, in pixels.
    pub x_px: u32,
    /// Tile top edge inside the sheet, in pixels.
    pub y_px: u32,
    /// Tile width inside the sheet, in pixels.
    pub width_px: u32,
    /// Tile height inside the sheet, in pixels.
    pub height_px: u32,
}

impl CastSlot {
    /// Compact cross-modal prompt tag binding a cast line to its sheet tile.
    #[must_use]
    pub fn prompt_tag(&self) -> String {
        format!("[sheet {}]", self.position)
    }
}

/// Composited PNG contact sheet and its exact row-major character slot map.
#[derive(Clone, PartialEq, Eq)]
pub struct CastSheet {
    /// Encoded opaque PNG bytes ready for one image-reference slot.
    pub png_bytes: Vec<u8>,
    /// Output PNG width in pixels.
    pub width: u32,
    /// Output PNG height in pixels.
    pub height: u32,
    /// Grid column count.
    pub columns: u32,
    /// Grid row count.
    pub rows: u32,
    /// Deterministic content-addressed cache key (`cast-<16hex>`).
    pub cache_key: String,
    /// Number of corrupt or invalid entries skipped when `skip_corrupt` was enabled.
    pub skipped_count: usize,
    /// Row-major placement metadata for every tile composited onto the sheet.
    pub slots: Vec<CastSlot>,
}

impl CastSheet {
    /// Deterministic media filename (`cast-<16hex>.png`) derived from [`Self::cache_key`].
    #[must_use]
    pub fn cache_filename(&self) -> String {
        format!("{}.png", self.cache_key)
    }
}

impl fmt::Debug for CastSheet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CastSheet")
            .field("png_bytes_len", &self.png_bytes.len())
            .field("width", &self.width)
            .field("height", &self.height)
            .field("columns", &self.columns)
            .field("rows", &self.rows)
            .field("cache_key", &self.cache_key)
            .field("skipped_count", &self.skipped_count)
            .field("slots", &self.slots)
            .finish()
    }
}

/// Why a composite cast sheet could not be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CastSheetError {
    /// No cast entries were provided.
    EmptyEntries,
    /// More than [`MAXIMUM_CAST_ENTRIES`] cast entries were provided.
    TooManyEntries { count: usize, maximum: usize },
    /// Options contained an out-of-range gutter size.
    InvalidOptions,
    /// Entry at `index` failed bounded image validation or decoding in strict mode.
    InvalidImage { index: usize },
    /// Every input entry failed validation or decoding, leaving nothing to composite.
    NoValidEntries,
    /// The composited sheet could not be encoded as PNG.
    EncodeFailed,
}

impl fmt::Display for CastSheetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyEntries => {
                formatter.write_str("a cast sheet requires at least one character entry")
            }
            Self::TooManyEntries { count, maximum } => write!(
                formatter,
                "{count} cast entries exceed the maximum of {maximum}"
            ),
            Self::InvalidOptions => formatter.write_str("the cast sheet options are out of range"),
            Self::InvalidImage { index } => {
                write!(formatter, "cast entry {index} is not a readable image")
            }
            Self::NoValidEntries => {
                formatter.write_str("no valid cast images remained after skipping corrupt inputs")
            }
            Self::EncodeFailed => formatter.write_str("the cast sheet could not be encoded as png"),
        }
    }
}

impl std::error::Error for CastSheetError {}

/// Deterministic content-addressed cache key (`cast-<16hex>`) for `entries` using default options.
///
/// Computes SHA-256 over entry order, roles, labels, and image byte digests without decoding any
/// pixels so callers can hit an on-disk cache at zero CPU encoding cost.
#[must_use]
pub fn cast_sheet_cache_key(entries: &[CastEntry]) -> String {
    cast_sheet_cache_key_with_options(entries, &CastSheetOptions::default())
}

/// Deterministic content-addressed cache key (`cast-<16hex>`) for `entries` and explicit `options`.
#[must_use]
pub fn cast_sheet_cache_key_with_options(
    entries: &[CastEntry],
    options: &CastSheetOptions,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"df-cast-sheet-v");
    hasher.update(CAST_SHEET_REVISION.to_le_bytes());
    hasher.update(options.tile_view.key().as_bytes());
    hasher.update([0u8]);
    hasher.update(options.background_rgb);
    hasher.update(options.gutter_px.to_le_bytes());
    hasher.update([u8::from(options.skip_corrupt)]);
    let bounded_len = entries.len().min(MAXIMUM_CAST_ENTRIES);
    hasher.update((bounded_len as u64).to_le_bytes());
    for entry in entries.iter().take(MAXIMUM_CAST_ENTRIES) {
        hasher.update(entry.role.key().as_bytes());
        hasher.update([0u8]);
        hasher.update((entry.label.len() as u64).to_le_bytes());
        hasher.update(entry.label.as_bytes());
        let image_digest = Sha256::digest(&entry.image_bytes);
        hasher.update(image_digest);
    }
    let digest = crate::lower_hex(&hasher.finalize());
    format!("cast-{}", &digest[..16])
}

/// Builds a composite cast contact sheet PNG from up to [`MAXIMUM_CAST_ENTRIES`] entries using
/// [`CastSheetOptions::default`].
pub fn build_cast_sheet(entries: &[CastEntry]) -> Result<CastSheet, CastSheetError> {
    build_cast_sheet_with_options(entries, &CastSheetOptions::default())
}

/// Builds a composite cast contact sheet PNG with explicit [`CastSheetOptions`].
pub fn build_cast_sheet_with_options(
    entries: &[CastEntry],
    options: &CastSheetOptions,
) -> Result<CastSheet, CastSheetError> {
    if entries.is_empty() {
        return Err(CastSheetError::EmptyEntries);
    }
    if entries.len() > MAXIMUM_CAST_ENTRIES {
        return Err(CastSheetError::TooManyEntries {
            count: entries.len(),
            maximum: MAXIMUM_CAST_ENTRIES,
        });
    }
    if options.gutter_px > MAXIMUM_GUTTER_PX {
        return Err(CastSheetError::InvalidOptions);
    }

    let cache_key = cast_sheet_cache_key_with_options(entries, options);
    let mut decoded = Vec::with_capacity(entries.len());
    let mut skipped_count = 0usize;

    for (index, entry) in entries.iter().enumerate() {
        match decode_bounded(&entry.image_bytes) {
            Ok(image) => {
                let single_view = extract_single_view(image, options.tile_view);
                decoded.push((entry, single_view));
            }
            Err(()) if options.skip_corrupt => {
                skipped_count += 1;
            }
            Err(()) => {
                return Err(CastSheetError::InvalidImage { index });
            }
        }
    }

    if decoded.is_empty() {
        return Err(CastSheetError::NoValidEntries);
    }

    let layout = compute_grid_layout(decoded.len(), options.gutter_px)?;
    let mut canvas = RgbImage::from_pixel(
        layout.canvas_width_px,
        layout.canvas_height_px,
        Rgb(options.background_rgb),
    );
    let mut slots = Vec::with_capacity(decoded.len());

    for (slot_index, (entry, source)) in decoded.into_iter().enumerate() {
        let index_u32 = u32::try_from(slot_index).map_err(|_| CastSheetError::InvalidOptions)?;
        let column = index_u32 % layout.columns;
        let row = index_u32 / layout.columns;
        let x_px = layout.origin_x_px + column * (layout.tile_width_px + options.gutter_px);
        let y_px = layout.origin_y_px + row * (layout.tile_height_px + options.gutter_px);

        let tile = cover_crop_head_safe(
            &source,
            layout.tile_width_px,
            layout.tile_height_px,
            options.background_rgb,
        );
        imageops::replace(&mut canvas, &tile, i64::from(x_px), i64::from(y_px));

        slots.push(CastSlot {
            label: entry.label.clone(),
            role: entry.role,
            slot_index,
            column,
            row,
            position: slot_position_label(layout.columns, layout.rows, column, row),
            x_px,
            y_px,
            width_px: layout.tile_width_px,
            height_px: layout.tile_height_px,
        });
    }

    let mut png_cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(canvas)
        .write_to(&mut png_cursor, ImageFormat::Png)
        .map_err(|_| CastSheetError::EncodeFailed)?;

    Ok(CastSheet {
        png_bytes: png_cursor.into_inner(),
        width: layout.canvas_width_px,
        height: layout.canvas_height_px,
        columns: layout.columns,
        rows: layout.rows,
        cache_key,
        skipped_count,
        slots,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GridLayout {
    canvas_width_px: u32,
    canvas_height_px: u32,
    columns: u32,
    rows: u32,
    tile_width_px: u32,
    tile_height_px: u32,
    origin_x_px: u32,
    origin_y_px: u32,
}

fn compute_grid_layout(count: usize, gutter_px: u32) -> Result<GridLayout, CastSheetError> {
    let (canvas_width_px, canvas_height_px, columns, rows) = match count {
        1 => (SINGLE_SHEET_SIDE_PX, SINGLE_SHEET_SIDE_PX, 1, 1),
        2 => (DEFAULT_SHEET_WIDTH_PX, DEFAULT_SHEET_HEIGHT_PX, 2, 1),
        3 => (DEFAULT_SHEET_WIDTH_PX, DEFAULT_SHEET_HEIGHT_PX, 3, 1),
        4 => (DEFAULT_SHEET_WIDTH_PX, DEFAULT_SHEET_HEIGHT_PX, 4, 1),
        5 | 6 => (DEFAULT_SHEET_WIDTH_PX, DEFAULT_SHEET_HEIGHT_PX, 3, 2),
        7 | 8 => (DEFAULT_SHEET_WIDTH_PX, DEFAULT_SHEET_HEIGHT_PX, 4, 2),
        9 | 10 => (DEFAULT_SHEET_WIDTH_PX, DEFAULT_SHEET_HEIGHT_PX, 5, 2),
        _ => return Err(CastSheetError::InvalidOptions),
    };

    let total_horizontal_gutters = gutter_px
        .checked_mul(columns + 1)
        .ok_or(CastSheetError::InvalidOptions)?;
    let total_vertical_gutters = gutter_px
        .checked_mul(rows + 1)
        .ok_or(CastSheetError::InvalidOptions)?;
    if total_horizontal_gutters >= canvas_width_px || total_vertical_gutters >= canvas_height_px {
        return Err(CastSheetError::InvalidOptions);
    }

    let inner_width = canvas_width_px - total_horizontal_gutters;
    let inner_height = canvas_height_px - total_vertical_gutters;
    let tile_width_px = inner_width / columns;
    let tile_height_px = inner_height / rows;
    if tile_width_px == 0 || tile_height_px == 0 {
        return Err(CastSheetError::InvalidOptions);
    }

    let used_width = columns * tile_width_px + total_horizontal_gutters;
    let used_height = rows * tile_height_px + total_vertical_gutters;
    let origin_x_px = gutter_px + (canvas_width_px - used_width) / 2;
    let origin_y_px = gutter_px + (canvas_height_px - used_height) / 2;

    Ok(GridLayout {
        canvas_width_px,
        canvas_height_px,
        columns,
        rows,
        tile_width_px,
        tile_height_px,
        origin_x_px,
        origin_y_px,
    })
}

fn slot_position_label(columns: u32, rows: u32, column: u32, row: u32) -> String {
    if rows == 1 {
        return match (columns, column) {
            (1, _) => "center".to_owned(),
            (2, 0) => "left".to_owned(),
            (2, _) => "right".to_owned(),
            (3, 0) => "left".to_owned(),
            (3, 1) => "center".to_owned(),
            (3, _) => "right".to_owned(),
            (4, 0) => "far-left".to_owned(),
            (4, 1) => "center-left".to_owned(),
            (4, 2) => "center-right".to_owned(),
            (4, _) => "far-right".to_owned(),
            _ => format!("slot-{}", column + 1),
        };
    }

    let row_prefix = if row == 0 { "top" } else { "bottom" };
    match (columns, column) {
        (3, 0) => format!("{row_prefix}-left"),
        (3, 1) => format!("{row_prefix}-center"),
        (3, _) => format!("{row_prefix}-right"),
        _ => format!("{row_prefix}-{}", column + 1),
    }
}

fn decode_bounded(bytes: &[u8]) -> Result<DynamicImage, ()> {
    let format = match image::guess_format(bytes).map_err(|_| ())? {
        format @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP) => format,
        _ => return Err(()),
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAXIMUM_INPUT_DIMENSION_PX);
    limits.max_image_height = Some(MAXIMUM_INPUT_DIMENSION_PX);
    limits.max_alloc = Some(MAXIMUM_DECODE_ALLOC_BYTES);

    let mut probe = ImageReader::with_format(Cursor::new(bytes), format);
    probe.limits(limits.clone());
    let (width, height) = probe.into_dimensions().map_err(|_| ())?;
    if width == 0
        || height == 0
        || width > MAXIMUM_INPUT_DIMENSION_PX
        || height > MAXIMUM_INPUT_DIMENSION_PX
    {
        return Err(());
    }
    let pixels = u64::from(width).checked_mul(u64::from(height)).ok_or(())?;
    if pixels > MAXIMUM_OUTPUT_PIXELS {
        return Err(());
    }

    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| ())?;
    if (image.width(), image.height()) != (width, height) {
        return Err(());
    }
    Ok(image)
}

/// Slices a wide 3-view character turnaround (`width * 2 >= height * 3`) to one single view so
/// the contact sheet never displays three copies of the same hero inside one tile.
fn extract_single_view(image: DynamicImage, view: SheetView) -> RgbaImage {
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let (over, under) = MULTI_VIEW_ASPECT_RATIO;
    if width.saturating_mul(under) < height.saturating_mul(over) || width < SHEET_VIEWS {
        return rgba;
    }
    let view_index = match view {
        SheetView::Front => 0,
        SheetView::ThreeQuarter => 1,
        SheetView::FullLength => 2,
    };
    let band = width / SHEET_VIEWS;
    let left = band * view_index;
    let taken = if view_index + 1 == SHEET_VIEWS {
        width - left
    } else {
        band
    };
    imageops::crop_imm(&rgba, left, 0, taken, height).to_image()
}

/// Head-safe portrait/upper-body cover-crop onto an opaque RGB tile.
///
/// Horizontally wide sources are center-cropped; vertically tall sources are top-anchored (`y = 0`)
/// so heads and faces are never clipped off. Transparent pixels blend smoothly onto `background`.
fn cover_crop_head_safe(
    source: &RgbaImage,
    target_width_px: u32,
    target_height_px: u32,
    background: [u8; 3],
) -> RgbImage {
    let (src_w, src_h) = source.dimensions();
    let lhs = u64::from(src_w) * u64::from(target_height_px);
    let rhs = u64::from(target_width_px) * u64::from(src_h);

    let (crop_x, crop_y, crop_w, crop_h) = if lhs > rhs {
        let wanted = (u64::from(src_h) * u64::from(target_width_px)
            + u64::from(target_height_px) / 2)
            / u64::from(target_height_px);
        let crop_w = u32::try_from(wanted).unwrap_or(src_w).clamp(1, src_w);
        ((src_w - crop_w) / 2, 0, crop_w, src_h)
    } else if lhs < rhs {
        let wanted = (u64::from(src_w) * u64::from(target_height_px)
            + u64::from(target_width_px) / 2)
            / u64::from(target_width_px);
        let crop_h = u32::try_from(wanted).unwrap_or(src_h).clamp(1, src_h);
        // Top-anchored vertical crop preserves the head and upper torso of portrait/3-quarter art.
        (0, 0, src_w, crop_h)
    } else {
        (0, 0, src_w, src_h)
    };

    let cropped = imageops::crop_imm(source, crop_x, crop_y, crop_w, crop_h).to_image();
    let resized = if (crop_w, crop_h) == (target_width_px, target_height_px) {
        cropped
    } else {
        imageops::resize(
            &cropped,
            target_width_px,
            target_height_px,
            FilterType::Lanczos3,
        )
    };

    blend_rgba_over_rgb(&resized, background)
}

fn blend_rgba_over_rgb(source: &RgbaImage, background: [u8; 3]) -> RgbImage {
    let (width, height) = source.dimensions();
    let mut output = RgbImage::new(width, height);
    let bg_r = u16::from(background[0]);
    let bg_g = u16::from(background[1]);
    let bg_b = u16::from(background[2]);

    for (x, y, pixel) in source.enumerate_pixels() {
        let [r, g, b, a] = pixel.0;
        let rgb = if a == 255 {
            [r, g, b]
        } else if a == 0 {
            background
        } else {
            let alpha = u16::from(a);
            let inv = 255 - alpha;
            let blend =
                |fg: u8, bg: u16| -> u8 { ((u16::from(fg) * alpha + bg * inv + 127) / 255) as u8 };
            [blend(r, bg_r), blend(g, bg_g), blend(b, bg_b)]
        };
        output.put_pixel(x, y, Rgb(rgb));
    }
    output
}
