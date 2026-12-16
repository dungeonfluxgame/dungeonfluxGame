//! Hardened Lua 5.4 VM construction: stripped standard library, text-only `load`, memory ceiling,
//! instruction-count hook, and root-jailed `require` loader.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
};

use mlua::{
    ChunkMode, Function, HookTriggers, Lua, LuaOptions, MultiValue, StdLib, Table, Value, VmState,
};

use crate::types::RoleplayLuaError;

/// Maximum memory allocated by a single roleplay Lua VM (16 MiB).
pub(crate) const MEMORY_LIMIT_BYTES: usize = 16 * 1024 * 1024;
/// Maximum approximate Lua instructions permitted per host call before aborting.
pub(crate) const INSTRUCTION_LIMIT: u64 = 2_000_000;
/// Instruction hook check cadence.
const HOOK_INTERVAL: u32 = 1_000;
/// Maximum size in bytes of a single Lua source file loaded via `require`.
const MAX_MODULE_BYTES: usize = 1_048_576;
/// Maximum size in bytes of a string chunk passed to `load`.
const MAX_LOAD_CHUNK_BYTES: usize = 1_048_576;

const LOADED_REGISTRY_KEY: &str = "__df_roleplay_loaded";
const LOADING_REGISTRY_KEY: &str = "__df_roleplay_loading";

/// A sandboxed Lua 5.4 VM with resettable instruction budget and tracked loaded files.
pub(crate) struct SandboxedVm {
    lua: Lua,
    remaining_instructions: Rc<Cell<u64>>,
    loaded_files: Rc<RefCell<Vec<String>>>,
}

impl SandboxedVm {
    /// Creates a new sandboxed Lua 5.4 VM jailed to `scripts_dir`.
    pub(crate) fn new(scripts_dir: &Path) -> Result<Self, RoleplayLuaError> {
        let canonical_root = std::fs::canonicalize(scripts_dir).map_err(|err| {
            RoleplayLuaError::Io(format!(
                "failed to canonicalize scripts_dir '{}': {err}",
                scripts_dir.display()
            ))
        })?;
        if !canonical_root.is_dir() {
            return Err(RoleplayLuaError::Io(format!(
                "scripts_dir '{}' is not a directory",
                scripts_dir.display()
            )));
        }

        // Load only pure, side-effect-free libraries. Coroutines are omitted because Lua
        // coroutines maintain separate hook states.
        let lua = Lua::new_with(
            StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH,
            LuaOptions::default(),
        )
        .map_err(|err| RoleplayLuaError::Sandbox(format!("failed to create Lua VM: {err}")))?;

        strip_unsafe_globals(&lua)?;
        wrap_text_only_load(&lua)?;

        lua.set_memory_limit(MEMORY_LIMIT_BYTES).map_err(|err| {
            RoleplayLuaError::Sandbox(format!("failed to set Lua memory limit: {err}"))
        })?;

        let remaining_instructions = Rc::new(Cell::new(INSTRUCTION_LIMIT));
        install_instruction_hook(&lua, Rc::clone(&remaining_instructions))?;

        let loaded_files = Rc::new(RefCell::new(Vec::new()));
        install_safe_require(&lua, canonical_root, Rc::clone(&loaded_files))?;

        Ok(Self {
            lua,
            remaining_instructions,
            loaded_files,
        })
    }

    pub(crate) fn lua(&self) -> &Lua {
        &self.lua
    }

    pub(crate) fn reset_budget(&self) {
        self.remaining_instructions.set(INSTRUCTION_LIMIT);
    }

    pub(crate) fn loaded_files(&self) -> Vec<String> {
        self.loaded_files.borrow().clone()
    }

    /// Invokes the sandboxed `require(module_name)` global with a fresh instruction budget.
    pub(crate) fn require_module(&self, module_name: &str) -> Result<Value, RoleplayLuaError> {
        self.reset_budget();
        let require_fn: Function = self.lua.globals().get("require").map_err(|err| {
            RoleplayLuaError::Sandbox(format!("sandbox require global missing: {err}"))
        })?;
        require_fn.call::<Value>(module_name).map_err(map_lua_error)
    }

    /// Compiles `source` as a text-only Lua 5.4 chunk without executing it to catch syntax errors
    /// even for newly created helper scripts not yet `require`d by `director.lua`.
    pub(crate) fn check_syntax(
        &self,
        chunk_name: &str,
        source: &str,
    ) -> Result<(), RoleplayLuaError> {
        self.reset_budget();
        self.lua
            .load(source)
            .set_name(format!("@{chunk_name}"))
            .set_mode(ChunkMode::Text)
            .into_function()
            .map(|_| ())
            .map_err(map_lua_error)
    }
}

