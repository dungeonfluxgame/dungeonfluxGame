//! One whole check on a virtual clock: the order of the call, the roll, the card and the result,
//! and the times each step happens at.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde_json::Value;

use super::fixtures::{
    Table, VirtualClock, Waited, athletics_answer, dice_showing, judge_request, line_answer,
    routes_over, routes_speaking, table, toned, trivial_answer, with,
};
use super::flow::run_check;
use super::limits::{HEARD_OUT_BASE_MS, RESULT_LEAD_MS};
use super::request::{
    CheckError, CheckRouteError, CheckRun, CheckRunRequest, Initiator, LineVoice,
};
use crate::cast::routes::line_rest_ms;
use crate::persona::request::PersonaError;
use crate::speech::fixtures::FakePort;

const BEFORE: &str = "The rock is cold under your hands.";
const AFTER: &str = "The ledge holds, and so do you.";
const CALLED_NUMBERS: &str = "Athletics, Strength. Difficulty fifteen. Roll it.";
const RESULT_NUMBERS: &str = "Fourteen on the die, plus three for Strength, plus two for \
                              proficiency. Nineteen against fifteen. A success.";

/// The scripted answers of a run that calls a roll: the judge's, then one for each of the two
/// lines, which either may take, since the lines are worded together.
fn answers() -> Vec<Value> {
    std::iter::once(athletics_answer())
        .chain(std::iter::repeat_n(line_answer(BEFORE, AFTER), 2))
        .collect()
}

fn request(action: &str) -> CheckRunRequest {
    CheckRunRequest {
        judge: judge_request(Initiator::Player, Some(action)),
        speak: true,
        inspiration: None,
        told: None,
        dc: None,
        tool: None,
    }
}

fn rest(line: &str) -> u64 {
    line_rest_ms(HEARD_OUT_BASE_MS, line.chars().count())
}

fn kinds_of(table: &Table) -> Vec<String> {
    table
        .lines_starting_with("CHECK ")
        .iter()
        .filter_map(|line| line.split_whitespace().nth(1).map(str::to_owned))
        .collect()
}

async fn run(table: &Table, faces: &[u64], request: &CheckRunRequest) -> (CheckRun, VirtualClock) {
    let routes = routes_over(table, dice_showing(faces));
    let clock = VirtualClock::over(table.app());
    let run = run_check(&routes, &clock, request)
        .await
        .expect("the check runs");
    (run, clock)
}

fn card_is_up(table: &Table) -> bool {
    table
        .app()
        .playground()
        .snapshot()
        .scene
        .roll
        .set_value()
        .is_some()
}

#[tokio::test]
async fn a_check_is_called_rolled_shown_read_and_cleared_in_that_order_at_these_times() {
    let table = table(answers()).await;
    let (run, clock) = run(&table, &[14], &request("I set my hands to the rock.")).await;
    let rolled = run.rolled.as_ref().expect("a roll was called");

    let called_line = format!("{BEFORE} {CALLED_NUMBERS}");
    let result_line = format!("{RESULT_NUMBERS} {AFTER}");
    assert_eq!(rolled.called_line, called_line);
    assert_eq!(rolled.result_line, result_line);

    let shown_ms = rest(&called_line);
    let result_start_ms = shown_ms + RESULT_LEAD_MS;
    let result_end_ms = result_start_ms + rest(&result_line);
    let min_hold_ms = 600 + rest(&result_line) + 2_000;
    let cleared_ms = result_start_ms + min_hold_ms + df_playground::limits::ROLL_EXIT_MS;
    let times = &rolled.times;
    assert_eq!(
        times.drawn_ms, 0,
        "the dice are drawn before the call is spoken"
    );
    assert_eq!(times.called_ms, 0);
    assert_eq!(
        times.shown_ms, shown_ms,
        "the card waits for the call to be heard out"
    );
    assert_eq!(
        times.result_start_ms, result_start_ms,
        "the result waits for the sum"
    );
    assert_eq!(times.result_end_ms, result_end_ms);
    assert_eq!(times.min_hold_ms, min_hold_ms);
    assert_eq!(times.cleared_ms, cleared_ms);
    assert_eq!(
        times.hold_ms,
        min_hold_ms + df_playground::limits::ROLL_EXIT_MS
    );
    assert!(
        times.cleared_ms - times.result_end_ms >= 2_000,
        "the card stays two seconds past the end of the result line"
    );
    assert!(
        times.cleared_ms - (times.shown_ms + RESULT_LEAD_MS) >= 6_000,
        "and never under six seconds"
    );

    assert_eq!(
        kinds_of(&table),
        [
            "called",
            "read_len",
            "read_len",
            "rolled",
            "shown",
            "result_read",
            "cleared"
        ]
    );
    let lines = table.lines_starting_with("CHECK ");
    assert_eq!(
        lines[0],
        "CHECK called at_ms=0 kind=ability_check skill=athletics dc=15 mode=normal grounds=none \
         voice=text_only"
    );
    let tenths = |line: &str| line.chars().count() * 10 / 14;
    assert_eq!(
        lines[1],
        format!(
            "CHECK read_len moment=check_called chars={} est_s={}.{}",
            called_line.chars().count(),
            tenths(&called_line) / 10,
            tenths(&called_line) % 10
        )
    );
    assert_eq!(
        lines[2],
        format!(
            "CHECK read_len moment=check_result chars={} est_s={}.{}",
            result_line.chars().count(),
            tenths(&result_line) / 10,
            tenths(&result_line) % 10
        )
    );
    assert_eq!(
        lines[3],
        format!(
            "CHECK rolled at_ms={shown_ms} drawn_ms=0 dice=1 total=19 outcome=success natural=none"
        )
    );
    assert!(
        lines[4].starts_with(&format!("CHECK shown at_ms={shown_ms} id=check-athletics-")),
        "{}",
        lines[4]
    );
    assert!(
        lines[4].ends_with(&format!("min_hold_ms={min_hold_ms}")),
        "{}",
        lines[4]
    );
    assert_eq!(
        lines[5],
        format!(
            "CHECK result_read start_ms={result_start_ms} end_ms={result_end_ms} voice=text_only"
        )
    );
    assert_eq!(
        lines[6],
        format!(
            "CHECK cleared at_ms={cleared_ms} hold_ms={}",
            min_hold_ms + df_playground::limits::ROLL_EXIT_MS
        )
    );

    assert_eq!(
        clock.waits(),
        [
            Waited {
                until_ms: shown_ms,
                card_up: false,
                narration: Some(called_line.clone())
            },
            Waited {
                until_ms: result_start_ms,
                card_up: true,
                narration: Some(called_line)
            },
            Waited {
                until_ms: result_end_ms,
                card_up: true,
                narration: Some(result_line)
            },
            Waited {
                until_ms: cleared_ms,
                card_up: true,
                narration: Some(rolled.result_line.clone())
            },
        ],
        "the call is on screen before the card, the card is up while the result is read and held"
    );
    assert!(!card_is_up(&table), "the card is cleared at the end");
}

