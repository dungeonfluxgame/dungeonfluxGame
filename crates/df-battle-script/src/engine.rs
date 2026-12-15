//! One Lua VM beside one ECS world on the owner thread: the `ecs` bridge, the `host` API, `require`
//! through `package.path`, and module reload. Script errors come back as Lua's text, which starts
//! with the file and line.
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, atomic::Ordering},
};

use mlua::{Function, IntoLuaMulti, LuaSerdeExt, Table};

use countersplat_ecs::{Value, World, WorldOperation, WorldOutcome};
use countersplat_scripting_lua::{LuaRuntime, ScriptOptions, WorldBridge};

use crate::{
    checkpoint::{self, BattleCheckpoint},
    dice::SeededDice,
    grid::BattleGrid,
    host_api::{
        Draws, HostState, MAX_JSON_BYTES, MAX_JSON_DEPTH, MAX_JSON_NODES, SightLines,
        install_host_api, lua_value_to_json_bounded,
    },
    limits::{INSTRUCTION_BUDGET, MEMORY_LIMIT_BYTES},
    modules::{MODULE_PATHS, find_module},
    motion::BattleMotions,
    snapshot::Feed,
    trace::Tape,
};

const LOADER: &str = include_str!("loader.lua");

/// Serves the `ecs` bridge from the world on this thread; each request borrows it only briefly.
struct WorldAccess(Rc<HostState>);

impl WorldBridge for WorldAccess {
    fn request(&mut self, operation: WorldOperation) -> Result<WorldOutcome, String> {
        self.0
            .world
            .try_borrow_mut()
            .map_err(|_| "the battle world is in use".to_owned())?
            .apply_operation(operation)
    }
}

/// Why a saved file's reload failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReloadFailure {
    /// The file did not load (a syntax or load error, an unreadable file): the last good code of
    /// its modules still runs until it loads cleanly.
    NotLoaded(String),
    /// Its modules loaded, then the rules' reload hook (`turns.reloaded`) failed: a later fully
    /// good reload of any file runs the hook again and resolves it.
    HookFailed(String),
}

impl ReloadFailure {
    /// The error as the log and the snapshot show it.
    pub(crate) fn message(&self) -> &str {
        match self {
            Self::NotLoaded(message) | Self::HookFailed(message) => message,
        }
    }
}

