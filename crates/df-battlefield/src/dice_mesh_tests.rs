use df_battle_dice::solids::Solid;
use df_battle_dice::wire::DieKind;

use crate::dice_mesh::{
    GLYPHS, Material, TRAY_SAFE, die_triangles, glyph_cell, kept_on_screen, tray_triangles,
};

fn count(vertices: &[[f32; 11]], material: Material) -> usize {
    vertices
        .iter()
        .filter(|vertex| vertex[9] == material as u8 as f32)
        .count()
}

#[test]
fn every_number_of_every_die_has_a_glyph() {
    for kind in DieKind::ALL {
        for label in Solid::of(kind).labels {
            assert!(glyph_cell(kind, label).is_some(), "{kind:?} {label}");
        }
    }
    assert_eq!(GLYPHS[glyph_cell(DieKind::D20, 6).unwrap()], "6_");
    assert_eq!(GLYPHS[glyph_cell(DieKind::D6, 6).unwrap()], "6_");
    assert_eq!(GLYPHS[glyph_cell(DieKind::D8, 6).unwrap()], "6_");
    assert_eq!(GLYPHS[glyph_cell(DieKind::D10, 10).unwrap()], "0");
}

#[test]
fn each_face_prints_one_number_and_a_d4_one_per_corner() {
    for kind in DieKind::ALL {
        let solid = Solid::of(kind);
        let vertices = die_triangles(kind, &solid.labels, 3);
        let numerals = count(&vertices, Material::Numeral) / 6;
        let expected = if kind == DieKind::D4 {
            12
        } else {
            solid.faces.len()
        };
        assert_eq!(numerals, expected, "{kind:?}");
        assert_eq!(count(&vertices, Material::Shadow), 6);
        assert!(vertices.iter().all(|vertex| vertex[10] == 3.0));
    }
}

#[test]
fn the_tray_is_felt_inside_a_brass_rim() {
    let tray = tray_triangles();
    assert_eq!(count(&tray, Material::Felt), 6);
    assert_eq!(count(&tray, Material::Brass), 4 * 5 * 6);
}

#[test]
fn a_pushed_in_tray_moves_back_inside_the_safe_area_but_still_slides_in_from_below() {
    // Pushed in on a die at its right end, the rim runs past the left edge: it moves right.
    let shift = kept_on_screen([-1.16, -0.95], [-0.2, -0.3], 0.0);
    assert!((shift[0] - (1.16 - TRAY_SAFE)).abs() < 1e-5, "{shift:?}");
    assert!((shift[1] - (0.95 - TRAY_SAFE)).abs() < 1e-5, "{shift:?}");
    // Inside, it stays; arriving from under the screen, the slide is left alone.
    assert_eq!(kept_on_screen([-0.8, -0.85], [-0.2, -0.3], 0.0), [0.0, 0.0]);
    assert_eq!(
        kept_on_screen([-0.8, -2.5], [-0.2, -1.95], 1.65),
        [0.0, 0.0]
    );
    // A rim wider than the safe area is centred.
    assert_eq!(kept_on_screen([-1.5, -0.5], [0.7, 0.5], 0.0), [0.4, 0.0]);
}