#[tokio::test]
async fn the_card_shows_the_servers_roll_and_the_dice_were_drawn_once_from_the_port() {
    let table = table(answers()).await;
    let dice = dice_showing(&[14]);
    let routes = routes_over(&table, Arc::clone(&dice));
    let clock = VirtualClock::over(table.app());
    let run = run_check(&routes, &clock, &request("I climb."))
        .await
        .expect("the check runs");
    let view = run.rolled.expect("a roll was called").view;
    assert_eq!(view.title, "Athletics (Strength)");
    assert_eq!(
        (view.dice[0].sides, view.dice[0].face, view.total),
        (20, 14, 19)
    );
    assert_eq!(
        view.outcome,
        Some(df_playground::fixture::RollOutcome::Success)
    );
    let drawn = dice.records();
    assert_eq!(drawn.len(), 1, "one d20 was drawn");
    assert_eq!(
        (drawn[0].draw.sides().get(), drawn[0].draw.value()),
        (20, 14)
    );
    assert!(
        table.lines_starting_with("RULES").is_empty()
            || table
                .lines_starting_with("RULES")
                .iter()
                .all(|line| line.contains("rolled")),
        "any rules line is the roll's own"
    );
}

#[tokio::test]
async fn neither_line_asks_the_storyteller_with_a_number() {
    let table = table(answers()).await;
    run(&table, &[14], &request("I climb.")).await;
    assert_eq!(table.calls.load(Ordering::SeqCst), 3);
    let asked = table.asked.lock().unwrap().clone();
    let flourish_asks: Vec<_> = asked
        .iter()
        .filter(|ask| ask.output_name == "check_called" || ask.output_name == "check_result")
        .collect();
    assert_eq!(flourish_asks.len(), 2);
    for ask in flourish_asks {
        let mut facts = ask.facts.clone();
        // The room for the flourish is a count of characters, not a number of the roll.
        facts
            .as_object_mut()
            .expect("facts are an object")
            .remove("room_chars");
        assert!(
            !facts
                .to_string()
                .chars()
                .any(|letter| letter.is_ascii_digit()),
            "{}",
            ask.facts
        );
    }
}

#[tokio::test]
async fn a_trivial_action_calls_no_roll_says_nothing_and_shows_no_card() {
    let table = table(vec![trivial_answer()]).await;
    let (run, clock) = run(&table, &[], &request("I step through the open door.")).await;
    assert_eq!(run.rolled, None);
    assert_eq!(table.calls.load(Ordering::SeqCst), 1);
    assert_eq!(clock.waits(), []);
    assert_eq!(
        table.lines_starting_with("CHECK "),
        ["CHECK skipped character=gauntlet_warrior reason=trivial_no_check"]
    );
    assert!(!card_is_up(&table));
    assert!(table.lines_starting_with("PERSONA narrated").is_empty());
}

#[tokio::test]
async fn heroic_inspiration_is_spent_on_the_named_die_and_the_line_says_so() {
    let table = table(answers()).await;
    let mut asked = request("I climb.");
    asked.inspiration = Some(0);
    let (run, _) = run(&table, &[6, 14], &asked).await;
    let rolled = run.rolled.expect("a roll was called");
    assert_eq!(
        rolled.view.inspiration_reroll,
        Some(df_playground::fixture::InspirationReroll { index: 0, was: 6 })
    );
    assert!(
        rolled
            .result_line
            .contains("Heroic Inspiration rerolled a six into a fourteen."),
        "{}",
        rolled.result_line
    );
}

#[tokio::test]
async fn with_tts_off_each_line_is_shown_as_text_only() {
    let table = table(answers()).await;
    let (run, _) = run(&table, &[14], &request("I climb.")).await;
    let rolled = run.rolled.expect("a roll was called");
    assert_eq!(
        (rolled.called_voice, rolled.result_voice),
        (LineVoice::TextOnly, LineVoice::TextOnly)
    );
    let narrated = table.lines_starting_with("PERSONA narrated");
    assert_eq!(narrated.len(), 2);
    assert!(
        narrated.iter().all(|line| line.contains("voiced=false")),
        "{narrated:?}"
    );
}

