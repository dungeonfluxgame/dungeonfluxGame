//! Full CRUD UI host API (`rp_ui` / `rp.ui`) exposed to sandboxed roleplay Lua scripts
//! during `director.compose_ui(context)`.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use mlua::{Lua, LuaSerdeExt, SerializeOptions, Table, Value};

use crate::{
    types::RoleplayLuaError,
    ui_types::{
        UiBlockKind, UiCustomBlock, UiMountSlot, UiNodeOverride, UiPatchDocument, UiStyleRule,
        UiSurface,
    },
};

/// Maximum number of custom blocks a single UI composition may create.
pub(crate) const MAX_CUSTOM_BLOCKS: usize = 128;
/// Maximum number of DOM node overrides a single UI composition may create.
pub(crate) const MAX_OVERRIDES: usize = 128;
/// Maximum number of CSS style rules a single UI composition may create.
pub(crate) const MAX_STYLE_RULES: usize = 128;
/// Maximum number of CSS custom properties (`--var`) a single UI composition may set.
pub(crate) const MAX_CSS_VARS: usize = 128;
/// Maximum number of deleted DOM selectors a single UI composition may record.
pub(crate) const MAX_DELETED_SELECTORS: usize = 128;

const MAX_KEY_BYTES: usize = 256;
const MAX_CSS_VALUE_BYTES: usize = 1024;
const MAX_TEXT_BYTES: usize = 1024;
const MAX_MAP_ENTRIES: usize = 64;
const MAX_CLASS_ITEMS: usize = 32;

/// Serialize Rust `Option::None` as Lua `nil` so scripts can branch naturally with `if x then`.
const LUA_SER_OPTIONS: SerializeOptions = SerializeOptions::new().serialize_none_to_null(false);

/// Mutable in-memory store manipulated by `rp_ui.*` during a single `compose_ui` call.
#[derive(Debug, Default)]
pub(crate) struct UiCrudState {
    pub(crate) css_vars: BTreeMap<String, String>,
    pub(crate) style_rules: Vec<UiStyleRule>,
    pub(crate) overrides: Vec<UiNodeOverride>,
    pub(crate) custom_blocks: Vec<UiCustomBlock>,
    pub(crate) deleted_selectors: Vec<String>,
    next_auto_id: u64,
}

impl UiCrudState {
    fn next_id(&mut self, prefix: &str) -> String {
        self.next_auto_id = self.next_auto_id.saturating_add(1);
        format!("{prefix}_{}", self.next_auto_id)
    }

    pub(crate) fn into_patch_document(self, revision: u64) -> UiPatchDocument {
        UiPatchDocument {
            revision,
            css_vars: self.css_vars,
            style_rules: self.style_rules,
            overrides: self.overrides,
            custom_blocks: self.custom_blocks,
            deleted_selectors: self.deleted_selectors,
        }
    }
}

/// Installs the global `rp_ui` CRUD table (and mirrors it onto `rp.ui` if `rp` exists)
/// for the duration of a single `director.compose_ui(context)` call.
pub(crate) fn install_ui_api(
    lua: &Lua,
    state: Arc<Mutex<UiCrudState>>,
) -> Result<(), RoleplayLuaError> {
    let ui = lua
        .create_table()
        .map_err(|err| sandbox_err("rp_ui", err))?;

    install_create_fns(lua, &ui, Arc::clone(&state))?;
    install_read_fns(lua, &ui, Arc::clone(&state))?;
    install_update_fns(lua, &ui, Arc::clone(&state))?;
    install_delete_fns(lua, &ui, state)?;

    let globals = lua.globals();
    globals
        .set("rp_ui", ui.clone())
        .map_err(|err| sandbox_err("rp_ui global", err))?;

    if let Ok(Value::Table(rp)) = globals.get::<Value>("rp") {
        rp.set("ui", ui).map_err(|err| sandbox_err("rp.ui", err))?;
    }

    Ok(())
}

/// Removes the transient `rp_ui` global (and `rp.ui` when `rp` exists) after `compose_ui`.
pub(crate) fn uninstall_ui_api(lua: &Lua) {
    let globals = lua.globals();
    let _ = globals.set("rp_ui", Value::Nil);
    if let Ok(Value::Table(rp)) = globals.get::<Value>("rp") {
        let _ = rp.set("ui", Value::Nil);
    }
}

