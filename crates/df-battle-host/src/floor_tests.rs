use df_battlefield::wire::GridSource;

use std::sync::Arc;

use crate::floor::{FloorError, FloorGrid};
use crate::limits::SQUARE_M;

/// Voxel columns are 0.25 m wide; six of them span one five-foot square.
const COLUMN_M: f32 = 0.25;

/// Floor columns `[x, top, z]` over `cols` by `rows` columns from (`x0`, `z0`) at height `top`.
fn columns(x0: f32, z0: f32, cols: u16, rows: u16, top: f32) -> Vec<[f32; 3]> {
    (0..rows)
        .flat_map(|row| (0..cols).map(move |col| (col, row)))
        .map(|(col, row)| {
            [
                x0 + (f32::from(col) + 0.5) * COLUMN_M,
                top,
                z0 + (f32::from(row) + 0.5) * COLUMN_M,
            ]
        })
        .collect()
}

#[test]
fn an_open_floor_becomes_a_grid_of_open_squares_at_its_height() {
    // 24 x 12 columns: four squares by two.
    let grid =
        FloorGrid::from_floor_columns(&columns(0.0, 0.0, 24, 12, 0.0), COLUMN_M).expect("a floor");
    assert_eq!(grid.dimensions(), (4, 2));
    assert_eq!(grid.source(), GridSource::Voxels);
    assert_eq!((grid.open_count(), grid.blocked_count()), (8, 0));
    let view = grid.view();
    assert_eq!(view.square_m, SQUARE_M);
    assert_eq!(view.origin_m, [0.0, 0.0, 0.0]);
}

#[test]
fn a_raised_square_keeps_its_own_height_and_a_high_ledge_is_left_out() {
    let mut floor: Vec<[f32; 3]> = columns(0.0, 0.0, 24, 12, 0.0)
        .into_iter()
        .filter(|column| {
            !(column[0] > SQUARE_M && column[0] < 2.0 * SQUARE_M && column[2] < SQUARE_M)
        })
        .collect();
    // A crate top 1 m up over square (1, 0): a climb, part of the battlefield.
    floor.extend(columns(SQUARE_M, 0.0, 6, 6, 1.0));
    // A ledge 4 m up past the east edge: too high to join it.
    floor.extend(columns(4.0 * SQUARE_M, 0.0, 6, 6, 4.0));
    let grid = FloorGrid::from_floor_columns(&floor, COLUMN_M).expect("a floor");
    assert_eq!(grid.dimensions(), (4, 2));
    assert_eq!(grid.floor_height(1, 0), Some(1.0));
    assert_eq!(grid.floor_height(0, 0), Some(0.0));
    assert_eq!(grid.open_count(), 8);
    assert_eq!(grid.height_range(), Some((0.0, 1.0)));
    assert_eq!(grid.level_count(), 2);
    assert_eq!(
        grid.view().origin_m[1],
        0.0,
        "the grid lies on the main floor, not the crate"
    );
}

#[test]
fn a_square_split_between_two_heights_has_no_floor() {
    let mut floor: Vec<[f32; 3]> = columns(0.0, 0.0, 24, 12, 0.0)
        .into_iter()
        .filter(|column| !(column[0] < SQUARE_M && column[2] < SQUARE_M * 0.5))
        .collect();
    floor.extend(columns(0.0, 0.0, 6, 3, 0.8));
    let grid = FloorGrid::from_floor_columns(&floor, COLUMN_M).expect("a floor");
    assert_eq!(grid.floor_height(0, 0), None);
    assert!(!grid.is_open(0, 0));
}

