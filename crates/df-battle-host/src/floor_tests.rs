use df_battlefield::wire::GridSource;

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
fn a_square_raised_off_the_main_floor_is_blocked() {
    let mut floor: Vec<[f32; 3]> = columns(0.0, 0.0, 24, 12, 0.0)
        .into_iter()
        .filter(|column| {
            !(column[0] > SQUARE_M && column[0] < 2.0 * SQUARE_M && column[2] < SQUARE_M)
        })
        .collect();
    // A crate top over square (1, 0): solid, not floor.
    floor.extend(columns(SQUARE_M, 0.0, 6, 6, 1.0));
    let grid = FloorGrid::from_floor_columns(&floor, COLUMN_M).expect("a floor");
    assert_eq!(grid.dimensions(), (4, 2));
    assert!(!grid.is_open(1, 0));
    assert!(grid.is_open(0, 0) && grid.is_open(2, 0) && grid.is_open(1, 1));
    assert_eq!(grid.open_count(), 7);
    assert_eq!(
        grid.view().origin_m[1],
        0.0,
        "the grid lies on the main floor, not the crate"
    );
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
    assert_eq!(
        FloorGrid::from_floor_columns(&[], COLUMN_M),
        Err(FloorError::NoFloor)
    );
}

#[test]
fn legacy_and_invalid_voxel_metadata_are_refused() {
    let legacy = br#"{"version": "1.0"}"#;
    assert_eq!(
        FloorGrid::from_voxels(legacy, &[]),
        Err(FloorError::LegacyVoxels)
    );
    let unversioned = br#"{"voxelResolution": 0.05}"#;
    assert_eq!(
        FloorGrid::from_voxels(unversioned, &[]),
        Err(FloorError::LegacyVoxels)
    );
    assert_eq!(
        FloorGrid::from_voxels(br#"{"version": "3.0"}"#, &[]),
        Err(FloorError::InvalidVoxelMetadata)
    );
    assert_eq!(
        FloorGrid::from_voxels(b"not json", &[]),
        Err(FloorError::InvalidVoxelMetadata)
    );
    assert_eq!(
        FloorGrid::from_voxels(br#"{"version": "1.1"}"#, &[]),
        Err(FloorError::InvalidVoxelTree)
    );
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
    assert_eq!(
        FloorGrid::flat([f32::NAN, 0.0, 0.0], [1.0, 1.0, 1.0]),
        Err(FloorError::InvalidBounds)
    );
}