/// Maps an `mlua::Error` back to a typed `RoleplayLuaError`, preserving nested external errors.
pub(crate) fn map_lua_error(err: mlua::Error) -> RoleplayLuaError {
    let mut current = &err;
    loop {
        match current {
            mlua::Error::CallbackError { cause, .. } => current = cause.as_ref(),
            mlua::Error::ExternalError(ext) => {
                if let Some(rp_err) = ext.downcast_ref::<RoleplayLuaError>() {
                    return rp_err.clone();
                }
                return RoleplayLuaError::Lua(err.to_string());
            }
            _ => return RoleplayLuaError::Lua(err.to_string()),
        }
    }
}

fn strip_unsafe_globals(lua: &Lua) -> Result<(), RoleplayLuaError> {
    let globals = lua.globals();
    for name in [
        "io",
        "os",
        "package",
        "debug",
        "coroutine",
        "dofile",
        "loadfile",
        "collectgarbage",
        "warn",
    ] {
        globals.set(name, Value::Nil).map_err(|err| {
            RoleplayLuaError::Sandbox(format!("failed to strip global '{name}': {err}"))
        })?;
    }
    Ok(())
}

fn wrap_text_only_load(lua: &Lua) -> Result<(), RoleplayLuaError> {
    let globals = lua.globals();
    let Ok(raw_load) = globals.get::<Function>("load") else {
        return Ok(());
    };
    let wrapped = lua
        .create_function(move |lua, args: MultiValue| {
            let mut iter = args.into_iter();
            let chunk = iter.next().unwrap_or(Value::Nil);
            let chunk_name = iter.next().unwrap_or(Value::Nil);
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
            match mode {
                None | Some(Value::Nil) => {}
                Some(Value::String(ref text)) if text.as_bytes().as_ref() == b"t" => {}
                Some(_) => {
                    return Ok(MultiValue::from_vec(vec![
                        Value::Nil,
                        Value::String(lua.create_string("binary bytecode loading is disabled")?),
                    ]));
                }
            }
            let text_mode = Value::String(lua.create_string("t")?);
            if let Some(env_val) = env {
                raw_load.call::<MultiValue>((chunk, chunk_name, text_mode, env_val))
            } else {
                raw_load.call::<MultiValue>((chunk, chunk_name, text_mode))
            }
        })
        .map_err(|err| RoleplayLuaError::Sandbox(format!("failed to wrap load: {err}")))?;
    globals
        .set("load", wrapped)
        .map_err(|err| RoleplayLuaError::Sandbox(format!("failed to install wrapped load: {err}")))
}

fn install_instruction_hook(lua: &Lua, remaining: Rc<Cell<u64>>) -> Result<(), RoleplayLuaError> {
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(HOOK_INTERVAL),
        move |_, _| {
            let left = remaining.get();
            if left <= u64::from(HOOK_INTERVAL) {
                remaining.set(0);
                return Err(mlua::Error::runtime(
                    "roleplay Lua instruction limit exceeded",
                ));
            }
            remaining.set(left - u64::from(HOOK_INTERVAL));
            Ok(VmState::Continue)
        },
    )
    .map_err(|err| RoleplayLuaError::Sandbox(format!("failed to install instruction hook: {err}")))
}

fn install_safe_require(
    lua: &Lua,
    canonical_root: PathBuf,
    loaded_files: Rc<RefCell<Vec<String>>>,
) -> Result<(), RoleplayLuaError> {
    let loaded_table = lua.create_table().map_err(|err| {
        RoleplayLuaError::Sandbox(format!("failed to create module cache table: {err}"))
    })?;
    let loading_table = lua.create_table().map_err(|err| {
        RoleplayLuaError::Sandbox(format!("failed to create loading guard table: {err}"))
    })?;
    lua.set_named_registry_value(LOADED_REGISTRY_KEY, loaded_table)
        .map_err(|err| {
            RoleplayLuaError::Sandbox(format!("failed to register module cache: {err}"))
        })?;
    lua.set_named_registry_value(LOADING_REGISTRY_KEY, loading_table)
        .map_err(|err| {
            RoleplayLuaError::Sandbox(format!("failed to register loading guard: {err}"))
        })?;

    let require_fn = lua
        .create_function(move |lua, module_name: String| {
            let normalized = normalize_module_name(&module_name).map_err(mlua::Error::external)?;
            let loaded: Table = lua.named_registry_value(LOADED_REGISTRY_KEY)?;
            let existing: Value = loaded.get(normalized.as_str())?;
            if !existing.is_nil() {
                return Ok(existing);
            }

            let loading: Table = lua.named_registry_value(LOADING_REGISTRY_KEY)?;
            let in_progress = loading
                .get::<Option<bool>>(normalized.as_str())?
                .unwrap_or(false);
            if in_progress {
                return Err(mlua::Error::runtime(format!(
                    "circular require detected for module '{module_name}'"
                )));
            }

            let (resolved_path, rel_display) =
                resolve_module_path(&canonical_root, &module_name, &normalized)
                    .map_err(mlua::Error::external)?;

            let source =
                read_module_source(&resolved_path, &rel_display).map_err(mlua::Error::external)?;

            loading.set(normalized.as_str(), true)?;
            let chunk_result = lua
                .load(&source)
                .set_name(format!("@{rel_display}"))
                .set_mode(ChunkMode::Text)
                .eval::<Value>();
            loading.set(normalized.as_str(), Value::Nil)?;

            let module_value = chunk_result?;
            let cached = if module_value.is_nil() {
                Value::Boolean(true)
            } else {
                module_value
            };
            loaded.set(normalized.as_str(), cached.clone())?;

            let mut files = loaded_files.borrow_mut();
            if !files.iter().any(|entry| entry == &rel_display) {
                files.push(rel_display);
            }

            Ok(cached)
        })
        .map_err(|err| RoleplayLuaError::Sandbox(format!("failed to create require: {err}")))?;

    lua.globals()
        .set("require", require_fn)
        .map_err(|err| RoleplayLuaError::Sandbox(format!("failed to install require: {err}")))
}

