use df_battle_script::{BattleGrid, Cover};

use crate::floor::{FloorGrid, GridFit};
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
    let grid =
        FloorGrid::from_floor_columns(&columns, column_m, &GridFit::default()).expect("a floor");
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

/// A flat open floor `cols` squares by one row with `solid` as its voxels.
pub(crate) fn voxel_floor(
    cols: usize,
    solid: impl Fn([f32; 3]) -> bool + Send + Sync + 'static,
) -> FloorGrid {
    let column_m = SQUARE_M / 6.0;
    let columns: Vec<[f32; 3]> = (0..cols * 6 * 6)
        .map(|step| {
            let (x, z) = (
                (step % (cols * 6)) as f32 + 0.5,
                (step / (cols * 6)) as f32 + 0.5,
            );
            [x * column_m, 0.0, z * column_m]
        })
        .collect();
    FloorGrid::from_floor_columns(&columns, column_m, &GridFit::default())
        .expect("a floor")
        .with_solids(std::sync::Arc::new(solid), 0.05)
}

#[test]
fn a_wall_in_the_voxels_blocks_sight_and_gives_total_cover() {
    let wall_x = 2.5 * SQUARE_M;
    let grid = voxel_floor(6, move |[x, y, _]| (x - wall_x).abs() < 0.06 && y < 3.0);
    assert!(!grid.line_of_sight((0, 0), (5, 0)));
    assert_eq!(grid.cover((0, 0), (5, 0)), Cover::Total);
    assert!(
        grid.line_of_sight((0, 0), (1, 0)),
        "nothing between neighbours"
    );
    assert_eq!(grid.cover((3, 0), (5, 0)), Cover::None);
}

#[test]
fn a_low_wall_is_seen_over_by_standing_eyes_but_hides_a_low_target() {
    let wall_x = 2.5 * SQUARE_M;
    let grid = voxel_floor(6, move |[x, y, _]| (x - wall_x).abs() < 0.06 && y < 1.0);
    assert!(grid.sight3d((0, 0), 1.5, (5, 0), 1.5));
    assert_eq!(grid.cover3d((0, 0), 1.5, (5, 0), 1.5), Cover::None);
    assert!(
        !grid.sight3d((0, 0), 0.5, (5, 0), 0.4),
        "a crouching pair cannot see over"
    );
    assert_eq!(grid.cover3d((0, 0), 0.6, (5, 0), 0.4), Cover::Total);
}

#[test]
fn a_pillar_in_the_voxels_gives_partial_cover() {
    // A pillar a third of a square wide on the line between the two squares' centres.
    let (pillar_x, pillar_z) = (2.5 * SQUARE_M, 0.5 * SQUARE_M);
    let grid = voxel_floor(6, move |[x, y, z]| {
        (x - pillar_x).abs() < SQUARE_M / 6.0 && (z - pillar_z).abs() < SQUARE_M / 6.0 && y < 3.0
    });
    assert!(!grid.line_of_sight((0, 0), (5, 0)));
    let cover = grid.cover((0, 0), (5, 0));
    assert!(
        matches!(cover, Cover::Half | Cover::ThreeQuarters),
        "a pillar hides part of the target: {cover:?}"
    );
}

#[test]
fn ray_blocked_handles_extreme_and_non_finite_heights_without_hanging() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use crate::sight::MAX_RAY_SAMPLES;

    let calls = Arc::new(AtomicU32::new(0));
    let counter = Arc::clone(&calls);
    let grid = voxel_floor(6, move |_| {
        counter.fetch_add(1, Ordering::Relaxed);
        false
    });
    // Reset counter after wall discovery during `with_solids`.
    calls.store(0, Ordering::Relaxed);

    // Non-finite coordinates return false immediately with zero voxel queries.
    assert!(!grid.ray_blocked([0.5, f32::INFINITY, 0.5], [5.0, 1.5, 0.5], (0, 0), (5, 0)));
    assert!(!grid.ray_blocked(
        [0.5, 1.5, 0.5],
        [5.0, f32::NEG_INFINITY, 0.5],
        (0, 0),
        (5, 0)
    ));
    assert!(!grid.ray_blocked([0.5, f32::NAN, 0.5], [5.0, 1.5, 0.5], (0, 0), (5, 0)));
    assert!(grid.sight3d((0, 0), f32::INFINITY, (5, 0), 1.5));
    assert_eq!(
        grid.cover3d((0, 0), f32::INFINITY, (5, 0), 1.5),
        Cover::None
    );
    assert_eq!(calls.load(Ordering::Relaxed), 0);

    // Disjoint extreme heights (1e10) are clipped out by the voxel AABB with zero queries.
    assert!(!grid.ray_blocked([0.5, 1e10, 0.5], [5.0, 1e10, 0.5], (0, 0), (5, 0)));
    assert!(grid.sight3d((0, 0), 1e10, (5, 0), 1e10));
    assert_eq!(grid.cover3d((0, 0), 1e10, (5, 0), 1e10), Cover::None);
    assert_eq!(calls.load(Ordering::Relaxed), 0);

    // A ray starting inside the grid and shooting to 1e10 height is clipped to the AABB and
    // strictly bounded by MAX_RAY_SAMPLES.
    assert!(!grid.ray_blocked([0.5, 1.0, 0.5], [5.0, 1e10, 0.5], (0, 0), (5, 0)));
    let evaluated = calls.load(Ordering::Relaxed);
    assert!(
        evaluated <= MAX_RAY_SAMPLES,
        "ray march exceeded MAX_RAY_SAMPLES: {evaluated}"
    );
    assert!(grid.sight3d((0, 0), 1.0, (5, 0), 1e10));
}
