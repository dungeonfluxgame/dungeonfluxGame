//! The parity subset of a call's facts: its ids and its line, nothing a model wrote.

use serde_json::json;

use super::parity_subset;

#[test]
fn the_subset_is_the_ids_sorted_once_each_and_the_line() {
    let facts = json!({
        "context": {
            "things": [
                {"id": "well", "name": "the stone well"},
                {"id": "board", "name": "a board"}
            ],
            "people": [{"id": "well"}],
        },
        "now": {"line": "I look at the well.", "recent": ["words a model wrote"]},
    });
    assert_eq!(
        parity_subset(&facts),
        json!({"ids": ["board", "well"], "line": "I look at the well."})
    );
}

#[test]
fn the_rules_catalog_every_call_lists_is_left_out() {
    let facts =
        json!({"priced_by_rules": [{"id": "apple"}, {"id": "rope"}], "party": [{"id": "hero-1"}]});
    assert_eq!(parity_subset(&facts), json!({"ids": ["hero-1"]}));
}

#[test]
fn text_with_no_id_in_it_has_an_empty_subset() {
    assert_eq!(
        parity_subset(&json!({"context": "a traveller"})),
        json!({"ids": []})
    );
}

#[test]
fn the_places_a_run_made_count_by_their_number_not_their_ids() {
    let facts =
        json!({"context": {"visited": [{"id": "explore-1130-01"}, {"id": "explore-1130-02"}]}});
    assert_eq!(
        parity_subset(&facts),
        json!({"ids": ["visited#0", "visited#1"]})
    );
}