fn install_create_fns(
    lua: &Lua,
    ui: &Table,
    state: Arc<Mutex<UiCrudState>>,
) -> Result<(), RoleplayLuaError> {
    {
        let st = Arc::clone(&state);
        let f = lua
            .create_function(move |_, tbl: Table| {
                let mut guard = lock_state(&st)?;
                let id = optional_string(&tbl, "id", MAX_KEY_BYTES)?
                    .unwrap_or_else(|| guard.next_id("block"));
                let block = UiCustomBlock {
                    id: id.clone(),
                    surface: parse_surface(optional_string(&tbl, "surface", 32)?.as_deref())?,
                    slot: parse_slot(optional_string(&tbl, "slot", 32)?.as_deref())?,
                    kind: parse_block_kind(optional_string(&tbl, "kind", 32)?.as_deref())?,
                    title: optional_string(&tbl, "title", MAX_TEXT_BYTES)?,
                    text: optional_string(&tbl, "text", MAX_TEXT_BYTES)?,
                    label: optional_string(&tbl, "label", MAX_KEY_BYTES)?,
                    action: optional_string(&tbl, "action", MAX_KEY_BYTES)?,
                    tone: optional_string(&tbl, "tone", 64)?,
                    order: optional_i32(&tbl, "order")?.unwrap_or(0),
                    visible: tbl.get::<Option<bool>>("visible")?.unwrap_or(true),
                    styles: optional_string_map(
                        &tbl,
                        "styles",
                        MAX_MAP_ENTRIES,
                        MAX_CSS_VALUE_BYTES,
                    )?,
                };
                if let Some(existing) = guard.custom_blocks.iter_mut().find(|b| b.id == id) {
                    *existing = block;
                } else {
                    if guard.custom_blocks.len() >= MAX_CUSTOM_BLOCKS {
                        return Err(mlua::Error::runtime(format!(
                            "ui custom block limit exceeded ({MAX_CUSTOM_BLOCKS})"
                        )));
                    }
                    guard.custom_blocks.push(block);
                }
                Ok(id)
            })
            .map_err(|err| sandbox_err("rp_ui.create_block", err))?;
        ui.set("create_block", f)
            .map_err(|err| sandbox_err("rp_ui.create_block", err))?;
    }

    {
        let st = Arc::clone(&state);
        let f = lua
            .create_function(move |_, tbl: Table| {
                let mut guard = lock_state(&st)?;
                let selector = required_string(&tbl, "selector", MAX_KEY_BYTES)?;
                let id = optional_string(&tbl, "id", MAX_KEY_BYTES)?
                    .unwrap_or_else(|| guard.next_id("override"));
                let node_override = UiNodeOverride {
                    id: id.clone(),
                    selector,
                    surface: parse_surface(optional_string(&tbl, "surface", 32)?.as_deref())?,
                    text: optional_string(&tbl, "text", MAX_TEXT_BYTES)?,
                    visible: tbl.get::<Option<bool>>("visible")?,
                    add_classes: optional_string_list(
                        &tbl,
                        "add_classes",
                        MAX_CLASS_ITEMS,
                        MAX_KEY_BYTES,
                    )?,
                    remove_classes: optional_string_list(
                        &tbl,
                        "remove_classes",
                        MAX_CLASS_ITEMS,
                        MAX_KEY_BYTES,
                    )?,
                    attrs: optional_string_map(&tbl, "attrs", MAX_MAP_ENTRIES, MAX_TEXT_BYTES)?,
                    styles: optional_string_map(
                        &tbl,
                        "styles",
                        MAX_MAP_ENTRIES,
                        MAX_CSS_VALUE_BYTES,
                    )?,
                    order: optional_i32(&tbl, "order")?,
                };
                if let Some(existing) = guard.overrides.iter_mut().find(|o| o.id == id) {
                    *existing = node_override;
                } else {
                    if guard.overrides.len() >= MAX_OVERRIDES {
                        return Err(mlua::Error::runtime(format!(
                            "ui override limit exceeded ({MAX_OVERRIDES})"
                        )));
                    }
                    guard.overrides.push(node_override);
                }
                Ok(id)
            })
            .map_err(|err| sandbox_err("rp_ui.create_override", err))?;
        ui.set("create_override", f)
            .map_err(|err| sandbox_err("rp_ui.create_override", err))?;
    }

    {
        let st = state;
        let f = lua
            .create_function(move |_, tbl: Table| {
                let mut guard = lock_state(&st)?;
                let selector = required_string(&tbl, "selector", MAX_KEY_BYTES)?;
                let id = optional_string(&tbl, "id", MAX_KEY_BYTES)?
                    .unwrap_or_else(|| guard.next_id("style"));
                let mut declarations = optional_string_map(
                    &tbl,
                    "declarations",
                    MAX_MAP_ENTRIES,
                    MAX_CSS_VALUE_BYTES,
                )?;
                if declarations.is_empty() {
                    declarations = optional_string_map(
                        &tbl,
                        "styles",
                        MAX_MAP_ENTRIES,
                        MAX_CSS_VALUE_BYTES,
                    )?;
                }
                let rule = UiStyleRule {
                    id: id.clone(),
                    surface: parse_surface(optional_string(&tbl, "surface", 32)?.as_deref())?,
                    selector,
                    declarations,
                };
                if let Some(existing) = guard.style_rules.iter_mut().find(|r| r.id == id) {
                    *existing = rule;
                } else {
                    if guard.style_rules.len() >= MAX_STYLE_RULES {
                        return Err(mlua::Error::runtime(format!(
                            "ui style rule limit exceeded ({MAX_STYLE_RULES})"
                        )));
                    }
                    guard.style_rules.push(rule);
                }
                Ok(id)
            })
            .map_err(|err| sandbox_err("rp_ui.create_style", err))?;
        ui.set("create_style", f)
            .map_err(|err| sandbox_err("rp_ui.create_style", err))?;
    }

    Ok(())
}

