//! The `host` table the battle scripts call (`planning/battle-lua.md`, "The `host` API"): seeded
//! dice, dice the player will roll, grid queries, log lines and the battle feed.

mod dice;
mod grid;
mod json;
mod logging;
#[cfg(test)]
mod tests;

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use countersplat_ecs::World;
use countersplat_scripting_lua::LuaRuntime;
use mlua::{Lua, Table, Value};
use serde_json::Value as JsonValue;

use crate::{
    dice::SeededDice,
    grid::BattleGrid,
    limits::MAXIMUM_DICE_PER_ROLL,
    motion::{BattleMotions, motion_table},
    snapshot::Feed,
    trace::Tape,
};

pub(crate) use self::dice::{Draws, HeldTick, PendingDraw};
pub(crate) use self::grid::SightLines;
pub(crate) use self::json::lua_value_to_json_bounded;
pub(crate) use self::logging::{record_host_line, write_line};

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
/// The ECS resource of phone control (`scripts/hand.lua`). Besides the scripts' fields it holds
/// `rolled[id]`, written by the host when a phone rolls, and `draw_waiting`, the draw a phone is
/// asked to roll (`crate::battle`).
pub(crate) const HAND_RESOURCE: &str = "battle.hand";
/// Maximum answered draw records retained in memory per battle runtime.
pub(crate) const MAX_ANSWERED_DRAWS: usize = 4_096;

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

pub(crate) fn install_host_api(
    lua: &Lua,
    state: &Rc<HostState>,
    budget_exhausted: Option<Arc<AtomicBool>>,
) -> mlua::Result<()> {
    let host = lua.create_table()?;
    let unheld_log_budget = Rc::new(logging::UnheldLogBudget::default());
    lua.set_app_data(Rc::clone(&unheld_log_budget));
    let roll_state = Rc::clone(state);
    let roll_exhausted = budget_exhausted.clone();
    host.set(
        "roll",
        lua.create_function(move |lua, (count, sides): (i64, i64)| {
            let cost = count.clamp(1, MAXIMUM_DICE_PER_ROLL) as u64;
            charge_host_budget(lua, &roll_exhausted, cost)?;
            let faces = dice::roll(&roll_state, count, sides)?;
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
            dice::request_draw(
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
    host.set("grid", grid::grid_table(lua, state, &budget_exhausted)?)?;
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
            let written = logging::record_line(lua, &log_state, &log_unheld, &kind, &fields)?;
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
            logging::add_event(lua, &event_state, &event_exhausted, name, payload)
        })?,
    )?;
    lua.globals().set("host", host)
}
