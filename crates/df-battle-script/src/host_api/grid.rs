//! Grid geometry, 3D sight/cover queries, and sight-line memoization for `host.grid`.

use std::{
    collections::HashMap,
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
};

use mlua::{Lua, Table};

use crate::{
    grid::{BattleGrid, Cover, GridSquare},
    limits::MAXIMUM_REMEMBERED_SIGHT_LINES,
};

use super::{HostState, MAX_SIGHT_HEIGHT_M, charge_host_budget};

/// Two squares, each with a height in metres (as `f32` bits) above its floor.
type SightLine = (GridSquare, u32, GridSquare, u32);

/// The answers `host.grid.cover3d` and `host.grid.sight3d` already gave. A grid's answers never
/// change, and the rules ask the same lines many times a turn: on a voxel floor the traces were a
/// third of a tick (measured 2026-12-08). When either map holds
/// [`MAXIMUM_REMEMBERED_SIGHT_LINES`], both are forgotten and asked again.
#[derive(Default)]
pub(crate) struct SightLines {
    covers: HashMap<SightLine, Cover>,
    sights: HashMap<SightLine, bool>,
}

impl SightLines {
    fn remembered<T: Copy>(
        answers: &mut HashMap<SightLine, T>,
        line: SightLine,
        ask: impl FnOnce() -> T,
    ) -> (T, bool) {
        if let Some(answer) = answers.get(&line) {
            return (*answer, false);
        }
        if answers.len() >= MAXIMUM_REMEMBERED_SIGHT_LINES {
            answers.clear();
        }
        (*answers.entry(line).or_insert_with(ask), true)
    }

    fn cover(&mut self, line: SightLine, ask: impl FnOnce() -> Cover) -> (Cover, bool) {
        Self::remembered(&mut self.covers, line, ask)
    }

    fn sight(&mut self, line: SightLine, ask: impl FnOnce() -> bool) -> (bool, bool) {
        Self::remembered(&mut self.sights, line, ask)
    }
}

