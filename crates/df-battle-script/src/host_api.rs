//! The `host` table the battle scripts call (`planning/battle-lua.md`, "The `host` API"): seeded
//! dice, dice the player will roll, grid queries, log lines and the battle feed.
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    rc::Rc,
    sync::Arc,
};

use mlua::{Lua, LuaSerdeExt, Table, Value};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use countersplat_ecs::World;

use crate::{
    dice::SeededDice,
    grid::{BattleGrid, Cover, GridSquare},
    limits::{
        FEED_EVENTS, MAXIMUM_DICE_PER_ROLL, MAXIMUM_DIE_SIDES, MAXIMUM_REMEMBERED_SIGHT_LINES,
    },
    snapshot::{FEED_RESOURCE, Feed},
    trace::Tape,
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
    /// The tick that may wait for a phone's dice, while one runs (`crate::battle`).
    pub(crate) held: RefCell<Option<HeldTick>>,
}

impl HostState {
    /// Writes a `BATTLE` line now, or keeps it with the held tick until the tick is kept.
    fn write_line(&self, head: &str, fields: &JsonValue) {
        let line = line_text(head, fields);
        match self.held.borrow_mut().as_mut() {
            Some(held) => held.lines.push(line),
            None => df_observe::record_audit_line("BATTLE", line),
        }
    }
}

/// The ECS resource of phone control (`scripts/hand.lua`). Besides the scripts' fields it holds
/// `rolled[id]`, written by the host when a phone rolls, and `draw_waiting`, the draw a phone is
/// asked to roll (`crate::battle`).
pub(crate) const HAND_RESOURCE: &str = "battle.hand";

/// A tick run while a phone plays a hero: its log lines wait for its end, and the first draw a
/// phone must roll stops it, to be undone and played again once the phone has rolled.
#[derive(Debug, Default)]
pub(crate) struct HeldTick {
    pub(crate) lines: Vec<String>,
    pub(crate) pending: Option<PendingDraw>,
}

