use crate::WorldBridge;
use countersplat_ecs::{Entity, WorldOperation, WorldOutcome};
use mlua::{
    FromLuaMulti, Function, HookTriggers, IntoLuaMulti, Lua, LuaOptions, LuaSerdeExt, StdLib,
    Table, Value, VmState,
};
use serde_json::Value as JsonValue;
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    rc::Rc,
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const SYSTEMS: &str = "countersplat.lua.systems";
const HANDLERS: &str = "countersplat.lua.handlers";
const HOOK_INTERVAL: u32 = 1_000;
const DEFAULT_WALL_CLOCK_LIMIT: Duration = Duration::from_secs(5);
const MAX_LOAD_CHUNK_BYTES: usize = 1_048_576;
const MAX_PATTERN_SUBJECT_BYTES: usize = 65_536;
const MAX_COMPLEX_PATTERN_SUBJECT_BYTES: usize = 256;
const MAX_STRING_ARITHMETIC_BYTES: usize = 64;
const MAX_PATTERN_BYTES: usize = 256;
const MAX_PATTERN_QUANTIFIERS: usize = 4;
const MAX_PATTERN_UNBOUNDED_QUANTIFIERS: usize = 3;
const MAX_PATTERN_BACKTRACK_WORK: u64 = 250_000;
const MAX_PATTERN_CAPTURES: usize = 16;
const MAX_JSON_INPUT_BYTES: usize = 262_144;
const JSON_NODE_OVERHEAD_BYTES: usize = 16;
const MAX_IDENTIFIER_BYTES: usize = 256;
const MAX_REGISTERED_SYSTEMS: usize = 2_048;
const MAX_EVENT_HANDLER_CHANNELS: usize = 1_024;
const MAX_EVENT_HANDLERS_PER_CHANNEL: usize = 1_024;
const MAX_TABLE_OP_LEN: i64 = 65_536;
const MAX_TABLE_UNPACK_LEN: i64 = 1_024;
const MAX_TABLE_PACK_ARGS: usize = 1_024;
const MAX_CHAR_ARGS: usize = 4_096;
const MAX_FORMAT_ARGS: usize = 256;
type Bridge = Rc<RefCell<Box<dyn WorldBridge>>>;
// Readers hold an immutable snapshot; registration copies only while a pass is active.
type SystemOrder = Rc<RefCell<Rc<Vec<String>>>>;

/// Per-VM execution controls. Set an option to None to remove that limit.
///
/// Instruction limits are approximate, checked every 1,000 Lua instructions,
/// and reset for each host call. They do not bound time spent in host callbacks
/// or waiting for another thread.
#[derive(Clone, Debug)]
pub struct ScriptOptions {
    /// Maximum memory used by the Lua allocator.
    pub memory_limit_bytes: Option<usize>,
    /// Approximate Lua instruction budget per host call.
    pub instruction_limit: Option<u64>,
    /// Wall-clock deadline per host call (`None` disables the wall-clock limit).
    pub wall_clock_limit: Option<Duration>,
    /// Maximum number of pending commands submitted to a [crate::ScriptWorker].
    pub worker_queue_capacity: usize,
}

impl Default for ScriptOptions {
    fn default() -> Self {
        Self {
            memory_limit_bytes: Some(64 * 1024 * 1024),
            instruction_limit: Some(10_000_000),
            wall_clock_limit: Some(DEFAULT_WALL_CLOCK_LIMIT),
            worker_queue_capacity: 64,
        }
    }
}

struct BudgetState {
    remaining: Option<Rc<Cell<u64>>>,
    exhausted: Arc<AtomicBool>,
    deadline_exceeded: Rc<Cell<bool>>,
    hook_tightened: Rc<Cell<bool>>,
    deadline: Rc<Cell<Option<Instant>>>,
    wall_clock_limit: Cell<Option<Duration>>,
    call_generation: Rc<Cell<u64>>,
    limit: Option<u64>,
}

#[derive(Clone)]
struct BudgetTracker {
    remaining: Option<Rc<Cell<u64>>>,
    exhausted: Arc<AtomicBool>,
    deadline_exceeded: Rc<Cell<bool>>,
    hook_tightened: Rc<Cell<bool>>,
    deadline: Rc<Cell<Option<Instant>>>,
    call_generation: Rc<Cell<u64>>,
}

impl BudgetTracker {
    fn budget_error(&self) -> mlua::Error {
        if self.deadline_exceeded.get() {
            mlua::Error::runtime("Lua wall-clock deadline exceeded")
        } else {
            mlua::Error::runtime("Lua instruction budget exceeded")
        }
    }

    fn is_exhausted(&self) -> bool {
        if self.exhausted.load(Ordering::Acquire) {
            return true;
        }
        if let Some(deadline) = self.deadline.get() {
            if Instant::now() >= deadline {
                self.deadline_exceeded.set(true);
                self.exhausted.store(true, Ordering::Release);
                return true;
            }
        }
        false
    }

    fn check(&self) -> mlua::Result<()> {
        if self.is_exhausted() {
            return Err(self.budget_error());
        }
        Ok(())
    }

    fn check_with_lua(&self, lua: &Lua) -> mlua::Result<()> {
        if self.is_exhausted() {
            if !self.hook_tightened.replace(true) {
                let _ = install_exhausted_hook(
                    lua,
                    Arc::clone(&self.exhausted),
                    Rc::clone(&self.deadline_exceeded),
                );
            }
            return Err(self.budget_error());
        }
        Ok(())
    }

    fn charge(&self, lua: &Lua, cost: u64) -> mlua::Result<()> {
        self.check_with_lua(lua)?;
        if let Some(rem) = &self.remaining {
            let left = rem.get();
            let next = left.saturating_sub(cost.max(1));
            rem.set(next);
            if next == 0 {
                self.exhausted.store(true, Ordering::Release);
                if !self.hook_tightened.replace(true) {
                    let _ = install_exhausted_hook(
                        lua,
                        Arc::clone(&self.exhausted),
                        Rc::clone(&self.deadline_exceeded),
                    );
                }
                return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
            }
        }
        Ok(())
    }
}

struct DeadlineGuard<'a> {
    deadline: &'a Cell<Option<Instant>>,
}

impl Drop for DeadlineGuard<'_> {
    fn drop(&mut self) {
        self.deadline.set(None);
    }
}

/// A thread-local Lua VM and its bridge to the ECS owner.
///
/// Construct this inside its owner thread or use [crate::ScriptWorker], which
/// constructs it there for you. The Lua VM is intentionally not Send.
pub struct LuaRuntime {
    lua: Lua,
    system_order: SystemOrder,
    budget: BudgetState,
}

impl LuaRuntime {
    /// Create a runtime using the supplied world bridge and execution controls.
    pub fn new(bridge: impl WorldBridge + 'static, options: ScriptOptions) -> mlua::Result<Self> {
        if options.instruction_limit == Some(0)
            || options.memory_limit_bytes == Some(0)
            || options.wall_clock_limit == Some(Duration::ZERO)
            || options.worker_queue_capacity == 0
        {
            return Err(mlua::Error::runtime(
                "script limits must be greater than zero",
            ));
        }
        // Coroutine hooks are separate in Lua, so do not expose coroutines
        // while relying on the main-thread instruction hook.
        let lua = Lua::new_with(
            StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH,
            LuaOptions::default(),
        )?;
        if let Some(limit) = options.memory_limit_bytes {
            lua.set_memory_limit(limit)?;
        }
        let globals = lua.globals();
        // These base-library functions can access the host filesystem, write to stderr, or
        // trigger finalizers.
        globals.set("dofile", Value::Nil)?;
        globals.set("loadfile", Value::Nil)?;
        globals.set("collectgarbage", Value::Nil)?;
        globals.set("warn", Value::Nil)?;
        lua.set_named_registry_value(SYSTEMS, lua.create_table()?)?;
        lua.set_named_registry_value(HANDLERS, lua.create_table()?)?;
        let budget_remaining = options
            .instruction_limit
            .map(|limit| Rc::new(Cell::new(limit)));
        let budget_exhausted = Arc::new(AtomicBool::new(false));
        let deadline_exceeded = Rc::new(Cell::new(false));
        let hook_tightened = Rc::new(Cell::new(false));
        let deadline = Rc::new(Cell::new(None));
        let call_generation = Rc::new(Cell::new(0u64));
        let tracker = BudgetTracker {
            remaining: budget_remaining.clone(),
            exhausted: Arc::clone(&budget_exhausted),
            deadline_exceeded: Rc::clone(&deadline_exceeded),
            hook_tightened: Rc::clone(&hook_tightened),
            deadline: Rc::clone(&deadline),
            call_generation: Rc::clone(&call_generation),
        };
        lua.set_app_data(tracker.clone());
        harden_base_globals(&lua, &globals, &tracker)?;
        wrap_load_sandbox(&lua, &globals, &tracker)?;
        wrap_metatable_sandbox(&lua, &globals, &tracker)?;
        wrap_pcall_budget_guard(&lua, &globals, &tracker)?;
        harden_string_patterns(&lua, &globals, &tracker)?;
        harden_table_ops(&lua, &globals, &tracker)?;
        harden_utf8_ops(&lua, &globals, &tracker)?;
        lua.array_metatable().raw_set("__metatable", "protected")?;
        let order = Rc::new(RefCell::new(Rc::new(Vec::new())));
        let bridge: Bridge = Rc::new(RefCell::new(Box::new(bridge)));
        install_ecs_api(&lua, &bridge, &order, &tracker)?;
        lua.load(include_str!("engine_api.lua"))
            .set_name("engine_api")
            .exec()?;
        let budget = BudgetState {
            remaining: budget_remaining,
            exhausted: budget_exhausted,
            deadline_exceeded,
            hook_tightened,
            deadline,
            wall_clock_limit: Cell::new(options.wall_clock_limit),
            call_generation,
            limit: options.instruction_limit,
        };
        let runtime = Self {
            lua,
            system_order: order,
            budget,
        };
        runtime.sync_instruction_hook()?;
        Ok(runtime)
    }

    fn sync_instruction_hook(&self) -> mlua::Result<()> {
        if self.budget.limit.is_some() || self.budget.wall_clock_limit.get().is_some() {
            install_instruction_hook(
                &self.lua,
                self.budget.remaining.clone(),
                Arc::clone(&self.budget.exhausted),
                Rc::clone(&self.budget.deadline_exceeded),
                Rc::clone(&self.budget.hook_tightened),
                Rc::clone(&self.budget.deadline),
            )
        } else {
            self.lua.remove_hook();
            Ok(())
        }
    }

    fn reset_budget(&self) {
        if let (Some(rem), Some(limit)) = (&self.budget.remaining, self.budget.limit) {
            rem.set(limit);
        }
        self.budget.exhausted.store(false, Ordering::Release);
        self.budget.deadline_exceeded.set(false);
        self.budget.deadline.set(
            self.budget
                .wall_clock_limit
                .get()
                .and_then(|limit| Instant::now().checked_add(limit)),
        );
        self.budget
            .call_generation
            .set(self.budget.call_generation.get().wrapping_add(1));
        if self.budget.hook_tightened.replace(false) {
            let _ = self.sync_instruction_hook();
        }
    }

    fn begin_call(&self) -> DeadlineGuard<'_> {
        self.reset_budget();
        DeadlineGuard {
            deadline: &self.budget.deadline,
        }
    }

    /// Override the per-call wall-clock deadline (`None` disables the wall-clock limit).
    pub fn set_wall_clock_limit(&self, limit: Option<Duration>) -> mlua::Result<()> {
        if limit == Some(Duration::ZERO) {
            return Err(mlua::Error::runtime(
                "wall-clock limit must be greater than zero",
            ));
        }
        self.budget.wall_clock_limit.set(limit);
        self.sync_instruction_hook()
    }

    /// Charge work performed by a host-installed Rust callback against this VM's active
    /// instruction budget and wall-clock deadline.
    ///
    /// No-op on standalone `mlua::Lua` instances that were not constructed via [`LuaRuntime`].
    pub fn charge_budget(lua: &Lua, units: u64) -> mlua::Result<()> {
        let tracker = lua.app_data_ref::<BudgetTracker>().as_deref().cloned();
        if let Some(tracker) = tracker {
            tracker.charge(lua, units)?;
        }
        Ok(())
    }

    /// Check whether this VM's instruction budget or wall-clock deadline has been exceeded.
    pub fn check_budget(lua: &Lua) -> mlua::Result<()> {
        let tracker = lua.app_data_ref::<BudgetTracker>().as_deref().cloned();
        if let Some(tracker) = tracker {
            tracker.check_with_lua(lua)?;
        }
        Ok(())
    }

    /// Monotonic call generation incremented on every [`LuaRuntime`] budget reset.
    pub fn budget_call_generation(lua: &Lua) -> Option<u64> {
        lua.app_data_ref::<BudgetTracker>()
            .map(|tracker| tracker.call_generation.get())
    }

    /// Whether the active instruction budget or wall-clock deadline has been exhausted.
    pub fn is_budget_exhausted(&self) -> bool {
        if self.budget.exhausted.load(Ordering::Acquire) {
            return true;
        }
        if let Some(deadline) = self.budget.deadline.get() {
            if Instant::now() >= deadline {
                self.budget.deadline_exceeded.set(true);
                self.budget.exhausted.store(true, Ordering::Release);
                return true;
            }
        }
        false
    }

    /// Shared atomic flag set when this runtime's instruction budget or wall-clock deadline is
    /// exhausted.
    ///
    /// Hosts installing custom Lua callbacks can check this flag at callback entry to block
    /// post-exhaustion side effects (such as `<close>` finalizers running during stack unwind).
    pub fn budget_exhausted_flag(&self) -> Option<Arc<AtomicBool>> {
        if self.budget.limit.is_some() || self.budget.wall_clock_limit.get().is_some() {
            Some(Arc::clone(&self.budget.exhausted))
        } else {
            None
        }
    }

    fn finish_call<R>(&self, result: mlua::Result<R>) -> mlua::Result<R> {
        if self.is_budget_exhausted() {
            if self.budget.deadline_exceeded.get() {
                return Err(mlua::Error::runtime("Lua wall-clock deadline exceeded"));
            }
            return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
        }
        result
    }

    /// Execute a script in the VM's persistent global environment.
    pub fn execute(&self, source: &str) -> mlua::Result<()> {
        let _guard = self.begin_call();
        let result = self.lua.load(source).set_name("script").exec();
        self.finish_call(result)
    }

    /// System names in their registration order.
    pub fn systems(&self) -> Vec<String> {
        self.system_order.borrow().as_ref().clone()
    }

    /// Run one named system. The callback receives delta time in seconds.
    pub fn run_system(&self, name: &str, dt: f64) -> mlua::Result<()> {
        validate_dt(dt)?;
        let _guard = self.begin_call();
        let systems: Table = self.lua.named_registry_value(SYSTEMS)?;
        let callback: Option<Function> = systems.get(name)?;
        let result = callback
            .ok_or_else(|| mlua::Error::runtime(format!("unknown Lua system '{name}'")))?
            .call(dt);
        self.finish_call(result)
    }

    /// Run a snapshot of registered system names in registration order.
    ///
    /// Systems removed during a run are skipped; newly registered systems run
    /// on the next call. A failure stops the current pass and is returned.
    pub fn run_systems(&self, dt: f64) -> mlua::Result<()> {
        validate_dt(dt)?;
        let _guard = self.begin_call();
        let names = Rc::clone(&self.system_order.borrow());
        let systems: Table = self.lua.named_registry_value(SYSTEMS)?;
        for name in names.iter() {
            let callback: Option<Function> = systems.get(name.as_str())?;
            if let Some(callback) = callback {
                self.finish_call(callback.call::<()>(dt))?;
            }
        }
        self.finish_call(Ok(()))
    }

    /// Deliver a host event to all registered Lua callbacks, in registration order.
    ///
    /// The handler list is snapshotted before dispatch. This does not consume
    /// ECS event queues; use the Lua ecs.drain API for those.
    pub fn dispatch(&self, name: &str, payload: &JsonValue) -> mlua::Result<()> {
        let _guard = self.begin_call();
        let handlers: Table = self.lua.named_registry_value(HANDLERS)?;
        let Some(list) = handlers.get::<Option<Table>>(name)? else {
            return Ok(());
        };
        let callbacks = list
            .sequence_values::<Function>()
            .collect::<mlua::Result<Vec<_>>>()?;
        for callback in callbacks {
            let arg = self.lua.to_value(payload)?;
            self.finish_call(callback.call::<()>(arg))?;
        }
        self.finish_call(Ok(()))
    }

    /// The VM, for a host that installs its own globals beside `ecs` and `engine`.
    ///
    /// DungeonFlux addition (see vendor/countersplat/README.md). Calls made directly on the VM do
    /// not reset the instruction budget; run host work through [LuaRuntime::call].
    pub fn lua(&self) -> &Lua {
        &self.lua
    }

    /// Call a Lua function with a fresh instruction budget, like the other host calls.
    ///
    /// DungeonFlux addition (see vendor/countersplat/README.md).
    pub fn call<R: FromLuaMulti>(
        &self,
        function: &Function,
        args: impl IntoLuaMulti,
    ) -> mlua::Result<R> {
        let _guard = self.begin_call();
        let result = function.call(args);
        self.finish_call(result)
    }
}

fn validate_dt(dt: f64) -> mlua::Result<()> {
    if dt.is_finite() && dt >= 0.0 {
        Ok(())
    } else {
        Err(mlua::Error::runtime(
            "delta time must be finite and nonnegative",
        ))
    }
}

fn install_instruction_hook(
    lua: &Lua,
    remaining: Option<Rc<Cell<u64>>>,
    exhausted: Arc<AtomicBool>,
    deadline_exceeded: Rc<Cell<bool>>,
    hook_tightened: Rc<Cell<bool>>,
    deadline: Rc<Cell<Option<Instant>>>,
) -> mlua::Result<()> {
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(HOOK_INTERVAL),
        move |lua, _| {
            if exhausted.load(Ordering::Acquire) {
                if !hook_tightened.replace(true) {
                    let _ = install_exhausted_hook(
                        lua,
                        Arc::clone(&exhausted),
                        Rc::clone(&deadline_exceeded),
                    );
                }
                if deadline_exceeded.get() {
                    return Err(mlua::Error::runtime("Lua wall-clock deadline exceeded"));
                }
                return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
            }
            if let Some(limit) = deadline.get() {
                if Instant::now() >= limit {
                    deadline_exceeded.set(true);
                    exhausted.store(true, Ordering::Release);
                    if !hook_tightened.replace(true) {
                        let _ = install_exhausted_hook(
                            lua,
                            Arc::clone(&exhausted),
                            Rc::clone(&deadline_exceeded),
                        );
                    }
                    return Err(mlua::Error::runtime("Lua wall-clock deadline exceeded"));
                }
            }
            if let Some(ref remaining) = remaining {
                let left = remaining.get();
                if left <= u64::from(HOOK_INTERVAL) {
                    remaining.set(0);
                    exhausted.store(true, Ordering::Release);
                    if !hook_tightened.replace(true) {
                        let _ = install_exhausted_hook(
                            lua,
                            Arc::clone(&exhausted),
                            Rc::clone(&deadline_exceeded),
                        );
                    }
                    return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
                }
                remaining.set(left - u64::from(HOOK_INTERVAL));
            }
            Ok(VmState::Continue)
        },
    )
}

