//! The look-ahead verbs: their grammar, their help line, and a run through a host on an ephemeral
//! port (never 7878), which the test stops when it drops.

use df_table::lookahead::Expectation;

use super::cli::{LOOKAHEAD_USAGE, LookaheadCommand};
use super::request::{LookaheadReply, LookaheadRequest, LookaheadSettingName};
use crate::command::{Command, CommandError, parse, split_words};
use crate::dev::run_dev;
use crate::dev_client;
use crate::dev_http::DevReply;
use crate::scene_builder::SceneBuilderCommand;
use crate::scene_builder::fixtures::{name, refusal_of};
use crate::scene_builder::request::{DevStage, SceneBuilderError, SceneReply, SlowStage};
use crate::scene_builder::routes::path;
use crate::test_support::{STARTER_FILES, post_request, raw_exchange, start};

fn command(line: &str) -> Result<LookaheadCommand, CommandError> {
    let words = split_words(line).expect("the line splits");
    match parse(&words)? {
        Command::SceneBuilder(SceneBuilderCommand::Lookahead(command)) => Ok(command),
        other => panic!("'{line}' parsed as {other:?}"),
    }
}

async fn dev(port: u16, line: &str) -> String {
    let words = split_words(line).expect("the line splits");
    run_dev(port, &words)
        .await
        .unwrap_or_else(|error| panic!("'{line}' failed: {error}"))
}

#[test]
fn the_verbs_have_the_shape_of_the_other_scene_verbs() {
    assert_eq!(
        command("scene lookahead show").expect("parses"),
        LookaheadCommand::Show
    );
    assert_eq!(
        command("scene lookahead pause").expect("parses"),
        LookaheadCommand::Change(LookaheadRequest::Pause)
    );
    assert_eq!(
        command("scene lookahead resume").expect("parses"),
        LookaheadCommand::Change(LookaheadRequest::Resume)
    );
    assert_eq!(
        command("scene lookahead clear").expect("parses"),
        LookaheadCommand::Change(LookaheadRequest::Clear)
    );
    assert_eq!(
        command("scene lookahead target \"Harbor market\"").expect("parses"),
        LookaheadCommand::Change(LookaheadRequest::Target {
            place: name("Harbor market"),
            kind: Expectation::AuthoredBeat,
            likelihood_permille: None,
            fail: None,
            slow: None,
        })
    );
    assert_eq!(
        command(
            "scene lookahead target quay kind=exit_hint likelihood=700 fail=describe \
             slow=background:12"
        )
        .expect("parses"),
        LookaheadCommand::Change(LookaheadRequest::Target {
            place: name("quay"),
            kind: Expectation::ExitHint,
            likelihood_permille: Some(700),
            fail: Some(DevStage::Describe),
            slow: Some(SlowStage {
                stage: DevStage::Background,
                seconds: 12,
            }),
        })
    );
}

#[test]
fn set_takes_a_setting_and_a_value() {
    assert_eq!(
        command("scene lookahead set depth 2").expect("parses"),
        LookaheadCommand::Change(LookaheadRequest::Set {
            setting: LookaheadSettingName::Depth,
            value: 2,
        })
    );
    assert_eq!(
        command("scene lookahead set enabled off").expect("parses"),
        LookaheadCommand::Change(LookaheadRequest::Set {
            setting: LookaheadSettingName::Enabled,
            value: 0,
        })
    );
    for name in LookaheadSettingName::ALL {
        let value = if name == LookaheadSettingName::Enabled {
            "on"
        } else {
            "7"
        };
        assert!(
            command(&format!("scene lookahead set {} {value}", name.key())).is_ok(),
            "{}",
            name.key()
        );
    }
    assert!(matches!(
        command("scene lookahead set speed 2"),
        Err(CommandError::BadChoice { .. })
    ));
    assert!(matches!(
        command("scene lookahead set depth many"),
        Err(CommandError::BadCount { .. })
    ));
    assert!(matches!(
        command("scene lookahead set enabled 2"),
        Err(CommandError::BadChoice { .. })
    ));
    assert!(matches!(
        command("scene lookahead set depth"),
        Err(CommandError::Usage(_))
    ));
}

