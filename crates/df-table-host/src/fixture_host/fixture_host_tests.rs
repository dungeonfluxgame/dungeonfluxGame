//! The fixture host records a baseline and replays it: the same calls, the same answers, the
//! same rolls, and a replay that strays is reported.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use df_ai::text::{TextBackend, TextOutcome, TextProfile, TextPurpose, TextRequest};

use super::barrier::Barrier;
use super::dice::FixtureEntropy;
use super::judge::FixtureJudge;
use super::script::Script;
use super::tape::TapeKey;
use super::{Answer, FixtureHost, Mode};
use crate::adapters::EntropySource;

fn script() -> Script {
    serde_json::from_value(json!({
        "id": "T1", "seed": 0, "beats": "x.beats", "snapshot": "S0",
        "preparation": {"persona": [{"kind": "prepared"}]},
        "actions": [{
            "n": 1, "seat": 1, "input": {"input": "line", "text": "look at the well"},
            "intends": "done", "disposition": "terminal_done",
            "judges": {"player_intent": [{"intent": "done"}]}
        }]
    }))
    .expect("a script")
}

fn recording(directory: &std::path::Path) -> FixtureHost {
    let text = serde_json::to_string(&script()).expect("text");
    std::fs::write(directory.join(super::SCRIPT_FILE), text).expect("writes the script");
    FixtureHost::open(Mode::Record, directory.to_path_buf()).expect("opens")
}

fn replaying(directory: &std::path::Path) -> FixtureHost {
    FixtureHost::open(Mode::Replay, directory.to_path_buf()).expect("opens")
}

fn facts(id: &str, line: &str) -> Value {
    json!({"context": {"things": [{"id": id, "name": "the well"}]}, "now": {"line": line}})
}

fn said(answer: Answer) -> Value {
    match answer {
        Answer::Said(value) => value,
        other => panic!("not said: {other:?}"),
    }
}

#[test]
fn a_record_keeps_every_scripted_call_and_its_replay_answers_the_same() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let host = recording(directory.path());
    assert_eq!(
        said(host.answer("persona", &json!({}), &Value::Null)),
        json!({"kind": "prepared"})
    );
    host.set_row(1);
    let now = facts("well", "look at the well");
    assert_eq!(
        said(host.answer("player_intent", &now, &Value::Null)),
        json!({"intent": "done"})
    );
    drop(host);

    let replay = replaying(directory.path());
    assert_eq!(
        said(replay.answer("persona", &json!({}), &Value::Null)),
        json!({"kind": "prepared"})
    );
    replay.set_row(1);
    assert_eq!(
        said(replay.answer("player_intent", &now, &Value::Null)),
        json!({"intent": "done"})
    );
    let report = replay.report();
    assert!(
        report.misses.is_empty() && report.mismatches.is_empty(),
        "{report:?}"
    );
}

#[test]
fn a_replay_that_asks_other_facts_or_an_unknown_call_is_reported() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let host = recording(directory.path());
    host.set_row(1);
    host.answer(
        "player_intent",
        &facts("well", "look at the well"),
        &Value::Null,
    );
    drop(host);

    let replay = replaying(directory.path());
    replay.set_row(1);
    replay.answer(
        "player_intent",
        &facts("fountain", "look at the well"),
        &Value::Null,
    );
    assert!(matches!(
        replay.answer("player_intent", &json!({}), &Value::Null),
        Answer::Exhausted
    ));
    let report = replay.report();
    assert_eq!(report.mismatches.len(), 1);
    assert_eq!(
        report.misses,
        [TapeKey {
            row: 1,
            kind: "player_intent".to_owned(),
            occurrence: 2
        }]
    );
}

