//! The filler builds the smallest value a closed schema allows, or the largest.

use serde_json::json;

use super::{Leaning, fill};

fn schema() -> serde_json::Value {
    json!({
        "type": "object",
        "properties": {
            "kind": {"type": "string", "enum": ["a", "b"]},
            "maybe": {"type": ["string", "null"], "enum": [null, "x"]},
            "flag": {"type": "boolean"},
            "percent": {"type": "integer", "minimum": 2, "maximum": 80},
            "things": {"type": "array", "items": {"type": "string"}},
            "pair": {"type": "array", "minItems": 2, "items": {"type": "integer"}},
            "id": {"type": "string"},
            "inner": {"type": "object", "properties": {"words": {"type": "string"}}}
        }
    })
}

#[test]
fn the_smallest_value_takes_the_first_choice_and_leaves_lists_and_flags_empty() {
    let mut ids = 0;
    let value = fill(&schema(), Leaning::Least, &mut ids);
    assert_eq!(value["kind"], "a");
    assert_eq!(value["maybe"], "x");
    assert_eq!(value["flag"], false);
    assert_eq!(value["percent"], 2);
    assert_eq!(value["things"], json!([]));
    assert_eq!(value["pair"], json!([0, 0]));
    assert_eq!(value["id"], "fixture-1");
    assert_eq!(value["inner"]["words"], "fixture");
    assert_eq!(ids, 1);
}

#[test]
fn the_largest_value_says_yes_and_takes_the_maximum() {
    let mut ids = 0;
    let value = fill(&schema(), Leaning::Most, &mut ids);
    assert_eq!(value["flag"], true);
    assert_eq!(value["percent"], 80);
}