/// A draw for a phone-played hero that has not rolled yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingDraw {
    /// The hero's combatant id.
    pub(crate) who: String,
    /// The draw's kind as the rules name it (`attack`, `damage`, `save`).
    pub(crate) kind: String,
    pub(crate) count: u32,
    pub(crate) sides: u32,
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
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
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
                Some(faces) => Ok(Value::Table(
                    lua.create_sequence_from(faces.iter().copied())?,
                )),
                None => Ok(Value::Nil),
            }
        })?,
    )?;
    host.set("grid", grid_table(lua, state)?)?;
    let log_state = Rc::clone(state);
    host.set(
        "log",
        lua.create_function(move |lua, (kind, fields): (String, Option<Table>)| {
            let fields = match fields {
                Some(table) => lua.from_value::<JsonValue>(Value::Table(table))?,
                None => JsonValue::Null,
            };
            record_line(&log_state, &kind, &fields)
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
    let (count, sides) = dice_spec(count, sides)?;
    let mut dice = state.dice.borrow_mut();
    // The seed is always drawn, so the stream stays in step when recorded faces are given out.
    let seeded: Vec<u32> = (0..count).map(|_| dice.face(sides)).collect();
    let mut tape = state.tape.borrow_mut();
    let faces = tape.recorded_faces(count, sides).unwrap_or(seeded);
    tape.note_roll(count, sides, &faces);
    Ok(faces)
}

/// A roll's dice count and sides, checked.
fn dice_spec(count: i64, sides: i64) -> mlua::Result<(u32, u32)> {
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
    Ok((count, sides))
}

/// A hero's dice. In a held tick, a phone-played hero that has not rolled stops the tick here:
/// the draw is kept for the phone and the tick is undone (`crate::battle`).
fn request_draw(state: &HostState, kind: &str, who: &str, spec: &Table) -> mlua::Result<String> {
    let count: i64 = spec.get("count")?;
    let sides: i64 = spec.get("sides")?;
    if phone_must_roll(state, who)? {
        let (count, sides) = dice_spec(count, sides)?;
        if let Some(held) = state.held.borrow_mut().as_mut() {
            held.pending.get_or_insert_with(|| PendingDraw {
                who: who.to_owned(),
                kind: kind.to_owned(),
                count,
                sides,
            });
        }
        return Err(mlua::Error::runtime(format!(
            "{who}'s {kind} draw waits for its phone"
        )));
    }
    let faces = roll(state, count, sides)?;
    let mut draws = state.draws.borrow_mut();
    draws.last_id += 1;
    let id = format!("draw-{}", draws.last_id);
    let fields = serde_json::json!({ "id": id, "kind": kind, "who": who, "faces": faces });
    draws.answered.insert(id.clone(), faces);
    drop(draws);
    record_line(state, "draw", &fields)?;
    Ok(id)
}

/// Whether `who`'s draw must wait for its phone: a tick is held, a phone plays `who`, and it has
/// not rolled for this tick.
fn phone_must_roll(state: &HostState, who: &str) -> mlua::Result<bool> {
    if state.held.borrow().is_none() {
        return Ok(false);
    }
    let world = state
        .world
        .try_borrow()
        .map_err(|_| mlua::Error::runtime("the battle world is in use"))?;
    let Some(hand) = world.get_dynamic_resource(HAND_RESOURCE) else {
        return Ok(false);
    };
    let controlled = hand
        .get("controlled")
        .and_then(|controlled| controlled.get(who))
        .and_then(JsonValue::as_bool)
        == Some(true);
    let rolled = hand
        .get("rolled")
        .and_then(|rolled| rolled.get(who))
        .is_some_and(|stamp| !stamp.is_null());
    Ok(controlled && !rolled)
}

fn grid_table(lua: &Lua, state: &Rc<HostState>) -> mlua::Result<Table> {
    let grid = lua.create_table()?;
    let size_state = Rc::clone(state);
    grid.set(
        "size",
        lua.create_function(move |_, ()| Ok(size_state.grid.borrow().size()))?,
    )?;
    let open_state = Rc::clone(state);
    grid.set(
        "open",
        lua.create_function(move |_, (col, row): (i64, i64)| {
            let grid = open_state.grid.borrow();
            Ok(square_on(grid.as_ref(), col, row).is_some_and(|(col, row)| grid.open(col, row)))
        })?,
    )?;
    let height_state = Rc::clone(state);
    grid.set(
        "height",
        lua.create_function(move |_, (col, row): (i64, i64)| {
            let grid = height_state.grid.borrow();
            Ok(square_on(grid.as_ref(), col, row).and_then(|(col, row)| grid.height(col, row)))
        })?,
    )?;
    let wall_state = Rc::clone(state);
    grid.set(
        "wall",
        lua.create_function(move |_, squares: (i64, i64, i64, i64)| {
            let grid = wall_state.grid.borrow();
            // Nothing passes to or from beyond the grid's edge.
            Ok(square_pair(grid.as_ref(), squares).is_none_or(|(from, to)| grid.wall(from, to)))
        })?,
    )?;
    let cover3d_state = Rc::clone(state);
    grid.set(
        "cover3d",
        lua.create_function(move |_, points: (i64, i64, f64, i64, i64, f64)| {
            let grid = cover3d_state.grid.borrow();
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
            let grid = sight3d_state.grid.borrow();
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
            let grid = cover_state.grid.borrow();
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
fn record_line(state: &HostState, kind: &str, fields: &JsonValue) -> mlua::Result<()> {
    let is_word = |letter: char| letter.is_ascii_alphanumeric() || "_-.".contains(letter);
    if kind.is_empty() || !kind.chars().all(is_word) {
        return Err(mlua::Error::runtime(format!("invalid log kind '{kind}'")));
    }
    state.write_line(kind, fields);
    Ok(())
}

/// Writes `BATTLE <head> k=v ...` through the host's audit log, keys in order.
pub(crate) fn write_line(head: &str, fields: &JsonValue) {
    df_observe::record_audit_line("BATTLE", line_text(head, fields));
}

/// `BATTLE <head> k=v ...`, keys in order.
fn line_text(head: &str, fields: &JsonValue) -> String {
    let extra = match fields {
        JsonValue::Object(map) => map.len() * 16,
        _ => 0,
    };
    let mut line = String::with_capacity(7 + head.len() + extra);
    line.push_str("BATTLE ");
    line.push_str(head);
    if let JsonValue::Object(map) = fields {
        let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
        keys.sort_unstable();
        for key in keys {
            line.push(' ');
            line.push_str(key);
            line.push('=');
            write_field_text(&mut line, &map[key]);
        }
    }
    line
}

/// A plain word stays bare; text with spaces, quotes or `=` is JSON-quoted so the line still splits
/// into `key=value` fields.
fn write_field_text(out: &mut String, value: &JsonValue) {
    match value {
        JsonValue::String(text)
            if !text.is_empty()
                && !text
                    .chars()
                    .any(|letter| letter.is_whitespace() || "\"=".contains(letter)) =>
        {
            out.push_str(text);
        }
        other => {
            // Writing to a String is infallible.
            let _ = write!(out, "{other}");
        }
    }
}