#[test]
fn a_mistake_gets_the_usage_line_or_names_what_was_wrong() {
    let usage = |line: &str| match command(line) {
        Err(CommandError::Usage(text)) => text,
        other => panic!("'{line}' gave {other:?}"),
    };
    assert_eq!(usage("scene lookahead"), LOOKAHEAD_USAGE);
    assert_eq!(usage("scene lookahead show now"), LOOKAHEAD_USAGE);
    assert_eq!(usage("scene lookahead target"), LOOKAHEAD_USAGE);
    assert_eq!(
        usage("scene lookahead target quay surprise=1"),
        LOOKAHEAD_USAGE
    );
    assert!(matches!(
        command("scene lookahead target quay kind=maybe"),
        Err(CommandError::BadChoice { .. })
    ));
    assert!(matches!(
        command("scene lookahead target quay fail=plate"),
        Err(CommandError::BadChoice { .. })
    ));
    assert!(matches!(
        command("scene lookahead target quay slow=background"),
        Err(CommandError::BadPair(_))
    ));
    assert!(matches!(
        command("scene lookahead target quay likelihood=lots"),
        Err(CommandError::BadCount { .. })
    ));
    assert!(matches!(
        command("scene lookahead target quay likelihood=70000"),
        Err(CommandError::BadCount { .. })
    ));
    assert!(matches!(
        command("scene lookahead target quay fail=describe fail=background"),
        Err(CommandError::DuplicateKey(_))
    ));
}

#[test]
fn help_lists_the_look_ahead_verbs() {
    assert!(crate::command::usage_text().contains(LOOKAHEAD_USAGE));
}

#[tokio::test]
async fn the_look_ahead_runs_from_the_command_line_and_the_next_build_finds_the_scene_ready() {
    let host = start(&STARTER_FILES).await;
    dev(host.port, "scene build \"Harbor market\"").await;

    let targeted = dev(host.port, "scene lookahead target Quay").await;
    assert!(targeted.contains("expected next:"), "{targeted}");
    assert!(
        targeted.contains("scene 2 (Quay): authored_beat, certain"),
        "{targeted}"
    );
    assert!(targeted.contains("LOOKAHEAD started scene=2"), "{targeted}");
    assert!(
        targeted.contains("RESOURCE request purpose=lookahead_describe class=lookahead"),
        "{targeted}"
    );

    dev(host.port, "plates run 5 quiet").await;
    let shown = dev(host.port, "scene lookahead show").await;
    assert!(shown.contains("scene 2 build 1: ready"), "{shown}");
    assert!(shown.contains("built 1"), "{shown}");

    let built = dev(host.port, "scene build Quay").await;
    assert!(built.contains("the look-ahead found it: hit"), "{built}");
    assert!(built.contains("source=lookahead"), "{built}");
    assert!(
        built.contains("LOOKAHEAD taken scene=2 outcome=hit"),
        "{built}"
    );
    let after = dev(host.port, "scene lookahead show").await;
    assert!(after.contains("hit 1"), "{after}");
    assert!(after.contains("book: empty"), "{after}");

    let paused = dev(host.port, "scene lookahead pause").await;
    assert!(paused.contains(": paused,"), "{paused}");
    let cleared = dev(host.port, "scene lookahead clear").await;
    assert!(cleared.contains("expected next: nothing"), "{cleared}");
}

#[tokio::test]
async fn the_route_refuses_a_bad_body_a_foreign_host_and_a_stage_that_is_not_built_ahead() {
    let host = start(&STARTER_FILES).await;
    let bad = raw_exchange(
        host.port,
        &post_request(
            path::LOOKAHEAD,
            r#"{"action":"target","place":"quay","surprise":1}"#,
            "",
        ),
    )
    .await;
    assert!(bad.starts_with("HTTP/1.1 400"), "{bad}");
    assert!(
        matches!(refusal_of(&bad), SceneBuilderError::InvalidBody(_)),
        "{bad}"
    );

    let plate = raw_exchange(
        host.port,
        &post_request(
            path::LOOKAHEAD,
            r#"{"action":"target","place":"quay","fail":"plate"}"#,
            "",
        ),
    )
    .await;
    assert!(plate.starts_with("HTTP/1.1 400"), "{plate}");
    assert_eq!(
        refusal_of(&plate),
        SceneBuilderError::InvalidLookaheadStage {
            stage: DevStage::Plate
        }
    );

    let foreign = raw_exchange(
        host.port,
        &format!(
            "GET {} HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n",
            path::LOOKAHEAD
        ),
    )
    .await;
    assert!(foreign.starts_with("HTTP/1.1 403"), "{foreign}");
}

