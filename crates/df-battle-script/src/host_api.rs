//! The `host` table the battle scripts call (`planning/battle-lua.md`, "The `host` API"): seeded
//! dice, dice the player will roll, grid queries, log lines and the battle feed.
use crate::{
    dice::SeededDice,
    grid::{BattleGrid, Cover, GridSquare},
    limits::{
        FEED_EVENTS, MAXIMUM_DICE_PER_ROLL, MAXIMUM_DIE_SIDES, MAXIMUM_REMEMBERED_SIGHT_LINES,
    },
    snapshot::{FEED_RESOURCE, Feed},
    trace::Tape,
};
use countersplat_ecs::World;
use mlua::{Lua, LuaSerdeExt, Table, Value};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    rc::Rc,
    sync::Arc,
};

/// Everything the host calls share on the owner thread. The world is borrowed only for the length
/// of one call, never across a script.
pub(crate) struct HostState {
    pub(crate) world: RefCell<World>,
    pub(crate) dice: RefCell<SeededDice>,
    pub(crate) draws: RefCell<Draws>,
    pub(crate) feed: RefCell<Feed>,
    /// A traced tick's rolls, decisions and events.
    pub(crate) tape: RefCell<Tape>,
    /// Replaced only by the Lua test runner's `t.grid`, which forgets `sight_lines` with it.
    pub(crate) grid: RefCell<Arc<dyn BattleGrid>>,
    pub(crate) sight_lines: RefCell<SightLines>,
}

impl HostState {
    pub(crate) fn grid(&self) -> Arc<dyn BattleGrid> {
        Arc::clone(&self.grid.borrow())
    }
}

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
    ) -> T {
        if let Some(answer) = answers.get(&line) {
            return *answer;
        }
        if answers.len() >= MAXIMUM_REMEMBERED_SIGHT_LINES {
            answers.clear();
        }
        *answers.entry(line).or_insert_with(ask)
    }

    fn cover(&mut self, line: SightLine, ask: impl FnOnce() -> Cover) -> Cover {
        Self::remembered(&mut self.covers, line, ask)
    }

    fn sight(&mut self, line: SightLine, ask: impl FnOnce() -> bool) -> bool {
        Self::remembered(&mut self.sights, line, ask)
    }
}

/// Dice the player rolls themselves; the dev runtime answers each at once from the seeded dice.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Draws {
    answered: BTreeMap<String, Vec<u32>>,
    last_id: u64,
}

pub(crate) fn install_host_api(lua: &Lua, state: &Rc<HostState>) -> mlua::Result<()> {
    let host = lua.create_table()?;
    let roll_state = Rc::clone(state);
    host.set(
        "roll",
        lua.create_function(move |lua, (count, sides): (i64, i64)| {
            let faces = roll(&roll_state, count, sides)?;
            lua.create_sequence_from(faces)
        })?,
    )?;
    let draw_state = Rc::clone(state);
    host.set(
        "request_draw",
        lua.create_function(move |_, (kind, who, spec): (String, String, Table)| {
            request_draw(&draw_state, &kind, &who, &spec)
        })?,
    )?;
    let result_state = Rc::clone(state);
    host.set(
        "draw_result",
        lua.create_function(move |lua, id: String| {
            match result_state.draws.borrow().answered.get(&id) {
                Some(faces) => Ok(Value::Table(lua.create_sequence_from(faces.clone())?)),
                None => Ok(Value::Nil),
            }
        })?,
    )?;
    host.set("grid", grid_table(lua, state)?)?;
    host.set(
        "log",
        lua.create_function(|lua, (kind, fields): (String, Option<Table>)| {
            let fields = match fields {
                Some(table) => lua.from_value::<JsonValue>(Value::Table(table))?,
                None => JsonValue::Null,
            };
            record_line(&kind, &fields)
        })?,
    )?;
    let event_state = Rc::clone(state);
    host.set(
        "event",
        lua.create_function(move |lua, (name, payload): (String, Value)| {
            add_event(lua, &event_state, name, payload)
        })?,
    )?;
    lua.globals().set("host", host)
}

