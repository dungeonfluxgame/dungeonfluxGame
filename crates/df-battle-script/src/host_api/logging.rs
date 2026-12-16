//! Audit logging, bounded line formatting, per-call log budgets, and battle feed events.

use std::{
    cell::Cell,
    fmt::{self, Write as _},
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
};

use countersplat_scripting_lua::LuaRuntime;
use mlua::{Lua, Value};
use serde_json::Value as JsonValue;

use crate::{limits::FEED_EVENTS, snapshot::FEED_RESOURCE};

use super::{
    HostState, MAX_HELD_LINES, MAX_IDENTIFIER_BYTES, MAX_JSON_BYTES, MAX_JSON_DEPTH,
    MAX_JSON_NODES, MAX_LOG_LINE_BYTES, MAX_UNHELD_LOG_LINES, charge_host_budget,
    lua_value_to_json_bounded,
};

/// Maximum character length of a sanitized `host.log` field key.
pub(super) const MAX_LOG_KEY_LEN: usize = 64;
/// Structured `df-observe` audit context keys that Lua scripts must never spoof or suppress.
pub(super) const RESERVED_AUDIT_KEYS: &[&str] = &[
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

/// Per-VM unheld audit-log line cap that resets whenever [`LuaRuntime`] starts a fresh call/tick.
#[derive(Default)]
pub(super) struct UnheldLogBudget {
    last_generation: Cell<Option<u64>>,
    pub(super) emitted: Cell<usize>,
    #[cfg(test)]
    pub(super) dropped: Cell<usize>,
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

pub(super) fn add_event(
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
pub(super) fn record_line(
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
pub(super) fn line_text(head: &str, fields: &JsonValue) -> String {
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
