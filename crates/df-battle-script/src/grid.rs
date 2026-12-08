//! The battle grid as the scripts see it through `host.grid`: one square is 5 ft, columns and rows
//! count from 0 at the top-left, and anything outside `size()` is not open.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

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
}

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
}

#[cfg(test)]
mod tests {
    use super::{BattleGrid, Cover, FlatGrid};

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
}