fn install_read_fns(
    lua: &Lua,
    ui: &Table,
    state: Arc<Mutex<UiCrudState>>,
) -> Result<(), RoleplayLuaError> {
    {
        let st = Arc::clone(&state);
        let f = lua
            .create_function(move |lua, id: String| {
                let guard = lock_state(&st)?;
                match guard.custom_blocks.iter().find(|b| b.id == id) {
                    Some(block) => lua.to_value_with(block, LUA_SER_OPTIONS),
                    None => Ok(Value::Nil),
                }
            })
            .map_err(|err| sandbox_err("rp_ui.get_block", err))?;
        ui.set("get_block", f)
            .map_err(|err| sandbox_err("rp_ui.get_block", err))?;
    }

    {
        let st = Arc::clone(&state);
        let f = lua
            .create_function(move |lua, ()| {
                let guard = lock_state(&st)?;
                let ids: Vec<&str> = guard.custom_blocks.iter().map(|b| b.id.as_str()).collect();
                lua.to_value_with(&ids, LUA_SER_OPTIONS)
            })
            .map_err(|err| sandbox_err("rp_ui.list_blocks", err))?;
        ui.set("list_blocks", f)
            .map_err(|err| sandbox_err("rp_ui.list_blocks", err))?;
    }

    {
        let st = Arc::clone(&state);
        let f = lua
            .create_function(move |lua, id: String| {
                let guard = lock_state(&st)?;
                match guard.overrides.iter().find(|o| o.id == id) {
                    Some(node_override) => lua.to_value_with(node_override, LUA_SER_OPTIONS),
                    None => Ok(Value::Nil),
                }
            })
            .map_err(|err| sandbox_err("rp_ui.get_override", err))?;
        ui.set("get_override", f)
            .map_err(|err| sandbox_err("rp_ui.get_override", err))?;
    }

    {
        let st = Arc::clone(&state);
        let f = lua
            .create_function(move |lua, ()| {
                let guard = lock_state(&st)?;
                let ids: Vec<&str> = guard.overrides.iter().map(|o| o.id.as_str()).collect();
                lua.to_value_with(&ids, LUA_SER_OPTIONS)
            })
            .map_err(|err| sandbox_err("rp_ui.list_overrides", err))?;
        ui.set("list_overrides", f)
            .map_err(|err| sandbox_err("rp_ui.list_overrides", err))?;
    }

    {
        let st = state;
        let f = lua
            .create_function(move |lua, name: String| {
                let guard = lock_state(&st)?;
                let normalized = normalize_css_var_name(&name)?;
                match guard.css_vars.get(&normalized) {
                    Some(val) => Ok(Value::String(lua.create_string(val)?)),
                    None => Ok(Value::Nil),
                }
            })
            .map_err(|err| sandbox_err("rp_ui.get_css_var", err))?;
        ui.set("get_css_var", f)
            .map_err(|err| sandbox_err("rp_ui.get_css_var", err))?;
    }

    Ok(())
}