/// Validates that `module_name` contains only `[a-z0-9_./-]` and has no traversal or empty
/// segments, returning a canonical slash-separated relative module key without `.lua`.
fn normalize_module_name(module_name: &str) -> Result<String, RoleplayLuaError> {
    if module_name.is_empty() {
        return Err(RoleplayLuaError::PathEscape(
            "module name must not be empty".to_owned(),
        ));
    }
    if module_name.starts_with('/')
        || module_name.ends_with('/')
        || module_name.starts_with('.')
        || module_name.ends_with('.')
        || module_name.contains("..")
        || module_name.contains("//")
    {
        return Err(RoleplayLuaError::PathEscape(format!(
            "illegal module path '{module_name}'"
        )));
    }
    if !module_name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '/' | '-'))
    {
        return Err(RoleplayLuaError::PathEscape(format!(
            "module name '{module_name}' contains disallowed characters"
        )));
    }

    let trimmed = module_name.strip_suffix(".lua").unwrap_or(module_name);
    if trimmed.is_empty() {
        return Err(RoleplayLuaError::PathEscape(format!(
            "illegal module name '{module_name}'"
        )));
    }

    let mut segments = Vec::new();
    for segment in trimmed.split(['.', '/']) {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(RoleplayLuaError::PathEscape(format!(
                "illegal segment in module name '{module_name}'"
            )));
        }
        segments.push(segment);
    }

    Ok(segments.join("/"))
}

fn resolve_module_path(
    canonical_root: &Path,
    raw_name: &str,
    normalized: &str,
) -> Result<(PathBuf, String), RoleplayLuaError> {
    let candidates = [
        format!("{normalized}.lua"),
        format!("{normalized}/init.lua"),
    ];

    for rel_candidate in &candidates {
        let candidate_path = canonical_root.join(rel_candidate);
        if !candidate_path.exists() {
            continue;
        }
        let canonical_target = std::fs::canonicalize(&candidate_path).map_err(|err| {
            RoleplayLuaError::Io(format!(
                "failed to canonicalize module '{raw_name}' at '{rel_candidate}': {err}"
            ))
        })?;
        if !canonical_target.starts_with(canonical_root) {
            return Err(RoleplayLuaError::PathEscape(format!(
                "module '{raw_name}' resolves outside scripts_dir"
            )));
        }
        if !canonical_target.is_file() {
            continue;
        }
        let rel_display = canonical_target
            .strip_prefix(canonical_root)
            .map(|p| {
                p.components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .unwrap_or_else(|_| rel_candidate.clone());
        return Ok((canonical_target, rel_display));
    }

    Err(RoleplayLuaError::MissingEntrypoint(format!(
        "module '{raw_name}' not found (tried {})",
        candidates.join(", ")
    )))
}

fn read_module_source(path: &Path, rel_display: &str) -> Result<String, RoleplayLuaError> {
    let metadata = std::fs::metadata(path).map_err(|err| {
        RoleplayLuaError::Io(format!("failed to stat module '{rel_display}': {err}"))
    })?;
    if metadata.len() as usize > MAX_MODULE_BYTES {
        return Err(RoleplayLuaError::Sandbox(format!(
            "module '{rel_display}' exceeds maximum size ({MAX_MODULE_BYTES} bytes)"
        )));
    }
    std::fs::read_to_string(path).map_err(|err| {
        RoleplayLuaError::Io(format!("failed to read module '{rel_display}': {err}"))
    })
}
