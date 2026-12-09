//! The feed's wording for the rules' events that `feed::describe` does not word itself. The words
//! are the rules' own: `state.emit` fills each event's `text` from its template in
//! `assets/battle/rules/words.lua`, which reloads live, and leaves `{field}` where a combatant
//! is named, which is filled here with the name the page shows (`Goblin 2`). An event without
//! words (one emitted before its template was saved, or a replay recorded before) is worded from
//! its name, so a new event never shows raw fields.
use serde_json::Value;

use crate::feed::title_words;

/// Event `name` with `payload` in words: the rules' `text` with its combatants named, or, for an
/// event without one, the combatant it is by and its name in words. Never a raw field.
pub fn worded(name: &str, payload: &Value, name_of: &dyn Fn(&str) -> String) -> String {
    if let Some(text) = payload.get("text").and_then(Value::as_str) {
        return named(text, payload, name_of);
    }
    let by = crate::feed::actor_of(payload).map(|id| name_of(&id));
    let words = title_words(name);
    by.map_or_else(|| words.clone(), |by| format!("{by}: {words}"))
}

/// `text` with each `{field}` the rules left filled with the names of the combatants `payload`'s
/// field holds (one id, or a list of them).
fn named(text: &str, payload: &Value, name_of: &dyn Fn(&str) -> String) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let close = after.find('}').unwrap_or(after.len());
        match payload.get(&after[..close]) {
            Some(Value::String(id)) => out.push_str(&name_of(id)),
            Some(Value::Array(ids)) => out.push_str(
                &ids.iter()
                    .filter_map(Value::as_str)
                    .map(name_of)
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            _ => {}
        }
        rest = after.get(close + 1..).unwrap_or("");
    }
    out.push_str(rest);
    out
}