fn install_update_fns(
    lua: &Lua,
    ui: &Table,
    state: Arc<Mutex<UiCrudState>>,
) -> Result<(), RoleplayLuaError> {
    {
        let st = Arc::clone(&state);
        let f = lua
            .create_function(move |_, (id, patch): (String, Table)| {
                let mut guard = lock_state(&st)?;
                let Some(block) = guard.custom_blocks.iter_mut().find(|b| b.id == id) else {
                    return Ok(false);
                };
                if let Some(surface) = optional_string(&patch, "surface", 32)? {
                    block.surface = parse_surface(Some(&surface))?;
                }
                if let Some(slot) = optional_string(&patch, "slot", 32)? {
                    block.slot = parse_slot(Some(&slot))?;
                }
                if let Some(kind) = optional_string(&patch, "kind", 32)? {
                    block.kind = parse_block_kind(Some(&kind))?;
                }
                if patch.contains_key("title")? {
                    block.title = optional_string(&patch, "title", MAX_TEXT_BYTES)?;
                }
                if patch.contains_key("text")? {
                    block.text = optional_string(&patch, "text", MAX_TEXT_BYTES)?;
                }
                if patch.contains_key("label")? {
                    block.label = optional_string(&patch, "label", MAX_KEY_BYTES)?;
                }
                if patch.contains_key("action")? {
                    block.action = optional_string(&patch, "action", MAX_KEY_BYTES)?;
                }
                if patch.contains_key("tone")? {
                    block.tone = optional_string(&patch, "tone", 64)?;
                }
                if let Some(order) = optional_i32(&patch, "order")? {
                    block.order = order;
                }
                if let Some(visible) = patch.get::<Option<bool>>("visible")? {
                    block.visible = visible;
                }
                if patch.contains_key("styles")? {
                    let styles = optional_string_map(
                        &patch,
                        "styles",
                        MAX_MAP_ENTRIES,
                        MAX_CSS_VALUE_BYTES,
                    )?;
                    for (k, v) in styles {
                        if block.styles.len() < MAX_MAP_ENTRIES || block.styles.contains_key(&k) {
                            block.styles.insert(k, v);
                        }
                    }
                }
                Ok(true)
            })
            .map_err(|err| sandbox_err("rp_ui.update_block", err))?;
        ui.set("update_block", f)
            .map_err(|err| sandbox_err("rp_ui.update_block", err))?;
    }

    {
        let st = Arc::clone(&state);
        let f = lua
            .create_function(move |_, (id, patch): (String, Table)| {
                let mut guard = lock_state(&st)?;
                let Some(ov) = guard.overrides.iter_mut().find(|o| o.id == id) else {
                    return Ok(false);
                };
                if let Some(selector) = optional_string(&patch, "selector", MAX_KEY_BYTES)? {
                    ov.selector = selector;
                }
                if let Some(surface) = optional_string(&patch, "surface", 32)? {
                    ov.surface = parse_surface(Some(&surface))?;
                }
                if patch.contains_key("text")? {
                    ov.text = optional_string(&patch, "text", MAX_TEXT_BYTES)?;
                }
                if patch.contains_key("visible")? {
                    ov.visible = patch.get::<Option<bool>>("visible")?;
                }
                if patch.contains_key("add_classes")? {
                    ov.add_classes = optional_string_list(
                        &patch,
                        "add_classes",
                        MAX_CLASS_ITEMS,
                        MAX_KEY_BYTES,
                    )?;
                }
                if patch.contains_key("remove_classes")? {
                    ov.remove_classes = optional_string_list(
                        &patch,
                        "remove_classes",
                        MAX_CLASS_ITEMS,
                        MAX_KEY_BYTES,
                    )?;
                }
                if patch.contains_key("attrs")? {
                    let attrs =
                        optional_string_map(&patch, "attrs", MAX_MAP_ENTRIES, MAX_TEXT_BYTES)?;
                    for (k, v) in attrs {
                        if ov.attrs.len() < MAX_MAP_ENTRIES || ov.attrs.contains_key(&k) {
                            ov.attrs.insert(k, v);
                        }
                    }
                }
                if patch.contains_key("styles")? {
                    let styles = optional_string_map(
                        &patch,
                        "styles",
                        MAX_MAP_ENTRIES,
                        MAX_CSS_VALUE_BYTES,
                    )?;
                    for (k, v) in styles {
                        if ov.styles.len() < MAX_MAP_ENTRIES || ov.styles.contains_key(&k) {
                            ov.styles.insert(k, v);
                        }
                    }
                }
                if patch.contains_key("order")? {
                    ov.order = optional_i32(&patch, "order")?;
                }
                Ok(true)
            })
            .map_err(|err| sandbox_err("rp_ui.update_override", err))?;
        ui.set("update_override", f)
            .map_err(|err| sandbox_err("rp_ui.update_override", err))?;
    }

    {
        let st = Arc::clone(&state);
        let f = lua
            .create_function(move |_, (name, value): (String, String)| {
                let mut guard = lock_state(&st)?;
                let key = normalize_css_var_name(&name)?;
                let val = truncate_utf8(value.trim(), MAX_CSS_VALUE_BYTES);
                if !guard.css_vars.contains_key(&key) && guard.css_vars.len() >= MAX_CSS_VARS {
                    return Err(mlua::Error::runtime(format!(
                        "ui css_var limit exceeded ({MAX_CSS_VARS})"
                    )));
                }
                guard.css_vars.insert(key, val);
                Ok(())
            })
            .map_err(|err| sandbox_err("rp_ui.set_css_var", err))?;
        ui.set("set_css_var", f)
            .map_err(|err| sandbox_err("rp_ui.set_css_var", err))?;
    }

    {
        let st = Arc::clone(&state);
        let f = lua
            .create_function(move |_, (selector, surface): (String, Option<String>)| {
                upsert_selector_override(&st, &selector, surface.as_deref(), |ov| {
                    ov.visible = Some(false);
                })
            })
            .map_err(|err| sandbox_err("rp_ui.hide", err))?;
        ui.set("hide", f)
            .map_err(|err| sandbox_err("rp_ui.hide", err))?;
    }

    {
        let st = Arc::clone(&state);
        let f = lua
            .create_function(move |_, (selector, surface): (String, Option<String>)| {
                upsert_selector_override(&st, &selector, surface.as_deref(), |ov| {
                    ov.visible = Some(true);
                })
            })
            .map_err(|err| sandbox_err("rp_ui.show", err))?;
        ui.set("show", f)
            .map_err(|err| sandbox_err("rp_ui.show", err))?;
    }

    {
        let st = state;
        let f = lua
            .create_function(
                move |_, (selector, text, surface): (String, String, Option<String>)| {
                    let trimmed = truncate_utf8(text.trim(), MAX_TEXT_BYTES);
                    upsert_selector_override(&st, &selector, surface.as_deref(), move |ov| {
                        ov.text = Some(trimmed);
                    })
                },
            )
            .map_err(|err| sandbox_err("rp_ui.set_text", err))?;
        ui.set("set_text", f)
            .map_err(|err| sandbox_err("rp_ui.set_text", err))?;
    }

    Ok(())
}

