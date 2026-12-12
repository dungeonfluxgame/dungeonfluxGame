//! Zero-cost custom standee cutout pipeline (`ALPHA-153`).
//!
//! Turns a hero's Look Studio three-view `ref-*.png` or a cached NPC portrait into a crisp
//! `256x384` RGBA transparent standee PNG served at `GET /battle/standee/{level}/{combatant}.png`.
//! External keying backends plug in behind [`CutoutKeyer`]; [`StudioBackdropKeyer`] is the
//! default `$0` local Rust adapter using border flood-fill chroma/luma keying with soft alpha
//! feathering.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::io::Cursor;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use image::codecs::png::PngEncoder;
use image::imageops::{self, FilterType};
use image::{ColorType, ImageEncoder, ImageReader, Limits, Rgba, RgbaImage};
use serde::Deserialize;

use df_battlefield::wire::standee_address;

use crate::routes::{BattleHost, sanitize_log_token};

/// Target standee width in pixels matching `assets/battle/vfx/manifest.json` `sprites.layer_px`.
pub const STANDEE_WIDTH_PX: u32 = 256;
/// Target standee height in pixels matching `assets/battle/vfx/manifest.json` `sprites.layer_px`.
pub const STANDEE_HEIGHT_PX: u32 = 384;
/// Maximum raw input image bytes accepted for standee cutout conversion (8 MiB).
pub const MAXIMUM_STANDEE_SOURCE_BYTES: usize = 8 * 1024 * 1024;
/// Maximum decoded source image dimension on either axis.
const MAXIMUM_SOURCE_DIMENSION_PX: u32 = 4096;
/// Maximum cached standee PNGs retained across all levels in memory.
const MAXIMUM_CACHED_STANDEES: usize = 128;
/// Hard RGB Euclidean distance from sampled border studio color keyed to alpha 0.
const KEY_HARD_DISTANCE: f32 = 34.0;
/// Soft feather RGB distance above which pixels remain fully opaque.
const KEY_SOFT_DISTANCE: f32 = 64.0;
/// Maximum step difference between adjacent flood-fill background pixels.
const KEY_NEIGHBOR_STEP: f32 = 18.0;
/// Bottom feet padding in pixels so soles stay cleanly grounded above the miniature base.
const FEET_MARGIN_PX: u32 = 2;
/// Top head padding in pixels inside the `256x384` frame.
const HEAD_MARGIN_PX: u32 = 8;

/// How the source image is framed before keying.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StandeeCropMode {
    /// Look Studio three-view `ref-*.png`: crops the front full-body left third when wide.
    #[default]
    TurnaroundFront,
    /// Single-subject portrait or NPC bust: keeps full framing and keys plain studio edges
    /// (falling back to a soft arched standee cutout frame for textured scene backgrounds).
    PortraitBust,
}

impl StandeeCropMode {
    pub const ALL: [Self; 2] = [Self::TurnaroundFront, Self::PortraitBust];

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::TurnaroundFront => "turnaround_front",
            Self::PortraitBust => "portrait_bust",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.key() == key)
    }
}

/// Why standee cutout generation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StandeeError {
    EmptyInput,
    TooLarge,
    DecodeFailed,
    EmptySubject,
    EncodeFailed,
}

impl fmt::Display for StandeeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyInput => formatter.write_str("standee source image is empty"),
            Self::TooLarge => formatter.write_str("standee source image exceeds size limit"),
            Self::DecodeFailed => formatter.write_str("standee source image could not be decoded"),
            Self::EmptySubject => formatter.write_str("standee source image has no visible pixels"),
            Self::EncodeFailed => formatter.write_str("standee PNG could not be encoded"),
        }
    }
}

impl std::error::Error for StandeeError {}

/// Swappable standee cutout port (`planning/narrative-to-battle-architecture.md` Section 7).
pub trait CutoutKeyer: Send + Sync {
    fn cut_standee(
        &self,
        source_bytes: &[u8],
        mode: StandeeCropMode,
    ) -> Result<Vec<u8>, StandeeError>;
}

/// Default `$0` local Rust cutout adapter for Look Studio plain-backdrop sheets and NPC portraits.
#[derive(Debug, Default, Clone, Copy)]
pub struct StudioBackdropKeyer;

