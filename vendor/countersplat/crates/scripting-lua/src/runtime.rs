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
};

const SYSTEMS: &str = "countersplat.lua.systems";
const HANDLERS: &str = "countersplat.lua.handlers";
const HOOK_INTERVAL: u32 = 1_000;
const MAX_PATTERN_SUBJECT_BYTES: usize = 65_536;
const MAX_PATTERN_BYTES: usize = 256;
const MAX_PATTERN_QUANTIFIERS: usize = 4;
const MAX_PATTERN_UNBOUNDED_QUANTIFIERS: usize = 3;
const MAX_PATTERN_BACKTRACK_WORK: u64 = 250_000;
const MAX_PATTERN_CAPTURES: usize = 16;
const MAX_JSON_INPUT_BYTES: usize = 262_144;
const JSON_NODE_OVERHEAD_BYTES: usize = 16;
const MAX_REGISTERED_SYSTEMS: usize = 2_048;
const MAX_EVENT_HANDLER_CHANNELS: usize = 1_024;
const MAX_EVENT_HANDLERS_PER_CHANNEL: usize = 1_024;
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
    /// Maximum number of pending commands submitted to a [crate::ScriptWorker].
    pub worker_queue_capacity: usize,
}

impl Default for ScriptOptions {
    fn default() -> Self {
        Self {
            memory_limit_bytes: Some(64 * 1024 * 1024),
            instruction_limit: Some(10_000_000),
            worker_queue_capacity: 64,
        }
    }
}

/// A thread-local Lua VM and its bridge to the ECS owner.
///
/// Construct this inside its owner thread or use [crate::ScriptWorker], which
/// constructs it there for you. The Lua VM is intentionally not Send.
pub struct LuaRuntime {
    lua: Lua,
    system_order: SystemOrder,
    budget: Option<(Rc<Cell<u64>>, Arc<AtomicBool>, u64)>,
}

impl LuaRuntime {
    /// Create a runtime using the supplied world bridge and execution controls.
    pub fn new(bridge: impl WorldBridge + 'static, options: ScriptOptions) -> mlua::Result<Self> {
        if options.instruction_limit == Some(0)
            || options.memory_limit_bytes == Some(0)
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
        // These base-library functions can access the host filesystem.
        globals.set("dofile", Value::Nil)?;
        globals.set("loadfile", Value::Nil)?;
        // Restrict global `load` to text chunks ("t") so untrusted scripts cannot
        // load crafted Lua binary bytecode, which can bypass VM safety checks.
        let raw_load: Function = globals.get("load")?;
        globals.set(
            "load",
            lua.create_function(move |lua, args: mlua::MultiValue| {
                let mut iter = args.into_iter();
                let chunk = iter.next().unwrap_or(Value::Nil);
                let chunkname = iter.next().unwrap_or(Value::Nil);
                let mode = iter.next();
                let env = iter.next();
                match mode {
                    None | Some(Value::Nil) => {}
                    Some(Value::String(ref text)) if text.as_bytes().as_ref() == b"t" => {}
                    Some(_) => {
                        return Ok(mlua::MultiValue::from_vec(vec![
                            Value::Nil,
                            Value::String(
                                lua.create_string("binary bytecode loading is disabled")?,
                            ),
                        ]));
                    }
                }
                let text_mode = Value::String(lua.create_string("t")?);
                if let Some(env_val) = env {
                    raw_load.call::<mlua::MultiValue>((chunk, chunkname, text_mode, env_val))
                } else {
                    raw_load.call::<mlua::MultiValue>((chunk, chunkname, text_mode))
                }
            })?,
        )?;
        lua.set_named_registry_value(SYSTEMS, lua.create_table()?)?;
        lua.set_named_registry_value(HANDLERS, lua.create_table()?)?;
        let budget_exhausted = options
            .instruction_limit
            .map(|_| Arc::new(AtomicBool::new(false)));
        if let Some(ref exhausted) = budget_exhausted {
            wrap_pcall_budget_guard(&lua, &globals, exhausted)?;
        }
        harden_string_patterns(&lua, &globals)?;
        let order = Rc::new(RefCell::new(Rc::new(Vec::new())));
        let bridge: Bridge = Rc::new(RefCell::new(Box::new(bridge)));
        install_ecs_api(&lua, &bridge, &order)?;
        lua.load(include_str!("engine_api.lua"))
            .set_name("engine_api")
            .exec()?;
        let budget =
            if let (Some(limit), Some(exhausted)) = (options.instruction_limit, budget_exhausted) {
                let remaining = Rc::new(Cell::new(limit));
                let hook_remaining = Rc::clone(&remaining);
                let hook_exhausted = Arc::clone(&exhausted);
                lua.set_hook(
                    HookTriggers::new().every_nth_instruction(HOOK_INTERVAL),
                    move |_, _| {
                        if hook_exhausted.load(Ordering::Acquire) {
                            return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
                        }
                        let left = hook_remaining.get();
                        if left <= HOOK_INTERVAL as u64 {
                            hook_remaining.set(0);
                            hook_exhausted.store(true, Ordering::Release);
                            return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
                        }
                        hook_remaining.set(left - HOOK_INTERVAL as u64);
                        Ok(VmState::Continue)
                    },
                )?;
                Some((remaining, exhausted, limit))
            } else {
                None
            };
        Ok(Self {
            lua,
            system_order: order,
            budget,
        })
    }

