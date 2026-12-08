//! The battle grid as the scripts see it through `host.grid`: one square is 5 ft, columns and rows
//! count from 0 at the top-left, and anything outside `size()` is not open.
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
/// owner thread. Squares passed to `cover` and `line_of_sight` are inside `size()`; the runtime
/// answers squares outside it itself (not open, total cover, no line of sight).
pub trait BattleGrid: Send + Sync {
    /// Columns and rows.
    fn size(&self) -> (u16, u16);
    /// Whether a creature may stand on the square; false outside the grid.
    fn open(&self, col: u16, row: u16) -> bool;
    /// The cover a creature on `to` has against an attack from `from`.
    fn cover(&self, from: GridSquare, to: GridSquare) -> Cover;
    /// Whether a creature on `from` can see `to`.
    fn line_of_sight(&self, from: GridSquare, to: GridSquare) -> bool;
}

/// An open rectangle with no cover and clear sight everywhere: the grid of the Lua tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlatGrid {
    cols: u16,
    rows: u16,
}

impl FlatGrid {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self { cols, rows }
    }
}

impl BattleGrid for FlatGrid {
    fn size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    fn open(&self, col: u16, row: u16) -> bool {
        col < self.cols && row < self.rows
    }

    fn cover(&self, _from: GridSquare, _to: GridSquare) -> Cover {
        Cover::None
    }

    fn line_of_sight(&self, _from: GridSquare, _to: GridSquare) -> bool {
        true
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
}