impl CutoutKeyer for StudioBackdropKeyer {
    fn cut_standee(
        &self,
        source_bytes: &[u8],
        mode: StandeeCropMode,
    ) -> Result<Vec<u8>, StandeeError> {
        if source_bytes.is_empty() {
            return Err(StandeeError::EmptyInput);
        }
        if source_bytes.len() > MAXIMUM_STANDEE_SOURCE_BYTES {
            return Err(StandeeError::TooLarge);
        }
        let decoded = decode_bounded(source_bytes)?;
        let panel = crop_panel(&decoded, mode);
        let keyed = key_background(panel, mode);
        let fitted = fit_to_standee_canvas(&keyed)?;
        encode_rgba_png(&fitted)
    }
}

fn decode_bounded(bytes: &[u8]) -> Result<RgbaImage, StandeeError> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| StandeeError::DecodeFailed)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAXIMUM_SOURCE_DIMENSION_PX);
    limits.max_image_height = Some(MAXIMUM_SOURCE_DIMENSION_PX);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    reader
        .decode()
        .map(|img| img.into_rgba8())
        .map_err(|_| StandeeError::DecodeFailed)
}

fn crop_panel(image: &RgbaImage, mode: StandeeCropMode) -> RgbaImage {
    let (w, h) = image.dimensions();
    if mode == StandeeCropMode::TurnaroundFront && w > 0 && h > 0 && w * 100 > h * 115 {
        // Look Studio three-view turnaround sheets place the orthographic front view in the left
        // third with a small seam margin on the right edge.
        let panel_w = (w / 3).max(1);
        let inset_x = (panel_w / 40).min(panel_w.saturating_sub(1));
        let crop_w = panel_w.saturating_sub(inset_x * 2).max(1);
        imageops::crop_imm(image, inset_x, 0, crop_w, h).to_image()
    } else {
        image.clone()
    }
}

fn rgb_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dr = a[0] - b[0];
    let dg = a[1] - b[1];
    let db = a[2] - b[2];
    (dr * dr + dg * dg + db * db).sqrt()
}

fn sample_border_backdrop(image: &RgbaImage) -> ([f32; 3], f32) {
    let (w, h) = image.dimensions();
    let mut samples = Vec::new();
    let step_x = (w / 24).max(1);
    let step_y = (h / 24).max(1);
    for x in (0..w).step_by(step_x as usize) {
        samples.push(image.get_pixel(x, 0).0);
        samples.push(image.get_pixel(x, h.saturating_sub(1)).0);
    }
    for y in (0..h).step_by(step_y as usize) {
        samples.push(image.get_pixel(0, y).0);
        samples.push(image.get_pixel(w.saturating_sub(1), y).0);
    }
    let opaque: Vec<[f32; 3]> = samples
        .into_iter()
        .filter(|px| px[3] > 200)
        .map(|px| [f32::from(px[0]), f32::from(px[1]), f32::from(px[2])])
        .collect();
    if opaque.is_empty() {
        return ([128.0, 128.0, 128.0], 0.0);
    }
    let mut rs: Vec<f32> = opaque.iter().map(|c| c[0]).collect();
    let mut gs: Vec<f32> = opaque.iter().map(|c| c[1]).collect();
    let mut bs: Vec<f32> = opaque.iter().map(|c| c[2]).collect();
    rs.sort_by(f32::total_cmp);
    gs.sort_by(f32::total_cmp);
    bs.sort_by(f32::total_cmp);
    let mid = opaque.len() / 2;
    let median = [rs[mid], gs[mid], bs[mid]];
    let mean_dev =
        opaque.iter().map(|c| rgb_distance(*c, median)).sum::<f32>() / opaque.len() as f32;
    (median, mean_dev)
}