fn install_delete_fns(
    lua: &Lua,
    ui: &Table,
    state: Arc<Mutex<UiCrudState>>,
) -> Result<(), RoleplayLuaError> {
    {
        let st = Arc::clone(&state);
        let f = lua
            .create_function(move |_, id: String| {
                let mut guard = lock_state(&st)?;
                let before = guard.custom_blocks.len();
                guard.custom_blocks.retain(|b| b.id != id);
                Ok(guard.custom_blocks.len() < before)
            })
            .map_err(|err| sandbox_err("rp_ui.delete_block", err))?;
        ui.set("delete_block", f)
            .map_err(|err| sandbox_err("rp_ui.delete_block", err))?;
    }

    {
        let st = Arc::clone(&state);
        let f = lua
            .create_function(move |_, id: String| {
                let mut guard = lock_state(&st)?;
                let before = guard.overrides.len();
                guard.overrides.retain(|o| o.id != id);
                Ok(guard.overrides.len() < before)
            })
            .map_err(|err| sandbox_err("rp_ui.delete_override", err))?;
        ui.set("delete_override", f)
            .map_err(|err| sandbox_err("rp_ui.delete_override", err))?;
    }

    {
        let st = Arc::clone(&state);
        let f = lua
            .create_function(move |_, id: String| {
                let mut guard = lock_state(&st)?;
                let before = guard.style_rules.len();
                guard.style_rules.retain(|r| r.id != id);
                Ok(guard.style_rules.len() < before)
            })
            .map_err(|err| sandbox_err("rp_ui.delete_style", err))?;
        ui.set("delete_style", f)
            .map_err(|err| sandbox_err("rp_ui.delete_style", err))?;
    }

    {
        let st = Arc::clone(&state);
        let f = lua
            .create_function(move |_, selector: String| {
                let trimmed = selector.trim();
                if trimmed.is_empty() {
                    return Err(mlua::Error::runtime(
                        "rp_ui.delete_selector requires a non-empty selector",
                    ));
                }
                let cleaned = truncate_utf8(trimmed, MAX_KEY_BYTES);
                let mut guard = lock_state(&st)?;
                if guard.deleted_selectors.iter().any(|s| s == &cleaned) {
                    return Ok(false);
                }
                if guard.deleted_selectors.len() >= MAX_DELETED_SELECTORS {
                    return Err(mlua::Error::runtime(format!(
                        "ui deleted_selector limit exceeded ({MAX_DELETED_SELECTORS})"
                    )));
                }
                guard.deleted_selectors.push(cleaned);
                Ok(true)
            })
            .map_err(|err| sandbox_err("rp_ui.delete_selector", err))?;
        ui.set("delete_selector", f)
            .map_err(|err| sandbox_err("rp_ui.delete_selector", err))?;
    }

    {
        let st = state;
        let f = lua
            .create_function(move |_, ()| {
                let mut guard = lock_state(&st)?;
                guard.css_vars.clear();
                guard.style_rules.clear();
                guard.overrides.clear();
                guard.custom_blocks.clear();
                guard.deleted_selectors.clear();
                Ok(())
            })
            .map_err(|err| sandbox_err("rp_ui.clear_all", err))?;
        ui.set("clear_all", f)
            .map_err(|err| sandbox_err("rp_ui.clear_all", err))?;
    }

    Ok(())
}

