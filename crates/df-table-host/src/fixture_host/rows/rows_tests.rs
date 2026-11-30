//! A row compares by its dispositions, and ids a run made are renamed by first appearance.

use std::collections::BTreeSet;

use serde_json::json;

use super::{Handler, Row, canonical, compare};
use crate::fixture_host::script::{Ad, Disposition};

fn row(n: u64) -> Row {
    let mut row = Row::empty(n, 1);
    row.handler = Handler::Look;
    row.place = "explore-1".to_owned();
    row.intent = json!({"intent": "look", "target": "well"});
    row
}

#[test]
fn a_difference_in_an_equal_field_fails_and_one_in_a_reported_field_does_not() {
    let wanted = row(1);
    let mut found = row(1);
    found.timing_ms = Some(9_000);
    found.picture = Some("late".to_owned());
    found.stub = Some("combat".to_owned());
    assert!(
        compare(&wanted, &found, Disposition::Compare, &[])
            .iter()
            .all(|d| !d.fails)
    );
    found.coin_delta = -2;
    let differences = compare(&wanted, &found, Disposition::Compare, &[]);
    assert!(
        differences
            .iter()
            .any(|d| d.field == "coin_delta" && d.fails)
    );
}

#[test]
fn a_hostile_act_compares_only_its_intent_handler_and_roll() {
    let wanted = row(1);
    let mut found = row(1);
    found.coin_delta = -2;
    found.notice = Some("The fight ends.".to_owned());
    let through = compare(&wanted, &found, Disposition::CompareThroughStub, &[]);
    assert!(through.iter().all(|d| !d.fails), "{through:?}");
    found.handler = Handler::Talk;
    let through = compare(&wanted, &found, Disposition::CompareThroughStub, &[]);
    assert!(through.iter().any(|d| d.field == "handler" && d.fails));
}

#[test]
fn an_accepted_difference_reports_its_field_and_no_other() {
    let wanted = row(1);
    let mut found = row(1);
    found.sights = vec!["a gate".to_owned()];
    found.notice = Some("That moment has passed.".to_owned());
    let differences = compare(&wanted, &found, Disposition::Compare, &[Ad::Ad4]);
    assert!(differences.iter().any(|d| d.field == "sights" && !d.fails));
    assert!(differences.iter().any(|d| d.field == "notice" && d.fails));
}

#[test]
fn ids_the_run_made_are_renamed_by_first_appearance_so_two_runs_compare_equal() {
    let known =
        |ids: &[&str]| -> BTreeSet<String> { ids.iter().map(|id| (*id).to_owned()).collect() };
    let (mut first, mut second) = (row(1), row(1));
    first.place = "explore-1130-01".to_owned();
    second.place = "explore-1131-01".to_owned();
    first
        .thing_state_delta
        .insert("well".to_owned(), "open".to_owned());
    second
        .thing_state_delta
        .insert("well".to_owned(), "open".to_owned());
    let one = canonical(&[first], &known(&["explore-1130-01", "well"]));
    let other = canonical(&[second], &known(&["explore-1131-01", "well"]));
    assert_eq!(one, other);
    // The intent (read first, its fields sorted) names the well first; the place comes next.
    assert_eq!(one[0].place, "#2");
    assert!(one[0].thing_state_delta.contains_key("#1"));
}

#[test]
fn a_handler_key_is_its_serde_name() {
    for handler in Handler::ALL {
        assert_eq!(
            serde_json::to_value(handler).expect("a value"),
            json!(handler.key())
        );
        assert_eq!(Handler::from_key(handler.key()), Some(handler));
    }
}