pub(super) fn grid_table(
    lua: &Lua,
    state: &Rc<HostState>,
    budget_exhausted: &Option<Arc<AtomicBool>>,
) -> mlua::Result<Table> {
    let grid = lua.create_table()?;
    let size_state = Rc::clone(state);
    let size_exhausted = budget_exhausted.clone();
    grid.set(
        "size",
        lua.create_function(move |lua, ()| {
            charge_host_budget(lua, &size_exhausted, 1)?;
            Ok(size_state.grid.borrow().size())
        })?,
    )?;
    let open_state = Rc::clone(state);
    let open_exhausted = budget_exhausted.clone();
    grid.set(
        "open",
        lua.create_function(move |lua, (col, row): (i64, i64)| {
            charge_host_budget(lua, &open_exhausted, 1)?;
            let grid = open_state.grid.borrow();
            Ok(square_on(grid.as_ref(), col, row).is_some_and(|(col, row)| grid.open(col, row)))
        })?,
    )?;
    let height_state = Rc::clone(state);
    let height_exhausted = budget_exhausted.clone();
    grid.set(
        "height",
        lua.create_function(move |lua, (col, row): (i64, i64)| {
            charge_host_budget(lua, &height_exhausted, 1)?;
            let grid = height_state.grid.borrow();
            Ok(square_on(grid.as_ref(), col, row).and_then(|(col, row)| grid.height(col, row)))
        })?,
    )?;
    let wall_state = Rc::clone(state);
    let wall_exhausted = budget_exhausted.clone();
    grid.set(
        "wall",
        lua.create_function(move |lua, squares: (i64, i64, i64, i64)| {
            charge_host_budget(lua, &wall_exhausted, 1)?;
            let grid = wall_state.grid.borrow();
            // Nothing passes to or from beyond the grid's edge.
            Ok(square_pair(grid.as_ref(), squares).is_none_or(|(from, to)| grid.wall(from, to)))
        })?,
    )?;
    let cover3d_state = Rc::clone(state);
    let cover3d_exhausted = budget_exhausted.clone();
    grid.set(
        "cover3d",
        lua.create_function(move |lua, points: (i64, i64, f64, i64, i64, f64)| {
            charge_host_budget(lua, &cover3d_exhausted, 16)?;
            let (cover, missed) = {
                let grid = cover3d_state.grid.borrow();
                sight_points(grid.as_ref(), points)?.map_or(
                    (Cover::Total, false),
                    |(from, from_h, to, to_h)| {
                        let line = (from, from_h.to_bits(), to, to_h.to_bits());
                        cover3d_state
                            .sight_lines
                            .borrow_mut()
                            .cover(line, || grid.cover3d(from, from_h, to, to_h))
                    },
                )
            };
            if missed {
                charge_host_budget(lua, &cover3d_exhausted, 48)?;
            }
            Ok(cover.key())
        })?,
    )?;
    let sight3d_state = Rc::clone(state);
    let sight3d_exhausted = budget_exhausted.clone();
    grid.set(
        "sight3d",
        lua.create_function(move |lua, points: (i64, i64, f64, i64, i64, f64)| {
            charge_host_budget(lua, &sight3d_exhausted, 16)?;
            let (visible, missed) = {
                let grid = sight3d_state.grid.borrow();
                sight_points(grid.as_ref(), points)?.map_or(
                    (false, false),
                    |(from, from_h, to, to_h)| {
                        let line = (from, from_h.to_bits(), to, to_h.to_bits());
                        sight3d_state
                            .sight_lines
                            .borrow_mut()
                            .sight(line, || grid.sight3d(from, from_h, to, to_h))
                    },
                )
            };
            if missed {
                charge_host_budget(lua, &sight3d_exhausted, 48)?;
            }
            Ok(visible)
        })?,
    )?;
    let cover_state = Rc::clone(state);
    let cover_exhausted = budget_exhausted.clone();
    grid.set(
        "cover",
        lua.create_function(move |lua, squares: (i64, i64, i64, i64)| {
            charge_host_budget(lua, &cover_exhausted, 4)?;
            let grid = cover_state.grid.borrow();
            // Nothing can be targeted off the grid.
            let cover = square_pair(grid.as_ref(), squares)
                .map_or(Cover::Total, |(from, to)| grid.cover(from, to));
            Ok(cover.key())
        })?,
    )?;
    let sight_state = Rc::clone(state);
    let sight_exhausted = budget_exhausted.clone();
    grid.set(
        "line_of_sight",
        lua.create_function(move |lua, squares: (i64, i64, i64, i64)| {
            charge_host_budget(lua, &sight_exhausted, 4)?;
            let grid = sight_state.grid.borrow();
            Ok(square_pair(grid.as_ref(), squares)
                .is_some_and(|(from, to)| grid.line_of_sight(from, to)))
        })?,
    )?;
    Ok(grid)
}

/// Two squares with a height above each one's floor, when both squares lie inside the grid.
fn sight_points(
    grid: &dyn BattleGrid,
    (from_col, from_row, from_h, to_col, to_row, to_h): (i64, i64, f64, i64, i64, f64),
) -> mlua::Result<Option<(GridSquare, f32, GridSquare, f32)>> {
    if !from_h.is_finite()
        || !to_h.is_finite()
        || from_h.abs() > MAX_SIGHT_HEIGHT_M
        || to_h.abs() > MAX_SIGHT_HEIGHT_M
    {
        return Err(mlua::Error::runtime(format!(
            "sight heights must be finite numbers within [-{MAX_SIGHT_HEIGHT_M}, \
             {MAX_SIGHT_HEIGHT_M}] metres"
        )));
    }
    let squares = square_pair(grid, (from_col, from_row, to_col, to_row));
    // Metres above a floor fit an f32; the narrowing only rounds.
    Ok(squares.map(|(from, to)| (from, from_h as f32, to, to_h as f32)))
}

/// The square, when it lies inside the grid.
fn square_on(grid: &dyn BattleGrid, col: i64, row: i64) -> Option<GridSquare> {
    let (cols, rows) = grid.size();
    let col = u16::try_from(col).ok().filter(|col| *col < cols)?;
    let row = u16::try_from(row).ok().filter(|row| *row < rows)?;
    Some((col, row))
}

fn square_pair(
    grid: &dyn BattleGrid,
    (from_col, from_row, to_col, to_row): (i64, i64, i64, i64),
) -> Option<(GridSquare, GridSquare)> {
    Some((
        square_on(grid, from_col, from_row)?,
        square_on(grid, to_col, to_row)?,
    ))
}