fn upsert_selector_override(
    state: &Arc<Mutex<UiCrudState>>,
    selector: &str,
    surface: Option<&str>,
    mutate: impl FnOnce(&mut UiNodeOverride),
) -> mlua::Result<String> {
    let trimmed = selector.trim();
    if trimmed.is_empty() {
        return Err(mlua::Error::runtime(
            "rp_ui selector helper requires a non-empty selector",
        ));
    }
    let cleaned = truncate_utf8(trimmed, MAX_KEY_BYTES);
    let surface = parse_surface(surface)?;
    let mut guard = lock_state(state)?;

    if let Some(existing) = guard
        .overrides
        .iter_mut()
        .find(|o| o.selector == cleaned && o.surface == surface)
    {
        mutate(existing);
        return Ok(existing.id.clone());
    }

    if guard.overrides.len() >= MAX_OVERRIDES {
        return Err(mlua::Error::runtime(format!(
            "ui override limit exceeded ({MAX_OVERRIDES})"
        )));
    }

    let id = guard.next_id("override");
    let mut ov = UiNodeOverride {
        id: id.clone(),
        selector: cleaned,
        surface,
        ..UiNodeOverride::default()
    };
    mutate(&mut ov);
    guard.overrides.push(ov);
    Ok(id)
}

fn lock_state(
    state: &Arc<Mutex<UiCrudState>>,
) -> mlua::Result<std::sync::MutexGuard<'_, UiCrudState>> {
    state
        .lock()
        .map_err(|_| mlua::Error::runtime("roleplay ui crud state lock poisoned"))
}

fn normalize_css_var_name(raw: &str) -> mlua::Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(mlua::Error::runtime(
            "rp_ui CSS variable name must be non-empty",
        ));
    }
    let prefixed = if trimmed.starts_with("--") {
        trimmed.to_owned()
    } else {
        format!("--{trimmed}")
    };
    Ok(truncate_utf8(&prefixed, MAX_KEY_BYTES))
}