#[test]
fn walls_stand_where_solid_voxels_lie_between_centres_at_body_height() {
    let grid =
        FloorGrid::from_floor_columns(&columns(0.0, 0.0, 24, 12, 0.0), COLUMN_M).expect("a floor");
    // A wall plane at x = 2 squares, 0 to 3 m up, along the whole grid; a low kerb (0.2 m) at
    // x = 1 square, below body height.
    let wall_x = 2.0 * SQUARE_M;
    let kerb_x = SQUARE_M;
    let grid = grid.with_solids(
        Arc::new(move |[x, y, _]: [f32; 3]| {
            ((x - wall_x).abs() < 0.03 && (0.0..3.0).contains(&y))
                || ((x - kerb_x).abs() < 0.03 && y < 0.2)
        }),
        0.05,
    );
    assert!(grid.wall_between((1, 0), (2, 0)));
    assert!(grid.wall_between((2, 0), (1, 0)), "walls read both ways");
    assert!(grid.wall_between((1, 0), (2, 1)), "and diagonally");
    assert!(grid.wall_between((2, 1), (1, 0)));
    assert!(
        !grid.wall_between((0, 0), (1, 0)),
        "a kerb below body height is no wall"
    );
    assert!(!grid.wall_between((2, 0), (3, 0)));
    assert!(!grid.wall_between((1, 0), (1, 1)));
    assert!(
        !grid.wall_between((0, 0), (3, 0)),
        "squares that are not adjacent"
    );
    // (1,0)-(2,0), (1,1)-(2,1), (1,0)-(2,1) and (1,1)-(2,0).
    assert_eq!(grid.wall_count(), 4);
    let view = grid.view();
    assert_eq!(view.walls.len(), 4);
    assert!(view.walls.contains(&[1, 0, 2, 0]) && view.walls.contains(&[2, 0, 1, 1]));
}

#[test]
fn a_wall_counts_body_height_above_the_higher_floor() {
    let mut floor = columns(0.0, 0.0, 6, 6, 0.0);
    floor.extend(columns(SQUARE_M, 0.0, 6, 6, 1.0));
    let grid = FloorGrid::from_floor_columns(&floor, COLUMN_M).expect("a floor");
    // The riser of the step, solid up to the higher floor (1 m): no wall above it.
    let riser_x = SQUARE_M;
    let grid = grid.with_solids(
        Arc::new(move |[x, y, _]: [f32; 3]| (x - riser_x).abs() < 0.03 && y < 1.0),
        0.05,
    );
    assert!(!grid.wall_between((0, 0), (1, 0)));
}

#[test]
fn a_separate_patch_of_floor_is_left_out_of_the_battlefield() {
    let mut floor = columns(0.0, 0.0, 24, 12, 0.0);
    floor.extend(columns(20.0, 0.0, 6, 6, 0.0));
    let grid = FloorGrid::from_floor_columns(&floor, COLUMN_M).expect("a floor");
    assert_eq!(grid.dimensions(), (4, 2));
    assert_eq!(grid.open_count(), 8);
}

#[test]
fn no_floor_columns_is_no_floor() {
    assert!(matches!(
        FloorGrid::from_floor_columns(&[], COLUMN_M),
        Err(FloorError::NoFloor)
    ));
}

#[test]
fn legacy_and_invalid_voxel_metadata_are_refused() {
    let legacy = br#"{"version": "1.0"}"#;
    assert!(matches!(
        FloorGrid::from_voxels(legacy, &[]),
        Err(FloorError::LegacyVoxels)
    ));
    let unversioned = br#"{"voxelResolution": 0.05}"#;
    assert!(matches!(
        FloorGrid::from_voxels(unversioned, &[]),
        Err(FloorError::LegacyVoxels)
    ));
    assert!(matches!(
        FloorGrid::from_voxels(br#"{"version": "3.0"}"#, &[]),
        Err(FloorError::InvalidVoxelMetadata)
    ));
    assert!(matches!(
        FloorGrid::from_voxels(b"not json", &[]),
        Err(FloorError::InvalidVoxelMetadata)
    ));
    assert!(matches!(
        FloorGrid::from_voxels(br#"{"version": "1.1"}"#, &[]),
        Err(FloorError::InvalidVoxelTree)
    ));
}

#[test]
fn a_flat_grid_is_centred_on_the_level_and_bounded() {
    let grid = FloorGrid::flat([-3.0, -1.0, -3.0], [3.0, 4.0, 3.0]).expect("finite");
    assert_eq!(grid.dimensions(), (4, 4));
    assert_eq!(grid.source(), GridSource::Flat);
    let origin = grid.view().origin_m;
    assert!((origin[0] + 2.0 * SQUARE_M).abs() < 1e-5 && origin[1] == -1.0);
    let huge = FloorGrid::flat([-1000.0, 0.0, 0.0], [1000.0, 1.0, 1.0]).expect("finite");
    assert_eq!(huge.dimensions().0, crate::limits::MAXIMUM_SIDE_SQUARES);
    assert!(matches!(
        FloorGrid::flat([f32::NAN, 0.0, 0.0], [1.0, 1.0, 1.0]),
        Err(FloorError::InvalidBounds)
    ));
}