fn key_background(mut image: RgbaImage, mode: StandeeCropMode) -> RgbaImage {
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return image;
    }
    // Respect images that already carry meaningful alpha transparency.
    let existing_transparent = image.pixels().filter(|px| px.0[3] < 20).count();
    let total_pixels = (w as usize).saturating_mul(h as usize);
    if existing_transparent * 20 > total_pixels {
        return image;
    }

    let (backdrop, border_variance) = sample_border_backdrop(&image);
    // Textured NPC portraits (non-plain scenes) skip destructive color keying and get a clean
    // tabletop acrylic standee arch cutout instead.
    if mode == StandeeCropMode::PortraitBust && border_variance > 42.0 {
        return apply_arched_standee_frame(image);
    }

    let mut visited = vec![false; total_pixels];
    let mut is_bg = vec![false; total_pixels];
    let mut queue = VecDeque::new();
    let idx = |x: u32, y: u32| -> usize { (y as usize) * (w as usize) + (x as usize) };

    let try_seed = |x: u32, y: u32, visited: &mut [bool], queue: &mut VecDeque<(u32, u32)>| {
        let i = idx(x, y);
        if visited[i] {
            return;
        }
        let px = image.get_pixel(x, y).0;
        let color = [f32::from(px[0]), f32::from(px[1]), f32::from(px[2])];
        if px[3] < 20 || rgb_distance(color, backdrop) <= KEY_HARD_DISTANCE + 8.0 {
            visited[i] = true;
            queue.push_back((x, y));
        }
    };
    for x in 0..w {
        try_seed(x, 0, &mut visited, &mut queue);
        try_seed(x, h - 1, &mut visited, &mut queue);
    }
    for y in 0..h {
        try_seed(0, y, &mut visited, &mut queue);
        try_seed(w - 1, y, &mut visited, &mut queue);
    }

    while let Some((x, y)) = queue.pop_front() {
        let current_idx = idx(x, y);
        is_bg[current_idx] = true;
        let cur = image.get_pixel(x, y).0;
        let cur_rgb = [f32::from(cur[0]), f32::from(cur[1]), f32::from(cur[2])];
        let neighbors = [
            x.checked_sub(1).map(|nx| (nx, y)),
            (x + 1 < w).then_some((x + 1, y)),
            y.checked_sub(1).map(|ny| (x, ny)),
            (y + 1 < h).then_some((x, y + 1)),
        ];
        for (nx, ny) in neighbors.into_iter().flatten() {
            let ni = idx(nx, ny);
            if visited[ni] {
                continue;
            }
            let npx = image.get_pixel(nx, ny).0;
            let nrgb = [f32::from(npx[0]), f32::from(npx[1]), f32::from(npx[2])];
            let dist_bg = rgb_distance(nrgb, backdrop);
            let dist_step = rgb_distance(nrgb, cur_rgb);
            if npx[3] < 20
                || dist_bg <= KEY_HARD_DISTANCE
                || (dist_bg <= KEY_SOFT_DISTANCE && dist_step <= KEY_NEIGHBOR_STEP)
            {
                visited[ni] = true;
                queue.push_back((nx, ny));
            }
        }
    }

    let bg_count = is_bg.iter().filter(|&&b| b).count();
    if mode == StandeeCropMode::PortraitBust && bg_count * 20 < total_pixels {
        return apply_arched_standee_frame(image);
    }

    for y in 0..h {
        for x in 0..w {
            let i = idx(x, y);
            if is_bg[i] {
                image.put_pixel(x, y, Rgba([0, 0, 0, 0]));
                continue;
            }
            // Soft-feather foreground pixels directly touching the keyed background.
            let touches_bg = (x > 0 && is_bg[idx(x - 1, y)])
                || (x + 1 < w && is_bg[idx(x + 1, y)])
                || (y > 0 && is_bg[idx(x, y - 1)])
                || (y + 1 < h && is_bg[idx(x, y + 1)]);
            if touches_bg {
                let px = image.get_pixel(x, y).0;
                let rgb = [f32::from(px[0]), f32::from(px[1]), f32::from(px[2])];
                let dist = rgb_distance(rgb, backdrop);
                if dist < KEY_SOFT_DISTANCE {
                    let t = ((dist - KEY_HARD_DISTANCE) / (KEY_SOFT_DISTANCE - KEY_HARD_DISTANCE))
                        .clamp(0.0, 1.0);
                    let alpha = (f32::from(px[3]) * t).round().clamp(0.0, 255.0) as u8;
                    image.put_pixel(x, y, Rgba([px[0], px[1], px[2], alpha]));
                }
            }
        }
    }
    image
}

