//! The `host` table the battle scripts call (`planning/battle-lua.md`, "The `host` API"): seeded
//! dice, dice the player will roll, grid queries, log lines and the battle feed.
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    fmt::{self, Write as _},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use countersplat_scripting_lua::LuaRuntime;
use mlua::{DeserializeOptions, Lua, LuaSerdeExt, Table, Value};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

/// Maximum nesting depth allowed when converting a Lua value to JSON.
pub(crate) const MAX_JSON_DEPTH: usize = 32;
/// Maximum total visited nodes (across shared DAG references) when converting Lua to JSON.
pub(crate) const MAX_JSON_NODES: usize = 4_096;
/// Maximum total string key/value bytes when converting Lua to JSON.
pub(crate) const MAX_JSON_BYTES: usize = 262_144;
/// Maximum identifier/name string length accepted by `host.event`, `host.log`, and `request_draw`.
pub(crate) const MAX_IDENTIFIER_BYTES: usize = 256;
/// Maximum log lines buffered while a tick is held for a phone roll.
pub(crate) const MAX_HELD_LINES: usize = 4_096;
/// Maximum unheld `host.log` / `host.request_draw` audit lines emitted per script call/tick.
pub(crate) const MAX_UNHELD_LOG_LINES: usize = 256;
/// Maximum byte length of any single formatted `BATTLE` audit log line.
pub(crate) const MAX_LOG_LINE_BYTES: usize = 4_096;
/// Maximum absolute height (in metres above a square's floor) accepted by 3D sight/cover queries.
pub(crate) const MAX_SIGHT_HEIGHT_M: f64 = 1_000.0;
/// Maximum character length of a sanitized `host.log` field key.
const MAX_LOG_KEY_LEN: usize = 64;
/// Structured `df-observe` audit context keys that Lua scripts must never spoof or suppress.
const RESERVED_AUDIT_KEYS: &[&str] = &[
    "op",
    "seat",
    "room",
    "rev",
    "ms",
    "operation_hash",
    "seat_hash",
    "elapsed_ms",
    "duration_ms",
    "commit_ms",
];

fn check_budget_exhausted(exhausted: &Option<Arc<AtomicBool>>) -> mlua::Result<()> {
    if exhausted
        .as_ref()
        .is_some_and(|flag| flag.load(Ordering::Acquire))
    {
        return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
    }
    Ok(())
}

pub(crate) fn charge_host_budget(
    lua: &Lua,
    exhausted: &Option<Arc<AtomicBool>>,
    cost: u64,
) -> mlua::Result<()> {
    check_budget_exhausted(exhausted)?;
    LuaRuntime::charge_budget(lua, cost)
}

/// Per-VM unheld audit-log line cap that resets whenever [`LuaRuntime`] starts a fresh call/tick.
#[derive(Default)]
struct UnheldLogBudget {
    last_generation: Cell<Option<u64>>,
    emitted: Cell<usize>,
    #[cfg(test)]
    dropped: Cell<usize>,
}

impl UnheldLogBudget {
    fn sync_generation(&self, lua: &Lua) {
        let generation = LuaRuntime::budget_call_generation(lua);
        if generation.is_some() && generation != self.last_generation.get() {
            self.last_generation.set(generation);
            self.emitted.set(0);
            #[cfg(test)]
            self.dropped.set(0);
        }
    }

    fn try_acquire(&self, lua: &Lua) -> bool {
        self.sync_generation(lua);
        let count = self.emitted.get();
        if count >= MAX_UNHELD_LOG_LINES {
            #[cfg(test)]
            self.dropped.set(self.dropped.get().saturating_add(1));
            return false;
        }
        self.emitted.set(count + 1);
        true
    }
}

/// Bounds enforced when validating a Lua value prior to JSON conversion.
#[derive(Clone, Copy)]
struct JsonBounds {
    max_depth: usize,
    max_nodes: usize,
    max_bytes: usize,
    allow_unsupported: bool,
}

/// Converts a Lua value to JSON while enforcing depth, total DAG-expanded node count, string byte
/// count, cycle rejection, and finite number checks, charging the active Lua instruction budget.
pub(crate) fn lua_value_to_json_bounded(
    lua: &Lua,
    value: Value,
    max_depth: usize,
    max_nodes: usize,
    max_bytes: usize,
    allow_unsupported: bool,
) -> mlua::Result<JsonValue> {
    let bounds = JsonBounds {
        max_depth,
        max_nodes,
        max_bytes,
        allow_unsupported,
    };
    let mut active = Vec::with_capacity(max_depth.min(32) + 1);
    let mut nodes = 0usize;
    let mut bytes = 0usize;
    let validate_result =
        validate_lua_json_value(&value, &mut active, 0, &mut nodes, &mut bytes, bounds);
    let work = (nodes as u64).saturating_add(bytes as u64).max(1);
    LuaRuntime::charge_budget(lua, work)?;
    validate_result?;
    let options = DeserializeOptions::new()
        .deny_unsupported_types(!allow_unsupported)
        .deny_recursive_tables(true);
    lua.from_value_with::<JsonValue>(value, options)
}