fn install_exhausted_hook(
    lua: &Lua,
    exhausted: Arc<AtomicBool>,
    deadline_exceeded: Rc<Cell<bool>>,
) -> mlua::Result<()> {
    lua.set_hook(HookTriggers::new().every_nth_instruction(1), move |_, _| {
        if exhausted.load(Ordering::Acquire) {
            if deadline_exceeded.get() {
                return Err(mlua::Error::runtime("Lua wall-clock deadline exceeded"));
            }
            return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
        }
        Ok(VmState::Continue)
    })
}

/// Replaces `print` with a bounded silent no-op (preventing stdout flooding and uncharged
/// `__tostring` side effects while keeping test harnesses that wrap `print` functional) and wraps
/// `tonumber` to reject oversized string scans and charge instruction budget.
fn harden_base_globals(lua: &Lua, globals: &Table, budget: &BudgetTracker) -> mlua::Result<()> {
    let print_budget = budget.clone();
    globals.set(
        "print",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            print_budget.charge(lua, (args.len() as u64).max(1))?;
            Ok(())
        })?,
    )?;

    let raw_tonumber: Function = globals.get("tonumber")?;
    let tonumber_budget = budget.clone();
    globals.set(
        "tonumber",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            tonumber_budget.check()?;
            if let Some(Value::String(text)) = args.front() {
                let len = text.as_bytes().len();
                if len > MAX_PATTERN_SUBJECT_BYTES {
                    return Err(mlua::Error::runtime(format!(
                        "tonumber input exceeds maximum size ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                    )));
                }
                tonumber_budget.charge(lua, (len as u64).max(1))?;
            } else {
                tonumber_budget.charge(lua, 1)?;
            }
            let result = raw_tonumber.call::<mlua::MultiValue>(args);
            tonumber_budget.check()?;
            result
        })?,
    )?;
    Ok(())
}

/// Restricts global `load` to bounded text chunks ("t"), rejects reader functions (which execute
/// inside C `lua_load`'s protected call and can bypass instruction hooks), and enforces the
/// instruction budget before and after loading.
fn wrap_load_sandbox(lua: &Lua, globals: &Table, budget: &BudgetTracker) -> mlua::Result<()> {
    let raw_load: Function = globals.get("load")?;
    let load_budget = budget.clone();
    globals.set(
        "load",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            load_budget.check()?;
            let mut iter = args.into_iter();
            let chunk = iter.next().unwrap_or(Value::Nil);
            let chunkname = iter.next().unwrap_or(Value::Nil);
            let mode = iter.next();
            let env = iter.next();
            let chunk_len = match &chunk {
                Value::String(text) => text.as_bytes().len(),
                _ => {
                    return Err(mlua::Error::runtime(
                        "load only accepts string chunks in sandbox",
                    ));
                }
            };
            if chunk_len > MAX_LOAD_CHUNK_BYTES {
                return Err(mlua::Error::runtime(format!(
                    "load chunk exceeds maximum size ({MAX_LOAD_CHUNK_BYTES} bytes)"
                )));
            }
            load_budget.charge(lua, (chunk_len as u64).max(1))?;
            match mode {
                None | Some(Value::Nil) => {}
                Some(Value::String(ref text)) if text.as_bytes().as_ref() == b"t" => {}
                Some(_) => {
                    return Ok(mlua::MultiValue::from_vec(vec![
                        Value::Nil,
                        Value::String(lua.create_string("binary bytecode loading is disabled")?),
                    ]));
                }
            }
            let text_mode = Value::String(lua.create_string("t")?);
            let result = if let Some(env_val) = env {
                raw_load.call::<mlua::MultiValue>((chunk, chunkname, text_mode, env_val))
            } else {
                raw_load.call::<mlua::MultiValue>((chunk, chunkname, text_mode))
            };
            load_budget.check()?;
            result
        })?,
    )?;
    Ok(())
}

fn is_forbidden_metamethod_key(key: &Value) -> bool {
    if let Value::String(text) = key {
        let bytes = text.as_bytes();
        return bytes.as_ref() == b"__gc" || bytes.as_ref() == b"__close";
    }
    false
}

fn make_metatable_guard(
    lua: &Lua,
    budget: &BudgetTracker,
    guard_marker: &Table,
    existing_mt: Option<&Table>,
) -> mlua::Result<Table> {
    let guard = lua.create_table()?;
    let existing_newindex = match existing_mt {
        Some(prev) => {
            for entry in prev.clone().pairs::<Value, Value>() {
                let (k, v) = entry?;
                if let Value::String(ref key_str) = k {
                    let bytes = key_str.as_bytes();
                    if matches!(
                        bytes.as_ref(),
                        b"__gc" | b"__close" | b"__metatable" | b"__newindex"
                    ) {
                        continue;
                    }
                }
                guard.raw_set(k, v)?;
            }
            let ni: Value = prev.raw_get("__newindex")?;
            if matches!(ni, Value::Nil) {
                None
            } else {
                Some(ni)
            }
        }
        None => None,
    };
    let ni_budget = budget.clone();
    guard.raw_set(
        "__newindex",
        lua.create_function(move |lua, (table, key, value): (Table, Value, Value)| {
            ni_budget.check_with_lua(lua)?;
            if is_forbidden_metamethod_key(&key) {
                return Err(mlua::Error::runtime(
                    "__gc and __close metamethods are forbidden in sandbox",
                ));
            }
            match &existing_newindex {
                Some(Value::Function(func)) => {
                    func.call::<()>((table, key, value))?;
                    ni_budget.check_with_lua(lua)?;
                }
                Some(Value::Table(backing)) => {
                    backing.set(key, value)?;
                    ni_budget.check_with_lua(lua)?;
                }
                Some(_) => {
                    return Err(mlua::Error::runtime(
                        "invalid __newindex metamethod on metatable",
                    ));
                }
                None => {
                    table.raw_set(key, value)?;
                }
            }
            Ok(())
        })?,
    )?;
    guard.raw_set(guard_marker.clone(), true)?;
    guard.raw_set("__metatable", "protected")?;
    Ok(guard)
}

/// Forbids attaching `__gc` or `__close` finalizers through `setmetatable`, post-`setmetatable`
/// metatable mutation, or `rawset`, and refuses both primitives once the instruction budget has
/// been exhausted.
fn wrap_metatable_sandbox(lua: &Lua, globals: &Table, budget: &BudgetTracker) -> mlua::Result<()> {
    let raw_setmetatable: Function = globals.get("setmetatable")?;
    let setmt_budget = budget.clone();
    let guard_marker = lua.create_table()?;
    let default_guard = make_metatable_guard(lua, budget, &guard_marker, None)?;
    globals.set(
        "setmetatable",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            setmt_budget.check_with_lua(lua)?;
            let mut iter = args.iter();
            let _target = iter.next();
            let mt_table = match iter.next() {
                Some(Value::Table(mt)) => {
                    let has_gc = !matches!(mt.raw_get::<Value>("__gc")?, Value::Nil);
                    let has_close = !matches!(mt.raw_get::<Value>("__close")?, Value::Nil);
                    if has_gc || has_close {
                        return Err(mlua::Error::runtime(
                            "__gc and __close metamethods are forbidden in sandbox",
                        ));
                    }
                    Some(mt.clone())
                }
                _ => None,
            };
            let result = raw_setmetatable.call::<mlua::MultiValue>(args)?;
            setmt_budget.check_with_lua(lua)?;
            if let Some(mt) = mt_table {
                match mt.metatable() {
                    None => {
                        mt.set_metatable(Some(default_guard.clone()))?;
                    }
                    Some(existing) => {
                        let already_guarded = matches!(
                            existing.raw_get::<Value>(guard_marker.clone())?,
                            Value::Boolean(true)
                        );
                        if !already_guarded {
                            let wrapped = make_metatable_guard(
                                lua,
                                &setmt_budget,
                                &guard_marker,
                                Some(&existing),
                            )?;
                            mt.set_metatable(Some(wrapped))?;
                        }
                    }
                }
            }
            Ok(result)
        })?,
    )?;

    let raw_rawset: Function = globals.get("rawset")?;
    let rawset_budget = budget.clone();
    globals.set(
        "rawset",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            rawset_budget.check_with_lua(lua)?;
            let mut iter = args.iter();
            let _target = iter.next();
            if let Some(key) = iter.next() {
                if is_forbidden_metamethod_key(key) {
                    return Err(mlua::Error::runtime(
                        "__gc and __close metamethods are forbidden in sandbox",
                    ));
                }
            }
            let result = raw_rawset.call::<mlua::MultiValue>(args);
            rawset_budget.check_with_lua(lua)?;
            result
        })?,
    )?;
    Ok(())
}

/// Wraps global `pcall` and `xpcall` so Lua code cannot catch or suppress instruction budget or
/// wall-clock deadline exhaustion errors, and `xpcall` message handlers never run after budget
/// exhaustion.
fn wrap_pcall_budget_guard(lua: &Lua, globals: &Table, budget: &BudgetTracker) -> mlua::Result<()> {
    let raw_pcall: Function = globals.get("pcall")?;
    let pcall_budget = budget.clone();
    globals.set(
        "pcall",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            pcall_budget.check_with_lua(lua)?;
            let result = raw_pcall.call::<mlua::MultiValue>(args);
            pcall_budget.check_with_lua(lua)?;
            result
        })?,
    )?;

    let raw_xpcall: Function = globals.get("xpcall")?;
    let xpcall_budget = budget.clone();
    globals.set(
        "xpcall",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            xpcall_budget.check_with_lua(lua)?;
            let mut values: Vec<Value> = args.into_iter().collect();
            if let Some(Value::Function(original_msgh)) = values.get(1).cloned() {
                let msgh_budget = xpcall_budget.clone();
                let guarded_msgh =
                    lua.create_function(move |lua, err_args: mlua::MultiValue| {
                        msgh_budget.check_with_lua(lua)?;
                        let result = original_msgh.call::<mlua::MultiValue>(err_args);
                        msgh_budget.check_with_lua(lua)?;
                        result
                    })?;
                values[1] = Value::Function(guarded_msgh);
            }
            let result = raw_xpcall.call::<mlua::MultiValue>(mlua::MultiValue::from_vec(values));
            xpcall_budget.check_with_lua(lua)?;
            result
        })?,
    )?;
    Ok(())
}

fn saturating_binomial(n: u64, k: u32) -> u64 {
    let mut acc: u128 = 1;
    for step in 1..=u128::from(k) {
        let factor = u128::from(n).saturating_sub(u128::from(k) - step);
        acc = acc.saturating_mul(factor) / step;
        if acc > u128::from(u64::MAX) {
            return u64::MAX;
        }
    }
    acc as u64
}

fn lua_str_len(value: &Value) -> Option<usize> {
    match value {
        Value::String(text) => Some(text.as_bytes().len()),
        Value::Integer(_) | Value::Number(_) => Some(32),
        _ => None,
    }
}

fn lua_str_exact_len(value: &Value) -> mlua::Result<Option<usize>> {
    match value {
        Value::String(text) => Ok(Some(text.as_bytes().len())),
        Value::Integer(number) => Ok(Some(number.to_string().len())),
        Value::Number(_) => Ok(Some(value.to_string()?.len())),
        _ => Ok(None),
    }
}

fn lua_str_bytes_bounded(
    value: &Value,
    max_bytes: usize,
    context: &str,
) -> mlua::Result<Option<Vec<u8>>> {
    match value {
        Value::String(text) => {
            let bytes = text.as_bytes();
            if bytes.len() > max_bytes {
                return Err(mlua::Error::runtime(format!(
                    "{context} exceeds maximum size ({max_bytes} bytes)"
                )));
            }
            Ok(Some(bytes.to_vec()))
        }
        Value::Integer(number) => {
            let bytes = number.to_string().into_bytes();
            if bytes.len() > max_bytes {
                return Err(mlua::Error::runtime(format!(
                    "{context} exceeds maximum size ({max_bytes} bytes)"
                )));
            }
            Ok(Some(bytes))
        }
        Value::Number(_) => {
            let bytes = value.to_string()?.into_bytes();
            if bytes.len() > max_bytes {
                return Err(mlua::Error::runtime(format!(
                    "{context} exceeds maximum size ({max_bytes} bytes)"
                )));
            }
            Ok(Some(bytes))
        }
        _ => Ok(None),
    }
}

fn lua_to_int(value: &Value) -> mlua::Result<i64> {
    match value {
        Value::Integer(n) => Ok(*n),
        Value::Number(f) if f.is_finite() && f.fract() == 0.0 => {
            let n = *f as i64;
            if (n as f64) == *f {
                Ok(n)
            } else {
                Err(mlua::Error::runtime("number has no integer representation"))
            }
        }
        Value::String(text) => {
            let bytes = text.as_bytes();
            if bytes.len() > 64 {
                return Err(mlua::Error::runtime("expected integer argument"));
            }
            std::str::from_utf8(bytes.as_ref())
                .ok()
                .and_then(|s| s.trim().parse::<i64>().ok())
                .ok_or_else(|| mlua::Error::runtime("expected integer argument"))
        }
        _ => Err(mlua::Error::runtime("expected integer argument")),
    }
}

/// Converts a 1-based Lua `string.find` `init` index (including negative indices from the end)
/// into a 0-based byte offset in `subject_len`, returning `None` if past the end.
fn lua_find_start_offset(init: i64, subject_len: usize) -> Option<usize> {
    let len_i128 = subject_len as i128;
    let init_i128 = i128::from(init);
    let one_based = if init_i128 > 0 {
        init_i128
    } else if init_i128 == 0 {
        1
    } else {
        (len_i128 + init_i128 + 1).max(1)
    };
    let zero_based = one_based - 1;
    if zero_based > len_i128 {
        None
    } else {
        usize::try_from(zero_based).ok()
    }
}

/// Linear-time `O(N + M)` Knuth-Morris-Pratt byte substring search for `string.find(..., true)`.
fn kmp_find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    if needle.len() > haystack.len() {
        return None;
    }
    let mut lps = vec![0usize; needle.len()];
    let mut len = 0usize;
    let mut i = 1usize;
    while i < needle.len() {
        if needle[i] == needle[len] {
            len += 1;
            lps[i] = len;
            i += 1;
        } else if len != 0 {
            len = lps[len - 1];
        } else {
            lps[i] = 0;
            i += 1;
        }
    }
    let mut h = 0usize;
    let mut n = 0usize;
    while h < haystack.len() {
        if haystack[h] == needle[n] {
            h += 1;
            n += 1;
            if n == needle.len() {
                return Some(h - n);
            }
        } else if n != 0 {
            n = lps[n - 1];
        } else {
            h += 1;
        }
    }
    None
}

