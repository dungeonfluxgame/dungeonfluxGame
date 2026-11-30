//! The tape: every judge call of a baseline, keyed `(row, judge kind, occurrence in the row)`.
//!
//! The tape holds each call's answer and the parity subset of its facts: the ids it lists and the
//! line it is about. Replay answers from it and compares the subset; a difference is reported,
//! and fails the replay only when the field is one the row compares as `equal`.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The facts that only list the catalog the host prices from: every item id of the rules, the same
/// in every call, so they say nothing about what a call is about.
const CATALOG_FACTS: [&str; 1] = ["priced_by_rules"];

/// The lists of places the run made, which name each by an id of the run (`explore-<stamp>-01`):
/// they count as their length, so two runs of one script show the judge the same facts.
const RUN_LISTS: [&str; 2] = ["visited", "previously_designed"];

/// The judge kinds the host asks from a background task (the frame watch, a perception, a pose
/// check): their place in a row is a race, so the fixture answers them by itself and the tape
/// holds none. Bash and the runner both ask them; neither's rows depend on them.
pub const UNTAPED_KINDS: [&str; 3] = ["frame", "perception", "pose_check"];

/// What identifies a call on the tape.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TapeKey {
    pub row: u64,
    /// The request's output name (`player_intent`, `persona_line`, `check`, ..).
    pub kind: String,
    /// The call's place among the row's calls of this kind, from 1 (a retry is the next).
    pub occurrence: u32,
}

/// One call, as the tape keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TapeEntry {
    pub row: u64,
    pub kind: String,
    pub occurrence: u32,
    /// [`parity_subset`] of the call's facts.
    pub facts: Value,
    pub answer: Value,
}

impl TapeEntry {
    pub fn key(&self) -> TapeKey {
        TapeKey {
            row: self.row,
            kind: self.kind.clone(),
            occurrence: self.occurrence,
        }
    }
}

/// The part of a call's facts both runners must show the judge alike: every `id` the facts list
/// (sorted, once each) and the `line` the judge reads. The rest (looks, names, recent words) is
/// model-made text that differs between runners without changing a decision.
pub fn parity_subset(facts: &Value) -> Value {
    let mut ids = BTreeSet::new();
    let mut line = None;
    walk(facts, &mut ids, &mut line);
    let mut subset = Map::new();
    subset.insert("ids".to_owned(), ids.into_iter().collect());
    if let Some(line) = line {
        subset.insert("line".to_owned(), Value::from(line));
    }
    Value::Object(subset)
}

fn walk(value: &Value, ids: &mut BTreeSet<String>, line: &mut Option<String>) {
    match value {
        Value::Object(fields) => {
            for (key, inner) in fields {
                match (key.as_str(), inner) {
                    ("id", Value::String(id)) => {
                        ids.insert(id.clone());
                    }
                    ("line", Value::String(text)) if line.is_none() => *line = Some(text.clone()),
                    (name, _) if CATALOG_FACTS.contains(&name) => {}
                    (name, Value::Array(places)) if RUN_LISTS.contains(&name) => {
                        ids.extend((0..places.len()).map(|index| format!("{name}#{index}")));
                    }
                    _ => walk(inner, ids, line),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| walk(item, ids, line)),
        _ => {}
    }
}

#[cfg(test)]
mod tape_tests;