fn roll(state: &HostState, count: i64, sides: i64) -> mlua::Result<Vec<u32>> {
    if !(1..=MAXIMUM_DICE_PER_ROLL).contains(&count) {
        return Err(mlua::Error::runtime(format!(
            "dice count must be 1 to {MAXIMUM_DICE_PER_ROLL}, got {count}"
        )));
    }
    let Ok(sides) = u32::try_from(sides) else {
        return Err(mlua::Error::runtime(format!(
            "die sides must be 1 to {MAXIMUM_DIE_SIDES}"
        )));
    };
    if !(1..=MAXIMUM_DIE_SIDES).contains(&i64::from(sides)) {
        return Err(mlua::Error::runtime(format!(
            "die sides must be 1 to {MAXIMUM_DIE_SIDES}, got {sides}"
        )));
    }
    let count = u32::try_from(count).map_err(|_| {
        mlua::Error::runtime(format!("dice count must be 1 to {MAXIMUM_DICE_PER_ROLL}"))
    })?;
    let mut dice = state.dice.borrow_mut();
    // The seed is always drawn, so the stream stays in step when recorded faces are given out.
    let seeded: Vec<u32> = (0..count).map(|_| dice.face(sides)).collect();
    let mut tape = state.tape.borrow_mut();
    let faces = tape.recorded_faces(count, sides).unwrap_or(seeded);
    tape.note_roll(count, sides, &faces);
    Ok(faces)
}

fn request_draw(state: &HostState, kind: &str, who: &str, spec: &Table) -> mlua::Result<String> {
    let count: i64 = spec.get("count")?;
    let sides: i64 = spec.get("sides")?;
    let faces = roll(state, count, sides)?;
    let mut draws = state.draws.borrow_mut();
    draws.last_id += 1;
    let id = format!("draw-{}", draws.last_id);
    let fields = serde_json::json!({ "id": id, "kind": kind, "who": who, "faces": faces });
    draws.answered.insert(id.clone(), faces);
    drop(draws);
    record_line("draw", &fields)?;
    Ok(id)
}