#[tokio::test]
async fn with_tts_on_and_a_failing_voice_the_lines_are_shown_and_the_run_goes_on() {
    let table = table(answers()).await;
    table.running.switch_speech_on();
    let port = Arc::new(FakePort::unconfigured());
    let routes = routes_speaking(&table, dice_showing(&[14]), &port);
    let clock = VirtualClock::over(table.app());
    let run = run_check(&routes, &clock, &request("I climb."))
        .await
        .expect("a voice that fails never stops the run");
    let rolled = run.rolled.expect("a roll was called");
    assert_eq!(
        (rolled.called_voice, rolled.result_voice),
        (LineVoice::Failed, LineVoice::Failed)
    );
    assert!(!table.lines_starting_with("SPEECH line_unvoiced").is_empty());
    assert_eq!(
        rolled.times.cleared_ms,
        rolled.times.hold_ms + rolled.times.shown_ms + RESULT_LEAD_MS
    );
}

#[tokio::test]
async fn a_character_with_no_persona_is_refused_before_the_dice_show_anything() {
    let table = table(answers()).await;
    std::fs::remove_file(
        table
            .running
            .playground_path("assets/personas/gauntlet_warrior.persona.json"),
    )
    .expect("removes the persona");
    let routes = routes_over(&table, dice_showing(&[14]));
    let clock = VirtualClock::over(table.app());
    let error = run_check(&routes, &clock, &request("I climb."))
        .await
        .expect_err("no persona, no names to keep out of the line");
    assert_eq!(
        error,
        CheckRouteError::BadRequest {
            cause: CheckError::Persona(Box::new(PersonaError::UnknownPersona {
                id: "gauntlet_warrior".to_owned()
            }))
        }
    );
    assert!(table.lines_starting_with("CHECK ").is_empty());
    assert!(!card_is_up(&table));
}

#[tokio::test]
async fn dice_that_cannot_be_drawn_stop_the_run_before_anything_is_said() {
    let table = table(answers()).await;
    let routes = routes_over(&table, dice_showing(&[]));
    let clock = VirtualClock::over(table.app());
    let error = run_check(&routes, &clock, &request("I climb."))
        .await
        .expect_err("the port has no dice to give");
    assert!(
        matches!(
            error,
            CheckRouteError::BadRequest {
                cause: CheckError::Rolling(_)
            }
        ),
        "{error:?}"
    );
    assert!(table.lines_starting_with("CHECK ").is_empty());
    assert!(table.lines_starting_with("PERSONA narrated").is_empty());
}

#[tokio::test]
async fn a_run_prints_the_judgement_the_two_lines_the_roll_and_the_times() {
    let table = table(answers()).await;
    let (run, _) = run(&table, &[14], &request("I climb.")).await;
    let printed = super::cli::format_run("gauntlet_warrior", &run);
    let lines: Vec<&str> = printed.lines().collect();
    assert_eq!(lines.len(), 7, "{printed}");
    assert!(lines[0].starts_with("gauntlet_warrior check: required=true initiator=player"));
    assert_eq!(
        lines[1],
        "  call: kind=ability_check ability=strength skill=athletics dc=15 mode=normal \
         grounds=none uses=-"
    );
    assert_eq!(lines[2], "  designed: kind=ability_check match=true");
    assert_eq!(
        lines[3],
        format!("  called (text_only): {BEFORE} {CALLED_NUMBERS}")
    );
    assert_eq!(
        lines[4],
        format!("  result (text_only): {RESULT_NUMBERS} {AFTER}")
    );
    assert_eq!(
        lines[5],
        "  roll: Athletics (Strength) kind=skill_check total=19 target=DC 15 outcome=success \
         natural=none dice=d20=14"
    );
    assert!(
        lines[6].starts_with("  times: drawn_ms=0 called_ms=0 shown_ms="),
        "{}",
        lines[6]
    );
}

#[tokio::test]
async fn the_next_run_is_told_the_flourishes_the_last_one_said() {
    let mut script = answers();
    script.extend(answers());
    let table = table(script).await;
    let routes = routes_over(&table, dice_showing(&[14, 14]));
    for _ in 0..2 {
        let clock = VirtualClock::over(table.app());
        run_check(&routes, &clock, &request("I climb."))
            .await
            .expect("the check runs");
    }
    let called = table.facts_under("check_called");
    let result = table.facts_under("check_result");
    assert_eq!(called[0]["said_before"], serde_json::json!([]));
    assert_eq!(
        result[0]["said_before"],
        serde_json::json!([BEFORE]),
        "the result is told the call of its own roll"
    );
    assert_eq!(called[1]["said_before"], serde_json::json!([BEFORE, AFTER]));
    assert_eq!(
        result[1]["said_before"],
        serde_json::json!([BEFORE, AFTER, BEFORE])
    );
}

#[tokio::test]
async fn the_result_is_worded_after_the_call_has_been_worded() {
    let table = table(answers()).await;
    run(&table, &[14], &request("I climb.")).await;
    let order: Vec<String> = table
        .asked
        .lock()
        .unwrap()
        .iter()
        .map(|ask| ask.output_name.clone())
        .collect();
    assert_eq!(order, ["check", "check_called", "check_result"]);
}

