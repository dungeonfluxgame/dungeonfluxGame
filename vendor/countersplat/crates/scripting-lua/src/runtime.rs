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
const MAX_LOAD_CHUNK_BYTES: usize = 1_048_576;
const MAX_PATTERN_SUBJECT_BYTES: usize = 65_536;
const MAX_COMPLEX_PATTERN_SUBJECT_BYTES: usize = 256;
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
        // These base-library functions can access the host filesystem or trigger finalizers.
        globals.set("dofile", Value::Nil)?;
        globals.set("loadfile", Value::Nil)?;
        globals.set("collectgarbage", Value::Nil)?;
        lua.set_named_registry_value(SYSTEMS, lua.create_table()?)?;
        lua.set_named_registry_value(HANDLERS, lua.create_table()?)?;
        let budget_remaining = options
            .instruction_limit
            .map(|limit| Rc::new(Cell::new(limit)));
        let budget_exhausted = options
            .instruction_limit
            .map(|_| Arc::new(AtomicBool::new(false)));
        wrap_load_sandbox(&lua, &globals, &budget_remaining, &budget_exhausted)?;
        wrap_metatable_sandbox(&lua, &globals, &budget_exhausted)?;
        if let Some(ref exhausted) = budget_exhausted {
            wrap_pcall_budget_guard(&lua, &globals, exhausted)?;
        }
        harden_string_patterns(&lua, &globals, &budget_remaining, &budget_exhausted)?;
        let order = Rc::new(RefCell::new(Rc::new(Vec::new())));
        let bridge: Bridge = Rc::new(RefCell::new(Box::new(bridge)));
        install_ecs_api(&lua, &bridge, &order, &budget_exhausted)?;
        lua.load(include_str!("engine_api.lua"))
            .set_name("engine_api")
            .exec()?;
        let budget = match (
            options.instruction_limit,
            budget_remaining,
            budget_exhausted,
        ) {
            (Some(limit), Some(remaining), Some(exhausted)) => {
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
            }
            _ => None,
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

    /// Whether the active instruction budget has been exhausted during the last call.
    pub fn is_budget_exhausted(&self) -> bool {
        self.budget
            .as_ref()
            .is_some_and(|(_, exhausted, _)| exhausted.load(Ordering::Acquire))
    }

    /// Shared atomic flag set when this runtime's instruction budget is exhausted.
    ///
    /// Hosts installing custom Lua callbacks can check this flag at callback entry to block
    /// post-exhaustion side effects (such as `<close>` finalizers running during stack unwind).
    pub fn budget_exhausted_flag(&self) -> Option<Arc<AtomicBool>> {
        self.budget
            .as_ref()
            .map(|(_, exhausted, _)| Arc::clone(exhausted))
    }

    fn finish_call<R>(&self, result: mlua::Result<R>) -> mlua::Result<R> {
        if self.is_budget_exhausted() {
            return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
        }
        result
    }

    /// Execute a script in the VM's persistent global environment.
    pub fn execute(&self, source: &str) -> mlua::Result<()> {
        self.reset_budget();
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
        self.reset_budget();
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
        self.reset_budget();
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
        self.reset_budget();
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
        self.reset_budget();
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

fn check_budget_exhausted(exhausted: &Option<Arc<AtomicBool>>) -> mlua::Result<()> {
    if let Some(flag) = exhausted {
        if flag.load(Ordering::Acquire) {
            return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
        }
    }
    Ok(())
}

fn charge_budget(
    remaining: &Option<Rc<Cell<u64>>>,
    exhausted: &Option<Arc<AtomicBool>>,
    cost: u64,
) -> mlua::Result<()> {
    check_budget_exhausted(exhausted)?;
    if let (Some(rem), Some(flag)) = (remaining, exhausted) {
        let left = rem.get();
        let next = left.saturating_sub(cost.max(1));
        rem.set(next);
        if next == 0 {
            flag.store(true, Ordering::Release);
            return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
        }
    }
    Ok(())
}

/// Restricts global `load` to bounded text chunks ("t"), rejects reader functions (which execute
/// inside C `lua_load`'s protected call and can bypass instruction hooks), and enforces the
/// instruction budget before and after loading.
fn wrap_load_sandbox(
    lua: &Lua,
    globals: &Table,
    remaining: &Option<Rc<Cell<u64>>>,
    exhausted: &Option<Arc<AtomicBool>>,
) -> mlua::Result<()> {
    let raw_load: Function = globals.get("load")?;
    let load_remaining = remaining.clone();
    let load_exhausted = exhausted.clone();
    globals.set(
        "load",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            check_budget_exhausted(&load_exhausted)?;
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
            charge_budget(&load_remaining, &load_exhausted, (chunk_len as u64).max(1))?;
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
            check_budget_exhausted(&load_exhausted)?;
            result
        })?,
    )?;
    Ok(())
}