/// Rejects oversized subjects/patterns and pathological backtracking patterns before calling
/// Lua's C-level `lstrlib` pattern matcher (which runs outside the Lua instruction hook), and
/// returns the worst-case work estimate to charge against the instruction budget.
fn validate_lua_pattern(
    subject_len: usize,
    pattern: &[u8],
    plain: bool,
    honors_anchor: bool,
) -> mlua::Result<u64> {
    if subject_len > MAX_PATTERN_SUBJECT_BYTES {
        return Err(mlua::Error::runtime(
            "Lua string pattern subject exceeds maximum byte length",
        ));
    }
    if plain {
        if pattern.len() > MAX_PATTERN_SUBJECT_BYTES {
            return Err(mlua::Error::runtime(
                "Lua plain search pattern exceeds maximum byte length",
            ));
        }
        return Ok((subject_len as u64)
            .saturating_add(pattern.len() as u64)
            .max(1));
    }
    if pattern.len() > MAX_PATTERN_BYTES {
        return Err(mlua::Error::runtime(
            "Lua string pattern exceeds maximum byte length",
        ));
    }
    let anchored = honors_anchor && pattern.starts_with(b"^");
    let mut i = 0;
    let mut total_quantifiers = 0usize;
    let mut optional_quantifiers = 0usize;
    let mut unbounded_quantifiers = 0usize;
    let mut wildcard_unbounded = 0usize;
    let mut total_captures = 0usize;
    let mut has_balanced_or_backref = false;
    let mut last_quantified_atom: Option<&[u8]> = None;
    let mut scan_cost = 0u64;

    while i < pattern.len() {
        let byte = pattern[i];
        if honors_anchor && byte == b'^' && i == 0 {
            i += 1;
            continue;
        }
        if byte == b'$' && i + 1 == pattern.len() {
            i += 1;
            continue;
        }
        if byte == b'(' {
            total_captures += 1;
            if total_captures > MAX_PATTERN_CAPTURES {
                return Err(mlua::Error::runtime(
                    "Lua string pattern exceeds maximum capture count",
                ));
            }
            i += 1;
            continue;
        }
        if byte == b')' {
            i += 1;
            if i < pattern.len() && matches!(pattern[i], b'*' | b'+' | b'-' | b'?') {
                return Err(mlua::Error::runtime(
                    "Lua string pattern quantifier after capture is disallowed",
                ));
            }
            continue;
        }
        let start = i;
        let atom: &[u8] = match byte {
            b'%' => {
                if i + 1 >= pattern.len() {
                    scan_cost = scan_cost.saturating_add(1);
                    break;
                }
                match pattern[i + 1] {
                    b'b' => {
                        has_balanced_or_backref = true;
                        unbounded_quantifiers += 1;
                        if unbounded_quantifiers > MAX_PATTERN_UNBOUNDED_QUANTIFIERS {
                            return Err(mlua::Error::runtime(
                                "Lua string pattern exceeds maximum unbounded quantifier count",
                            ));
                        }
                        let next_i = (i + 4).min(pattern.len());
                        scan_cost = scan_cost.saturating_add((next_i - start) as u64);
                        i = next_i;
                        last_quantified_atom = None;
                        continue;
                    }
                    b'f' => {
                        i += 2;
                        let class_start = i;
                        if i < pattern.len() && pattern[i] == b'[' {
                            i += 1;
                            if i < pattern.len() && pattern[i] == b'^' {
                                i += 1;
                            }
                            if i < pattern.len() && pattern[i] == b']' {
                                i += 1;
                            }
                            while i < pattern.len() && pattern[i] != b']' {
                                if pattern[i] == b'%' && i + 1 < pattern.len() {
                                    i += 2;
                                } else {
                                    i += 1;
                                }
                            }
                            if i < pattern.len() {
                                i += 1;
                            }
                        }
                        let class_len = (i - class_start) as u64;
                        // Frontier `%f[...]` evaluates its bracket class twice per subject
                        // position (previous byte and current byte).
                        scan_cost = scan_cost.saturating_add(class_len.saturating_mul(2).max(2));
                        last_quantified_atom = None;
                        continue;
                    }
                    b'1'..=b'9' => {
                        has_balanced_or_backref = true;
                        unbounded_quantifiers += 1;
                        if unbounded_quantifiers > MAX_PATTERN_UNBOUNDED_QUANTIFIERS {
                            return Err(mlua::Error::runtime(
                                "Lua string pattern exceeds maximum unbounded quantifier count",
                            ));
                        }
                        i += 2;
                        scan_cost = scan_cost.saturating_add(2);
                        last_quantified_atom = None;
                        continue;
                    }
                    _ => {
                        i += 2;
                        scan_cost = scan_cost.saturating_add(2);
                        &pattern[start..i]
                    }
                }
            }
            b'[' => {
                i += 1;
                if i < pattern.len() && pattern[i] == b'^' {
                    i += 1;
                }
                if i < pattern.len() && pattern[i] == b']' {
                    i += 1;
                }
                while i < pattern.len() && pattern[i] != b']' {
                    if pattern[i] == b'%' && i + 1 < pattern.len() {
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                if i < pattern.len() {
                    i += 1;
                }
                let atom = &pattern[start..i];
                scan_cost = scan_cost.saturating_add(atom.len() as u64);
                atom
            }
            _ => {
                i += 1;
                scan_cost = scan_cost.saturating_add(1);
                &pattern[start..i]
            }
        };

        if i < pattern.len() && matches!(pattern[i], b'*' | b'+' | b'-' | b'?') {
            let quantifier = pattern[i];
            i += 1;
            if i < pattern.len() && matches!(pattern[i], b'*' | b'+' | b'-' | b'?') {
                return Err(mlua::Error::runtime(
                    "Lua string pattern has chained quantifiers",
                ));
            }
            total_quantifiers += 1;
            if total_quantifiers > MAX_PATTERN_QUANTIFIERS {
                return Err(mlua::Error::runtime(
                    "Lua string pattern exceeds maximum quantifier count",
                ));
            }
            if quantifier == b'?' {
                optional_quantifiers += 1;
            } else {
                unbounded_quantifiers += 1;
                if unbounded_quantifiers > MAX_PATTERN_UNBOUNDED_QUANTIFIERS {
                    return Err(mlua::Error::runtime(
                        "Lua string pattern exceeds maximum unbounded quantifier count",
                    ));
                }
                if atom == b"." {
                    wildcard_unbounded += 1;
                    if wildcard_unbounded > 1 {
                        return Err(mlua::Error::runtime(
                            "Lua string pattern allows at most one unbounded wildcard",
                        ));
                    }
                }
            }
            if last_quantified_atom == Some(atom) {
                return Err(mlua::Error::runtime(
                    "Lua string pattern has adjacent repeated quantifiers",
                ));
            }
            last_quantified_atom = Some(atom);
        } else {
            last_quantified_atom = None;
        }
    }

    if has_balanced_or_backref && subject_len > MAX_COMPLEX_PATTERN_SUBJECT_BYTES {
        return Err(mlua::Error::runtime(format!(
            "Lua string pattern with %b or backreference exceeds maximum subject length \
             ({MAX_COMPLEX_PATTERN_SUBJECT_BYTES} bytes)"
        )));
    }

    // Treat every unbounded quantifier as potentially overlapping with all others and with any
    // unanchored scan offset, and multiply by the per-position pattern/bracket-class scan cost.
    // Worst-case C-level work is bounded by
    // 2^optional_quantifiers * C(subject_len + eff_k, eff_k) * per_position_cost.
    let per_position_cost = scan_cost.max(pattern.len() as u64).max(1);
    let effective_unbounded = unbounded_quantifiers as u32 + u32::from(!anchored);
    let combinations = saturating_binomial(
        (subject_len as u64).saturating_add(u64::from(effective_unbounded)),
        effective_unbounded,
    );
    let optional_factor = 1u64
        .checked_shl(optional_quantifiers as u32)
        .unwrap_or(u64::MAX);
    let worst_case_work = combinations
        .saturating_mul(optional_factor)
        .saturating_mul(per_position_cost);
    if worst_case_work > MAX_PATTERN_BACKTRACK_WORK {
        return Err(mlua::Error::runtime(
            "Lua string pattern exceeds backtracking work budget for subject length",
        ));
    }
    Ok(worst_case_work.max(subject_len as u64).max(1))
}

fn count_gsub_repl_parts(repl: &[u8]) -> (usize, usize) {
    let mut literal = 0usize;
    let mut captures = 0usize;
    let mut i = 0usize;
    while i < repl.len() {
        if repl[i] == b'%' && i + 1 < repl.len() {
            if repl[i + 1].is_ascii_digit() {
                captures += 1;
            } else {
                literal += 1;
            }
            i += 2;
        } else {
            literal += 1;
            i += 1;
        }
    }
    (literal, captures)
}

fn lua_clamped_slice_range(len: usize, start_i: i64, end_j: i64) -> Option<(usize, usize)> {
    let len_i128 = len as i128;
    let s = i128::from(start_i);
    let e = i128::from(end_j);
    let start_1 = if s >= 0 {
        s.max(1)
    } else {
        (len_i128 + s + 1).max(1)
    };
    let end_1 = if e >= 0 {
        e.min(len_i128)
    } else {
        (len_i128 + e + 1).min(len_i128)
    };
    if start_1 > end_1 || start_1 > len_i128 {
        return None;
    }
    let start_0 = usize::try_from(start_1 - 1).ok()?;
    let end_0_excl = usize::try_from(end_1).ok()?;
    Some((start_0, end_0_excl))
}

fn prepare_format_args(
    lua: &Lua,
    fmt: &[u8],
    args: &mut [Value],
    raw_tostring: &Function,
    budget: &BudgetTracker,
) -> mlua::Result<usize> {
    let max_estimate = MAX_PATTERN_SUBJECT_BYTES
        .saturating_mul(4)
        .saturating_add(16);
    let mut min_total = 0usize;
    let mut max_total = 0usize;
    let mut arg_idx = 0usize;
    let mut i = 0usize;
    while i < fmt.len() {
        if fmt[i] != b'%' {
            min_total = min_total.saturating_add(1);
            max_total = max_total.saturating_add(1);
            if min_total > MAX_PATTERN_SUBJECT_BYTES || max_total > max_estimate {
                return Err(mlua::Error::runtime(format!(
                    "string.format output exceeds maximum size ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                )));
            }
            i += 1;
            continue;
        }
        i += 1;
        if i >= fmt.len() {
            break;
        }
        if fmt[i] == b'%' {
            min_total = min_total.saturating_add(1);
            max_total = max_total.saturating_add(1);
            if min_total > MAX_PATTERN_SUBJECT_BYTES || max_total > max_estimate {
                return Err(mlua::Error::runtime(format!(
                    "string.format output exceeds maximum size ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                )));
            }
            i += 1;
            continue;
        }
        while i < fmt.len() && matches!(fmt[i], b'-' | b'+' | b' ' | b'#' | b'0') {
            i += 1;
        }
        let mut width = 0usize;
        while i < fmt.len() && fmt[i].is_ascii_digit() {
            width = width
                .saturating_mul(10)
                .saturating_add(usize::from(fmt[i] - b'0'));
            if width > MAX_PATTERN_SUBJECT_BYTES {
                return Err(mlua::Error::runtime(format!(
                    "string.format width exceeds maximum size ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                )));
            }
            i += 1;
        }
        let mut prec: Option<usize> = None;
        if i < fmt.len() && fmt[i] == b'.' {
            i += 1;
            let mut p = 0usize;
            while i < fmt.len() && fmt[i].is_ascii_digit() {
                p = p
                    .saturating_mul(10)
                    .saturating_add(usize::from(fmt[i] - b'0'));
                if p > MAX_PATTERN_SUBJECT_BYTES {
                    return Err(mlua::Error::runtime(format!(
                        "string.format precision exceeds maximum size \
                         ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                    )));
                }
                i += 1;
            }
            prec = Some(p);
        }
        if i >= fmt.len() {
            break;
        }
        let spec = fmt[i];
        i += 1;
        if !matches!(
            spec,
            b'c' | b'd'
                | b'i'
                | b'o'
                | b'u'
                | b'x'
                | b'X'
                | b'a'
                | b'A'
                | b'e'
                | b'E'
                | b'f'
                | b'g'
                | b'G'
                | b'q'
                | b's'
                | b'p'
        ) {
            // Invalid specifier: let native string.format raise its standard conversion error.
            break;
        }
        let cur_idx = arg_idx;
        arg_idx += 1;
        let (min_piece, max_piece) = match spec {
            b's' => {
                let arg_len = if let Some(slot) = args.get_mut(cur_idx) {
                    let len = match slot {
                        Value::String(s) => {
                            let len = s.as_bytes().len();
                            if len > MAX_PATTERN_SUBJECT_BYTES {
                                return Err(mlua::Error::runtime(format!(
                                    "string.format argument exceeds maximum size \
                                     ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                                )));
                            }
                            if prec.is_some() {
                                budget.charge(lua, (len as u64).max(1))?;
                            }
                            len
                        }
                        _ => {
                            budget.check()?;
                            let coerced_val: Value = raw_tostring.call(slot.clone())?;
                            budget.check()?;
                            let coerced = match coerced_val {
                                Value::String(s) => s,
                                other => {
                                    return Err(mlua::Error::runtime(format!(
                                        "'__tostring' must return a string (got {})",
                                        other.type_name()
                                    )));
                                }
                            };
                            let len = coerced.as_bytes().len();
                            if len > MAX_PATTERN_SUBJECT_BYTES {
                                return Err(mlua::Error::runtime(format!(
                                    "string.format argument exceeds maximum size \
                                     ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                                )));
                            }
                            budget.charge(lua, (len as u64).max(1))?;
                            *slot = Value::String(coerced);
                            len
                        }
                    };
                    match prec {
                        Some(p) => len.min(p),
                        None => len,
                    }
                } else {
                    0
                };
                let piece = width.max(arg_len);
                (piece, piece)
            }
            b'q' => match args.get(cur_idx) {
                Some(Value::String(s)) => {
                    let len = s.as_bytes().len();
                    if len > MAX_PATTERN_SUBJECT_BYTES {
                        return Err(mlua::Error::runtime(format!(
                            "string.format argument exceeds maximum size \
                             ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                        )));
                    }
                    (
                        width.max(len.saturating_add(2)),
                        width.max(len.saturating_mul(4).saturating_add(2)),
                    )
                }
                _ => (width, width.max(64)),
            },
            _ => {
                if let Some(Value::String(s)) = args.get(cur_idx) {
                    let len = s.as_bytes().len();
                    if len > MAX_PATTERN_SUBJECT_BYTES {
                        return Err(mlua::Error::runtime(format!(
                            "string.format argument exceeds maximum size \
                             ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                        )));
                    }
                    budget.charge(lua, (len as u64).max(1))?;
                }
                let prec_val = prec.unwrap_or(0);
                let min_p = if matches!(
                    spec,
                    b'd' | b'i' | b'o' | b'u' | b'x' | b'X' | b'e' | b'E' | b'f'
                ) {
                    width.max(prec_val)
                } else {
                    width
                };
                let max_p = width.max(prec_val).saturating_add(350);
                (min_p, max_p)
            }
        };
        min_total = min_total.saturating_add(min_piece);
        max_total = max_total.saturating_add(max_piece);
        if min_total > MAX_PATTERN_SUBJECT_BYTES || max_total > max_estimate {
            return Err(mlua::Error::runtime(format!(
                "string.format output exceeds maximum size ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
            )));
        }
    }
    Ok(max_total)
}

fn wrap_string_gsub(
    lua: &Lua,
    raw_gsub: Function,
    budget: BudgetTracker,
) -> mlua::Result<Function> {
    lua.create_function(move |lua, args: mlua::MultiValue| {
        budget.check()?;
        let mut values: Vec<Value> = args.into_iter().collect();
        let subj_len = values.first().and_then(lua_str_len);
        let pat_bytes = match values.get(1) {
            Some(val) => lua_str_bytes_bounded(val, MAX_PATTERN_BYTES, "Lua string pattern")?,
            None => None,
        };
        if let (Some(slen), Some(pbytes)) = (subj_len, pat_bytes) {
            let cost = validate_lua_pattern(slen, &pbytes, false, true)?;
            budget.charge(lua, cost)?;

            let n_limit: Option<i64> = match values.get(3) {
                None | Some(Value::Nil) => None,
                Some(val) => Some(lua_to_int(val)?),
            };
            let n_cap: u128 = match n_limit {
                Some(n) if n <= 0 => 0,
                Some(n) => (n as u128).min(slen as u128 + 1),
                None => slen as u128 + 1,
            };

            match values.get(2).cloned() {
                Some(Value::String(_)) | Some(Value::Integer(_)) | Some(Value::Number(_)) => {
                    if let Some(repl_val) = values.get(2) {
                        if let Some(repl_bytes) = lua_str_bytes_bounded(
                            repl_val,
                            MAX_PATTERN_SUBJECT_BYTES,
                            "string.gsub replacement",
                        )? {
                            if n_cap > 0 {
                                let (lit_len, cap_refs) = count_gsub_repl_parts(&repl_bytes);
                                let max_expansion =
                                    n_cap.saturating_mul(lit_len as u128).saturating_add(
                                        (cap_refs as u128).saturating_mul(slen as u128),
                                    );
                                if max_expansion > (MAX_PATTERN_SUBJECT_BYTES as u128) * 2 {
                                    return Err(mlua::Error::runtime(format!(
                                        "string.gsub output exceeds maximum size \
                                         ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                                    )));
                                }
                            }
                        }
                    }
                }
                Some(Value::Function(orig_fn)) => {
                    let cb_budget = budget.clone();
                    let acc_bytes = Rc::new(Cell::new(0usize));
                    let guarded = lua.create_function(move |lua, cb_args: mlua::MultiValue| {
                        cb_budget.check()?;
                        let res: Value = orig_fn.call(cb_args)?;
                        cb_budget.check()?;
                        if matches!(res, Value::Nil | Value::Boolean(false)) {
                            cb_budget.charge(lua, 1)?;
                            return Ok(res);
                        }
                        if let Some(piece_len) = lua_str_len(&res) {
                            let next = acc_bytes.get().saturating_add(piece_len);
                            if next > MAX_PATTERN_SUBJECT_BYTES {
                                return Err(mlua::Error::runtime(format!(
                                    "string.gsub output exceeds maximum size \
                                     ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                                )));
                            }
                            acc_bytes.set(next);
                            cb_budget.charge(lua, (piece_len as u64).max(1))?;
                        }
                        Ok(res)
                    })?;
                    values[2] = Value::Function(guarded);
                }
                Some(Value::Table(repl_tbl)) => {
                    let cb_budget = budget.clone();
                    let acc_bytes = Rc::new(Cell::new(0usize));
                    let guarded = lua.create_function(move |lua, cb_args: mlua::MultiValue| {
                        cb_budget.check()?;
                        let key = cb_args.front().cloned().unwrap_or(Value::Nil);
                        let res: Value = repl_tbl.get(key)?;
                        cb_budget.check()?;
                        if matches!(res, Value::Nil | Value::Boolean(false)) {
                            cb_budget.charge(lua, 1)?;
                            return Ok(res);
                        }
                        if let Some(piece_len) = lua_str_len(&res) {
                            let next = acc_bytes.get().saturating_add(piece_len);
                            if next > MAX_PATTERN_SUBJECT_BYTES {
                                return Err(mlua::Error::runtime(format!(
                                    "string.gsub output exceeds maximum size \
                                     ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                                )));
                            }
                            acc_bytes.set(next);
                            cb_budget.charge(lua, (piece_len as u64).max(1))?;
                        } else {
                            return Err(mlua::Error::runtime(format!(
                                "invalid replacement value (a {})",
                                res.type_name()
                            )));
                        }
                        Ok(res)
                    })?;
                    values[2] = Value::Function(guarded);
                }
                _ => {}
            }
        } else {
            budget.charge(lua, 1)?;
        }

        let result = raw_gsub.call::<mlua::MultiValue>(mlua::MultiValue::from_vec(values));
        budget.check()?;
        let result = result?;
        if let Some(Value::String(out)) = result.front() {
            let out_len = out.as_bytes().len();
            if out_len > MAX_PATTERN_SUBJECT_BYTES {
                return Err(mlua::Error::runtime(format!(
                    "string.gsub output exceeds maximum size ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                )));
            }
            budget.charge(lua, (out_len as u64).max(1))?;
        }
        Ok(result)
    })
}

/// Hardens `string.*` (and string metatable `__index` methods) against C-level ReDoS, quadratic
/// plain search, oversized allocations, uncharged C CPU work, binary packing/dumping, and shared
/// string metatable tampering.
fn harden_string_patterns(lua: &Lua, globals: &Table, budget: &BudgetTracker) -> mlua::Result<()> {
    let string_table: Table = globals.get("string")?;
    let mut targets = vec![string_table.clone()];
    let sample = lua.create_string("")?;
    let getmetatable: Function = globals.get("getmetatable")?;
    let mut string_mt: Option<Table> = None;
    if let Ok(Some(mt)) = getmetatable.call::<Option<Table>>(sample) {
        if let Ok(Some(index_table)) = mt.get::<Option<Table>>("__index") {
            if index_table.to_pointer() != string_table.to_pointer() {
                targets.push(index_table);
            }
        }
        string_mt = Some(mt);
    }

    for (name, has_plain_arg, honors_anchor) in [
        ("find", true, true),
        ("match", false, true),
        ("gmatch", false, false),
    ] {
        let raw: Function = string_table.get(name)?;
        let fn_budget = budget.clone();
        let is_gmatch = name == "gmatch";
        let wrapped = lua.create_function(move |lua, args: mlua::MultiValue| {
            fn_budget.check()?;
            let mut iter = args.iter();
            let subject = iter.next();
            let pattern = iter.next();
            let third = iter.next();
            let fourth = iter.next();
            let plain = has_plain_arg
                && matches!(
                    fourth,
                    Some(value) if !matches!(value, Value::Nil | Value::Boolean(false))
                );
            let mut pattern_cost = 1u64;
            if let (Some(subj), Some(pat)) = (subject, pattern) {
                if plain {
                    if let (Some(subj_bytes), Some(pat_bytes)) = (
                        lua_str_bytes_bounded(
                            subj,
                            MAX_PATTERN_SUBJECT_BYTES,
                            "Lua string pattern subject",
                        )?,
                        lua_str_bytes_bounded(
                            pat,
                            MAX_PATTERN_SUBJECT_BYTES,
                            "Lua plain search pattern",
                        )?,
                    ) {
                        let cost = validate_lua_pattern(
                            subj_bytes.len(),
                            &pat_bytes,
                            true,
                            honors_anchor,
                        )?;
                        fn_budget.charge(lua, cost)?;
                        let init = match third {
                            None | Some(Value::Nil) => 1,
                            Some(val) => lua_to_int(val)?,
                        };
                        let Some(offset) = lua_find_start_offset(init, subj_bytes.len()) else {
                            return Ok(mlua::MultiValue::from_vec(vec![Value::Nil]));
                        };
                        return match kmp_find(&subj_bytes[offset..], &pat_bytes) {
                            Some(rel) => {
                                let start = offset + rel;
                                let end = start + pat_bytes.len();
                                Ok(mlua::MultiValue::from_vec(vec![
                                    Value::Integer((start + 1) as i64),
                                    Value::Integer(end as i64),
                                ]))
                            }
                            None => Ok(mlua::MultiValue::from_vec(vec![Value::Nil])),
                        };
                    }
                } else if let (Some(subj_len), Some(pat_bytes)) = (
                    lua_str_len(subj),
                    lua_str_bytes_bounded(pat, MAX_PATTERN_BYTES, "Lua string pattern")?,
                ) {
                    pattern_cost =
                        validate_lua_pattern(subj_len, &pat_bytes, false, honors_anchor)?;
                    fn_budget.charge(lua, pattern_cost)?;
                }
            } else {
                fn_budget.charge(lua, 1)?;
            }
            let result = raw.call::<mlua::MultiValue>(args);
            fn_budget.check()?;
            let result = result?;
            if is_gmatch {
                if let Some(Value::Function(raw_iter)) = result.front().cloned() {
                    let iter_budget = fn_budget.clone();
                    let step_cost = pattern_cost.max(1);
                    let eof = Cell::new(false);
                    let guarded_iter =
                        lua.create_function(move |lua, iter_args: mlua::MultiValue| {
                            if eof.get() {
                                iter_budget.check()?;
                                return Ok(mlua::MultiValue::from_vec(vec![Value::Nil]));
                            }
                            iter_budget.charge(lua, step_cost)?;
                            let step = raw_iter.call::<mlua::MultiValue>(iter_args);
                            iter_budget.check()?;
                            let step = step?;
                            if matches!(step.front(), None | Some(Value::Nil)) {
                                eof.set(true);
                            }
                            Ok(step)
                        })?;
                    return Ok(mlua::MultiValue::from_vec(vec![Value::Function(
                        guarded_iter,
                    )]));
                }
            }
            Ok(result)
        })?;
        for table in &targets {
            table.set(name, wrapped.clone())?;
        }
    }

    let raw_gsub: Function = string_table.get("gsub")?;
    let wrapped_gsub = wrap_string_gsub(lua, raw_gsub, budget.clone())?;
    for table in &targets {
        table.set("gsub", wrapped_gsub.clone())?;
    }

    // Wrap `string.rep` to bound input/output bytes and charge C-level output allocation.
    let raw_rep: Function = string_table.get("rep")?;
    let rep_budget = budget.clone();
    let wrapped_rep = lua.create_function(move |lua, args: mlua::MultiValue| {
        rep_budget.check()?;
        let mut iter = args.iter();
        let text = iter.next();
        let count = iter.next();
        let sep = iter.next();
        if let (Some(text_val), Some(count_val)) = (text, count) {
            if let Some(text_len) = lua_str_exact_len(text_val)? {
                if text_len > MAX_PATTERN_SUBJECT_BYTES {
                    return Err(mlua::Error::runtime(format!(
                        "string.rep input exceeds maximum size ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                    )));
                }
                let n = lua_to_int(count_val)?;
                let sep_len = match sep {
                    None | Some(Value::Nil) => 0usize,
                    Some(val) => {
                        let len = lua_str_exact_len(val)?.ok_or_else(|| {
                            mlua::Error::runtime("bad argument #3 to 'rep' (string expected)")
                        })?;
                        if len > MAX_PATTERN_SUBJECT_BYTES {
                            return Err(mlua::Error::runtime(format!(
                                "string.rep separator exceeds maximum size \
                                 ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                            )));
                        }
                        len
                    }
                };
                if n <= 0 || (text_len == 0 && sep_len == 0) {
                    rep_budget.charge(lua, 1)?;
                    return Ok(mlua::MultiValue::from_vec(vec![Value::String(
                        lua.create_string("")?,
                    )]));
                }
                let n_u128 = n as u128;
                let out_len = (text_len as u128)
                    .saturating_mul(n_u128)
                    .saturating_add((sep_len as u128).saturating_mul(n_u128 - 1));
                if out_len > MAX_PATTERN_SUBJECT_BYTES as u128 {
                    return Err(mlua::Error::runtime(format!(
                        "string.rep output exceeds maximum size ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                    )));
                }
                rep_budget.charge(lua, (out_len as u64).max(1))?;
            }
        }
        let result = raw_rep.call::<mlua::MultiValue>(args);
        rep_budget.check()?;
        result
    })?;
    for table in &targets {
        table.set("rep", wrapped_rep.clone())?;
    }

    // Remove dangerous/unused binary packing and bytecode dumping primitives.
    for removed in ["pack", "unpack", "packsize", "dump"] {
        for table in &targets {
            table.set(removed, Value::Nil)?;
        }
    }

    // Wrap `string.format` to cap input/output bytes, bound `%s` `__tostring` expansion, and
    // charge C work.
    let raw_format: Function = string_table.get("format")?;
    let raw_tostring: Function = globals.get("tostring")?;
    let fmt_budget = budget.clone();
    let wrapped_format = lua.create_function(move |lua, args: mlua::MultiValue| {
        fmt_budget.check()?;
        let mut values: Vec<Value> = args.into_iter().collect();
        if values.len() > MAX_FORMAT_ARGS {
            return Err(mlua::Error::runtime(format!(
                "string.format exceeds maximum argument count ({MAX_FORMAT_ARGS})"
            )));
        }
        let fmt_bytes = match values.first() {
            Some(fmt_val) => {
                lua_str_bytes_bounded(fmt_val, MAX_PATTERN_SUBJECT_BYTES, "string.format template")?
            }
            None => None,
        };
        if let Some(fmt_bytes) = fmt_bytes {
            let est = prepare_format_args(
                lua,
                &fmt_bytes,
                &mut values[1..],
                &raw_tostring,
                &fmt_budget,
            )?;
            let charge = fmt_bytes.len().max(est.min(MAX_PATTERN_SUBJECT_BYTES)) as u64;
            fmt_budget.charge(lua, charge.max(1))?;
        } else {
            fmt_budget.charge(lua, 1)?;
        }
        let result = raw_format.call::<mlua::MultiValue>(mlua::MultiValue::from_vec(values));
        fmt_budget.check()?;
        let result = result?;
        if let Some(Value::String(out)) = result.front() {
            let out_len = out.as_bytes().len();
            if out_len > MAX_PATTERN_SUBJECT_BYTES {
                return Err(mlua::Error::runtime(format!(
                    "string.format output exceeds maximum size ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                )));
            }
            fmt_budget.charge(lua, (out_len as u64).max(1))?;
        }
        Ok(result)
    })?;
    for table in &targets {
        table.set("format", wrapped_format.clone())?;
    }

    // Wrap O(N) unary transforms: `reverse`, `upper`, `lower`.
    for name in ["reverse", "upper", "lower"] {
        let raw: Function = string_table.get(name)?;
        let fn_budget = budget.clone();
        let fn_name = name;
        let wrapped = lua.create_function(move |lua, args: mlua::MultiValue| {
            fn_budget.check()?;
            if let Some(first) = args.front() {
                if let Some(len) = lua_str_len(first) {
                    if len > MAX_PATTERN_SUBJECT_BYTES {
                        return Err(mlua::Error::runtime(format!(
                            "string.{fn_name} input exceeds maximum size \
                             ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                        )));
                    }
                    fn_budget.charge(lua, (len as u64).max(1))?;
                }
            } else {
                fn_budget.charge(lua, 1)?;
            }
            let result = raw.call::<mlua::MultiValue>(args);
            fn_budget.check()?;
            result
        })?;
        for table in &targets {
            table.set(name, wrapped.clone())?;
        }
    }

    // Wrap `string.sub` to cap input/output bytes and charge work proportional to slice length.
    let raw_sub: Function = string_table.get("sub")?;
    let sub_budget = budget.clone();
    let wrapped_sub = lua.create_function(move |lua, args: mlua::MultiValue| {
        sub_budget.check()?;
        let mut iter = args.iter();
        let text = iter.next();
        let start_arg = iter.next();
        let end_arg = iter.next();
        if let Some(text_val) = text {
            if let Some(len) = lua_str_len(text_val) {
                if len > MAX_PATTERN_SUBJECT_BYTES {
                    return Err(mlua::Error::runtime(format!(
                        "string.sub input exceeds maximum size ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                    )));
                }
                let start_i = match start_arg {
                    None | Some(Value::Nil) => 1,
                    Some(val) => lua_to_int(val)?,
                };
                let end_j = match end_arg {
                    None | Some(Value::Nil) => -1,
                    Some(val) => lua_to_int(val)?,
                };
                let slice_len = lua_clamped_slice_range(len, start_i, end_j)
                    .map_or(0, |(s, e)| e.saturating_sub(s));
                sub_budget.charge(lua, (slice_len as u64).max(1))?;
            }
        } else {
            sub_budget.charge(lua, 1)?;
        }
        let result = raw_sub.call::<mlua::MultiValue>(args);
        sub_budget.check()?;
        result
    })?;
    for table in &targets {
        table.set("sub", wrapped_sub.clone())?;
    }

    // Wrap `string.byte` to cap input length, return arity, and charge work.
    let raw_byte: Function = string_table.get("byte")?;
    let byte_budget = budget.clone();
    let wrapped_byte = lua.create_function(move |lua, args: mlua::MultiValue| {
        byte_budget.check()?;
        let mut iter = args.iter();
        let text = iter.next();
        let start_arg = iter.next();
        let end_arg = iter.next();
        if let Some(text_val) = text {
            if let Some(len) = lua_str_len(text_val) {
                if len > MAX_PATTERN_SUBJECT_BYTES {
                    return Err(mlua::Error::runtime(format!(
                        "string.byte input exceeds maximum size ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                    )));
                }
                let start_i = match start_arg {
                    None | Some(Value::Nil) => 1,
                    Some(val) => lua_to_int(val)?,
                };
                let end_j = match end_arg {
                    None | Some(Value::Nil) => start_i,
                    Some(val) => lua_to_int(val)?,
                };
                let count = lua_clamped_slice_range(len, start_i, end_j)
                    .map_or(0, |(s, e)| e.saturating_sub(s));
                if count > MAX_CHAR_ARGS {
                    return Err(mlua::Error::runtime(format!(
                        "string.byte exceeds maximum slice length ({MAX_CHAR_ARGS})"
                    )));
                }
                byte_budget.charge(lua, (count as u64).max(1))?;
            }
        } else {
            byte_budget.charge(lua, 1)?;
        }
        let result = raw_byte.call::<mlua::MultiValue>(args);
        byte_budget.check()?;
        result
    })?;
    for table in &targets {
        table.set("byte", wrapped_byte.clone())?;
    }

    // Wrap `string.char` to cap argument count and charge work.
    let raw_char: Function = string_table.get("char")?;
    let char_budget = budget.clone();
    let wrapped_char = lua.create_function(move |lua, args: mlua::MultiValue| {
        char_budget.check()?;
        if args.len() > MAX_CHAR_ARGS {
            return Err(mlua::Error::runtime(format!(
                "string.char exceeds maximum argument count ({MAX_CHAR_ARGS})"
            )));
        }
        char_budget.charge(lua, (args.len() as u64).max(1))?;
        let result = raw_char.call::<mlua::MultiValue>(args);
        char_budget.check()?;
        result
    })?;
    for table in &targets {
        table.set("char", wrapped_char.clone())?;
    }

    // Wrap Lua 5.4 string arithmetic metamethods so multi-MiB string-to-number coercion scans
    // cannot execute uncharged in C, then lock the shared string metatable.
    if let Some(mt) = string_mt {
        for mm_name in [
            "__add", "__sub", "__mul", "__div", "__idiv", "__mod", "__pow", "__unm",
        ] {
            if let Some(raw_mm) = mt.raw_get::<Option<Function>>(mm_name)? {
                let mm_budget = budget.clone();
                let wrapped_mm = lua.create_function(move |lua, args: mlua::MultiValue| {
                    mm_budget.check_with_lua(lua)?;
                    let mut max_len = 0usize;
                    for arg in args.iter().take(2) {
                        if let Value::String(text) = arg {
                            let len = text.as_bytes().len();
                            if len > MAX_STRING_ARITHMETIC_BYTES {
                                return Err(mlua::Error::runtime(format!(
                                    "string arithmetic {mm_name} operand exceeds maximum size \
                                     ({MAX_STRING_ARITHMETIC_BYTES} bytes)"
                                )));
                            }
                            max_len = max_len.max(len);
                        }
                    }
                    mm_budget.charge(lua, (max_len as u64).max(1))?;
                    let result = raw_mm.call::<mlua::MultiValue>(args);
                    mm_budget.check_with_lua(lua)?;
                    result
                })?;
                mt.raw_set(mm_name, wrapped_mm)?;
            }
        }
        mt.raw_set("__metatable", "protected")?;
    }
    Ok(())
}

fn checked_table_len(list: &Table, budget: &BudgetTracker) -> mlua::Result<i64> {
    budget.check()?;
    if let Some(mt) = list.metatable() {
        if !matches!(mt.raw_get::<Value>("__len")?, Value::Nil) {
            return Err(mlua::Error::runtime(
                "table operations do not allow custom __len metamethods in sandbox",
            ));
        }
    }
    let raw = i64::try_from(list.raw_len()).unwrap_or(i64::MAX);
    if raw > MAX_TABLE_OP_LEN {
        return Err(mlua::Error::runtime(format!(
            "table length exceeds maximum ({MAX_TABLE_OP_LEN})"
        )));
    }
    Ok(raw)
}

/// Hardens `table.concat`, `table.move`, `table.insert`, `table.remove`, `table.sort`,
/// `table.unpack`, and `table.pack` against unbounded C-level loops, pathological `__len`
/// metamethods, oversized allocations, and uncharged C CPU work.
fn harden_table_ops(lua: &Lua, globals: &Table, budget: &BudgetTracker) -> mlua::Result<()> {
    let table_lib: Table = globals.get("table")?;

    // Wrap `table.concat` to bound output bytes/elements and charge C-level work.
    let concat_budget = budget.clone();
    table_lib.set(
        "concat",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            concat_budget.check()?;
            let mut iter = args.into_iter();
            let list = match iter.next() {
                Some(Value::Table(table)) => table,
                _ => {
                    return Err(mlua::Error::runtime(
                        "bad argument #1 to 'concat' (table expected)",
                    ));
                }
            };
            let sep = match iter.next() {
                None | Some(Value::Nil) => Vec::new(),
                Some(val) => lua_str_bytes_bounded(
                    &val,
                    MAX_PATTERN_SUBJECT_BYTES,
                    "table.concat separator",
                )?
                .ok_or_else(|| {
                    mlua::Error::runtime("bad argument #2 to 'concat' (string expected)")
                })?,
            };
            let start = match iter.next() {
                None | Some(Value::Nil) => 1,
                Some(val) => lua_to_int(&val)?,
            };
            let end = match iter.next() {
                None | Some(Value::Nil) => list.len()?,
                Some(val) => lua_to_int(&val)?,
            };
            concat_budget.check()?;
            if start > end {
                concat_budget.charge(lua, 1)?;
                return lua.create_string("");
            }
            let mut out = Vec::<u8>::new();
            let mut count = 0usize;
            let mut idx = start;
            loop {
                concat_budget.check()?;
                if count >= MAX_PATTERN_SUBJECT_BYTES {
                    return Err(mlua::Error::runtime(format!(
                        "table.concat exceeds maximum element count ({MAX_PATTERN_SUBJECT_BYTES})"
                    )));
                }
                let item: Value = list.get(idx)?;
                concat_budget.check()?;
                let sep_add = if count > 0 { sep.len() } else { 0 };
                match &item {
                    Value::String(text) => {
                        let bytes = text.as_bytes();
                        let added = sep_add.saturating_add(bytes.len());
                        let next_len = out.len().saturating_add(added);
                        if next_len > MAX_PATTERN_SUBJECT_BYTES {
                            return Err(mlua::Error::runtime(format!(
                                "table.concat output exceeds maximum size \
                                 ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                            )));
                        }
                        concat_budget.charge(lua, (added as u64).max(1))?;
                        if count > 0 {
                            out.extend_from_slice(&sep);
                        }
                        out.extend_from_slice(bytes.as_ref());
                    }
                    Value::Integer(_) | Value::Number(_) => {
                        let item_bytes = lua_str_bytes_bounded(
                            &item,
                            MAX_PATTERN_SUBJECT_BYTES,
                            "table.concat output",
                        )?
                        .unwrap_or_default();
                        let added = sep_add.saturating_add(item_bytes.len());
                        let next_len = out.len().saturating_add(added);
                        if next_len > MAX_PATTERN_SUBJECT_BYTES {
                            return Err(mlua::Error::runtime(format!(
                                "table.concat output exceeds maximum size \
                                 ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                            )));
                        }
                        concat_budget.charge(lua, (added as u64).max(1))?;
                        if count > 0 {
                            out.extend_from_slice(&sep);
                        }
                        out.extend_from_slice(&item_bytes);
                    }
                    _ => {
                        return Err(mlua::Error::runtime(format!(
                            "invalid value ({}) at index {idx} in table for 'concat'",
                            item.type_name()
                        )));
                    }
                }
                count += 1;
                if idx == end {
                    break;
                }
                idx += 1;
            }
            lua.create_string(&out)
        })?,
    )?;

    // Wrap `table.move(a1, f, e, t [, a2])` to bound span and charge work.
    let raw_move: Function = table_lib.get("move")?;
    let move_budget = budget.clone();
    table_lib.set(
        "move",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            move_budget.check()?;
            let mut iter = args.iter();
            let _a1 = iter.next().ok_or_else(|| {
                mlua::Error::runtime("bad argument #1 to 'move' (table expected)")
            })?;
            let f_val = iter.next().ok_or_else(|| {
                mlua::Error::runtime("bad argument #2 to 'move' (number expected)")
            })?;
            let e_val = iter.next().ok_or_else(|| {
                mlua::Error::runtime("bad argument #3 to 'move' (number expected)")
            })?;
            let t_val = iter.next().ok_or_else(|| {
                mlua::Error::runtime("bad argument #4 to 'move' (number expected)")
            })?;
            let f = lua_to_int(f_val)?;
            let e = lua_to_int(e_val)?;
            let t = lua_to_int(t_val)?;
            if e >= f {
                let span = e.checked_sub(f).and_then(|d| d.checked_add(1));
                let span = match span {
                    Some(s) if s <= MAX_TABLE_OP_LEN => s,
                    _ => {
                        return Err(mlua::Error::runtime(format!(
                            "table.move span exceeds maximum ({MAX_TABLE_OP_LEN})"
                        )));
                    }
                };
                if t.checked_add(span - 1).is_none() {
                    return Err(mlua::Error::runtime("table.move destination wrap around"));
                }
                move_budget.charge(lua, (span as u64).max(1))?;
            } else {
                move_budget.charge(lua, 1)?;
            }
            let result = raw_move.call::<mlua::MultiValue>(args);
            move_budget.check()?;
            result
        })?,
    )?;

    // Wrap `table.insert(list, [pos,] value)` to reject pathological `__len` and charge shifts.
    let raw_insert: Function = table_lib.get("insert")?;
    let insert_budget = budget.clone();
    table_lib.set(
        "insert",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            insert_budget.check()?;
            let mut iter = args.iter();
            let list = match iter.next() {
                Some(Value::Table(table)) => table,
                _ => {
                    return Err(mlua::Error::runtime(
                        "bad argument #1 to 'insert' (table expected)",
                    ));
                }
            };
            let len = checked_table_len(list, &insert_budget)?;
            match args.len() {
                2 => {
                    if len >= MAX_TABLE_OP_LEN {
                        return Err(mlua::Error::runtime(format!(
                            "table.insert exceeds maximum length ({MAX_TABLE_OP_LEN})"
                        )));
                    }
                    insert_budget.charge(lua, 1)?;
                }
                3 => {
                    if len >= MAX_TABLE_OP_LEN {
                        return Err(mlua::Error::runtime(format!(
                            "table.insert exceeds maximum length ({MAX_TABLE_OP_LEN})"
                        )));
                    }
                    let pos_val = iter.next().ok_or_else(|| {
                        mlua::Error::runtime("bad argument #2 to 'insert' (number expected)")
                    })?;
                    let pos = lua_to_int(pos_val)?;
                    if !(1..=len + 1).contains(&pos) {
                        return Err(mlua::Error::runtime(
                            "bad argument #2 to 'insert' (position out of bounds)",
                        ));
                    }
                    let shift = (len - pos + 1).max(1) as u64;
                    insert_budget.charge(lua, shift)?;
                }
                _ => {
                    return Err(mlua::Error::runtime(
                        "wrong number of arguments to 'insert'",
                    ));
                }
            }
            let result = raw_insert.call::<mlua::MultiValue>(args);
            insert_budget.check()?;
            result
        })?,
    )?;

    // Wrap `table.remove(list [, pos])` to reject pathological `__len` and charge shifts.
    let raw_remove: Function = table_lib.get("remove")?;
    let remove_budget = budget.clone();
    table_lib.set(
        "remove",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            remove_budget.check()?;
            let mut iter = args.iter();
            let list = match iter.next() {
                Some(Value::Table(table)) => table,
                _ => {
                    return Err(mlua::Error::runtime(
                        "bad argument #1 to 'remove' (table expected)",
                    ));
                }
            };
            let len = checked_table_len(list, &remove_budget)?;
            let pos = match iter.next() {
                None | Some(Value::Nil) => len,
                Some(val) => lua_to_int(val)?,
            };
            if pos != len && !(1..=len + 1).contains(&pos) {
                return Err(mlua::Error::runtime(
                    "bad argument #2 to 'remove' (position out of bounds)",
                ));
            }
            let shift = len.saturating_sub(pos).saturating_add(1).max(1) as u64;
            remove_budget.charge(lua, shift)?;
            let result = raw_remove.call::<mlua::MultiValue>(args);
            remove_budget.check()?;
            result
        })?,
    )?;

    // Wrap `table.sort(list [, comp])` to cap length, charge N log N work (including long-string
    // comparison work), and guard custom comparators.
    let raw_sort: Function = table_lib.get("sort")?;
    let sort_budget = budget.clone();
    table_lib.set(
        "sort",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            sort_budget.check_with_lua(lua)?;
            let mut values: Vec<Value> = args.into_iter().collect();
            let list = match values.first() {
                Some(Value::Table(table)) => table,
                _ => {
                    return Err(mlua::Error::runtime(
                        "bad argument #1 to 'sort' (table expected)",
                    ));
                }
            };
            let len = checked_table_len(list, &sort_budget)?;
            let n = len as u64;
            let log_n = if n == 0 {
                1
            } else {
                u64::from(64 - n.leading_zeros()).max(1)
            };
            let cost = n.saturating_mul(log_n).max(1);
            sort_budget.charge(lua, cost)?;
            match values.get(1).cloned() {
                None | Some(Value::Nil) => {
                    let has_index = match list.metatable() {
                        Some(mt) => !matches!(mt.raw_get::<Value>("__index")?, Value::Nil),
                        None => false,
                    };
                    let mut sum_string_bytes = 0u64;
                    for idx in 1..=len {
                        let item: Value = if has_index {
                            sort_budget.check_with_lua(lua)?;
                            let val = list.get(idx)?;
                            sort_budget.check_with_lua(lua)?;
                            val
                        } else {
                            list.raw_get(idx)?
                        };
                        if let Value::String(text) = item {
                            let bytes_len = text.as_bytes().len();
                            if bytes_len > MAX_PATTERN_SUBJECT_BYTES {
                                return Err(mlua::Error::runtime(format!(
                                    "table.sort string element exceeds maximum size \
                                     ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                                )));
                            }
                            sum_string_bytes = sum_string_bytes.saturating_add(bytes_len as u64);
                        }
                    }
                    let string_cost = sum_string_bytes.saturating_mul(log_n);
                    if string_cost > 0 {
                        sort_budget.charge(lua, string_cost)?;
                    }
                }
                Some(Value::Function(comp_fn)) => {
                    let comp_budget = sort_budget.clone();
                    let guarded_comp =
                        lua.create_function(move |lua, comp_args: mlua::MultiValue| {
                            comp_budget.check_with_lua(lua)?;
                            let mut str_cost = 1u64;
                            for arg in comp_args.iter().take(2) {
                                if let Value::String(text) = arg {
                                    let bytes_len = text.as_bytes().len();
                                    if bytes_len > MAX_PATTERN_SUBJECT_BYTES {
                                        return Err(mlua::Error::runtime(format!(
                                            "table.sort string element exceeds maximum size \
                                             ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                                        )));
                                    }
                                    str_cost = str_cost.max(bytes_len as u64);
                                }
                            }
                            comp_budget.charge(lua, str_cost)?;
                            let res = comp_fn.call::<mlua::MultiValue>(comp_args);
                            comp_budget.check_with_lua(lua)?;
                            res
                        })?;
                    values[1] = Value::Function(guarded_comp);
                }
                Some(_) => {
                    return Err(mlua::Error::runtime(
                        "bad argument #2 to 'sort' (function expected)",
                    ));
                }
            }
            let result = raw_sort.call::<mlua::MultiValue>(mlua::MultiValue::from_vec(values));
            sort_budget.check_with_lua(lua)?;
            result
        })?,
    )?;

    // Wrap `table.unpack(list [, i [, j]])` to cap returned span, avoid custom `__len` /
    // `__index` metamethods, and charge instruction budget proportional to the span.
    let unpack_budget = budget.clone();
    table_lib.set(
        "unpack",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            unpack_budget.check()?;
            let mut iter = args.into_iter();
            let list = match iter.next() {
                Some(Value::Table(table)) => table,
                _ => {
                    return Err(mlua::Error::runtime(
                        "bad argument #1 to 'unpack' (table expected)",
                    ));
                }
            };
            let start = match iter.next() {
                None | Some(Value::Nil) => 1,
                Some(val) => lua_to_int(&val)?,
            };
            let end = match iter.next() {
                None | Some(Value::Nil) => i64::try_from(list.raw_len()).unwrap_or(i64::MAX),
                Some(val) => lua_to_int(&val)?,
            };
            if start > end {
                unpack_budget.charge(lua, 1)?;
                return Ok(mlua::MultiValue::from_vec(Vec::new()));
            }
            let span = end.checked_sub(start).and_then(|d| d.checked_add(1));
            let span = match span {
                Some(s) if s <= MAX_TABLE_UNPACK_LEN => s,
                _ => {
                    return Err(mlua::Error::runtime(format!(
                        "table.unpack span exceeds maximum ({MAX_TABLE_UNPACK_LEN})"
                    )));
                }
            };
            unpack_budget.charge(lua, (span as u64).max(1))?;
            let mut out = Vec::with_capacity(span as usize);
            for offset in 0..span {
                out.push(list.raw_get::<Value>(start + offset)?);
            }
            Ok(mlua::MultiValue::from_vec(out))
        })?,
    )?;

    // Wrap `table.pack(...)` to cap argument count, charge budget, and populate via `raw_set`.
    let pack_budget = budget.clone();
    table_lib.set(
        "pack",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            pack_budget.check()?;
            let count = args.len();
            if count > MAX_TABLE_PACK_ARGS {
                return Err(mlua::Error::runtime(format!(
                    "table.pack exceeds maximum argument count ({MAX_TABLE_PACK_ARGS})"
                )));
            }
            pack_budget.charge(lua, (count as u64).max(1))?;
            let table = lua.create_table()?;
            for (idx, value) in args.into_iter().enumerate() {
                table.raw_set((idx + 1) as i64, value)?;
            }
            table.raw_set("n", count as i64)?;
            Ok(table)
        })?,
    )?;
    Ok(())
}

/// Hardens `utf8.len`, `utf8.offset`, `utf8.codepoint`, `utf8.char`, and `utf8.codes`
/// against oversized inputs, unbounded stack returns, and uncharged C CPU work.
fn harden_utf8_ops(lua: &Lua, globals: &Table, budget: &BudgetTracker) -> mlua::Result<()> {
    let Some(utf8_table) = globals.get::<Option<Table>>("utf8")? else {
        return Ok(());
    };

    for name in ["len", "offset"] {
        let raw: Function = utf8_table.get(name)?;
        let fn_budget = budget.clone();
        let fn_name = name;
        utf8_table.set(
            name,
            lua.create_function(move |lua, args: mlua::MultiValue| {
                fn_budget.check()?;
                if let Some(first) = args.front() {
                    if let Some(len) = lua_str_len(first) {
                        if len > MAX_PATTERN_SUBJECT_BYTES {
                            return Err(mlua::Error::runtime(format!(
                                "utf8.{fn_name} input exceeds maximum size \
                                 ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                            )));
                        }
                        fn_budget.charge(lua, (len as u64).max(1))?;
                    }
                } else {
                    fn_budget.charge(lua, 1)?;
                }
                let result = raw.call::<mlua::MultiValue>(args);
                fn_budget.check()?;
                result
            })?,
        )?;
    }

    let raw_codepoint: Function = utf8_table.get("codepoint")?;
    let cp_budget = budget.clone();
    utf8_table.set(
        "codepoint",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            cp_budget.check()?;
            let mut iter = args.iter();
            let text = iter.next();
            let start_arg = iter.next();
            let end_arg = iter.next();
            if let Some(text_val) = text {
                if let Some(bytes) = lua_str_bytes_bounded(
                    text_val,
                    MAX_PATTERN_SUBJECT_BYTES,
                    "utf8.codepoint input",
                )? {
                    let start_i = match start_arg {
                        None | Some(Value::Nil) => 1,
                        Some(val) => lua_to_int(val)?,
                    };
                    let end_j = match end_arg {
                        None | Some(Value::Nil) => start_i,
                        Some(val) => lua_to_int(val)?,
                    };
                    if let Some((s, e)) = lua_clamped_slice_range(bytes.len(), start_i, end_j) {
                        let approx_cp = bytes[s..e].iter().filter(|&&b| (b & 0xC0) != 0x80).count();
                        if approx_cp > MAX_CHAR_ARGS {
                            return Err(mlua::Error::runtime(format!(
                                "utf8.codepoint exceeds maximum codepoint count ({MAX_CHAR_ARGS})"
                            )));
                        }
                        cp_budget.charge(lua, ((e - s) as u64).max(1))?;
                    } else {
                        cp_budget.charge(lua, 1)?;
                    }
                }
            } else {
                cp_budget.charge(lua, 1)?;
            }
            let result = raw_codepoint.call::<mlua::MultiValue>(args);
            cp_budget.check()?;
            result
        })?,
    )?;

    let raw_char: Function = utf8_table.get("char")?;
    let char_budget = budget.clone();
    utf8_table.set(
        "char",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            char_budget.check()?;
            if args.len() > MAX_CHAR_ARGS {
                return Err(mlua::Error::runtime(format!(
                    "utf8.char exceeds maximum argument count ({MAX_CHAR_ARGS})"
                )));
            }
            char_budget.charge(lua, (args.len() as u64).max(1))?;
            let result = raw_char.call::<mlua::MultiValue>(args);
            char_budget.check()?;
            result
        })?,
    )?;

    let raw_codes: Function = utf8_table.get("codes")?;
    let codes_budget = budget.clone();
    utf8_table.set(
        "codes",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            codes_budget.check()?;
            if let Some(first) = args.front() {
                if let Some(len) = lua_str_len(first) {
                    if len > MAX_PATTERN_SUBJECT_BYTES {
                        return Err(mlua::Error::runtime(format!(
                            "utf8.codes input exceeds maximum size \
                             ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                        )));
                    }
                }
            }
            codes_budget.charge(lua, 1)?;
            let result = raw_codes.call::<mlua::MultiValue>(args);
            codes_budget.check()?;
            let mut values: Vec<Value> = result?.into_iter().collect();
            if let Some(Value::Function(raw_iter)) = values.first().cloned() {
                let iter_budget = codes_budget.clone();
                let guarded_iter =
                    lua.create_function(move |lua, iter_args: mlua::MultiValue| {
                        iter_budget.charge(lua, 1)?;
                        let step = raw_iter.call::<mlua::MultiValue>(iter_args);
                        iter_budget.check()?;
                        step
                    })?;
                values[0] = Value::Function(guarded_iter);
            }
            Ok(mlua::MultiValue::from_vec(values))
        })?,
    )?;
    Ok(())
}

#[derive(Clone)]
struct EcsBridge {
    bridge: Bridge,
    budget: BudgetTracker,
}

fn bind<A, R, F>(lua: &Lua, api: &Table, bridge: &EcsBridge, name: &str, f: F) -> mlua::Result<()>
where
    A: FromLuaMulti,
    R: IntoLuaMulti,
    F: Fn(&Lua, &EcsBridge, A) -> mlua::Result<R> + 'static,
{
    let bridge = bridge.clone();
    api.set(
        name,
        lua.create_function(move |lua, args| {
            bridge.budget.charge(lua, 1)?;
            f(lua, &bridge, args)
        })?,
    )
}

fn request(bridge: &EcsBridge, operation: WorldOperation) -> mlua::Result<WorldOutcome> {
    bridge.budget.check()?;
    bridge
        .bridge
        .try_borrow_mut()
        .map_err(|_| mlua::Error::runtime("ECS bridge is already in use"))?
        .request(operation)
        .map_err(mlua::Error::runtime)
}

fn entity(id: String) -> mlua::Result<Entity> {
    Entity::from_str(&id)
        .map_err(|error| mlua::Error::runtime(format!("invalid entity ID '{id}': {error}")))
}

fn unexpected() -> mlua::Error {
    mlua::Error::runtime("ECS bridge returned an unexpected response")
}
fn applied(outcome: WorldOutcome) -> mlua::Result<()> {
    if matches!(outcome, WorldOutcome::Applied) {
        Ok(())
    } else {
        Err(unexpected())
    }
}

fn json_value_work_cost(root: &JsonValue) -> u64 {
    let mut cost = 0u64;
    let mut stack = vec![root];
    while let Some(value) = stack.pop() {
        match value {
            JsonValue::Null | JsonValue::Bool(_) | JsonValue::Number(_) => {
                cost = cost.saturating_add(1);
            }
            JsonValue::String(s) => {
                cost = cost.saturating_add((s.len() as u64).max(1));
            }
            JsonValue::Array(items) => {
                cost = cost.saturating_add((items.len() as u64).max(1));
                stack.extend(items.iter());
            }
            JsonValue::Object(map) => {
                cost = cost.saturating_add((map.len() as u64).max(1));
                for (k, v) in map {
                    cost = cost.saturating_add((k.len() as u64).max(1));
                    stack.push(v);
                }
            }
        }
    }
    cost.max(1)
}

fn maybe_value_charged(
    lua: &Lua,
    budget: &BudgetTracker,
    outcome: WorldOutcome,
) -> mlua::Result<Value> {
    match outcome {
        WorldOutcome::Value(Some(value)) => {
            budget.charge(lua, json_value_work_cost(&value))?;
            lua.to_value(&value)
        }
        WorldOutcome::Value(None) => Ok(Value::Nil),
        _ => Err(unexpected()),
    }
}
fn account_json_bytes(total_bytes: &mut usize, add: usize) -> mlua::Result<()> {
    *total_bytes = total_bytes.saturating_add(add);
    if *total_bytes > MAX_JSON_INPUT_BYTES {
        return Err(mlua::Error::runtime(format!(
            "JSON value exceeds maximum size ({MAX_JSON_INPUT_BYTES} bytes)"
        )));
    }
    Ok(())
}

// serde_json maps NaN and infinity to null. Reject them before conversion so a
// script cannot silently corrupt a component or resource. Limit nested tables,
// total materialized bytes, and detect cycles before recursive deserialization.
fn json_input_with_budget(
    lua: &Lua,
    value: Value,
    budget: Option<&BudgetTracker>,
) -> mlua::Result<JsonValue> {
    // Primitive values cannot contain cycles or exceed the nesting/node limits.
    // Preserve the general decoder for binary strings and every compound value.
    match &value {
        Value::Nil => return Ok(JsonValue::Null),
        Value::LightUserData(pointer) if pointer.0.is_null() => return Ok(JsonValue::Null),
        Value::Boolean(value) => return Ok(JsonValue::Bool(*value)),
        Value::Integer(value) => return Ok(JsonValue::Number((*value).into())),
        Value::Number(value) => {
            return serde_json::Number::from_f64(*value)
                .map(JsonValue::Number)
                .ok_or_else(|| mlua::Error::runtime("JSON values must use finite numbers"));
        }
        Value::String(value) => {
            let bytes = value.as_bytes();
            let len = bytes.len();
            if let Some(budget) = budget {
                budget.charge(lua, (len.min(MAX_JSON_INPUT_BYTES) as u64).max(1))?;
            }
            if len.saturating_add(JSON_NODE_OVERHEAD_BYTES) > MAX_JSON_INPUT_BYTES {
                return Err(mlua::Error::runtime(format!(
                    "JSON value exceeds maximum size ({MAX_JSON_INPUT_BYTES} bytes)"
                )));
            }
            let text = std::str::from_utf8(bytes.as_ref())
                .map_err(|_| mlua::Error::runtime("JSON strings must be valid UTF-8"))?;
            return Ok(JsonValue::String(text.to_owned()));
        }
        _ => {}
    }
    json_input_general_with_budget(lua, value, budget)
}

fn json_input_charged(lua: &Lua, budget: &BudgetTracker, value: Value) -> mlua::Result<JsonValue> {
    json_input_with_budget(lua, value, Some(budget))
}

#[cfg(test)]
fn json_input(lua: &Lua, value: Value) -> mlua::Result<JsonValue> {
    json_input_with_budget(lua, value, None)
}

#[cfg(test)]
fn json_input_general(lua: &Lua, value: Value) -> mlua::Result<JsonValue> {
    json_input_general_with_budget(lua, value, None)
}

// Most values have only a few nested tables. Track their active ancestors on
// the stack, then use a set for deeper inputs so cycle checks remain bounded.
struct ActiveTables {
    inline: [usize; 8],
    len: usize,
    deep: Option<HashSet<usize>>,
}

impl ActiveTables {
    fn new() -> Self {
        Self {
            inline: [0; 8],
            len: 0,
            deep: None,
        }
    }

    fn insert(&mut self, address: usize) -> bool {
        if let Some(deep) = &mut self.deep {
            return deep.insert(address);
        }
        if self.inline[..self.len].contains(&address) {
            return false;
        }
        if self.len < self.inline.len() {
            self.inline[self.len] = address;
            self.len += 1;
        } else {
            let mut deep = HashSet::with_capacity(self.len * 2);
            deep.extend(self.inline);
            deep.insert(address);
            self.deep = Some(deep);
        }
        true
    }

    fn remove(&mut self, address: usize) {
        if let Some(deep) = &mut self.deep {
            deep.remove(&address);
        } else {
            self.len -= 1;
            debug_assert_eq!(self.inline[self.len], address);
        }
    }
}

fn json_input_general_with_budget(
    lua: &Lua,
    value: Value,
    budget: Option<&BudgetTracker>,
) -> mlua::Result<JsonValue> {
    fn validate(
        value: &Value,
        active: &mut ActiveTables,
        depth: usize,
        visited: &mut usize,
        total_bytes: &mut usize,
    ) -> mlua::Result<()> {
        *visited += 1;
        if *visited > 100_000 {
            return Err(mlua::Error::runtime(
                "JSON values cannot exceed 100,000 nodes",
            ));
        }
        if depth > 128 {
            return Err(mlua::Error::runtime(
                "JSON table nesting exceeds 128 levels",
            ));
        }
        match value {
            Value::Number(number) if !number.is_finite() => {
                return Err(mlua::Error::runtime("JSON values must use finite numbers"));
            }
            Value::String(text) => {
                account_json_bytes(
                    total_bytes,
                    text.as_bytes()
                        .len()
                        .saturating_add(JSON_NODE_OVERHEAD_BYTES),
                )?;
                if text.to_str().is_err() {
                    return Err(mlua::Error::runtime("JSON strings must be valid UTF-8"));
                }
            }
            Value::Table(table) => {
                account_json_bytes(total_bytes, JSON_NODE_OVERHEAD_BYTES)?;
                let address = table.to_pointer() as usize;
                if !active.insert(address) {
                    return Err(mlua::Error::runtime(
                        "JSON values cannot contain cyclic tables",
                    ));
                }
                for entry in table.clone().pairs::<Value, Value>() {
                    let (key, item) = match entry {
                        Ok(pair) => pair,
                        Err(error) => {
                            active.remove(address);
                            return Err(error);
                        }
                    };
                    if let Value::String(ref key_str) = key {
                        let key_cost = key_str
                            .as_bytes()
                            .len()
                            .saturating_add(JSON_NODE_OVERHEAD_BYTES);
                        if let Err(error) = account_json_bytes(total_bytes, key_cost) {
                            active.remove(address);
                            return Err(error);
                        }
                        if key_str.to_str().is_err() {
                            active.remove(address);
                            return Err(mlua::Error::runtime("JSON strings must be valid UTF-8"));
                        }
                    } else if matches!(key, Value::Number(number) if !number.is_finite()) {
                        active.remove(address);
                        return Err(mlua::Error::runtime("JSON values must use finite numbers"));
                    }
                    if let Err(error) = validate(&item, active, depth + 1, visited, total_bytes) {
                        active.remove(address);
                        return Err(error);
                    }
                }
                active.remove(address);
            }
            _ => {
                account_json_bytes(total_bytes, JSON_NODE_OVERHEAD_BYTES)?;
            }
        }
        Ok(())
    }
    let mut visited = 0;
    let mut total_bytes = 0;
    let validate_result = validate(
        &value,
        &mut ActiveTables::new(),
        0,
        &mut visited,
        &mut total_bytes,
    );
    if let Some(budget) = budget {
        let work = (total_bytes as u64).max(visited as u64).max(1);
        budget.charge(lua, work)?;
    }
    validate_result?;
    lua.from_value(value)
}
fn entity_strings(entities: Vec<Entity>) -> Vec<String> {
    entities.into_iter().map(|id| id.to_string()).collect()
}

fn install_ecs_api(
    lua: &Lua,
    bridge: &Bridge,
    order: &SystemOrder,
    budget: &BudgetTracker,
) -> mlua::Result<()> {
    let bridge = &EcsBridge {
        bridge: Rc::clone(bridge),
        budget: budget.clone(),
    };
    let api = lua.create_table()?;
    api.set("null", lua.null())?;
    let array_budget = budget.clone();
    api.set(
        "array",
        lua.create_function(move |lua, ()| {
            array_budget.charge(lua, 1)?;
            let result = lua.create_table()?;
            result.set_metatable(Some(lua.array_metatable()))?;
            Ok(result)
        })?,
    )?;

    bind(lua, &api, bridge, "spawn", |_, bridge, ()| {
        match request(bridge, WorldOperation::Spawn)? {
            WorldOutcome::Spawned(id) => Ok(id.to_string()),
            _ => Err(unexpected()),
        }
    })?;
    bind(
        lua,
        &api,
        bridge,
        "despawn",
        |lua, bridge, (id, recursive): (String, Option<bool>)| match request(
            bridge,
            WorldOperation::Despawn {
                entity: entity(id)?,
                recursive: recursive.unwrap_or(false),
            },
        )? {
            WorldOutcome::Count(count) => {
                if count > 1 {
                    bridge.budget.charge(lua, count as u64)?;
                }
                Ok(count)
            }
            _ => Err(unexpected()),
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "is_alive",
        |_, bridge, id: String| match request(
            bridge,
            WorldOperation::IsAlive {
                entity: entity(id)?,
            },
        )? {
            WorldOutcome::Bool(value) => Ok(value),
            _ => Err(unexpected()),
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "entities",
        |lua, bridge, ()| match request(
            bridge,
            WorldOperation::Query {
                components: Vec::new(),
            },
        )? {
            WorldOutcome::Entities(ids) => {
                let cost = (ids.len() as u64).saturating_mul(16).max(1);
                bridge.budget.charge(lua, cost)?;
                lua.to_value(&entity_strings(ids))
            }
            _ => Err(unexpected()),
        },
    )?;
    bind(lua, &api, bridge, "hierarchy", |lua, bridge, ()| {
        maybe_value_charged(
            lua,
            &bridge.budget,
            request(bridge, WorldOperation::Hierarchy)?,
        )
    })?;
    bind(
        lua,
        &api,
        bridge,
        "structure_revision",
        |_, bridge, ()| match request(bridge, WorldOperation::StructureRevision)? {
            WorldOutcome::Value(Some(JsonValue::String(revision))) => Ok(revision),
            _ => Err(unexpected()),
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "snapshot",
        |lua, bridge, ()| match request(bridge, WorldOperation::Snapshot)? {
            WorldOutcome::Snapshot(snapshot) => {
                let mut total_cost = (snapshot.entities.len() as u64)
                    .saturating_mul(16)
                    .saturating_add(snapshot.resources.len() as u64);
                for item in &snapshot.entities {
                    for (name, value) in &item.components {
                        total_cost = total_cost
                            .saturating_add((name.len() as u64).max(1))
                            .saturating_add(json_value_work_cost(value));
                    }
                }
                for (name, value) in &snapshot.resources {
                    total_cost = total_cost
                        .saturating_add((name.len() as u64).max(1))
                        .saturating_add(json_value_work_cost(value));
                }
                bridge.budget.charge(lua, total_cost.max(1))?;
                let result = lua.create_table()?;
                let entities = lua.create_table()?;
                entities.set_metatable(Some(lua.array_metatable()))?;
                for (index, item) in snapshot.entities.into_iter().enumerate() {
                    let entry = lua.create_table()?;
                    entry.set("id", item.entity.to_string())?;
                    entry.set("parent", item.parent.map(|id| id.to_string()))?;
                    entry.set("components", lua.to_value(&item.components)?)?;
                    entities.raw_set(index + 1, entry)?;
                }
                result.set("entities", entities)?;
                result.set("resources", lua.to_value(&snapshot.resources)?)?;
                Ok(result)
            }
            _ => Err(unexpected()),
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "components",
        |lua, bridge, id: String| match request(
            bridge,
            WorldOperation::Components {
                entity: entity(id)?,
            },
        )? {
            WorldOutcome::Names(names) => {
                let cost: u64 = names.iter().map(|n| (n.len() as u64).max(1)).sum();
                bridge.budget.charge(lua, cost.max(1))?;
                lua.to_value(&names)
            }
            _ => Err(unexpected()),
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "query",
        |lua, bridge, names: Vec<String>| {
            if !names.is_empty() {
                bridge.budget.charge(lua, names.len() as u64)?;
            }
            match request(bridge, WorldOperation::Query { components: names })? {
                WorldOutcome::Entities(ids) => {
                    let cost = (ids.len() as u64).saturating_mul(16).max(1);
                    bridge.budget.charge(lua, cost)?;
                    lua.to_value(&entity_strings(ids))
                }
                _ => Err(unexpected()),
            }
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "get",
        |lua, bridge, (id, name): (String, String)| {
            maybe_value_charged(
                lua,
                &bridge.budget,
                request(
                    bridge,
                    WorldOperation::ReadComponent {
                        entity: entity(id)?,
                        name,
                    },
                )?,
            )
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "get_field",
        |lua, bridge, (id, name, field): (String, String, String)| {
            maybe_value_charged(
                lua,
                &bridge.budget,
                request(
                    bridge,
                    WorldOperation::ReadComponentField {
                        entity: entity(id)?,
                        name,
                        field,
                    },
                )?,
            )
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "get_if_changed",
        |lua, bridge, (id, name, revision): (String, String, Option<String>)| {
            maybe_value_charged(
                lua,
                &bridge.budget,
                request(
                    bridge,
                    WorldOperation::ReadComponentIfChanged {
                        entity: entity(id)?,
                        name,
                        revision,
                    },
                )?,
            )
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "get_many",
        |lua, bridge, (id, names): (String, Vec<String>)| {
            if !names.is_empty() {
                bridge.budget.charge(lua, names.len() as u64)?;
            }
            maybe_value_charged(
                lua,
                &bridge.budget,
                request(
                    bridge,
                    WorldOperation::ReadComponents {
                        entity: entity(id)?,
                        names,
                    },
                )?,
            )
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "has",
        |_, bridge, (id, name): (String, String)| match request(
            bridge,
            WorldOperation::HasComponent {
                entity: entity(id)?,
                name,
            },
        )? {
            WorldOutcome::Bool(value) => Ok(value),
            _ => Err(unexpected()),
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "set",
        |lua, bridge, (id, name, value): (String, String, Value)| {
            applied(request(
                bridge,
                WorldOperation::WriteComponent {
                    entity: entity(id)?,
                    name,
                    value: json_input_charged(lua, &bridge.budget, value)?,
                },
            )?)
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "set_field",
        |lua, bridge, (id, name, field, value): (String, String, String, Value)| {
            applied(request(
                bridge,
                WorldOperation::WriteComponentField {
                    entity: entity(id)?,
                    name,
                    field,
                    value: json_input_charged(lua, &bridge.budget, value)?,
                },
            )?)
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "set_fields",
        |lua, bridge, (id, name, fields): (String, String, Value)| {
            let JsonValue::Object(fields) = json_input_charged(lua, &bridge.budget, fields)? else {
                return Err(mlua::Error::runtime("component fields must be an object"));
            };
            applied(request(
                bridge,
                WorldOperation::WriteComponentFields {
                    entity: entity(id)?,
                    name,
                    fields,
                },
            )?)
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "remove",
        |lua, bridge, (id, name): (String, String)| {
            maybe_value_charged(
                lua,
                &bridge.budget,
                request(
                    bridge,
                    WorldOperation::RemoveComponent {
                        entity: entity(id)?,
                        name,
                    },
                )?,
            )
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "get_resource",
        |lua, bridge, name: String| {
            maybe_value_charged(
                lua,
                &bridge.budget,
                request(bridge, WorldOperation::ReadResource { name })?,
            )
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "get_resource_field",
        |lua, bridge, (name, field): (String, String)| {
            maybe_value_charged(
                lua,
                &bridge.budget,
                request(bridge, WorldOperation::ReadResourceField { name, field })?,
            )
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "set_resource",
        |lua, bridge, (name, value): (String, Value)| {
            applied(request(
                bridge,
                WorldOperation::WriteResource {
                    name,
                    value: json_input_charged(lua, &bridge.budget, value)?,
                },
            )?)
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "remove_resource",
        |lua, bridge, name: String| {
            maybe_value_charged(
                lua,
                &bridge.budget,
                request(bridge, WorldOperation::RemoveResource { name })?,
            )
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "emit",
        |lua, bridge, (name, value): (String, Value)| {
            applied(request(
                bridge,
                WorldOperation::EmitEvent {
                    name,
                    value: json_input_charged(lua, &bridge.budget, value)?,
                },
            )?)
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "drain",
        |lua, bridge, name: String| match request(bridge, WorldOperation::DrainEvents { name })? {
            WorldOutcome::Events(events) => {
                let cost: u64 = events.iter().map(json_value_work_cost).sum();
                bridge.budget.charge(lua, cost.max(1))?;
                lua.to_value(&events)
            }
            _ => Err(unexpected()),
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "set_parent",
        |_, bridge, (child, parent): (String, Option<String>)| {
            applied(request(
                bridge,
                WorldOperation::SetParent {
                    child: entity(child)?,
                    parent: parent.map(entity).transpose()?,
                },
            )?)
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "parent",
        |_, bridge, id: String| match request(
            bridge,
            WorldOperation::Parent {
                entity: entity(id)?,
            },
        )? {
            WorldOutcome::Entity(parent) => Ok(parent.map(|id| id.to_string())),
            _ => Err(unexpected()),
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "children",
        |lua, bridge, id: String| match request(
            bridge,
            WorldOperation::Children {
                entity: entity(id)?,
            },
        )? {
            WorldOutcome::Entities(children) => {
                let cost = (children.len() as u64).saturating_mul(16).max(1);
                bridge.budget.charge(lua, cost)?;
                lua.to_value(&entity_strings(children))
            }
            _ => Err(unexpected()),
        },
    )?;

    let system_order = Rc::clone(order);
    let system_budget = budget.clone();
    api.set(
        "system",
        lua.create_function(move |lua, (name, callback): (String, Function)| {
            system_budget.charge(lua, (name.len() as u64).max(1))?;
            if name.trim().is_empty() {
                return Err(mlua::Error::runtime("system name cannot be empty"));
            }
            if name.len() > MAX_IDENTIFIER_BYTES {
                return Err(mlua::Error::runtime(format!(
                    "system name exceeds maximum length ({MAX_IDENTIFIER_BYTES} bytes)"
                )));
            }
            let mut order = system_order
                .try_borrow_mut()
                .map_err(|_| mlua::Error::runtime("system registry is in use"))?;
            let systems: Table = lua.named_registry_value(SYSTEMS)?;
            if !order.contains(&name) {
                if order.len() >= MAX_REGISTERED_SYSTEMS {
                    return Err(mlua::Error::runtime(format!(
                        "system limit reached ({MAX_REGISTERED_SYSTEMS})"
                    )));
                }
                Rc::make_mut(&mut order).push(name.clone());
            }
            systems.set(name.as_str(), callback)?;
            Ok(())
        })?,
    )?;
    let system_order = Rc::clone(order);
    let remove_system_budget = budget.clone();
    api.set(
        "remove_system",
        lua.create_function(move |lua, name: String| {
            remove_system_budget.charge(lua, (name.len() as u64).max(1))?;
            let mut order = system_order
                .try_borrow_mut()
                .map_err(|_| mlua::Error::runtime("system registry is in use"))?;
            let systems: Table = lua.named_registry_value(SYSTEMS)?;
            let existed = order.contains(&name);
            systems.set(name.as_str(), Value::Nil)?;
            if existed {
                Rc::make_mut(&mut order).retain(|item| item != &name);
            }
            Ok(existed)
        })?,
    )?;
    let on_budget = budget.clone();
    api.set(
        "on",
        lua.create_function(move |lua, (name, callback): (String, Function)| {
            on_budget.charge(lua, (name.len() as u64).max(1))?;
            if name.trim().is_empty() {
                return Err(mlua::Error::runtime("event name cannot be empty"));
            }
            if name.len() > MAX_IDENTIFIER_BYTES {
                return Err(mlua::Error::runtime(format!(
                    "event name exceeds maximum length ({MAX_IDENTIFIER_BYTES} bytes)"
                )));
            }
            let handlers: Table = lua.named_registry_value(HANDLERS)?;
            let list = match handlers.get::<Option<Table>>(name.as_str())? {
                Some(list) => list,
                None => {
                    let channels = handlers.clone().pairs::<Value, Value>().count();
                    if channels > 0 {
                        on_budget.charge(lua, channels as u64)?;
                    }
                    if channels >= MAX_EVENT_HANDLER_CHANNELS {
                        return Err(mlua::Error::runtime(format!(
                            "event handler channel limit reached ({MAX_EVENT_HANDLER_CHANNELS})"
                        )));
                    }
                    let list = lua.create_table()?;
                    handlers.set(name, list.clone())?;
                    list
                }
            };
            let current = list.raw_len();
            if current >= MAX_EVENT_HANDLERS_PER_CHANNEL {
                return Err(mlua::Error::runtime(format!(
                    "event handler limit reached ({MAX_EVENT_HANDLERS_PER_CHANNEL})"
                )));
            }
            list.raw_set(current + 1, callback)?;
            Ok(())
        })?,
    )?;
    let off_budget = budget.clone();
    api.set(
        "off",
        lua.create_function(move |lua, name: String| {
            off_budget.charge(lua, (name.len() as u64).max(1))?;
            let handlers: Table = lua.named_registry_value(HANDLERS)?;
            handlers.set(name, Value::Nil)
        })?,
    )?;
    lua.globals().set("ecs", api)
}

#[cfg(test)]
mod scalar_input_tests {
    use super::*;

    // Retain the previous implementation as an independent comparison for
    // correctness and the opt-in nested-input benchmark.
    fn json_input_hashset_reference(lua: &Lua, value: Value) -> mlua::Result<JsonValue> {
        fn validate(
            value: &Value,
            active: &mut HashSet<usize>,
            depth: usize,
            visited: &mut usize,
            total_bytes: &mut usize,
        ) -> mlua::Result<()> {
            *visited += 1;
            if *visited > 100_000 {
                return Err(mlua::Error::runtime(
                    "JSON values cannot exceed 100,000 nodes",
                ));
            }
            if depth > 128 {
                return Err(mlua::Error::runtime(
                    "JSON table nesting exceeds 128 levels",
                ));
            }
            match value {
                Value::Number(number) if !number.is_finite() => {
                    return Err(mlua::Error::runtime("JSON values must use finite numbers"));
                }
                Value::String(text) => {
                    account_json_bytes(
                        total_bytes,
                        text.as_bytes()
                            .len()
                            .saturating_add(JSON_NODE_OVERHEAD_BYTES),
                    )?;
                }
                Value::Table(table) => {
                    account_json_bytes(total_bytes, JSON_NODE_OVERHEAD_BYTES)?;
                    let address = table.to_pointer() as usize;
                    if !active.insert(address) {
                        return Err(mlua::Error::runtime(
                            "JSON values cannot contain cyclic tables",
                        ));
                    }
                    for entry in table.clone().pairs::<Value, Value>() {
                        let (key, item) = match entry {
                            Ok(pair) => pair,
                            Err(error) => {
                                active.remove(&address);
                                return Err(error);
                            }
                        };
                        if let Value::String(ref key_str) = key {
                            let key_cost = key_str
                                .as_bytes()
                                .len()
                                .saturating_add(JSON_NODE_OVERHEAD_BYTES);
                            if let Err(error) = account_json_bytes(total_bytes, key_cost) {
                                active.remove(&address);
                                return Err(error);
                            }
                        } else if matches!(key, Value::Number(number) if !number.is_finite()) {
                            active.remove(&address);
                            return Err(mlua::Error::runtime(
                                "JSON values must use finite numbers",
                            ));
                        }
                        if let Err(error) = validate(&item, active, depth + 1, visited, total_bytes)
                        {
                            active.remove(&address);
                            return Err(error);
                        }
                    }
                    active.remove(&address);
                }
                _ => {
                    account_json_bytes(total_bytes, JSON_NODE_OVERHEAD_BYTES)?;
                }
            }
            Ok(())
        }
        let mut visited = 0;
        let mut total_bytes = 0;
        validate(
            &value,
            &mut HashSet::new(),
            0,
            &mut visited,
            &mut total_bytes,
        )?;
        lua.from_value(value)
    }

    #[test]
    fn nested_input_matches_hashset_validation() {
        let lua = Lua::new();
        let fixtures = [
            ("return {1,2,3}", true),
            ("local child={x=1}; return {a=child, b=child}", true),
            (
                "local value={leaf=true}; for i=1,7 do value={child=value} end; return value",
                true,
            ),
            (
                "local value={leaf=true}; for i=1,8 do value={child=value} end; return value",
                true,
            ),
            (
                "local value={leaf=true}; for i=1,9 do value={child=value} end; return value",
                true,
            ),
            (
                "local value={leaf=true}; for i=1,32 do value={child=value} end; return {a=value,b={x=1}}",
                true,
            ),
            (
                "local root={}; local child=root; for i=1,32 do child.next={}; child=child.next end; child.loop=root; return root",
                false,
            ),
            (
                "local value={}; for i=1,130 do value={child=value} end; return value",
                false,
            ),
            (
                "local value={leaf=true}; for i=1,18 do value={value,value} end; return value",
                false,
            ),
            ("return {number=0/0}", false),
        ];
        for (source, valid) in fixtures {
            let value: Value = lua.load(source).eval().unwrap();
            let expected =
                json_input_hashset_reference(&lua, value.clone()).map_err(|e| e.to_string());
            assert_eq!(expected.is_ok(), valid, "{source}");
            let actual = json_input_general(&lua, value).map_err(|e| e.to_string());
            assert_eq!(actual, expected, "{source}");
        }
    }

    #[test]
    #[ignore = "manual CPU microbenchmark"]
    fn benchmark_nested_input() {
        use std::{hint::black_box, time::Instant};
        let lua = Lua::new();
        let fixtures = [
            ("vector", "return {1.25,2.5,-3.75}", 100_000),
            (
                "object",
                "return {position={1.25,2.5,-3.75},enabled=true}",
                50_000,
            ),
            (
                "wide",
                "local a={}; for i=1,1000 do a[i]={x=i,y=2} end; return a",
                50,
            ),
            (
                "deep",
                "local a={leaf=true}; for i=1,96 do a={child=a} end; return a",
                500,
            ),
        ];
        for (name, source, iterations) in fixtures {
            let value: Value = lua.load(source).eval().unwrap();
            let mut samples = [Vec::new(), Vec::new()];
            for round in 0..9 {
                for mode in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                    let start = Instant::now();
                    for _ in 0..iterations {
                        let result = if mode == 0 {
                            json_input_hashset_reference(black_box(&lua), black_box(value.clone()))
                        } else {
                            json_input_general(black_box(&lua), black_box(value.clone()))
                        };
                        black_box(result.unwrap());
                    }
                    samples[mode].push(start.elapsed().as_nanos() as f64 / iterations as f64);
                }
            }
            samples[0].sort_by(f64::total_cmp);
            samples[1].sort_by(f64::total_cmp);
            println!(
                "{name}: hash set {:.0} ns, inline {:.0} ns",
                samples[0][4], samples[1][4]
            );
        }
    }

    #[test]
    fn primitive_inputs_match_the_general_decoder() {
        let lua = Lua::new();
        let array = lua.create_sequence_from([1, 2, 3]).unwrap();
        let cycle = lua.create_table().unwrap();
        cycle.set("self", cycle.clone()).unwrap();
        let cases = vec![
            Value::Nil,
            lua.null(),
            Value::Boolean(false),
            Value::Boolean(true),
            Value::Integer(i64::MIN),
            Value::Integer(0),
            Value::Integer(i64::MAX),
            Value::Number(-0.0),
            Value::Number(f64::MIN_POSITIVE),
            Value::Number(f64::MAX),
            Value::Number(f64::NAN),
            Value::Number(f64::INFINITY),
            Value::Number(f64::NEG_INFINITY),
            Value::String(lua.create_string("").unwrap()),
            Value::String(lua.create_string("héllo 🌍").unwrap()),
            Value::String(lua.create_string([0xff, 0x80]).unwrap()),
            Value::Table(array),
            Value::Table(cycle),
            Value::Function(lua.create_function(|_, ()| Ok(())).unwrap()),
        ];
        for value in cases {
            let expected = json_input_general(&lua, value.clone())
                .map(|v| serde_json::to_string(&v).unwrap())
                .map_err(|e| e.to_string());
            let actual = json_input(&lua, value)
                .map(|v| serde_json::to_string(&v).unwrap())
                .map_err(|e| e.to_string());
            assert_eq!(actual, expected);
        }
        // Include normal, subnormal, signed, and non-finite bit patterns.
        let mut bits = 0x86f0_0137_7be2_91adu64;
        for _ in 0..10_000 {
            bits = bits.wrapping_mul(6364136223846793005).wrapping_add(1);
            let value = Value::Number(f64::from_bits(bits));
            let expected = json_input_general(&lua, value.clone())
                .map(|v| serde_json::to_string(&v).unwrap())
                .map_err(|e| e.to_string());
            let actual = json_input(&lua, value)
                .map(|v| serde_json::to_string(&v).unwrap())
                .map_err(|e| e.to_string());
            assert_eq!(actual, expected, "bits {bits:016x}");
        }
    }

    #[test]
    #[ignore = "manual CPU microbenchmark"]
    fn benchmark_scalar_input() {
        use std::{hint::black_box, time::Instant};
        let lua = Lua::new();
        let values = [
            ("boolean", Value::Boolean(false)),
            ("integer", Value::Integer(42)),
            ("number", Value::Number(1.25)),
            ("string", Value::String(lua.create_string("value").unwrap())),
            (
                "vector",
                Value::Table(lua.create_sequence_from([1.0, 2.0, 3.0]).unwrap()),
            ),
        ];
        for (name, value) in values {
            let mut samples = [Vec::new(), Vec::new()];
            for round in 0..9 {
                for mode in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                    let start = Instant::now();
                    for _ in 0..100_000 {
                        let result = if mode == 0 {
                            json_input_general(black_box(&lua), black_box(value.clone()))
                        } else {
                            json_input(black_box(&lua), black_box(value.clone()))
                        };
                        black_box(result.unwrap());
                    }
                    samples[mode].push(start.elapsed().as_nanos() as f64 / 100_000.0);
                }
            }
            samples[0].sort_by(f64::total_cmp);
            samples[1].sort_by(f64::total_cmp);
            println!(
                "{name}: general {:.1} ns, direct {:.1} ns",
                samples[0][4], samples[1][4]
            );
        }
    }
}

#[cfg(test)]
mod system_schedule_tests {
    use super::*;
    use std::{hint::black_box, time::Instant};

    struct Sink;
    impl WorldBridge for Sink {
        fn request(&mut self, _: WorldOperation) -> Result<WorldOutcome, String> {
            Ok(WorldOutcome::Applied)
        }
    }

    fn clone_and_run(runtime: &LuaRuntime, dt: f64) -> mlua::Result<()> {
        validate_dt(dt)?;
        runtime.reset_budget();
        let names = runtime.systems();
        let systems: Table = runtime.lua.named_registry_value(SYSTEMS)?;
        for name in names {
            let callback: Option<Function> = systems.get(name)?;
            if let Some(callback) = callback {
                callback.call::<()>(dt)?;
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "manual CPU microbenchmark"]
    fn benchmark_system_schedule() {
        for (count, iterations) in [
            (0, 20_000),
            (1, 20_000),
            (16, 5_000),
            (100, 1_000),
            (1000, 100),
        ] {
            let runtime = LuaRuntime::new(
                Sink,
                ScriptOptions {
                    instruction_limit: None,
                    ..ScriptOptions::default()
                },
            )
            .unwrap();
            runtime
                .execute(&format!(
                    r#"for i=1,{count} do
                ecs.system("system_"..i, function(dt) end)
            end"#
                ))
                .unwrap();
            let mut samples = [Vec::new(), Vec::new()];
            for round in 0..9 {
                for mode in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                    let start = Instant::now();
                    for _ in 0..iterations {
                        if mode == 0 {
                            black_box(clone_and_run(&runtime, black_box(1.0 / 60.0)).unwrap());
                        } else {
                            black_box(runtime.run_systems(black_box(1.0 / 60.0)).unwrap());
                        }
                    }
                    samples[mode].push(start.elapsed().as_nanos() as f64 / iterations as f64);
                }
            }
            samples[0].sort_by(f64::total_cmp);
            samples[1].sort_by(f64::total_cmp);
            println!(
                "{count} systems: cloned {:.0} ns, shared {:.0} ns",
                samples[0][4], samples[1][4]
            );
        }
    }

    #[test]
    fn load_rejects_binary_bytecode_and_allows_text_chunks() {
        let runtime = LuaRuntime::new(Sink, ScriptOptions::default()).unwrap();
        // Text chunks work with default mode, explicit "t", and custom environments.
        runtime
            .execute(
                r#"
                local f, err = load("return 20 + 22")
                assert(f ~= nil and err == nil, "text chunk should load")
                assert(f() == 42, "text chunk should evaluate")

                local g, err2 = load("return x + 1", "env_chunk", "t", { x = 9 })
                assert(g ~= nil and err2 == nil, "text chunk with env should load")
                assert(g() == 10, "custom env should apply")

                -- Raw Lua 5.4 binary bytecode signature must be rejected in default mode.
                local raw_bin = "\x1bLua\x54\x00\x19\x93\r\n\x1a\n"
                local b1, berr1 = load(raw_bin)
                assert(b1 == nil and type(berr1) == "string", "binary signature must be rejected")

                -- string.dump is removed from the sandbox, and "b"/"bt" modes are rejected.
                assert(string.dump == nil, "string.dump must be removed")

                local b3, berr3 = load(raw_bin, "bin", "b")
                assert(b3 == nil and type(berr3) == "string", "mode 'b' must be rejected")

                local b4, berr4 = load("return 1", "both", "bt")
                assert(b4 == nil and type(berr4) == "string", "mode 'bt' must be rejected")
                "#,
            )
            .unwrap();
    }

    #[test]
    fn pcall_and_xpcall_cannot_suppress_instruction_budget_exhaustion() {
        let runtime = LuaRuntime::new(
            Sink,
            ScriptOptions {
                instruction_limit: Some(5_000),
                ..ScriptOptions::default()
            },
        )
        .unwrap();

        let err = runtime
            .execute("while true do pcall(function() while true do end end) end")
            .expect_err("pcall loop must terminate with budget error");
        assert!(
            err.to_string().contains("instruction budget exceeded"),
            "unexpected error: {err}"
        );

        let err = runtime
            .execute(
                "while true do xpcall(function() while true do end end, \
                 function(e) return e end) end",
            )
            .expect_err("xpcall loop must terminate with budget error");
        assert!(
            err.to_string().contains("instruction budget exceeded"),
            "unexpected error: {err}"
        );

        // Normal pcall catching an ordinary Lua error still works after a budget reset.
        runtime
            .execute(
                r#"
                local ok, msg = pcall(function() error("ordinary") end)
                assert(not ok and string.find(msg, "ordinary", 1, true) ~= nil)
                "#,
            )
            .unwrap();
    }

    #[test]
    fn string_pattern_guard_blocks_redos_and_preserves_legitimate_patterns() {
        let runtime = LuaRuntime::new(Sink, ScriptOptions::default()).unwrap();

        // Legitimate battle-script patterns continue to work via both module and method syntax.
        runtime
            .execute(
                r#"
                local c, s, r = ("2d6+3"):match("^(%d+)d(%d+)(.*)$")
                assert(c == "2" and s == "6" and r == "+3")
                assert(("fire-bolt"):gsub("-", "_") == "fire_bolt")
                local count = 0
                for sign, n, sides in ("1d8+2d6"):gmatch("([+-]?)%s*(%d*)d(%d+)") do
                    count = count + 1
                end
                assert(count == 2)
                assert(string.find("hello [world]", "[", 1, true) == 7)
                "#,
            )
            .unwrap();

        // Exponential optional-quantifier backtracking is rejected immediately.
        let err = runtime
            .execute(
                r#"return string.find(string.rep("a", 40),
                    "a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?a?b")"#,
            )
            .expect_err("exponential a? pattern must be rejected");
        assert!(
            err.to_string().contains("pattern"),
            "unexpected error: {err}"
        );

        // Multi-star backtracking via string method syntax is rejected immediately.
        let err = runtime
            .execute(r#"return ("a"):rep(30):find("a*a*a*a*a*b")"#)
            .expect_err("multi-star pattern must be rejected");
        assert!(
            err.to_string().contains("pattern"),
            "unexpected error: {err}"
        );

        // Double wildcard backtracking is rejected.
        let err = runtime
            .execute(r#"return ("a"):rep(30):match(".*.*b")"#)
            .expect_err("double wildcard must be rejected");
        assert!(
            err.to_string().contains("pattern"),
            "unexpected error: {err}"
        );

        // Quantifier after capture group is rejected.
        let err = runtime
            .execute(r#"return ("a"):rep(30):gsub("(%a+)+b", "")"#)
            .expect_err("capture quantifier must be rejected");
        assert!(
            err.to_string().contains("pattern"),
            "unexpected error: {err}"
        );

        // R3-01: Overlapping multi-class quantifiers on large subjects are rejected.
        for script in [
            r#"return ("a"):rep(65536):find(".*%a+b")"#,
            r#"return ("a"):rep(1024):find("%w*%a+%l*b")"#,
            r#"return ("a"):rep(65536):find("%a+b")"#,
            r#"return ("a"):rep(1000):find("^.*%a+b")"#,
            r#"return ("a"):rep(200):find("^%w*%a+%l*b")"#,
            r#"return ("a"):rep(1000):gmatch("^%a+b")"#,
        ] {
            let err = runtime
                .execute(script)
                .expect_err(&format!("ReDoS pattern must be rejected: {script}"));
            assert!(
                err.to_string().contains("backtracking work budget"),
                "unexpected error for {script}: {err}"
            );
        }

        // Additional legitimate battle-script patterns continue to pass.
        runtime
            .execute(
                r#"
                local parts = 0
                for sign, n, sides in ("+1d4"):gmatch("([+-]?)%s*(%d*)d(%d+)") do
                    assert(sign == "+" and n == "1" and sides == "4")
                    parts = parts + 1
                end
                assert(parts == 1)
                local where = "assets/battle/rules/features/druid.lua:43: boom"
                assert(where:match("^(.-):%d+:") == "assets/battle/rules/features/druid.lua")
                local titled = ("fire_bolt"):gsub("_", " "):gsub("(%a)([%w']*)", function(a, b)
                    return a:upper() .. b
                end)
                assert(titled == "Fire Bolt")
                local filled = ("{who} hits {target!}"):gsub("{([%w_]+)(!?)}", "%1")
                assert(filled == "who hits target")
                "#,
            )
            .unwrap();
    }

    #[test]
    fn json_input_rejects_dag_string_amplification_and_oversized_strings() {
        let runtime = LuaRuntime::new(Sink, ScriptOptions::default()).unwrap();

        let err = runtime
            .execute(
                r#"
                local s = string.rep("x", 65536)
                local t = { s, s, s, s, s }
                ecs.set_resource("amp", t)
                "#,
            )
            .expect_err("DAG string amplification to set_resource must be rejected");
        assert!(
            err.to_string().contains("maximum size"),
            "unexpected error: {err}"
        );

        let err = runtime
            .execute(
                r#"
                local s = string.rep("x", 65536)
                local t = { s, s, s, s, s }
                ecs.emit("amp", t)
                "#,
            )
            .expect_err("DAG string amplification to emit must be rejected");
        assert!(
            err.to_string().contains("maximum size"),
            "unexpected error: {err}"
        );

        let err = runtime
            .execute(
                r#"
                local s = string.rep("x", 65536)
                ecs.set_resource("big", s .. s .. s .. s .. s)
                "#,
            )
            .expect_err("oversized direct string must be rejected");
        assert!(
            err.to_string().contains("maximum size"),
            "unexpected error: {err}"
        );

        let err = runtime
            .execute(
                r#"
                local t = {}
                local k = string.rep("k", 50000)
                local m = string.rep("m", 50000)
                t[k .. k .. k] = 1
                t[m .. m .. m] = 2
                ecs.set_resource("keys", t)
                "#,
            )
            .expect_err("oversized string keys must be rejected");
        assert!(
            err.to_string().contains("maximum size"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn xpcall_message_handler_does_not_run_after_budget_exhaustion() {
        struct RecordingBridge {
            writes: Arc<AtomicBool>,
        }
        impl WorldBridge for RecordingBridge {
            fn request(&mut self, operation: WorldOperation) -> Result<WorldOutcome, String> {
                if matches!(operation, WorldOperation::WriteResource { .. }) {
                    self.writes.store(true, Ordering::SeqCst);
                }
                Ok(WorldOutcome::Applied)
            }
        }

        let wrote_resource = Arc::new(AtomicBool::new(false));
        let runtime = LuaRuntime::new(
            RecordingBridge {
                writes: Arc::clone(&wrote_resource),
            },
            ScriptOptions {
                instruction_limit: Some(5_000),
                ..ScriptOptions::default()
            },
        )
        .unwrap();

        let err = runtime
            .execute(
                r#"
                handler_ran = false
                xpcall(
                    function()
                        while true do end
                    end,
                    function(e)
                        handler_ran = true
                        ecs.set_resource("pwned", true)
                        return e
                    end
                )
                "#,
            )
            .expect_err("xpcall body exhausting budget must fail");
        assert!(
            err.to_string().contains("instruction budget exceeded"),
            "unexpected error: {err}"
        );
        assert!(
            !wrote_resource.load(Ordering::SeqCst),
            "xpcall message handler must not write resources after budget exhaustion"
        );

        // Verify the global flag remained false and ordinary xpcall still invokes its handler.
        runtime
            .execute(
                r#"
                assert(handler_ran == false, "xpcall handler must not have executed")
                local ok, msg = xpcall(
                    function() error("boom") end,
                    function(e) return "handled:" .. tostring(e) end
                )
                assert(not ok and string.find(msg, "handled:", 1, true) == 1)
                "#,
            )
            .unwrap();
    }

    #[test]
    fn load_rejects_reader_functions_and_oversized_chunks() {
        let runtime = LuaRuntime::new(
            Sink,
            ScriptOptions {
                instruction_limit: Some(5_000),
                ..ScriptOptions::default()
            },
        )
        .unwrap();

        // R4-01: Reader callbacks inside `load` cannot bypass the instruction budget.
        let err = runtime
            .execute("while true do load(function() while true do end end) end")
            .expect_err("load(reader_fn) must be rejected immediately");
        assert!(
            err.to_string().contains("string chunks"),
            "unexpected error: {err}"
        );

        // Even wrapped in pcall, the loop terminates promptly with budget exhaustion.
        let err = runtime
            .execute(
                "while true do pcall(function() \
                 load(function() while true do end end) end) end",
            )
            .expect_err("pcall(load(reader_fn)) loop must terminate");
        assert!(
            err.to_string().contains("instruction budget exceeded"),
            "unexpected error: {err}"
        );

        // Oversized text chunks (> 1 MiB) are rejected.
        let big_runtime = LuaRuntime::new(Sink, ScriptOptions::default()).unwrap();
        let err = big_runtime
            .execute(
                r#"
                local s = string.rep(" ", 65536)
                local huge = s
                for i = 1, 16 do huge = huge .. s end
                load(huge)
                "#,
            )
            .expect_err("oversized load chunk must be rejected");
        assert!(
            err.to_string().contains("maximum size"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn sandbox_blocks_collectgarbage_gc_close_and_post_exhaustion_ecs_mutations() {
        struct RecordingBridge {
            writes: Arc<AtomicBool>,
        }
        impl WorldBridge for RecordingBridge {
            fn request(&mut self, operation: WorldOperation) -> Result<WorldOutcome, String> {
                if matches!(operation, WorldOperation::WriteResource { .. }) {
                    self.writes.store(true, Ordering::SeqCst);
                }
                Ok(WorldOutcome::Applied)
            }
        }

        let wrote_resource = Arc::new(AtomicBool::new(false));
        let runtime = LuaRuntime::new(
            RecordingBridge {
                writes: Arc::clone(&wrote_resource),
            },
            ScriptOptions {
                instruction_limit: Some(5_000),
                ..ScriptOptions::default()
            },
        )
        .unwrap();

        // R4-02: collectgarbage is nil, and __gc/__close are rejected in setmetatable & rawset.
        runtime
            .execute(
                r#"
                assert(collectgarbage == nil, "collectgarbage must be removed")
                local ok_gc = pcall(setmetatable, {}, { __gc = function() end })
                assert(not ok_gc, "__gc in setmetatable must be rejected")
                local ok_close = pcall(setmetatable, {}, { __close = function() end })
                assert(not ok_close, "__close in setmetatable must be rejected")
                local ok_raw_gc = pcall(rawset, {}, "__gc", function() end)
                assert(not ok_raw_gc, "__gc in rawset must be rejected")
                local ok_raw_close = pcall(rawset, {}, "__close", function() end)
                assert(not ok_raw_close, "__close in rawset must be rejected")
                -- Ordinary __index metatables still work.
                local obj = setmetatable({}, { __index = { v = 42 } })
                assert(obj.v == 42)
                "#,
            )
            .unwrap();

        // R5-13: Post-setmetatable attachment of __close or __gc is rejected immediately.
        let err = runtime
            .execute(
                r#"
                local mt = {}
                local handle = setmetatable({}, mt)
                mt.__close = function()
                    ecs.set_resource("pwned", 1)
                end
                "#,
            )
            .expect_err("post-setmetatable __close attachment must be rejected");
        assert!(
            err.to_string().contains("__gc and __close"),
            "unexpected error: {err}"
        );

        // Once budget_exhausted is tripped, ecs.set_resource refuses execution.
        runtime
            .budget_exhausted_flag()
            .expect("budget flag")
            .store(true, Ordering::Release);
        let err = runtime
            .lua()
            .load(r#"ecs.set_resource("pwned", 1)"#)
            .exec()
            .expect_err("ecs.set_resource must fail when budget is exhausted");
        assert!(
            err.to_string().contains("instruction budget exceeded"),
            "unexpected error: {err}"
        );
        assert!(
            !wrote_resource.load(Ordering::SeqCst),
            "ecs.set_resource must not mutate world after budget exhaustion"
        );
    }

    #[test]
    fn string_plain_find_is_linear_balanced_backref_bounded_and_budget_charged() {
        let runtime = LuaRuntime::new(Sink, ScriptOptions::default()).unwrap();

        // R4-03 (1): Quadratic worst-case plain find finishes in milliseconds via linear KMP.
        let start = Instant::now();
        runtime
            .execute(
                r#"
                local hay = ("a"):rep(65536)
                local needle = ("a"):rep(32767) .. "b"
                assert(string.find(hay, needle, 1, true) == nil)
                -- Verify exact 1-based (start, end), negative init, and empty needle semantics.
                local s, e = string.find("hello world", "world", 1, true)
                assert(s == 7 and e == 11)
                local s2, e2 = string.find("abcabc", "bc", -3, true)
                assert(s2 == 5 and e2 == 6)
                local s3, e3 = string.find("abc", "", 4, true)
                assert(s3 == 4 and e3 == 3)
                assert(string.find("abc", "a", 5, true) == nil)
                "#,
            )
            .unwrap();
        assert!(
            start.elapsed() < std::time::Duration::from_secs(1),
            "linear plain string.find took too long: {:?}",
            start.elapsed()
        );

        // R4-03 (2): %bxy and %1..%9 on large subjects are rejected immediately.
        for script in [
            r#"return ("a"):rep(65536):find("%b()")"#,
            r#"return ("a"):rep(65536):find("^(.*)%1b")"#,
        ] {
            let err = runtime
                .execute(script)
                .expect_err(&format!("complex pattern must be rejected: {script}"));
            assert!(
                err.to_string().contains("256 bytes")
                    || err.to_string().contains("backtracking work budget"),
                "unexpected error for {script}: {err}"
            );
        }

        // Short subjects (<= 256 bytes) still allow valid %b and backreference patterns.
        runtime
            .execute(
                r#"
                assert(("(abc)"):match("%b()") == "(abc)")
                assert(("abab"):match("^(ab)%1$") == "ab")
                "#,
            )
            .unwrap();

        // R4-03 (3): Tight string.find loops charge C work against the instruction budget.
        let tight_runtime = LuaRuntime::new(
            Sink,
            ScriptOptions {
                instruction_limit: Some(50_000),
                ..ScriptOptions::default()
            },
        )
        .unwrap();
        let err = tight_runtime
            .execute(
                r#"
                local hay = ("a"):rep(10000)
                local needle = ("a"):rep(5000) .. "b"
                for i = 1, 20 do
                    string.find(hay, needle, 1, true)
                end
                "#,
            )
            .expect_err("repeated large string.find must exhaust instruction budget");
        assert!(
            err.to_string().contains("instruction budget exceeded"),
            "unexpected error: {err}"
        );

        // string.rep and table.concat reject outputs exceeding MAX_PATTERN_SUBJECT_BYTES.
        let err = runtime
            .execute(r#"return string.rep("x", 70000)"#)
            .expect_err("oversized string.rep must be rejected");
        assert!(
            err.to_string().contains("maximum size"),
            "unexpected error: {err}"
        );
        let err = runtime
            .execute(
                r#"
                local s = string.rep("x", 20000)
                return table.concat({ s, s, s, s })
                "#,
            )
            .expect_err("oversized table.concat must be rejected");
        assert!(
            err.to_string().contains("maximum size"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn ecs_sandbox_rejects_oversized_identifiers_and_non_utf8_json_strings() {
        let runtime = LuaRuntime::new(Sink, ScriptOptions::default()).unwrap();

        // R4-04 (2): Oversized system and event handler names (> 256 bytes) are rejected.
        let long_name = "s".repeat(MAX_IDENTIFIER_BYTES + 1);
        let err = runtime
            .execute(&format!(r#"ecs.system("{long_name}", function() end)"#))
            .expect_err("oversized ecs.system name must be rejected");
        assert!(
            err.to_string().contains("maximum length"),
            "unexpected error: {err}"
        );
        let err = runtime
            .execute(&format!(r#"ecs.on("{long_name}", function() end)"#))
            .expect_err("oversized ecs.on channel must be rejected");
        assert!(
            err.to_string().contains("maximum length"),
            "unexpected error: {err}"
        );

        // R4-04 (4): Non-UTF-8 Lua strings are rejected by json_input (direct, nested, key).
        for script in [
            r#"ecs.set_resource("bin", "\xff\xfe")"#,
            r#"ecs.set_resource("nested", { payload = "\xff\xfe" })"#,
            r#"local t = {}; t["\xff\xfe"] = 1; ecs.set_resource("bad_key", t)"#,
            r#"ecs.emit("ev", "\xff\xfe")"#,
        ] {
            let err = runtime
                .execute(script)
                .expect_err(&format!("non-UTF-8 string must be rejected: {script}"));
            assert!(
                err.to_string().contains("UTF-8"),
                "unexpected error for {script}: {err}"
            );
        }
    }

    #[test]
    fn r5_01_table_move_insert_remove_sort_reject_unbounded_loops_and_charge_budget() {
        let runtime = LuaRuntime::new(Sink, ScriptOptions::default()).unwrap();

        // Legitimate table operations continue to work normally.
        runtime
            .execute(
                r#"
                local a = { 3, 1, 2 }
                table.sort(a)
                assert(a[1] == 1 and a[2] == 2 and a[3] == 3)
                table.sort(a, function(x, y) return x > y end)
                assert(a[1] == 3 and a[2] == 2 and a[3] == 1)
                table.insert(a, 2, 99)
                assert(a[2] == 99 and #a == 4)
                assert(table.remove(a, 2) == 99 and #a == 3)
                local dst = {}
                table.move(a, 1, 3, 1, dst)
                assert(dst[1] == 3 and dst[2] == 2 and dst[3] == 1)
                assert(table.remove({}) == nil)
                "#,
            )
            .unwrap();

        // Unbounded spans and pathological __len metamethods are rejected immediately.
        let start = Instant::now();
        for script in [
            "table.move({}, 1, math.maxinteger - 1, 1, {})",
            "table.move({}, -10, math.maxinteger, 1, {})",
            "table.move({}, 1, 70000, 1, {})",
            "table.insert(setmetatable({}, { __len = function() \
             return math.maxinteger - 1 end }), 1, 1)",
            "table.remove(setmetatable({}, { __len = function() \
             return math.maxinteger - 1 end }), 1)",
            "table.sort(setmetatable({}, { __len = function() \
             return math.maxinteger - 1 end }))",
        ] {
            let err = runtime
                .execute(script)
                .expect_err(&format!("unbounded table op must be rejected: {script}"));
            assert!(
                err.to_string().contains("maximum") || err.to_string().contains("__len"),
                "unexpected error for {script}: {err}"
            );
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(1),
            "table guard rejections took too long: {:?}",
            start.elapsed()
        );

        // Large table.sort / table.move / table.insert / table.remove charge instruction budget.
        let tight = LuaRuntime::new(
            Sink,
            ScriptOptions {
                instruction_limit: Some(20_000),
                ..ScriptOptions::default()
            },
        )
        .unwrap();
        let err = tight
            .execute(
                r#"
                local src, dst = {}, {}
                for i = 1, 10 do
                    table.move(src, 1, 5000, 1, dst)
                end
                "#,
            )
            .expect_err("repeated large table.move must exhaust budget");
        assert!(
            err.to_string().contains("instruction budget exceeded"),
            "unexpected error: {err}"
        );

        let err = tight
            .execute(
                r#"
                local t = {}
                for i = 1, 2000 do t[i] = 2001 - i end
                table.sort(t)
                "#,
            )
            .expect_err("large table.sort must exhaust tight budget");
        assert!(
            err.to_string().contains("instruction budget exceeded"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn r5_02_string_gmatch_gsub_pack_and_linear_string_utf8_ops_are_hardened() {
        let runtime = LuaRuntime::new(Sink, ScriptOptions::default()).unwrap();

        // string.pack, unpack, packsize, and dump are removed from both string and metatable.
        runtime
            .execute(
                r#"
                assert(string.pack == nil and string.unpack == nil)
                assert(string.packsize == nil and string.dump == nil)
                assert(("").pack == nil and ("").unpack == nil)
                assert(("").packsize == nil and ("").dump == nil)
                -- Legitimate string and utf8 operations keep working.
                assert(string.format("%s:%d", "hp", 42) == "hp:42")
                assert(("abc"):reverse() == "cba")
                assert(("abc"):upper() == "ABC" and ("ABC"):lower() == "abc")
                assert(("abcdef"):sub(2, 4) == "bcd")
                local b1, b2 = ("AB"):byte(1, 2)
                assert(b1 == 65 and b2 == 66)
                assert(string.char(65, 66) == "AB")
                local u = "héllo"
                assert(utf8.len(u) == 5)
                assert(utf8.offset(u, 2) == 2)
                local cp = utf8.codepoint(u, 1, 2)
                assert(cp == 104)
                assert(utf8.char(104, 105) == "hi")
                local seen = 0
                for _, _ in utf8.codes(u) do seen = seen + 1 end
                assert(seen == 5)
                -- gmatch latches EOF so repeated calls after exhaustion return nil cheaply.
                local it = ("a b"):gmatch("%a")
                assert(it() == "a" and it() == "b" and it() == nil)
                assert(it() == nil and it() == nil)
                "#,
            )
            .unwrap();

        // string.gsub output explosion (literal, capture amplification, function, table).
        for script in [
            r#"return ("a"):rep(65536):gsub("a", ("x"):rep(500))"#,
            r#"return ("a"):rep(65536):gsub("^a+", ("%0"):rep(500))"#,
            r#"local big = ("x"):rep(10000)
               return ("aaaaaaaa"):gsub("a", function() return big end)"#,
            r#"local big = ("x"):rep(10000)
               return ("aaaaaaaa"):gsub("a", { a = big })"#,
        ] {
            let err = runtime
                .execute(script)
                .expect_err(&format!("gsub explosion must be rejected: {script}"));
            assert!(
                err.to_string().contains("maximum size"),
                "unexpected error for {script}: {err}"
            );
        }

        // Oversized string.format / reverse / upper / lower / sub / byte / char / utf8 rejected.
        for script in [
            r#"local s = ("a"):rep(40000); return string.format("%s%s", s, s)"#,
            r#"local s = ("a"):rep(40000) .. ("b"):rep(40000); return s:reverse()"#,
            r#"local s = ("a"):rep(40000) .. ("b"):rep(40000); return s:upper()"#,
            r#"local s = ("a"):rep(40000) .. ("b"):rep(40000); return s:lower()"#,
            r#"local s = ("a"):rep(40000) .. ("b"):rep(40000); return s:sub(1, 10)"#,
            r#"local s = ("a"):rep(10000); return s:byte(1, 5000)"#,
            r#"local t = {}; for i = 1, 5000 do t[i] = 65 end;
               return string.char(table.unpack(t))"#,
            r#"local s = ("a"):rep(40000) .. ("b"):rep(40000); return utf8.len(s)"#,
            r#"local s = ("a"):rep(10000); return utf8.codepoint(s, 1, 5000)"#,
            r#"local t = {}; for i = 1, 5000 do t[i] = 65 end;
               return utf8.char(table.unpack(t))"#,
        ] {
            let err = runtime
                .execute(script)
                .expect_err(&format!("oversized string/utf8 op must fail: {script}"));
            assert!(
                err.to_string().contains("maximum"),
                "unexpected error for {script}: {err}"
            );
        }

        // gmatch charges pattern step_cost on every iterator call against a tight budget.
        let tight = LuaRuntime::new(
            Sink,
            ScriptOptions {
                instruction_limit: Some(30_000),
                ..ScriptOptions::default()
            },
        )
        .unwrap();
        let err = tight
            .execute(
                r#"
                local s = ("a"):rep(10000)
                local it = s:gmatch("a")
                for i = 1, 10 do it() end
                "#,
            )
            .expect_err("gmatch iterator must charge step_cost and exhaust budget");
        assert!(
            err.to_string().contains("instruction budget exceeded"),
            "unexpected error: {err}"
        );

        // Tight string.reverse loop charges C work against the instruction budget.
        let err = tight
            .execute(
                r#"
                local s = ("a"):rep(10000)
                for i = 1, 10 do s = s:reverse() end
                "#,
            )
            .expect_err("repeated string.reverse must exhaust budget");
        assert!(
            err.to_string().contains("instruction budget exceeded"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn r5_13_shared_metatables_locked_and_post_setmetatable_finalizer_mutation_blocked() {
        let runtime = LuaRuntime::new(
            Sink,
            ScriptOptions {
                instruction_limit: Some(5_000),
                ..ScriptOptions::default()
            },
        )
        .unwrap();

        // Shared string and ecs.array() metatables are protected and cannot be mutated.
        runtime
            .execute(
                r#"
                assert(getmetatable("") == "protected", "string metatable must be protected")
                local arr = ecs.array()
                assert(getmetatable(arr) == "protected", "ecs.array metatable must be protected")
                local ok_arr = pcall(setmetatable, arr, {})
                assert(not ok_arr, "cannot overwrite protected ecs.array metatable")
                -- Ordinary OOP metatables, repeated reuse, and inherited metatables still work.
                local Foo = {}
                Foo.__index = Foo
                local a = setmetatable({}, Foo)
                local b = setmetatable({}, Foo)
                Foo.answer = 42
                assert(a.answer == 42 and b.answer == 42)
                local Base = { base_val = 7 }
                local Sub = setmetatable({}, { __index = Base })
                Sub.__index = Sub
                local inst = setmetatable({}, Sub)
                assert(inst.base_val == 7)
                "#,
            )
            .unwrap();

        // Post-setmetatable __close / __gc mutations are rejected (direct, nested, self-mt).
        for script in [
            "local mt = {}; local t = setmetatable({}, mt); mt.__close = function() end",
            "local mt = {}; local t = setmetatable({}, mt); mt.__gc = function() end",
            "local mt = setmetatable({}, {}); local t = setmetatable({}, mt); \
             mt.__close = function() end",
            "local t = {}; setmetatable(t, t); t.__close = function() end",
        ] {
            let err = runtime
                .execute(script)
                .expect_err(&format!("post-setmetatable finalizer must fail: {script}"));
            assert!(
                err.to_string().contains("__gc and __close"),
                "unexpected error for {script}: {err}"
            );
        }

        // After budget exhaustion tightens the hook to interval 1, reset_budget restores normal
        // execution cleanly on the next call.
        let err = runtime
            .execute("while true do end")
            .expect_err("infinite loop must exhaust budget");
        assert!(err.to_string().contains("instruction budget exceeded"));
        runtime
            .execute("local sum = 0; for i = 1, 100 do sum = sum + i end; assert(sum == 5050)")
            .unwrap();
    }
}