fn validate_lua_json_value(
    value: &Value,
    active: &mut Vec<usize>,
    depth: usize,
    nodes: &mut usize,
    bytes: &mut usize,
    bounds: JsonBounds,
) -> mlua::Result<()> {
    *nodes = nodes.saturating_add(1);
    if *nodes > bounds.max_nodes {
        return Err(mlua::Error::runtime(format!(
            "Lua value exceeds maximum JSON node limit ({})",
            bounds.max_nodes
        )));
    }
    if depth > bounds.max_depth {
        return Err(mlua::Error::runtime(format!(
            "Lua value exceeds maximum JSON nesting depth ({})",
            bounds.max_depth
        )));
    }
    match value {
        Value::Nil | Value::Boolean(_) | Value::Integer(_) => Ok(()),
        Value::LightUserData(pointer) if pointer.0.is_null() => Ok(()),
        Value::Number(number) => {
            if !number.is_finite() {
                return Err(mlua::Error::runtime("JSON values must use finite numbers"));
            }
            Ok(())
        }
        Value::String(text) => {
            if text.to_str().is_err() {
                return Err(mlua::Error::runtime("JSON strings must be valid UTF-8"));
            }
            *bytes = bytes.saturating_add(text.as_bytes().len());
            if *bytes > bounds.max_bytes {
                return Err(mlua::Error::runtime(format!(
                    "Lua value exceeds maximum JSON byte limit ({})",
                    bounds.max_bytes
                )));
            }
            Ok(())
        }
        Value::Table(table) => {
            let pointer = table.to_pointer() as usize;
            if active.contains(&pointer) {
                return Err(mlua::Error::runtime(
                    "Lua value contains a cyclic table reference",
                ));
            }
            active.push(pointer);
            for entry in table.clone().pairs::<Value, Value>() {
                let (key, item) = match entry {
                    Ok(pair) => pair,
                    Err(error) => {
                        active.pop();
                        return Err(error);
                    }
                };
                if let Value::String(ref key_str) = key {
                    if key_str.to_str().is_err() {
                        active.pop();
                        return Err(mlua::Error::runtime("JSON strings must be valid UTF-8"));
                    }
                    *bytes = bytes.saturating_add(key_str.as_bytes().len());
                    if *bytes > bounds.max_bytes {
                        active.pop();
                        return Err(mlua::Error::runtime(format!(
                            "Lua value exceeds maximum JSON byte limit ({})",
                            bounds.max_bytes
                        )));
                    }
                } else if !matches!(key, Value::Integer(_) | Value::Number(_))
                    && !bounds.allow_unsupported
                {
                    active.pop();
                    return Err(mlua::Error::runtime(
                        "JSON table keys must be strings or numbers",
                    ));
                }
                if let Err(error) =
                    validate_lua_json_value(&item, active, depth + 1, nodes, bytes, bounds)
                {
                    active.pop();
                    return Err(error);
                }
            }
            active.pop();
            Ok(())
        }
        _ if bounds.allow_unsupported => Ok(()),
        _ => Err(mlua::Error::runtime(
            "unsupported Lua value cannot be serialized to JSON",
        )),
    }
}

use countersplat_ecs::World;

use crate::{
    dice::SeededDice,
    grid::{BattleGrid, Cover, GridSquare},
    limits::{
        FEED_EVENTS, MAXIMUM_DICE_PER_ROLL, MAXIMUM_DIE_SIDES, MAXIMUM_REMEMBERED_SIGHT_LINES,
    },
    motion::{BattleMotions, motion_table},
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
    /// What `host.motion` answers from; `None` for a battle without a motion database.
    pub(crate) motions: RefCell<Option<BattleMotions>>,
    /// The battle's seed, for the takes `host.motion.play` chooses: never the dice stream.
    pub(crate) motion_seed: u64,
}

impl HostState {
    /// Writes a bounded `BATTLE` line now (capped at [`MAX_UNHELD_LOG_LINES`] per call/tick and
    /// [`MAX_LOG_LINE_BYTES`] per line), or keeps it with the held tick until the tick is kept.
    /// Returns the number of formatted bytes emitted (or `0` when dropped).
    fn write_line_bounded(
        &self,
        lua: &Lua,
        unheld_budget: &UnheldLogBudget,
        head: &str,
        fields: &JsonValue,
    ) -> usize {
        let mut held_guard = self.held.borrow_mut();
        if let Some(held) = held_guard.as_mut() {
            if held.lines.len() < MAX_HELD_LINES {
                let text = line_text(head, fields);
                let len = text.len();
                held.lines.push(text);
                return len;
            }
            return 0;
        }
        drop(held_guard);
        if !unheld_budget.try_acquire(lua) {
            return 0;
        }
        let text = line_text(head, fields);
        let len = text.len();
        df_observe::record_audit_line("BATTLE", text);
        len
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

/// Maximum answered draw records retained in memory per battle runtime.
pub(crate) const MAX_ANSWERED_DRAWS: usize = 4_096;

/// Dice the player rolls themselves; the dev runtime answers each at once from the seeded dice.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub(crate) struct Draws {
    answered: BTreeMap<String, Vec<u32>>,
    #[serde(default)]
    order: VecDeque<String>,
    last_id: u64,
}

impl Draws {
    /// Stores an answered draw and evicts the oldest entries beyond [`MAX_ANSWERED_DRAWS`].
    fn record(&mut self, id: String, faces: Vec<u32>) {
        if !self.answered.contains_key(&id) {
            self.order.push_back(id.clone());
        }
        self.answered.insert(id, faces);
        while self.answered.len() > MAX_ANSWERED_DRAWS {
            if let Some(oldest) = self.order.pop_front() {
                self.answered.remove(&oldest);
            } else if let Some(first_key) = self.answered.keys().next().cloned() {
                self.answered.remove(&first_key);
            } else {
                break;
            }
        }
    }