#[tokio::test]
async fn what_the_runner_just_said_aloud_reaches_the_call_so_it_is_not_restated() {
    let table = table(answers()).await;
    let mut asked = request("I climb.");
    asked.told = Some("A rope bridge sways over a gorge.".to_owned());
    run(&table, &[14], &asked).await;
    let scene = &table.facts_under("check_called")[0]["scene"];
    assert_eq!(
        scene["already_told_aloud"],
        "A rope bridge sways over a gorge."
    );
    let plain = super::fixtures::table(answers()).await;
    run(&plain, &[14], &request("I climb.")).await;
    assert_eq!(
        plain.facts_under("check_called")[0]["scene"]["already_told_aloud"],
        serde_json::Value::Null
    );
}

#[tokio::test]
async fn the_host_remembers_the_last_sixteen_flourishes_and_forgets_the_oldest() {
    let table = table(Vec::new()).await;
    let routes = routes_over(&table, dice_showing(&[]));
    for number in 0..18 {
        routes.remember(format!("Flourish {number}."));
    }
    routes.remember(String::new());
    let kept = routes.said_before();
    assert_eq!(kept.len(), 16);
    assert_eq!(kept[0], "Flourish 2.");
    assert_eq!(kept[15], "Flourish 17.");
}

#[tokio::test]
async fn the_call_is_worded_from_facts_that_do_not_depend_on_the_dice() {
    let mut told = Vec::new();
    for faces in [[2], [19]] {
        let table = table(answers()).await;
        run(&table, &faces, &request("I climb.")).await;
        told.push(table.facts_under("check_called").remove(0));
    }
    assert_eq!(told[0], told[1], "the same call whatever the dice show");
    let facts = &told[0];
    for hidden in ["outcome", "natural", "how_close"] {
        assert_eq!(facts[hidden], serde_json::Value::Null, "{hidden}");
    }
    let tones = facts["allowed_tones"].as_array().expect("a list");
    assert!(tones.iter().all(|tone| tone != "dread"), "{tones:?}");
}

/// The scripted answers of a longsword attack that is called: the judge's, then the call's, the
/// result's in `result_tone` and the damage's.
fn attack_answers(result_tone: &str) -> Vec<Value> {
    let attack = with(
        athletics_answer(),
        serde_json::json!({"kind": "attack_roll", "skill": null, "ability": null,
                           "uses": "longsword", "attack_mode": "melee", "dc_band": null,
                           "target_creature": "goblin-warrior"}),
    );
    vec![
        attack,
        line_answer(BEFORE, AFTER),
        toned(BEFORE, AFTER, result_tone),
        toned("The blade bites deep.", "It staggers back.", "neutral"),
    ]
}

#[tokio::test]
async fn an_attack_that_hits_rolls_its_weapons_damage_at_once_and_reads_it_after_the_attack() {
    let table = table(attack_answers("wry")).await;
    let (run, _clock) = run(&table, &[16, 6], &request("I swing at the brigand.")).await;
    let rolled = run.rolled.expect("the attack was called");
    let damage = rolled.damage.expect("a hit deals damage");
    assert_eq!(rolled.view.total, 21, "16, plus three, plus two");
    assert_eq!(
        damage.view.total, 9,
        "the longsword's d8 shows 6, plus three"
    );
    assert!(!damage.critical);
    assert_eq!(
        damage.line,
        "Six on the eight-sided die, plus three for Strength. Nine damage. It staggers back."
    );
    let checks = kinds_of(&table);
    let cleared = checks.iter().position(|kind| kind == "cleared").unwrap();
    let dealt = checks.iter().position(|kind| kind == "damage").unwrap();
    assert!(
        cleared < dealt,
        "the damage follows the attack's card: {checks:?}"
    );
    assert!(
        table.lines_starting_with("CHECK damage")[0].contains(" dice=6 total=9 crit=no"),
        "{:?}",
        table.lines_starting_with("CHECK damage")
    );
    assert!(!card_is_up(&table), "the damage card is cleared too");
}

#[tokio::test]
async fn a_critical_hit_rolls_the_damage_dice_twice() {
    let table = table(attack_answers("awe")).await;
    let (run, _clock) = run(&table, &[20, 5, 7], &request("I swing at the brigand.")).await;
    let damage = run
        .rolled
        .and_then(|rolled| rolled.damage)
        .expect("a critical hit deals damage");
    assert!(damage.critical);
    assert_eq!(damage.view.total, 15, "two d8 showing 5 and 7, plus three");
    assert!(table.lines_starting_with("CHECK damage")[0].contains(" dice=5+7 total=15 crit=yes"));
}

#[tokio::test]
async fn an_attack_that_misses_deals_no_damage() {
    let table = table(attack_answers("rue")).await;
    let (run, _clock) = run(&table, &[2], &request("I swing at the brigand.")).await;
    assert_eq!(run.rolled.expect("the attack was called").damage, None);
    assert!(table.lines_starting_with("CHECK damage").is_empty());
}

