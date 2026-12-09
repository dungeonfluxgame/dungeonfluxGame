//! The battle grid as the scripts see it through `host.grid`: one square is 5 ft, columns and rows
//! count from 0 at the top-left, and anything outside `size()` is not open.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// One square of the battle grid, as `(col, row)`.
pub type GridSquare = (u16, u16);

/// How much a target is covered from an attacker (SRD 5.2.1, "Cover").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cover {
    None,
    Half,
    ThreeQuarters,
    Total,
}

impl Cover {
    pub const ALL: [Cover; 4] = [Cover::None, Cover::Half, Cover::ThreeQuarters, Cover::Total];

    /// The serde name, which is also what `host.grid.cover` returns to Lua.
    pub fn key(self) -> &'static str {
        match self {
            Cover::None => "none",
            Cover::Half => "half",
            Cover::ThreeQuarters => "three_quarters",
            Cover::Total => "total",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Cover::ALL.into_iter().find(|cover| cover.key() == key)
    }
}

/// The floor the battle is fought on, answered by the host (`df-battle-host` over its floor grid;
/// [`FlatGrid`] in tests). The runtime holds it as `Arc<dyn BattleGrid>` and calls it from its
/// owner thread. Squares passed to every method are inside `size()`; the runtime answers squares
/// outside it itself (not open, no floor, a wall, total cover, no line of sight).
pub trait BattleGrid: Send + Sync {
    /// Columns and rows.
    fn size(&self) -> (u16, u16);
    /// Whether a creature may stand on the square; false outside the grid.
    fn open(&self, col: u16, row: u16) -> bool;
    /// The cover a creature on `to` has against an attack from `from`.
    fn cover(&self, from: GridSquare, to: GridSquare) -> Cover;
    /// Whether a creature on `from` can see `to`.
    fn line_of_sight(&self, from: GridSquare, to: GridSquare) -> bool;
    /// The square's floor height in metres, or `None` when it has no floor.
    fn height(&self, col: u16, row: u16) -> Option<f32>;
    /// Whether solid voxels stand between the centres of two adjacent squares (orthogonal or
    /// diagonal) at body height, 0.3 m to 1.8 m above the higher floor. Squares that are not
    /// adjacent may answer false; the rules only ask about neighbours.
    fn wall(&self, from: GridSquare, to: GridSquare) -> bool;
    /// The cover a target `to_h` metres above its square's floor has against an attacker whose
    /// eyes are `from_h` metres above its own floor. Falls back to the 2D [`BattleGrid::cover`].
    fn cover3d(&self, from: GridSquare, _from_h: f32, to: GridSquare, _to_h: f32) -> Cover {
        self.cover(from, to)
    }
    /// Whether eyes `from_h` metres above `from`'s floor see a point `to_h` metres above `to`'s
    /// floor. Falls back to the 2D [`BattleGrid::line_of_sight`].
    fn sight3d(&self, from: GridSquare, _from_h: f32, to: GridSquare, _to_h: f32) -> bool {
        self.line_of_sight(from, to)
    }
}

/// Above the higher floor, a wall between two squares stands up to this height (the body-height
/// band of `BattleGrid::wall`).
const WALL_TOP_M: f32 = 1.8;
/// Points sampled along a sight line per square it crosses.
const SIGHT_SAMPLES_PER_SQUARE: u32 = 8;

/// An open rectangle at height 0 with no cover and clear sight everywhere: the grid of the Lua
/// tests. The builders set a square's height, take away its floor, or put a wall between two
/// squares.
#[derive(Debug, Clone, PartialEq)]
pub struct FlatGrid {
    cols: u16,
    rows: u16,
    heights: BTreeMap<GridSquare, Option<f32>>,
    walls: BTreeSet<(GridSquare, GridSquare)>,
}

impl FlatGrid {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols,
            rows,
            heights: BTreeMap::new(),
            walls: BTreeSet::new(),
        }
    }

    /// The square's floor is `height_m` metres up.
    pub fn with_height(mut self, col: u16, row: u16, height_m: f32) -> Self {
        self.heights.insert((col, row), Some(height_m));
        self
    }

    /// The square has no floor, so it is not open.
    pub fn without_floor(mut self, col: u16, row: u16) -> Self {
        self.heights.insert((col, row), None);
        self
    }

    /// A wall between two squares, both ways.
    pub fn with_wall(mut self, from: GridSquare, to: GridSquare) -> Self {
        self.walls.insert((from.min(to), from.max(to)));
        self
    }
}

impl BattleGrid for FlatGrid {
    fn size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    fn open(&self, col: u16, row: u16) -> bool {
        col < self.cols && row < self.rows && self.height(col, row).is_some()
    }

    fn cover(&self, _from: GridSquare, _to: GridSquare) -> Cover {
        Cover::None
    }

    fn line_of_sight(&self, _from: GridSquare, _to: GridSquare) -> bool {
        true
    }

    fn height(&self, col: u16, row: u16) -> Option<f32> {
        self.heights.get(&(col, row)).copied().unwrap_or(Some(0.0))
    }

    fn wall(&self, from: GridSquare, to: GridSquare) -> bool {
        self.walls.contains(&(from.min(to), from.max(to)))
    }

