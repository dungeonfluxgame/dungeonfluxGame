//! The identity question is answered in the order its facts list the characters.

use serde_json::json;

use super::{DERIVED_KINDS, derived};

#[test]
fn each_character_takes_the_next_region_as_far_as_there_are_regions() {
    let facts = json!({
        "candidates": 2,
        "characters": [{"name": "hero-1"}, {"name": "vendor_ines"}, {"name": "extra"}],
    });
    let answer = derived("character_matches", &facts).expect("derived");
    assert_eq!(
        answer["assignments"],
        json!([
            {"name": "hero-1", "candidate": 1, "confidence": 0.9},
            {"name": "vendor_ines", "candidate": 2, "confidence": 0.9}
        ])
    );
}

#[test]
fn only_the_listed_kinds_are_derived() {
    assert!(derived("player_intent", &json!({})).is_none());
    assert!(
        DERIVED_KINDS
            .iter()
            .all(|kind| derived(kind, &json!({})).is_some())
    );
}
