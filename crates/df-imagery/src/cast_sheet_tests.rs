use std::io::Cursor;

use image::{DynamicImage, ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};

use crate::cast_sheet::{
    CAST_SHEET_AVOID_TERMS, CAST_SHEET_REFERENCE_DIRECTION, CastEntry, CastRole, CastSheetError,
    CastSheetOptions, DEFAULT_BACKGROUND_RGB, DEFAULT_GUTTER_PX, DEFAULT_SHEET_HEIGHT_PX,
    DEFAULT_SHEET_WIDTH_PX, MAXIMUM_CAST_ENTRIES, SINGLE_SHEET_SIDE_PX, STUDIO_MATTE_RGB,
    build_cast_sheet, build_cast_sheet_with_options, cast_sheet_cache_key,
    cast_sheet_cache_key_with_options,
};
use crate::sheet_view::{SHEET_VIEWS, SheetView};

fn solid_png(width: u32, height: u32, color: [u8; 3]) -> Vec<u8> {
    let image = RgbImage::from_pixel(width, height, Rgb(color));
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut out, ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn three_view_sheet_png(width: u32, height: u32, colors: [[u8; 3]; 3]) -> Vec<u8> {
    let image = RgbImage::from_fn(width, height, |x, _| {
        let band = (x * SHEET_VIEWS / width).min(2) as usize;
        Rgb(colors[band])
    });
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut out, ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn vertical_band_png(
    width: u32,
    height: u32,
    top_color: [u8; 3],
    bottom_color: [u8; 3],
) -> Vec<u8> {
    let image = RgbImage::from_fn(width, height, |_, y| {
        if y < height / 2 {
            Rgb(top_color)
        } else {
            Rgb(bottom_color)
        }
    });
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut out, ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn decoded_rgb(bytes: &[u8]) -> RgbImage {
    image::load_from_memory(bytes).unwrap().to_rgb8()
}

fn palette_color(index: usize) -> [u8; 3] {
    const COLORS: [[u8; 3]; 10] = [
        [220, 40, 40],
        [40, 200, 60],
        [40, 90, 220],
        [220, 180, 30],
        [190, 50, 200],
        [30, 190, 200],
        [230, 120, 30],
        [130, 210, 40],
        [130, 80, 220],
        [220, 80, 140],
    ];
    COLORS[index % COLORS.len()]
}

fn make_entries(count: usize) -> Vec<CastEntry> {
    (0..count)
        .map(|index| CastEntry {
            label: format!("character-{}", index + 1),
            role: if index < 6 {
                CastRole::Hero
            } else {
                CastRole::Npc
            },
            image_bytes: solid_png(120, 180, palette_color(index)),
        })
        .collect()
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
    let mut bytes = solid_png(2, 2, [200, 100, 50]);
    bytes[16..20].copy_from_slice(&width.to_be_bytes());
    bytes[20..24].copy_from_slice(&height.to_be_bytes());
    let crc = png_crc32(&bytes[12..29]);
    bytes[29..33].copy_from_slice(&crc.to_be_bytes());
    bytes
}

#[test]
fn build_cast_sheet_for_single_tile_uses_square_canvas_and_center_slot() {
    let entries = make_entries(1);
    let sheet = build_cast_sheet(&entries).unwrap();
    assert_eq!(sheet.width, SINGLE_SHEET_SIDE_PX);
    assert_eq!(sheet.height, SINGLE_SHEET_SIDE_PX);
    assert_eq!((sheet.columns, sheet.rows), (1, 1));
    assert_eq!(sheet.skipped_count, 0);
    assert_eq!(sheet.slots.len(), 1);
    assert_eq!(sheet.slots[0].position, "center");
    assert_eq!(sheet.slots[0].prompt_tag(), "[sheet center]");
    assert_eq!(sheet.slots[0].role, CastRole::Hero);

    let decoded = decoded_rgb(&sheet.png_bytes);
    assert_eq!(decoded.dimensions(), (1024, 1024));
    assert_eq!(decoded.get_pixel(0, 0).0, DEFAULT_BACKGROUND_RGB);
    assert_eq!(decoded.get_pixel(512, 512).0, palette_color(0));
}

#[test]
fn build_cast_sheet_for_three_six_and_ten_tiles_produces_exact_grids_and_labels() {
    let cases: &[(usize, (u32, u32), &[&str])] = &[
        (3, (3, 1), &["left", "center", "right"]),
        (
            6,
            (3, 2),
            &[
                "top-left",
                "top-center",
                "top-right",
                "bottom-left",
                "bottom-center",
                "bottom-right",
            ],
        ),
        (
            10,
            (5, 2),
            &[
                "top-1", "top-2", "top-3", "top-4", "top-5", "bottom-1", "bottom-2", "bottom-3",
                "bottom-4", "bottom-5",
            ],
        ),
    ];

    for &(count, expected_grid, expected_positions) in cases {
        let entries = make_entries(count);
        let sheet = build_cast_sheet(&entries).unwrap();
        assert_eq!(
            (sheet.width, sheet.height),
            (DEFAULT_SHEET_WIDTH_PX, DEFAULT_SHEET_HEIGHT_PX),
            "count={count}"
        );
        assert_eq!((sheet.columns, sheet.rows), expected_grid, "count={count}");
        assert_eq!(sheet.slots.len(), count);
        let positions: Vec<&str> = sheet
            .slots
            .iter()
            .map(|slot| slot.position.as_str())
            .collect();
        assert_eq!(positions, expected_positions, "count={count}");

        let decoded = decoded_rgb(&sheet.png_bytes);
        assert_eq!(
            decoded.dimensions(),
            (DEFAULT_SHEET_WIDTH_PX, DEFAULT_SHEET_HEIGHT_PX)
        );
        // Outer top-left gutter stays neutral charcoal.
        assert_eq!(decoded.get_pixel(2, 2).0, DEFAULT_BACKGROUND_RGB);

        // Every tile center holds its exact source color and is separated by clean gutters.
        for (index, slot) in sheet.slots.iter().enumerate() {
            let center_x = slot.x_px + slot.width_px / 2;
            let center_y = slot.y_px + slot.height_px / 2;
            assert_eq!(
                decoded.get_pixel(center_x, center_y).0,
                palette_color(index),
                "count={count} slot={index}"
            );
            if slot.column > 0 {
                let gutter_x = slot.x_px - DEFAULT_GUTTER_PX / 2;
                assert_eq!(
                    decoded.get_pixel(gutter_x, center_y).0,
                    DEFAULT_BACKGROUND_RGB,
                    "vertical gutter count={count} slot={index}"
                );
            }
            if slot.row > 0 {
                let gutter_y = slot.y_px - DEFAULT_GUTTER_PX / 2;
                assert_eq!(
                    decoded.get_pixel(center_x, gutter_y).0,
                    DEFAULT_BACKGROUND_RGB,
                    "horizontal gutter count={count} slot={index}"
                );
            }
        }
    }
}

#[test]
fn build_cast_sheet_slices_three_view_turnarounds_to_selected_single_view() {
    let turnaround = three_view_sheet_png(300, 180, [[250, 10, 10], [10, 240, 20], [20, 30, 250]]);
    let portrait = solid_png(120, 180, [240, 220, 30]);
    let entries = vec![
        CastEntry {
            label: "ranger".to_owned(),
            role: CastRole::Hero,
            image_bytes: turnaround,
        },
        CastEntry {
            label: "baker".to_owned(),
            role: CastRole::Npc,
            image_bytes: portrait,
        },
    ];

    // Default uses ThreeQuarter (middle third = green).
    let default_sheet = build_cast_sheet(&entries).unwrap();
    let decoded_default = decoded_rgb(&default_sheet.png_bytes);
    let slot0 = &default_sheet.slots[0];
    assert_eq!(
        decoded_default
            .get_pixel(
                slot0.x_px + slot0.width_px / 2,
                slot0.y_px + slot0.height_px / 2
            )
            .0,
        [10, 240, 20]
    );

    // Front close-up override picks the left third (red) and studio matte background.
    let front_options = CastSheetOptions {
        tile_view: SheetView::Front,
        background_rgb: STUDIO_MATTE_RGB,
        ..CastSheetOptions::default()
    };
    let front_sheet = build_cast_sheet_with_options(&entries, &front_options).unwrap();
    let decoded_front = decoded_rgb(&front_sheet.png_bytes);
    assert_eq!(decoded_front.get_pixel(2, 2).0, STUDIO_MATTE_RGB);
    let front_slot0 = &front_sheet.slots[0];
    assert_eq!(
        decoded_front
            .get_pixel(
                front_slot0.x_px + front_slot0.width_px / 2,
                front_slot0.y_px + front_slot0.height_px / 2,
            )
            .0,
        [250, 10, 10]
    );
}

#[test]
fn tall_portrait_cover_crop_anchors_to_top_so_heads_are_never_clipped() {
    // 100x400 tall strip: top half red (head/face), bottom half blue (boots).
    // When cover-cropped into a 1:1 square tile (992x992), top-anchored crop takes y in [0..100),
    // which is 100% red and never clips the head.
    let entry = CastEntry {
        label: "tall-hero".to_owned(),
        role: CastRole::Hero,
        image_bytes: vertical_band_png(100, 400, [230, 30, 30], [30, 30, 230]),
    };
    let sheet = build_cast_sheet(&[entry]).unwrap();
    let decoded = decoded_rgb(&sheet.png_bytes);
    let slot = &sheet.slots[0];
    assert_eq!(
        decoded
            .get_pixel(slot.x_px + slot.width_px / 2, slot.y_px + 20)
            .0,
        [230, 30, 30]
    );
    assert_eq!(
        decoded
            .get_pixel(
                slot.x_px + slot.width_px / 2,
                slot.y_px + slot.height_px / 2
            )
            .0,
        [230, 30, 30]
    );
}

#[test]
fn transparent_portrait_blends_cleanly_onto_charcoal_background() {
    let transparent = RgbaImage::from_pixel(64, 64, Rgba([255, 255, 255, 0]));
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(transparent)
        .write_to(&mut bytes, ImageFormat::Png)
        .unwrap();
    let entry = CastEntry {
        label: "cutout".to_owned(),
        role: CastRole::Npc,
        image_bytes: bytes.into_inner(),
    };
    let sheet = build_cast_sheet(&[entry]).unwrap();
    let decoded = decoded_rgb(&sheet.png_bytes);
    assert_eq!(decoded.get_pixel(512, 512).0, DEFAULT_BACKGROUND_RGB);
}

#[test]
fn cache_key_is_deterministic_and_sensitive_to_cast_and_options() {
    let entries_a = make_entries(3);
    let entries_b = make_entries(3);
    let key_a = cast_sheet_cache_key(&entries_a);
    let key_b = cast_sheet_cache_key(&entries_b);
    assert_eq!(key_a, key_b);
    assert!(key_a.starts_with("cast-"));
    assert_eq!(key_a.len(), "cast-".len() + 16);

    let sheet = build_cast_sheet(&entries_a).unwrap();
    assert_eq!(sheet.cache_key, key_a);
    assert_eq!(sheet.cache_filename(), format!("{key_a}.png"));

    let mut renamed = make_entries(3);
    renamed[1].label = "different-descriptor".to_owned();
    assert_ne!(cast_sheet_cache_key(&renamed), key_a);

    let mut re_roled = make_entries(3);
    re_roled[0].role = CastRole::Npc;
    assert_ne!(cast_sheet_cache_key(&re_roled), key_a);

    let mut reordered = make_entries(3);
    reordered.swap(0, 1);
    assert_ne!(cast_sheet_cache_key(&reordered), key_a);

    let front_opts = CastSheetOptions {
        tile_view: SheetView::Front,
        ..CastSheetOptions::default()
    };
    assert_ne!(
        cast_sheet_cache_key_with_options(&entries_a, &front_opts),
        key_a
    );
}

#[test]
fn build_cast_sheet_skips_corrupt_and_bomb_inputs_gracefully_and_strict_mode_rejects() {
    let valid_a = CastEntry {
        label: "hero-a".to_owned(),
        role: CastRole::Hero,
        image_bytes: solid_png(80, 120, [200, 40, 40]),
    };
    let corrupt = CastEntry {
        label: "broken".to_owned(),
        role: CastRole::Npc,
        image_bytes: b"not-an-image".to_vec(),
    };
    let bomb = CastEntry {
        label: "bomb".to_owned(),
        role: CastRole::Npc,
        image_bytes: spoofed_png_dimensions(10_000, 10_000),
    };
    let gif = CastEntry {
        label: "gif".to_owned(),
        role: CastRole::Npc,
        image_bytes: b"GIF89a\x01\x00\x01\x00\x00\x00\x00;".to_vec(),
    };
    let valid_b = CastEntry {
        label: "npc-b".to_owned(),
        role: CastRole::Npc,
        image_bytes: solid_png(80, 120, [40, 180, 90]),
    };

    let mixed = vec![valid_a, corrupt.clone(), bomb.clone(), gif.clone(), valid_b];
    let sheet = build_cast_sheet(&mixed).unwrap();
    assert_eq!(sheet.skipped_count, 3);
    assert_eq!(sheet.slots.len(), 2);
    assert_eq!(sheet.slots[0].label, "hero-a");
    assert_eq!(sheet.slots[0].position, "left");
    assert_eq!(sheet.slots[1].label, "npc-b");
    assert_eq!(sheet.slots[1].position, "right");

    // Strict mode fails fast on the first invalid entry.
    let strict = CastSheetOptions {
        skip_corrupt: false,
        ..CastSheetOptions::default()
    };
    assert_eq!(
        build_cast_sheet_with_options(&mixed, &strict),
        Err(CastSheetError::InvalidImage { index: 1 })
    );

    // All-corrupt/bomb batch fails cleanly without panicking or allocating bomb buffers.
    assert_eq!(
        build_cast_sheet(&[corrupt, bomb, gif]),
        Err(CastSheetError::NoValidEntries)
    );
}

#[test]
fn build_cast_sheet_enforces_entry_and_option_bounds_and_role_keys() {
    assert_eq!(build_cast_sheet(&[]), Err(CastSheetError::EmptyEntries));
    let eleven = make_entries(MAXIMUM_CAST_ENTRIES + 1);
    assert_eq!(
        build_cast_sheet(&eleven),
        Err(CastSheetError::TooManyEntries {
            count: 11,
            maximum: 10,
        })
    );
    let bad_gutter = CastSheetOptions {
        gutter_px: 500,
        ..CastSheetOptions::default()
    };
    assert_eq!(
        build_cast_sheet_with_options(&make_entries(2), &bad_gutter),
        Err(CastSheetError::InvalidOptions)
    );

    for role in CastRole::ALL {
        assert_eq!(CastRole::from_key(role.key()), Some(role));
    }
    assert_eq!(CastRole::from_key("other"), None);
    assert!(CAST_SHEET_REFERENCE_DIRECTION.contains("NEVER copy the sheet's grid layout"));
    assert!(CAST_SHEET_AVOID_TERMS.contains(&"contact sheet"));
}
