//! Creation over the real rules: a golden session of two heroes (one built pick by pick, one by
//! "Surprise me"), the sheet in the shape the check judge reads, a created hero rolling a check
//! through the production rules adapter, and the `creation` verbs' grammar.
//! TODO(DEV-12): a route test over a running host (open, begin from a look-studio hero, choose,
//! start, sheet out=) through the services router.
use std::collections::BTreeMap;
use std::str::FromStr;
use std::sync::Arc;

use df_playground::pages::creation::{BuildChoose, BuildPick, BuildState};
use df_rules::roll::{Ability, DiceExpression, ModifierLabel, Skill};
use df_table::creation::{
    BuildDraft, CreationTable, CreationTransition, Derivation, HeroStart, SeatCreationState,
};
use df_table::identity::SeatId;
use df_table::machine::{CarryItem, Entry};

use super::cli::{CreationCommand, SeatStep, parse};
use super::desk::{summary_of, transition_line};
use super::rules::{HeroRules, hero_profile};
use super::view::creation_view;
use crate::adapters::{
    ActionBook, DfRulesOwner, DifficultyClass, EntropySource, RecordedDice, RulesCheckKit,
    RulesCheckReport, RulesCheckRequest, SeatRoster, SeededEntropy,
};
use crate::command::CommandError;

fn seat(number: u64) -> SeatId {
    SeatId::new(number)
}

fn hero(id: u64, name: &str, species: &str, class: &str) -> HeroStart {
    HeroStart {
        hero: id,
        name: name.to_owned(),
        species: species.to_owned(),
        class: class.to_owned(),
        portrait: None,
        public_story: Vec::new(),
    }
}

/// The picks that finish a Human Fighter Soldier begun from the look studio's species and class.
const FIGHTER_PICKS: [(&str, &str); 26] = [
    ("species-size", "medium"),
    ("human-skill", "perception"),
    ("versatile", "alert"),
    ("background", "soldier"),
    ("ability-method", "standard-array"),
    ("strength", "15"),
    ("dexterity", "14"),
    ("constitution", "13"),
    ("intelligence", "8"),
    ("wisdom", "10"),
    ("charisma", "12"),
    ("ability-increase", "two-and-one"),
    ("increase-two", "strength"),
    ("increase-one", "constitution"),
    ("class-skill-1", "survival"),
    ("class-skill-2", "acrobatics"),
    ("language-1", "dwarvish"),
    ("language-2", "giant"),
    ("alignment", "lawful-good"),
    ("class-equipment", "a"),
    ("background-equipment", "a"),
    ("fighting-style", "defense"),
    ("mastery-1", "greatsword"),
    ("mastery-2", "flail"),
    ("mastery-3", "longsword"),
    ("gaming-set", "dice"),
];

fn two_seats() -> CreationTable {
    CreationTable::enter(&Entry::carrying(vec![
        CarryItem::Seat(seat(1)),
        CarryItem::Seat(seat(2)),
    ]))
    .expect("enters")
}

fn sheet_of(table: &CreationTable, at: SeatId) -> serde_json::Value {
    match &table.seat(at).expect("in creation").derivation {
        Some(Derivation::Complete { sheet, .. }) => sheet.as_value().clone(),
        other => panic!("seat {at} has no sheet: {other:?}"),
    }
}

/// The fighter built pick by pick, as the dev CLI does it.
fn built_fighter() -> CreationTable {
    let mut table = two_seats();
    table
        .begin(
            seat(1),
            hero(11, "Mara Vell", "human", "fighter"),
            &HeroRules,
        )
        .expect("begins");
    for (slot, option) in FIGHTER_PICKS {
        table
            .choose(seat(1), slot, option, &HeroRules)
            .expect("chooses");
    }
    table
}

