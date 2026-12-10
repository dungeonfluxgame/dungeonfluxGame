//! The check judge: its facts and schema, each refusal of an answer, and the asking until one
//! stands.

use serde_json::{Value, json};

use df_rules::roll::{Ability, RollMode, Skill};

use super::fixtures::{athletics_answer, judge_request, table, trivial_answer, with};
use super::judge::{
    JUDGE_INSTRUCTION, check_request, judge_check, judge_facts, judge_schema, parse_verdict,
};
use super::request::{
    AnswerField, AttackMode, CheckCall, CheckError, CheckKind, CheckReason, CheckRouteError,
    CheckTest, CheckVerdict, DcBand, Feasibility, Initiator, LiveCheckContext, ModeGround, Tone,
    mode_from_key, mode_key,
};

fn player() -> super::request::CheckJudgeRequest {
    judge_request(
        Initiator::Player,
        Some("I set my hands to the rock and climb."),
    )
}

fn narrator() -> super::request::CheckJudgeRequest {
    judge_request(Initiator::Narrator, None)
}

fn refused(answer: &Value) -> CheckError {
    parse_verdict(answer, &player()).expect_err("the answer is refused")
}

fn called(answer: &Value) -> CheckCall {
    parse_verdict(answer, &player())
        .expect("the answer stands")
        .call
        .expect("a roll is called")
}

#[test]
fn an_athletics_check_stands_with_its_ability_skill_band_and_reason() {
    let verdict = parse_verdict(&athletics_answer(), &player()).expect("stands");
    assert_eq!(
        verdict,
        CheckVerdict {
            feasibility: Feasibility::Uncertain,
            initiator: Initiator::Player,
            reason: CheckReason::UncertainWithConsequence,
            call: Some(CheckCall {
                kind: CheckKind::AbilityCheck,
                ability: Some(Ability::Strength),
                skill: Some(Skill::Athletics),
                dc_band: Some(DcBand::Medium),
                mode: RollMode::Normal,
                grounds: ModeGround::None,
                feature_id: None,
                uses: None,
                attack_mode: None,
                target_ac: None,
            }),
        }
    );
}

#[test]
fn a_narrator_moment_stands_with_a_narrator_reason() {
    let answer = with(
        athletics_answer(),
        json!({"initiator": "narrator", "reason": "narrator_obstacle"}),
    );
    let verdict = parse_verdict(&answer, &narrator()).expect("stands");
    assert_eq!(verdict.initiator, Initiator::Narrator);
    assert_eq!(verdict.reason, CheckReason::NarratorObstacle);
    assert!(verdict.call.is_some());
}

#[test]
fn an_action_that_is_trivial_impossible_or_without_stakes_is_not_rolled() {
    for (reason, feasibility) in [
        ("trivial_no_check", "trivial"),
        ("impossible_no_check", "physically_impossible"),
        ("physically_impossible", "physically_impossible"),
        ("socially_unwilling", "socially_unwilling"),
        ("no_stakes", "trivial"),
    ] {
        let answer = with(
            trivial_answer(),
            json!({"reason": reason, "feasibility": feasibility}),
        );
        let verdict = parse_verdict(&answer, &player()).expect("stands");
        assert_eq!(verdict.call, None, "{reason}");
        assert!(!verdict.reason.calls_for_check());
    }
}

#[test]
fn a_no_check_answer_that_still_names_a_roll_is_refused() {
    let answer = with(trivial_answer(), json!({"kind": "ability_check"}));
    assert_eq!(
        refused(&answer),
        CheckError::UnexpectedField {
            field: AnswerField::Kind
        }
    );
    let answer = with(
        trivial_answer(),
        json!({"mode": "advantage", "grounds": "ally_help"}),
    );
    assert_eq!(
        refused(&answer),
        CheckError::UngroundedMode {
            mode: RollMode::Advantage,
            grounds: ModeGround::AllyHelp
        }
    );
}

#[test]
fn an_initiator_that_is_not_the_moments_is_refused() {
    let answer = with(
        athletics_answer(),
        json!({"initiator": "narrator", "reason": "narrator_hazard"}),
    );
    assert_eq!(
        refused(&answer),
        CheckError::InitiatorMismatch {
            moment: Initiator::Player,
            initiator: Initiator::Narrator
        }
    );
}

#[test]
fn a_reason_that_does_not_fit_the_decision_or_the_initiator_is_refused() {
    let answer = with(athletics_answer(), json!({"reason": "trivial_no_check"}));
    assert_eq!(
        refused(&answer),
        CheckError::ReasonMismatch {
            check_required: true,
            reason: CheckReason::TrivialNoCheck
        }
    );
    let answer = with(
        trivial_answer(),
        json!({"reason": "uncertain_with_consequence"}),
    );
    assert_eq!(
        refused(&answer),
        CheckError::ReasonMismatch {
            check_required: false,
            reason: CheckReason::UncertainWithConsequence
        }
    );
    let answer = with(
        athletics_answer(),
        json!({"initiator": "narrator", "reason": "uncertain_with_consequence"}),
    );
    assert_eq!(
        parse_verdict(&answer, &narrator()),
        Err(CheckError::ReasonInitiatorMismatch {
            initiator: Initiator::Narrator,
            reason: CheckReason::UncertainWithConsequence
        })
    );
}

#[test]
fn an_ability_that_is_not_the_skills_is_refused() {
    let answer = with(athletics_answer(), json!({"ability": "dexterity"}));
    assert_eq!(
        refused(&answer),
        CheckError::AbilityMismatch {
            ability: Ability::Dexterity,
            expected: Ability::Strength
        }
    );
}

#[test]
fn a_band_off_the_ladder_is_refused_and_each_rung_stands() {
    for off in [0, 4, 14, 16, 35] {
        let answer = with(athletics_answer(), json!({"dc_band": off}));
        assert_eq!(refused(&answer), CheckError::DcOffLadder { value: off });
    }
    for band in [5, 10, 15, 20, 25, 30] {
        let answer = with(athletics_answer(), json!({"dc_band": band}));
        assert_eq!(
            called(&answer).dc_band.map(DcBand::value),
            Some(u8::try_from(band).unwrap())
        );
    }
    let answer = with(athletics_answer(), json!({"dc_band": null}));
    assert_eq!(
        refused(&answer),
        CheckError::MissingField {
            field: AnswerField::DcBand
        }
    );
}