    /// Total behind anything that blocks the sight line, else none.
    fn cover3d(&self, from: GridSquare, from_h: f32, to: GridSquare, to_h: f32) -> Cover {
        if self.sight3d(from, from_h, to, to_h) {
            Cover::None
        } else {
            Cover::Total
        }
    }

    /// The straight line between the two points, sampled across the squares it passes: a floor
    /// above the line or a wall below its top between two squares in a row blocks it.
    fn sight3d(&self, from: GridSquare, from_h: f32, to: GridSquare, to_h: f32) -> bool {
        let floor = |square: GridSquare| self.height(square.0, square.1);
        let start_m = floor(from).unwrap_or(0.0) + from_h;
        let end_m = floor(to).unwrap_or(0.0) + to_h;
        let (from_x, from_y) = (f32::from(from.0), f32::from(from.1));
        let (step_x, step_y) = (f32::from(to.0) - from_x, f32::from(to.1) - from_y);
        let samples = u32::from(from.0.abs_diff(to.0).max(from.1.abs_diff(to.1)))
            .max(1)
            .saturating_mul(SIGHT_SAMPLES_PER_SQUARE);
        let mut previous = from;
        for sample in 1..=samples {
            let share = sample as f32 / samples as f32;
            // Rounding a point between two square centres picks the square it lies in; both
            // centres are u16 columns and rows, so the rounded value is one too.
            let square = (
                (from_x + step_x * share).round() as u16,
                (from_y + step_y * share).round() as u16,
            );
            let line_m = start_m + (end_m - start_m) * share;
            if square != previous {
                let higher_floor_m = floor(previous)
                    .unwrap_or(0.0)
                    .max(floor(square).unwrap_or(0.0));
                if self.wall(previous, square) && line_m < higher_floor_m + WALL_TOP_M {
                    return false;
                }
                previous = square;
            }
            if square != from
                && square != to
                && floor(square).is_some_and(|floor_m| floor_m > line_m)
            {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{BattleGrid, Cover, FlatGrid, GridSquare};

    #[test]
    fn every_cover_key_is_its_serde_name_and_reads_back() {
        for cover in Cover::ALL {
            let serde_name = serde_json::to_value(cover).unwrap();
            assert_eq!(serde_name, serde_json::json!(cover.key()));
            assert_eq!(Cover::from_key(cover.key()), Some(cover));
        }
    }

    #[test]
    fn a_flat_grid_is_open_inside_its_size_only() {
        let grid = FlatGrid::new(3, 2);
        assert!(grid.open(2, 1));
        assert!(!grid.open(3, 0));
        assert!(!grid.open(0, 2));
    }

    #[test]
    fn a_flat_grid_keeps_its_built_heights_missing_floors_and_walls_both_ways() {
        let grid = FlatGrid::new(4, 4)
            .with_height(1, 1, 2.5)
            .without_floor(2, 2)
            .with_wall((0, 0), (1, 0));
        assert_eq!(grid.height(1, 1), Some(2.5));
        assert_eq!(grid.height(0, 0), Some(0.0));
        assert_eq!(grid.height(2, 2), None);
        assert!(!grid.open(2, 2));
        assert!(grid.wall((1, 0), (0, 0)));
        assert!(!grid.wall((0, 0), (0, 1)));
    }

    #[test]
    fn a_wall_blocks_a_flat_grid_sight_line_unless_the_line_passes_over_it() {
        let walled = FlatGrid::new(5, 2).with_wall((1, 0), (2, 0));
        assert!(!walled.sight3d((0, 0), 1.5, (4, 0), 1.5));
        assert_eq!(walled.cover3d((0, 0), 1.5, (4, 0), 1.5), Cover::Total);
        assert!(walled.sight3d((0, 1), 1.5, (4, 1), 1.5));

        let from_a_ledge = walled.with_height(0, 0, 3.0);
        assert!(from_a_ledge.sight3d((0, 0), 1.5, (4, 0), 1.5));
        assert_eq!(from_a_ledge.cover3d((0, 0), 1.5, (4, 0), 1.5), Cover::None);
    }

    #[test]
    fn a_raised_floor_between_two_creatures_blocks_the_line_below_its_top() {
        let grid = FlatGrid::new(5, 1).with_height(2, 0, 2.0);
        assert!(!grid.sight3d((0, 0), 1.0, (4, 0), 1.0));
        assert!(grid.sight3d((0, 0), 2.5, (4, 0), 2.5));
    }

    struct FlatOnly;

    impl BattleGrid for FlatOnly {
        fn size(&self) -> (u16, u16) {
            (3, 3)
        }
        fn open(&self, _col: u16, _row: u16) -> bool {
            true
        }
        fn cover(&self, _from: GridSquare, _to: GridSquare) -> Cover {
            Cover::Half
        }
        fn line_of_sight(&self, _from: GridSquare, _to: GridSquare) -> bool {
            false
        }
        fn height(&self, _col: u16, _row: u16) -> Option<f32> {
            Some(0.0)
        }
        fn wall(&self, _from: GridSquare, _to: GridSquare) -> bool {
            false
        }
    }

    #[test]
    fn a_grid_without_3d_answers_falls_back_to_its_2d_cover_and_sight() {
        assert_eq!(FlatOnly.cover3d((0, 0), 1.5, (2, 2), 1.0), Cover::Half);
        assert!(!FlatOnly.sight3d((0, 0), 1.5, (2, 2), 1.0));
    }
}