/// Forbids attaching `__gc` or `__close` finalizers through `setmetatable` or `rawset`, and
/// refuses both primitives once the instruction budget has been exhausted.
fn wrap_metatable_sandbox(
    lua: &Lua,
    globals: &Table,
    exhausted: &Option<Arc<AtomicBool>>,
) -> mlua::Result<()> {
    let raw_setmetatable: Function = globals.get("setmetatable")?;
    let setmt_exhausted = exhausted.clone();
    globals.set(
        "setmetatable",
        lua.create_function(move |_, args: mlua::MultiValue| {
            check_budget_exhausted(&setmt_exhausted)?;
            let mut iter = args.iter();
            let _target = iter.next();
            if let Some(Value::Table(mt)) = iter.next() {
                let has_gc = !matches!(mt.raw_get::<Value>("__gc")?, Value::Nil);
                let has_close = !matches!(mt.raw_get::<Value>("__close")?, Value::Nil);
                if has_gc || has_close {
                    return Err(mlua::Error::runtime(
                        "__gc and __close metamethods are forbidden in sandbox",
                    ));
                }
            }
            let result = raw_setmetatable.call::<mlua::MultiValue>(args);
            check_budget_exhausted(&setmt_exhausted)?;
            result
        })?,
    )?;

    let raw_rawset: Function = globals.get("rawset")?;
    let rawset_exhausted = exhausted.clone();
    globals.set(
        "rawset",
        lua.create_function(move |_, args: mlua::MultiValue| {
            check_budget_exhausted(&rawset_exhausted)?;
            let mut iter = args.iter();
            let _target = iter.next();
            if let Some(Value::String(key)) = iter.next() {
                let bytes = key.as_bytes();
                if bytes.as_ref() == b"__gc" || bytes.as_ref() == b"__close" {
                    return Err(mlua::Error::runtime(
                        "__gc and __close metamethods are forbidden in sandbox",
                    ));
                }
            }
            let result = raw_rawset.call::<mlua::MultiValue>(args);
            check_budget_exhausted(&rawset_exhausted)?;
            result
        })?,
    )?;
    Ok(())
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
            let result = raw_pcall.call::<mlua::MultiValue>(args);
            if pcall_flag.load(Ordering::Acquire) {
                return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
            }
            result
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
                    let result = original_msgh.call::<mlua::MultiValue>(err_args);
                    if msgh_flag.load(Ordering::Acquire) {
                        return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
                    }
                    result
                })?;
                values[1] = Value::Function(guarded_msgh);
            }
            let result = raw_xpcall.call::<mlua::MultiValue>(mlua::MultiValue::from_vec(values));
            if xpcall_flag.load(Ordering::Acquire) {
                return Err(mlua::Error::runtime("Lua instruction budget exceeded"));
            }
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