#[tokio::test]
async fn a_reply_reads_back_as_the_typed_value() {
    let host = start(&STARTER_FILES).await;
    let response = raw_exchange(
        host.port,
        &post_request(path::LOOKAHEAD, r#"{"action":"pause"}"#, ""),
    )
    .await;
    let body = response.split("\r\n\r\n").nth(1).expect("a body");
    let reply: SceneReply<LookaheadReply> = serde_json::from_str(body).expect("a typed reply");
    let SceneReply::Done { value } = reply else {
        panic!("pause was refused: {body}");
    };
    assert!(value.report.paused && value.report.enabled);
}

/// The scene builder's refusal of the change `line` makes, sent as the command line sends it.
async fn refused(port: u16, line: &str) -> SceneBuilderError {
    let Ok(LookaheadCommand::Change(request)) = command(line) else {
        panic!("'{line}' is not a change");
    };
    let reply: SceneReply<LookaheadReply> = dev_client::post_json(port, path::LOOKAHEAD, &request)
        .await
        .expect("answers");
    match reply {
        DevReply::Rejected { error, .. } => error,
        DevReply::Done { .. } => panic!("'{line}' was not refused"),
    }
}

#[tokio::test]
async fn the_settings_are_set_through_the_route_and_change_what_the_worker_does() {
    let host = start(&STARTER_FILES).await;
    dev(host.port, "scene build \"Harbor market\"").await;

    let depth = dev(host.port, "scene lookahead set depth 2").await;
    assert!(depth.contains("depth 2,"), "{depth}");
    assert!(
        depth.contains("LOOKAHEAD settings enabled=true depth=2"),
        "the change is one audit line: {depth}"
    );
    let shown = dev(host.port, "scene lookahead show").await;
    assert!(shown.contains("depth 2,"), "{shown}");
    let wrong = refused(host.port, "scene lookahead set depth 0").await;
    assert_eq!(
        wrong,
        SceneBuilderError::InvalidSetting {
            setting: LookaheadSettingName::Depth,
            value: 0
        }
    );
    assert!(wrong.to_string().contains("lookahead_depth"), "{wrong}");
    let unchanged = dev(host.port, "scene lookahead show").await;
    assert!(unchanged.contains("depth 2,"), "{unchanged}");

    let off = dev(host.port, "scene lookahead set enabled off").await;
    assert!(off.contains(": off,"), "{off}");
    let idle = dev(host.port, "scene lookahead target Quay").await;
    assert!(
        !idle.contains("LOOKAHEAD started"),
        "a disabled worker starts nothing: {idle}"
    );
    let on = dev(host.port, "scene lookahead set enabled on").await;
    assert!(on.contains("LOOKAHEAD started scene=2"), "{on}");
    let wrong = refused(host.port, "scene lookahead set book_age_s 2000000").await;
    assert_eq!(
        wrong,
        SceneBuilderError::InvalidSetting {
            setting: LookaheadSettingName::BookAgeS,
            value: 2_000_000
        }
    );

    dev(host.port, "scene lookahead clear").await;
    dev(host.port, "scene lookahead set deadline_s 1").await;
    dev(host.port, "scene lookahead target Quay slow=background:90").await;
    dev(host.port, "plates run 3 quiet").await;
    let late = dev(host.port, "scene lookahead show").await;
    assert!(late.contains("a build is cancelled after 1 s"), "{late}");
    assert!(late.contains("failed (deadline timed_out)"), "{late}");
}