    fn reset_budget(&self) {
        if let Some((remaining, exhausted, limit)) = &self.budget {
            remaining.set(*limit);
            exhausted.store(false, Ordering::Release);
        }
    }

    /// Execute a script in the VM's persistent global environment.
    pub fn execute(&self, source: &str) -> mlua::Result<()> {
        self.reset_budget();
        self.lua.load(source).set_name("script").exec()
    }

    /// System names in their registration order.
    pub fn systems(&self) -> Vec<String> {
        self.system_order.borrow().as_ref().clone()
    }

    /// Run one named system. The callback receives delta time in seconds.
    pub fn run_system(&self, name: &str, dt: f64) -> mlua::Result<()> {
        validate_dt(dt)?;
        self.reset_budget();
        let systems: Table = self.lua.named_registry_value(SYSTEMS)?;
        let callback: Option<Function> = systems.get(name)?;
        callback
            .ok_or_else(|| mlua::Error::runtime(format!("unknown Lua system '{name}'")))?
            .call(dt)
    }

    /// Run a snapshot of registered system names in registration order.
    ///
    /// Systems removed during a run are skipped; newly registered systems run
    /// on the next call. A failure stops the current pass and is returned.
    pub fn run_systems(&self, dt: f64) -> mlua::Result<()> {
        validate_dt(dt)?;
        self.reset_budget();
        let names = Rc::clone(&self.system_order.borrow());
        let systems: Table = self.lua.named_registry_value(SYSTEMS)?;
        for name in names.iter() {
            let callback: Option<Function> = systems.get(name.as_str())?;
            if let Some(callback) = callback {
                callback.call::<()>(dt)?;
            }
        }
        Ok(())
    }

