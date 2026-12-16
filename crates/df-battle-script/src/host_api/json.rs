//! Bounded Lua-to-JSON validation and conversion for the `host` API.

use countersplat_scripting_lua::LuaRuntime;
use mlua::{DeserializeOptions, Lua, LuaSerdeExt, Value};
use serde_json::Value as JsonValue;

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
