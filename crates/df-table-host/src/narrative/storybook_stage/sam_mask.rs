//! Synthetic SAM-style `16:9` silhouette mask rasterization and TV backdrop [`SceneLayout`]
//! synchronization for staged storybook figures.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use df_playground::fixture::PlateKind;
use df_playground::scene::{ImageSlot, SceneChange};
use df_scene_layout::{
    FULL_PERMILLE, PictureBinding, RegionGeometry, SceneLayout, SceneRegion, region_id,
};

use super::types::{
    STORYBOOK_SAM_MODEL, StagedFigurePlacement, normalize_scale_pct, storybook_element_id,
};
use crate::media_library::media_directory;
use crate::state::AppState;

const STORYBOOK_MASK_WIDTH: u32 = 640;
const STORYBOOK_MASK_HEIGHT: u32 = 360;
const STORYBOOK_STAGE_WIDTH_PX: u32 = 1600;
const STORYBOOK_STAGE_HEIGHT_PX: u32 = 900;
const STORYBOOK_FIGURE_WIDTH_FRAC: f32 = 0.34;
const STORYBOOK_FIGURE_HEIGHT_FRAC: f32 = 0.70;
const STORYBOOK_FIGURE_BOTTOM_FRAC: f32 = 0.925;

/// Rasterizes one staged storybook figure's cutout PNG alpha channel into a full-stage `16:9`
/// SAM-style silhouette mask (`data:image/png;base64,...`) and extracts its exact tight bounding
/// box and head point in permille (`0..=1000`). Falls back to a clean silhouette box when the
/// portrait PNG is not yet on disk.
fn rasterize_figure_sam_region(
    media_dir: &Path,
    placement: &StagedFigurePlacement,
    element_id: &str,
) -> Option<SceneRegion> {
    let w = STORYBOOK_MASK_WIDTH as usize;
    let h = STORYBOOK_MASK_HEIGHT as usize;
    let wf = w as f32;
    let hf = h as f32;

    let is_bg = placement.layer.eq_ignore_ascii_case("background");
    let scale_mul = if is_bg {
        1.0
    } else {
        (f32::from(normalize_scale_pct(placement.scale_pct)) / 100.0).clamp(0.5, 1.2)
    };
    let box_w = if is_bg {
        0.22
    } else {
        STORYBOOK_FIGURE_WIDTH_FRAC * scale_mul
    } * wf;
    let box_h = if is_bg {
        0.44
    } else {
        STORYBOOK_FIGURE_HEIGHT_FRAC * scale_mul
    } * hf;
    let box_bottom = if is_bg {
        0.82
    } else {
        STORYBOOK_FIGURE_BOTTOM_FRAC
    } * hf;
    let box_cx = (placement.x_percent.clamp(5.0, 95.0) / 100.0) * wf;

    let mut mask_rgba = vec![0u8; w * h * 4];
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut has_pixels = false;

    if let Some(picture_name) = placement.picture.as_deref() {
        let png_path = media_dir.join(picture_name);
        if let Ok(file) = File::open(&png_path) {
            let mut decoder = png::Decoder::new(BufReader::new(file));
            decoder
                .set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
            if let Ok(mut reader) = decoder.read_info() {
                let buf_size = reader.output_buffer_size().unwrap_or(0);
                if buf_size > 0 && buf_size <= 64 * 1024 * 1024 {
                    let mut buf = vec![0u8; buf_size];
                    if let Ok(info) = reader.next_frame(&mut buf) {
                        let src_w = info.width as usize;
                        let src_h = info.height as usize;
                        let bpp = match info.color_type {
                            png::ColorType::Rgba => 4usize,
                            png::ColorType::Rgb => 3usize,
                            png::ColorType::GrayscaleAlpha => 2usize,
                            png::ColorType::Grayscale => 1usize,
                            png::ColorType::Indexed => 0usize,
                        };
                        if src_w > 0 && src_h > 0 && bpp > 0 {
                            let scale = (box_w / src_w as f32).min(box_h / src_h as f32);
                            let draw_w = src_w as f32 * scale;
                            let draw_h = src_h as f32 * scale;
                            let draw_left = box_cx - draw_w * 0.5;
                            let draw_top = box_bottom - draw_h;

                            let x0 =
                                (draw_left.floor() as isize).clamp(0, (w - 1) as isize) as usize;
                            let x1 = (draw_left + draw_w).ceil().clamp(0.0, wf) as usize;
                            let y0 =
                                (draw_top.floor() as isize).clamp(0, (h - 1) as isize) as usize;
                            let y1 = (draw_top + draw_h).ceil().clamp(0.0, hf) as usize;

                            let flipped = placement.facing.eq_ignore_ascii_case("left");
                            for my in y0..y1 {
                                let v = ((my as f32 + 0.5 - draw_top) / draw_h).clamp(0.0, 0.9999);
                                let sy = (v * src_h as f32) as usize;
                                for mx in x0..x1 {
                                    let raw_u =
                                        ((mx as f32 + 0.5 - draw_left) / draw_w).clamp(0.0, 0.9999);
                                    let u = if flipped {
                                        (1.0 - raw_u).clamp(0.0, 0.9999)
                                    } else {
                                        raw_u
                                    };
                                    let sx = (u * src_w as f32) as usize;
                                    let src_idx = (sy * src_w + sx) * bpp;
                                    let alpha = match bpp {
                                        4 => buf.get(src_idx + 3).copied().unwrap_or(0),
                                        2 => buf.get(src_idx + 1).copied().unwrap_or(0),
                                        _ => 255,
                                    };
                                    if alpha >= 110 {
                                        let dst = (my * w + mx) * 4;
                                        mask_rgba[dst] = 255;
                                        mask_rgba[dst + 1] = 255;
                                        mask_rgba[dst + 2] = 255;
                                        mask_rgba[dst + 3] = 255;
                                        min_x = min_x.min(mx);
                                        min_y = min_y.min(my);
                                        max_x = max_x.max(mx);
                                        max_y = max_y.max(my);
                                        has_pixels = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let (geometry, mask_uri) = if has_pixels && min_x < max_x && min_y < max_y {
        // Compute head_x as midpoint of opaque pixels in the topmost 6% of the silhouette.
        let crown_rows = ((max_y - min_y) as f32 * 0.06).ceil().max(2.0) as usize;
        let crown_end = (min_y + crown_rows).min(max_y);
        let mut head_min_x = w;
        let mut head_max_x = 0usize;
        for my in min_y..=crown_end {
            for mx in min_x..=max_x {
                if mask_rgba[(my * w + mx) * 4 + 3] > 0 {
                    head_min_x = head_min_x.min(mx);
                    head_max_x = head_max_x.max(mx);
                }
            }
        }
        let head_x_px = if head_min_x <= head_max_x {
            (head_min_x + head_max_x) / 2
        } else {
            (min_x + max_x) / 2
        };

        let to_permille_x = |px: usize| -> u16 {
            ((px as f32 / wf) * f32::from(FULL_PERMILLE))
                .round()
                .clamp(0.0, f32::from(FULL_PERMILLE)) as u16
        };
        let to_permille_y = |px: usize| -> u16 {
            ((px as f32 / hf) * f32::from(FULL_PERMILLE))
                .round()
                .clamp(0.0, f32::from(FULL_PERMILLE)) as u16
        };

        let left = to_permille_x(min_x).min(FULL_PERMILLE - 2);
        let right = to_permille_x(max_x + 1).max(left + 1).min(FULL_PERMILLE);
        let top = to_permille_y(min_y).min(FULL_PERMILLE - 2);
        let bottom = to_permille_y(max_y + 1).max(top + 1).min(FULL_PERMILLE);
        let head_x = to_permille_x(head_x_px).clamp(left, right);
        let head_y = top.clamp(top, bottom);

        let mut png_bytes = Vec::with_capacity(4096);
        let mask_uri = {
            let mut encoder =
                png::Encoder::new(&mut png_bytes, STORYBOOK_MASK_WIDTH, STORYBOOK_MASK_HEIGHT);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_compression(png::Compression::Fast);
            encoder
                .write_header()
                .ok()
                .and_then(|mut writer| writer.write_image_data(&mask_rgba).ok())
                .map(|()| {
                    format!(
                        "data:image/png;base64,{}",
                        base64::engine::general_purpose::STANDARD.encode(&png_bytes)
                    )
                })
        };

        (
            RegionGeometry {
                left_permille: left,
                top_permille: top,
                right_permille: right,
                bottom_permille: bottom,
                head_x_permille: head_x,
                head_y_permille: head_y,
            },
            mask_uri,
        )
    } else {
        // Fallback box for silhouette placeholder awaiting cutout art.
        let cx = (placement.x_percent.clamp(10.0, 90.0) * 10.0).round() as u16;
        let left = cx.saturating_sub(55);
        let right = (cx + 55).min(FULL_PERMILLE);
        let top = 505u16;
        let bottom = 925u16;
        (
            RegionGeometry {
                left_permille: left,
                top_permille: top,
                right_permille: right,
                bottom_permille: bottom,
                head_x_permille: cx.clamp(left, right),
                head_y_permille: top,
            },
            None,
        )
    };

    let region = SceneRegion::new(region_id(element_id.as_bytes()), geometry, 990)
        .ok()?
        .with_label(Some(element_id.to_owned()))
        .with_display_name(Some(placement.display_name.clone()))
        .try_with_mask(mask_uri)
        .ok()?;
    Some(region)
}

/// Builds a full-stage `16:9` synthetic SAM [`SceneLayout`] covering all staged storybook figures
/// so the TV renders SAM-style glowing silhouette outlines, smooth camera zoom on speakers, and
/// anchored speech/thought bubbles above each character's head.
pub(crate) fn build_storybook_scene_layout(
    media_dir: &Path,
    backdrop_media: &str,
    figures: &[StagedFigurePlacement],
) -> Option<SceneLayout> {
    if figures.is_empty() || backdrop_media.trim().is_empty() {
        return None;
    }
    let mut regions = Vec::with_capacity(figures.len());
    for placement in figures {
        let Some(element_id) = storybook_element_id(&placement.actor_key) else {
            continue;
        };
        if let Some(region) = rasterize_figure_sam_region(media_dir, placement, element_id.as_str())
        {
            regions.push(region);
        }
    }
    if regions.is_empty() {
        return None;
    }
    regions.sort_by_key(|r| r.head_x_permille());
    Some(SceneLayout::new(
        PictureBinding {
            name: backdrop_media.to_owned(),
            sha256: "storybook-stage".to_owned(),
            width_px: STORYBOOK_STAGE_WIDTH_PX,
            height_px: STORYBOOK_STAGE_HEIGHT_PX,
        },
        STORYBOOK_SAM_MODEL,
        "person",
        regions,
    ))
}

/// Publishes the synthetic storybook SAM [`SceneLayout`] onto the live TV backdrop so camera zoom,
/// SAM silhouette outlines, and anchored speech/thought bubbles stay synchronized with staged
/// storybook figures. Explicitly clears stale backdrop regions when no figures remain (`V-ART03`).
pub(super) async fn sync_storybook_sam_layout(
    app: &Arc<AppState>,
    figures: &[StagedFigurePlacement],
) {
    let backdrop = app.playground().scene_backdrop();
    let Some(image) = backdrop.set_value() else {
        return;
    };
    let backdrop_media = image.media.clone();
    if backdrop_media.trim().is_empty() {
        return;
    }
    if figures.is_empty() {
        if image.layout.is_some() {
            let _ = crate::playground::apply_scene_change(
                app,
                SceneChange::Image {
                    slot: ImageSlot::TvBackdrop,
                    media: backdrop_media.clone(),
                    caption: None,
                    rotation_degrees: 0,
                    slide: None,
                    layout: None,
                    plate: PlateKind::Room,
                },
            )
            .await;
            app.record_line(format!(
                "NARRATIVE storybook_sam_layout regions=0 media={backdrop_media} cleared=true"
            ));
        }
        return;
    }
    let media_dir: PathBuf = media_directory(app.playground().files());
    let figures_owned = figures.to_vec();
    let media_for_task = backdrop_media.clone();
    let raster_started = std::time::Instant::now();
    let Ok(Some(layout)) = tokio::task::spawn_blocking(move || {
        build_storybook_scene_layout(&media_dir, &media_for_task, &figures_owned)
    })
    .await
    else {
        return;
    };
    let raster_ms = raster_started.elapsed().as_millis();
    let region_count = layout.regions().len();
    let _ = crate::playground::apply_scene_change(
        app,
        SceneChange::Image {
            slot: ImageSlot::TvBackdrop,
            media: backdrop_media.clone(),
            caption: None,
            rotation_degrees: 0,
            slide: None,
            layout: Some(layout),
            plate: PlateKind::Room,
        },
    )
    .await;
    app.record_line(format!(
        "NARRATIVE storybook_sam_layout regions={region_count} media={backdrop_media} raster_ms={raster_ms}"
    ));
}
