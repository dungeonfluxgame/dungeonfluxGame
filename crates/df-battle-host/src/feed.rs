//! Battle feed events as lines of text for the page. The events and their payloads are the Lua
//! rules' (`assets/battle/rules/`, emitted through `host.event`); the known ones are written out in
//! words, any other as its name and fields, so a new event shows before it has its own words.
use serde_json::Value;

/// Payload fields that hold a combatant id, shown as the combatant's name.
const COMBATANT_FIELDS: &[&str] = &[
    "who", "target", "attacker", "source", "by", "reactor", "mover", "winner",
];

/// Payload fields naming the combatant an event is by, the first present one counting.
const ACTOR_FIELDS: &[&str] = &["attacker", "caster", "mover", "who", "source", "reactor"];

/// The combatant `payload`'s event is by, when a field names one.
pub fn actor_of(payload: &Value) -> Option<String> {
    ACTOR_FIELDS
        .iter()
        .find_map(|key| payload.get(*key).and_then(Value::as_str))
        .map(str::to_owned)
}

/// The combatant `payload`'s event is aimed at, when it names one.
pub fn target_of(payload: &Value) -> Option<String> {
    payload
        .get("target")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// The squares of a move's `path` (`[{col, row, ...}]`), in order; squares that are not on the grid
/// are skipped.
pub fn path_of(payload: &Value) -> Vec<[u16; 2]> {
    let number = |square: &Value, key: &str| {
        square
            .get(key)
            .and_then(Value::as_u64)
            .and_then(|n| u16::try_from(n).ok())
    };
    payload
        .get("path")
        .and_then(Value::as_array)
        .map(|path| {
            path.iter()
                .filter_map(|square| Some([number(square, "col")?, number(square, "row")?]))
                .collect()
        })
        .unwrap_or_default()
}

/// The line for event `name` with `payload`; `name_of` turns a combatant id into its name.
pub fn describe(name: &str, payload: &Value, name_of: &dyn Fn(&str) -> String) -> String {
    let field = |key: &str| payload.get(key).filter(|value| !value.is_null());
    let text = |key: &str| field(key).map_or_else(String::new, plain);
    let who = |key: &str| {
        field(key)
            .and_then(Value::as_str)
            .map_or_else(|| text(key), name_of)
    };
    match name {
        "attack_roll" => {
            let verdict = match (bool_of(field("hit")), bool_of(field("critical"))) {
                (true, true) => "critical hit",
                (true, false) => "hit",
                _ => "miss",
            };
            let mode = match text("roll_mode").as_str() {
                "" | "normal" => String::new(),
                mode => format!(" ({mode})"),
            };
            format!(
                "{} attacks {} with {}: d20 {}{mode} kept {} {} = {} vs AC {} - {verdict}",
                who("attacker"),
                who("target"),
                text("name"),
                text("faces"),
                text("kept"),
                signed(field("bonus")),
                text("total"),
                text("ac"),
            )
        }
        "damage" => {
            let parts: Vec<String> = field("parts")
                .and_then(Value::as_array)
                .map(|parts| parts.iter().map(damage_part).collect())
                .unwrap_or_default();
            let critical = if bool_of(field("critical")) {
                " (critical)"
            } else {
                ""
            };
            format!(
                "{} takes {}{critical}: {} - HP {} -> {}",
                who("target"),
                text("total"),
                parts.join(", "),
                text("hp_before"),
                text("hp_after"),
            )
        }
        "move" => format!(
            "{} moves {} -> {} ({} ft)",
            who("who"),
            square(field("from")),
            square(field("to")),
            text("cost_ft"),
        ),
        "death_save" => format!(
            "{} death save: d20 {} - {} ({} successes, {} failures)",
            who("who"),
            text("kept"),
            text("result").replace('_', " "),
            text("successes"),
            text("failures"),
        ),
        "condition_added" => format!("{} is {}", who("who"), text("condition")),
        "condition_removed" => format!("{} is no longer {}", who("who"), text("condition")),
        "died" => format!("{} dies", who("who")),
        _ => {
            let fields: Vec<String> = payload
                .as_object()
                .map(|object| {
                    object
                        .iter()
                        .map(|(key, value)| match value.as_str() {
                            Some(id) if COMBATANT_FIELDS.contains(&key.as_str()) => {
                                format!("{key}={}", name_of(id))
                            }
                            _ => format!("{key}={}", plain(value)),
                        })
                        .collect()
                })
                .unwrap_or_default();
            format!("{}: {}", name.replace('_', " "), fields.join(" "))
        }
    }
}

fn bool_of(value: Option<&Value>) -> bool {
    value.and_then(Value::as_bool).unwrap_or(false)
}

/// A number with its sign (`+5`, `-1`), or the value as it is.
fn signed(value: Option<&Value>) -> String {
    match value.and_then(Value::as_i64) {
        Some(number) => format!("{number:+}"),
        None => value.map_or_else(String::new, plain),
    }
}

/// A square `{col, row}` as `(col, row)`.
fn square(value: Option<&Value>) -> String {
    let coordinate = |key: &str| {
        value
            .and_then(|square| square.get(key))
            .and_then(Value::as_i64)
    };
    match (coordinate("col"), coordinate("row")) {
        (Some(col), Some(row)) => format!("({col}, {row})"),
        _ => value.map_or_else(String::new, plain),
    }
}

/// One damage part: `rolled type` and, when a defense changed it, `-> taken (defense)`.
fn damage_part(part: &Value) -> String {
    let text = |key: &str| part.get(key).filter(|value| !value.is_null()).map(plain);
    let rolled = text("rolled").unwrap_or_default();
    let kind = text("type").unwrap_or_default();
    match (text("taken"), text("defense")) {
        (Some(taken), Some(defense)) if taken != rolled => {
            format!("{rolled} {kind} -> {taken} ({defense})")
        }
        _ => format!("{rolled} {kind}"),
    }
}

/// A value as text: strings bare, lists as `[a, b]`, anything else as JSON.
fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(plain).collect();
            format!("[{}]", items.join(", "))
        }
        other => other.to_string(),
    }
}