fn parse_surface(raw: Option<&str>) -> mlua::Result<UiSurface> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(UiSurface::Both),
        Some(s) => match s.to_ascii_lowercase().as_str() {
            "tv" => Ok(UiSurface::Tv),
            "phone" => Ok(UiSurface::Phone),
            "both" => Ok(UiSurface::Both),
            other => Err(mlua::Error::runtime(format!(
                "invalid ui surface '{other}'; expected 'tv', 'phone', or 'both'"
            ))),
        },
    }
}

fn parse_slot(raw: Option<&str>) -> mlua::Result<UiMountSlot> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(UiMountSlot::MainTop),
        Some(s) => match s.to_ascii_lowercase().as_str() {
            "header" => Ok(UiMountSlot::Header),
            "main_top" => Ok(UiMountSlot::MainTop),
            "main_bottom" => Ok(UiMountSlot::MainBottom),
            "footer" => Ok(UiMountSlot::Footer),
            "tv_heading" => Ok(UiMountSlot::TvHeading),
            "tv_stage" => Ok(UiMountSlot::TvStage),
            "overlay" => Ok(UiMountSlot::Overlay),
            other => Err(mlua::Error::runtime(format!(
                "invalid ui slot '{other}'; expected header, main_top, main_bottom, footer, \
                 tv_heading, tv_stage, or overlay"
            ))),
        },
    }
}

fn parse_block_kind(raw: Option<&str>) -> mlua::Result<UiBlockKind> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(UiBlockKind::Card),
        Some(s) => match s.to_ascii_lowercase().as_str() {
            "banner" => Ok(UiBlockKind::Banner),
            "card" => Ok(UiBlockKind::Card),
            "paragraph" => Ok(UiBlockKind::Paragraph),
            "button" => Ok(UiBlockKind::Button),
            "badge" => Ok(UiBlockKind::Badge),
            "divider" => Ok(UiBlockKind::Divider),
            other => Err(mlua::Error::runtime(format!(
                "invalid ui block kind '{other}'; expected banner, card, paragraph, button, \
                 badge, or divider"
            ))),
        },
    }
}

fn required_string(table: &Table, field: &str, max_bytes: usize) -> mlua::Result<String> {
    optional_string(table, field, max_bytes)?.ok_or_else(|| {
        mlua::Error::runtime(format!("rp_ui requires non-empty string field '{field}'"))
    })
}

fn optional_string(table: &Table, field: &str, max_bytes: usize) -> mlua::Result<Option<String>> {
    let raw = table.get::<Option<String>>(field)?;
    Ok(raw.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(truncate_utf8(trimmed, max_bytes))
        }
    }))
}

fn optional_i32(table: &Table, field: &str) -> mlua::Result<Option<i32>> {
    let raw = table.get::<Option<f64>>(field)?;
    Ok(raw
        .filter(|v| v.is_finite())
        .map(|v| v.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32))
}

fn optional_string_list(
    table: &Table,
    field: &str,
    max_items: usize,
    max_bytes: usize,
) -> mlua::Result<Vec<String>> {
    let Some(list) = table.get::<Option<Table>>(field)? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for item in list.sequence_values::<String>() {
        if out.len() >= max_items {
            break;
        }
        let raw = item?;
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            out.push(truncate_utf8(trimmed, max_bytes));
        }
    }
    Ok(out)
}

fn optional_string_map(
    table: &Table,
    field: &str,
    max_entries: usize,
    max_val_bytes: usize,
) -> mlua::Result<BTreeMap<String, String>> {
    let Some(map_tbl) = table.get::<Option<Table>>(field)? else {
        return Ok(BTreeMap::new());
    };
    let mut out = BTreeMap::new();
    for pair in map_tbl.pairs::<String, String>() {
        if out.len() >= max_entries {
            break;
        }
        let (k, v) = pair?;
        let key = k.trim();
        let val = v.trim();
        if !key.is_empty() && !val.is_empty() {
            out.insert(
                truncate_utf8(key, MAX_KEY_BYTES),
                truncate_utf8(val, max_val_bytes),
            );
        }
    }
    Ok(out)
}

fn truncate_utf8(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    input[..end].to_owned()
}

fn sandbox_err(name: &str, err: mlua::Error) -> RoleplayLuaError {
    RoleplayLuaError::Sandbox(format!("failed to install {name}: {err}"))
}
