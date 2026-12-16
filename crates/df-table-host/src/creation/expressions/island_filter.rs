//! Post-chroma-key connected-component filter that removes detached panel-boundary edge islands.

use std::collections::VecDeque;
use std::io::Cursor;

/// Minimum alpha value treated as an opaque foreground pixel for connected-component island
/// filtering.
const ISLAND_ALPHA_THRESHOLD: u8 = 16;

/// Maximum decoded PNG buffer size admitted by [`filter_detached_edge_islands_png`] (64 MiB).
const MAX_ISLAND_FILTER_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
struct IslandComponent {
    pixel_count: usize,
    min_x: usize,
    max_x: usize,
    min_y: usize,
    max_y: usize,
}

/// Removes small detached floating islands (such as an outstretched hand from a neighboring panel
/// bleeding across a 1/3 expression-strip slice boundary) from a post-chroma-key RGBA buffer.
///
/// Finds all 8-connected opaque regions (`alpha >= 16`), keeps the largest primary silhouette plus
/// any secondary component that is either large enough (`>= 1/6` of primary pixel count) or close
/// to the primary bounding box away from the left/right edges, and zeroes out (`[0, 0, 0, 0]`)
/// detached edge islands and distant specks. Returns the number of pixels cleared.
pub fn remove_detached_edge_islands_rgba(rgba: &mut [u8], width: usize, height: usize) -> usize {
    let total = match width.checked_mul(height) {
        Some(n) if n > 0 && rgba.len() >= n.saturating_mul(4) => n,
        _ => return 0,
    };

    let mut labels = vec![0u32; total];
    let mut components: Vec<IslandComponent> = Vec::new();
    let mut queue: VecDeque<(usize, usize)> = VecDeque::new();

    for start_y in 0..height {
        for start_x in 0..width {
            let start_idx = start_y * width + start_x;
            if labels[start_idx] != 0 || rgba[start_idx * 4 + 3] < ISLAND_ALPHA_THRESHOLD {
                continue;
            }
            let comp_id = (components.len() + 1) as u32;
            labels[start_idx] = comp_id;
            queue.push_back((start_x, start_y));

            let mut comp = IslandComponent {
                pixel_count: 0,
                min_x: start_x,
                max_x: start_x,
                min_y: start_y,
                max_y: start_y,
            };

            while let Some((x, y)) = queue.pop_front() {
                comp.pixel_count += 1;
                comp.min_x = comp.min_x.min(x);
                comp.max_x = comp.max_x.max(x);
                comp.min_y = comp.min_y.min(y);
                comp.max_y = comp.max_y.max(y);

                let y_lo = y.saturating_sub(1);
                let y_hi = (y + 1).min(height - 1);
                let x_lo = x.saturating_sub(1);
                let x_hi = (x + 1).min(width - 1);
                for ny in y_lo..=y_hi {
                    let row = ny * width;
                    for nx in x_lo..=x_hi {
                        if nx == x && ny == y {
                            continue;
                        }
                        let nidx = row + nx;
                        if labels[nidx] == 0 && rgba[nidx * 4 + 3] >= ISLAND_ALPHA_THRESHOLD {
                            labels[nidx] = comp_id;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }

            components.push(comp);
        }
    }

    if components.len() <= 1 {
        return 0;
    }

    let (primary_idx, primary) = components
        .iter()
        .enumerate()
        .max_by_key(|(_, comp)| comp.pixel_count)
        .map_or((0, components[0]), |(idx, comp)| (idx, *comp));
    let primary_id = (primary_idx + 1) as u32;

    let edge_margin = ((width as f32) * 0.14).ceil() as usize;
    let close_px = (width.max(height) / 25).max(8);

    let mut keep = vec![false; components.len() + 1];
    keep[primary_id as usize] = true;

    for (idx, comp) in components.iter().enumerate() {
        let comp_id = idx + 1;
        if comp_id == primary_id as usize {
            continue;
        }
        let large_enough = comp.pixel_count.saturating_mul(6) >= primary.pixel_count;
        if large_enough {
            keep[comp_id] = true;
            continue;
        }

        let near_left = comp.min_x <= edge_margin;
        let near_right = comp.max_x.saturating_add(edge_margin) >= width.saturating_sub(1);
        let gap_x = if comp.max_x < primary.min_x {
            primary.min_x - comp.max_x
        } else if comp.min_x > primary.max_x {
            comp.min_x - primary.max_x
        } else {
            0
        };
        let gap_y = if comp.max_y < primary.min_y {
            primary.min_y - comp.max_y
        } else if comp.min_y > primary.max_y {
            comp.min_y - primary.max_y
        } else {
            0
        };

        if !near_left && !near_right && gap_x <= close_px && gap_y <= close_px {
            keep[comp_id] = true;
        }
    }

    let mut cleared = 0usize;
    for (idx, &comp_id) in labels.iter().enumerate() {
        if comp_id != 0 && !keep[comp_id as usize] {
            let px = idx * 4;
            rgba[px] = 0;
            rgba[px + 1] = 0;
            rgba[px + 2] = 0;
            rgba[px + 3] = 0;
            cleared += 1;
        }
    }
    cleared
}

/// Decodes a sliced RGBA PNG frame, applies [`remove_detached_edge_islands_rgba`], and re-encodes
/// as RGBA PNG bytes when any detached island pixels were cleared (returning the original bytes
/// untouched if nothing needed removal).
pub fn filter_detached_edge_islands_png(png_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder = png::Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|_| "island_filter_decode_info_failed".to_owned())?;
    let buf_size = reader
        .output_buffer_size()
        .ok_or_else(|| "island_filter_buffer_size_failed".to_owned())?;
    if buf_size == 0 || buf_size > MAX_ISLAND_FILTER_BYTES {
        return Err("island_filter_buffer_out_of_bounds".to_owned());
    }
    let mut raw = vec![0u8; buf_size];
    let info = reader
        .next_frame(&mut raw)
        .map_err(|_| "island_filter_decode_frame_failed".to_owned())?;
    if info.color_type != png::ColorType::Rgba {
        return Ok(png_bytes.to_vec());
    }
    let width = info.width as usize;
    let height = info.height as usize;
    let byte_len = width
        .checked_mul(height)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "island_filter_dim_overflow".to_owned())?;
    let rgba = &mut raw[..byte_len];

    let cleared = remove_detached_edge_islands_rgba(rgba, width, height);
    if cleared == 0 {
        return Ok(png_bytes.to_vec());
    }

    let mut out = Vec::with_capacity(png_bytes.len());
    {
        let mut encoder = png::Encoder::new(&mut out, info.width, info.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|_| "island_filter_encode_header_failed".to_owned())?;
        writer
            .write_image_data(rgba)
            .map_err(|_| "island_filter_encode_data_failed".to_owned())?;
    }
    Ok(out)
}

#[cfg(test)]
mod island_filter_tests {
    use super::*;

    fn encode_rgba_png(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("write PNG header");
        writer.write_image_data(rgba).expect("write PNG data");
        drop(writer);
        out
    }

    fn decode_rgba_png(bytes: &[u8]) -> (Vec<u8>, u32, u32) {
        let mut decoder = png::Decoder::new(Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().expect("read PNG info");
        let mut buf = vec![0u8; reader.output_buffer_size().expect("buf size")];
        let info = reader.next_frame(&mut buf).expect("decode PNG frame");
        buf.truncate((info.width * info.height * 4) as usize);
        (buf, info.width, info.height)
    }

    fn fill_rect(
        rgba: &mut [u8],
        width: usize,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
        color: [u8; 4],
    ) {
        for y in y0..y1 {
            for x in x0..x1 {
                let idx = (y * width + x) * 4;
                rgba[idx..idx + 4].copy_from_slice(&color);
            }
        }
    }

    #[test]
    fn detached_edge_hand_island_is_removed_while_body_and_close_detail_remain() {
        let width = 120usize;
        let height = 180usize;
        let mut rgba = vec![0u8; width * height * 4];

        // Primary character body centered in frame (50x140 = 7000 px).
        fill_rect(&mut rgba, width, 35, 25, 85, 165, [180, 120, 90, 255]);
        // Detached floating hand bleeding across the left 1/3 boundary (14x22 = 308 px).
        fill_rect(&mut rgba, width, 0, 78, 14, 100, [210, 165, 130, 255]);
        // Detached floating fingertip island on the right 1/3 boundary (12x18 = 216 px).
        fill_rect(&mut rgba, width, 108, 82, 120, 100, [210, 165, 130, 255]);
        // Small non-edge floating accessory close to the character's head (6x6 = 36 px).
        fill_rect(&mut rgba, width, 57, 16, 63, 22, [240, 200, 90, 255]);

        let input_png = encode_rgba_png(&rgba, width as u32, height as u32);
        let output_png =
            filter_detached_edge_islands_png(&input_png).expect("island filter succeeds");
        let (cleaned, out_w, out_h) = decode_rgba_png(&output_png);
        assert_eq!((out_w as usize, out_h as usize), (width, height));

        // Left & right detached edge hand islands must be completely cleared.
        for y in 78..100 {
            for x in 0..14 {
                assert_eq!(
                    cleaned[(y * width + x) * 4 + 3],
                    0,
                    "left detached edge island pixel ({x},{y}) should be cleared"
                );
            }
        }
        for y in 82..100 {
            for x in 108..120 {
                assert_eq!(
                    cleaned[(y * width + x) * 4 + 3],
                    0,
                    "right detached edge island pixel ({x},{y}) should be cleared"
                );
            }
        }

        // Main body must remain completely intact.
        assert_eq!(cleaned[(90 * width + 60) * 4 + 3], 255);
        // Close non-edge accessory above the head must remain intact.
        assert_eq!(cleaned[(18 * width + 60) * 4 + 3], 255);
    }
}
