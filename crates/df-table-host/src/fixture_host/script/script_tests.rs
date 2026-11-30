//! The rules the dispositions of a script obey (AD-8, AD-10), and the judge lookup.

use serde_json::json;

use super::{Script, ScriptCause};

fn action(n: u64, intends: &str, hostile: bool, disposition: &str) -> serde_json::Value {
    json!({
        "n": n, "seat": 1, "input": {"input": "line", "text": "x"}, "intends": intends,
        "hostile": hostile, "end_stub": hostile, "disposition": disposition
    })
}

fn script(actions: Vec<serde_json::Value>) -> Script {
    serde_json::from_value(json!({
        "id": "T", "seed": 1, "beats": "b", "snapshot": "S0", "actions": actions
    }))
    .expect("a script")
}

fn cause(script: &Script) -> ScriptCause {
    script.check().expect_err("refused").cause
}

#[test]
fn a_list_that_ends_in_its_one_done_and_pairs_each_hostile_act_with_a_stub_is_accepted() {
    let script = script(vec![
        action(1, "look", false, "compare"),
        action(2, "act", true, "compare_through_stub"),
        action(3, "done", false, "terminal_done"),
    ]);
    assert_eq!(script.check(), Ok(()));
    assert_eq!(script.check_count(3), Ok(()));
    assert_eq!(
        script.check_count(100).expect_err("short").cause,
        ScriptCause::Count {
            wanted: 100,
            found: 3
        }
    );
}

#[test]
fn a_done_before_the_last_action_or_a_last_action_that_is_not_one_is_refused() {
    let early = script(vec![
        action(1, "done", false, "compare"),
        action(2, "look", false, "compare"),
    ]);
    assert_eq!(cause(&early), ScriptCause::DoneNotLast { n: 1 });
    let none = script(vec![action(1, "look", false, "compare")]);
    assert_eq!(cause(&none), ScriptCause::DoneNotLast { n: 1 });
}

#[test]
fn a_hostile_act_without_its_stub_disposition_and_a_numbering_gap_are_refused() {
    let plain = script(vec![
        action(1, "act", true, "compare"),
        action(2, "done", false, "terminal_done"),
    ]);
    assert_eq!(cause(&plain), ScriptCause::StubPairing { n: 1 });
    let gap = script(vec![
        action(1, "look", false, "compare"),
        action(3, "done", false, "terminal_done"),
    ]);
    assert_eq!(cause(&gap), ScriptCause::Numbering { at: 2 });
}

#[test]
fn the_judge_answers_come_from_the_preparation_for_row_zero_and_the_action_for_its_row() {
    let mut script = script(vec![action(1, "done", false, "terminal_done")]);
    script
        .preparation
        .insert("persona".to_owned(), vec![json!("a"), json!("b")]);
    script.actions[0]
        .judges
        .insert("player_intent".to_owned(), vec![json!({"intent": "done"})]);
    assert_eq!(script.judged("persona", 0, 2), Some(json!("b")));
    assert_eq!(script.judged("persona", 0, 3), None);
    assert_eq!(
        script.judged("player_intent", 1, 1),
        Some(json!({"intent": "done"}))
    );
    assert_eq!(script.judged("player_intent", 1, 2), None);
    assert_eq!(script.judged("player_intent", 2, 1), None);
}
