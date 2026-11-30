//! Answers the fixture works out from a call's own facts, so a call that two tasks make in either
//! order is answered the same way whichever comes first. They are not on the tape: both modes
//! derive them.
//!
//! The identity question (`character_matches`) is the one: it names the people of a picture in the
//! order the facts list the characters and the regions are numbered, left to right. Nothing is read
//! from the words of the facts.

use serde_json::{Value, json};

/// The judge kinds answered from their facts.
pub const DERIVED_KINDS: [&str; 1] = ["character_matches"];

/// The answer of `kind` worked out from `facts`, when the kind is one of [`DERIVED_KINDS`].
pub fn derived(kind: &str, facts: &Value) -> Option<Value> {
    match kind {
        "character_matches" => Some(in_order(facts)),
        _ => None,
    }
}

/// Each character, in the order listed, is the next candidate region, as far as there are regions.
fn in_order(facts: &Value) -> Value {
    let candidates = facts["candidates"].as_u64().unwrap_or(0);
    let assignments: Vec<Value> = facts["characters"]
        .as_array()
        .into_iter()
        .flatten()
        .zip(1..=candidates)
        .map(|(character, candidate)| {
            json!({"name": character["name"], "candidate": candidate, "confidence": 0.9})
        })
        .collect();
    json!({"assignments": assignments})
}

#[cfg(test)]
mod derive_tests;