#[tokio::test]
async fn archery_adds_two_to_a_ranged_attack_and_great_weapon_fighting_lifts_low_damage_dice() {
    use df_rules::roll::AttackStyle;

    // Archery with the longbow: 10, plus one for Dexterity, plus two for proficiency, plus two.
    let mut answers = attack_answers("wry");
    answers[0] = with(
        answers[0].clone(),
        serde_json::json!({"uses": "longbow", "ability": "dexterity", "attack_mode": "ranged"}),
    );
    let range = table(answers).await;
    let mut archer = request("I loose an arrow at the brigand.");
    archer.judge.sheet.attacks[1].style = Some(AttackStyle::Archery);
    let (shot, _clock) = run(&range, &[10, 4], &archer).await;
    let rolled = shot.rolled.expect("the attack was called");
    assert_eq!(rolled.view.total, 15, "{:?}", rolled.view.modifiers);
    assert!(
        rolled
            .view
            .modifiers
            .iter()
            .any(|modifier| modifier.value == 2)
    );
    assert_eq!(
        rolled.damage.expect("a hit").view.total,
        5,
        "no bonus on damage"
    );

    // Great Weapon Fighting with the longsword: the d8's 1 counts as a 3, plus three.
    let yard = table(attack_answers("wry")).await;
    let mut fighter = request("I swing at the brigand.");
    fighter.judge.sheet.attacks[0].style = Some(AttackStyle::GreatWeaponFighting);
    let (swing, _clock) = run(&yard, &[16, 1], &fighter).await;
    let rolled = swing.rolled.expect("the attack was called");
    assert_eq!(rolled.view.total, 21, "no style on the attack roll");
    assert_eq!(rolled.damage.expect("a hit").view.total, 6);
}

/// A narrator's request for the authored test `intent`, at the band `dc`.
fn authored(
    intent: super::request::CheckTest,
    dc: Option<super::request::DcBand>,
) -> CheckRunRequest {
    let mut judge = judge_request(Initiator::Narrator, None);
    judge.intent = Some(intent);
    CheckRunRequest {
        judge,
        speak: true,
        inspiration: None,
        told: Some("We're on guild business. Surely the guild's work crosses free?".to_owned()),
        dc,
        tool: None,
    }
}

/// The judge's answer that called no roll, for "no stakes".
fn no_roll() -> super::request::CheckJudged {
    super::request::CheckJudged {
        verdict: super::request::CheckVerdict {
            feasibility: super::request::Feasibility::Trivial,
            initiator: Initiator::Narrator,
            reason: super::request::CheckReason::NoStakes,
            call: None,
        },
        retried: 0,
        duration_ms: 5,
        designed: None,
    }
}

fn test_of(
    kind: super::request::CheckKind,
    skill: Option<df_rules::roll::Skill>,
) -> super::request::CheckTest {
    super::request::CheckTest {
        kind,
        ability: None,
        skill,
    }
}

#[test]
fn a_scripted_check_the_judge_finds_no_stakes_for_is_called_by_the_dungeon_master() {
    use df_rules::roll::{Ability, RollMode, Skill};

    use super::request::{CheckKind, CheckReason, DcBand, ModeGround};
    let request = authored(
        test_of(CheckKind::AbilityCheck, Some(Skill::Persuasion)),
        Some(DcBand::Easy),
    );
    let called = super::flow::dm_called(&no_roll(), &request).expect("the scenario set stakes");
    assert_eq!(called.verdict.reason, CheckReason::NarratorObstacle);
    let call = called.verdict.call.expect("a roll");
    assert_eq!(call.kind, CheckKind::AbilityCheck);
    assert_eq!(call.skill, Some(Skill::Persuasion));
    assert_eq!(call.ability, Some(Ability::Charisma));
    assert_eq!(call.dc_band, Some(DcBand::Easy));
    assert_eq!(
        (call.mode, call.grounds),
        (RollMode::Normal, ModeGround::None)
    );
}

#[test]
fn the_dungeon_masters_stealth_call_keeps_the_armours_disadvantage() {
    use df_rules::roll::{RollMode, Skill};

    use super::request::{CheckKind, DcBand, ModeGround};
    // The fixture's warrior wears chain mail, which hinders Stealth (SRD 5.2.1 p. 92).
    let request = authored(
        test_of(CheckKind::AbilityCheck, Some(Skill::Stealth)),
        Some(DcBand::Medium),
    );
    let call = super::flow::dm_called(&no_roll(), &request)
        .and_then(|called| called.verdict.call)
        .expect("a roll");
    assert_eq!(
        (call.mode, call.grounds),
        (RollMode::Disadvantage, ModeGround::ArmorPenalty)
    );
}

#[test]
fn the_dungeon_master_calls_nothing_unauthored_or_already_called() {
    use df_rules::roll::Skill;

    use super::request::{CheckKind, DcBand};
    let persuasion = test_of(CheckKind::AbilityCheck, Some(Skill::Persuasion));
    // No difficulty set: the judge's word stands.
    assert!(super::flow::dm_called(&no_roll(), &authored(persuasion.clone(), None)).is_none());
    // A tool check with no tool named is never made up.
    let tool = test_of(CheckKind::ToolCheck, None);
    assert!(super::flow::dm_called(&no_roll(), &authored(tool, Some(DcBand::Medium))).is_none());
    // The judge called a roll: it stands.
    let mut rolled = no_roll();
    rolled.verdict.call = super::flow::dm_called(
        &no_roll(),
        &authored(persuasion.clone(), Some(DcBand::Easy)),
    )
    .and_then(|called| called.verdict.call);
    assert!(super::flow::dm_called(&rolled, &authored(persuasion, Some(DcBand::Hard))).is_none());
}