#[test]
fn a_golden_creation_session_derives_both_heroes_and_writes_its_lines() {
    let mut table = two_seats();
    let mut lines = Vec::new();
    let mut log = |transition: CreationTransition, slot: Option<&str>| {
        lines.push(transition_line(&transition, slot));
    };
    log(
        table
            .begin(
                seat(1),
                hero(11, "Mara Vell", "human", "fighter"),
                &HeroRules,
            )
            .expect("begins"),
        None,
    );
    log(
        table
            .begin(
                seat(2),
                hero(12, "Odo Brask", "dwarf", "wizard"),
                &HeroRules,
            )
            .expect("begins"),
        None,
    );
    for (slot, option) in &FIGHTER_PICKS[..25] {
        table
            .choose(seat(1), slot, option, &HeroRules)
            .expect("chooses");
    }
    let (slot, option) = FIGHTER_PICKS[25];
    log(
        table
            .choose(seat(1), slot, option, &HeroRules)
            .expect("chooses"),
        Some(slot),
    );
    let mut entropy = SeededEntropy::new(7);
    let mut pick = |count: usize| {
        usize::try_from(entropy.next_u64() % u64::try_from(count).unwrap_or(1)).unwrap_or(0)
    };
    log(
        table
            .surprise(seat(2), &HeroRules, &mut pick)
            .expect("surprises"),
        None,
    );
    log(table.submit(seat(1)).expect("submits"), None);
    log(table.submit(seat(2)).expect("submits"), None);
    log(table.reopen(seat(2)).expect("reopens"), None);
    log(table.submit(seat(2)).expect("submits again"), None);
    let wizard_marks = match &table.seat(seat(2)).expect("seated").derivation {
        Some(Derivation::Complete { marks, .. }) => marks.len(),
        other => panic!("the wizard is derived: {other:?}"),
    };
    assert_eq!(
        lines,
        [
            "CREATION transition seat=1 cause=begin from=drafting to=drafting issues=15 marks=0"
                .to_owned(),
            // A Wizard also asks for 3 cantrips, 6 spellbook spells and 4 prepared ones.
            "CREATION transition seat=2 cause=begin from=drafting to=drafting issues=21 marks=0"
                .to_owned(),
            "CREATION transition seat=1 cause=choose slot=gaming-set from=drafting to=reviewing \
                issues=0 marks=3"
                .to_owned(),
            format!(
                "CREATION transition seat=2 cause=surprise from=drafting to=reviewing issues=0 \
                    marks={wizard_marks}"
            ),
            "CREATION transition seat=1 cause=submit from=reviewing to=ready issues=0 marks=3"
                .to_owned(),
            format!(
                "CREATION transition seat=2 cause=submit from=reviewing to=ready issues=0 \
                    marks={wizard_marks}"
            ),
            format!(
                "CREATION transition seat=2 cause=reopen from=ready to=reviewing issues=0 \
                    marks={wizard_marks}"
            ),
            format!(
                "CREATION transition seat=2 cause=submit from=reviewing to=ready issues=0 \
                    marks={wizard_marks}"
            ),
        ]
    );
    let outcome = table.start().expect("every seat is ready");
    let summary: Vec<_> = outcome
        .heroes
        .iter()
        .map(|output| {
            let sheet = output.sheet.as_value();
            (
                output.seat,
                sheet["id"].clone(),
                sheet["species"].clone(),
                sheet["class"].clone(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                seat(1),
                serde_json::json!("hero-11"),
                serde_json::json!("Human"),
                serde_json::json!("Fighter")
            ),
            (
                seat(2),
                serde_json::json!("hero-12"),
                serde_json::json!("Dwarf"),
                serde_json::json!("Wizard")
            ),
        ]
    );
    let fighter = outcome.heroes[0].sheet.as_value();
    assert_eq!(fighter["hit_points"]["maximum"], 12);
    assert_eq!(fighter["armor_class"]["value"], 17);
    let wizard = outcome.heroes[1].sheet.as_value();
    assert!(
        !outcome.heroes[1]
            .marks
            .iter()
            .any(|mark| mark.subject == "Spellcasting"),
        "the wizard's spellcasting is in play"
    );
    assert_eq!(wizard["feature_status"]["spellcasting"], "in_play");
    // Arcane Recovery has no hosted action yet (#1960) and Ritual Adept needs a cast (#1850):
    // the sheet says so.
    for feature in ["arcane_recovery", "ritual_adept"] {
        assert_eq!(
            wizard["feature_status"][feature], "not_applied",
            "{feature}"
        );
    }
    assert_eq!(wizard["spellcasting"]["ability"], "int");
    assert_eq!(
        wizard["spellcasting"]["spells"].as_array().map(Vec::len),
        Some(9)
    );
    assert!(wizard["class_features"]["second_wind"].is_null());
}

#[test]
fn the_derived_sheet_reads_in_the_check_judges_file_shape() {
    let sheet = sheet_of(&built_fighter(), seat(1));
    assert_eq!(sheet["id"], "hero-11");
    assert_eq!(sheet["proficiency_bonus"], 2);
    for short in ["str", "dex", "con", "int", "wis", "cha"] {
        assert!(sheet["ability_modifiers"][short].is_i64(), "{short}");
    }
    for short in sheet["saving_throw_proficiencies"]
        .as_array()
        .expect("a list")
    {
        assert!(matches!(short.as_str(), Some("str" | "con")));
    }
    for key in sheet["skill_proficiencies"]
        .as_object()
        .expect("a map")
        .keys()
    {
        assert!(Skill::from_key(key).is_some(), "{key} is a skill key");
    }
    assert!(sheet["initiative_modifier"]["value"].is_i64());
    for attack in sheet["attacks"].as_array().expect("a list") {
        assert!(matches!(
            attack["kind"].as_str(),
            Some("melee" | "melee_or_thrown" | "ranged")
        ));
        assert!(matches!(attack["ability"].as_str(), Some("str" | "dex")));
        let damage = attack["damage"].as_str().expect("damage text");
        assert!(DiceExpression::from_str(damage).is_ok(), "{damage}");
    }
    for healing in sheet["healing"].as_array().expect("a list") {
        let dice = healing["dice"].as_str().expect("dice text");
        assert!(DiceExpression::from_str(dice).is_ok(), "{dice}");
        let label = healing["bonus_label"].as_str().expect("a label");
        assert!(ModifierLabel::from_key(label).is_some(), "{label}");
    }
    assert_eq!(sheet["critical_range"], serde_json::json!([20]));
    assert!(
        sheet["equipment"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
    );
}

#[test]
fn a_hero_made_by_the_creation_steps_rolls_a_check_through_the_rules_adapter() {
    let table = built_fighter();
    let creation = table.seat(seat(1)).expect("in creation");
    let hero = creation.hero.clone().expect("begun");
    let sheet = HeroRules::sheet(&hero, &creation.draft).expect("a legal build");
    let roster = SeatRoster::default()
        .with_hero(seat(1), hero_profile(&sheet).expect("a valid profile"))
        .expect("one hero");
    let kit = RulesCheckKit::new(
        Arc::new(DfRulesOwner::new(roster, ActionBook::default())),
        Arc::new(RecordedDice::seeded(3)),
    );
    let report = kit
        .run(&RulesCheckRequest {
            skill: Skill::Athletics,
            actor: 1,
            dc: Some(DifficultyClass::new(12).expect("a DC")),
        })
        .expect("the check resolves");
    let RulesCheckReport::Resolved {
        ability,
        facts,
        draws,
        ..
    } = report
    else {
        panic!("the check was declined: {report:?}");
    };
    assert_eq!(ability, Ability::Strength);
    assert_eq!(draws.len(), 1);
    let fact = |label: &str| {
        facts
            .iter()
            .find(|fact| fact.label == label)
            .map(|fact| fact.amount)
    };
    // Strength 17 (+3) and the Soldier's Athletics proficiency (+2).
    assert_eq!(fact("ability_bonus"), Some(3));
    assert_eq!(fact("proficiency_bonus"), Some(2));
    let natural = fact("natural_die").expect("a d20 face");
    assert_eq!(fact("total"), Some(natural + 5));
}

#[test]
fn the_build_draft_holds_the_species_and_class_the_look_studio_started() {
    let mut table = two_seats();
    table
        .begin(
            seat(2),
            hero(12, "Odo Brask", "dwarf", "wizard"),
            &HeroRules,
        )
        .expect("begins");
    let creation = table.seat(seat(2)).expect("in creation");
    assert_eq!(creation.state, SeatCreationState::Drafting);
    assert_eq!(
        creation.draft,
        BuildDraft::new(BTreeMap::from([
            ("class".to_owned(), "wizard".to_owned()),
            ("species".to_owned(), "dwarf".to_owned()),
        ]))
        .expect("a small draft")
    );
}

#[test]
fn the_creation_verbs_read_their_words() {
    let words = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(
        parse(&words("choose 1 class-skill-1 survival")),
        Ok(CreationCommand::Step {
            seat: 1,
            step: SeatStep::Choose(BuildChoose {
                picks: vec![BuildPick {
                    slot: "class-skill-1".to_owned(),
                    option: "survival".to_owned(),
                }],
                clear: Vec::new(),
            }),
        })
    );
    assert_eq!(
        parse(&words("sheet 2 out=artifacts/tmp/hero.sheet.json")),
        Ok(CreationCommand::Sheet {
            seat: 2,
            out: Some("artifacts/tmp/hero.sheet.json".into()),
        })
    );
    assert_eq!(
        parse(&words("surprise 3")),
        Ok(CreationCommand::Step {
            seat: 3,
            step: SeatStep::Surprise,
        })
    );
    assert!(matches!(
        parse(&words("begin one")),
        Err(CommandError::BadChoice { .. })
    ));
    assert!(matches!(
        parse(&words("sheet 2 to=x")),
        Err(CommandError::BadChoice { .. })
    ));
    assert!(matches!(
        parse(&words("make 1")),
        Err(CommandError::Usage(_))
    ));
}

#[test]
fn a_seat_is_shown_its_build_with_the_because_lines_and_the_sheet_in_numbers() {
    let table = built_fighter();
    let view = creation_view(table.seat(seat(1)));
    assert_eq!(view.state, BuildState::Reviewing);
    let background = view
        .groups
        .iter()
        .find(|group| group.id == "background")
        .expect("the background is asked");
    assert!(background.because.is_some());
    // The four backgrounds of SRD 5.2.1 are offered, each playable; the others are not offered.
    let offered: Vec<_> = background
        .options
        .iter()
        .map(|option| option.id.as_str())
        .collect();
    assert_eq!(offered, ["acolyte", "criminal", "sage", "soldier"]);
    assert!(
        background
            .options
            .iter()
            .all(|option| option.not_in_play.is_none())
    );
    let sheet = view.sheet.expect("a legal build has its sheet");
    assert_eq!((sheet.hit_points, sheet.armor_class), (12, 17));
    let athletics = sheet
        .skills
        .iter()
        .find(|skill| skill.name == "Athletics")
        .expect("every skill is listed");
    assert_eq!(
        (athletics.bonus, athletics.source.as_deref()),
        (5, Some("Soldier background"))
    );
    assert!(sheet.abilities[0].save_proficient);
    assert_eq!(creation_view(None), Default::default());
}

#[test]
fn the_party_card_reads_a_built_heroes_hit_points_and_armor_class_by_character_id() {
    let table = built_fighter();
    let summary = summary_of(&table, "hero-11").expect("seat 1 built hero 11");
    assert_eq!(
        (
            summary.hero_id,
            summary.max_hp,
            summary.current_hp,
            summary.armor_class
        ),
        (11, 12, 12, 17)
    );
    assert_eq!(summary_of(&table, "hero-12"), None);
    assert_eq!(summary_of(&table, "danny"), None);
}

#[test]
fn a_submitted_build_starts_whole_and_its_vitals_are_kept_until_the_build_changes() {
    use df_rules::hero::VitalsChange;

    use super::store::HeroStates;
    use super::vitals::settle_vitals;
    let table = built_fighter();
    let mut heroes = HeroStates::new();
    assert!(settle_vitals(&mut heroes, &table, 11));
    let whole = heroes[&11].vitals.clone();
    assert_eq!((whole.current_hp, whole.max_hp), (12, 12));
    let hurt = whole
        .apply(&VitalsChange::Damage { amount: 5 })
        .expect("damage applies");
    heroes.get_mut(&11).expect("kept").vitals = hurt;
    assert!(
        !settle_vitals(&mut heroes, &table, 11),
        "the same build keeps its vitals"
    );
    assert_eq!(heroes[&11].vitals.current_hp, 7);
    assert!(
        !settle_vitals(&mut heroes, &table, 99),
        "no build, no vitals"
    );
}

#[test]
fn a_take_back_stays_empty_through_the_fill_until_the_player_picks_again() {
    let mut table = two_seats();
    let mut pick = |count: usize| count / 3;
    table
        .begin(
            seat(1),
            hero(41, "Ida Quell", "human", "wizard"),
            &HeroRules,
        )
        .expect("begins");
    table.fill(seat(1), &HeroRules, &mut pick).expect("fills");
    let rolled = table
        .seat(seat(1))
        .expect("in creation")
        .draft
        .picks()
        .clone();
    assert!(rolled.contains_key("cantrip-2"));
    // The quick hero rolls only a background in play (SRD 5.2.1 prints four).
    assert!(matches!(
        rolled.get("background").map(String::as_str),
        Some("acolyte" | "criminal" | "sage" | "soldier")
    ));
    let taken_back = table
        .clear(seat(1), "cantrip-2", &HeroRules)
        .expect("clears");
    assert_eq!(
        (taken_back.to, taken_back.issues),
        (Some(SeatCreationState::Drafting), 1)
    );
    let filled = table.fill(seat(1), &HeroRules, &mut pick).expect("fills");
    assert_eq!(
        (filled.to, filled.issues),
        (Some(SeatCreationState::Drafting), 1)
    );
    let draft = &table.seat(seat(1)).expect("in creation").draft;
    assert!(!draft.picks().contains_key("cantrip-2"));
    assert!(draft.cleared().contains("cantrip-2"));
    let picked = table
        .choose(seat(1), "cantrip-2", "fire-bolt", &HeroRules)
        .expect("chooses");
    assert_eq!(picked.to, Some(SeatCreationState::Reviewing));
    table.fill(seat(1), &HeroRules, &mut pick).expect("fills");
    let draft = &table.seat(seat(1)).expect("in creation").draft;
    assert_eq!(
        draft.picks().get("cantrip-2").map(String::as_str),
        Some("fire-bolt")
    );
    assert!(draft.cleared().is_empty());
}

/// The picks of a hero of `species` and `class` with `chosen` set, the rest filled by the rules.
fn rolled(species: &str, class: &str, chosen: &[(&str, &str)]) -> BTreeMap<String, String> {
    let mut start: BTreeMap<String, String> = [("species", species), ("class", class)]
        .into_iter()
        .chain(chosen.iter().copied())
        .map(|(slot, option)| (slot.to_owned(), option.to_owned()))
        .collect();
    start.insert("background".to_owned(), "sage".to_owned());
    df_rules::hero::fill_build(&start, &Default::default(), &mut |count| count / 2)
        .expect("a fill of legal picks")
}

#[test]
fn the_check_profile_adds_what_the_sheets_skill_total_adds() {
    // A Thaumaturge's Wisdom bonus and a Rogue's Expertise are in the sheet's totals; the live
    // check profile must add the same numbers; the phone's own roll path is tested in
    // `persona::check::seat_roll_tests`.
    let heroes = [
        rolled("dwarf", "cleric", &[("divine-order", "thaumaturge")]),
        rolled("elf", "druid", &[("primal-order", "magician")]),
        rolled("human", "rogue", &[("species-size", "medium")]),
        rolled("orc", "fighter", &[]),
    ];
    let mut order_bonus_seen = false;
    let mut expertise_seen = false;
    for picks in heroes {
        let sheet = df_rules::hero::derive_hero("hero-1", "Brin", &picks).expect("a legal build");
        order_bonus_seen |= sheet.class_features.contains_key("divine_order")
            && picks.get("divine-order").map(String::as_str) == Some("thaumaturge");
        expertise_seen |= !sheet.expertise.is_empty();
        let profile = hero_profile(&sheet).expect("a valid profile");
        for &skill in Skill::ALL {
            let bonus = profile.skill_bonus(skill);
            let live = i16::from(bonus.ability_modifier) + i16::from(bonus.proficiency_bonus);
            assert_eq!(
                live,
                i16::from(sheet.skills[skill.key()]),
                "{} of the {} {}",
                skill.key(),
                sheet.species,
                sheet.class
            );
        }
    }
    assert!(order_bonus_seen, "a Thaumaturge was checked");
    assert!(expertise_seen, "a hero with Expertise was checked");
}

#[test]
fn a_tome_warlocks_phone_counts_only_the_warlocks_own_prepared_spells() {
    let picks = rolled("human", "warlock", &[("invocation", "pact-of-the-tome")]);
    let sheet = df_rules::hero::derive_hero("hero-1", "Brin", &picks).expect("a legal build");
    let view = super::view::sheet_view(&sheet);
    let casting = view.spellcasting.expect("a Warlock casts");
    let counted = casting.spells.iter().filter(|spell| spell.counted).count();
    assert_eq!(
        counted,
        usize::from(casting.prepared_max),
        "2 of 2, never 4 of 2"
    );
    let book: Vec<_> = casting
        .spells
        .iter()
        .filter(|spell| spell.granted_by.as_deref() == Some("Feature"))
        .collect();
    assert_eq!(book.len(), 5);
    assert!(
        book.iter()
            .all(|spell| !spell.counted && spell.restriction.is_some() && spell.ability.is_some())
    );
}

#[test]
fn a_spell_granted_by_a_feat_names_the_ability_it_casts_with() {
    let picks = rolled("human", "cleric", &[]);
    let sheet = df_rules::hero::derive_hero("hero-1", "Brin", &picks).expect("a legal build");
    let view = super::view::sheet_view(&sheet);
    let casting = view.spellcasting.expect("a Cleric casts");
    let from_feat: Vec<_> = casting
        .spells
        .iter()
        .filter(|spell| spell.granted_by.as_deref() == Some("Feat"))
        .collect();
    assert!(!from_feat.is_empty(), "the Sage's Magic Initiate");
    assert!(from_feat.iter().all(|spell| spell.ability.is_some()));
    assert!(
        casting
            .spells
            .iter()
            .filter(|spell| spell.granted_by.is_none())
            .all(|spell| spell.ability.is_none() && spell.restriction.is_none())
    );
}

#[cfg(feature = "dev-surfaces")]
#[tokio::test]
async fn a_record_under_another_catalog_is_derived_again_logged_once_and_saved_with_it() {
    use crate::test_support::{STARTER_FILES, start};
    let running = start(&STARTER_FILES).await;
    let app = &running.state;
    let mut table = two_seats();
    table.set_catalog("srd-manifest r0 #0000000000000000".to_owned());
    super::store::change(app, move |_| Ok((table, ())))
        .await
        .expect("the record is written");
    let lines = |app: &crate::state::AppState| -> Vec<String> {
        app.log()
            .newest(1_000)
            .iter()
            .map(|event| event.text.clone())
            .filter(|text| text.starts_with("CREATION catalog_changed"))
            .collect()
    };
    assert!(
        lines(app).is_empty(),
        "a record just written is not changed"
    );
    let loaded = super::store::load(app)
        .await
        .expect("loads")
        .expect("a record");
    let now = df_rules::srd::ruleset().identity().to_string();
    assert_eq!(loaded.catalog(), Some(now.as_str()));
    let written = lines(app);
    assert_eq!(written.len(), 1, "{written:?}");
    assert!(
        written[0].contains("from=srd-manifest r0") && written[0].contains(&format!("to={now}"))
    );
    // Reading does not save: the next step still sees the old catalog, but the same change is not
    // written twice; it saves the record under the new catalog, and from then on none is logged.
    super::store::change(app, |table| Ok((table.expect("a record"), ())))
        .await
        .expect("the step runs");
    assert_eq!(lines(app).len(), 1);
    super::store::load(app).await.expect("loads");
    assert_eq!(lines(app).len(), 1);
    let saved = super::store::load(app)
        .await
        .expect("loads")
        .expect("a record");
    assert_eq!(saved.catalog(), Some(now.as_str()));
    // A table a step makes afresh is saved with the catalog too.
    super::store::change(app, |_| Ok((two_seats(), ())))
        .await
        .expect("the step runs");
    let fresh = super::store::load(app)
        .await
        .expect("loads")
        .expect("a record");
    assert_eq!(fresh.catalog(), Some(now.as_str()));
}

#[cfg(feature = "dev-surfaces")]
#[tokio::test]
async fn claiming_the_start_checks_readiness_and_marks_the_table_started_in_one_step() {
    use super::desk::{StartClaim, claim_start_with as claim_start, release_start};
    use crate::test_support::{STARTER_FILES, start};
    let running = start(&STARTER_FILES).await;
    let app = &running.state;
    let claim = |claim: StartClaim| match claim {
        StartClaim::NoTable => "no table",
        StartClaim::Waits(_) => "waits",
        StartClaim::Claimed(_) => "claimed",
    };
    assert_eq!(
        claim(claim_start(app, true).await.expect("reads")),
        "no table"
    );
    // Two seats still drafting: the start waits, and nothing is marked started.
    super::store::change(app, |_| Ok((two_seats(), ())))
        .await
        .expect("the record is written");
    assert_eq!(claim(claim_start(app, true).await.expect("reads")), "waits");
    let table = super::store::load(app)
        .await
        .expect("loads")
        .expect("a record");
    assert!(!table.is_started());
    // A finished build is claimed, the table is started in the same step, and a phone can no
    // longer edit a draft; releasing the claim opens the table again.
    let mut ready = built_fighter();
    ready.leave(seat(2));
    ready.submit(seat(1)).expect("submits");
    super::store::change(app, move |_| Ok((ready, ())))
        .await
        .expect("the record is written");
    assert_eq!(
        claim(claim_start(app, true).await.expect("claims")),
        "claimed"
    );
    let table = super::store::load(app)
        .await
        .expect("loads")
        .expect("a record");
    assert!(table.is_started());
    assert_eq!(
        claim(claim_start(app, true).await.expect("reads")),
        "waits",
        "claimed once"
    );
    release_start(app).await.expect("released");
    let table = super::store::load(app)
        .await
        .expect("loads")
        .expect("a record");
    assert!(!table.is_started());
}

#[cfg(feature = "dev-surfaces")]
#[tokio::test]
async fn a_phone_request_while_the_lobby_start_holds_creation_never_reopens_it() {
    use super::desk::{StartClaim, claim_start_with as claim_start, ensure, release_start};
    use crate::test_support::{STARTER_FILES, start};
    let running = start(&STARTER_FILES).await;
    let app = &running.state;
    let mut ready = built_fighter();
    ready.leave(seat(2));
    ready.submit(seat(1)).expect("submits");
    super::store::change(app, move |_| Ok((ready, ())))
        .await
        .expect("the record is written");
    assert!(matches!(
        claim_start(app, true).await.expect("claims"),
        StartClaim::Claimed(_)
    ));
    // Between the claim and the lobby's commit the lobby still reads as gathering: a phone's
    // request (every build step runs `ensure` with that reading) must leave the table claimed.
    let table = super::store::load(app)
        .await
        .expect("loads")
        .expect("a record");
    assert!(table.is_started() && table.is_claimed());
    let mut lines = Vec::new();
    let refused = ensure(
        Some(table),
        seat(1),
        hero(11, "Mara Vell", "human", "fighter"),
        (true, super::desk::CLAIM_LEASE_MS),
        &mut lines,
    );
    assert!(
        matches!(refused, Err(df_table::creation::CreationError::Started)),
        "the request is refused, not reopened: {refused:?}"
    );
    assert!(
        !lines.iter().any(|line| line.contains("reopened")),
        "{lines:?}"
    );
    // A phone taking its build back is refused while the claim stands.
    let reopened = super::desk::reopen_after_unready(app, 1).await;
    let table = super::store::load(app)
        .await
        .expect("loads")
        .expect("a record");
    assert!(table.is_started(), "{reopened:?}");
    // The lobby declining releases the claim; a committed start ends it and a later gathering
    // reopens the table.
    release_start(app).await.expect("released");
    let table = super::store::load(app)
        .await
        .expect("loads")
        .expect("a record");
    assert!(!table.is_started() && !table.is_claimed());
}

#[cfg(feature = "dev-surfaces")]
#[tokio::test]
async fn a_claim_whose_lobby_never_committed_is_recovered_and_one_that_did_is_ended() {
    use super::desk::{CLAIM_LEASE_MS, StartClaim, claim_start_with, ensure};
    use crate::test_support::{STARTER_FILES, start};
    let running = start(&STARTER_FILES).await;
    let app = &running.state;
    let claimed_long_ago = |at_ms: u64| {
        let mut table = built_fighter();
        table.leave(seat(2));
        table.submit(seat(1)).expect("submits");
        table.start().expect("starts");
        table.set_claimed(at_ms);
        table
    };
    let me = hero(11, "Mara Vell", "human", "fighter");
    // The host stopped between the claim and the lobby's commit: the record says claimed, the
    // lobby still gathers. Inside the lease the claim stands; past it the table is open again.
    let mut lines = Vec::new();
    let fresh = ensure(
        Some(claimed_long_ago(1_000)),
        seat(1),
        me.clone(),
        (true, 1_000 + CLAIM_LEASE_MS),
        &mut lines,
    );
    assert!(matches!(
        fresh,
        Err(df_table::creation::CreationError::Started)
    ));
    let recovered = ensure(
        Some(claimed_long_ago(1_000)),
        seat(1),
        me.clone(),
        (true, 1_000 + CLAIM_LEASE_MS + 1),
        &mut lines,
    )
    .expect("the table is open again");
    assert!(!recovered.is_started() && !recovered.is_claimed());
    assert!(
        lines.iter().any(|line| line.contains("claim_recovered")),
        "{lines:?}"
    );
    // A lobby that committed: the claim ends (play has the table, so a phone's build step is
    // refused as started, as after any start).
    let mut lines = Vec::new();
    let committed = ensure(
        Some(claimed_long_ago(1_000)),
        seat(1),
        me,
        (false, 1_001),
        &mut lines,
    );
    assert!(matches!(
        committed,
        Err(df_table::creation::CreationError::Started)
    ));
    assert!(
        lines.iter().any(|line| line.contains("claim_ended")),
        "{lines:?}"
    );
    // A second Start after the interruption is not stranded on the stale claim.
    let stale = claimed_long_ago(1);
    super::store::change(app, move |_| Ok((stale, ())))
        .await
        .expect("the record is written");
    assert!(matches!(
        claim_start_with(app, true).await.expect("claims"),
        StartClaim::Claimed(_)
    ));
}

#[cfg(feature = "dev-surfaces")]
#[tokio::test]
async fn start_launches_only_claimed_heroes_and_committed_claim_survives_in_record() {
    use super::desk::{
        StartClaim, claim_start_with, end_launch, ensure, mark_committed, party_matches,
        start_committed,
    };
    use crate::seat::book::{Holder, SeatRecord};
    use crate::seat::key::KeyHash;
    use crate::test_support::{STARTER_FILES, start};
    let running = start(&STARTER_FILES).await;
    let app = &running.state;
    let mut ready = built_fighter();
    ready.leave(seat(2));
    ready.submit(seat(1)).expect("submits");
    super::store::change(app, move |_| Ok((ready, ())))
        .await
        .expect("the record is written");
    assert!(matches!(
        claim_start_with(app, true).await.expect("claims"),
        StartClaim::Claimed(_)
    ));
    let party_of = |hero: u64| {
        vec![SeatRecord {
            key: KeyHash::of("seat-key"),
            seat: 1,
            holder: Holder::Guest,
            name: "Mara".to_owned(),
            joined_ms: 0,
            last_seen_ms: 0,
            hero: Some(hero),
            persona: None,
            account_id: None,
        }]
    };
    // The party the Start read names the hero creation claimed; another hero is not launched.
    assert!(party_matches(app, &party_of(11)).await);
    assert!(!party_matches(app, &party_of(12)).await);
    // The lobby committed and the host stopped before the launch: the committed phase is in the
    // saved record and no build step clears it.
    assert!(!start_committed(app).await);
    mark_committed(app, vec![(1, 11)]).await.expect("recorded");
    assert!(start_committed(app).await);
    let table = super::store::load(app)
        .await
        .expect("loads")
        .expect("a record");
    let mut lines = Vec::new();
    let held = ensure(
        Some(table),
        seat(1),
        hero(11, "Mara Vell", "human", "fighter"),
        (false, u64::MAX),
        &mut lines,
    );
    assert!(held.is_err());
    assert!(
        lines.iter().any(|line| line.contains("claim_pending")),
        "{lines:?}"
    );
    assert!(start_committed(app).await, "still pending in the record");
    // The relaunch ends it.
    end_launch(app).await;
    assert!(!start_committed(app).await);
}

#[cfg(feature = "dev-surfaces")]
#[tokio::test]
async fn commit_intent_before_lobby_commit_is_released_when_lobby_never_committed() {
    use super::desk::{
        StartClaim, claim_start_with, mark_committed, release_start, start_committed,
    };
    use crate::test_support::{STARTER_FILES, start};
    let running = start(&STARTER_FILES).await;
    let app = &running.state;
    let mut ready = built_fighter();
    ready.leave(seat(2));
    ready.submit(seat(1)).expect("submits");
    super::store::change(app, move |_| Ok((ready, ())))
        .await
        .expect("the record is written");
    assert!(matches!(
        claim_start_with(app, true).await.expect("claims"),
        StartClaim::Claimed(_)
    ));
    // The intent is written first; the host stops before the lobby commits. The next Start finds
    // the intent with the lobby still gathering and releases it: nothing stays committed, and the
    // table can be claimed again by a new Start.
    mark_committed(app, vec![(1, 11)])
        .await
        .expect("the intent is recorded");
    assert!(start_committed(app).await);
    release_start(app).await.expect("released");
    assert!(!start_committed(app).await);
    let table = super::store::load(app)
        .await
        .expect("loads")
        .expect("a record");
    assert!(!table.is_started() && !table.is_claimed());
    assert!(matches!(
        claim_start_with(app, true).await.expect("claims again"),
        StartClaim::Claimed(_)
    ));
}

#[cfg(feature = "dev-surfaces")]
#[tokio::test]
async fn a_live_commit_intent_belongs_to_its_start_and_names_the_party_it_launches() {
    use super::desk::{
        StartClaim, claim_start_with, intent_party, mark_committed, release_start,
        start_intent_stale,
    };
    use crate::test_support::{STARTER_FILES, start};
    let running = start(&STARTER_FILES).await;
    let app = &running.state;
    let mut ready = built_fighter();
    ready.leave(seat(2));
    ready.submit(seat(1)).expect("submits");
    super::store::change(app, move |_| Ok((ready, ())))
        .await
        .expect("the record is written");
    assert!(matches!(
        claim_start_with(app, true).await.expect("claims"),
        StartClaim::Claimed(_)
    ));
    mark_committed(app, vec![(1, 11)])
        .await
        .expect("the intent is recorded");
    // A second Start observing the intent finds it live (inside its lease): not stale, so it may
    // not release it; and the party it launches is exactly the one recorded.
    assert!(!start_intent_stale(app).await);
    assert_eq!(intent_party(app).await, vec![(1, 11)]);
    assert!(matches!(
        claim_start_with(app, true).await.expect("reads"),
        StartClaim::Waits(_)
    ));
    // Only an intent past its lease (a host that stopped) is stale.
    let mut table = super::store::load(app)
        .await
        .expect("loads")
        .expect("a record");
    table.set_committed(vec![(1, 11)], 1);
    super::store::change(app, move |_| Ok((table, ())))
        .await
        .expect("the record is written");
    assert!(start_intent_stale(app).await);
    release_start(app).await.expect("released");
    assert!(intent_party(app).await.is_empty());
}

#[tokio::test]
async fn a_catalog_migration_leaves_the_lobby_reconciliation_pending_in_the_saved_record() {
    use crate::test_support::{STARTER_FILES, start};
    let running = start(&STARTER_FILES).await;
    let app = &running.state;
    let mut table = two_seats();
    table.set_catalog("srd-manifest r0 (old) m0 #0000000000000000".to_owned());
    super::store::change(app, move |_| Ok((table, ())))
        .await
        .expect("the record is written");
    // The read migrates and saves nothing by itself; the next step writes the record: the pending
    // reconciliation is in the file, so a restart (a new process reading it) still finds it.
    super::store::change(app, |table| Ok((table.expect("a record"), ())))
        .await
        .expect("the step runs");
    let after_restart = super::store::load(app)
        .await
        .expect("loads")
        .expect("a record");
    assert!(!after_restart.lobby_pending().is_empty());
    // The reconciliation settles only when every seat is verified not ready: the record's marker
    // follows what the event says, never ahead of it.
    super::desk::reconcile_lobby(app).await;
    let still = super::store::load(app)
        .await
        .expect("loads")
        .expect("a record");
    let lines: Vec<String> = app
        .log()
        .newest(1_000)
        .iter()
        .map(|event| event.text.clone())
        .filter(|text| text.starts_with("CREATION lobby_unreadied"))
        .collect();
    let complete = lines.iter().any(|line| line.ends_with("complete=true"));
    assert_eq!(still.lobby_pending().is_empty(), complete, "{lines:?}");
}

#[tokio::test]
async fn a_lobby_ready_is_for_the_hero_the_seat_is_bound_to() {
    use crate::seat::book::Holder;
    use crate::seat::key::KeyHash;
    use crate::test_support::{STARTER_FILES, start};
    let running = start(&STARTER_FILES).await;
    let app = &running.state;
    let key = KeyHash::of("seat-key-for-the-ready-binding-test");
    let (first, second) = {
        let mut open = app.seats().open().await.expect("opens the book");
        open.books().seat(&key, 1, Holder::Guest, "Ann", 0);
        let first = open
            .books()
            .add_hero(1, "Mara", "human", "fighter")
            .unwrap()
            .id;
        let second = open
            .books()
            .add_hero(1, "Brin", "dwarf", "cleric")
            .unwrap()
            .id;
        open.books().choose_hero(&key, first).unwrap();
        (first, second)
    };
    let mut table = two_seats();
    table
        .begin(seat(1), hero(first, "Mara", "human", "fighter"), &HeroRules)
        .expect("begins");
    super::store::change(app, move |_| Ok((table, ())))
        .await
        .expect("the record is written");
    assert!(super::desk::ready_bound(app, 1).await);
    // A locked-in hero is built in creation: its lobby Ready stands only while its build is Ready
    // (a Reopen since the lobby's check is not ready).
    {
        let mut open = app.seats().open().await.expect("opens the book");
        open.books().lock_hero(first, None, None).unwrap();
    }
    assert!(!super::desk::ready_bound(app, 1).await);
    // The seat switches hero: a Ready published for the first is not for the one it plays now.
    {
        let mut open = app.seats().open().await.expect("opens the book");
        open.books().choose_hero(&key, second).unwrap();
    }
    assert!(!super::desk::ready_bound(app, 1).await);
}

/// After a catalog migration a seat that submitted its build again has a fresh Ready: the
/// reconciliation still pending for the other seats never takes it back.
#[tokio::test]
async fn a_ready_given_after_a_catalog_migration_is_never_taken_back_by_its_reconciliation() {
    use crate::test_support::{STARTER_FILES, start};
    use df_table::lobby::LobbyAction;
    let running = start(&STARTER_FILES).await;
    let app = &running.state;
    // The host builds its routes, the dev engine's among them, as it serves: one exchange first.
    crate::test_support::raw_exchange(
        running.port,
        "GET /play/room HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    let engine = app.engine().expect("the dev engine runs");
    crate::seat::table::sit_down(engine, 1)
        .await
        .expect("seats one");
    crate::seat::table::act(engine, 1, LobbyAction::Ready)
        .await
        .expect("ready");
    let mut table = two_seats();
    table.mark_lobby_pending();
    // Seat one submitted its build again under the new catalog (as `desk::submit` does).
    table.settle_lobby(seat(1));
    super::store::change(app, move |_| Ok((table, ())))
        .await
        .expect("the record is written");
    super::desk::reconcile_lobby(app).await;
    let view = crate::seat::table::quiet_view(engine, 1)
        .await
        .expect("a view");
    assert!(
        crate::seat::table::is_ready(&view),
        "the fresh Ready stands"
    );
    let after = super::store::load(app)
        .await
        .expect("loads")
        .expect("a record");
    assert!(
        after.lobby_pending().is_empty(),
        "{:?}",
        after.lobby_pending()
    );
}

#[tokio::test]
async fn creation_backstory_generate_caps_prompt_and_rate_limits_per_seat() {
    use df_playground::path::{
        PLAY_CREATION_ACCOUNT, PLAY_CREATION_BACKSTORY_GENERATE, SEAT_KEY_HEADER,
    };
    use df_playground::seat::wire::hex_digits;

    use crate::seat::book::Holder;
    use crate::seat::key::KeyHash;
    use crate::test_support::{STARTER_FILES, raw_exchange, start};

    let running = start(&STARTER_FILES).await;
    let app = &running.state;
    let phone = hex_digits(&[201_u8; 32]);
    let key = KeyHash::of(&phone);
    {
        let mut open = app.seats().open().await.expect("opens book");
        open.books().seat(&key, 1, Holder::Guest, "Kael", 10);
        let hero_id = open
            .books()
            .add_hero(1, "Kael", "human", "fighter")
            .unwrap()
            .id;
        open.books().lock_hero(hero_id, None, None).unwrap();
        open.books().choose_hero(&key, hero_id).unwrap();
        open.save(crate::seat::book::Book::Seats).await.unwrap();
        open.save(crate::seat::book::Book::Heroes).await.unwrap();
    }

    let port = running.port;
    let post = |path: &str, body: &str| {
        let req = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{SEAT_KEY_HEADER}: {phone}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n\
             {body}",
            body.len()
        );
        async move { raw_exchange(port, &req).await }
    };

    // 1. Creation account link rejects arbitrary unauthenticated raw account_id with 403.
    let link_resp = post(PLAY_CREATION_ACCOUNT, r#"{"account_id":"victim_acct"}"#).await;
    let link_status = link_resp.split(' ').nth(1).unwrap_or("");
    assert_eq!(link_status, "403", "{link_resp}");

    // 2. Oversized prompt (> 1000 chars) is rejected with 400 Bad Request.
    let oversized_body = serde_json::json!({
        "prompt": "a".repeat(super::desk::MAX_BACKSTORY_PROMPT_CHARS + 1)
    })
    .to_string();
    let oversized_resp = post(PLAY_CREATION_BACKSTORY_GENERATE, &oversized_body).await;
    let oversized_status = oversized_resp.split(' ').nth(1).unwrap_or("");
    assert_eq!(oversized_status, "400", "{oversized_resp}");

    // 3. Remaining 9 calls within the 10/min budget pass the rate limiter; the 11th returns 429
    // with a Retry-After header.
    for _ in 0..9 {
        let resp = post(PLAY_CREATION_BACKSTORY_GENERATE, r#"{"prompt":"short"}"#).await;
        let status = resp.split(' ').nth(1).unwrap_or("");
        // The offline text fixture has no replies, so each allowed request reaches generation.
        assert_eq!(status, "500", "{resp}");
        assert!(resp.contains("backstory_failed"), "{resp}");
    }
    let throttled = post(PLAY_CREATION_BACKSTORY_GENERATE, r#"{"prompt":"short"}"#).await;
    let throttled_status = throttled.split(' ').nth(1).unwrap_or("");
    assert_eq!(throttled_status, "429", "{throttled}");
    assert!(
        throttled.to_ascii_lowercase().contains("retry-after:"),
        "{throttled}"
    );
}

#[test]
fn every_srd_background_exposes_story_description_and_mechanical_impact_without_pi() {
    let table = built_fighter();
    let view = creation_view(table.seat(seat(1)));
    let bg_group = view
        .groups
        .iter()
        .find(|group| group.id == "background")
        .expect("background group");
    assert_eq!(bg_group.options.len(), 4);
    for option in &bg_group.options {
        let detail = option
            .detail
            .as_deref()
            .unwrap_or_else(|| panic!("missing story description for {}", option.id));
        assert!(
            detail.len() >= 30,
            "description too short for {}: {detail}",
            option.id
        );
        let impact = option
            .impact
            .as_deref()
            .unwrap_or_else(|| panic!("missing mechanical impact for {}", option.id));
        for required in [
            "Origin Feat:",
            "Abilities:",
            "Skills:",
            "Tool:",
            "Starting Gear:",
        ] {
            assert!(
                impact.contains(required),
                "{} missing {required} in impact: {impact}",
                option.id
            );
        }
        let lower = format!("{detail} {impact}").to_ascii_lowercase();
        for banned in [
            "forgotten realms",
            "waterdeep",
            "baldur",
            "dungeon master",
            "d&d",
        ] {
            assert!(
                !lower.contains(banned),
                "disallowed term {banned} in {}: {lower}",
                option.id
            );
        }
    }
    // Fighting styles and Human Versatile origin feats also carry descriptions.
    for group_id in ["fighting-style", "versatile"] {
        let group = view
            .groups
            .iter()
            .find(|group| group.id == group_id)
            .unwrap_or_else(|| panic!("missing group {group_id}"));
        for option in &group.options {
            assert!(
                option.detail.as_deref().is_some_and(|d| !d.is_empty()),
                "missing detail for {group_id}/{}",
                option.id
            );
        }
    }
}

#[test]
fn ability_method_point_buy_over_budget_and_standard_array_round_trip_never_lock_out() {
    let mut table = built_fighter();
    let mut lines = Vec::new();
    let pick = |slot: &str, option: &str| BuildChoose {
        picks: vec![BuildPick {
            slot: slot.to_owned(),
            option: option.to_owned(),
        }],
        clear: Vec::new(),
    };

    // 1. Switch from Standard Array (27 pts spent) to Point Buy.
    super::desk::apply_choose(
        &mut table,
        seat(1),
        &pick("ability-method", "point-buy"),
        &mut lines,
    )
    .expect("switches to point-buy");
    assert_eq!(
        table.seat(seat(1)).expect("seat").state,
        SeatCreationState::Reviewing
    );

    // 2. Raise Dexterity from 14 -> 15 BEFORE lowering anything else (29/27 pts): allowed as
    // Drafting so the button never bounces back, while Submit remains blocked.
    super::desk::apply_choose(&mut table, seat(1), &pick("dexterity", "15"), &mut lines)
        .expect("raises dex over point-buy budget while drafting");
    assert_eq!(
        table.seat(seat(1)).expect("seat").state,
        SeatCreationState::Drafting
    );
    assert!(table.submit(seat(1)).is_err(), "over-budget cannot submit");

    // 3. Lower Intelligence from 8? Already 8; lower Charisma from 12 -> 10 (back to 27/27).
    super::desk::apply_choose(&mut table, seat(1), &pick("charisma", "10"), &mut lines)
        .expect("lowers charisma back within budget");
    assert_eq!(
        table.seat(seat(1)).expect("seat").state,
        SeatCreationState::Reviewing
    );

    // 4. Switch from non-standard Point Buy (15, 15, 13, 8, 10, 10) back to Standard Array:
    // cleanly remaps to [15, 14, 13, 12, 10, 8] without PickRefused.
    super::desk::apply_choose(
        &mut table,
        seat(1),
        &pick("ability-method", "standard-array"),
        &mut lines,
    )
    .expect("switches back to standard-array cleanly");
    assert_eq!(
        table.seat(seat(1)).expect("seat").state,
        SeatCreationState::Reviewing
    );

    // 5. Clear +2 increase, switch to one-each, then back to two-and-one: always recovers cleanly.
    super::desk::apply_choose(
        &mut table,
        seat(1),
        &BuildChoose {
            picks: Vec::new(),
            clear: vec!["increase-two".to_owned()],
        },
        &mut lines,
    )
    .expect("clears increase-two");
    super::desk::apply_choose(
        &mut table,
        seat(1),
        &pick("ability-increase", "one-each"),
        &mut lines,
    )
    .expect("switches to one-each");
    assert_eq!(
        table.seat(seat(1)).expect("seat").state,
        SeatCreationState::Reviewing
    );
    super::desk::apply_choose(
        &mut table,
        seat(1),
        &pick("ability-increase", "two-and-one"),
        &mut lines,
    )
    .expect("switches back to two-and-one");
    assert_eq!(
        table.seat(seat(1)).expect("seat").state,
        SeatCreationState::Reviewing
    );
}

#[test]
fn switching_backgrounds_reconciles_conflicting_skills_feats_and_increases() {
    let mut table = built_fighter();
    let mut lines = Vec::new();
    let pick = |slot: &str, option: &str| BuildChoose {
        picks: vec![BuildPick {
            slot: slot.to_owned(),
            option: option.to_owned(),
        }],
        clear: Vec::new(),
    };
    // Give the Fighter `history` (conflicts with Sage) and `versatile = alert` (conflicts with
    // Criminal, already set in FIGHTER_PICKS).
    super::desk::apply_choose(
        &mut table,
        seat(1),
        &pick("class-skill-1", "history"),
        &mut lines,
    )
    .expect("picks history");

    for next in ["sage", "criminal", "acolyte", "soldier", "sage"] {
        super::desk::apply_choose(&mut table, seat(1), &pick("background", next), &mut lines)
            .unwrap_or_else(|err| panic!("failed switching background to {next}: {err}"));
        let seat_state = table.seat(seat(1)).expect("seat");
        assert_eq!(
            seat_state.state,
            SeatCreationState::Reviewing,
            "background {next} left incomplete: {:?}",
            seat_state.derivation
        );
        assert_eq!(
            seat_state
                .draft
                .picks()
                .get("background")
                .map(String::as_str),
            Some(next)
        );
    }
}

#[tokio::test]
async fn backstory_save_edit_and_subsequent_build_choose_preserve_backstory_on_response() {
    use df_playground::pages::creation::BackstorySave;

    use crate::seat::book::Holder;
    use crate::seat::key::KeyHash;
    use crate::test_support::{STARTER_FILES, start};

    let running = start(&STARTER_FILES).await;
    let app = &running.state;
    let key = KeyHash::of("seat-key-backstory-roundtrip");
    {
        let mut open = app.seats().open().await.expect("opens book");
        open.books().seat(&key, 1, Holder::Guest, "Kael", 10);
        let hero_id = open
            .books()
            .add_hero(1, "Kael", "human", "fighter")
            .expect("adds hero")
            .id;
        open.books().lock_hero(hero_id, None, None).expect("locks");
        open.books().choose_hero(&key, hero_id).expect("chooses");
        open.save(crate::seat::book::Book::Seats).await.unwrap();
        open.save(crate::seat::book::Book::Heroes).await.unwrap();
    }

    // Begin build.
    let started = super::desk::choose(app, 1, BuildChoose::default())
        .await
        .expect("begins build");
    assert_eq!(started.state, BuildState::Reviewing);

    // Save backstory v1, then edit and save v2.
    let v1 = super::desk::save_backstory(
        app,
        1,
        BackstorySave {
            quick: "First draft quick hit.".to_owned(),
            details: "First draft manual details.".to_owned(),
        },
    )
    .await
    .expect("saves backstory v1");
    assert_eq!(v1.backstory.quick, "First draft quick hit.");

    let v2 = super::desk::save_backstory(
        app,
        1,
        BackstorySave {
            quick: "Revised quick hit after editing.".to_owned(),
            details: "Expanded manual details.".to_owned(),
        },
    )
    .await
    .expect("saves backstory v2");
    assert_eq!(v2.backstory.quick, "Revised quick hit after editing.");
    assert_eq!(v2.backstory.details, "Expanded manual details.");

    // Subsequent choose (e.g. changing background) MUST return the enriched view with backstory
    // intact rather than blanking it.
    let after_pick = super::desk::choose(
        app,
        1,
        BuildChoose {
            picks: vec![BuildPick {
                slot: "background".to_owned(),
                option: "sage".to_owned(),
            }],
            clear: Vec::new(),
        },
    )
    .await
    .expect("switches background after backstory save");
    assert_eq!(after_pick.state, BuildState::Reviewing);
    assert_eq!(
        after_pick.backstory.quick,
        "Revised quick hit after editing."
    );
    assert_eq!(after_pick.backstory.details, "Expanded manual details.");
}