/// Frames a textured NPC portrait into a crisp tabletop arched standee silhouette with a subtle
/// warm brass rim and transparent outer corners.
fn apply_arched_standee_frame(mut image: RgbaImage) -> RgbaImage {
    let (w, h) = image.dimensions();
    let wf = w as f32;
    let hf = h as f32;
    let cx = wf * 0.5;
    let arch_r = wf * 0.48;
    let arch_cy = arch_r.min(hf * 0.45);
    let edge_inset = wf * 0.02;
    let rim_width = (wf * 0.025).max(2.0);
    let brass = [208.0_f32, 168.0_f32, 98.0_f32];

    for y in 0..h {
        let yf = y as f32 + 0.5;
        for x in 0..w {
            let xf = x as f32 + 0.5;
            let signed_dist = if yf < arch_cy {
                let dx = xf - cx;
                let dy = yf - arch_cy;
                (dx * dx + dy * dy).sqrt() - arch_r
            } else {
                let dx = (xf - cx).abs() - (wf * 0.5 - edge_inset);
                let db = yf - (hf - 2.0);
                dx.max(db)
            };
            if signed_dist > 1.0 {
                image.put_pixel(x, y, Rgba([0, 0, 0, 0]));
            } else if signed_dist > -rim_width {
                let alpha = (1.0 - signed_dist.clamp(0.0, 1.0)) * 255.0;
                let px = image.get_pixel(x, y).0;
                let blend = 0.72_f32;
                let r = (f32::from(px[0]) * (1.0 - blend) + brass[0] * blend) as u8;
                let g = (f32::from(px[1]) * (1.0 - blend) + brass[1] * blend) as u8;
                let b = (f32::from(px[2]) * (1.0 - blend) + brass[2] * blend) as u8;
                image.put_pixel(x, y, Rgba([r, g, b, alpha.round() as u8]));
            }
        }
    }
    image
}

fn fit_to_standee_canvas(image: &RgbaImage) -> Result<RgbaImage, StandeeError> {
    let (w, h) = image.dimensions();
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (w, h, 0_u32, 0_u32);
    for y in 0..h {
        for x in 0..w {
            if image.get_pixel(x, y).0[3] > 16 {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if max_x < min_x || max_y < min_y {
        return Err(StandeeError::EmptySubject);
    }
    let crop_w = max_x - min_x + 1;
    let crop_h = max_y - min_y + 1;
    let trimmed = imageops::crop_imm(image, min_x, min_y, crop_w, crop_h).to_image();

    let avail_w = STANDEE_WIDTH_PX.saturating_sub(8);
    let avail_h = STANDEE_HEIGHT_PX.saturating_sub(HEAD_MARGIN_PX + FEET_MARGIN_PX);
    let scale = (avail_w as f32 / crop_w as f32).min(avail_h as f32 / crop_h as f32);
    let dst_w = ((crop_w as f32 * scale).round() as u32).clamp(1, STANDEE_WIDTH_PX);
    let dst_h = ((crop_h as f32 * scale).round() as u32).clamp(1, STANDEE_HEIGHT_PX);
    let resized = imageops::resize(&trimmed, dst_w, dst_h, FilterType::Lanczos3);

    let mut canvas = RgbaImage::from_pixel(STANDEE_WIDTH_PX, STANDEE_HEIGHT_PX, Rgba([0, 0, 0, 0]));
    let offset_x = (STANDEE_WIDTH_PX - dst_w) / 2;
    let offset_y = STANDEE_HEIGHT_PX
        .saturating_sub(FEET_MARGIN_PX)
        .saturating_sub(dst_h);
    imageops::overlay(
        &mut canvas,
        &resized,
        i64::from(offset_x),
        i64::from(offset_y),
    );
    Ok(canvas)
}

fn encode_rgba_png(image: &RgbaImage) -> Result<Vec<u8>, StandeeError> {
    let mut out = Vec::new();
    let encoder = PngEncoder::new(&mut out);
    encoder
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            ColorType::Rgba8.into(),
        )
        .map_err(|_| StandeeError::EncodeFailed)?;
    Ok(out)
}

type StandeeMap = BTreeMap<(String, String), Arc<Vec<u8>>>;

/// Bounded in-memory cache of keyed `256x384` RGBA standee PNGs per `(level, combatant_id)`.
#[derive(Default)]
pub struct StandeeStore {
    entries: Mutex<StandeeMap>,
}

impl StandeeStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&self, level: &str, combatant_id: &str, png_bytes: Vec<u8>) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let key = (level.to_owned(), combatant_id.to_owned());
        if !guard.contains_key(&key)
            && guard.len() >= MAXIMUM_CACHED_STANDEES
            && let Some(first_key) = guard.keys().next().cloned()
        {
            guard.remove(&first_key);
        }
        guard.insert(key, Arc::new(png_bytes));
    }

    #[must_use]
    pub fn get(&self, level: &str, combatant_id: &str) -> Option<Arc<Vec<u8>>> {
        let guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .get(&(level.to_owned(), combatant_id.to_owned()))
            .cloned()
    }

    #[must_use]
    pub fn has(&self, level: &str, combatant_id: &str) -> bool {
        let guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.contains_key(&(level.to_owned(), combatant_id.to_owned()))
    }

    pub fn clear_level(&self, level: &str) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.retain(|(entry_level, _), _| entry_level != level);
    }
}