fn grid_table(lua: &Lua, state: &Rc<HostState>) -> mlua::Result<Table> {
    let grid = lua.create_table()?;
    let size_state = Rc::clone(state);
    grid.set(
        "size",
        lua.create_function(move |_, ()| Ok(size_state.grid().size()))?,
    )?;
    let open_state = Rc::clone(state);
    grid.set(
        "open",
        lua.create_function(move |_, (col, row): (i64, i64)| {
            let grid = open_state.grid();
            Ok(square_on(grid.as_ref(), col, row).is_some_and(|(col, row)| grid.open(col, row)))
        })?,
    )?;
    let height_state = Rc::clone(state);
    grid.set(
        "height",
        lua.create_function(move |_, (col, row): (i64, i64)| {
            let grid = height_state.grid();
            Ok(square_on(grid.as_ref(), col, row).and_then(|(col, row)| grid.height(col, row)))
        })?,
    )?;
    let wall_state = Rc::clone(state);
    grid.set(
        "wall",
        lua.create_function(move |_, squares: (i64, i64, i64, i64)| {
            let grid = wall_state.grid();
            // Nothing passes to or from beyond the grid's edge.
            Ok(square_pair(grid.as_ref(), squares).is_none_or(|(from, to)| grid.wall(from, to)))
        })?,
    )?;
    let cover3d_state = Rc::clone(state);
    grid.set(
        "cover3d",
        lua.create_function(move |_, points: (i64, i64, f64, i64, i64, f64)| {
            let grid = cover3d_state.grid();
            let cover = sight_points(grid.as_ref(), points)?.map_or(
                Cover::Total,
                |(from, from_h, to, to_h)| {
                    let line = (from, from_h.to_bits(), to, to_h.to_bits());
                    cover3d_state
                        .sight_lines
                        .borrow_mut()
                        .cover(line, || grid.cover3d(from, from_h, to, to_h))
                },
            );
            Ok(cover.key())
        })?,
    )?;
    let sight3d_state = Rc::clone(state);
    grid.set(
        "sight3d",
        lua.create_function(move |_, points: (i64, i64, f64, i64, i64, f64)| {
            let grid = sight3d_state.grid();
            Ok(
                sight_points(grid.as_ref(), points)?.is_some_and(|(from, from_h, to, to_h)| {
                    let line = (from, from_h.to_bits(), to, to_h.to_bits());
                    sight3d_state
                        .sight_lines
                        .borrow_mut()
                        .sight(line, || grid.sight3d(from, from_h, to, to_h))
                }),
            )
        })?,
    )?;
    let cover_state = Rc::clone(state);
    grid.set(
        "cover",
        lua.create_function(move |_, squares: (i64, i64, i64, i64)| {
            let grid = cover_state.grid();
            // Nothing can be targeted off the grid.
            let cover = square_pair(grid.as_ref(), squares)
                .map_or(Cover::Total, |(from, to)| grid.cover(from, to));
            Ok(cover.key())
        })?,
    )?;
    let sight_state = Rc::clone(state);
    grid.set(
        "line_of_sight",
        lua.create_function(move |_, squares: (i64, i64, i64, i64)| {
            let grid = sight_state.grid();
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
    if !from_h.is_finite() || !to_h.is_finite() {
        return Err(mlua::Error::runtime(
            "sight heights must be finite numbers of metres",
        ));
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

fn add_event(lua: &Lua, state: &HostState, name: String, payload: Value) -> mlua::Result<()> {
    if name.is_empty() {
        return Err(mlua::Error::runtime("an event needs a name"));
    }
    let payload = match payload {
        Value::Nil => JsonValue::Object(serde_json::Map::new()),
        value => lua.from_value::<JsonValue>(value)?,
    };
    let mut feed = state.feed.borrow_mut();
    feed.push(name, payload, FEED_EVENTS);
    if let Some(event) = feed.newest() {
        state.tape.borrow_mut().note_event(event);
    }
    let mut world = state
        .world
        .try_borrow_mut()
        .map_err(|_| mlua::Error::runtime("the battle world is in use"))?;
    world.set_dynamic_resource(FEED_RESOURCE, feed.as_resource());
    Ok(())
}

/// `host.log`: a script's kind is one word, so its lines split the same way as the host's own.
fn record_line(kind: &str, fields: &JsonValue) -> mlua::Result<()> {
    let is_word = |letter: char| letter.is_ascii_alphanumeric() || "_-.".contains(letter);
    if kind.is_empty() || !kind.chars().all(is_word) {
        return Err(mlua::Error::runtime(format!("invalid log kind '{kind}'")));
    }
    write_line(kind, fields);
    Ok(())
}

/// Writes `BATTLE <head> k=v ...` through the host's audit log, keys in order.
pub(crate) fn write_line(head: &str, fields: &JsonValue) {
    let mut line = format!("BATTLE {head}");
    if let JsonValue::Object(map) = fields {
        let mut keys: Vec<&String> = map.keys().collect();
        keys.sort();
        for key in keys {
            line.push_str(&format!(" {key}={}", field_text(&map[key])));
        }
    }
    df_observe::record_audit_line("BATTLE", line);
}

/// A plain word stays bare; text with spaces, quotes or `=` is JSON-quoted so the line still splits
/// into `key=value` fields.
fn field_text(value: &JsonValue) -> String {
    match value {
        JsonValue::String(text)
            if !text.is_empty()
                && !text
                    .chars()
                    .any(|letter| letter.is_whitespace() || "\"=".contains(letter)) =>
        {
            text.clone()
        }
        other => other.to_string(),
    }
}
