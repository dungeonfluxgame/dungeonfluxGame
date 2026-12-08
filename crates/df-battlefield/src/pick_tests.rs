use crate::pick::square_under;
use crate::wire::{GridSource, GridView};

/// A 4 by 3 grid of 1 m squares at height 0, with square (2, 1) raised 2 m.
fn grid() -> GridView {
    let mut heights = vec![Some(0.0); 12];
    heights[6] = Some(2.0);
    heights[3] = None;
    GridView {
        cols: 4,
        rows: 3,
        square_m: 1.0,
        origin_m: [0.0, 0.0, 0.0],
        heights,
        walls: Vec::new(),
        source: GridSource::Flat,
        drape_cm: Vec::new(),
    }
}

/// Straight down from above: the screen is the floor plan, 10 pixels a metre.
fn from_above(point: [f32; 3]) -> Option<[f32; 2]> {
    Some([point[0] * 10.0, point[2] * 10.0])
}

#[test]
fn the_square_under_a_screen_point_is_found_on_the_floor_plan() {
    let eye = [2.0, 20.0, 1.5];
    assert_eq!(
        square_under(&grid(), [5.0, 5.0], eye, from_above),
        Some([0, 0])
    );
    assert_eq!(
        square_under(&grid(), [15.0, 25.0], eye, from_above),
        Some([1, 2])
    );
    assert_eq!(
        square_under(&grid(), [25.0, 15.0], eye, from_above),
        Some([2, 1])
    );
    assert_eq!(
        square_under(&grid(), [35.0, 5.0], eye, from_above),
        None,
        "a square without floor is not picked"
    );
    assert_eq!(square_under(&grid(), [55.0, 5.0], eye, from_above), None);
    assert_eq!(square_under(&grid(), [5.0, 5.0], eye, |_| None), None);
}

#[test]
fn of_overlapping_squares_the_one_nearest_the_eye_is_picked() {
    // Looking along +z from low down: the raised square (2, 1) hides square (2, 2) behind it.
    let squashed = |point: [f32; 3]| Some([point[0] * 10.0, 10.0 - point[1] * 2.0]);
    let eye = [2.5, 3.0, -5.0];
    assert_eq!(
        square_under(&grid(), [25.0, 6.0], eye, squashed),
        Some([2, 1])
    );
}