    /// Deliver a host event to all registered Lua callbacks, in registration order.
    ///
    /// The handler list is snapshotted before dispatch. This does not consume
    /// ECS event queues; use the Lua ecs.drain API for those.
    pub fn dispatch(&self, name: &str, payload: &JsonValue) -> mlua::Result<()> {
        self.reset_budget();
        let handlers: Table = self.lua.named_registry_value(HANDLERS)?;
        let Some(list) = handlers.get::<Option<Table>>(name)? else {
            return Ok(());
        };
        let callbacks = list
            .sequence_values::<Function>()
            .collect::<mlua::Result<Vec<_>>>()?;
        for callback in callbacks {
            callback.call::<()>(self.lua.to_value(payload)?)?;
        }
        Ok(())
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
        self.reset_budget();
        function.call(args)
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

/// Wraps global `pcall` and `xpcall` so Lua code cannot catch or suppress instruction budget
/// exhaustion errors raised by the instruction hook, and `xpcall` message handlers never run
/// after the instruction budget has been exhausted.
fn wrap_pcall_budget_guard(
    lua: &Lua,
    globals: &Table,
    exhausted: &Arc<AtomicBool>,
) -> mlua::Result<()> {
    let raw_pcall: Function = globals.get("pcall")?;
    let pcall_flag = Arc::clone(exhausted);
    globals.set(
        "pcall",
        lua.create_function(move |_, args: mlua::MultiValue| {
            if pcall_flag.load(Ordering::Acquire) {
                return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
            }
            let result = raw_pcall.call::<mlua::MultiValue>(args)?;
            if pcall_flag.load(Ordering::Acquire) {
                return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
            }
            Ok(result)
        })?,
    )?;

    let raw_xpcall: Function = globals.get("xpcall")?;
    let xpcall_flag = Arc::clone(exhausted);
    globals.set(
        "xpcall",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            if xpcall_flag.load(Ordering::Acquire) {
                return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
            }
            let mut values: Vec<Value> = args.into_iter().collect();
            if let Some(Value::Function(original_msgh)) = values.get(1).cloned() {
                let msgh_flag = Arc::clone(&xpcall_flag);
                let guarded_msgh = lua.create_function(move |_, err_args: mlua::MultiValue| {
                    if msgh_flag.load(Ordering::Acquire) {
                        return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
                    }
                    let result = original_msgh.call::<mlua::MultiValue>(err_args)?;
                    if msgh_flag.load(Ordering::Acquire) {
                        return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
                    }
                    Ok(result)
                })?;
                values[1] = Value::Function(guarded_msgh);
            }
            let result = raw_xpcall.call::<mlua::MultiValue>(mlua::MultiValue::from_vec(values))?;
            if xpcall_flag.load(Ordering::Acquire) {
                return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
            }
            Ok(result)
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

fn lua_str_bytes(value: &Value) -> Option<Vec<u8>> {
    match value {
        Value::String(text) => Some(text.as_bytes().to_vec()),
        Value::Integer(number) => Some(number.to_string().into_bytes()),
        Value::Number(number) => Some(number.to_string().into_bytes()),
        _ => None,
    }
}

/// Rejects oversized subjects/patterns and pathological backtracking patterns before calling
/// Lua's C-level `lstrlib` pattern matcher (which runs outside the Lua instruction hook).
fn validate_lua_pattern(
    subject_len: usize,
    pattern: &[u8],
    plain: bool,
    honors_anchor: bool,
) -> mlua::Result<()> {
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
        return Ok(());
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
    let mut last_quantified_atom: Option<&[u8]> = None;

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
                    break;
                }
                match pattern[i + 1] {
                    b'b' => {
                        i = (i + 4).min(pattern.len());
                        last_quantified_atom = None;
                        continue;
                    }
                    b'f' => {
                        i += 2;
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
                        last_quantified_atom = None;
                        continue;
                    }
                    b'1'..=b'9' => {
                        i += 2;
                        last_quantified_atom = None;
                        continue;
                    }
                    _ => {
                        i += 2;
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
                &pattern[start..i]
            }
            _ => {
                i += 1;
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

    // Treat every unbounded quantifier as potentially overlapping with all others and with any
    // unanchored scan offset. Worst-case C-level backtracking states are bounded by
    // 2^optional_quantifiers * C(subject_len + eff_k, eff_k).
    let effective_unbounded = unbounded_quantifiers as u32 + u32::from(!anchored);
    let combinations = saturating_binomial(
        (subject_len as u64).saturating_add(u64::from(effective_unbounded)),
        effective_unbounded,
    );
    let optional_factor = 1u64
        .checked_shl(optional_quantifiers as u32)
        .unwrap_or(u64::MAX);
    let worst_case_work = combinations.saturating_mul(optional_factor);
    if worst_case_work > MAX_PATTERN_BACKTRACK_WORK {
        return Err(mlua::Error::runtime(
            "Lua string pattern exceeds backtracking work budget for subject length",
        ));
    }
    Ok(())
}

/// Hardens `string.find`, `string.match`, `string.gsub`, `string.gmatch` (and string metatable
/// `__index` methods) against C-level exponential backtracking ReDoS.
fn harden_string_patterns(lua: &Lua, globals: &Table) -> mlua::Result<()> {
    let string_table: Table = globals.get("string")?;
    let mut targets = vec![string_table.clone()];
    let sample = lua.create_string("")?;
    let getmetatable: Function = globals.get("getmetatable")?;
    if let Ok(Some(mt)) = getmetatable.call::<Option<Table>>(sample) {
        if let Ok(Some(index_table)) = mt.get::<Option<Table>>("__index") {
            if index_table.to_pointer() != string_table.to_pointer() {
                targets.push(index_table);
            }
        }
    }

    for (name, has_plain_arg, honors_anchor) in [
        ("find", true, true),
        ("match", false, true),
        ("gsub", false, true),
        ("gmatch", false, false),
    ] {
        let raw: Function = string_table.get(name)?;
        let wrapped = lua.create_function(move |_, args: mlua::MultiValue| {
            let mut iter = args.iter();
            let subject = iter.next();
            let pattern = iter.next();
            let _third = iter.next();
            let fourth = iter.next();
            let plain = has_plain_arg
                && matches!(
                    fourth,
                    Some(value) if !matches!(value, Value::Nil | Value::Boolean(false))
                );
            if let (Some(subj), Some(pat)) = (subject, pattern) {
                if let (Some(subj_len), Some(pat_bytes)) = (lua_str_len(subj), lua_str_bytes(pat)) {
                    validate_lua_pattern(subj_len, &pat_bytes, plain, honors_anchor)?;
                }
            }
            raw.call::<mlua::MultiValue>(args)
        })?;
        for table in &targets {
            table.set(name, wrapped.clone())?;
        }
    }
    Ok(())
}

fn bind<A, R, F>(lua: &Lua, api: &Table, bridge: &Bridge, name: &str, f: F) -> mlua::Result<()>
where
    A: FromLuaMulti,
    R: IntoLuaMulti,
    F: Fn(&Lua, &Bridge, A) -> mlua::Result<R> + 'static,
{
    let bridge = Rc::clone(bridge);
    api.set(
        name,
        lua.create_function(move |lua, args| f(lua, &bridge, args))?,
    )
}

fn request(bridge: &Bridge, operation: WorldOperation) -> mlua::Result<WorldOutcome> {
    bridge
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
fn maybe_value(lua: &Lua, outcome: WorldOutcome) -> mlua::Result<Value> {
    match outcome {
        WorldOutcome::Value(Some(value)) => lua.to_value(&value),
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
fn json_input(lua: &Lua, value: Value) -> mlua::Result<JsonValue> {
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
            if bytes.len().saturating_add(JSON_NODE_OVERHEAD_BYTES) > MAX_JSON_INPUT_BYTES {
                return Err(mlua::Error::runtime(format!(
                    "JSON value exceeds maximum size ({MAX_JSON_INPUT_BYTES} bytes)"
                )));
            }
            if let Ok(text) = std::str::from_utf8(bytes.as_ref()) {
                return Ok(JsonValue::String(text.to_owned()));
            }
        }
        _ => {}
    }
    json_input_general(lua, value)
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

fn json_input_general(lua: &Lua, value: Value) -> mlua::Result<JsonValue> {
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
    validate(
        &value,
        &mut ActiveTables::new(),
        0,
        &mut visited,
        &mut total_bytes,
    )?;
    lua.from_value(value)
}
fn entity_strings(entities: Vec<Entity>) -> Vec<String> {
    entities.into_iter().map(|id| id.to_string()).collect()
}

fn install_ecs_api(lua: &Lua, bridge: &Bridge, order: &SystemOrder) -> mlua::Result<()> {
    let api = lua.create_table()?;
    api.set("null", lua.null())?;
    api.set(
        "array",
        lua.create_function(|lua, ()| {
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
        |_, bridge, (id, recursive): (String, Option<bool>)| match request(
            bridge,
            WorldOperation::Despawn {
                entity: entity(id)?,
                recursive: recursive.unwrap_or(false),
            },
        )? {
            WorldOutcome::Count(count) => Ok(count),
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
            WorldOutcome::Entities(ids) => lua.to_value(&entity_strings(ids)),
            _ => Err(unexpected()),
        },
    )?;
    bind(lua, &api, bridge, "hierarchy", |lua, bridge, ()| {
        maybe_value(lua, request(bridge, WorldOperation::Hierarchy)?)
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
            WorldOutcome::Names(names) => lua.to_value(&names),
            _ => Err(unexpected()),
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "query",
        |lua, bridge, names: Vec<String>| match request(
            bridge,
            WorldOperation::Query { components: names },
        )? {
            WorldOutcome::Entities(ids) => lua.to_value(&entity_strings(ids)),
            _ => Err(unexpected()),
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "get",
        |lua, bridge, (id, name): (String, String)| {
            maybe_value(
                lua,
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
            maybe_value(
                lua,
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
            maybe_value(
                lua,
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
            maybe_value(
                lua,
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
                    value: json_input(lua, value)?,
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
                    value: json_input(lua, value)?,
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
            let JsonValue::Object(fields) = json_input(lua, fields)? else {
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
            maybe_value(
                lua,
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
            maybe_value(lua, request(bridge, WorldOperation::ReadResource { name })?)
        },
    )?;
    bind(
        lua,
        &api,
        bridge,
        "get_resource_field",
        |lua, bridge, (name, field): (String, String)| {
            maybe_value(
                lua,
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
                    value: json_input(lua, value)?,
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
            maybe_value(
                lua,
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
                    value: json_input(lua, value)?,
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
            WorldOutcome::Events(events) => lua.to_value(&events),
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
            WorldOutcome::Entities(children) => lua.to_value(&entity_strings(children)),
            _ => Err(unexpected()),
        },
    )?;

    let system_order = Rc::clone(order);
    api.set(
        "system",
        lua.create_function(move |lua, (name, callback): (String, Function)| {
            if name.trim().is_empty() {
                return Err(mlua::Error::runtime("system name cannot be empty"));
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
    api.set(
        "remove_system",
        lua.create_function(move |lua, name: String| {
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
    api.set(
        "on",
        lua.create_function(|lua, (name, callback): (String, Function)| {
            if name.trim().is_empty() {
                return Err(mlua::Error::runtime("event name cannot be empty"));
            }
            let handlers: Table = lua.named_registry_value(HANDLERS)?;
            let list = match handlers.get::<Option<Table>>(name.as_str())? {
                Some(list) => list,
                None => {
                    let channels = handlers.clone().pairs::<Value, Value>().count();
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
    api.set(
        "off",
        lua.create_function(|lua, name: String| {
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
                local b1, berr1 = load("\x1bLua\x54\x00\x19\x93\r\n\x1a\n")
                assert(b1 == nil and type(berr1) == "string", "binary signature must be rejected")

                -- Explicit "b" and "bt" modes must be rejected even for text or dumped bytecode.
                local dumped = string.dump(function() return 1 end)
                local b2, berr2 = load(dumped)
                assert(b2 == nil and type(berr2) == "string", "dumped bytecode must be rejected")

                local b3, berr3 = load(dumped, "bin", "b")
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
            .execute(r#"ecs.set_resource("big", string.rep("x", 300000))"#)
            .expect_err("oversized direct string must be rejected");
        assert!(
            err.to_string().contains("maximum size"),
            "unexpected error: {err}"
        );

        let err = runtime
            .execute(
                r#"
                local t = {}
                t[string.rep("k", 150000)] = 1
                t[string.rep("m", 150000)] = 2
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
}