#[test]
fn an_answer_that_is_not_in_the_closed_shape_is_refused() {
    for answer in [
        with(athletics_answer(), json!({"check_required": "yes"})),
        with(athletics_answer(), json!({"kind": "dance"})),
        with(athletics_answer(), json!({"dc_band": "15"})),
        with(athletics_answer(), json!({"dc_band": 12.5})),
        with(athletics_answer(), json!({"skill": 7})),
        with(athletics_answer(), json!({"mode": "double"})),
        with(athletics_answer(), json!({"uses": 4})),
    ] {
        assert!(
            matches!(refused(&answer), CheckError::MalformedAnswer { .. }),
            "{answer}"
        );
    }
    let mut missing = athletics_answer();
    missing.as_object_mut().unwrap().remove("check_required");
    assert!(matches!(
        refused(&missing),
        CheckError::MalformedAnswer { .. }
    ));
}

#[test]
fn each_kind_asks_for_the_fields_it_needs_and_no_others() {
    let save = with(
        athletics_answer(),
        json!({"kind": "saving_throw", "skill": null, "ability": "constitution"}),
    );
    let call = called(&save);
    assert_eq!(
        (call.kind, call.ability, call.skill),
        (CheckKind::SavingThrow, Some(Ability::Constitution), None)
    );
    let save_with_skill = with(save.clone(), json!({"skill": "athletics"}));
    assert_eq!(
        refused(&save_with_skill),
        CheckError::UnexpectedField {
            field: AnswerField::Skill
        }
    );

    let initiative = with(
        athletics_answer(),
        json!({"kind": "initiative", "skill": null, "ability": "dexterity", "dc_band": null}),
    );
    assert_eq!(called(&initiative).ability, Some(Ability::Dexterity));
    let initiative_with_band = with(initiative, json!({"dc_band": 10}));
    assert_eq!(
        refused(&initiative_with_band),
        CheckError::UnexpectedField {
            field: AnswerField::DcBand
        }
    );

    let death = with(
        athletics_answer(),
        json!({"kind": "death_save", "skill": null, "ability": null, "dc_band": null}),
    );
    assert_eq!(called(&death).kind, CheckKind::DeathSave);
    let death_with_ability = with(death, json!({"ability": "constitution"}));
    assert_eq!(
        refused(&death_with_ability),
        CheckError::UnexpectedField {
            field: AnswerField::Ability
        }
    );

    let passive = with(
        athletics_answer(),
        json!({"kind": "passive", "skill": null, "ability": null, "dc_band": null}),
    );
    let call = called(&passive);
    assert_eq!(
        (call.ability, call.skill),
        (Some(Ability::Wisdom), Some(Skill::Perception))
    );

    let table_roll = with(
        athletics_answer(),
        json!({"kind": "table", "skill": null, "ability": null, "dc_band": null}),
    );
    assert_eq!(called(&table_roll).kind, CheckKind::Table);
}

#[test]
fn a_weapon_or_healing_must_be_one_the_sheet_has() {
    let attack = with(
        athletics_answer(),
        json!({"kind": "attack_roll", "skill": null, "ability": null, "uses": "longsword",
               "attack_mode": "melee", "dc_band": null, "target_creature": "guard"}),
    );
    let call = called(&attack);
    assert_eq!(
        call.ability,
        Some(Ability::Strength),
        "the weapon's own ability"
    );
    assert_eq!(call.uses.as_deref(), Some("longsword"));
    let ranged = with(
        attack.clone(),
        json!({"uses": "longbow", "ability": "dexterity", "attack_mode": "ranged"}),
    );
    assert_eq!(called(&ranged).ability, Some(Ability::Dexterity));
    let wrong_ability = with(attack.clone(), json!({"ability": "dexterity"}));
    assert_eq!(
        refused(&wrong_ability),
        CheckError::AbilityMismatch {
            ability: Ability::Dexterity,
            expected: Ability::Strength
        }
    );
    let unknown = with(attack.clone(), json!({"uses": "greataxe"}));
    assert_eq!(
        refused(&unknown),
        CheckError::UnknownUses {
            id: "greataxe".to_owned()
        }
    );
    let no_weapon = with(attack, json!({"uses": null}));
    assert_eq!(
        refused(&no_weapon),
        CheckError::MissingField {
            field: AnswerField::Uses
        }
    );

    let damage = with(
        athletics_answer(),
        json!({"kind": "damage", "skill": null, "ability": null, "dc_band": null,
               "uses": "longsword"}),
    );
    assert_eq!(called(&damage).kind, CheckKind::Damage);
    let healing = with(
        athletics_answer(),
        json!({"kind": "healing", "skill": null, "ability": null, "dc_band": null,
               "uses": "second_wind"}),
    );
    assert_eq!(called(&healing).uses.as_deref(), Some("second_wind"));
    let no_such_healing = with(healing, json!({"uses": "longsword"}));
    assert_eq!(
        refused(&no_such_healing),
        CheckError::UnknownUses {
            id: "longsword".to_owned()
        }
    );
}

#[test]
fn a_contest_is_one_of_the_two_the_rules_have() {
    let escape = with(athletics_answer(), json!({"kind": "contested"}));
    assert_eq!(called(&escape).kind, CheckKind::Contested);
    let acrobatics = with(
        escape.clone(),
        json!({"skill": "acrobatics", "ability": "dexterity"}),
    );
    assert_eq!(called(&acrobatics).skill, Some(Skill::Acrobatics));
    let spot = with(
        escape.clone(),
        json!({"skill": "perception", "ability": "wisdom"}),
    );
    assert_eq!(called(&spot).skill, Some(Skill::Perception));
    let stealth = with(escape, json!({"skill": "stealth", "ability": "dexterity"}));
    assert_eq!(
        refused(&stealth),
        CheckError::UnsupportedSkill {
            skill: Skill::Stealth
        }
    );
}