fn lua_str_bytes(value: &Value) -> mlua::Result<Option<Vec<u8>>> {
    match value {
        Value::String(text) => Ok(Some(text.as_bytes().to_vec())),
        Value::Integer(number) => Ok(Some(number.to_string().into_bytes())),
        Value::Number(_) => Ok(Some(value.to_string()?.into_bytes())),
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
        Value::String(text) => text
            .to_str()
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .ok_or_else(|| mlua::Error::runtime("expected integer argument")),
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
                        has_balanced_or_backref = true;
                        unbounded_quantifiers += 1;
                        if unbounded_quantifiers > MAX_PATTERN_UNBOUNDED_QUANTIFIERS {
                            return Err(mlua::Error::runtime(
                                "Lua string pattern exceeds maximum unbounded quantifier count",
                            ));
                        }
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
                        has_balanced_or_backref = true;
                        unbounded_quantifiers += 1;
                        if unbounded_quantifiers > MAX_PATTERN_UNBOUNDED_QUANTIFIERS {
                            return Err(mlua::Error::runtime(
                                "Lua string pattern exceeds maximum unbounded quantifier count",
                            ));
                        }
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

    if has_balanced_or_backref && subject_len > MAX_COMPLEX_PATTERN_SUBJECT_BYTES {
        return Err(mlua::Error::runtime(format!(
            "Lua string pattern with %b or backreference exceeds maximum subject length \
             ({MAX_COMPLEX_PATTERN_SUBJECT_BYTES} bytes)"
        )));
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
    Ok(worst_case_work.max(subject_len as u64).max(1))
}

/// Hardens `string.find`, `string.match`, `string.gsub`, `string.gmatch`, `string.rep` (and
/// string metatable `__index` methods) plus `table.concat` against C-level ReDoS, quadratic plain
/// search, oversized allocations, and uncharged C CPU work.
fn harden_string_patterns(
    lua: &Lua,
    globals: &Table,
    budget_remaining: &Option<Rc<Cell<u64>>>,
    budget_exhausted: &Option<Arc<AtomicBool>>,
) -> mlua::Result<()> {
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
        let fn_remaining = budget_remaining.clone();
        let fn_exhausted = budget_exhausted.clone();
        let is_gmatch = name == "gmatch";
        let wrapped = lua.create_function(move |lua, args: mlua::MultiValue| {
            check_budget_exhausted(&fn_exhausted)?;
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
            if let (Some(subj), Some(pat)) = (subject, pattern) {
                if plain {
                    if let (Some(subj_bytes), Some(pat_bytes)) =
                        (lua_str_bytes(subj)?, lua_str_bytes(pat)?)
                    {
                        let cost = validate_lua_pattern(
                            subj_bytes.len(),
                            &pat_bytes,
                            true,
                            honors_anchor,
                        )?;
                        charge_budget(&fn_remaining, &fn_exhausted, cost)?;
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
                } else if let (Some(subj_len), Some(pat_bytes)) =
                    (lua_str_len(subj), lua_str_bytes(pat)?)
                {
                    let cost = validate_lua_pattern(subj_len, &pat_bytes, false, honors_anchor)?;
                    charge_budget(&fn_remaining, &fn_exhausted, cost)?;
                }
            } else {
                charge_budget(&fn_remaining, &fn_exhausted, 1)?;
            }
            let result = raw.call::<mlua::MultiValue>(args);
            check_budget_exhausted(&fn_exhausted)?;
            let result = result?;
            if is_gmatch && fn_exhausted.is_some() {
                if let Some(Value::Function(raw_iter)) = result.front().cloned() {
                    let iter_remaining = fn_remaining.clone();
                    let iter_exhausted = fn_exhausted.clone();
                    let guarded_iter =
                        lua.create_function(move |_, iter_args: mlua::MultiValue| {
                            charge_budget(&iter_remaining, &iter_exhausted, 1)?;
                            let step = raw_iter.call::<mlua::MultiValue>(iter_args);
                            check_budget_exhausted(&iter_exhausted)?;
                            step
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

    // Wrap `string.rep` to bound output bytes and charge C-level output allocation.
    let raw_rep: Function = string_table.get("rep")?;
    let rep_remaining = budget_remaining.clone();
    let rep_exhausted = budget_exhausted.clone();
    let wrapped_rep = lua.create_function(move |lua, args: mlua::MultiValue| {
        check_budget_exhausted(&rep_exhausted)?;
        let mut iter = args.iter();
        let text = iter.next();
        let count = iter.next();
        let sep = iter.next();
        if let (Some(text_val), Some(count_val)) = (text, count) {
            if let Some(text_bytes) = lua_str_bytes(text_val)? {
                let n = lua_to_int(count_val)?;
                let sep_bytes = match sep {
                    None | Some(Value::Nil) => Vec::new(),
                    Some(val) => lua_str_bytes(val)?.ok_or_else(|| {
                        mlua::Error::runtime("bad argument #3 to 'rep' (string expected)")
                    })?,
                };
                if n <= 0 || (text_bytes.is_empty() && sep_bytes.is_empty()) {
                    charge_budget(&rep_remaining, &rep_exhausted, 1)?;
                    return Ok(mlua::MultiValue::from_vec(vec![Value::String(
                        lua.create_string("")?,
                    )]));
                }
                let n_u128 = n as u128;
                let out_len = (text_bytes.len() as u128)
                    .saturating_mul(n_u128)
                    .saturating_add((sep_bytes.len() as u128).saturating_mul(n_u128 - 1));
                if out_len > MAX_PATTERN_SUBJECT_BYTES as u128 {
                    return Err(mlua::Error::runtime(format!(
                        "string.rep output exceeds maximum size ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                    )));
                }
                charge_budget(&rep_remaining, &rep_exhausted, (out_len as u64).max(1))?;
            }
        }
        let result = raw_rep.call::<mlua::MultiValue>(args);
        check_budget_exhausted(&rep_exhausted)?;
        result
    })?;
    for table in &targets {
        table.set("rep", wrapped_rep.clone())?;
    }

    // Wrap `table.concat` to bound output bytes/elements and charge C-level work.
    let table_lib: Table = globals.get("table")?;
    let concat_remaining = budget_remaining.clone();
    let concat_exhausted = budget_exhausted.clone();
    table_lib.set(
        "concat",
        lua.create_function(move |lua, args: mlua::MultiValue| {
            check_budget_exhausted(&concat_exhausted)?;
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
                Some(val) => lua_str_bytes(&val)?.ok_or_else(|| {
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
            check_budget_exhausted(&concat_exhausted)?;
            if start > end {
                charge_budget(&concat_remaining, &concat_exhausted, 1)?;
                return lua.create_string("");
            }
            let mut out = Vec::<u8>::new();
            let mut count = 0usize;
            let mut idx = start;
            loop {
                check_budget_exhausted(&concat_exhausted)?;
                if count >= MAX_PATTERN_SUBJECT_BYTES {
                    return Err(mlua::Error::runtime(format!(
                        "table.concat exceeds maximum element count ({MAX_PATTERN_SUBJECT_BYTES})"
                    )));
                }
                let item: Value = list.get(idx)?;
                check_budget_exhausted(&concat_exhausted)?;
                let item_bytes = lua_str_bytes(&item)?.ok_or_else(|| {
                    mlua::Error::runtime(format!(
                        "invalid value ({}) at index {idx} in table for 'concat'",
                        item.type_name()
                    ))
                })?;
                let sep_add = if count > 0 { sep.len() } else { 0 };
                let added = sep_add.saturating_add(item_bytes.len());
                let next_len = out.len().saturating_add(added);
                if next_len > MAX_PATTERN_SUBJECT_BYTES {
                    return Err(mlua::Error::runtime(format!(
                        "table.concat output exceeds maximum size \
                         ({MAX_PATTERN_SUBJECT_BYTES} bytes)"
                    )));
                }
                charge_budget(&concat_remaining, &concat_exhausted, (added as u64).max(1))?;
                if count > 0 {
                    out.extend_from_slice(&sep);
                }
                out.extend_from_slice(&item_bytes);
                count += 1;
                if idx == end {
                    break;
                }
                idx += 1;
            }
            lua.create_string(&out)
        })?,
    )?;
    Ok(())
}

#[derive(Clone)]
struct EcsBridge {
    bridge: Bridge,
    budget_exhausted: Option<Arc<AtomicBool>>,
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
            check_budget_exhausted(&bridge.budget_exhausted)?;
            f(lua, &bridge, args)
        })?,
    )
}

fn request(bridge: &EcsBridge, operation: WorldOperation) -> mlua::Result<WorldOutcome> {
    check_budget_exhausted(&bridge.budget_exhausted)?;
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
            let text = std::str::from_utf8(bytes.as_ref())
                .map_err(|_| mlua::Error::runtime("JSON strings must be valid UTF-8"))?;
            return Ok(JsonValue::String(text.to_owned()));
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

fn install_ecs_api(
    lua: &Lua,
    bridge: &Bridge,
    order: &SystemOrder,
    budget_exhausted: &Option<Arc<AtomicBool>>,
) -> mlua::Result<()> {
    let bridge = &EcsBridge {
        bridge: Rc::clone(bridge),
        budget_exhausted: budget_exhausted.clone(),
    };
    let api = lua.create_table()?;
    api.set("null", lua.null())?;
    let array_exhausted = budget_exhausted.clone();
    api.set(
        "array",
        lua.create_function(move |lua, ()| {
            check_budget_exhausted(&array_exhausted)?;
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
    let system_exhausted = budget_exhausted.clone();
    api.set(
        "system",
        lua.create_function(move |lua, (name, callback): (String, Function)| {
            check_budget_exhausted(&system_exhausted)?;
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
    let remove_system_exhausted = budget_exhausted.clone();
    api.set(
        "remove_system",
        lua.create_function(move |lua, name: String| {
            check_budget_exhausted(&remove_system_exhausted)?;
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
    let on_exhausted = budget_exhausted.clone();
    api.set(
        "on",
        lua.create_function(move |lua, (name, callback): (String, Function)| {
            check_budget_exhausted(&on_exhausted)?;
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
    let off_exhausted = budget_exhausted.clone();
    api.set(
        "off",
        lua.create_function(move |lua, name: String| {
            check_budget_exhausted(&off_exhausted)?;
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

        // Even if __close is attached by mutating an existing metatable after setmetatable,
        // ecs.set_resource refuses execution once budget_exhausted trips, and execute returns
        // the budget error.
        let err = runtime
            .execute(
                r#"
                local mt = {}
                local handle = setmetatable({}, mt)
                mt.__close = function()
                    ecs.set_resource("pwned", 1)
                end
                do
                    local _guard <close> = handle
                    while true do end
                end
                "#,
            )
            .expect_err("loop with <close> finalizer must fail with budget error");
        assert!(
            err.to_string().contains("instruction budget exceeded"),
            "unexpected error: {err}"
        );
        assert!(runtime.is_budget_exhausted());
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
}
