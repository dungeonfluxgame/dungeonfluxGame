//! The rows of a baseline (A17): what one action came to, as both runners are compared on it.
//!
//! A row holds the fields below, read from the fixture host's projections after the action's
//! turn ended and before the next ask. `equal` fields must be the same in both runners unless an
//! AD (`script::Ad`) or the action's disposition (`script::Disposition`) says otherwise; the
//! host-only fields (`stub`, `receipt`) are never compared; timings and picture outcomes are
//! reported. The ids a run made (places, things, people, plates) are renamed by first appearance
//! ([`canonical`]) so two runs of one script compare.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::script::{Ad, Disposition};

/// How a handler is named in a row: the intent kind of the closed set, or none for a turn that
/// reached no handler (an unreached judge, a closed ask).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Handler {
    Move,
    Look,
    Talk,
    Trade,
    Act,
    Ask,
    Done,
    Clarify,
    None,
}

impl Handler {
    pub const ALL: [Self; 9] = [
        Self::Move,
        Self::Look,
        Self::Talk,
        Self::Trade,
        Self::Act,
        Self::Ask,
        Self::Done,
        Self::Clarify,
        Self::None,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Move => "move",
            Self::Look => "look",
            Self::Talk => "talk",
            Self::Trade => "trade",
            Self::Act => "act",
            Self::Ask => "ask",
            Self::Done => "done",
            Self::Clarify => "clarify",
            Self::None => "none",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|handler| handler.key() == key)
    }
}

/// One die of a roll: its sides and the face it came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Face {
    pub sides: u16,
    pub value: u16,
}

/// What one action came to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    /// The action's number, from 1.
    pub n: u64,
    pub seat: u64,
    /// What the phone sent: the line, or the card's words.
    pub input: String,
    /// The judge's reading of it: the tape's answer of the row's intent call (null when none).
    pub intent: Value,
    pub handler: Handler,
    /// The active place after the action.
    pub place: String,
    /// What the hero's bag gained (positive) or lost, by item id; zero changes left out.
    pub inventory_delta: BTreeMap<String, i64>,
    pub coin_delta: i64,
    /// Things whose state the action changed, by thing id, with the state they are now in.
    pub thing_state_delta: BTreeMap<String, String>,
    /// The dice drawn, in order.
    pub roll: Vec<Face>,
    /// Each line spoken aloud, in order, as `speaker: words`.
    pub speech: Vec<String>,
    /// For each spoken line, the seats whose views carried it.
    pub visibility: Vec<Vec<u64>>,
    /// The word from the table the seat shows after the action, when one.
    pub notice: Option<String>,
    /// The sights shown on the way, in order.
    pub sights: Vec<String>,
    /// Host only: the combat stub a hostile act ended at.
    #[serde(default)]
    pub stub: Option<String>,
    /// Host only: the terminal receipt.
    #[serde(default)]
    pub receipt: Option<String>,
    /// Reported: how long the action took, in milliseconds.
    #[serde(default)]
    pub timing_ms: Option<u64>,
    /// Reported: how the action's picture came out.
    #[serde(default)]
    pub picture: Option<String>,
}

impl Row {
    /// A row of action `n` at `seat` with nothing happened yet.
    pub fn empty(n: u64, seat: u64) -> Self {
        Self {
            n,
            seat,
            input: String::new(),
            intent: Value::Null,
            handler: Handler::None,
            place: String::new(),
            inventory_delta: BTreeMap::new(),
            coin_delta: 0,
            thing_state_delta: BTreeMap::new(),
            roll: Vec::new(),
            speech: Vec::new(),
            visibility: Vec::new(),
            notice: None,
            sights: Vec::new(),
            stub: None,
            receipt: None,
            timing_ms: None,
            picture: None,
        }
    }
}

/// One field that differs between a baseline's row and a replay's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Difference {
    pub row: u64,
    pub field: String,
    pub expected: Value,
    pub actual: Value,
    /// Whether the field is `equal` for this row, so the difference fails the replay; else it is
    /// only reported.
    pub fails: bool,
}

/// The `equal` fields a hostile act's row (AD-10) still compares: the intent, the handler and
/// the roll (the damage it dealt is part of the roll); the inventory and state it left are the
/// stub's.
const STUB_EQUAL: [&str; 3] = ["intent", "handler", "roll"];

/// The fields no row compares: host-only and reported ones.
const NOT_EQUAL: [&str; 4] = ["stub", "receipt", "timing_ms", "picture"];

/// Whether `field` of a row with `disposition` and `ads` must be equal.
fn must_equal(field: &str, disposition: Disposition, ads: &[Ad]) -> bool {
    if NOT_EQUAL.contains(&field) {
        return false;
    }
    if disposition == Disposition::CompareThroughStub && !STUB_EQUAL.contains(&field) {
        return false;
    }
    !ads.iter().any(|ad| ad.reports(field))
}

/// The fields of `expected` and `actual` that differ, each marked as failing or only reported.
pub fn compare(
    expected: &Row,
    actual: &Row,
    disposition: Disposition,
    ads: &[Ad],
) -> Vec<Difference> {
    let (Ok(Value::Object(left)), Ok(Value::Object(right))) =
        (serde_json::to_value(expected), serde_json::to_value(actual))
    else {
        return Vec::new();
    };
    left.into_iter()
        .filter_map(|(field, wanted)| {
            let found = right.get(&field).cloned().unwrap_or(Value::Null);
            (wanted != found).then(|| Difference {
                row: expected.n,
                fails: must_equal(&field, disposition, ads),
                field,
                expected: wanted,
                actual: found,
            })
        })
        .collect()
}

/// `rows` with every id in `known` renamed `#1`, `#2`, .. by first appearance (rows in order,
/// fields in the order of their serialized names), so a run that made other ids compares equal.
/// A string that is exactly a known id is renamed; text that only contains one is not.
pub fn canonical(rows: &[Row], known: &BTreeSet<String>) -> Vec<Row> {
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    rows.iter()
        .map(|row| {
            let Ok(value) = serde_json::to_value(row) else {
                return row.clone();
            };
            let renamed = rename(value, known, &mut names);
            serde_json::from_value(renamed).unwrap_or_else(|_| row.clone())
        })
        .collect()
}

/// The name `text` is renamed to when it is a known id, given the first-appearance `names`.
fn named(text: String, known: &BTreeSet<String>, names: &mut BTreeMap<String, String>) -> String {
    if !known.contains(&text) {
        return text;
    }
    let next = names.len() + 1;
    names
        .entry(text)
        .or_insert_with(|| format!("#{next}"))
        .clone()
}

fn rename(value: Value, known: &BTreeSet<String>, names: &mut BTreeMap<String, String>) -> Value {
    match value {
        Value::String(text) => Value::from(named(text, known, names)),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| rename(item, known, names))
                .collect(),
        ),
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, inner)| (named(key, known, names), rename(inner, known, names)))
                .collect(),
        ),
        other => other,
    }
}

#[cfg(test)]
mod rows_tests;