#[test]
fn a_mode_needs_a_ground_that_gives_it_and_the_sheet_holds_what_the_ground_needs() {
    let advantaged = with(
        athletics_answer(),
        json!({
            "mode": "advantage",
            "grounds": "character_feature",
            "feature_id": "champion_remarkable_athlete"
        }),
    );
    let call = called(&advantaged);
    assert_eq!(call.mode, RollMode::Advantage);
    assert_eq!(
        call.feature_id.as_deref(),
        Some("champion_remarkable_athlete")
    );
    // CharacterFeature without an explicit feature_id is refused.
    let missing_feature = with(
        athletics_answer(),
        json!({"mode": "advantage", "grounds": "character_feature", "feature_id": null}),
    );
    assert_eq!(
        refused(&missing_feature),
        CheckError::MissingField {
            field: AnswerField::FeatureId
        }
    );
    // CharacterFeature citing a non-existent feature is refused.
    let bogus_feature = with(
        athletics_answer(),
        json!({
            "mode": "advantage",
            "grounds": "character_feature",
            "feature_id": "invented_feat"
        }),
    );
    assert_eq!(
        refused(&bogus_feature),
        CheckError::UnknownFeature {
            id: "invented_feat".to_owned()
        }
    );
    // Supplying a feature_id when grounds is not character_feature is refused.
    let stray_feature = with(
        athletics_answer(),
        json!({"feature_id": "champion_remarkable_athlete"}),
    );
    assert_eq!(
        refused(&stray_feature),
        CheckError::UnexpectedField {
            field: AnswerField::FeatureId
        }
    );
    let hunch = with(athletics_answer(), json!({"mode": "advantage"}));
    assert_eq!(
        refused(&hunch),
        CheckError::UngroundedMode {
            mode: RollMode::Advantage,
            grounds: ModeGround::None
        }
    );
    let wrong_way = with(
        athletics_answer(),
        json!({"mode": "disadvantage", "grounds": "favorable_circumstance"}),
    );
    assert_eq!(
        refused(&wrong_way),
        CheckError::UngroundedMode {
            mode: RollMode::Disadvantage,
            grounds: ModeGround::FavorableCircumstance
        }
    );
    let armored = with(
        athletics_answer(),
        json!({"kind": "ability_check", "skill": "stealth", "ability": "dexterity",
               "mode": "disadvantage", "grounds": "armor_penalty"}),
    );
    assert_eq!(called(&armored).mode, RollMode::Disadvantage);

    let mut bare = player();
    bare.sheet.features.clear();
    bare.sheet.equipment.clear();
    bare.sheet.stealth_disadvantage = None;
    assert_eq!(
        parse_verdict(&advantaged, &bare),
        Err(CheckError::GroundNotInSheet {
            grounds: ModeGround::CharacterFeature
        })
    );
    assert_eq!(
        parse_verdict(&armored, &bare),
        Err(CheckError::GroundNotInSheet {
            grounds: ModeGround::ArmorPenalty
        })
    );
}

#[test]
fn a_roll_with_no_d20_has_no_mode() {
    let damage = with(
        athletics_answer(),
        json!({"kind": "damage", "skill": null, "ability": null, "dc_band": null,
               "uses": "longsword", "mode": "advantage", "grounds": "ally_help"}),
    );
    assert_eq!(
        refused(&damage),
        CheckError::ModeOnDice {
            kind: CheckKind::Damage
        }
    );
}

#[test]
fn the_same_test_is_not_called_twice_at_a_place() {
    let mut again = player();
    again.checked = vec![CheckTest {
        kind: CheckKind::AbilityCheck,
        ability: Some(Ability::Strength),
        skill: Some(Skill::Athletics),
    }];
    assert_eq!(
        parse_verdict(&athletics_answer(), &again),
        Err(CheckError::DoubleCheck)
    );
    let other = with(
        athletics_answer(),
        json!({"skill": "intimidation", "ability": "charisma"}),
    );
    assert!(
        parse_verdict(&other, &again).is_ok(),
        "another test is fine"
    );

    let already = with(trivial_answer(), json!({"reason": "already_checked"}));
    assert_eq!(refused(&already), CheckError::NothingChecked);
    assert_eq!(
        parse_verdict(&already, &again).map(|verdict| verdict.reason),
        Ok(CheckReason::AlreadyChecked)
    );
}

#[test]
fn a_request_states_the_action_at_a_player_moment_and_none_at_a_narrator_moment() {
    assert_eq!(check_request(&player()), Ok(()));
    assert_eq!(check_request(&narrator()), Ok(()));
    let mut silent = player();
    silent.action = Some("   ".to_owned());
    assert_eq!(check_request(&silent), Err(CheckError::NeedsAction));
    let mut told = narrator();
    told.action = Some("I climb.".to_owned());
    assert_eq!(check_request(&told), Err(CheckError::UnwantedAction));
    let mut other = player();
    other.character = "innkeeper".to_owned();
    assert_eq!(
        check_request(&other),
        Err(CheckError::SheetForOther {
            sheet: "gauntlet_warrior".to_owned(),
            character: "innkeeper".to_owned()
        })
    );
}

#[test]
fn the_closed_keys_match_their_serde_names_and_read_back() {
    for kind in CheckKind::ALL {
        assert_eq!(serde_json::to_value(kind).unwrap(), json!(kind.key()));
        assert_eq!(CheckKind::from_key(kind.key()), Some(kind));
    }
    for initiator in Initiator::ALL {
        assert_eq!(
            serde_json::to_value(initiator).unwrap(),
            json!(initiator.key())
        );
        assert_eq!(Initiator::from_key(initiator.key()), Some(initiator));
    }
    for ground in ModeGround::ALL {
        assert_eq!(serde_json::to_value(ground).unwrap(), json!(ground.key()));
        assert_eq!(ModeGround::from_key(ground.key()), Some(ground));
    }
    for reason in CheckReason::ALL {
        assert_eq!(serde_json::to_value(reason).unwrap(), json!(reason.key()));
        assert_eq!(CheckReason::from_key(reason.key()), Some(reason));
    }
    for tone in Tone::ALL {
        assert_eq!(serde_json::to_value(tone).unwrap(), json!(tone.key()));
        assert_eq!(Tone::from_key(tone.key()), Some(tone));
    }
    for mode in [
        RollMode::Normal,
        RollMode::Advantage,
        RollMode::Disadvantage,
    ] {
        assert_eq!(serde_json::to_value(mode).unwrap(), json!(mode_key(mode)));
        assert_eq!(mode_from_key(mode_key(mode)), Some(mode));
    }
    for band in DcBand::ALL {
        assert_eq!(serde_json::to_value(band).unwrap(), json!(band.value()));
        assert_eq!(DcBand::from_value(i64::from(band.value())), Some(band));
    }
    for field in [AnswerField::DcBand, AnswerField::CheckRequired] {
        assert_eq!(serde_json::to_value(field).unwrap(), json!(field.key()));
    }
}