#[test]
fn the_dungeon_master_calls_the_lock_with_the_tool_the_scenario_names() {
    use df_rules::roll::{Ability, RollMode, Skill};

    use super::request::{CheckKind, CheckTest, DcBand, ModeGround};
    let lock = CheckTest {
        kind: CheckKind::ToolCheck,
        ability: Some(Ability::Dexterity),
        skill: Some(Skill::SleightOfHand),
    };
    let mut request = authored(lock, Some(DcBand::Medium));
    request.tool = Some("thieves_tools".to_owned());
    request.judge.sheet.tool_proficiencies = vec!["thieves_tools".to_owned()];
    request
        .judge
        .sheet
        .skill_proficiencies
        .push(Skill::SleightOfHand);
    let call = super::flow::dm_called(&no_roll(), &request)
        .and_then(|called| called.verdict.call)
        .expect("the lock is called");
    assert_eq!(call.kind, CheckKind::ToolCheck);
    assert_eq!(call.uses.as_deref(), Some("thieves_tools"));
    assert_eq!(call.ability, Some(Ability::Dexterity));
    assert_eq!(call.dc_band, Some(DcBand::Medium));
    // Proficient with the tool and the skill used with it: Advantage (SRD 5.2.1 p. 93).
    assert_eq!(
        (call.mode, call.grounds),
        (RollMode::Advantage, ModeGround::ToolAndSkill)
    );
    // A tool that is no catalog tool is never called.
    request.tool = Some("lockpick_of_doom".to_owned());
    assert!(super::flow::dm_called(&no_roll(), &request).is_none());
}

#[test]
fn dm_called_never_overrides_impossible_or_socially_unwilling_verdicts() {
    use df_rules::roll::Skill;

    use super::request::{CheckKind, CheckReason, DcBand, Feasibility};

    let request = authored(
        test_of(CheckKind::AbilityCheck, Some(Skill::Persuasion)),
        Some(DcBand::Medium),
    );
    for (reason, feasibility) in [
        (
            CheckReason::ImpossibleNoCheck,
            Feasibility::PhysicallyImpossible,
        ),
        (
            CheckReason::PhysicallyImpossible,
            Feasibility::PhysicallyImpossible,
        ),
        (
            CheckReason::SociallyUnwilling,
            Feasibility::SociallyUnwilling,
        ),
        (CheckReason::AlreadyChecked, Feasibility::Trivial),
    ] {
        let mut judged = no_roll();
        judged.verdict.reason = reason;
        judged.verdict.feasibility = feasibility;
        assert!(
            super::flow::dm_called(&judged, &request).is_none(),
            "dm_called must never override {reason:?}"
        );
    }
}

#[test]
fn social_influence_wires_unwilling_auto_fail_hesitant_int_dc_and_24h_lockout() {
    use df_rules::influence::{Attitude, InfluenceOutcome, NoRollCause};
    use df_rules::roll::{Ability, RollMode, Skill};

    use super::flow::{
        INFLUENCE_LOCKOUT_SECS, InfluenceLockouts, SocialInfluenceContext, resolve_social_influence,
    };
    use super::request::{
        CheckCall, CheckKind, CheckReason, CheckVerdict, DcBand, Feasibility, ModeGround,
    };

    let sheet = super::fixtures::sheet();
    let mut lockouts = InfluenceLockouts::default();

    // Nat-20 persuading a hostile king to abdicate is classified SociallyUnwilling -> auto-fail
    // with zero dice rolled.
    let unwilling_verdict = CheckVerdict {
        feasibility: Feasibility::SociallyUnwilling,
        initiator: Initiator::Player,
        reason: CheckReason::SociallyUnwilling,
        call: None,
    };
    let unwilling = resolve_social_influence(
        &unwilling_verdict,
        &sheet,
        &SocialInfluenceContext {
            character: "hero-1",
            target_id: "hostile_king",
            topic: "abdicate_throne",
            attitude: Attitude::Hostile,
            target_intelligence: 16,
            now_game_secs: 1_000,
            extra_sources: &[],
        },
        &mut lockouts,
        &[20],
    )
    .expect("unwilling resolves without rolling");
    assert_eq!(
        unwilling.outcome,
        InfluenceOutcome::NoRoll(NoRollCause::Unwilling)
    );
    assert!(unwilling.faces.is_empty());

    // SociallyHesitant against an INT 18 hostile NPC uses DC = max(15, 18) = 18 with Disadvantage
    // (lowest of two d20s).
    let hesitant_verdict = CheckVerdict {
        feasibility: Feasibility::SociallyHesitant,
        initiator: Initiator::Player,
        reason: CheckReason::SociallyHesitant,
        call: Some(CheckCall {
            kind: CheckKind::AbilityCheck,
            ability: Some(Ability::Charisma),
            skill: Some(Skill::Persuasion),
            dc_band: Some(DcBand::Hard),
            mode: RollMode::Normal,
            grounds: ModeGround::None,
            feature_id: None,
            uses: None,
            attack_mode: None,
            target_ac: None,
        }),
    };
    let context = SocialInfluenceContext {
        character: "hero-1",
        target_id: "archmage_guard",
        topic: "open_vault",
        attitude: Attitude::Hostile,
        target_intelligence: 18,
        now_game_secs: 5_000,
        extra_sources: &[],
    };
    let failed =
        resolve_social_influence(&hesitant_verdict, &sheet, &context, &mut lockouts, &[19, 4])
            .expect("hesitant resolves through df_rules::influence::resolve");
    assert_eq!(failed.difficulty_class, 18);
    assert_eq!(failed.counted, Some(4), "Hostile imposes Disadvantage");
    assert_eq!(failed.outcome, InfluenceOutcome::Failure);
    assert_eq!(failed.retry_same_request_hours, Some(24));

    // Retrying the same request 1 hour later is locked out for 23 remaining hours.
    let retry_too_soon = SocialInfluenceContext {
        now_game_secs: 5_000 + 3_600,
        ..context
    };
    assert_eq!(
        resolve_social_influence(
            &hesitant_verdict,
            &sheet,
            &retry_too_soon,
            &mut lockouts,
            &[20, 20]
        ),
        Err(CheckError::InfluenceLockedOut {
            target: "archmage_guard".to_owned(),
            remaining_secs: INFLUENCE_LOCKOUT_SECS - 3_600,
        })
    );

    // After 24 in-game hours have elapsed, a retry is permitted.
    let retry_after_24h = SocialInfluenceContext {
        now_game_secs: 5_000 + INFLUENCE_LOCKOUT_SECS,
        ..context
    };
    let retried = resolve_social_influence(
        &hesitant_verdict,
        &sheet,
        &retry_after_24h,
        &mut lockouts,
        &[20, 20],
    )
    .expect("24h elapsed allows retry");
    assert_eq!(retried.outcome, InfluenceOutcome::Success);
}

