use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize, de::IgnoredAny};

use super::state::{MAXIMUM_COMBATANTS, MAXIMUM_OCCUPIED_CELLS};
use super::{RuleError, Size};
use crate::listed::listed_enum;

/// Largest authored scene file `BattleMap::from_json` parses, in bytes; generous for development.
const MAXIMUM_SCENE_BYTES: usize = 16 * 1024 * 1024;
/// Most columns and most rows of a grid, in five-foot cells. Movement, sight and cover searches
/// run on the session owner and scale with the grid area, so this stays a work bound.
const MAXIMUM_GRID_SIDE_CELLS: u16 = 128;
/// Most layouts one scene file declares; every layout is validated, not only the selected one.
const MAXIMUM_LAYOUTS: usize = 256;
/// Most obstacles one layout declares; their cells are separately bounded by the grid area.
const MAXIMUM_OBSTACLES_PER_LAYOUT: usize = 8192;

/// Column/row of a five-foot square. Coordinates are zero based.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Cell(pub u16, pub u16);
impl Cell {
    /// SRD Playing on a Grid: every square, including diagonals, counts as five feet.
    pub fn distance(self, other: Self) -> u32 {
        u32::from(self.0.abs_diff(other.0).max(self.1.abs_diff(other.1))) * 5
    }
}

listed_enum! {
    keyed
    /// Whether the fight is in sunlight. SRD 5.2.1 p302 Kobold Warrior: while in sunlight it has
    /// Disadvantage on ability checks and attack rolls. The painted scenes are night or interior;
    /// the photographic scan scenes are daylight. The fact is typed and carried by the map, never
    /// inferred from a scene name inside the rules.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Lighting {
        Sunlight,
        NightOrInterior,
        Darkness,
    }
}
impl Lighting {
    /// The stable key of this lighting, as it is serialized.
    pub fn key(self) -> &'static str {
        match self {
            Self::Sunlight => "sunlight",
            Self::NightOrInterior => "night_or_interior",
            Self::Darkness => "darkness",
        }
    }
}

listed_enum! {
    keyed
    /// Authored obstacle coverage, interpreted by the disclosed centre-line convention. The
    /// authored scene files spell three-quarters cover "three-quarters" (the renderer reads the
    /// same files), so that spelling is still read.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Cover {
        None,
        Half,
        #[serde(alias = "three-quarters")]
        ThreeQuarters,
        Total,
    }
}
impl Cover {
    /// The stable key of this cover, as it is serialized.
    pub fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Half => "half",
            Self::ThreeQuarters => "three_quarters",
            Self::Total => "total",
        }
    }
    /// SRD Cover: both AC and Dexterity saving throw bonus; total forbids direct targeting.
    pub fn bonus(self) -> i16 {
        match self {
            Self::Half => 2,
            Self::ThreeQuarters => 5,
            Self::None | Self::Total => 0,
        }
    }
}

/// Deliberate parser subset: flattened fields are consumed as IgnoredAny, never mechanics.
#[derive(Debug, Deserialize)]
pub struct BattleSceneData {
    pub schema: u16,
    pub grid: GridData,
    pub layouts: Vec<LayoutData>,
    #[serde(flatten)]
    pub rendering_fields: BTreeMap<String, IgnoredAny>,
}
/// The authored grid: size, blocked cells and blocked steps with their heights.
#[derive(Debug, Deserialize)]
pub struct GridData {
    pub cols: u16,
    pub rows: u16,
    pub blocked: Vec<Cell>,
    #[serde(default)]
    pub blocked_steps: Vec<[Cell; 2]>,
    #[serde(default)]
    pub step_heights_dm: Option<Vec<u16>>,
    #[serde(flatten)]
    pub rendering_fields: BTreeMap<String, IgnoredAny>,
}
/// One authored layout: obstacles, difficult terrain and spawn cells.
#[derive(Debug, Deserialize)]
pub struct LayoutData {
    pub id: String,
    pub obstacles: Vec<ObstacleData>,
    pub difficult: Vec<Cell>,
    pub spawns: SpawnData,
    #[serde(flatten)]
    pub rendering_fields: BTreeMap<String, IgnoredAny>,
}
/// One authored obstacle with its cells, cover and height in metres.
#[derive(Debug, Deserialize)]
pub struct ObstacleData {
    pub id: String,
    pub kind: String,
    pub cells: Vec<Cell>,
    pub blocks_movement: bool,
    pub cover: Cover,
    pub height_m: f64,
    #[serde(flatten)]
    pub rendering_fields: BTreeMap<String, IgnoredAny>,
}
/// Hero and enemy spawn cells of one layout.
#[derive(Debug, Deserialize)]
pub struct SpawnData {
    pub heroes: Vec<Cell>,
    pub enemies: Vec<Cell>,
    #[serde(flatten)]
    pub rendering_fields: BTreeMap<String, IgnoredAny>,
}

