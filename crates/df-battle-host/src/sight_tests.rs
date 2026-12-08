use df_battle_script::{BattleGrid, Cover};

use crate::floor::FloorGrid;
use crate::limits::SQUARE_M;

/// A floor drawn as rows of `.` (open) and `#` (no floor), six voxel columns to a square.
fn floor(map: &[&str]) -> FloorGrid {
    let column_m = SQUARE_M / 6.0;
    let mut columns = Vec::new();
    for (row, line) in map.iter().enumerate() {
        for (col, square) in line.chars().enumerate() {
            if square != '.' {
                continue;
            }
            for step in 0..36 {
                let x = (col * 6 + step % 6) as f32 + 0.5;
                let z = (row * 6 + step / 6) as f32 + 0.5;
                columns.push([x * column_m, 0.0, z * column_m]);
            }
        }
    }
    let grid = FloorGrid::from_floor_columns(&columns, column_m).expect("a floor");
    assert_eq!(
        grid.dimensions(),
        (map[0].len() as u16, map.len() as u16),
        "the map's edge rows and columns must have open floor"
    );
    grid
}

#[test]
fn the_grid_answers_size_and_open_squares() {
    let grid = floor(&[".....", ".#...", "....."]);
    assert_eq!(BattleGrid::size(&grid), (5, 3));
    assert!(BattleGrid::open(&grid, 0, 0));
    assert!(!BattleGrid::open(&grid, 1, 1));
    assert!(!BattleGrid::open(&grid, 5, 0));
}

#[test]
fn a_pillar_on_the_line_stops_sight_but_its_edges_leave_partial_cover() {
    let grid = floor(&[".....", "..#..", "....."]);
    assert!(!grid.line_of_sight((0, 1), (4, 1)));
    assert_eq!(grid.cover((0, 1), (4, 1)), Cover::Half);
    // Past it, the view is clear.
    assert!(grid.line_of_sight((0, 0), (4, 0)));
    assert_eq!(grid.cover((0, 0), (4, 0)), Cover::None);
}

#[test]
fn a_wall_between_two_creatures_is_total_cover() {
    let grid = floor(&[
        ".....", "..#..", "..#..", "..#..", "..#..", "..#..", ".....",
    ]);
    assert!(!grid.line_of_sight((1, 3), (3, 3)));
    assert_eq!(grid.cover((1, 3), (3, 3)), Cover::Total);
}

#[test]
fn a_blocked_square_beside_the_line_gives_partial_cover() {
    // A wall square in front of the target's upper half from an attacker to its left.
    let grid = floor(&["......", "....#.", "......"]);
    let cover = grid.cover((0, 2), (5, 1));
    assert!(
        matches!(cover, Cover::Half | Cover::ThreeQuarters),
        "{cover:?}"
    );
}

#[test]
fn neighbours_and_the_same_square_have_no_cover() {
    let grid = floor(&["...", ".#.", "..."]);
    assert_eq!(grid.cover((0, 0), (1, 0)), Cover::None);
    assert_eq!(grid.cover((0, 0), (0, 0)), Cover::None);
    assert!(grid.line_of_sight((0, 0), (1, 0)));
    // Corner to corner past the blocked centre square: the centre line crosses it.
    assert!(!grid.line_of_sight((0, 0), (2, 2)));
}
