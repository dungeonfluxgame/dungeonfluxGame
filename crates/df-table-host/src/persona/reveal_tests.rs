//! The reveal judge's answer: one verdict per secret asked about, and the ones let out too early;
//! and the line route lets out a secret the story's play made revealable, and only that one.

use serde_json::{Value, json};

use df_content::persona::Persona;

use super::fixtures::{CHARACTER, ScriptedHost, line_answer, scripted_host};
use super::request::{PersonaReply, Spoken};
use super::reveal::read_verdicts;
use super::routes::path;
use super::storage::write_persona;
use super::story::{Story, story_path, write_story};
use crate::dev_client::post_json;
use crate::dev_http::DevReply;

#[test]
fn the_secrets_whose_conditions_do_not_hold_are_the_early_ones() {
    let answer = json!({"verdicts": [
        {"id": "lantern_report", "holds": false, "reason": "Nobody asked why he warns them."},
        {"id": "old_debt", "holds": true, "reason": "His friend asked about the debt."}
    ]});
    let early = read_verdicts(&answer, &["lantern_report", "old_debt"]).unwrap();
    assert_eq!(
        early,
        vec![(
            "lantern_report".to_owned(),
            "Nobody asked why he warns them.".to_owned()
        )]
    );
}

#[test]
fn a_verdict_missing_or_about_another_secret_is_refused() {
    let missing = json!({"verdicts": [{"id": "old_debt", "holds": true, "reason": "Asked."}]});
    assert!(read_verdicts(&missing, &["lantern_report", "old_debt"]).is_err());
    let stranger = json!({"verdicts": [{"id": "ghost", "holds": true, "reason": "?"}]});
    assert!(read_verdicts(&stranger, &["ghost_free"]).is_err());
}

#[test]
fn a_verdict_without_a_reason_is_refused() {
    let silent = json!({"verdicts": [{"id": "old_debt", "holds": false, "reason": " "}]});
    assert!(read_verdicts(&silent, &["old_debt"]).is_err());
}

/// A persona for [`CHARACTER`] holding two secrets: the forged charter, which the stored story's
/// play has made revealable, and an old debt, which it has not.
fn holder() -> Persona {
    serde_json::from_value(json!({
        "schema": 1, "id": CHARACTER, "display_name": "Marta Venn", "job": "Keeper of the inn",
        "secrets": [
            {"id": "forged_charter", "text": "She forged the charter.",
             "reveal_conditions": ["confronted with proof of the forged charter"]},
            {"id": "old_debt", "text": "She owes the guild.",
             "reveal_conditions": ["shown the guild's ledger"]}
        ]
    }))
    .unwrap()
}

/// A host whose stored story was struck at the vault, where play made the forged charter
/// revealable, answering with `answers`.
async fn struck_host(answers: Vec<Value>) -> ScriptedHost {
    let host = scripted_host(answers).await;
    write_persona(&host.directory(), &holder()).unwrap();
    let story: Story = serde_json::from_value(json!({
        "title": "The Vault", "hook": "h", "truth": "t", "culprit": CHARACTER, "motive": "m",
        "scenes": [], "characters": [], "evidence": [], "beats": [], "struck": ["vault"],
        "revealable": {"place": "vault", "findings": 2,
                       "secrets": [{"holder": CHARACTER, "secret": "forged_charter"}]}
    }))
    .unwrap();
    host.running.write_asset("persona/story.json", "{}");
    write_story(&story_path(&host.running.state), &story).unwrap();
    host
}