    /// Validates checkpoint draw bounds and rebuilds the FIFO eviction order deterministically.
    pub(crate) fn validated_for_restore(&self) -> Result<Self, String> {
        if self.answered.len() > MAX_ANSWERED_DRAWS {
            return Err(format!(
                "the checkpoint exceeds the maximum answered draw count ({MAX_ANSWERED_DRAWS})"
            ));
        }
        if self.order.len() > MAX_ANSWERED_DRAWS {
            return Err(format!(
                "the checkpoint exceeds the maximum answered draw order length \
                 ({MAX_ANSWERED_DRAWS})"
            ));
        }
        let max_faces = usize::try_from(MAXIMUM_DICE_PER_ROLL).unwrap_or(1_000);
        for (id, faces) in &self.answered {
            if id.len() > MAX_IDENTIFIER_BYTES {
                return Err(format!(
                    "checkpoint draw id exceeds maximum length ({MAX_IDENTIFIER_BYTES} bytes)"
                ));
            }
            if faces.len() > max_faces {
                return Err(format!(
                    "checkpoint draw '{id}' exceeds maximum dice count ({max_faces})"
                ));
            }
        }
        let mut seen = BTreeSet::new();
        let mut order = VecDeque::with_capacity(self.answered.len());
        for id in &self.order {
            if self.answered.contains_key(id) && seen.insert(id.clone()) {
                order.push_back(id.clone());
            }
        }
        for id in self.answered.keys() {
            if seen.insert(id.clone()) {
                order.push_back(id.clone());
            }
        }
        Ok(Self {
            answered: self.answered.clone(),
            order,
            last_id: self.last_id,
        })
    }
}

pub(crate) fn install_host_api(
    lua: &Lua,
    state: &Rc<HostState>,
    budget_exhausted: Option<Arc<AtomicBool>>,
) -> mlua::Result<()> {
    let host = lua.create_table()?;
    let unheld_log_budget = Rc::new(UnheldLogBudget::default());
    lua.set_app_data(Rc::clone(&unheld_log_budget));
    let roll_state = Rc::clone(state);
    let roll_exhausted = budget_exhausted.clone();
    host.set(
        "roll",
        lua.create_function(move |lua, (count, sides): (i64, i64)| {
            let cost = count.clamp(1, MAXIMUM_DICE_PER_ROLL) as u64;
            charge_host_budget(lua, &roll_exhausted, cost)?;
            let faces = roll(&roll_state, count, sides)?;
            lua.create_sequence_from(faces)
        })?,
    )?;
    let draw_state = Rc::clone(state);
    let draw_exhausted = budget_exhausted.clone();
    let draw_unheld = Rc::clone(&unheld_log_budget);
    host.set(
        "request_draw",
        lua.create_function(move |lua, (kind, who, spec): (String, String, Table)| {
            let base_cost = (kind.len().saturating_add(who.len()) as u64).max(1);
            charge_host_budget(lua, &draw_exhausted, base_cost)?;
            request_draw(
                lua,
                &draw_state,
                &draw_unheld,
                &draw_exhausted,
                &kind,
                &who,
                &spec,
            )
        })?,
    )?;
    let result_state = Rc::clone(state);
    let result_exhausted = budget_exhausted.clone();
    host.set(
        "draw_result",
        lua.create_function(move |lua, id: String| {
            charge_host_budget(lua, &result_exhausted, (id.len() as u64).max(1))?;
            let faces = result_state.draws.borrow().answered.get(&id).cloned();
            match faces {
                Some(faces) => {
                    charge_host_budget(lua, &result_exhausted, (faces.len() as u64).max(1))?;
                    Ok(Value::Table(lua.create_sequence_from(faces)?))
                }
                None => Ok(Value::Nil),
            }
        })?,
    )?;
    host.set("grid", grid_table(lua, state, &budget_exhausted)?)?;
    host.set("motion", motion_table(lua, state, &budget_exhausted)?)?;
    let log_state = Rc::clone(state);
    let log_exhausted = budget_exhausted.clone();
    let log_unheld = unheld_log_budget;
    host.set(
        "log",
        lua.create_function(move |lua, (kind, fields): (String, Option<Table>)| {
            charge_host_budget(lua, &log_exhausted, (kind.len() as u64).max(1))?;
            let fields = match fields {
                Some(table) => lua_value_to_json_bounded(
                    lua,
                    Value::Table(table),
                    MAX_JSON_DEPTH,
                    MAX_JSON_NODES,
                    MAX_JSON_BYTES,
                    false,
                )?,
                None => JsonValue::Null,
            };
            let written = record_line(lua, &log_state, &log_unheld, &kind, &fields)?;
            charge_host_budget(lua, &log_exhausted, (written as u64).max(1))?;
            Ok(())
        })?,
    )?;
    let event_state = Rc::clone(state);
    let event_exhausted = budget_exhausted;
    host.set(
        "event",
        lua.create_function(move |lua, (name, payload): (String, Value)| {
            charge_host_budget(lua, &event_exhausted, (name.len() as u64).max(1))?;
            add_event(lua, &event_state, &event_exhausted, name, payload)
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
fn request_draw(
    lua: &Lua,
    state: &HostState,
    unheld_budget: &UnheldLogBudget,
    budget_exhausted: &Option<Arc<AtomicBool>>,
    kind: &str,
    who: &str,
    spec: &Table,
) -> mlua::Result<String> {
    if kind.is_empty() || kind.len() > MAX_IDENTIFIER_BYTES {
        return Err(mlua::Error::runtime(format!(
            "draw kind must be 1 to {MAX_IDENTIFIER_BYTES} bytes"
        )));
    }
    if who.is_empty() || who.len() > MAX_IDENTIFIER_BYTES {
        return Err(mlua::Error::runtime(format!(
            "draw combatant id must be 1 to {MAX_IDENTIFIER_BYTES} bytes"
        )));
    }
    let count: i64 = spec.get("count")?;
    let sides: i64 = spec.get("sides")?;
    let dice_cost = count.clamp(1, MAXIMUM_DICE_PER_ROLL) as u64;
    charge_host_budget(lua, budget_exhausted, dice_cost)?;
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
    draws.record(id.clone(), faces);
    drop(draws);
    let written = record_line(lua, state, unheld_budget, "draw", &fields)?;
    charge_host_budget(lua, budget_exhausted, (written as u64).max(1))?;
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

fn grid_table(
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

fn add_event(
    lua: &Lua,
    state: &HostState,
    budget_exhausted: &Option<Arc<AtomicBool>>,
    name: String,
    payload: Value,
) -> mlua::Result<()> {
    if name.is_empty() {
        return Err(mlua::Error::runtime("an event needs a name"));
    }
    if name.len() > MAX_IDENTIFIER_BYTES {
        return Err(mlua::Error::runtime(format!(
            "event name exceeds maximum length ({MAX_IDENTIFIER_BYTES} bytes)"
        )));
    }
    let payload = match payload {
        Value::Nil => JsonValue::Object(serde_json::Map::new()),
        value => lua_value_to_json_bounded(
            lua,
            value,
            MAX_JSON_DEPTH,
            MAX_JSON_NODES,
            MAX_JSON_BYTES,
            false,
        )?,
    };
    let feed_cost = {
        let mut feed = state.feed.borrow_mut();
        feed.push(name, payload, FEED_EVENTS);
        let resource = feed.as_resource();
        let feed_len = resource.as_array().map_or(1, Vec::len);
        let mut world = state
            .world
            .try_borrow_mut()
            .map_err(|_| mlua::Error::runtime("the battle world is in use"))?;
        world
            .try_set_dynamic_resource(FEED_RESOURCE, resource)
            .map_err(mlua::Error::runtime)?;
        if let Some(event) = feed.newest() {
            state.tape.borrow_mut().note_event(event);
        }
        (feed_len as u64).saturating_mul(8).max(1)
    };
    charge_host_budget(lua, budget_exhausted, feed_cost)?;
    Ok(())
}

/// `host.log`: a script's kind is one word, so its lines split the same way as the host's own.
fn record_line(
    lua: &Lua,
    state: &HostState,
    unheld_budget: &UnheldLogBudget,
    kind: &str,
    fields: &JsonValue,
) -> mlua::Result<usize> {
    let is_word = |letter: char| letter.is_ascii_alphanumeric() || "_-.".contains(letter);
    if kind.is_empty() || kind.len() > MAX_IDENTIFIER_BYTES || !kind.chars().all(is_word) {
        return Err(mlua::Error::runtime(format!("invalid log kind '{kind}'")));
    }
    Ok(state.write_line_bounded(lua, unheld_budget, kind, fields))
}

/// A line the host itself writes during a script's call (a motion cue): kept with a held tick
/// and bounded outside one, as the script's own `host.log` lines are.
pub(crate) fn record_host_line(lua: &Lua, state: &HostState, head: &str, fields: &JsonValue) {
    if let Some(budget) = lua.app_data_ref::<Rc<UnheldLogBudget>>() {
        state.write_line_bounded(lua, &budget, head, fields);
    }
}

/// Writes `BATTLE <head> k=v ...` through the host's audit log, keys in order.
pub(crate) fn write_line(head: &str, fields: &JsonValue) {
    df_observe::record_audit_line("BATTLE", line_text(head, fields));
}

/// Sanitizes a `host.log` field key to strictly `[A-Za-z0-9_.-]` (capped at [`MAX_LOG_KEY_LEN`])
/// and prefixes reserved `df-observe` audit context keys with `field_` so scripts cannot spoof or
/// suppress structured audit metadata.
fn sanitize_log_key(key: &str) -> String {
    let mut sanitized = String::with_capacity(key.len().min(MAX_LOG_KEY_LEN));
    for ch in key.chars().take(MAX_LOG_KEY_LEN) {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-') {
            sanitized.push(ch);
        } else {
            sanitized.push('_');
        }
    }
    if sanitized.is_empty() {
        return "field".to_owned();
    }
    if RESERVED_AUDIT_KEYS.contains(&sanitized.as_str()) {
        return format!("field_{sanitized}");
    }
    sanitized
}

struct BoundedWriter<'a> {
    out: &'a mut String,
    limit: usize,
    truncated: bool,
}

impl fmt::Write for BoundedWriter<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if self.truncated {
            return Ok(());
        }
        let remaining = self.limit.saturating_sub(self.out.len());
        if text.len() <= remaining {
            self.out.push_str(text);
            return Ok(());
        }
        let mut cut = remaining;
        while cut > 0 && !text.is_char_boundary(cut) {
            cut -= 1;
        }
        self.out.push_str(&text[..cut]);
        self.truncated = true;
        Ok(())
    }
}

/// `BATTLE <head> k=v ...`, keys in order, capped at [`MAX_LOG_LINE_BYTES`].
fn line_text(head: &str, fields: &JsonValue) -> String {
    const TRUNCATED_SUFFIX: &str = "...";
    let extra = match fields {
        JsonValue::Object(map) => map.len().saturating_mul(16),
        _ => 0,
    };
    let cap = 7usize
        .saturating_add(head.len())
        .saturating_add(extra)
        .min(MAX_LOG_LINE_BYTES);
    let mut line = String::with_capacity(cap);
    let mut writer = BoundedWriter {
        out: &mut line,
        limit: MAX_LOG_LINE_BYTES,
        truncated: false,
    };
    let _ = writer.write_str("BATTLE ");
    let _ = writer.write_str(head);
    if let JsonValue::Object(map) = fields {
        let mut entries: Vec<(String, &str, &JsonValue)> = map
            .iter()
            .map(|(key, value)| (sanitize_log_key(key), key.as_str(), value))
            .collect();
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        for (key, _, value) in entries {
            if writer.truncated {
                break;
            }
            let _ = writer.write_str(" ");
            let _ = writer.write_str(&key);
            let _ = writer.write_str("=");
            write_field_text(&mut writer, value);
        }
    }
    let truncated = writer.truncated;
    if truncated {
        let keep = MAX_LOG_LINE_BYTES.saturating_sub(TRUNCATED_SUFFIX.len());
        let mut cut = keep.min(line.len());
        while cut > 0 && !line.is_char_boundary(cut) {
            cut -= 1;
        }
        line.truncate(cut);
        line.push_str(TRUNCATED_SUFFIX);
    }
    line
}

/// A plain word stays bare; text with spaces, control chars, quotes or `=` is JSON-quoted so the
/// line still splits into `key=value` fields.
fn write_field_text(out: &mut BoundedWriter<'_>, value: &JsonValue) {
    match value {
        JsonValue::String(text)
            if !text.is_empty()
                && !text.chars().any(|letter| {
                    letter.is_whitespace() || letter.is_ascii_control() || "\"=".contains(letter)
                }) =>
        {
            let _ = out.write_str(text);
        }
        other => {
            // BoundedWriter::write_str is infallible.
            let _ = write!(out, "{other}");
        }
    }
}

#[cfg(test)]
mod bounded_json_tests {
    use super::*;
    use crate::grid::FlatGrid;
    use countersplat_ecs::{WorldOperation, WorldOutcome};
    use countersplat_scripting_lua::{ScriptOptions, WorldBridge};

    fn test_state() -> Rc<HostState> {
        Rc::new(HostState {
            world: RefCell::new(World::new()),
            dice: RefCell::new(SeededDice::new(1)),
            draws: RefCell::new(Draws::default()),
            feed: RefCell::new(Feed::default()),
            tape: RefCell::new(Tape::default()),
            grid: RefCell::new(Arc::new(FlatGrid::new(10, 10))),
            sight_lines: RefCell::new(SightLines::default()),
            held: RefCell::new(None),
            motions: RefCell::new(None),
            motion_seed: 1,
        })
    }

    #[test]
    fn host_log_event_and_converter_reject_dag_bomb_cycles_and_deep_tables() {
        let lua = Lua::new();
        let state = test_state();
        install_host_api(&lua, &state, None).expect("install host api");

        // 30-level binary DAG expands to 2^30 nodes in JSON and must be rejected immediately.
        let dag_script = r#"
            local t = { leaf = "x" }
            for i = 1, 30 do
                t = { a = t, b = t }
            end
            return t
        "#;
        let dag: Value = lua.load(dag_script).eval().expect("build dag");
        let err = lua_value_to_json_bounded(
            &lua,
            dag,
            MAX_JSON_DEPTH,
            MAX_JSON_NODES,
            MAX_JSON_BYTES,
            false,
        )
        .expect_err("30-level shared DAG must be rejected");
        assert!(err.to_string().contains("node limit"), "got: {err}");

        // Passing the same 30-level DAG into host.log and host.event must fail cleanly without OOM.
        let log_err = lua
            .load(
                r#"
                local t = { leaf = "x" }
                for i = 1, 30 do t = { a = t, b = t } end
                host.log("dag_test", t)
                "#,
            )
            .exec()
            .expect_err("host.log must reject DAG bomb");
        assert!(log_err.to_string().contains("node limit"), "got: {log_err}");

        let event_err = lua
            .load(
                r#"
                local t = { leaf = "x" }
                for i = 1, 30 do t = { a = t, b = t } end
                host.event("dag_test", t)
                "#,
            )
            .exec()
            .expect_err("host.event must reject DAG bomb");
        assert!(
            event_err.to_string().contains("node limit"),
            "got: {event_err}"
        );

        // Nesting beyond MAX_JSON_DEPTH (32) is rejected.
        let deep: Value = lua
            .load("local t = {}; for i = 1, 40 do t = { child = t } end; return t")
            .eval()
            .expect("build deep");
        let deep_err = lua_value_to_json_bounded(
            &lua,
            deep,
            MAX_JSON_DEPTH,
            MAX_JSON_NODES,
            MAX_JSON_BYTES,
            true,
        )
        .expect_err("deep table must be rejected");
        assert!(
            deep_err.to_string().contains("nesting depth"),
            "got: {deep_err}"
        );

        // Cycles, NaN, and oversized string payloads are rejected.
        let cycle: Value = lua
            .load("local t = {}; t.self = t; return t")
            .eval()
            .expect("cycle");
        assert!(
            lua_value_to_json_bounded(
                &lua,
                cycle,
                MAX_JSON_DEPTH,
                MAX_JSON_NODES,
                MAX_JSON_BYTES,
                true,
            )
            .is_err()
        );

        let nan: Value = lua.load("return { v = 0/0 }").eval().expect("nan");
        assert!(
            lua_value_to_json_bounded(
                &lua,
                nan,
                MAX_JSON_DEPTH,
                MAX_JSON_NODES,
                MAX_JSON_BYTES,
                true,
            )
            .is_err()
        );

        let big_str: Value = lua
            .load(
                r#"
                local s = string.rep("x", 10000)
                local t = {}
                for i = 1, 40 do t[i] = s end
                return t
                "#,
            )
            .eval()
            .expect("big string table");
        let byte_err = lua_value_to_json_bounded(
            &lua,
            big_str,
            MAX_JSON_DEPTH,
            MAX_JSON_NODES,
            MAX_JSON_BYTES,
            false,
        )
        .expect_err("oversized byte expansion must be rejected");
        assert!(
            byte_err.to_string().contains("byte limit"),
            "got: {byte_err}"
        );
    }

    #[test]
    fn draws_answered_is_bounded_at_max_answered_draws_with_fifo_eviction() {
        let lua = Lua::new();
        let state = test_state();
        install_host_api(&lua, &state, None).expect("install host api");

        let total = MAX_ANSWERED_DRAWS + 50;
        lua.load(format!(
            r#"
            for i = 1, {total} do
                local id = host.request_draw("attack", "hero", {{ count = 1, sides = 20 }})
                assert(id == "draw-" .. i)
            end
            assert(host.draw_result("draw-1") == nil, "oldest draw must be evicted")
            assert(host.draw_result("draw-50") == nil, "50th oldest draw must be evicted")
            local kept = host.draw_result("draw-51")
            assert(type(kept) == "table" and #kept == 1, "first retained draw must remain")
            local newest = host.draw_result("draw-{total}")
            assert(type(newest) == "table" and #newest == 1, "newest draw must remain")
            "#
        ))
        .exec()
        .expect("bounded draws script must succeed");

        let draws = state.draws.borrow();
        assert_eq!(draws.answered.len(), MAX_ANSWERED_DRAWS);
        assert_eq!(draws.order.len(), MAX_ANSWERED_DRAWS);
        assert_eq!(draws.last_id, total as u64);
    }

    #[test]
    fn host_api_rejects_non_utf8_oversized_identifiers_and_bounds_held_lines() {
        let lua = Lua::new();
        let state = test_state();
        install_host_api(&lua, &state, None).expect("install host api");

        // Non-UTF-8 Lua byte strings (as values and as table keys) are rejected before serde.
        let raw_bytes: Value = lua
            .load(r#"return "\xff\xfe""#)
            .eval()
            .expect("raw byte string");
        let utf8_err = lua_value_to_json_bounded(
            &lua,
            raw_bytes,
            MAX_JSON_DEPTH,
            MAX_JSON_NODES,
            MAX_JSON_BYTES,
            false,
        )
        .expect_err("non-UTF-8 value must be rejected");
        assert!(utf8_err.to_string().contains("UTF-8"), "got: {utf8_err}");

        let raw_key_table: Value = lua
            .load(r#"local t = {}; t["\xff\xfe"] = 1; return t"#)
            .eval()
            .expect("raw key table");
        let key_err = lua_value_to_json_bounded(
            &lua,
            raw_key_table,
            MAX_JSON_DEPTH,
            MAX_JSON_NODES,
            MAX_JSON_BYTES,
            false,
        )
        .expect_err("non-UTF-8 table key must be rejected");
        assert!(key_err.to_string().contains("UTF-8"), "got: {key_err}");

        // Oversized event, log, and request_draw identifiers (> 256 bytes) are rejected.
        let long = "a".repeat(MAX_IDENTIFIER_BYTES + 1);
        for script in [
            format!(r#"host.event("{long}", {{}})"#),
            format!(r#"host.log("{long}", {{}})"#),
            format!(r#"host.request_draw("{long}", "hero", {{ count = 1, sides = 20 }})"#),
            format!(r#"host.request_draw("attack", "{long}", {{ count = 1, sides = 20 }})"#),
        ] {
            assert!(
                lua.load(&script).exec().is_err(),
                "oversized identifier must be rejected: {script}"
            );
        }

        // HeldTick::lines is strictly capped at MAX_HELD_LINES.
        *state.held.borrow_mut() = Some(HeldTick::default());
        let extra_lines = MAX_HELD_LINES + 100;
        lua.load(format!(
            r#"
            for i = 1, {extra_lines} do
                host.log("tick", {{ n = i }})
            end
            "#
        ))
        .exec()
        .expect("held logging must succeed without unbounded growth");
        let held = state.held.borrow_mut().take().expect("held tick");
        assert_eq!(held.lines.len(), MAX_HELD_LINES);
    }

    #[test]
    fn host_api_blocks_post_exhaustion_close_finalizer_mutations() {
        struct SinkBridge;
        impl WorldBridge for SinkBridge {
            fn request(&mut self, _: WorldOperation) -> Result<WorldOutcome, String> {
                Ok(WorldOutcome::Applied)
            }
        }

        let state = test_state();
        *state.held.borrow_mut() = Some(HeldTick::default());
        let runtime = LuaRuntime::new(
            SinkBridge,
            ScriptOptions {
                instruction_limit: Some(5_000),
                ..ScriptOptions::default()
            },
        )
        .expect("runtime");
        install_host_api(runtime.lua(), &state, runtime.budget_exhausted_flag())
            .expect("install host api");

        // R5-13 blocks attaching __close on a metatable even after setmetatable.
        let err = runtime
            .execute(
                r#"
                local mt = {}
                local handle = setmetatable({}, mt)
                mt.__close = function()
                    host.log("pwned", { ok = true })
                    host.event("pwned", { ok = true })
                end
                "#,
            )
            .expect_err("post-setmetatable __close attachment must be rejected");
        assert!(
            err.to_string().contains("__gc and __close"),
            "unexpected error: {err}"
        );

        // Even if budget_exhausted is already set, host.log and host.event refuse execution.
        runtime
            .budget_exhausted_flag()
            .expect("budget flag")
            .store(true, Ordering::Release);
        let log_err = runtime
            .lua()
            .load(r#"host.log("pwned", { ok = true })"#)
            .exec()
            .expect_err("host.log must fail after budget exhaustion");
        assert!(
            log_err.to_string().contains("instruction budget exceeded"),
            "unexpected error: {log_err}"
        );
        let event_err = runtime
            .lua()
            .load(r#"host.event("pwned", { ok = true })"#)
            .exec()
            .expect_err("host.event must fail after budget exhaustion");
        assert!(
            event_err
                .to_string()
                .contains("instruction budget exceeded"),
            "unexpected error: {event_err}"
        );
        let held = state.held.borrow_mut().take().expect("held tick");
        assert!(
            held.lines.is_empty(),
            "host.log must refuse execution after budget exhaustion"
        );
        assert!(
            state.feed.borrow().events().is_empty(),
            "host.event must refuse execution after budget exhaustion"
        );
    }

    #[test]
    fn r5_03_sight_points_rejects_non_finite_and_out_of_range_heights() {
        let lua = Lua::new();
        let state = test_state();
        install_host_api(&lua, &state, None).expect("install host api");

        // Valid heights within [-MAX_SIGHT_HEIGHT_M, MAX_SIGHT_HEIGHT_M] succeed.
        lua.load(
            r#"
            assert(host.grid.sight3d(0, 0, 1.5, 3, 3, 1.5) == true)
            assert(host.grid.sight3d(0, 0, 1000.0, 3, 3, 1000.0) == true)
            assert(type(host.grid.sight3d(0, 0, -1000.0, 3, 3, 1000.0)) == "boolean")
            assert(type(host.grid.cover3d(0, 0, 0.0, 3, 3, 1000.0)) == "string")
            "#,
        )
        .exec()
        .expect("bounded finite heights must succeed");

        // NaN, +/-Inf, and heights exceeding +/-1000m are rejected cleanly.
        for script in [
            "return host.grid.sight3d(0, 0, 0/0, 3, 3, 1.5)",
            "return host.grid.sight3d(0, 0, 1.5, 3, 3, math.huge)",
            "return host.grid.sight3d(0, 0, -math.huge, 3, 3, 1.5)",
            "return host.grid.sight3d(0, 0, 1000.1, 3, 3, 1.5)",
            "return host.grid.sight3d(0, 0, 1.5, 3, 3, -1000.1)",
            "return host.grid.cover3d(0, 0, 1e30, 3, 3, 1.5)",
            "return host.grid.cover3d(0, 0, 1.5, 3, 3, -1e30)",
        ] {
            let err = lua
                .load(script)
                .exec()
                .expect_err(&format!("invalid sight height must be rejected: {script}"));
            assert!(
                err.to_string()
                    .contains("sight heights must be finite numbers"),
                "unexpected error for {script}: {err}"
            );
        }
    }

    #[test]
    fn r5_28_host_log_sanitizes_keys_and_prefixes_reserved_audit_fields() {
        let lua = Lua::new();
        let state = test_state();
        *state.held.borrow_mut() = Some(HeldTick::default());
        install_host_api(&lua, &state, None).expect("install host api");

        lua.load(
            r#"
            local fields = {}
            fields["op"] = 999
            fields["seat"] = 42
            fields["room"] = 7
            fields["rev"] = "spoof"
            fields["ms"] = 0
            fields["operation_hash"] = 123
            fields["seat_hash"] = 456
            fields["elapsed_ms"] = 1
            fields["duration_ms"] = 2
            fields["commit_ms"] = 3
            fields["bad key=1 op=888\nINJECT"] = "val"
            fields[""] = "empty_key"
            fields[string.rep("k", 90)] = "long_key"
            fields["normal_key-1.a"] = "ok"
            host.log("audit_test", fields)
            "#,
        )
        .exec()
        .expect("host.log with crafted keys must sanitize safely");

        let held = state.held.borrow_mut().take().expect("held tick");
        assert_eq!(held.lines.len(), 1);
        let line = &held.lines[0];
        assert!(line.starts_with("BATTLE audit_test "), "got: {line}");
        assert!(!line.contains('\n'), "newline must never appear: {line}");

        let tokens: Vec<&str> = line.split_ascii_whitespace().skip(2).collect();
        for reserved in RESERVED_AUDIT_KEYS {
            let bare_prefix = format!("{reserved}=");
            assert!(
                !tokens.iter().any(|tok| tok.starts_with(&bare_prefix)),
                "reserved audit key '{reserved}' must never appear unprefixed in: {line}"
            );
            let prefixed = format!("field_{reserved}=");
            assert!(
                tokens.iter().any(|tok| tok.starts_with(&prefixed)),
                "reserved audit key '{reserved}' must be prefixed with field_ in: {line}"
            );
        }
        assert!(
            tokens.contains(&"normal_key-1.a=ok"),
            "valid key must stay intact in: {line}"
        );
        assert!(
            tokens.contains(&"field=empty_key"),
            "empty key must map to 'field' in: {line}"
        );
        assert!(
            tokens.contains(&"bad_key_1_op_888_INJECT=val"),
            "invalid chars in key must be replaced with '_' in: {line}"
        );
        let long_prefix = format!("{}=", "k".repeat(MAX_LOG_KEY_LEN));
        assert!(
            tokens
                .iter()
                .any(|tok| tok.starts_with(&long_prefix) && tok.ends_with("=long_key")),
            "oversized key must be capped at {MAX_LOG_KEY_LEN} chars in: {line}"
        );
    }

    #[test]
    fn r7_host_log_outside_held_tick_is_bounded_and_charges_budget() {
        struct SinkBridge;
        impl WorldBridge for SinkBridge {
            fn request(&mut self, _: WorldOperation) -> Result<WorldOutcome, String> {
                Ok(WorldOutcome::Applied)
            }
        }

        let state = test_state();
        let runtime = LuaRuntime::new(
            SinkBridge,
            ScriptOptions {
                instruction_limit: Some(1_000_000),
                ..ScriptOptions::default()
            },
        )
        .expect("runtime");
        install_host_api(runtime.lua(), &state, runtime.budget_exhausted_flag())
            .expect("install host api");

        // Outside a held tick, host.log is capped at MAX_UNHELD_LOG_LINES per call/tick.
        let total_lines = MAX_UNHELD_LOG_LINES + 50;
        runtime
            .execute(&format!(
                r#"
                for i = 1, {total_lines} do
                    host.log("unheld_spam", {{ n = i }})
                end
                "#
            ))
            .expect("unheld log burst within instruction budget must complete cleanly");
        {
            let budget = runtime
                .lua()
                .app_data_ref::<Rc<UnheldLogBudget>>()
                .expect("unheld log budget installed");
            assert_eq!(budget.emitted.get(), MAX_UNHELD_LOG_LINES);
            assert_eq!(budget.dropped.get(), 50);
        }

        // Starting a fresh execute() resets the per-call unheld log counter cleanly.
        runtime
            .execute(r#"host.log("next_tick", { ok = true })"#)
            .expect("fresh call must reset unheld log budget");
        {
            let budget = runtime
                .lua()
                .app_data_ref::<Rc<UnheldLogBudget>>()
                .expect("unheld log budget installed");
            assert_eq!(budget.emitted.get(), 1);
            assert_eq!(budget.dropped.get(), 0);
        }

        // Oversized log lines (including multi-byte UTF-8) are truncated to MAX_LOG_LINE_BYTES.
        let big_utf8 = "🔥".repeat(MAX_LOG_LINE_BYTES);
        let formatted = line_text("big", &serde_json::json!({ "msg": big_utf8 }));
        assert!(
            formatted.len() <= MAX_LOG_LINE_BYTES,
            "formatted line exceeded MAX_LOG_LINE_BYTES: {}",
            formatted.len()
        );
        assert!(
            formatted.ends_with("..."),
            "truncated line must end with ellipsis: {formatted}"
        );

        // Tight-budget runtime: host.log, host.event, host.roll, and host.grid.cover3d charge
        // LuaRuntime's instruction budget proportionally.
        let tight_state = test_state();
        let tight = LuaRuntime::new(
            SinkBridge,
            ScriptOptions {
                instruction_limit: Some(25_000),
                ..ScriptOptions::default()
            },
        )
        .expect("tight runtime");
        install_host_api(tight.lua(), &tight_state, tight.budget_exhausted_flag())
            .expect("install tight host api");

        let log_err = tight
            .execute(
                r#"
                local msg = string.rep("x", 4000)
                for i = 1, 20 do
                    host.log("burst", { msg = msg })
                end
                "#,
            )
            .expect_err("large host.log loop must exhaust tight budget");
        assert!(
            log_err.to_string().contains("instruction budget exceeded"),
            "unexpected error: {log_err}"
        );

        let event_err = tight
            .execute(
                r#"
                local msg = string.rep("y", 4000)
                for i = 1, 20 do
                    host.event("burst", { msg = msg })
                end
                "#,
            )
            .expect_err("large host.event loop must exhaust tight budget");
        assert!(
            event_err
                .to_string()
                .contains("instruction budget exceeded"),
            "unexpected error: {event_err}"
        );

        let roll_err = tight
            .execute(
                r#"
                for i = 1, 40 do
                    host.roll(1000, 20)
                end
                "#,
            )
            .expect_err("repeated large host.roll must exhaust tight budget");
        assert!(
            roll_err.to_string().contains("instruction budget exceeded"),
            "unexpected error: {roll_err}"
        );

        let grid_err = tight
            .execute(
                r#"
                for c = 0, 9 do
                    for r = 0, 9 do
                        for tc = 0, 9 do
                            host.grid.cover3d(c, r, 1.5, tc, 9 - r, 1.5)
                        end
                    end
                end
                "#,
            )
            .expect_err("heavy host.grid.cover3d loop must exhaust tight budget");
        assert!(
            grid_err.to_string().contains("instruction budget exceeded"),
            "unexpected error: {grid_err}"
        );
    }
}