#[test]
fn rolls_drawn_in_a_record_come_back_in_its_replay_and_a_stray_draw_is_refused() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let host = Arc::new(recording(directory.path()));
    host.set_row(3);
    let mut entropy = FixtureEntropy::new(Arc::clone(&host));
    let drawn: Vec<u64> = (0..4).map(|_| entropy.next_u64()).collect();
    drop((entropy, host));

    let replay = Arc::new(replaying(directory.path()));
    replay.set_row(3);
    let mut entropy = FixtureEntropy::new(Arc::clone(&replay));
    let again: Vec<u64> = (0..4).map(|_| entropy.next_u64()).collect();
    assert_eq!(drawn, again);
    assert_eq!(
        entropy.next_u64(),
        u64::MAX,
        "a fifth number was never drawn"
    );
    assert_eq!(replay.report().missed_rolls, [(3, 5)]);
}

#[test]
fn a_call_the_script_does_not_answer_is_filled_from_its_schema_and_kept_for_the_replay() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let host = Arc::new(recording(directory.path()));
    host.set_row(1);
    let request = TextRequest {
        purpose: TextPurpose::Storyteller,
        profile: TextProfile::new("fixture").expect("a profile"),
        instructions: String::new(),
        facts: json!({}),
        output_name: "persona_line".to_owned(),
        output_schema: json!({"type": "object", "properties": {"line": {"type": "string"}}}),
        deadline: Duration::from_secs(1),
        images: Vec::new(),
    };
    let receipt = futures_util::FutureExt::now_or_never(
        FixtureJudge::new(Arc::clone(&host)).complete(&request),
    )
    .expect("answers at once");
    let TextOutcome::Answered(filled) = receipt.outcome else {
        panic!("not answered");
    };
    assert_eq!(filled, json!({"line": "fixture"}));
    drop(host);

    let replay = replaying(directory.path());
    replay.set_row(1);
    assert_eq!(
        said(replay.answer("persona_line", &json!({}), &Value::Null)),
        filled
    );
}

#[tokio::test]
async fn a_barrier_wait_returns_the_events_after_the_one_given_and_wakes_for_a_new_one() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let host = Arc::new(recording(directory.path()));
    host.note(Barrier::AskSet { seat: 1, ask: 7 }, 10);
    let first = host.wait_for(0, Duration::ZERO).await;
    assert_eq!(first.len(), 1);
    assert!(host.wait_for(1, Duration::ZERO).await.is_empty());
    let waiting = {
        let host = Arc::clone(&host);
        tokio::spawn(async move { host.wait_for(1, Duration::from_secs(30)).await })
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    host.note(
        Barrier::LineTaken {
            seat: 1,
            ask: Some(7),
        },
        20,
    );
    let woken = waiting.await.expect("the wait ends");
    assert_eq!(woken.len(), 1);
    assert_eq!(woken[0].seq, 2);
}

#[test]
fn an_answer_that_points_into_the_facts_is_resolved_for_each_call_and_taped_as_the_pointer() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let mut script = script();
    script.actions[0].judges.insert(
        "player_intent".to_owned(),
        vec![json!({"revisit": {"$fact": "/context/visited/0/id"}})],
    );
    std::fs::write(
        directory.path().join(super::SCRIPT_FILE),
        serde_json::to_string(&script).expect("text"),
    )
    .expect("writes the script");
    let host = FixtureHost::open(Mode::Record, directory.path().to_path_buf()).expect("opens");
    host.set_row(1);
    let first = json!({"context": {"visited": [{"id": "explore-1130-01"}]}});
    assert_eq!(
        said(host.answer("player_intent", &first, &Value::Null)),
        json!({"revisit": "explore-1130-01"})
    );
    drop(host);

    let replay = replaying(directory.path());
    replay.set_row(1);
    let later = json!({"context": {"visited": [{"id": "explore-1245-01"}]}});
    assert_eq!(
        said(replay.answer("player_intent", &later, &Value::Null)),
        json!({"revisit": "explore-1245-01"})
    );
    let report = replay.report();
    assert!(
        report.mismatches.is_empty(),
        "the run's own ids are no fact: {report:?}"
    );
}
