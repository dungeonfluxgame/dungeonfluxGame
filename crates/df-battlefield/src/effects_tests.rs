use crate::effects::{AREA_MS, Effects, SHOT_MS, cover_colour, damage_colour};
use crate::wire::{AreaView, CoverView, GridSource, GridView};

fn grid() -> GridView {
    GridView {
        cols: 6,
        rows: 6,
        square_m: 1.5,
        origin_m: [0.0, 0.0, 0.0],
        heights: vec![Some(0.5); 36],
        walls: Vec::new(),
        source: GridSource::Flat,
        drape_cm: Vec::new(),
    }
}

fn area(shape: &str, squares: Vec<[u16; 2]>) -> AreaView {
    AreaView {
        shape: shape.to_owned(),
        origin: [0, 0],
        origin_h_m: 0.0,
        size_ft: 15,
        squares,
        damage_type: Some("fire".to_owned()),
    }
}

#[test]
fn a_line_of_fire_shows_for_its_second_then_goes() {
    let mut effects = Effects::default();
    effects.add_shot(
        [0.0, 1.0, 0.0],
        [4.0, 1.2, 3.0],
        1.7,
        CoverView::None,
        100.0,
    );
    assert!(effects.build(&grid(), 50.0).is_empty(), "not yet started");
    let shown = effects.build(&grid(), 200.0);
    assert_eq!(shown.len(), 12, "two crossed bands");
    assert!(
        shown
            .iter()
            .all(|vertex| vertex[3..6] == cover_colour(CoverView::None))
    );
    assert_eq!(shown[0][6], 1.0, "full strength early on");
    let fading = effects.build(&grid(), 100.0 + SHOT_MS * 0.9);
    assert!(fading[0][6] < 0.5, "it fades at its end");
    assert!(effects.build(&grid(), 100.0 + SHOT_MS).is_empty());
    assert!(!effects.any(), "an ended line is dropped");
}

#[test]
fn cover_adds_a_panel_as_tall_as_the_cover() {
    let mut effects = Effects::default();
    effects.add_shot(
        [0.0, 1.8, 0.0],
        [6.0, 1.775, 0.0],
        1.7,
        CoverView::Half,
        0.0,
    );
    let shown = effects.build(&grid(), 10.0);
    assert_eq!(shown.len(), 18, "the line and a panel");
    let panel = &shown[12..];
    let (low, high) = panel
        .iter()
        .fold((f32::MAX, f32::MIN), |(low, high), vertex| {
            (low.min(vertex[1]), high.max(vertex[1]))
        });
    assert!((low - 0.5).abs() < 1e-4, "on the target's floor: {low}");
    assert!(
        (high - (0.5 + 0.85)).abs() < 1e-4,
        "half its height: {high}"
    );
    assert!(
        panel.iter().all(|vertex| vertex[0] < 6.0),
        "before the target"
    );
}

#[test]
fn an_area_tints_its_squares_and_outlines_its_shape() {
    let mut effects = Effects::default();
    effects.add_area(area("sphere", vec![[0, 0], [1, 0], [0, 1]]), 0.0);
    let shown = effects.build(&grid(), 10.0);
    let fill: Vec<_> = shown.iter().filter(|vertex| vertex[6] < 0.5).collect();
    assert_eq!(fill.len(), 18, "three tinted squares");
    assert!(fill.iter().all(|vertex| (vertex[1] - 0.55).abs() < 1e-4));
    assert!(
        fill.iter()
            .all(|vertex| vertex[3..6] == damage_colour(Some("fire")))
    );
    assert_eq!(shown.len() - fill.len(), 48 * 6, "a ring of 48 segments");
    assert!(effects.build(&grid(), AREA_MS).is_empty());
}

#[test]
fn cones_lines_and_cubes_have_their_own_outlines() {
    let outline = |shape: &str, squares: Vec<[u16; 2]>| {
        let mut effects = Effects::default();
        effects.add_area(area(shape, squares), 0.0);
        let shown = effects.build(&grid(), 0.0);
        shown.iter().filter(|vertex| vertex[6] > 0.5).count() / 6
    };
    let cone = vec![[1, 0], [1, 1], [2, 0], [2, 1], [2, 2]];
    assert_eq!(outline("cone", cone.clone()), 3, "a triangle");
    assert_eq!(outline("line", vec![[1, 0], [2, 0], [3, 0]]), 4, "a band");
    assert_eq!(outline("cube", vec![[0, 0], [1, 0], [0, 1], [1, 1]]), 8);
    assert_eq!(outline("cone", Vec::new()), 0, "no squares, no direction");
}

#[test]
fn the_inspected_square_is_outlined_until_cleared() {
    let mut effects = Effects::default();
    assert!(effects.set_inspected(Some([2, 3])));
    assert!(!effects.set_inspected(Some([2, 3])), "unchanged");
    assert_eq!(effects.build(&grid(), 0.0).len(), 24);
    assert!(effects.set_inspected(None));
    assert!(effects.build(&grid(), 0.0).is_empty());
}
