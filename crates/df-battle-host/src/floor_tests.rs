use std::sync::Arc;

use df_battlefield::wire::GridSource;

use crate::floor::{FloorError, FloorGrid, GridFit};
use crate::limits::SQUARE_M;
use crate::scene::grid_fit_for;

/// Voxel columns are 0.25 m wide; six of them span one five-foot square.
const COLUMN_M: f32 = 0.25;
/// The default fit: the battlefield's size and place found from the floor.
const FIT: GridFit = GridFit {
    cols: None,
    rows: None,
    centre_m: None,
};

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
    let grid = FloorGrid::from_floor_columns(&columns(0.0, 0.0, 24, 12, 0.0), COLUMN_M, &FIT)
        .expect("a floor");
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
    let grid = FloorGrid::from_floor_columns(&floor, COLUMN_M, &FIT).expect("a floor");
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
    let grid = FloorGrid::from_floor_columns(&floor, COLUMN_M, &FIT).expect("a floor");
    assert_eq!(grid.floor_height(0, 0), None);
    assert!(!grid.is_open(0, 0));
}

#[test]
fn walls_stand_where_solid_voxels_lie_between_centres_at_body_height() {
    let grid = FloorGrid::from_floor_columns(&columns(0.0, 0.0, 24, 12, 0.0), COLUMN_M, &FIT)
        .expect("a floor");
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
    let grid = FloorGrid::from_floor_columns(&floor, COLUMN_M, &FIT).expect("a floor");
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
    let grid = FloorGrid::from_floor_columns(&floor, COLUMN_M, &FIT).expect("a floor");
    assert_eq!(grid.dimensions(), (4, 2));
    assert_eq!(grid.open_count(), 8);
}

#[test]
fn no_floor_columns_is_no_floor() {
    assert!(matches!(
        FloorGrid::from_floor_columns(&[], COLUMN_M, &FIT),
        Err(FloorError::NoFloor)
    ));
}