#[tokio::test]
async fn exhaustion_level_subtracts_two_per_level_from_d20_checks() {
    use super::request::LiveCheckContext;

    let table = table(answers()).await;
    let mut exhausted = request("I climb the cliff while exhausted.");
    exhausted.judge.live_context = Some(LiveCheckContext {
        exhaustion: 3,
        ..LiveCheckContext::default()
    });
    // Die 14 + STR 3 + Prof 2 - 6 (Exhaustion 3) = 13 against DC 15 -> failure.
    let (run, _clock) = run(&table, &[14], &exhausted).await;
    let rolled = run.rolled.expect("check rolled");
    assert_eq!(rolled.view.total, 13);
}

#[tokio::test]
async fn run_check_routes_social_influence_and_enforces_24h_lockout_on_routes() {
    use super::flow::INFLUENCE_LOCKOUT_SECS;
    use super::request::LiveCheckContext;

    let unwilling_verdict = with(
        trivial_answer(),
        serde_json::json!({
            "feasibility": "socially_unwilling",
            "reason": "socially_unwilling"
        }),
    );
    let hesitant_verdict = with(
        athletics_answer(),
        serde_json::json!({
            "feasibility": "socially_hesitant",
            "reason": "socially_hesitant",
            "ability": "charisma",
            "skill": "persuasion",
            "dc_band": 15
        }),
    );

    // Script: 1) unwilling (no lines), 2) hesitant fail (2 lines), 3) hesitant locked-out
    // (stops before lines), 4) hesitant retry after 24h (2 lines).
    let script = vec![
        unwilling_verdict,
        hesitant_verdict.clone(),
        line_answer(BEFORE, AFTER),
        line_answer(BEFORE, AFTER),
        hesitant_verdict.clone(),
        hesitant_verdict,
        line_answer(BEFORE, AFTER),
        line_answer(BEFORE, AFTER),
    ];
    let table = table(script).await;
    // Dice: [19, 4] for hostile disadvantage fail (kept 4 + CHA -1 = 3 < DC 18);
    // [20, 19] for retry after 24h (kept 19 + CHA -1 = 18 >= DC 18 -> success).
    let routes = routes_over(&table, dice_showing(&[19, 4, 20, 19]));

    let mut req = request("I urge the archmage guard to unlock the vault.");
    req.judge.live_context = Some(LiveCheckContext {
        social_target_id: Some("archmage_guard".to_owned()),
        social_target_attitude: Some("hostile".to_owned()),
        social_target_int: Some(18),
        social_topic: Some("open_vault".to_owned()),
        ..LiveCheckContext::default()
    });

    // 1) SociallyUnwilling auto-fails with zero dice rolled.
    let clock = VirtualClock::over(table.app());
    let unwilling_run = run_check(&routes, &clock, &req)
        .await
        .expect("unwilling resolves without roll");
    assert_eq!(unwilling_run.rolled, None);

    // 2) SociallyHesitant uses DC = max(15, 18) = 18 and Hostile Disadvantage (kept 4).
    let clock = VirtualClock::over(table.app());
    let failed_run = run_check(&routes, &clock, &req)
        .await
        .expect("hesitant resolves");
    let rolled = failed_run.rolled.expect("hesitant rolled");
    assert_eq!(rolled.view.target.as_ref().map(|t| t.value), Some(18));
    assert_eq!(rolled.view.dice.len(), 2, "Hostile imposes Disadvantage");
    assert_eq!(
        rolled.view.outcome,
        Some(df_playground::fixture::RollOutcome::Failure)
    );

    // 3) Immediate retry is rejected with InfluenceLockedOut before any dice are rolled.
    let clock = VirtualClock::over(table.app());
    let locked = run_check(&routes, &clock, &req)
        .await
        .expect_err("locked out for 24h");
    assert!(
        matches!(
            locked,
            CheckRouteError::BadRequest {
                cause: CheckError::InfluenceLockedOut { ref target, remaining_secs }
            } if target == "archmage_guard" && remaining_secs > 0
        ),
        "{locked:?}"
    );

    // 4) Advancing the route game clock by 24h unlocks retry and succeeds against DC 18.
    routes.advance_game_secs(INFLUENCE_LOCKOUT_SECS);
    let clock = VirtualClock::over(table.app());
    let retried = run_check(&routes, &clock, &req)
        .await
        .expect("24h elapsed allows retry");
    let rolled = retried.rolled.expect("retry rolled");
    assert_eq!(
        rolled.view.outcome,
        Some(df_playground::fixture::RollOutcome::Success)
    );
}