/// Validated mechanics map. Rendering scale never changes the five-foot rules grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BattleMap {
    id: String,
    cols: u16,
    rows: u16,
    blocked: BTreeSet<Cell>,
    blocked_steps: BTreeSet<[Cell; 2]>,
    step_heights: BTreeMap<[Cell; 2], Option<u16>>,
    difficult: BTreeSet<Cell>,
    cover: BTreeMap<Cell, Cover>,
    cover_heights_dm: BTreeMap<Cell, u16>,
    hero_spawns: Vec<Cell>,
    enemy_spawns: Vec<Cell>,
    lighting: Lighting,
}
impl BattleMap {
    /// Parse supplied bytes without I/O; require schema v2 and validate every layout.
    pub fn from_json(bytes: &[u8], layout: &str) -> Result<Self, RuleError> {
        if bytes.len() > MAXIMUM_SCENE_BYTES {
            return Err(RuleError::Capacity);
        }
        let data: BattleSceneData =
            serde_json::from_slice(bytes).map_err(|_| RuleError::MapData)?;
        Self::from_data(&data, layout)
    }

    /// Validates every layout of parsed scene data and returns the `selected` one.
    pub fn from_data(data: &BattleSceneData, selected: &str) -> Result<Self, RuleError> {
        if data.schema != 2 || data.grid.cols == 0 || data.grid.rows == 0 {
            return Err(RuleError::MapData);
        }
        if data.grid.cols > MAXIMUM_GRID_SIDE_CELLS
            || data.grid.rows > MAXIMUM_GRID_SIDE_CELLS
            || data.layouts.len() > MAXIMUM_LAYOUTS
        {
            return Err(RuleError::Capacity);
        }
        let cell_capacity = usize::from(data.grid.cols) * usize::from(data.grid.rows);
        if data.grid.blocked.len() > cell_capacity
            || data.grid.blocked_steps.len() > cell_capacity * 4
        {
            return Err(RuleError::Capacity);
        }
        if data
            .grid
            .step_heights_dm
            .as_ref()
            .is_some_and(|heights| heights.len() != data.grid.blocked_steps.len())
        {
            return Err(RuleError::MapData);
        }
        let mut ids = BTreeSet::new();
        let mut result = None;
        for layout in &data.layouts {
            if !valid_id(&layout.id) || !ids.insert(&layout.id) {
                return Err(RuleError::DuplicateId);
            }
            if layout.obstacles.len() > MAXIMUM_OBSTACLES_PER_LAYOUT {
                return Err(RuleError::Capacity);
            }
            let obstacle_cells = layout
                .obstacles
                .iter()
                .try_fold(0_usize, |sum, obstacle| {
                    sum.checked_add(obstacle.cells.len())
                })
                .ok_or(RuleError::Capacity)?;
            if obstacle_cells > cell_capacity * 2
                || layout.difficult.len() > cell_capacity
                || layout.spawns.heroes.len() > MAXIMUM_COMBATANTS
                || layout.spawns.enemies.len() > MAXIMUM_COMBATANTS
                || layout
                    .spawns
                    .heroes
                    .len()
                    .saturating_add(layout.spawns.enemies.len())
                    > MAXIMUM_COMBATANTS
            {
                return Err(RuleError::Capacity);
            }
            let mut map = Self {
                id: layout.id.clone(),
                cols: data.grid.cols,
                rows: data.grid.rows,
                blocked: BTreeSet::new(),
                blocked_steps: BTreeSet::new(),
                step_heights: BTreeMap::new(),
                difficult: BTreeSet::new(),
                cover: BTreeMap::new(),
                cover_heights_dm: BTreeMap::new(),
                hero_spawns: layout.spawns.heroes.clone(),
                enemy_spawns: layout.spawns.enemies.clone(),
                lighting: Lighting::NightOrInterior,
            };
            for &cell in &data.grid.blocked {
                map.require_cell(cell)?;
                if !map.blocked.insert(cell) {
                    return Err(RuleError::DuplicateCell);
                }
            }
            let mut obstacle_ids = BTreeSet::new();
            for (index, &[from, to]) in data.grid.blocked_steps.iter().enumerate() {
                map.require_cell(from)?;
                map.require_cell(to)?;
                if from.distance(to) != 5 {
                    return Err(RuleError::MapData);
                }
                let step = ordered_step(from, to);
                if !map.blocked_steps.insert(step) {
                    return Err(RuleError::DuplicateCell);
                }
                let height = data
                    .grid
                    .step_heights_dm
                    .as_ref()
                    .map(|heights| heights[index]);
                map.step_heights.insert(step, height);
            }
            for obstacle in &layout.obstacles {
                if !valid_id(&obstacle.id) || !obstacle_ids.insert(&obstacle.id) {
                    return Err(RuleError::DuplicateId);
                }
                if !valid_id(&obstacle.kind)
                    || obstacle.cells.is_empty()
                    || !obstacle.height_m.is_finite()
                    || obstacle.height_m < 0.0
                {
                    return Err(RuleError::MapData);
                }
                let height_dm = (obstacle.height_m * 10.0).round();
                if height_dm > f64::from(u16::MAX) {
                    return Err(RuleError::MapData);
                }
                let height_dm = height_dm as u16;
                let mut cells = BTreeSet::new();
                for &cell in &obstacle.cells {
                    map.require_cell(cell)?;
                    if !cells.insert(cell) {
                        return Err(RuleError::DuplicateCell);
                    }
                    if obstacle.blocks_movement {
                        map.blocked.insert(cell);
                    }
                    map.cover
                        .entry(cell)
                        .and_modify(|cover| *cover = (*cover).max(obstacle.cover))
                        .or_insert(obstacle.cover);
                    if obstacle.cover != Cover::None {
                        map.cover_heights_dm
                            .entry(cell)
                            .and_modify(|height| *height = (*height).max(height_dm))
                            .or_insert(height_dm);
                    }
                }
            }
            for &cell in &layout.difficult {
                map.require_cell(cell)?;
                if !map.difficult.insert(cell) {
                    return Err(RuleError::DuplicateCell);
                }
            }
            let mut spawns = BTreeSet::new();
            for &cell in layout.spawns.heroes.iter().chain(&layout.spawns.enemies) {
                map.require_cell(cell)?;
                if map.is_blocked(cell) || !spawns.insert(cell) {
                    return Err(RuleError::Spawn);
                }
            }
            if layout.spawns.heroes.is_empty()
                || layout.spawns.enemies.is_empty()
                || spawns.len() > MAXIMUM_COMBATANTS
            {
                return Err(RuleError::Spawn);
            }
            if let Some(&start) = spawns.first() {
                let mut reached = BTreeSet::from([start]);
                let mut queue = VecDeque::from([start]);
                while let Some(cell) = queue.pop_front() {
                    for next in map.neighbors(cell) {
                        if map.step_clear(cell, next) && reached.insert(next) {
                            queue.push_back(next);
                        }
                    }
                }
                if !spawns.is_subset(&reached) {
                    return Err(RuleError::UnreachableSpawn);
                }
            }
            if layout.id == selected {
                result = Some(map);
            }
        }
        result.ok_or(RuleError::UnknownLayout)
    }
    /// Parsed scene data carries no lighting fact (the renderer's scene files reject unknown
    /// fields), so the staging caller states it. Authored fixtures default to night/interior.
    pub fn with_lighting(mut self, lighting: Lighting) -> Self {
        self.lighting = lighting;
        self
    }
    pub fn lighting(&self) -> Lighting {
        self.lighting
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn dimensions(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }
    pub fn hero_spawns(&self) -> &[Cell] {
        &self.hero_spawns
    }
    pub fn enemy_spawns(&self) -> &[Cell] {
        &self.enemy_spawns
    }
    pub fn contains(&self, cell: Cell) -> bool {
        cell.0 < self.cols && cell.1 < self.rows
    }
    pub fn is_blocked(&self, cell: Cell) -> bool {
        !self.contains(cell) || self.blocked.contains(&cell)
    }
    pub fn is_difficult(&self, cell: Cell) -> bool {
        self.difficult.contains(&cell)
    }
    fn require_cell(&self, cell: Cell) -> Result<(), RuleError> {
        if self.contains(cell) {
            Ok(())
        } else {
            Err(RuleError::OutOfBounds)
        }
    }
    pub(crate) fn neighbors(&self, cell: Cell) -> impl Iterator<Item = Cell> {
        let mut cells = [Cell(0, 0); 8];
        let mut len = 0;
        let max_col = cell.0.saturating_add(1).min(self.cols - 1);
        let max_row = cell.1.saturating_add(1).min(self.rows - 1);
        for col in cell.0.saturating_sub(1)..=max_col {
            for row in cell.1.saturating_sub(1)..=max_row {
                let next = Cell(col, row);
                if next != cell {
                    cells[len] = next;
                    len += 1;
                }
            }
        }
        cells.into_iter().take(len)
    }
    /// SRD: no diagonal movement past a wall or terrain feature filling its corner.
    pub(crate) fn step_clear(&self, from: Cell, to: Cell) -> bool {
        self.contains(from)
            && self.contains(to)
            && from.distance(to) == 5
            && !self.blocked_steps.contains(&ordered_step(from, to))
            && !self.is_blocked(to)
            && (from.0 == to.0
                || from.1 == to.1
                || (!self.is_blocked(Cell(from.0, to.1)) && !self.is_blocked(Cell(to.0, from.1))))
    }
    /// Disclosed geometry convention: centre-to-centre open-interior intersection.
    /// Exact tangency at a corner does not intersect; strongest cover applies, never sums.
    pub fn cover_between(
        &self,
        from: Cell,
        to: Cell,
        creatures: &[Cell],
    ) -> Result<Cover, RuleError> {
        self.cover_between_for_size(from, to, creatures, Size::Medium)
    }
    pub(crate) fn cover_between_for_size(
        &self,
        from: Cell,
        to: Cell,
        creatures: &[Cell],
        target_size: Size,
    ) -> Result<Cover, RuleError> {
        if creatures.len() > MAXIMUM_OCCUPIED_CELLS {
            return Err(RuleError::Capacity);
        }
        self.require_cell(from)?;
        self.require_cell(to)?;
        let target_dm = target_height_dm(target_size);
        let mut cover = Cover::None;
        if from != to && (!self.step_heights.is_empty() || !self.cover.is_empty()) {
            cover = traverse_los_cover(
                &self.step_heights,
                &self.cover,
                &self.cover_heights_dm,
                from,
                to,
                target_dm,
            );
        }
        for &cell in creatures {
            self.require_cell(cell)?;
            if cover < Cover::Half && cell != from && cell != to && intersects(from, to, cell) {
                cover = Cover::Half;
            }
        }
        Ok(cover)
    }
}

fn ordered_step(from: Cell, to: Cell) -> [Cell; 2] {
    if from < to { [from, to] } else { [to, from] }
}

// A blocked step between two cells that share an edge is a barrier along that edge (a fence
// runs there). In doubled grid coordinates a cell's centre is odd and an edge's ends are even,
// so a line between two centres never runs along a barrier. It is stopped when it passes
// through the inside of a barrier, or through a corner where barriers lie on both sides of it
// (the wall goes on past the corner). A line that only touches the end of a wall is not
// stopped, the same way a line that only touches an obstacle's corner takes no cover from it.
// A blocked diagonal step is a body-width fact (a figure cannot squeeze round that corner) and
// stops no line. All arithmetic is integral.
pub(crate) fn target_height_dm(size: Size) -> u16 {
    // The scene rules have no creature-height field; use representative heights for its sizes.
    match size {
        Size::Small => 12,
        Size::Medium => 18,
        Size::Large => 30,
        Size::Huge => 45,
    }
}

fn barrier_cover(height_dm: u16, target_height_dm: u16) -> Cover {
    let height = u32::from(height_dm);
    let target = u32::from(target_height_dm);
    // SRD 5.2.1 p15: Half Cover covers at least half the target, Three-Quarters
    // at least three-quarters, and Total Cover the whole target.
    if height * 2 < target {
        Cover::None
    } else if height * 4 < target * 3 {
        Cover::Half
    } else if height < target {
        Cover::ThreeQuarters
    } else {
        Cover::Total
    }
}

fn step_grade(
    steps: &BTreeMap<[Cell; 2], Option<u16>>,
    a: Cell,
    b: Cell,
    target_height_dm: u16,
) -> Option<Cover> {
    steps.get(&ordered_step(a, b)).map(|height_dm| {
        height_dm.map_or(Cover::Total, |height| {
            barrier_cover(height, target_height_dm)
        })
    })
}

fn cell_cover_grade(
    cover_map: &BTreeMap<Cell, Cover>,
    cover_heights_dm: &BTreeMap<Cell, u16>,
    cell: Cell,
    target_height_dm: u16,
) -> Cover {
    let Some(&grade) = cover_map.get(&cell) else {
        return Cover::None;
    };
    // SRD 5.2.1 p15: a barrier's height determines whether it covers half, three-quarters, or
    // the whole target. The authored cover label remains a bounded legacy hint, but cannot turn
    // a low obstacle into Total Cover.
    cover_heights_dm
        .get(&cell)
        .copied()
        .map_or(grade, |height| {
            grade.min(barrier_cover(height, target_height_dm))
        })
}

/// Exact integer supercover grid traversal (Amanatides & Woo in scaled integer parameter space)
/// along the centre-to-centre line from `from` to `to`.
///
/// Visits every cell strictly after `from` (up to and including `to`) whose open interior is
/// intersected by the segment, plus every orthogonal edge crossed through its interior and every
/// 4-edge corner pinch when the ray passes directly through a grid vertex — in O(|dx| + |dy|)
/// lookups with zero floating-point arithmetic and exact parity with full-map rational clipping.
fn traverse_los_cover(
    steps: &BTreeMap<[Cell; 2], Option<u16>>,
    cover_map: &BTreeMap<Cell, Cover>,
    cover_heights_dm: &BTreeMap<Cell, u16>,
    from: Cell,
    to: Cell,
    target_height_dm: u16,
) -> Cover {
    let dx = i64::from(to.0) - i64::from(from.0);
    let dy = i64::from(to.1) - i64::from(from.1);
    let step_x = dx.signum();
    let step_y = dy.signum();
    let adx = dx.abs();
    let ady = dy.abs();

    let mut cx = i64::from(from.0);
    let mut cy = i64::from(from.1);
    let end_x = i64::from(to.0);
    let end_y = i64::from(to.1);

    let mut cover = Cover::None;

    if adx == 0 || ady == 0 {
        while (cx, cy) != (end_x, end_y) {
            let prev = Cell(cx as u16, cy as u16);
            cx += step_x;
            cy += step_y;
            let next = Cell(cx as u16, cy as u16);
            if let Some(grade) = step_grade(steps, prev, next, target_height_dm) {
                cover = cover.max(grade);
                if cover == Cover::Total {
                    return Cover::Total;
                }
            }
            cover = cover.max(cell_cover_grade(
                cover_map,
                cover_heights_dm,
                next,
                target_height_dm,
            ));
            if cover == Cover::Total {
                return Cover::Total;
            }
        }
        return cover;
    }

    // Multiply ray parameter t in [0, 1] by 2 * adx * ady so all grid crossings are exact i64s:
    // t_max_x = ady (step 2 * ady), t_max_y = adx (step 2 * adx).
    let mut t_max_x = ady;
    let mut t_max_y = adx;
    let t_delta_x = 2 * ady;
    let t_delta_y = 2 * adx;

    while (cx, cy) != (end_x, end_y) {
        if t_max_x < t_max_y {
            let prev = Cell(cx as u16, cy as u16);
            cx += step_x;
            t_max_x += t_delta_x;
            let next = Cell(cx as u16, cy as u16);
            if let Some(grade) = step_grade(steps, prev, next, target_height_dm) {
                cover = cover.max(grade);
            }
            cover = cover.max(cell_cover_grade(
                cover_map,
                cover_heights_dm,
                next,
                target_height_dm,
            ));
        } else if t_max_y < t_max_x {
            let prev = Cell(cx as u16, cy as u16);
            cy += step_y;
            t_max_y += t_delta_y;
            let next = Cell(cx as u16, cy as u16);
            if let Some(grade) = step_grade(steps, prev, next, target_height_dm) {
                cover = cover.max(grade);
            }
            cover = cover.max(cell_cover_grade(
                cover_map,
                cover_heights_dm,
                next,
                target_height_dm,
            ));
        } else {
            // Exact grid corner hit: ray passes directly through the vertex shared by c00, c10,
            // c01, c11. Exact tangency does not enter the open interior of c10 or c01, but a wall
            // pinching both sides of the corner ({c00-c10, c10-c11} vs {c00-c01, c01-c11}) blocks
            // line of sight.
            let c00 = Cell(cx as u16, cy as u16);
            let c10 = Cell((cx + step_x) as u16, cy as u16);
            let c01 = Cell(cx as u16, (cy + step_y) as u16);
            let c11 = Cell((cx + step_x) as u16, (cy + step_y) as u16);
            if !steps.is_empty() {
                let side_a = [
                    step_grade(steps, c00, c10, target_height_dm),
                    step_grade(steps, c10, c11, target_height_dm),
                ]
                .into_iter()
                .flatten()
                .max();
                let side_b = [
                    step_grade(steps, c00, c01, target_height_dm),
                    step_grade(steps, c01, c11, target_height_dm),
                ]
                .into_iter()
                .flatten()
                .max();
                if let (Some(a), Some(b)) = (side_a, side_b) {
                    cover = cover.max(a).max(b);
                }
            }
            cx += step_x;
            cy += step_y;
            t_max_x += t_delta_x;
            t_max_y += t_delta_y;
            cover = cover.max(cell_cover_grade(
                cover_map,
                cover_heights_dm,
                c11,
                target_height_dm,
            ));
        }
        if cover == Cover::Total {
            return Cover::Total;
        }
    }
    cover
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
// Rational clipping: cell centres are odd coordinates, boundaries even. Avoid floating point
// in rules decisions. The admitted 128-square extent bounds every cross product below.
fn intersects(from: Cell, to: Cell, cell: Cell) -> bool {
    let origin = [i64::from(from.0) * 2 + 1, i64::from(from.1) * 2 + 1];
    let end = [i64::from(to.0) * 2 + 1, i64::from(to.1) * 2 + 1];
    let min = [i64::from(cell.0) * 2, i64::from(cell.1) * 2];
    let mut low = (0_i64, 1_i64);
    let mut high = (1_i64, 1_i64);
    for axis in 0..2 {
        let delta = end[axis] - origin[axis];
        if delta == 0 {
            if origin[axis] <= min[axis] || origin[axis] >= min[axis] + 2 {
                return false;
            }
        } else {
            let mut first = (min[axis] - origin[axis], delta);
            let mut last = (min[axis] + 2 - origin[axis], delta);
            if delta < 0 {
                first = (-last.0, -last.1);
                last = (origin[axis] - min[axis], -delta);
            }
            if first.0 * low.1 > low.0 * first.1 {
                low = first;
            }
            if last.0 * high.1 < high.0 * last.1 {
                high = last;
            }
        }
    }
    low.0 * high.1 < high.0 * low.1
}

#[cfg(test)]
mod map_tests;

#[cfg(test)]
mod supercover_parity_tests {
    use std::collections::BTreeMap;

    use super::{
        Cell, Cover, Size, barrier_cover, cell_cover_grade, intersects, ordered_step,
        target_height_dm, traverse_los_cover,
    };

    /// Brute-force O(|steps| + |cover|) reference implementation matching the original
    /// `cover_between_for_size` + `barrier_between` semantics verbatim.
    fn reference_cover(
        steps: &BTreeMap<[Cell; 2], Option<u16>>,
        cover_map: &BTreeMap<Cell, Cover>,
        cover_heights_dm: &BTreeMap<Cell, u16>,
        from: Cell,
        to: Cell,
        target_height_dm: u16,
    ) -> Cover {
        let mut cover = reference_barrier(steps, from, to, target_height_dm);
        if cover != Cover::Total {
            for &cell in cover_map.keys() {
                if cell != from && intersects(from, to, cell) {
                    cover = cover.max(cell_cover_grade(
                        cover_map,
                        cover_heights_dm,
                        cell,
                        target_height_dm,
                    ));
                    if cover == Cover::Total {
                        break;
                    }
                }
            }
        }
        cover
    }

    fn reference_barrier(
        steps: &BTreeMap<[Cell; 2], Option<u16>>,
        from: Cell,
        to: Cell,
        target_height_dm: u16,
    ) -> Cover {
        if from == to || steps.is_empty() {
            return Cover::None;
        }
        let line_start = [i64::from(from.0) * 2 + 1, i64::from(from.1) * 2 + 1];
        let line_end = [i64::from(to.0) * 2 + 1, i64::from(to.1) * 2 + 1];
        let min_x = line_start[0].min(line_end[0]);
        let max_x = line_start[0].max(line_end[0]);
        let min_y = line_start[1].min(line_end[1]);
        let max_y = line_start[1].max(line_end[1]);
        let signed_area = |origin: [i64; 2], edge_end: [i64; 2], point: [i64; 2]| {
            (edge_end[0] - origin[0]) * (point[1] - origin[1])
                - (edge_end[1] - origin[1]) * (point[0] - origin[0])
        };
        let within_line_bounds = |point: [i64; 2]| {
            min_x <= point[0] && point[0] <= max_x && min_y <= point[1] && point[1] <= max_y
        };
        let mut cover = Cover::None;
        let mut touched: Vec<([i64; 2], Option<Cover>, Option<Cover>)> = Vec::new();
        for (&[a, b], &height_dm) in steps {
            let delta = [
                i64::from(b.0) - i64::from(a.0),
                i64::from(b.1) - i64::from(a.1),
            ];
            if delta[0] != 0 && delta[1] != 0 {
                continue;
            }
            let grade = height_dm.map_or(Cover::Total, |h| barrier_cover(h, target_height_dm));
            let mid = [
                i64::from(a.0) + i64::from(b.0) + 1,
                i64::from(a.1) + i64::from(b.1) + 1,
            ];
            let side_point_r = [mid[0] - delta[1], mid[1] + delta[0]];
            let side_point_s = [mid[0] + delta[1], mid[1] - delta[0]];
            let (side_r, side_s) = (
                signed_area(line_start, line_end, side_point_r).signum(),
                signed_area(line_start, line_end, side_point_s).signum(),
            );
            if side_r * side_s < 0 {
                if signed_area(side_point_r, side_point_s, line_start).signum()
                    * signed_area(side_point_r, side_point_s, line_end).signum()
                    < 0
                {
                    cover = cover.max(grade);
                    if cover == Cover::Total {
                        return Cover::Total;
                    }
                }
                continue;
            }
            for (corner, side) in [(side_point_r, side_s), (side_point_s, side_r)] {
                if signed_area(line_start, line_end, corner) != 0 || !within_line_bounds(corner) {
                    continue;
                }
                let index = match touched.iter().position(|(known, _, _)| *known == corner) {
                    Some(index) => index,
                    None => {
                        touched.push((corner, None, None));
                        touched.len() - 1
                    }
                };
                let slot = if side > 0 {
                    &mut touched[index].1
                } else if side < 0 {
                    &mut touched[index].2
                } else {
                    continue;
                };
                *slot = Some(slot.map_or(grade, |existing| existing.max(grade)));
            }
        }
        for (_, left, right) in touched {
            if let (Some(left), Some(right)) = (left, right) {
                cover = cover.max(left).max(right);
            }
        }
        cover
    }

    #[test]
    fn supercover_traversal_matches_reference_for_all_pairs_and_corner_cases() {
        let mut steps = BTreeMap::new();
        // Vertical wall segment, horizontal wall segment, corner pinch, low fence (half),
        // three-quarters parapet, and a diagonal step (must not block LOS).
        steps.insert(ordered_step(Cell(2, 1), Cell(3, 1)), None);
        steps.insert(ordered_step(Cell(2, 2), Cell(3, 2)), Some(14));
        steps.insert(ordered_step(Cell(3, 2), Cell(3, 3)), Some(10));
        steps.insert(ordered_step(Cell(4, 4), Cell(5, 4)), Some(6));
        steps.insert(ordered_step(Cell(1, 4), Cell(1, 5)), None);
        steps.insert(ordered_step(Cell(1, 1), Cell(2, 2)), None); // diagonal: ignored

        let mut cover_map = BTreeMap::new();
        let mut cover_heights = BTreeMap::new();
        cover_map.insert(Cell(2, 3), Cover::Half);
        cover_map.insert(Cell(4, 2), Cover::ThreeQuarters);
        cover_heights.insert(Cell(4, 2), 14);
        cover_map.insert(Cell(5, 5), Cover::Total);
        cover_heights.insert(Cell(5, 5), 10); // height caps Total -> Half for Medium
        cover_map.insert(Cell(1, 6), Cover::Total);

        let target_dm = target_height_dm(Size::Medium);
        for x0 in 0..8 {
            for y0 in 0..8 {
                for x1 in 0..8 {
                    for y1 in 0..8 {
                        let from = Cell(x0, y0);
                        let to = Cell(x1, y1);
                        let got = traverse_los_cover(
                            &steps,
                            &cover_map,
                            &cover_heights,
                            from,
                            to,
                            target_dm,
                        );
                        let want = reference_cover(
                            &steps,
                            &cover_map,
                            &cover_heights,
                            from,
                            to,
                            target_dm,
                        );
                        assert_eq!(got, want, "supercover mismatch for {from:?} -> {to:?}");
                    }
                }
            }
        }
    }
}