#[test]
fn the_schema_lists_exactly_the_closed_sets() {
    let mut request = narrator();
    request.checked = vec![CheckTest {
        kind: CheckKind::Initiative,
        ability: Some(Ability::Dexterity),
        skill: None,
    }];
    request.intent = request.checked.first().cloned();
    let schema = judge_schema(&request);
    let listed = |field: &str| -> Vec<Value> {
        schema["properties"][field]["enum"]
            .as_array()
            .unwrap_or_else(|| panic!("{field} lists its keys"))
            .clone()
    };
    let mut kinds: Vec<Value> = CheckKind::ALL
        .iter()
        .map(|kind| json!(kind.key()))
        .collect();
    kinds.push(Value::Null);
    assert_eq!(listed("kind"), kinds);
    assert_eq!(
        listed("dc_band"),
        [
            json!(5),
            json!(10),
            json!(15),
            json!(20),
            json!(25),
            json!(30),
            Value::Null
        ]
    );
    assert_eq!(listed("reason").len(), CheckReason::ALL.len());
    assert_eq!(listed("grounds").len(), ModeGround::ALL.len());
    assert_eq!(listed("skill").len(), Skill::ALL.len() + 1);
    assert_eq!(listed("ability").len(), Ability::ALL.len() + 1);
    assert_eq!(schema["additionalProperties"], json!(false));
    assert_eq!(listed("attack_mode").len(), AttackMode::ALL.len() + 1);
    assert_eq!(
        listed("target_creature").len(),
        df_rules::SRD_521_CREATURES.len() + 2
    );
    assert_eq!(listed("feasibility").len(), Feasibility::ALL.len());
    assert_eq!(listed("feature_id").len(), request.sheet.features.len() + 1);
    assert_eq!(schema["required"].as_array().map(Vec::len), Some(14));
}

#[test]
fn the_facts_give_the_action_the_place_the_sheet_and_what_was_rolled_but_not_the_designed_test() {
    let mut request = player();
    request.checked = vec![CheckTest {
        kind: CheckKind::Initiative,
        ability: Some(Ability::Dexterity),
        skill: None,
    }];
    let facts = judge_facts(&request);
    assert_eq!(facts["moment"], "player");
    assert_eq!(facts["action"], "I set my hands to the rock and climb.");
    assert!(facts["place"].as_str().unwrap().contains("limestone"));
    assert!(facts["situation"].as_str().unwrap().contains("sheer cliff"));
    assert_eq!(facts["character"]["proficiency_bonus"], 2);
    assert_eq!(facts["character"]["ability_modifiers"]["strength"], 3);
    assert_eq!(facts["character"]["attacks"][0]["id"], "longsword");
    assert_eq!(facts["character"]["healing"][0], "second_wind");
    assert_eq!(facts["already_checked"][0]["kind"], "initiative");
    assert_eq!(facts["ladder"][2], json!({"dc": 15, "name": "medium"}));
    assert_eq!(facts["skills_table"].as_array().map(Vec::len), Some(18));
    let told = facts.to_string();
    assert!(
        !told.contains("ability_check"),
        "the station's designed kind is not told to the judge: {told}"
    );
    assert_eq!(judge_facts(&narrator())["action"], Value::Null);
}

#[test]
fn the_instruction_names_an_opponent_and_keeps_a_declared_attack_on_one_out_of_no_stakes() {
    let told = JUDGE_INSTRUCTION;
    for part in [
        "An opponent is any living creature or enemy present in the situation or in_sight",
        "that can act, defend, dodge, take cover or answer back",
        "attack the character declares on an opponent",
        "kind is attack_roll with the character's weapon in uses",
        "It is never trivial_no_check or no_stakes",
        concat!(
            "Only an attack on a thing that cannot resist or respond, ",
            "with no consequence for missing, may be no_stakes"
        ),
    ] {
        assert!(told.contains(part), "the instruction lacks: {part}");
    }
    assert!(
        told.contains("never by matching words"),
        "the judge still judges by meaning"
    );
}

#[tokio::test]
async fn a_refused_answer_is_asked_again_with_every_refusal_so_far_until_one_stands() {
    let off_ladder = with(athletics_answer(), json!({"dc_band": 14}));
    let wrong_ability = with(athletics_answer(), json!({"ability": "dexterity"}));
    let table = table(vec![off_ladder, wrong_ability, athletics_answer()]).await;
    let judged = judge_check(table.app(), &table.text, &player())
        .await
        .expect("the third answer stands");
    assert_eq!(judged.retried, 2);
    assert_eq!(judged.verdict.reason, CheckReason::UncertainWithConsequence);
    assert_eq!(table.calls.load(std::sync::atomic::Ordering::SeqCst), 3);
    assert!(table.facts_of(0).get("previous_refusal").is_none());
    let second = table.facts_of(1)["previous_refusal"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        second.contains("14 is not on the difficulty ladder"),
        "{second}"
    );
    let third = table.facts_of(2)["previous_refusal"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        third.contains("14 is not on the difficulty ladder"),
        "{third}"
    );
    assert!(
        third.contains("the ability is dexterity but this test uses strength"),
        "{third}"
    );
    assert_eq!(
        table.lines_starting_with("PERSONA check_judge_retried"),
        [
            "PERSONA check_judge_retried why=dc_off_ladder",
            "PERSONA check_judge_retried why=ability_mismatch"
        ]
    );
    let judged_lines = table.lines_starting_with("PERSONA check_judged");
    assert_eq!(judged_lines.len(), 1);
    assert!(
        judged_lines[0].starts_with(
            "PERSONA check_judged character=gauntlet_warrior moment=player required=true \
             kind=ability_check reason=uncertain_with_consequence mode=normal retried=2 \
             duration_ms="
        ),
        "{}",
        judged_lines[0]
    );
}

#[tokio::test]
async fn the_judge_says_whether_the_station_got_the_test_it_was_designed_for() {
    let table = table(vec![athletics_answer()]).await;
    let judged = judge_check(table.app(), &table.text, &player())
        .await
        .expect("stands");
    assert_eq!(judged.designed.map(|designed| designed.matches), Some(true));

    let other = with(
        athletics_answer(),
        json!({"skill": "intimidation", "ability": "charisma"}),
    );
    let table = super::fixtures::table(vec![other]).await;
    let judged = judge_check(table.app(), &table.text, &player())
        .await
        .expect("stands");
    assert_eq!(
        judged.designed.map(|designed| designed.matches),
        Some(false)
    );
}