#[test]
fn legacy_and_invalid_voxel_metadata_are_refused() {
    let legacy = br#"{"version": "1.0"}"#;
    assert!(matches!(
        FloorGrid::from_voxels(legacy, &[], &FIT),
        Err(FloorError::LegacyVoxels)
    ));
    let unversioned = br#"{"voxelResolution": 0.05}"#;
    assert!(matches!(
        FloorGrid::from_voxels(unversioned, &[], &FIT),
        Err(FloorError::LegacyVoxels)
    ));
    assert!(matches!(
        FloorGrid::from_voxels(br#"{"version": "3.0"}"#, &[], &FIT),
        Err(FloorError::InvalidVoxelMetadata)
    ));
    assert!(matches!(
        FloorGrid::from_voxels(b"not json", &[], &FIT),
        Err(FloorError::InvalidVoxelMetadata)
    ));
    assert!(matches!(
        FloorGrid::from_voxels(br#"{"version": "1.1"}"#, &[], &FIT),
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

/// Floor columns over `cols` by `rows` columns from the origin, each at `top(x, z)` metres.
fn shaped(cols: u16, rows: u16, top: impl Fn(f32, f32) -> f32) -> Vec<[f32; 3]> {
    columns(0.0, 0.0, cols, rows, 0.0)
        .into_iter()
        .map(|[x, _, z]| [x, top(x, z), z])
        .collect()
}

#[test]
fn the_battlefield_is_laid_where_the_floor_has_structure() {
    // A meadow 60 by 60 squares; a ruin of 1 m blocks in a checker over 8 by 8 squares around
    // (45 m, 30 m).
    let ruin = |x: f32, z: f32| {
        let (col, row) = ((x / SQUARE_M) as i32, (z / SQUARE_M) as i32);
        let inside = (x - 45.0).abs() < 6.0 && (z - 30.0).abs() < 6.0;
        if inside && (col + row) % 2 == 0 {
            1.0
        } else {
            0.0
        }
    };
    let grid =
        FloorGrid::from_floor_columns(&shaped(366, 366, ruin), COLUMN_M, &FIT).expect("a floor");
    let (cols, rows) = grid.dimensions();
    assert!(cols <= 24 && rows <= 24, "{cols} x {rows}");
    let origin = grid.view().origin_m;
    let centre = [
        origin[0] + f32::from(cols) * SQUARE_M * 0.5,
        origin[2] + f32::from(rows) * SQUARE_M * 0.5,
    ];
    assert!(
        (centre[0] - 45.0).abs() < 6.0 && (centre[1] - 30.0).abs() < 6.0,
        "the battlefield is on the ruin: centre {centre:?}"
    );
    assert_eq!(grid.level_count(), 2, "the blocks are part of it");
}

#[test]
fn a_scene_pins_the_battlefield_size_and_centre() {
    let fit = GridFit {
        cols: Some(10),
        rows: Some(12),
        centre_m: Some([20.0, 25.0]),
    };
    let grid = FloorGrid::from_floor_columns(&shaped(244, 244, |_, _| 0.0), COLUMN_M, &fit)
        .expect("a floor");
    assert_eq!(grid.dimensions(), (10, 12));
    let origin = grid.view().origin_m;
    assert!(
        (origin[0] + 5.0 * SQUARE_M - 20.0).abs() <= SQUARE_M,
        "{origin:?}"
    );
    assert!(
        (origin[2] + 6.0 * SQUARE_M - 25.0).abs() <= SQUARE_M,
        "{origin:?}"
    );
    let wide = GridFit {
        cols: Some(500),
        rows: None,
        centre_m: None,
    };
    let grid = FloorGrid::from_floor_columns(&shaped(24, 12, |_, _| 0.0), COLUMN_M, &wide)
        .expect("a floor");
    assert_eq!(grid.dimensions(), (4, 2), "no larger than the floor");
}

#[test]
fn the_squares_line_up_with_a_step_across_the_floor() {
    // A 1 m step 7 m along X, and four by two squares fitted over it: unshifted, the squares
    // over it would hold both floors.
    let floor = shaped(56, 24, |x, _| if x < 7.0 { 0.0 } else { 1.0 });
    let fit = GridFit {
        cols: Some(4),
        rows: Some(2),
        centre_m: Some([7.0, 3.0]),
    };
    let grid = FloorGrid::from_floor_columns(&floor, COLUMN_M, &fit).expect("a floor");
    let (cols, rows) = grid.dimensions();
    assert_eq!(grid.open_count(), usize::from(cols) * usize::from(rows));
    let origin = grid.view().origin_m;
    let edge = (7.0 - origin[0]) / SQUARE_M;
    assert!(
        (edge - edge.round()).abs() * SQUARE_M <= COLUMN_M,
        "the step lies on a square edge: {edge} squares in"
    );
}

#[test]
fn each_square_drapes_over_its_slope() {
    // A slope rising 0.2 m per metre along X.
    let grid = FloorGrid::from_floor_columns(&shaped(24, 12, |x, _| 0.2 * x), COLUMN_M, &FIT)
        .expect("a floor");
    let mut view = grid.view();
    view.drape_cm = grid.drape_cm();
    let (west, east) = (
        view.surface_m(1, 0, 0, 1).expect("open"),
        view.surface_m(1, 0, 3, 1).expect("open"),
    );
    let rise = east - west;
    assert!(
        (rise - 0.2 * SQUARE_M).abs() < 0.08,
        "the drape follows the slope across the square: {rise}"
    );
    let floor = view.height_m(1, 0).expect("open");
    assert!(west < floor && floor < east);
    assert_eq!(
        view.surface_m(1, 0, 3, 1),
        view.surface_m(2, 0, 0, 1),
        "neighbours on one slope meet"
    );
    let flat = FloorGrid::flat([0.0; 3], [3.0, 1.0, 3.0]).expect("finite");
    assert!(flat.drape_cm().is_empty());
}

/// The demo church (level `34eb266d`) as its scene manifest fits it, when the levels folder
/// (`DF_BATTLE_LEVELS_DIR`, as `development/battle.sh` sets it) holds it; skipped otherwise.
#[test]
fn the_church_battlefield_is_its_ruin_draped_over_the_ground() {
    let Some(levels) = std::env::var_os("DF_BATTLE_LEVELS_DIR") else {
        eprintln!("skipped: DF_BATTLE_LEVELS_DIR is not set");
        return;
    };
    let level = std::path::Path::new(&levels).join("34eb266d");
    let (Ok(json), Ok(bin)) = (
        std::fs::read(level.join("scene.voxel.json")),
        std::fs::read(level.join("scene.voxel.bin")),
    ) else {
        eprintln!("skipped: the levels folder has no church voxels");
        return;
    };
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle");
    let (fit, problems) = grid_fit_for(&assets, "34eb266d");
    assert!(problems.is_empty(), "{problems:?}");
    assert!(
        fit.centre_m.is_some(),
        "the church scene pins its battlefield"
    );
    let grid = FloorGrid::from_voxels(&json, &bin, &fit).expect("the church's floor");
    let (cols, rows) = grid.dimensions();
    assert!(
        (8..=24).contains(&cols) && (8..=24).contains(&rows),
        "{cols} x {rows}"
    );
    // The ruin's walled rooms round the tree (world x -2 to 13 m, z 0 to 16 m), where the scan
    // is sharpest, not the soft sunken floor south of them nor the meadow round them.
    let origin = grid.view().origin_m;
    let centre = [
        origin[0] + f32::from(cols) * SQUARE_M * 0.5,
        origin[2] + f32::from(rows) * SQUARE_M * 0.5,
    ];
    assert!(
        (-2.0..13.0).contains(&centre[0]) && (0.0..16.0).contains(&centre[1]),
        "on the ruin: {centre:?}"
    );
    let (lowest, highest) = grid.height_range().expect("floors");
    assert!(highest - lowest < 2.5, "{lowest} to {highest}");
    assert!(grid.open_count() >= 60, "{} open", grid.open_count());
    assert!(
        grid.level_count() >= 2,
        "rubble and steps make more than one level"
    );
    let drape = grid.drape_cm();
    let uneven = drape.iter().filter(|offset| offset.abs() >= 10).count();
    assert!(
        uneven * 20 >= grid.open_count() * 16,
        "a twentieth of the drape points lie 10 cm or more off their floor: {uneven}"
    );
}

#[test]
fn the_rise_that_joins_squares_is_the_rules_highest_climb() {
    let movement = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/battle/data/movement.lua"),
    )
    .expect("the movement data");
    let climb_max_m: f32 = movement
        .lines()
        .find_map(|line| line.trim().strip_prefix("climb_max_m = "))
        .and_then(|rest| rest.split(',').next())
        .and_then(|number| number.trim().parse().ok())
        .expect("data/movement.lua names climb_max_m");
    assert_eq!(
        crate::limits::LINKED_RISE_M,
        climb_max_m,
        "the battlefield's extent joins the squares a creature climbs between"
    );
}

/// A level's opaque splats (at least a quarter opaque) in world space, as their centre and their
/// largest axis in metres: the finest level of detail of a streamed level. World space is the
/// scan turned half a turn about Z (the catalog's `rotate_z_180`, true for every level here).
fn level_splats(level: &std::path::Path) -> Vec<([f32; 3], f32)> {
    let bundles: Vec<std::path::PathBuf> = if level.join("meta.json").exists() {
        vec![level.to_path_buf()]
    } else {
        std::fs::read_dir(level)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("0_"))
            .map(|entry| entry.path())
            .collect()
    };
    let mut splats = Vec::new();
    for folder in bundles {
        let bundle = countersplat_assets::sog::load_dir(&folder).expect("the level's splats");
        let (scales, sh0) = (
            &bundle.textures["scales"].rgba,
            &bundle.textures["sh0"].rgba,
        );
        let codebook = &bundle.meta.scales_codebook;
        for (index, centre) in countersplat_assets::sog::centres(&bundle)
            .into_iter()
            .enumerate()
        {
            if sh0[index * 4 + 3] < 64 {
                continue;
            }
            let largest = (0..3)
                .map(|axis| codebook[usize::from(scales[index * 4 + axis])].exp())
                .fold(0.0_f32, f32::max);
            splats.push(([-centre[0], -centre[1], centre[2]], largest));
        }
    }
    splats
}

/// A splat is small, so its square reads sharp, when its largest axis is under this, in metres.
const SHARP_SPLAT_M: f32 = 0.03;

/// The sharpness of each open square of `grid`: its small opaque splats (`SHARP_SPLAT_M`) per
/// square metre from 0.5 m under its floor to 3 m over it, where the camera looks.
fn square_sharpness(grid: &FloorGrid, splats: &[([f32; 3], f32)]) -> Vec<((u16, u16), f32)> {
    let view = grid.view();
    let (cols, rows) = grid.dimensions();
    let mut counts = vec![0_u32; usize::from(cols) * usize::from(rows)];
    for (centre, largest) in splats {
        if *largest >= SHARP_SPLAT_M {
            continue;
        }
        let col = ((centre[0] - view.origin_m[0]) / SQUARE_M).floor();
        let row = ((centre[2] - view.origin_m[2]) / SQUARE_M).floor();
        if !(0.0..f32::from(cols)).contains(&col) || !(0.0..f32::from(rows)).contains(&row) {
            continue;
        }
        let (col, row) = (col as u16, row as u16);
        let Some(floor) = grid.floor_height(col, row) else {
            continue;
        };
        if (floor - 0.5..floor + 3.0).contains(&centre[1]) {
            counts[usize::from(row) * usize::from(cols) + usize::from(col)] += 1;
        }
    }
    grid.open_squares()
        .into_iter()
        .map(|(col, row)| {
            let count = counts[usize::from(row) * usize::from(cols) + usize::from(col)];
            ((col, row), count as f32 / (SQUARE_M * SQUARE_M))
        })
        .collect()
}

/// The clear height in metres over the floor at world column (`x`, `z`) of `octree`: from the
/// top of the highest solid run ending at or under `floor_under_m` to the next solid above it.
fn clear_height_m(
    octree: &countersplat_assets::svo::Octree,
    [x, z]: [f32; 2],
    floor_under_m: f32,
) -> Option<f32> {
    let meta = &octree.meta;
    let cell_m = meta.resolution;
    let cell = |value: f32, axis: usize| ((value - meta.grid_min[axis]) / cell_m).floor() as i32;
    let (column, row) = (cell(x, 0), cell(z, 2));
    let top = countersplat_assets::svo::grid_cells(meta)[1] as i32;
    let height = |y: i32| meta.grid_min[1] + y as f32 * cell_m;
    let solid = |y: i32| octree.is_solid([column, y, row]);
    let floor = (0..top)
        .filter(|&y| solid(y) && !solid(y + 1) && height(y + 1) <= floor_under_m)
        .map(|y| height(y + 1))
        .reduce(f32::max)?;
    let lintel = (cell(floor, 1)..top).find(|&y| solid(y) && height(y) > floor + 0.3)?;
    Some(height(lintel) - floor)
}

/// The scans are metric: a doorway measured in each level's collision voxels is a door's
/// height (planning/battle-models.md, "Scale"). The church ruin and the ghost town keep no
/// standing doorway in their scans. Skipped without the levels folder.
#[test]
fn every_scanned_doorway_is_a_door_s_height() {
    let Some(levels) = std::env::var_os("DF_BATTLE_LEVELS_DIR") else {
        eprintln!("skipped: DF_BATTLE_LEVELS_DIR is not set");
        return;
    };
    for (level, at, floor_under_m, door) in [
        // The barn's partition door, its header over the floor.
        ("58d333ae", [0.2, -1.0], 0.3, 1.9..=2.4),
        // A door between two rooms of El Romeral.
        ("b0ff3cb9", [11.7, 0.0], 0.3, 1.9..=2.4),
        // The office lobby's entrance, a commercial door a little taller.
        ("942c5f7e", [-13.05, 13.2], 4.0, 2.3..=2.8),
    ] {
        let folder = std::path::Path::new(&levels).join(level);
        let Ok(octree) = countersplat_assets::svo::Octree::load(&folder) else {
            eprintln!("skipped: the levels folder has no voxels for {level}");
            continue;
        };
        let clear = clear_height_m(&octree, at, floor_under_m).expect("a floor and a lintel");
        assert!(door.contains(&clear), "{level} at {at:?}: {clear} m clear");
    }
}

/// A square reads sharp with at least this many small opaque splats a square metre (the soft
/// edge of a scan has tens; its well-covered middle has thousands).
const SHARP_SQUARE_PER_M2: f32 = 200.0;
/// A battlefield stands where its scan is sharp when this share of its open squares, in
/// percent, are.
const SHARP_FIELD_PERCENT: usize = 90;

/// Every level's battlefield, as its scene manifest fits it, stands where its scan is sharp, so
/// the fight is not filmed among smeared splats. Skipped without the levels folder.
#[test]
fn every_level_s_battlefield_stands_where_its_scan_is_sharp() {
    let Some(levels) = std::env::var_os("DF_BATTLE_LEVELS_DIR") else {
        eprintln!("skipped: DF_BATTLE_LEVELS_DIR is not set");
        return;
    };
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle");
    let mut folders: Vec<std::path::PathBuf> = std::fs::read_dir(&levels)
        .expect("the levels folder")
        .flatten()
        .map(|entry| entry.path())
        .filter(|folder| folder.join("scene.voxel.json").is_file())
        .collect();
    folders.sort();
    for folder in folders {
        let level = folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (fit, problems) = grid_fit_for(&assets, &level);
        assert!(problems.is_empty(), "{problems:?}");
        let (Ok(json), Ok(bin)) = (
            std::fs::read(folder.join("scene.voxel.json")),
            std::fs::read(folder.join("scene.voxel.bin")),
        ) else {
            continue;
        };
        let grid = FloorGrid::from_voxels(&json, &bin, &fit).expect("the level's floor");
        let squares = square_sharpness(&grid, &level_splats(&folder));
        let sharp = squares
            .iter()
            .filter(|(_, score)| *score >= SHARP_SQUARE_PER_M2)
            .count();
        assert!(
            sharp * 100 >= squares.len() * SHARP_FIELD_PERCENT,
            "{level}: {sharp} of {} open squares are sharp",
            squares.len()
        );
    }
}