/// Validates a combatant or level path segment for standee storage and serving.
fn clean_standee_combatant_id(raw: &str) -> Option<&str> {
    let stripped = raw.strip_suffix(".png").unwrap_or(raw);
    if stripped.is_empty()
        || stripped.len() > 64
        || !stripped
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    Some(stripped)
}

#[derive(Default, Deserialize)]
pub(crate) struct UploadStandeeQuery {
    #[serde(default)]
    mode: Option<StandeeCropMode>,
}

/// `POST /battle/standee/{level}/{combatant}`: runs [`StudioBackdropKeyer`] on raw image bytes
/// and stores the resulting `256x384` RGBA PNG for the active battle. Host-authorized only.
pub(crate) async fn upload_standee(
    State(host): State<Arc<BattleHost>>,
    Path((level, combatant)): Path<(String, String)>,
    Query(query): Query<UploadStandeeQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if host
        .seats()
        .check_host_for_level(&headers, &level)
        .await
        .is_err()
    {
        return (StatusCode::FORBIDDEN, "host authorization required").into_response();
    }
    let Some(combatant_id) = clean_standee_combatant_id(&combatant).map(ToOwned::to_owned) else {
        return (StatusCode::BAD_REQUEST, "invalid combatant id").into_response();
    };
    let mode = query.mode.unwrap_or(StandeeCropMode::TurnaroundFront);
    let raw = body.to_vec();
    let keyed =
        tokio::task::spawn_blocking(move || StudioBackdropKeyer.cut_standee(&raw, mode)).await;
    match keyed {
        Ok(Ok(png)) => {
            host.standees().insert(&level, &combatant_id, png);
            host.notify_state_changed();
            let url = standee_address(&level, &combatant_id);
            df_observe::record_audit_line(
                "BATTLE",
                format!(
                    "BATTLE standee_ready level={} combatant={} mode={}",
                    sanitize_log_token(&level),
                    sanitize_log_token(&combatant_id),
                    mode.key(),
                ),
            );
            (
                StatusCode::OK,
                Json(serde_json::json!({ "standee_url": url })),
            )
                .into_response()
        }
        Ok(Err(error)) => {
            let status = match error {
                StandeeError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
                _ => StatusCode::BAD_REQUEST,
            };
            (status, error.to_string()).into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// `GET /battle/standee/{level}/{combatant}`: serves a cached `256x384` RGBA transparent standee.
pub(crate) async fn get_standee(
    State(host): State<Arc<BattleHost>>,
    Path((level, combatant)): Path<(String, String)>,
) -> Response {
    let Some(combatant_id) = clean_standee_combatant_id(&combatant) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some(bytes) = host.standees().get(&level, combatant_id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut response = (
        [(header::CONTENT_TYPE, "image/png")],
        bytes.as_ref().clone(),
    )
        .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