pub(crate) struct Engine {
    runtime: LuaRuntime,
    state: Rc<HostState>,
    internals: Table,
    /// Cached `internals.tick` handle so each tick avoids a Lua table lookup.
    tick_fn: Function,
    /// Passed to the loader's `tick`, which hands it each `tactics.choose` answer.
    note_decision: Function,
    root: PathBuf,
    seed: u64,
    reset_resources: Vec<(&'static str, Value)>,
}

impl Engine {
    /// A VM with every module unloaded and an empty world. `reset_resources` are written into the
    /// world after each reset, before the battle starts. `motions` is what `host.motion` answers
    /// from (`None`: the battle runs without a motion database).
    pub(crate) fn new(
        root: &Path,
        seed: u64,
        grid: Arc<dyn BattleGrid>,
        reset_resources: Vec<(&'static str, Value)>,
        motions: Option<BattleMotions>,
    ) -> Result<Self, String> {
        let state = Rc::new(HostState {
            world: RefCell::new(World::new()),
            dice: RefCell::new(SeededDice::new(seed)),
            draws: RefCell::new(Draws::default()),
            feed: RefCell::new(Feed::default()),
            tape: RefCell::new(Tape::default()),
            grid: RefCell::new(grid),
            sight_lines: RefCell::new(SightLines::default()),
            held: RefCell::new(None),
            motions: RefCell::new(motions),
            motion_seed: seed,
        });
        let options = ScriptOptions {
            memory_limit_bytes: Some(MEMORY_LIMIT_BYTES),
            instruction_limit: Some(INSTRUCTION_BUDGET),
            ..ScriptOptions::default()
        };
        let runtime = LuaRuntime::new(WorldAccess(Rc::clone(&state)), options)
            .map_err(|error| script_message(&error))?;
        let internals =
            install_globals(&runtime, root, &state).map_err(|error| script_message(&error))?;
        let tick_fn: Function = internals
            .get("tick")
            .map_err(|error| script_message(&error))?;
        let note_decision =
            decision_note(&runtime, &state).map_err(|error| script_message(&error))?;
        let engine = Self {
            runtime,
            state,
            internals,
            tick_fn,
            note_decision,
            root: root.to_path_buf(),
            seed,
            reset_resources,
        };
        engine.reset_world();
        Ok(engine)
    }

    pub(crate) fn state(&self) -> &HostState {
        &self.state
    }

    /// An empty world, the dice back at the seed, no draws and an empty feed. Loaded modules stay.
    pub(crate) fn reset_world(&self) {
        let mut world = World::new();
        for (name, value) in &self.reset_resources {
            world.set_dynamic_resource(name, value.clone());
        }
        *self.state.world.borrow_mut() = world;
        *self.state.dice.borrow_mut() = SeededDice::new(self.seed);
        *self.state.draws.borrow_mut() = Draws::default();
        *self.state.feed.borrow_mut() = Feed::default();
    }

    /// `turns.start(require("encounter"))`.
    pub(crate) fn start(&self) -> Result<(), String> {
        self.call_internal("start", ())
    }

    /// One `turns.tick()`.
    pub(crate) fn tick(&self) -> Result<(), String> {
        self.runtime
            .call(&self.tick_fn, self.note_decision.clone())
            .map_err(|error| script_message(&error))
    }

    /// The world, dice, draws and feed as they are now.
    pub(crate) fn checkpoint(&self, started: bool) -> BattleCheckpoint {
        checkpoint::capture(&self.state, started)
    }

    /// Puts the world, dice, draws and feed back as `saved` holds them. Loaded modules stay.
    pub(crate) fn restore(&self, saved: &BattleCheckpoint) -> Result<(), String> {
        checkpoint::restore(&self.state, saved)
    }

    /// Reloads a saved or deleted file and the modules that required it, then lets the scripts
    /// rebuild from the reloaded data (`turns.reloaded`); returns how many modules reloaded (0 for
    /// a file no module came from, and for a data file the rules do not require). A file that
    /// fails keeps the last good modules running.
    pub(crate) fn reload_file(&self, file: &str) -> Result<u64, ReloadFailure> {
        let path = self.root.join(file);
        let source = if path.exists() {
            Some(std::fs::read_to_string(&path).map_err(|error| {
                ReloadFailure::NotLoaded(format!("{file}: could not be read: {error}"))
            })?)
        } else {
            None
        };
        if file.ends_with(".json") {
            return source.map_or(Ok(0), |source| {
                serde_json::from_str::<Value>(&source)
                    .map(|_| 0)
                    .map_err(|error| {
                        ReloadFailure::NotLoaded(format!(
                            "{file}:{}:{}: {error}",
                            error.line(),
                            error.column()
                        ))
                    })
            });
        }
        let (reloaded, outcome, refresh_error): (bool, mlua::Value, Option<String>) = self
            .call_internal_returning("reload", (file, source))
            .map_err(ReloadFailure::NotLoaded)?;
        if !reloaded {
            return Err(ReloadFailure::NotLoaded(
                outcome
                    .to_string()
                    .unwrap_or_else(|error| script_message(&error)),
            ));
        }
        let count = outcome
            .as_integer()
            .and_then(|count| u64::try_from(count).ok())
            .ok_or_else(|| {
                ReloadFailure::NotLoaded(format!("{file}: the loader returned no module count"))
            })?;
        match refresh_error {
            Some(error) => Err(ReloadFailure::HookFailed(format!(
                "{file}: {count} modules reloaded, then turns.reloaded failed: {error}"
            ))),
            None => Ok(count),
        }
    }

    /// The rules' answer to host question `name` with `args` (`rules.query`).
    pub(crate) fn query(
        &self,
        name: &str,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let lua = self.runtime.lua();
        let args = lua.to_value(args).map_err(|error| script_message(&error))?;
        let answer: mlua::Value = self.call_internal_returning("query", (name, args))?;
        lua_value_to_json_bounded(
            lua,
            answer,
            MAX_JSON_DEPTH,
            MAX_JSON_NODES,
            MAX_JSON_BYTES,
            true,
        )
        .map_err(|error| script_message(&error))
    }

    /// Spawns a combatant into the running battle (`rules.add_combatant`).
    pub(crate) fn add_combatant(
        &self,
        entry: &serde_json::Value,
        side: &str,
    ) -> Result<serde_json::Value, String> {
        let lua = self.runtime.lua();
        let entry = lua
            .to_value(entry)
            .map_err(|error| script_message(&error))?;
        let answer: mlua::Value = self.call_internal_returning("add_combatant", (entry, side))?;
        lua_value_to_json_bounded(
            lua,
            answer,
            MAX_JSON_DEPTH,
            MAX_JSON_NODES,
            MAX_JSON_BYTES,
            true,
        )
        .map_err(|error| script_message(&error))
    }

    /// Removes a combatant from the running battle (`rules.remove_combatant`).
    pub(crate) fn remove_combatant(&self, id: &str) -> Result<serde_json::Value, String> {
        let lua = self.runtime.lua();
        let answer: mlua::Value = self.call_internal_returning("remove_combatant", id)?;
        lua_value_to_json_bounded(
            lua,
            answer,
            MAX_JSON_DEPTH,
            MAX_JSON_NODES,
            MAX_JSON_BYTES,
            true,
        )
        .map_err(|error| script_message(&error))
    }

    /// Runs a Lua file's top level as a chunk named after the file, returning what it returns.
    #[cfg(test)]
    pub(crate) fn run_file<R: mlua::FromLuaMulti>(
        &self,
        file: &str,
        source: &str,
    ) -> Result<R, String> {
        let chunk = self
            .runtime
            .lua()
            .load(source)
            .set_name(format!("@{file}"))
            .into_function()
            .map_err(|error| script_message(&error))?;
        self.runtime
            .call(&chunk, ())
            .map_err(|error| script_message(&error))
    }

    /// The Lua test runner's `t.grid`.
    #[cfg(test)]
    pub(crate) fn replace_grid(&self, grid: Arc<dyn BattleGrid>) {
        *self.state.grid.borrow_mut() = grid;
        *self.state.sight_lines.borrow_mut() = SightLines::default();
    }

    /// The Lua test runner's `t.motions`.
    #[cfg(test)]
    pub(crate) fn replace_motions(&self, motions: BattleMotions) {
        *self.state.motions.borrow_mut() = Some(motions);
    }

    /// Calls a Lua function with a fresh instruction budget.
    #[cfg(test)]
    pub(crate) fn call(&self, function: &Function) -> Result<(), String> {
        self.runtime
            .call(function, ())
            .map_err(|error| script_message(&error))
    }

    fn call_internal(&self, name: &str, args: impl IntoLuaMulti) -> Result<(), String> {
        self.call_internal_returning(name, args)
    }

    fn call_internal_returning<R: mlua::FromLuaMulti>(
        &self,
        name: &str,
        args: impl IntoLuaMulti,
    ) -> Result<R, String> {
        let function: Function = self
            .internals
            .get(name)
            .map_err(|error| script_message(&error))?;
        self.runtime
            .call(&function, args)
            .map_err(|error| script_message(&error))
    }
}

/// Installs `package`, `require` and `host`; returns the loader's internal functions.
fn install_globals(
    runtime: &LuaRuntime,
    root: &Path,
    state: &Rc<HostState>,
) -> mlua::Result<Table> {
    let lua = runtime.lua();
    let budget_exhausted = runtime.budget_exhausted_flag();
    let package = lua.create_table()?;
    package.set("path", MODULE_PATHS.join(";"))?;
    package.set("loaded", lua.create_table()?)?;
    lua.globals().set("package", package)?;
    install_host_api(lua, state, budget_exhausted.clone())?;
    let module_root = root.to_path_buf();
    let find_exhausted = budget_exhausted;
    let find = lua.create_function(move |_, name: String| {
        if find_exhausted
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
        {
            return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
        }
        let module = find_module(&module_root, &name).map_err(mlua::Error::runtime)?;
        Ok((module.file, module.source))
    })?;
    let loader = lua
        .load(LOADER)
        .set_name("=battle_loader")
        .into_function()?;
    runtime.call(&loader, find)
}

/// `note(combatant, action)`: puts a decision on the tape. An action that is not plain data is
/// kept with its functions left out; one that cannot be read at all is kept as the reason.
fn decision_note(runtime: &LuaRuntime, state: &Rc<HostState>) -> mlua::Result<Function> {
    let state = Rc::clone(state);
    let exhausted = runtime.budget_exhausted_flag();
    runtime.lua().create_function(
        move |lua, (combatant, action): (mlua::String, mlua::Value)| {
            if exhausted
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Acquire))
            {
                return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
            }
            if !state.tape.borrow().is_active() {
                return Ok(());
            }
            let combatant = combatant.to_string_lossy();
            let action = lua_value_to_json_bounded(
                lua,
                action,
                MAX_JSON_DEPTH,
                MAX_JSON_NODES,
                MAX_JSON_BYTES,
                true,
            )
            .unwrap_or_else(|error| {
                Value::String(format!("unreadable action: {}", script_message(&error)))
            });
            state.tape.borrow_mut().note_decision(combatant, action);
            Ok(())
        },
    )
}

/// Lua's own text for a script error, without mlua's wrapping.
pub(crate) fn script_message(error: &mlua::Error) -> String {
    match error {
        mlua::Error::RuntimeError(message) => message.clone(),
        mlua::Error::SyntaxError { message, .. } => message.clone(),
        mlua::Error::CallbackError { traceback, cause } => {
            format!("{}\n{traceback}", script_message(cause))
        }
        mlua::Error::WithContext { context, cause } => {
            format!("{context}: {}", script_message(cause))
        }
        other => other.to_string(),
    }
}