async fn say(host: &ScriptedHost) -> PersonaReply<Spoken> {
    let body = json!({"character": CHARACTER, "situation": "The vault."});
    post_json(host.port, path::PERSONA_SAY, &body)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_secret_play_made_revealable_is_let_out_without_asking_the_judge_again() {
    let mut confession = line_answer("Aye, I forged it. What of it?");
    confession["revealed_secrets"] = json!(["forged_charter"]);
    let host = struck_host(vec![confession]).await;
    let DevReply::Done { value } = say(&host).await else {
        panic!("the confession is refused");
    };
    assert_eq!(value.said.revealed_secrets, vec!["forged_charter"]);
    assert_eq!(host.calls(), 1, "no reveal judge is asked");
    assert_eq!(
        host.facts_of(0)["now"]["revealable"],
        json!(["forged_charter"])
    );
}

#[tokio::test]
async fn a_secret_whose_conditions_do_not_hold_is_still_kept_back() {
    let mut early = line_answer("I owe the guild, if you must know.");
    early["revealed_secrets"] = json!(["old_debt"]);
    let not_yet = json!({"verdicts": [
        {"id": "old_debt", "holds": false, "reason": "No ledger was shown."}
    ]});
    let host = struck_host(vec![early.clone(), not_yet.clone(), early, not_yet]).await;
    assert!(
        matches!(say(&host).await, DevReply::Rejected { .. }),
        "a line still letting the debt out is refused"
    );
    assert_eq!(
        host.facts_of(1)["secrets"][0]["id"],
        "old_debt",
        "the reveal judge weighs the secret play has not made revealable"
    );
}

/// Live run 4: worded again after the reveal judge found a secret let out early, the line
/// reported no secret, was not judged, and told the secret anyway.
#[tokio::test]
async fn a_line_worded_again_is_read_for_the_secret_it_was_told_to_keep_back() {
    let mut early = line_answer("I owe the guild, if you must know.");
    early["revealed_secrets"] = json!(["old_debt"]);
    let not_yet = json!({"verdicts": [
        {"id": "old_debt", "holds": false, "reason": "No ledger was shown."}
    ]});
    // The second wording says it reveals nothing.
    let again = line_answer("Only the guild knows what I owe them.");
    let told = json!({"told": ["old_debt"]});
    let host = struck_host(vec![early.clone(), not_yet.clone(), again, told]).await;

    assert!(
        matches!(say(&host).await, DevReply::Rejected { .. }),
        "a second wording that still tells the debt is refused"
    );
    assert_eq!(host.calls(), 4);
    let asked = host.facts_of(3);
    assert_eq!(asked["line"], "Only the guild knows what I owe them.");
    assert_eq!(asked["secrets"][0]["id"], "old_debt");
    let lines = host.persona_lines();
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("PERSONA reveal_told id=") && line.contains(" told=1 ")),
        "{lines:?}"
    );

    // A second wording that keeps it back stands.
    let kept = line_answer("That is between me and my purse.");
    let host = struck_host(vec![early, not_yet, kept, json!({"told": []})]).await;
    let DevReply::Done { value } = say(&host).await else {
        panic!("a wording that keeps the secret back is refused");
    };
    assert_eq!(value.said.line, "That is between me and my purse.");
    assert!(value.said.revealed_secrets.is_empty());
}

/// Live run 6: a refused answer was asked for again with the same request, three times, and
/// each time the speaker told the same secret.
#[tokio::test]
async fn a_refusal_names_the_secret_and_the_line_asked_again_is_worded_without_it() {
    let mut early = line_answer("I owe the guild, if you must know.");
    early["revealed_secrets"] = json!(["old_debt"]);
    let not_yet = json!({"verdicts": [
        {"id": "old_debt", "holds": false, "reason": "No ledger was shown."}
    ]});
    let host = struck_host(vec![early.clone(), not_yet.clone(), early, not_yet]).await;
    let DevReply::Rejected { message, .. } = say(&host).await else {
        panic!("a line still letting the debt out stands");
    };
    assert!(message.ends_with("(keep_back=old_debt)"), "{message}");

    // Asked again with what the refusal named: the first wording is told to keep it back, and
    // is read for it though it reports nothing.
    let kept = line_answer("That is between me and my purse.");
    let host = struck_host(vec![kept, json!({"told": []})]).await;
    let body = json!({"character": CHARACTER, "situation": "The vault.",
                      "keep_back": ["old_debt", "no_secret_of_theirs"]});
    let reply: PersonaReply<Spoken> = post_json(host.port, path::PERSONA_SAY, &body)
        .await
        .unwrap();
    let DevReply::Done { value } = reply else {
        panic!("a wording that keeps the secret back is refused");
    };
    assert_eq!(value.said.line, "That is between me and my purse.");
    assert_eq!(host.calls(), 2);
    let why = host.facts_of(0)["now"]["retry_reason"].clone();
    let why = why.as_str().unwrap();
    assert!(
        why.contains("old_debt") && why.contains("keep it back"),
        "{why}"
    );
    assert!(!why.contains("no_secret_of_theirs"), "{why}");
    assert_eq!(host.facts_of(1)["secrets"][0]["id"], "old_debt");
    let lines = host.persona_lines();
    let kept_back = format!("PERSONA reveal_kept_back id={CHARACTER} secrets=1");
    assert!(lines.contains(&kept_back), "{lines:?}");
}