#[tokio::test]
async fn run_check_hydrates_live_context_and_non_proficient_armor_disadvantage_for_hero() {
    use df_rules::hero::VitalsChange;
    use df_table::creation::{CreationTable, HeroStart};
    use df_table::identity::SeatId;
    use df_table::machine::{CarryItem, Entry};

    use crate::creation::rules::HeroRules;
    use crate::world::document::WorldDelta;
    use crate::world::inventory::{Inventory, InventoryItem, ItemUse, OwnerKind};

    let table = table(answers()).await;
    let app = table.app();
    let hero_id: u64 = 77;
    let owner = crate::creation::rules::sheet_id(hero_id);

    // Copy the warrior persona under hero-77 with matching id so prepare_wording loads it.
    let persona_src = table
        .running
        .playground_path("assets/personas/gauntlet_warrior.persona.json");
    let persona_dst = table
        .running
        .playground_path(&format!("assets/personas/{owner}.persona.json"));
    let persona_text = std::fs::read_to_string(&persona_src)
        .expect("reads persona")
        .replace("\"gauntlet_warrior\"", &format!("\"{owner}\""));
    std::fs::write(&persona_dst, persona_text).expect("writes hero persona");

    // Build a Wizard (no armor training) in players/creation.json.
    let players_dir = app
        .playground()
        .files()
        .assets()
        .join(crate::seat::PLAYERS_DIRECTORY);
    std::fs::create_dir_all(&players_dir).expect("players dir");
    let seat = SeatId::new(1);
    let mut creation =
        CreationTable::enter(&Entry::carrying(vec![CarryItem::Seat(seat)])).expect("enter");
    creation
        .begin(
            seat,
            HeroStart {
                hero: hero_id,
                name: "Alden".to_owned(),
                species: "dwarf".to_owned(),
                class: "wizard".to_owned(),
                portrait: None,
                public_story: Vec::new(),
            },
            &HeroRules,
        )
        .expect("begin");
    let picks = [
        ("background", "sage"),
        ("background-cantrip-1", "light"),
        ("background-cantrip-2", "mage-hand"),
        ("background-spell", "detect-magic"),
        ("background-casting-ability", "intelligence"),
        ("ability-method", "point-buy"),
        ("strength", "8"),
        ("dexterity", "14"),
        ("constitution", "15"),
        ("intelligence", "15"),
        ("wisdom", "10"),
        ("charisma", "8"),
        ("ability-increase", "one-each"),
        ("class-skill-1", "investigation"),
        ("class-skill-2", "medicine"),
        ("language-1", "dwarvish"),
        ("language-2", "elvish"),
        ("alignment", "neutral-good"),
        ("class-equipment", "a"),
        ("background-equipment", "a"),
        ("cantrip-1", "light"),
        ("cantrip-2", "mage-hand"),
        ("cantrip-3", "prestidigitation"),
        ("spellbook-1", "detect-magic"),
        ("spellbook-2", "comprehend-languages"),
        ("spellbook-3", "identify"),
        ("spellbook-4", "magic-missile"),
        ("spellbook-5", "shield"),
        ("spellbook-6", "sleep"),
        ("prepared-1", "magic-missile"),
        ("prepared-2", "shield"),
        ("prepared-3", "sleep"),
        ("prepared-4", "detect-magic"),
    ];
    for (slot, opt) in picks {
        creation
            .choose(seat, slot, opt, &HeroRules)
            .expect("choose");
    }
    let build = creation.build_of(hero_id).expect("built hero");
    HeroRules::sheet(build.hero.as_ref().expect("hero"), &build.draft).expect("legal wizard build");
    let bytes = serde_json::to_vec(&creation).expect("serialize creation");
    std::fs::write(players_dir.join("creation.json"), bytes).expect("write creation.json");

    // Set Exhaustion 2 in live vitals and put non-proficient chain-mail in the wizard's live bag.
    crate::creation::apply_vitals(app, hero_id, VitalsChange::AddExhaustion { levels: 2 })
        .await
        .expect("exhaustion 2");
    let bag = Inventory::new(
        &owner,
        OwnerKind::Character,
        vec![InventoryItem {
            id: "chain-mail".to_owned(),
            name: "Chain Mail".to_owned(),
            look: "heavy steel mail".to_owned(),
            usage: ItemUse::Kept,
            count: 1,
            price_cp: Some(7_500),
            coin: None,
        }],
    )
    .expect("valid bag");
    app.world_book()
        .commit(WorldDelta::inventories(
            vec![(owner.clone(), None)],
            vec![bag],
        ))
        .expect("commit bag");

    let mut req = request("I climb the cliff.");
    req.judge.character = owner.clone();
    req.judge.sheet.id = owner;
    req.judge.live_context = None;

    // Disadvantage draws two d20s ([18, 12] -> keeps 12); STR +3, Prof +2, Exhaustion 2 (-4) = 13.
    let (check_run, _clock) = run(&table, &[18, 12], &req).await;
    let rolled = check_run.rolled.expect("rolled");
    assert_eq!(
        rolled.view.dice.len(),
        2,
        "non-proficient armor imposes Disadvantage on STR checks"
    );
    assert_eq!(
        rolled.view.total, 13,
        "kept 12 + STR 3 + Prof 2 - 4 (Exhaustion 2)"
    );
    // Verify the judge received hydrated live_state automatically.
    let asked_facts = table.facts_of(0);
    assert_eq!(asked_facts["character"]["live_state"]["exhaustion"], 2);
    assert_eq!(
        asked_facts["character"]["live_state"]["inventory"][0],
        "chain-mail"
    );
}