#[tokio::test]
async fn a_trivial_action_is_judged_with_one_question_and_no_roll() {
    let table = table(vec![trivial_answer()]).await;
    let judged = judge_check(table.app(), &table.text, &player())
        .await
        .expect("stands");
    assert_eq!(judged.verdict.call, None);
    assert_eq!(judged.verdict.reason, CheckReason::TrivialNoCheck);
    assert_eq!(table.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn asking_ends_with_the_text_services_refusal_when_it_has_no_more_answers() {
    let table = table(vec![with(athletics_answer(), json!({"dc_band": 14}))]).await;
    let error = judge_check(table.app(), &table.text, &player())
        .await
        .expect_err("the script runs dry");
    assert!(
        matches!(error, CheckRouteError::TextService { .. }),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_request_the_judge_cannot_use_is_refused_before_any_question() {
    let table = table(vec![athletics_answer()]).await;
    let mut request = player();
    request.action = None;
    let error = judge_check(table.app(), &table.text, &request)
        .await
        .expect_err("a player moment needs its action");
    assert_eq!(
        error,
        CheckRouteError::BadRequest {
            cause: CheckError::NeedsAction
        }
    );
    assert_eq!(table.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
}

fn intending(
    kind: CheckKind,
    ability: Option<Ability>,
    skill: Option<Skill>,
) -> super::request::CheckJudgeRequest {
    let mut request = narrator();
    request.intent = Some(CheckTest {
        kind,
        ability,
        skill,
    });
    request
}

fn narrators(answer: Value) -> Value {
    with(
        answer,
        json!({"initiator": "narrator", "reason": "narrator_obstacle"}),
    )
}

#[test]
fn an_intended_test_is_legal_only_at_a_narrator_moment() {
    let mut request = player();
    request.intent = Some(CheckTest {
        kind: CheckKind::AbilityCheck,
        ability: None,
        skill: Some(Skill::Acrobatics),
    });
    assert_eq!(
        check_request(&request),
        Err(CheckError::IntentNeedsNarrator)
    );
    let acrobatics = intending(CheckKind::AbilityCheck, None, Some(Skill::Acrobatics));
    assert_eq!(check_request(&acrobatics), Ok(()));
}

#[test]
fn the_judge_is_told_the_narrators_intended_test_and_only_at_a_narrator_moment_that_has_one() {
    let facts = judge_facts(&intending(
        CheckKind::AbilityCheck,
        Some(Ability::Dexterity),
        Some(Skill::Acrobatics),
    ));
    assert_eq!(
        facts["narrator_intent"],
        json!({"kind": "ability_check", "ability": "dexterity", "skill": "acrobatics"})
    );
    assert_eq!(judge_facts(&narrator())["narrator_intent"], Value::Null);
}

#[test]
fn the_intended_test_is_called_with_the_judges_own_band_mode_and_grounds() {
    let request = intending(CheckKind::AbilityCheck, None, Some(Skill::Acrobatics));
    let answer = narrators(with(
        athletics_answer(),
        json!({"skill": "acrobatics", "ability": "dexterity", "dc_band": 20,
               "mode": "disadvantage", "grounds": "unfavorable_circumstance"}),
    ));
    let call = parse_verdict(&answer, &request)
        .expect("stands")
        .call
        .expect("called");
    assert_eq!(call.skill, Some(Skill::Acrobatics));
    assert_eq!(call.dc_band, Some(DcBand::Hard));
    assert_eq!(call.mode, RollMode::Disadvantage);
}

#[test]
fn another_test_than_the_intended_one_is_refused() {
    let request = intending(CheckKind::AbilityCheck, None, Some(Skill::Acrobatics));
    let save = narrators(with(
        athletics_answer(),
        json!({"kind": "saving_throw", "skill": null, "ability": "dexterity"}),
    ));
    assert_eq!(
        parse_verdict(&save, &request),
        Err(CheckError::IntentIgnored)
    );
    let athletics = narrators(athletics_answer());
    assert_eq!(
        parse_verdict(&athletics, &request),
        Err(CheckError::IntentIgnored)
    );
    let with_ability = intending(
        CheckKind::AbilityCheck,
        Some(Ability::Strength),
        Some(Skill::Athletics),
    );
    assert!(parse_verdict(&athletics, &with_ability).is_ok());
    let wrong_ability = intending(CheckKind::SavingThrow, Some(Ability::Wisdom), None);
    let dexterity_save = narrators(with(
        athletics_answer(),
        json!({"kind": "saving_throw", "skill": null, "ability": "dexterity"}),
    ));
    assert_eq!(
        parse_verdict(&dexterity_save, &wrong_ability),
        Err(CheckError::IntentIgnored)
    );
}

#[test]
fn an_intent_that_makes_no_sense_is_refused_with_its_own_reason_and_no_other() {
    let request = intending(CheckKind::DeathSave, None, None);
    let unsuitable = with(
        trivial_answer(),
        json!({"initiator": "narrator", "reason": "intent_unsuitable"}),
    );
    let verdict = parse_verdict(&unsuitable, &request).expect("a typed refusal stands");
    assert_eq!(verdict.reason, CheckReason::IntentUnsuitable);
    assert_eq!(verdict.call, None);
    let trivial = with(trivial_answer(), json!({"initiator": "narrator"}));
    assert_eq!(
        parse_verdict(&trivial, &request),
        Err(CheckError::IntentIgnored)
    );
    assert_eq!(
        parse_verdict(&unsuitable, &narrator()),
        Err(CheckError::NoIntentToRefuse),
        "with no intent there is none to refuse"
    );
}

#[tokio::test]
async fn a_judge_that_ignores_the_intent_is_asked_again_and_the_intent_reaches_it() {
    let ignoring = narrators(athletics_answer());
    let following = narrators(with(
        athletics_answer(),
        json!({"skill": "acrobatics", "ability": "dexterity"}),
    ));
    let table = table(vec![ignoring, following]).await;
    let request = intending(CheckKind::AbilityCheck, None, Some(Skill::Acrobatics));
    let judged = judge_check(table.app(), &table.text, &request)
        .await
        .expect("the second answer stands");
    assert_eq!(judged.retried, 1);
    assert_eq!(table.facts_of(0)["narrator_intent"]["skill"], "acrobatics");
    assert!(
        table.facts_of(1)["previous_refusal"]
            .as_str()
            .unwrap()
            .contains("the narrator intends that test")
    );
    assert_eq!(
        table.lines_starting_with("PERSONA check_judge_retried"),
        ["PERSONA check_judge_retried why=intent_ignored"]
    );
}

#[test]
fn a_thrown_attack_needs_a_thrown_weapon_and_is_a_ranged_attack_with_its_melee_ability() {
    use df_rules::roll::{AttackKind, D20Test, DiceExpression, DieSize, RollRequest};

    use super::request::SheetAttack;
    use super::rolling::roll_request;

    let mut request = player();
    request.sheet.attacks.push(SheetAttack {
        id: "javelin".to_owned(),
        name: "Javelin".to_owned(),
        kind: AttackKind::Melee,
        ability: Ability::Strength,
        damage: DiceExpression {
            count: 1,
            die: DieSize::D6,
            modifier: 3,
        },
        thrown: true,
        style: None,
    });
    let thrown = with(
        athletics_answer(),
        json!({"kind": "attack_roll", "skill": null, "ability": null, "uses": "javelin",
               "attack_mode": "thrown", "dc_band": null, "target_creature": "bandit"}),
    );
    let call = parse_verdict(&thrown, &request)
        .expect("a javelin may be thrown")
        .call
        .expect("a roll is called");
    assert_eq!(call.attack_mode, Some(AttackMode::Thrown));
    let RollRequest::D20(roll) = roll_request(&call, &request.sheet, None).unwrap() else {
        panic!("an attack is a d20 test");
    };
    assert_eq!(
        roll.test,
        D20Test::Attack {
            ability: Ability::Strength,
            kind: AttackKind::Ranged,
            critical_from: request.sheet.critical_from,
        }
    );
    let thrown_sword = with(thrown.clone(), json!({"uses": "longsword"}));
    assert_eq!(
        parse_verdict(&thrown_sword, &request),
        Err(CheckError::AttackModeUnfit {
            mode: AttackMode::Thrown,
            weapon: "longsword".to_owned()
        })
    );
    let swung_bow = with(
        thrown.clone(),
        json!({"uses": "longbow", "ability": "dexterity", "attack_mode": "melee"}),
    );
    assert!(matches!(
        parse_verdict(&swung_bow, &request),
        Err(CheckError::AttackModeUnfit { .. })
    ));
    let no_mode = with(thrown, json!({"attack_mode": null}));
    assert_eq!(
        parse_verdict(&no_mode, &request),
        Err(CheckError::MissingField {
            field: AnswerField::AttackMode
        })
    );
}

fn thieves_tools_answer() -> Value {
    with(
        athletics_answer(),
        json!({
            "kind": "tool_check", "ability": "dexterity", "skill": null,
            "uses": "thieves_tools"
        }),
    )
}

/// A player moment for a rogue's sheet: thieves' tools and Sleight of Hand as given.
fn rogue(tools: bool, sleight_of_hand: bool) -> super::request::CheckJudgeRequest {
    let mut request = player();
    if tools {
        request.sheet.tool_proficiencies = vec!["thieves_tools".to_owned()];
    }
    if sleight_of_hand {
        request.sheet.skill_proficiencies.push(Skill::SleightOfHand);
    }
    request.sheet.stealth_disadvantage = None;
    request
}

#[test]
fn a_tool_check_stands_with_a_tool_of_the_catalog_and_its_ability() {
    let call = called(&thieves_tools_answer());
    assert_eq!(call.kind, CheckKind::ToolCheck);
    assert_eq!(call.ability, Some(Ability::Dexterity));
    assert_eq!(call.skill, None);
    assert_eq!(call.uses.as_deref(), Some("thieves_tools"));
    assert_eq!(
        super::view::tool_title(&call).as_deref(),
        Some("Thieves' Tools (Dexterity)")
    );
}

#[test]
fn a_tool_check_names_a_catalog_tool_and_a_skill_of_its_own_ability() {
    let unknown = with(thieves_tools_answer(), json!({"uses": "lockpick_of_doom"}));
    assert!(matches!(refused(&unknown), CheckError::UnknownUses { .. }));
    let other_ability = with(thieves_tools_answer(), json!({"skill": "arcana"}));
    assert!(matches!(
        refused(&other_ability),
        CheckError::AbilityMismatch { .. }
    ));
    let no_tool = with(thieves_tools_answer(), json!({"uses": null}));
    assert_eq!(
        refused(&no_tool),
        CheckError::MissingField {
            field: AnswerField::Uses
        }
    );
    let skilled = with(thieves_tools_answer(), json!({"skill": "sleight_of_hand"}));
    assert_eq!(called(&skilled).skill, Some(Skill::SleightOfHand));
}

#[test]
fn a_tool_check_has_advantage_only_with_both_the_tool_and_the_skill() {
    let skilled = with(thieves_tools_answer(), json!({"skill": "sleight_of_hand"}));
    let mode = |request: &super::request::CheckJudgeRequest| {
        let call = parse_verdict(&skilled, request)
            .expect("stands")
            .call
            .expect("a roll");
        (call.mode, call.grounds)
    };
    assert_eq!(
        mode(&rogue(true, true)),
        (RollMode::Advantage, ModeGround::ToolAndSkill)
    );
    assert_eq!(
        mode(&rogue(true, false)),
        (RollMode::Normal, ModeGround::None)
    );
    assert_eq!(
        mode(&rogue(false, true)),
        (RollMode::Normal, ModeGround::None)
    );
    // The judge may not claim the ground where the sheet does not give it.
    let claimed = with(
        skilled.clone(),
        json!({"mode": "advantage", "grounds": "tool_and_skill"}),
    );
    assert_eq!(
        parse_verdict(&claimed, &rogue(true, false)),
        Err(CheckError::GroundNotInSheet {
            grounds: ModeGround::ToolAndSkill
        })
    );
    // Disadvantage from the situation and Advantage from the sheet cancel (SRD 5.2.1 p. 8).
    let hindered = with(
        skilled,
        json!({"mode": "disadvantage", "grounds": "unfavorable_circumstance"}),
    );
    let call = parse_verdict(&hindered, &rogue(true, true))
        .expect("stands")
        .call
        .expect("a roll");
    assert_eq!(
        (call.mode, call.grounds),
        (RollMode::Normal, ModeGround::None)
    );
}

#[test]
fn armour_that_hinders_stealth_gives_disadvantage_on_stealth_alone() {
    let stealth = with(
        athletics_answer(),
        json!({"kind": "ability_check", "skill": "stealth", "ability": "dexterity"}),
    );
    // The warrior's chain mail hinders Stealth (SRD 5.2.1 p. 92): code adds the Disadvantage.
    let call = called(&stealth);
    assert_eq!(
        (call.mode, call.grounds),
        (RollMode::Disadvantage, ModeGround::ArmorPenalty)
    );
    // It is no ground for any other check.
    let armored_climb = with(
        athletics_answer(),
        json!({"mode": "disadvantage", "grounds": "armor_penalty"}),
    );
    assert_eq!(
        refused(&armored_climb),
        CheckError::GroundNotInSheet {
            grounds: ModeGround::ArmorPenalty
        }
    );
    // Without such armour, Stealth is rolled as the judge set it.
    let unarmored = rogue(false, false);
    let call = parse_verdict(&stealth, &unarmored)
        .expect("stands")
        .call
        .expect("a roll");
    assert_eq!(call.mode, RollMode::Normal);
    // A favourable circumstance and the armour cancel.
    let favored = with(
        stealth,
        json!({"mode": "advantage", "grounds": "favorable_circumstance"}),
    );
    assert_eq!(called(&favored).mode, RollMode::Normal);
}

#[test]
fn a_tool_check_adds_the_proficiency_bonus_only_with_the_tool_and_never_expertise() {
    use df_rules::roll::{Proficiency, RollRequest};
    let call = called(&thieves_tools_answer());
    let mut sheet = player().sheet;
    let proficiency =
        |sheet: &super::request::CheckSheet| match super::rolling::roll_request(&call, sheet, None)
        {
            Ok(RollRequest::D20(request)) => request.proficiency,
            other => panic!("a tool check is a d20 test: {other:?}"),
        };
    assert_eq!(proficiency(&sheet), Proficiency::None);
    sheet.tool_proficiencies = vec!["thieves_tools".to_owned()];
    sheet.skill_expertise = vec![Skill::SleightOfHand];
    assert_eq!(
        proficiency(&sheet),
        Proficiency::Proficient {
            bonus: sheet.proficiency_bonus
        }
    );
}

#[test]
fn a_reason_that_cannot_stand_is_never_offered() {
    // Host 40: a player moment has no narrator test to find unsuitable and nothing rolled here
    // yet, so neither reason is offered to be answered again and again.
    let schema = judge_schema(&player());
    let reasons = schema["properties"]["reason"]["enum"]
        .as_array()
        .expect("reason lists its keys")
        .clone();
    assert!(
        !reasons.contains(&json!("intent_unsuitable")),
        "{reasons:?}"
    );
    assert!(!reasons.contains(&json!("already_checked")), "{reasons:?}");
    assert!(reasons.contains(&json!("no_stakes")), "{reasons:?}");
    assert!(
        reasons.contains(&json!("uncertain_with_consequence")),
        "{reasons:?}"
    );
}

#[tokio::test]
async fn a_judge_that_keeps_answering_what_cannot_stand_gives_up_and_says_why() {
    // Host 40: 56 askings over 11 minutes. Past its attempts the check does not resolve: the
    // caller tells the player and offers the line again.
    let unsuitable = with(
        trivial_answer(),
        json!({"reason": "intent_unsuitable", "initiator": "player"}),
    );
    let table = table(vec![unsuitable; 6]).await;
    let error = judge_check(table.app(), &table.text, &player())
        .await
        .expect_err("no answer stands");
    assert!(
        matches!(
            error,
            CheckRouteError::AnswerRefused {
                cause: CheckError::NoIntentToRefuse,
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(table.calls.load(std::sync::atomic::Ordering::SeqCst), 4);
    let gave_up = table.lines_starting_with("PERSONA check_judge_gave_up");
    assert!(
        gave_up[0].starts_with(
            "PERSONA check_judge_gave_up character=gauntlet_warrior why=no_intent_to_refuse \
             attempts=4"
        ),
        "{gave_up:?}"
    );
    let told = table.facts_of(1)["previous_refusal"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(told.contains("give trivial_no_check"), "{told}");
}

#[test]
fn an_attack_on_someone_takes_their_armor_class_from_their_stat_block() {
    // Host 42: "I punch Mara in the arm" never resolved: the judge gave no dc_band. The target's
    // Armor Class is the rules data's (a commoner's is 10); the Unarmed Strike is sheet_tests'.
    let punch = with(
        athletics_answer(),
        json!({"kind": "attack_roll", "skill": null, "ability": null,
               "uses": "longsword", "attack_mode": "melee", "dc_band": null,
               "target_creature": "commoner"}),
    );
    let call = called(&punch);
    assert_eq!(call.target_ac, Some(10));
    assert_eq!(call.dc_band, None);
    let guard = with(punch.clone(), json!({"target_creature": "guard"}));
    assert_eq!(called(&guard).target_ac, Some(16));
    // No stat block named, a band guessed instead, or a stat block on a roll that is no attack.
    assert_eq!(
        refused(&with(punch.clone(), json!({"target_creature": null}))),
        CheckError::MissingField {
            field: AnswerField::TargetCreature
        }
    );
    assert_eq!(
        refused(&with(punch, json!({"dc_band": 10}))),
        CheckError::UnexpectedField {
            field: AnswerField::DcBand
        }
    );
    assert_eq!(
        refused(&with(
            athletics_answer(),
            json!({"target_creature": "commoner"})
        )),
        CheckError::UnexpectedField {
            field: AnswerField::TargetCreature
        }
    );
}

#[test]
fn physical_bounds_and_live_state_are_injected_into_judge_facts() {
    let mut request = player();
    request.action = Some("I leap across the 500-foot chasm.".to_owned());
    request.live_context = Some(LiveCheckContext {
        strength_score: Some(16),
        base_speed_ft: Some(30),
        fly_speed_ft: 0,
        exhaustion: 2,
        inventory: vec!["longsword".to_owned(), "hemp-rope".to_owned()],
        spells: vec!["shield".to_owned()],
        spell_slots: vec![(1, 2)],
        social_target_id: None,
        social_target_attitude: None,
        social_target_int: None,
        social_topic: None,
    });
    let facts = judge_facts(&request);
    assert_eq!(facts["character"]["physical_bounds"]["long_jump_ft"], 16);
    assert_eq!(facts["character"]["physical_bounds"]["high_jump_ft"], 6);
    assert_eq!(facts["character"]["physical_bounds"]["carry_lb"], 240);
    assert_eq!(facts["character"]["physical_bounds"]["lift_lb"], 480);
    assert_eq!(facts["character"]["physical_bounds"]["fly_speed_ft"], 0);
    assert_eq!(facts["character"]["physical_bounds"]["walk_speed_ft"], 20);
    assert_eq!(
        facts["character"]["physical_bounds"]["exhaustion_d20_penalty"],
        -4
    );
    assert_eq!(facts["character"]["live_state"]["exhaustion"], 2);
    assert_eq!(
        facts["character"]["live_state"]["inventory"][0],
        "longsword"
    );
    assert_eq!(facts["character"]["live_state"]["spells"][0], "shield");

    // 500-foot jump classified as physically_impossible returns no check, and attempting to call a
    // roll with physically_impossible feasibility is rejected.
    let impossible = with(
        trivial_answer(),
        json!({
            "feasibility": "physically_impossible",
            "reason": "physically_impossible"
        }),
    );
    let verdict = parse_verdict(&impossible, &request).expect("impossible stands");
    assert_eq!(verdict.feasibility, Feasibility::PhysicallyImpossible);
    assert_eq!(verdict.call, None);

    let bogus_roll = with(
        athletics_answer(),
        json!({"feasibility": "physically_impossible"}),
    );
    assert_eq!(
        parse_verdict(&bogus_roll, &request),
        Err(CheckError::FeasibilityMismatch {
            feasibility: Feasibility::PhysicallyImpossible,
            reason: CheckReason::UncertainWithConsequence,
        })
    );
}

#[test]
fn target_creature_is_locked_to_scene_creatures_when_provided() {
    let mut request = player();
    request.scene_creatures = vec!["bandit".to_owned()];
    let schema = judge_schema(&request);
    assert_eq!(
        schema["properties"]["target_creature"]["enum"],
        json!(["bandit", null])
    );

    let present_attack = with(
        athletics_answer(),
        json!({
            "kind": "attack_roll",
            "skill": null,
            "ability": null,
            "uses": "longsword",
            "attack_mode": "melee",
            "dc_band": null,
            "target_creature": "bandit"
        }),
    );
    assert_eq!(
        parse_verdict(&present_attack, &request)
            .expect("present creature stands")
            .call
            .unwrap()
            .target_ac,
        Some(12)
    );

    let absent_attack = with(present_attack, json!({"target_creature": "guard"}));
    assert_eq!(
        parse_verdict(&absent_attack, &request),
        Err(CheckError::TargetNotInScene {
            id: "guard".to_owned()
        })
    );
}

#[test]
fn socially_hesitant_requires_an_srd_influence_skill_and_unwilling_never_rolls() {
    let hesitant = with(
        athletics_answer(),
        json!({
            "feasibility": "socially_hesitant",
            "reason": "socially_hesitant",
            "ability": "charisma",
            "skill": "persuasion",
            "dc_band": 15
        }),
    );
    let verdict = parse_verdict(&hesitant, &player()).expect("hesitant persuasion stands");
    assert_eq!(verdict.feasibility, Feasibility::SociallyHesitant);
    assert_eq!(
        verdict.call.as_ref().unwrap().skill,
        Some(Skill::Persuasion)
    );

    // Non-Influence skill under socially_hesitant is refused.
    let bad_skill = with(
        hesitant,
        json!({"ability": "strength", "skill": "athletics"}),
    );
    assert_eq!(
        refused(&bad_skill),
        CheckError::UnsupportedSkill {
            skill: Skill::Athletics
        }
    );

    // Socially unwilling can never force a roll.
    let unwilling_roll = with(
        athletics_answer(),
        json!({"feasibility": "socially_unwilling"}),
    );
    assert_eq!(
        refused(&unwilling_roll),
        CheckError::FeasibilityMismatch {
            feasibility: Feasibility::SociallyUnwilling,
            reason: CheckReason::UncertainWithConsequence,
        }
    );
}

#[test]
fn non_proficient_armor_imposes_disadvantage_on_str_and_dex_d20_checks_only() {
    use super::judge::parse_verdict_with;

    let mut bare = player();
    bare.sheet.stealth_disadvantage = None;

    // STR AbilityCheck (Athletics): Disadvantage when carrying non-proficient armor (SRD p. 92).
    let str_check = parse_verdict_with(&athletics_answer(), &bare, true)
        .expect("stands")
        .call
        .expect("called");
    assert_eq!(
        (str_check.mode, str_check.grounds),
        (RollMode::Disadvantage, ModeGround::ArmorPenalty)
    );

    // DEX SavingThrow: Disadvantage when carrying non-proficient armor.
    let dex_save = with(
        athletics_answer(),
        json!({"kind": "saving_throw", "ability": "dexterity", "skill": null}),
    );
    let dex_call = parse_verdict_with(&dex_save, &bare, true)
        .expect("stands")
        .call
        .expect("called");
    assert_eq!(
        (dex_call.mode, dex_call.grounds),
        (RollMode::Disadvantage, ModeGround::ArmorPenalty)
    );

    // STR AttackRoll: Disadvantage when carrying non-proficient armor.
    let str_attack = with(
        athletics_answer(),
        json!({
            "kind": "attack_roll",
            "skill": null,
            "ability": "strength",
            "uses": "longsword",
            "attack_mode": "melee",
            "dc_band": null,
            "target_creature": "guard"
        }),
    );
    let attack_call = parse_verdict_with(&str_attack, &bare, true)
        .expect("stands")
        .call
        .expect("called");
    assert_eq!(
        (attack_call.mode, attack_call.grounds),
        (RollMode::Disadvantage, ModeGround::ArmorPenalty)
    );

    // CHA AbilityCheck (Persuasion): unaffected (stays Normal).
    let cha_check = with(
        athletics_answer(),
        json!({"ability": "charisma", "skill": "persuasion"}),
    );
    let cha_call = parse_verdict_with(&cha_check, &bare, true)
        .expect("stands")
        .call
        .expect("called");
    assert_eq!(
        (cha_call.mode, cha_call.grounds),
        (RollMode::Normal, ModeGround::None)
    );

    // Advantage (AllyHelp) + non-proficient armor Disadvantage cancel to Normal (SRD p. 8).
    let helped = with(
        athletics_answer(),
        json!({"mode": "advantage", "grounds": "ally_help"}),
    );
    let cancelled = parse_verdict_with(&helped, &bare, true)
        .expect("stands")
        .call
        .expect("called");
    assert_eq!(
        (cancelled.mode, cancelled.grounds),
        (RollMode::Normal, ModeGround::None)
    );
}
