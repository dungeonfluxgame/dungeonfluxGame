//! A value that fits a JSON schema, for a judge call the baseline's script does not answer.
//!
//! The fixture is not a model: it never reads the facts. It builds the smallest value the closed
//! schema allows (the first listed choice of an enum, empty lists, zero, false, short text), or,
//! for [`Leaning::Yes`], the one that says the most (true, the largest number). An `id` it makes
//! is a valid id counted from one. The script gives the answers that matter.

use serde_json::{Map, Value, json};

/// Which way a value the schema leaves open leans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaning {
    /// The smallest value: false, zero, empty.
    Least,
    /// The largest value: true, the schema's maximum (100 when it has none).
    Most,
}

/// A value that satisfies `schema`. `ids` numbers the ids made.
pub fn fill(schema: &Value, leaning: Leaning, ids: &mut u32) -> Value {
    fill_named(schema, "", leaning, ids)
}

fn fill_named(schema: &Value, name: &str, leaning: Leaning, ids: &mut u32) -> Value {
    if let Some(constant) = schema.get("const") {
        return constant.clone();
    }
    if let Some(choices) = schema.get("enum").and_then(Value::as_array) {
        return choices
            .iter()
            .find(|choice| !choice.is_null())
            .or_else(|| choices.first())
            .cloned()
            .unwrap_or(Value::Null);
    }
    for combined in ["anyOf", "oneOf"] {
        if let Some(first) = schema
            .get(combined)
            .and_then(Value::as_array)
            .and_then(|options| options.first())
        {
            return fill_named(first, name, leaning, ids);
        }
    }
    match type_of(schema) {
        Some("object") => {
            let mut fields = Map::new();
            if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
                for (property, inner) in properties {
                    fields.insert(property.clone(), fill_named(inner, property, leaning, ids));
                }
            }
            Value::Object(fields)
        }
        Some("array") => {
            let wanted = schema.get("minItems").and_then(Value::as_u64).unwrap_or(0);
            let inner = schema.get("items").cloned().unwrap_or(Value::Null);
            Value::Array(
                (0..wanted)
                    .map(|_| fill_named(&inner, name, leaning, ids))
                    .collect(),
            )
        }
        Some("string") => {
            if name == "id" || name.ends_with("_id") {
                *ids += 1;
                return Value::from(format!("fixture-{ids}"));
            }
            let wanted = schema
                .get("minLength")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .max(7);
            let wanted = usize::try_from(wanted).unwrap_or(7);
            Value::from(format!("{:x<wanted$}", "fixture"))
        }
        Some("integer") => json!(whole(schema, leaning)),
        Some("number") => json!(whole(schema, leaning) as f64),
        Some("boolean") => Value::Bool(leaning == Leaning::Most),
        _ => Value::Null,
    }
}

/// The whole number of a numeric schema: its minimum (or 0), or for [`Leaning::Most`] its maximum
/// (or 100).
fn whole(schema: &Value, leaning: Leaning) -> i64 {
    match leaning {
        Leaning::Least => schema.get("minimum").and_then(Value::as_i64).unwrap_or(0),
        Leaning::Most => schema.get("maximum").and_then(Value::as_i64).unwrap_or(100),
    }
}

/// The schema's type, the first not null of a list.
fn type_of(schema: &Value) -> Option<&str> {
    match schema.get("type")? {
        Value::String(single) => Some(single),
        Value::Array(many) => many
            .iter()
            .filter_map(Value::as_str)
            .find(|candidate| *candidate != "null"),
        _ => None,
    }
}

#[cfg(test)]
mod fill_tests;
