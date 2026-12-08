//! The floor grid as the battle scripts see it (`df_battle_script::BattleGrid`, the `host.grid`
//! calls): open squares are the level's open floor, and a square that is not open floor (a wall,
//! a crate, a drop) blocks sight and gives cover.
//!
//! Line of sight runs from the centre of one square to the centre of the other. Cover follows the
//! grid reading of SRD 5.2.1 "Cover": from the attacker's best corner, lines are traced to the four
//! corners of the target's square; none blocked is no cover, one or two half cover, three
//! three-quarters cover, and four total cover. A line along an edge or through a corner is
//! blocked only where every square it touches there is blocked. The traces use the squares only; the voxels' heights (low walls a
//! creature can see over) are not read yet.
use df_battle_script::{BattleGrid, Cover, GridSquare};

use crate::floor::FloorGrid;
use crate::limits::SIGHT_SAMPLES_PER_SQUARE;

/// A sample this close to a square's edge is on the edge, in squares.
const EDGE: f64 = 1e-6;

impl BattleGrid for FloorGrid {
    fn size(&self) -> (u16, u16) {
        self.dimensions()
    }

    fn open(&self, col: u16, row: u16) -> bool {
        self.is_open(col, row)
    }

    fn cover(&self, from: GridSquare, to: GridSquare) -> Cover {
        if from == to {
            return Cover::None;
        }
        let corners = |(col, row): GridSquare| {
            let (x, y) = (f64::from(col), f64::from(row));
            [[x, y], [x + 1.0, y], [x, y + 1.0], [x + 1.0, y + 1.0]]
        };
        let fewest_blocked = corners(from)
            .into_iter()
            .map(|origin| {
                corners(to)
                    .into_iter()
                    .filter(|&corner| self.blocked_between(origin, corner, from, to))
                    .count()
            })
            .min()
            .unwrap_or(0);
        match fewest_blocked {
            0 => Cover::None,
            1 | 2 => Cover::Half,
            3 => Cover::ThreeQuarters,
            _ => Cover::Total,
        }
    }

    fn line_of_sight(&self, from: GridSquare, to: GridSquare) -> bool {
        let centre = |(col, row): GridSquare| [f64::from(col) + 0.5, f64::from(row) + 0.5];
        !self.blocked_between(centre(from), centre(to), from, to)
    }

    fn height(&self, col: u16, row: u16) -> Option<f32> {
        self.floor_height(col, row)
    }

    fn wall(&self, from: GridSquare, to: GridSquare) -> bool {
        self.wall_between(from, to)
    }
}

impl FloorGrid {
    /// Whether the segment from `start` to `end` (in squares) passes through a blocked square
    /// other than the two ends' squares `from` and `to`.
    fn blocked_between(
        &self,
        start: [f64; 2],
        end: [f64; 2],
        from: GridSquare,
        to: GridSquare,
    ) -> bool {
        let length = (end[0] - start[0]).hypot(end[1] - start[1]);
        // At most a few hundred samples on a grid of at most 40 squares a side.
        let samples = (length * SIGHT_SAMPLES_PER_SQUARE).ceil().max(1.0) as u32;
        (1..samples).any(|step| {
            let t = f64::from(step) / f64::from(samples);
            let point = [
                start[0] + (end[0] - start[0]) * t,
                start[1] + (end[1] - start[1]) * t,
            ];
            // The squares the point touches: one inside a square, two on an edge, four at a
            // corner. Inside the grid the coordinates are below 2^16.
            let touching = |value: f64| {
                if (value - value.round()).abs() < EDGE {
                    let edge = value.round() as i32;
                    [edge - 1, edge]
                } else {
                    let inside = value.floor() as i32;
                    [inside, inside]
                }
            };
            let (cols, rows) = (touching(point[0]), touching(point[1]));
            cols.iter()
                .all(|&col| rows.iter().all(|&row| self.blocks(col, row, from, to)))
        })
    }

    /// Whether square (`col`, `row`) blocks a trace between `from` and `to`: it is not open floor
    /// (outside the grid neither) and is neither end's square.
    fn blocks(&self, col: i32, row: i32, from: GridSquare, to: GridSquare) -> bool {
        match (u16::try_from(col), u16::try_from(row)) {
            (Ok(col), Ok(row)) => (col, row) != from && (col, row) != to && !self.is_open(col, row),
            _ => true,
        }
    }
}
