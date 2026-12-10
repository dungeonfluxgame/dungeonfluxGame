//! Conformance of every class's level 1 to SRD 5.2.1 (pp. 28-82): the Hit Points, Armor Class,
//! spell numbers, saves, training and starting equipment of a class built by the standard array,
//! the choices each class asks for (orders, invocations, masteries, spells), and a "Surprise me"
//! build of every class.
use std::collections::BTreeMap;

use super::{
    FeatureStatus, HeroClass, HeroSheet, HeroVitals, VitalsChange, build_groups, derive_hero,
    option_id, plan_cast, starting_kit, surprise_build,
};
use crate::local_journey::JourneyRuleError;

fn picks(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(slot, value)| ((*slot).to_owned(), (*value).to_owned()))
        .collect()
}

fn with(mut base: BTreeMap<String, String>, pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    for (slot, value) in pairs {
        base.insert((*slot).to_owned(), (*value).to_owned());
    }
    base
}

/// The class's row of the standard array (SRD p. 21) in the order Strength to Charisma.
fn array_row(class: &str) -> [&'static str; 6] {
    match class {
        "barbarian" => ["15", "13", "14", "10", "12", "8"],
        "bard" => ["8", "14", "12", "13", "10", "15"],
        "cleric" => ["14", "8", "13", "10", "15", "12"],
        "druid" => ["8", "12", "14", "13", "15", "10"],
        "fighter" => ["15", "14", "13", "8", "10", "12"],
        "monk" => ["12", "15", "13", "10", "14", "8"],
        "paladin" => ["15", "10", "13", "8", "12", "14"],
        "ranger" => ["12", "15", "13", "8", "14", "10"],
        "rogue" => ["12", "15", "13", "14", "10", "8"],
        "sorcerer" => ["10", "13", "14", "8", "12", "15"],
        "warlock" => ["8", "14", "13", "12", "10", "15"],
        _ => ["8", "12", "13", "15", "14", "10"],
    }
}

/// The picks of a level 1 `class` that the class alone asks for, naming no skill the Criminal
/// background grants (Sleight of Hand, Stealth).
fn class_choices(class: &str) -> Vec<(&'static str, &'static str)> {
    match class {
        "barbarian" => vec![
            ("class-skill-1", "athletics"),
            ("class-skill-2", "survival"),
            ("mastery-1", "greataxe"),
            ("mastery-2", "handaxe"),
        ],
        "bard" => vec![
            ("class-skill-1", "arcana"),
            ("class-skill-2", "performance"),
            ("class-skill-3", "persuasion"),
            ("instrument-1", "lute"),
            ("instrument-2", "flute"),
            ("instrument-3", "drum"),
            ("cantrip-1", "vicious-mockery"),
            ("cantrip-2", "dancing-lights"),
            ("prepared-1", "charm-person"),
            ("prepared-2", "color-spray"),
            ("prepared-3", "dissonant-whispers"),
            ("prepared-4", "healing-word"),
        ],
        "cleric" => vec![
            ("class-skill-1", "insight"),
            ("class-skill-2", "medicine"),
            ("divine-order", "protector"),
            ("cantrip-1", "guidance"),
            ("cantrip-2", "sacred-flame"),
            ("cantrip-3", "thaumaturgy"),
            ("prepared-1", "bless"),
            ("prepared-2", "cure-wounds"),
            ("prepared-3", "guiding-bolt"),
            ("prepared-4", "shield-of-faith"),
        ],
        "druid" => vec![
            ("class-skill-1", "nature"),
            ("class-skill-2", "perception"),
            ("primal-order", "warden"),
            ("cantrip-1", "druidcraft"),
            ("cantrip-2", "produce-flame"),
            ("prepared-1", "cure-wounds"),
            ("prepared-2", "entangle"),
            ("prepared-3", "faerie-fire"),
            ("prepared-4", "goodberry"),
        ],
        "fighter" => vec![
            ("class-skill-1", "athletics"),
            ("class-skill-2", "perception"),
            ("fighting-style", "defense"),
            ("mastery-1", "greatsword"),
            ("mastery-2", "flail"),
            ("mastery-3", "longsword"),
        ],
        "monk" => vec![
            ("class-skill-1", "acrobatics"),
            ("class-skill-2", "insight"),
            ("monk-tool", "smiths-tools"),
        ],
        "paladin" => vec![
            ("class-skill-1", "athletics"),
            ("class-skill-2", "religion"),
            ("mastery-1", "longsword"),
            ("mastery-2", "javelin"),
            ("prepared-1", "heroism"),
            ("prepared-2", "searing-smite"),
        ],
        "ranger" => vec![
            ("class-skill-1", "nature"),
            ("class-skill-2", "perception"),
            ("class-skill-3", "survival"),
            ("mastery-1", "longbow"),
            ("mastery-2", "scimitar"),
            ("prepared-1", "cure-wounds"),
            ("prepared-2", "goodberry"),
        ],
        "rogue" => vec![
            ("class-skill-1", "acrobatics"),
            ("class-skill-2", "deception"),
            ("class-skill-3", "perception"),
            ("class-skill-4", "persuasion"),
            ("expertise-1", "stealth"),
            ("expertise-2", "perception"),
            ("mastery-1", "dagger"),
            ("mastery-2", "shortsword"),
            ("rogue-language", "sylvan"),
        ],
        "sorcerer" => vec![
            ("class-skill-1", "arcana"),
            ("class-skill-2", "persuasion"),
            ("cantrip-1", "light"),
            ("cantrip-2", "prestidigitation"),
            ("cantrip-3", "shocking-grasp"),
            ("cantrip-4", "sorcerous-burst"),
            ("prepared-1", "magic-missile"),
            ("prepared-2", "shield"),
        ],
        "warlock" => vec![
            ("class-skill-1", "arcana"),
            ("class-skill-2", "history"),
            ("invocation", "pact-of-the-blade"),
            ("cantrip-1", "eldritch-blast"),
            ("cantrip-2", "prestidigitation"),
            ("prepared-1", "charm-person"),
            ("prepared-2", "hex"),
        ],
        _ => vec![
            ("class-skill-1", "investigation"),
            ("class-skill-2", "medicine"),
            ("cantrip-1", "light"),
            ("cantrip-2", "mage-hand"),
            ("cantrip-3", "ray-of-frost"),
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
        ],
    }
}

/// An Orc `class` Criminal on its standard array row, +1 to each of the Criminal's abilities
/// (Dexterity, Constitution, Intelligence), the first equipment choice of both.
fn level_one(class: &str) -> BTreeMap<String, String> {
    let row = array_row(class);
    let mut built = picks(&[
        ("species", "orc"),
        ("class", class),
        ("background", "criminal"),
        ("ability-method", "standard-array"),
        ("strength", row[0]),
        ("dexterity", row[1]),
        ("constitution", row[2]),
        ("intelligence", row[3]),
        ("wisdom", row[4]),
        ("charisma", row[5]),
        ("ability-increase", "one-each"),
        ("language-1", "dwarvish"),
        ("language-2", "giant"),
        ("alignment", "neutral"),
        ("class-equipment", "a"),
        ("background-equipment", "a"),
    ]);
    for (slot, value) in class_choices(class) {
        built.insert(slot.to_owned(), value.to_owned());
    }
    built
}

fn sheet_of(class: &str) -> HeroSheet {
    derive_hero("hero-1", "Brin Ashford", &level_one(class)).unwrap_or_else(|problems| {
        panic!("{class} is a legal level 1 build: {problems:?}");
    })
}

fn problems(built: &BTreeMap<String, String>) -> Vec<(JourneyRuleError, Option<String>)> {
    derive_hero("hero-1", "Brin Ashford", built)
        .expect_err("the build is refused")
        .into_iter()
        .map(|problem| (problem.error, problem.group))
        .collect()
}

/// What SRD 5.2.1 gives each class built by `level_one`, worked out by hand from the Core Traits
/// tables and pp. 21-23: (class, Hit Points, Armor Class, saving throw keys, spell save DC and
/// spell attack bonus, if it casts).
type Expected = (
    &'static str,
    u32,
    i16,
    [&'static str; 2],
    Option<(i16, i16)>,
);

const EXPECTED: [Expected; 12] = [
    // d12 + Con 2; 10 + Dex 2 + Con 2 (Unarmored Defense).
    ("barbarian", 14, 14, ["str", "con"], None),
    // d8 + Con 1; Leather 11 + Dex 2; DC 8 + Cha 2 + 2.
    ("bard", 9, 13, ["dex", "cha"], Some((12, 4))),
    // d8 + Con 2; Chain Shirt 13 + Dex -1 + Shield 2; DC 8 + Wis 2 + 2.
    ("cleric", 10, 14, ["wis", "cha"], Some((12, 4))),
    // d8 + Con 2; Leather 11 + Dex 1 + Shield 2.
    ("druid", 10, 14, ["int", "wis"], Some((12, 4))),
    // d10 + Con 2; Chain Mail 16 + Defense 1.
    ("fighter", 12, 17, ["str", "con"], None),
    // d8 + Con 2; 10 + Dex 3 + Wis 2 (Unarmored Defense).
    ("monk", 10, 15, ["str", "dex"], None),
    // d10 + Con 2; Chain Mail 16 + Shield 2.
    ("paladin", 12, 18, ["wis", "cha"], Some((12, 4))),
    // d10 + Con 2; Studded Leather 12 + Dex 3.
    ("ranger", 12, 15, ["str", "dex"], Some((12, 4))),
    // d8 + Con 2; Leather 11 + Dex 3.
    ("rogue", 10, 14, ["dex", "int"], None),
    // d6 + Con 2; 10 + Dex 2.
    ("sorcerer", 8, 12, ["con", "cha"], Some((12, 4))),
    // d8 + Con 2; Leather 11 + Dex 2.
    ("warlock", 10, 13, ["wis", "cha"], Some((12, 4))),
    // d6 + Con 2; 10 + Dex 1; DC 8 + Int 3 + 2.
    ("wizard", 8, 11, ["int", "wis"], Some((13, 5))),
];

#[test]
fn every_class_has_the_srd_level_one_numbers() {
    for (class, hit_points, armor_class, saves, casting) in EXPECTED {
        let sheet = sheet_of(class);
        assert_eq!(sheet.proficiency_bonus, 2, "{class} proficiency bonus");
        assert_eq!(sheet.hit_points.maximum, hit_points, "{class} hit points");
        assert_eq!(sheet.armor_class.value, armor_class, "{class} armor class");
        assert_eq!(sheet.saving_throw_proficiencies, saves, "{class} saves");
        match (casting, &sheet.spellcasting) {
            (Some((save_dc, attack)), Some(spells)) => {
                assert_eq!(spells.save_dc, save_dc, "{class} spell save DC");
                assert_eq!(spells.attack_bonus, attack, "{class} spell attack");
            }
            (None, None) => {}
            (expected, found) => panic!("{class}: expected casting {expected:?}, got {found:?}"),
        }
        assert_eq!(sheet.level, 1);
    }
}

#[test]
fn every_class_shows_its_level_one_features_each_in_play_in_combat_or_not_applied_yet() {
    let features: [(&str, &[&str]); 12] = [
        (
            "barbarian",
            &["rage", "unarmored_defense", "weapon_mastery"],
        ),
        ("bard", &["bardic_inspiration", "spellcasting"]),
        ("cleric", &["spellcasting", "divine_order"]),
        ("druid", &["spellcasting", "druidic", "primal_order"]),
        (
            "fighter",
            &["fighting_style", "second_wind", "weapon_mastery"],
        ),
        ("monk", &["martial_arts", "unarmored_defense"]),
        (
            "paladin",
            &["lay_on_hands", "spellcasting", "weapon_mastery"],
        ),
        (
            "ranger",
            &["spellcasting", "favored_enemy", "weapon_mastery"],
        ),
        (
            "rogue",
            &[
                "expertise",
                "sneak_attack",
                "thieves_cant",
                "weapon_mastery",
            ],
        ),
        ("sorcerer", &["spellcasting", "innate_sorcery"]),
        ("warlock", &["eldritch_invocations", "pact_magic"]),
        (
            "wizard",
            &["spellcasting", "ritual_adept", "arcane_recovery"],
        ),
    ];
    for (class, keys) in features {
        let sheet = sheet_of(class);
        let mut have: Vec<&str> = sheet.class_features.keys().map(String::as_str).collect();
        have.sort_unstable();
        let mut want = keys.to_vec();
        want.sort_unstable();
        assert_eq!(have, want, "{class} class features");
        for key in keys {
            assert!(
                sheet.feature_status.contains_key(*key),
                "{class} {key} status"
            );
        }
        assert!(
            !sheet
                .not_in_play
                .iter()
                .any(|mark| mark.reason == super::DesignOnlyReason::NotInPlayYet
                    && mark.subject.contains(&sheet.class)),
            "{class} has no class mark"
        );
    }
}

#[test]
fn every_class_is_trained_with_its_weapons_and_armor() {
    let training: [(&str, &str, &[&str]); 12] = [
        (
            "barbarian",
            "Simple and Martial weapons",
            &["Light armor", "Medium armor", "Shields"],
        ),
        ("bard", "Simple weapons", &["Light armor"]),
        // A Protector adds Martial weapons and Heavy armor (SRD p. 37).
        (
            "cleric",
            "Simple and Martial weapons",
            &["Light armor", "Medium armor", "Heavy armor", "Shields"],
        ),
        // A Warden adds Martial weapons and Medium armor (SRD p. 42).
        (
            "druid",
            "Simple and Martial weapons",
            &["Light armor", "Medium armor", "Shields"],
        ),
        (
            "fighter",
            "Simple and Martial weapons",
            &["Light armor", "Medium armor", "Heavy armor", "Shields"],
        ),
        (
            "monk",
            "Simple weapons and Martial weapons with Light",
            &["None"],
        ),
        (
            "paladin",
            "Simple and Martial weapons",
            &["Light armor", "Medium armor", "Heavy armor", "Shields"],
        ),
        (
            "ranger",
            "Simple and Martial weapons",
            &["Light armor", "Medium armor", "Shields"],
        ),
        (
            "rogue",
            "Simple weapons and Martial weapons with Finesse or Light",
            &["Light armor"],
        ),
        ("sorcerer", "Simple weapons", &["None"]),
        ("warlock", "Simple weapons", &["Light armor"]),
        ("wizard", "Simple weapons", &["None"]),
    ];
    for (class, weapons, armor) in training {
        let sheet = sheet_of(class);
        assert_eq!(sheet.weapon_proficiencies, [weapons], "{class} weapons");
        assert_eq!(sheet.armor_training, armor, "{class} armor");
    }
}

#[test]
fn every_class_has_its_skills_tools_and_two_proficient_saves() {
    // The skills each class chooses at level 1 (Core Traits tables, SRD pp. 28-79), written from
    // the SRD and not from the implementation.
    let srd_skill_choices: [(&str, usize); 12] = [
        ("barbarian", 2),
        ("bard", 3),
        ("cleric", 2),
        ("druid", 2),
        ("fighter", 2),
        ("monk", 2),
        ("paladin", 2),
        ("ranger", 3),
        ("rogue", 4),
        ("sorcerer", 2),
        ("warlock", 2),
        ("wizard", 2),
    ];
    for ((class, choices), (expected_class, _, _, saves, _)) in
        srd_skill_choices.into_iter().zip(EXPECTED)
    {
        assert_eq!(class, expected_class);
        let sheet = sheet_of(class);
        // The Criminal's two skills, and the class's own choices.
        assert_eq!(
            sheet.skill_proficiencies.len(),
            2 + choices,
            "{class} skills"
        );
        assert_eq!(sheet.skill_proficiencies["stealth"], "Criminal background");
        // The saves are the two the SRD gives the class (EXPECTED holds them independently).
        assert_eq!(sheet.saving_throw_proficiencies, saves, "{class} saves");
        for ability in saves {
            let score = sheet.ability_scores.get(
                crate::roll::Ability::ALL
                    .iter()
                    .copied()
                    .find(|candidate| super::short_key(*candidate) == ability)
                    .expect("an ability"),
            );
            let modifier = i16::try_from(crate::local_journey::ability_modifier(score)).unwrap();
            let save = sheet.saving_throws.get(
                crate::roll::Ability::ALL
                    .iter()
                    .copied()
                    .find(|candidate| super::short_key(*candidate) == ability)
                    .expect("an ability"),
            );
            assert_eq!(i16::from(save), modifier + 2, "{class} {ability} save");
        }
    }
    // Class tools: the Bard's three instruments, the Druid's Herbalism Kit, the Monk's pick, the
    // Rogue's Thieves' Tools (shared with the Criminal's), and the Criminal's own.
    assert_eq!(
        sheet_of("bard").tool_proficiencies,
        ["Thieves' Tools", "Lute", "Flute", "Drum"]
    );
    assert_eq!(
        sheet_of("druid").tool_proficiencies,
        ["Thieves' Tools", "Herbalism Kit"]
    );
    assert_eq!(
        sheet_of("monk").tool_proficiencies,
        ["Thieves' Tools", "Smith's Tools"]
    );
    assert_eq!(sheet_of("rogue").tool_proficiencies, ["Thieves' Tools"]);
    assert_eq!(sheet_of("fighter").tool_proficiencies, ["Thieves' Tools"]);
}

#[test]
fn every_class_offers_its_gold_in_place_of_its_starting_equipment() {
    // Choice B of each class's Starting Equipment (Core Traits tables), in gold pieces.
    let gold: [(&str, u32); 12] = [
        ("barbarian", 75),
        ("bard", 90),
        ("cleric", 110),
        ("druid", 50),
        ("fighter", 155),
        ("monk", 50),
        ("paladin", 150),
        ("ranger", 150),
        ("rogue", 100),
        ("sorcerer", 50),
        ("warlock", 100),
        ("wizard", 55),
    ];
    // Choice A of each class, its gold: 15, 19, 7, 9, 4, 11, 9, 7, 8, 28, 15, 5.
    let kit_gold: [u32; 12] = [15, 19, 7, 9, 4, 11, 9, 7, 8, 28, 15, 5];
    for ((class, gp), kit) in gold.into_iter().zip(kit_gold) {
        // The Criminal's own kit adds 16 GP.
        let a = starting_kit(&level_one(class)).expect("a legal build");
        assert_eq!(a.gold_gp, kit + 16, "{class} kit A gold");
        assert!(!a.items.is_empty());
        // The Fighter's table has three choices, the third its gold.
        let choice = if class == "fighter" { "c" } else { "b" };
        let b = starting_kit(&with(level_one(class), &[("class-equipment", choice)]))
            .expect("a legal build");
        assert_eq!(b.gold_gp, gp + 16, "{class} gold alternative");
        assert!(
            b.items.len() < a.items.len(),
            "{class} gold alternative holds no class gear"
        );
    }
}

#[test]
fn a_barbarian_rages_twice_and_masters_only_melee_weapons() {
    let groups = build_groups(&level_one("barbarian"));
    let mastery = groups
        .iter()
        .find(|group| group.id == "weapon-mastery")
        .expect("a mastery group");
    assert!(mastery.options.iter().any(|option| option.id == "greataxe"));
    assert!(mastery.options.iter().any(|option| option.id == "trident"));
    assert!(!mastery.options.iter().any(|option| option.id == "longbow"));
    let refused = with(level_one("barbarian"), &[("mastery-1", "longbow")]);
    assert_eq!(
        problems(&refused),
        [(
            JourneyRuleError::InvalidChoice,
            Some("mastery-1".to_owned())
        )]
    );
    let sheet = sheet_of("barbarian");
    assert_eq!(sheet.limited_uses.len(), 1);
    assert_eq!(
        (sheet.limited_uses[0].feature, sheet.limited_uses[0].maximum),
        ("rage", 2)
    );
    // Rage: Resistance, +2 damage, regained one on a Short Rest and all on a Long Rest.
    let mut vitals = HeroVitals::fresh(&sheet);
    for _ in 0..2 {
        vitals = vitals
            .apply(&VitalsChange::UseFeature {
                feature: "rage".to_owned(),
            })
            .expect("a rage is left");
    }
    assert!(
        vitals
            .apply(&VitalsChange::UseFeature {
                feature: "rage".to_owned()
            })
            .is_err()
    );
    vitals = vitals.apply(&VitalsChange::ShortRest).expect("a rest");
    assert_eq!(vitals.features[0].left, 1);
    vitals = vitals.apply(&VitalsChange::LongRest).expect("a rest");
    assert_eq!(vitals.features[0].left, 2);
}

#[test]
fn a_monk_fights_with_martial_arts_and_dexterity() {
    let sheet = sheet_of("monk");
    let unarmed = sheet
        .attacks
        .iter()
        .find(|attack| attack.id == "unarmed_strike")
        .expect("an Unarmed Strike");
    // Dexterity 16 is +3; Proficiency Bonus +2; the Martial Arts die is a d6.
    assert_eq!(
        (unarmed.attack_bonus, unarmed.damage.as_str()),
        (5, "1d6+3")
    );
    // The Dagger (1d4) uses the Martial Arts die and Dexterity.
    let dagger = sheet
        .attacks
        .iter()
        .find(|attack| attack.id == "dagger")
        .expect("a dagger");
    assert_eq!(
        (dagger.attack_bonus, dagger.damage.as_str(), dagger.ability),
        (5, "1d6+3", "dex")
    );
    // The Spear (1d6) keeps its die and uses Dexterity as a Monk weapon.
    let spear = sheet
        .attacks
        .iter()
        .find(|attack| attack.id == "spear")
        .expect("a spear");
    assert_eq!((spear.attack_bonus, spear.damage.as_str()), (5, "1d6+3"));
}

#[test]
fn a_bard_inspires_with_its_charisma_modifier_and_casts_from_its_list() {
    let sheet = sheet_of("bard");
    assert_eq!(sheet.limited_uses.len(), 1);
    // Charisma 15 is +2.
    assert_eq!(sheet.limited_uses[0].maximum, 2);
    let casting = sheet.spellcasting.expect("a Bard casts");
    assert_eq!(casting.ability, "cha");
    assert_eq!(casting.slots[0].count, 2);
    assert_eq!(casting.prepared_max, 4);
    let cantrips = casting
        .spells
        .iter()
        .filter(|spell| spell.level == 0)
        .count();
    let prepared = casting
        .spells
        .iter()
        .filter(|spell| spell.level == 1 && spell.prepared)
        .count();
    assert_eq!((cantrips, prepared), (2, 4));
    // A spell off the Bard list is not offered.
    let off_list = with(level_one("bard"), &[("prepared-1", "guiding-bolt")]);
    assert!(problems(&off_list).contains(&(
        JourneyRuleError::InvalidChoice,
        Some("prepared-1".to_owned())
    )));
    // A Bard casts a prepared spell with a slot, and a cantrip with none.
    let sheet = sheet_of("bard");
    let plan = plan_cast(&sheet, "healing-word", 1, false).expect("prepared and a slot");
    assert_eq!(plan.slot, Some(1));
    assert!(
        plan_cast(&sheet, "vicious-mockery", 0, false)
            .expect("a cantrip")
            .slot
            .is_none()
    );
    assert!(plan_cast(&sheet, "bless", 1, false).is_err());
}

#[test]
fn a_cleric_takes_a_divine_order_that_changes_what_it_knows_and_wears() {
    let protector = sheet_of("cleric");
    assert!(protector.class_features["divine_order"].starts_with("Protector"));
    assert_eq!(
        protector.spellcasting.as_ref().map(|casting| casting
            .spells
            .iter()
            .filter(|spell| spell.level == 0)
            .count()),
        Some(3)
    );
    let thaumaturge = with(
        level_one("cleric"),
        &[("divine-order", "thaumaturge"), ("cantrip-4", "light")],
    );
    let sheet = derive_hero("hero-1", "Brin", &thaumaturge).expect("legal");
    // One extra cantrip (four), no extra training, Arcana and Religion add Wisdom 15 (+2).
    let casting = sheet.spellcasting.as_ref().expect("casts");
    assert_eq!(
        casting
            .spells
            .iter()
            .filter(|spell| spell.level == 0)
            .count(),
        4
    );
    assert_eq!(sheet.weapon_proficiencies, ["Simple weapons"]);
    assert_eq!(
        sheet.armor_training,
        ["Light armor", "Medium armor", "Shields"]
    );
    // Intelligence 11 is 0; Religion is not a Cleric skill pick here, so only the bonus counts.
    assert_eq!(sheet.skills["arcana"], 2);
    assert_eq!(sheet.skills["religion"], 2);
    // Without the fourth cantrip the build is incomplete, and a Protector may not name one.
    let missing = with(level_one("cleric"), &[("divine-order", "thaumaturge")]);
    assert_eq!(
        problems(&missing),
        [(
            JourneyRuleError::MissingChoice,
            Some("cantrip-4".to_owned())
        )]
    );
    let extra = with(level_one("cleric"), &[("cantrip-4", "light")]);
    assert_eq!(
        problems(&extra),
        [(
            JourneyRuleError::InvalidChoice,
            Some("cantrip-4".to_owned())
        )]
    );
}

#[test]
fn a_druid_always_has_speak_with_animals_and_a_primal_order() {
    let warden = sheet_of("druid");
    let casting = warden.spellcasting.as_ref().expect("casts");
    let speak = casting
        .known("speak-with-animals")
        .expect("always prepared");
    assert!(speak.prepared && speak.ritual);
    assert!(warden.languages.contains(&"Druidic".to_owned()));
    assert_eq!(warden.weapon_proficiencies, ["Simple and Martial weapons"]);
    assert_eq!(
        warden.armor_training,
        ["Light armor", "Medium armor", "Shields"]
    );
    // It counts against none of the four prepared spells, and is not offered among them.
    let prepared = build_groups(&level_one("druid"))
        .into_iter()
        .find(|group| group.id == "prepared-spells")
        .expect("prepared spells");
    assert!(
        !prepared
            .options
            .iter()
            .any(|option| option.id == "speak-with-animals")
    );
    // A Magician knows one more Druid cantrip and adds Wisdom (15: +2) to Arcana and Nature.
    let magician = with(
        level_one("druid"),
        &[("primal-order", "magician"), ("cantrip-3", "shillelagh")],
    );
    let sheet = derive_hero("hero-1", "Brin", &magician).expect("legal");
    assert_eq!(
        sheet
            .spellcasting
            .as_ref()
            .map(|c| c.spells.iter().filter(|s| s.level == 0).count()),
        Some(3)
    );
    // Intelligence 14 is +2: Arcana 2 + 2, Nature 2 + 2 + proficiency 2.
    assert_eq!(sheet.skills["arcana"], 4);
    assert_eq!(sheet.skills["nature"], 6);
    assert_eq!(sheet.weapon_proficiencies, ["Simple weapons"]);
}

#[test]
fn a_paladin_and_a_ranger_prepare_two_spells_and_have_no_cantrips() {
    for class in ["paladin", "ranger"] {
        let sheet = sheet_of(class);
        let casting = sheet.spellcasting.as_ref().expect("casts");
        assert_eq!(casting.prepared_max, 2, "{class}");
        assert!(
            casting.spells.iter().all(|spell| spell.level == 1),
            "{class} has no cantrips"
        );
        assert!(
            sheet.weapon_masteries.len() == 2,
            "{class} masters two weapons"
        );
        assert!(
            !build_groups(&level_one(class))
                .iter()
                .any(|group| group.id == "cantrips"),
            "{class} asks for no cantrip"
        );
    }
    // The Ranger always has Hunter's Mark prepared and casts it twice without a slot.
    let ranger = sheet_of("ranger");
    assert!(
        ranger
            .spellcasting
            .as_ref()
            .expect("casts")
            .known("hunters-mark")
            .expect("known")
            .prepared
    );
    assert_eq!(ranger.limited_uses[0].feature, "favored_enemy");
    assert_eq!(ranger.limited_uses[0].maximum, 2);
    // A Paladin's pool of healing is 5 Hit Points a level.
    assert!(sheet_of("paladin").class_features["lay_on_hands"].contains("pool of 5"));
}

#[test]
fn a_sorcerer_knows_four_cantrips_and_has_innate_sorcery() {
    let sheet = sheet_of("sorcerer");
    let casting = sheet.spellcasting.as_ref().expect("casts");
    assert_eq!(
        casting
            .spells
            .iter()
            .filter(|spell| spell.level == 0)
            .count(),
        4
    );
    assert_eq!(casting.prepared_max, 2);
    assert_eq!(sheet.limited_uses[0].feature, "innate_sorcery");
    assert_eq!(sheet.limited_uses[0].maximum, 2);
}

#[test]
fn a_warlock_has_pact_magic_one_invocation_and_slots_back_on_a_short_rest() {
    let sheet = sheet_of("warlock");
    let casting = sheet.spellcasting.as_ref().expect("casts");
    assert_eq!(casting.slots.len(), 1);
    assert_eq!((casting.slots[0].level, casting.slots[0].count), (1, 1));
    assert_eq!(casting.prepared_max, 2);
    assert!(sheet.class_features["eldritch_invocations"].starts_with("Pact of the Blade"));
    assert!(sheet.class_features.contains_key("pact_magic"));
    let mut vitals = HeroVitals::fresh(&sheet);
    vitals = vitals
        .apply(&VitalsChange::SpendSpellSlot { level: 1 })
        .expect("a slot");
    assert_eq!(vitals.slots_left(1), 0);
    vitals = vitals.apply(&VitalsChange::ShortRest).expect("a rest");
    assert_eq!(vitals.slots_left(1), 1);
    // A Wizard's slots do not come back on a Short Rest.
    let wizard = HeroVitals::fresh(&sheet_of("wizard"))
        .apply(&VitalsChange::SpendSpellSlot { level: 1 })
        .and_then(|vitals| vitals.apply(&VitalsChange::ShortRest))
        .expect("rests");
    assert_eq!(wizard.slots_left(1), 1);
    // Only the invocations with no prerequisite are offered at level 1.
    let invocations = build_groups(&level_one("warlock"))
        .into_iter()
        .find(|group| group.id == "invocation")
        .expect("an invocation group");
    let offered: Vec<_> = invocations
        .options
        .iter()
        .map(|option| option.id.as_str())
        .collect();
    assert_eq!(
        offered,
        [
            "armor-of-shadows",
            "eldritch-mind",
            "pact-of-the-blade",
            "pact-of-the-chain",
            "pact-of-the-tome"
        ]
    );
}

#[test]
fn a_pact_of_the_tome_book_holds_three_cantrips_and_two_rituals_of_any_class() {
    let tome = with(level_one("warlock"), &[("invocation", "pact-of-the-tome")]);
    // Asked, and so incomplete, until the book is filled.
    assert_eq!(
        problems(&tome),
        [
            (
                JourneyRuleError::MissingChoice,
                Some("tome-cantrip-1".to_owned())
            ),
            (
                JourneyRuleError::MissingChoice,
                Some("tome-cantrip-2".to_owned())
            ),
            (
                JourneyRuleError::MissingChoice,
                Some("tome-cantrip-3".to_owned())
            ),
            (
                JourneyRuleError::MissingChoice,
                Some("tome-ritual-1".to_owned())
            ),
            (
                JourneyRuleError::MissingChoice,
                Some("tome-ritual-2".to_owned())
            ),
        ]
    );
    let book = with(
        tome,
        &[
            ("tome-cantrip-1", "guidance"),
            ("tome-cantrip-2", "sacred-flame"),
            ("tome-cantrip-3", "mending"),
            ("tome-ritual-1", "detect-magic"),
            ("tome-ritual-2", "speak-with-animals"),
        ],
    );
    let sheet = derive_hero("hero-1", "Brin", &book).expect("legal");
    let casting = sheet.spellcasting.as_ref().expect("casts");
    assert!(casting.known("guidance").is_some());
    let ritual = casting.known("detect-magic").expect("a book ritual");
    assert!(ritual.prepared && ritual.ritual);
    assert!(
        plan_cast(&sheet, "detect-magic", 1, true)
            .expect("a ritual")
            .slot
            .is_none()
    );
    // The book holds spells the Warlock does not already know: a repeated cantrip is refused.
    let repeated = with(book, &[("tome-cantrip-1", "eldritch-blast")]);
    assert!(problems(&repeated).contains(&(
        JourneyRuleError::InvalidChoice,
        Some("tome-cantrip-1".to_owned())
    )));
}

#[test]
fn a_pact_of_the_chain_warlock_knows_find_familiar() {
    let chain = with(level_one("warlock"), &[("invocation", "pact-of-the-chain")]);
    let sheet = derive_hero("hero-1", "Brin", &chain).expect("legal");
    let casting = sheet.spellcasting.as_ref().expect("casts");
    assert!(casting.known("find-familiar").expect("learned").prepared);
}

#[test]
fn a_rogue_masters_weapons_it_is_proficient_with_and_a_paladin_any_it_is_trained_with() {
    let rogue = with(level_one("rogue"), &[("mastery-1", "longsword")]);
    assert_eq!(
        problems(&rogue),
        [(
            JourneyRuleError::InvalidChoice,
            Some("mastery-1".to_owned())
        )]
    );
    let paladin = with(level_one("paladin"), &[("mastery-1", "warhammer")]);
    assert!(derive_hero("hero-1", "Brin", &paladin).is_ok());
}

#[test]
fn a_spell_off_a_class_list_or_at_the_wrong_level_is_never_offered() {
    for (class, offered) in [
        ("sorcerer", "guiding-bolt"),
        ("wizard", "bless"),
        ("paladin", "magic-missile"),
    ] {
        let all: Vec<String> = build_groups(&level_one(class))
            .into_iter()
            .filter(|group| group.id == "prepared-spells" || group.id == "spellbook")
            .flat_map(|group| group.options)
            .map(|option| option.id)
            .collect();
        assert!(!all.contains(&offered.to_owned()), "{class} {offered}");
    }
    // A cantrip is not a level 1 spell.
    let cantrip_as_spell = with(level_one("sorcerer"), &[("prepared-1", "light")]);
    assert!(problems(&cantrip_as_spell).contains(&(
        JourneyRuleError::InvalidChoice,
        Some("prepared-1".to_owned())
    )));
}

#[test]
fn surprise_me_builds_every_class_with_every_level_one_choice_filled() {
    for class in HeroClass::ALL {
        for seed in [0_usize, 1, 5, 9, 42] {
            let mut counter = seed;
            let mut pick = |count: usize| {
                counter = counter.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (counter >> 8) % count
            };
            let id = option_id(class.key());
            let built = surprise_build(&picks(&[("class", &id)]), &mut pick);
            let sheet = derive_hero("hero-1", "Brin", &built)
                .unwrap_or_else(|problems| panic!("{class:?} seed {seed}: {problems:?}"));
            assert_eq!(sheet.class, class.title());
            assert!(sheet.hit_points.maximum >= 1);
            assert!(
                sheet
                    .not_in_play
                    .iter()
                    .all(|mark| !mark.subject.contains(class.title()))
            );
            let casts = class.casting().is_some();
            // A hero whose class casts nothing may still hold spells its species or feat grants.
            let class_spells = sheet.spellcasting.as_ref().is_some_and(|casting| {
                casting
                    .spells
                    .iter()
                    .any(|spell| spell.source == super::SpellSource::Class)
            });
            assert_eq!(class_spells, casts, "{class:?}");
            if let Some(casting) = &sheet.spellcasting {
                // The class's own picks only: a feat's, an Invocation's or an always-prepared spell
                // is not one of the prepared spells the class counts.
                let own = |level: u8| {
                    casting
                        .spells
                        .iter()
                        .filter(|spell| {
                            spell.source == super::SpellSource::Class
                                && spell.level == level
                                && spell.prepared
                                && !spell.always
                        })
                        .count()
                };
                assert_eq!(
                    own(1),
                    usize::from(casting.prepared_max),
                    "{class:?} prepares exactly its quota"
                );
                assert_eq!(
                    own(0),
                    built
                        .keys()
                        .filter(|slot| slot.starts_with("cantrip-"))
                        .count(),
                    "{class:?} knows exactly its cantrips"
                );
            }
            assert_eq!(
                sheet.weapon_masteries.len(),
                class.mastery_count(),
                "{class:?}"
            );
            assert!(!sheet.armor_training.is_empty());
            assert!(sheet.feature_status.values().all(|status| matches!(
                status,
                FeatureStatus::InPlay | FeatureStatus::AppliesInCombat | FeatureStatus::NotApplied
            )));
        }
    }
}

/// The ids of the spells the hero prepared by its own pick: the class's, not always prepared.
fn picked_spells(sheet: &HeroSheet) -> Vec<&'static str> {
    sheet
        .spellcasting
        .as_ref()
        .expect("casts")
        .spells
        .iter()
        .filter(|spell| spell.level > 0 && spell.prepared && !spell.always)
        .map(|spell| spell.id)
        .collect()
}

#[test]
fn a_fighter_masters_three_weapons_and_the_blowgun_can_be_one() {
    let sheet = sheet_of("fighter");
    assert_eq!(sheet.weapon_masteries.len(), 3);
    let groups = build_groups(&level_one("fighter"));
    let group = groups
        .iter()
        .find(|group| group.id == "weapon-mastery")
        .expect("a Fighter masters weapons");
    assert_eq!(group.slots, ["mastery-1", "mastery-2", "mastery-3"]);
    // The Blowgun is a Martial ranged weapon with Vex (SRD p. 91): a Fighter has Martial training.
    let blowgun = group
        .options
        .iter()
        .find(|option| option.id == "blowgun")
        .expect("the Blowgun is on offer");
    assert_eq!(blowgun.label, "Blowgun (Vex)");
    let mut built = level_one("fighter");
    built.insert("mastery-3".to_owned(), "blowgun".to_owned());
    let masteries: Vec<_> = derive_hero("hero-1", "Brin Ashford", &built)
        .expect("legal")
        .weapon_masteries
        .iter()
        .map(|mastery| (mastery.id, mastery.mastery))
        .collect();
    assert_eq!(masteries[2], ("blowgun", "Vex"));
    // Two picks are not enough for a Fighter.
    let mut two = level_one("fighter");
    two.remove("mastery-3");
    assert!(problems(&two).contains(&(
        JourneyRuleError::MissingChoice,
        Some("mastery-3".to_owned())
    )));
    // The other mastering classes still master two (SRD pp. 28, 53, 57, 62).
    for class in ["barbarian", "paladin", "ranger", "rogue"] {
        assert_eq!(sheet_of(class).weapon_masteries.len(), 2, "{class}");
    }
}

#[test]
fn the_starting_kits_hold_the_items_the_srd_lists() {
    // SRD p. 47, Fighter A: Chain Mail, Greatsword, Flail, 8 Javelins, Dungeoneer's Pack, 4 GP.
    let fighter = starting_kit(&level_one("fighter")).expect("legal");
    let held = |kit: &super::StartingKit| -> Vec<(String, u16)> {
        kit.items
            .iter()
            .map(|item| (item.name.clone(), item.count))
            .collect()
    };
    let fighter_items = held(&fighter);
    for (name, count) in [
        ("Chain Mail", 1),
        ("Greatsword", 1),
        ("Flail", 1),
        ("Javelin", 8),
        ("Dungeoneer's Pack", 1),
    ] {
        assert!(
            fighter_items.contains(&(name.to_owned(), count)),
            "Fighter kit holds {name} x{count}: {fighter_items:?}"
        );
    }
    // SRD p. 42, Druid A: Leather Armor, Shield, Sickle, Druidic Focus (Quarterstaff), Explorer's
    // Pack, Herbalism Kit, 9 GP. SRD p. 78, Wizard A: 2 Daggers, Arcane Focus (Quarterstaff),
    // Robe, Spellbook, Scholar's Pack, 5 GP.
    let druid = held(&starting_kit(&level_one("druid")).expect("legal"));
    for name in [
        "Leather Armor",
        "Shield",
        "Sickle",
        "Druidic Focus (Quarterstaff)",
        "Explorer's Pack",
        "Herbalism Kit",
    ] {
        assert!(druid.iter().any(|(item, _)| item == name), "Druid: {name}");
    }
    assert!(!druid.iter().any(|(item, _)| item == "Quarterstaff"));
    let wizard = held(&starting_kit(&level_one("wizard")).expect("legal"));
    for (name, count) in [
        ("Dagger", 4), // the Wizard's two and the Criminal's two
        ("Arcane Focus (Quarterstaff)", 1),
        ("Robe", 1),
        ("Spellbook", 1),
        ("Scholar's Pack", 1),
    ] {
        assert!(
            wizard.contains(&(name.to_owned(), count)),
            "Wizard: {name} x{count}: {wizard:?}"
        );
    }
}

#[test]
fn a_paladin_and_a_ranger_hold_the_two_class_spells_they_picked() {
    for class in ["paladin", "ranger"] {
        let wanted: Vec<_> = class_choices(class)
            .into_iter()
            .filter(|(slot, _)| slot.starts_with("prepared-"))
            .map(|(_, spell)| spell)
            .collect();
        assert_eq!(wanted.len(), 2, "{class} picks two spells");
        assert_eq!(picked_spells(&sheet_of(class)), wanted, "{class}");
    }
}

#[test]
fn a_ranger_casts_hunters_mark_with_its_free_uses_then_a_slot() {
    let sheet = sheet_of("ranger");
    let free = super::plan_cast(&sheet, "hunters-mark", 1, false).expect("castable");
    assert_eq!((free.slot, free.feature), (None, Some("favored_enemy")));
    let spent = super::plan_cast_using(&sheet, "hunters-mark", 1, false, &|_| false)
        .expect("castable with a slot once the uses are gone");
    assert_eq!((spent.slot, spent.feature), (Some(1), None));
}

#[test]
fn a_warlocks_invocation_spells_are_cast_as_the_invocation_says() {
    // Pact of the Chain: Find Familiar as a Magic action, no slot (SRD p. 73). Armor of Shadows:
    // Mage Armor on yourself at will, no slot (p. 72).
    for (invocation, spell, casting_time, restriction) in [
        (
            "pact-of-the-chain",
            "find-familiar",
            "Magic action (Pact of the Chain)",
            None,
        ),
        (
            "armor-of-shadows",
            "mage-armor",
            "Action",
            Some("On yourself only."),
        ),
    ] {
        let mut built = level_one("warlock");
        built.insert("invocation".to_owned(), invocation.to_owned());
        let sheet = derive_hero("hero-1", "Brin Ashford", &built).expect("legal");
        let plan = super::plan_cast(&sheet, spell, 1, false).expect("castable");
        assert_eq!((plan.slot, plan.feature, plan.ritual), (None, None, false));
        assert_eq!(plan.casting_time, casting_time, "{invocation}");
        assert_eq!(plan.restriction, restriction, "{invocation}");
        assert_eq!(plan.ability, "cha", "{invocation}");
    }
}

#[test]
fn a_tome_warlock_prepares_two_spells_and_the_books_spells_never_count_against_them() {
    let built = with(
        level_one("warlock"),
        &[
            ("invocation", "pact-of-the-tome"),
            ("tome-cantrip-1", "guidance"),
            ("tome-cantrip-2", "sacred-flame"),
            ("tome-cantrip-3", "mending"),
            ("tome-ritual-1", "detect-magic"),
            ("tome-ritual-2", "speak-with-animals"),
        ],
    );
    let sheet = derive_hero("hero-1", "Brin Ashford", &built).expect("legal");
    let casting = sheet.spellcasting.expect("a Warlock casts");
    assert_eq!(casting.prepared_max, 2);
    let book: Vec<_> = casting
        .spells
        .iter()
        .filter(|spell| spell.source == super::SpellSource::Feature)
        .collect();
    // Three cantrips and two level 1 rituals, each only while the book is on the hero's person.
    assert_eq!(book.len(), 5);
    assert!(
        book.iter()
            .all(|spell| spell.always && spell.restriction.is_some())
    );
    let own: Vec<_> = casting
        .spells
        .iter()
        .filter(|spell| spell.source == super::SpellSource::Class && spell.level > 0)
        .collect();
    assert_eq!(own.len(), 2, "the Warlock's own prepared spells");
    assert!(own.iter().all(|spell| !spell.always && spell.prepared));
}

#[test]
fn every_class_kit_holds_exactly_the_items_the_srd_lists() {
    // SRD 5.2.1 pp. 28-82, Starting Equipment: each class's A kit, and the gold of its other
    // choices (B, and C for the Fighter).
    type Items = &'static [(&'static str, u16)];
    /// A class's A kit: class, armor, shield, weapons, gear and gold.
    type AKit = (&'static str, Option<&'static str>, bool, Items, Items, u32);
    const CHOSEN: &str = "(the tool chosen for the proficiency)";
    let a_kits: [AKit; 12] = [
        (
            "barbarian",
            None,
            false,
            &[("greataxe", 1), ("handaxe", 4)],
            &[("Explorer's Pack", 1)],
            15,
        ),
        (
            "bard",
            Some("leather"),
            false,
            &[("dagger", 2)],
            &[(CHOSEN, 1), ("Entertainer's Pack", 1)],
            19,
        ),
        (
            "cleric",
            Some("chain_shirt"),
            true,
            &[("mace", 1)],
            &[("Holy Symbol", 1), ("Priest's Pack", 1)],
            7,
        ),
        (
            "druid",
            Some("leather"),
            true,
            &[("sickle", 1), ("quarterstaff", 1)],
            &[("Explorer's Pack", 1), ("Herbalism Kit", 1)],
            9,
        ),
        (
            "fighter",
            Some("chain_mail"),
            false,
            &[("greatsword", 1), ("flail", 1), ("javelin", 8)],
            &[("Dungeoneer's Pack", 1)],
            4,
        ),
        (
            "monk",
            None,
            false,
            &[("spear", 1), ("dagger", 5)],
            &[(CHOSEN, 1), ("Explorer's Pack", 1)],
            11,
        ),
        (
            "paladin",
            Some("chain_mail"),
            true,
            &[("longsword", 1), ("javelin", 6)],
            &[("Holy Symbol", 1), ("Priest's Pack", 1)],
            9,
        ),
        (
            "ranger",
            Some("studded_leather"),
            false,
            &[("scimitar", 1), ("shortsword", 1), ("longbow", 1)],
            &[
                ("Arrows", 20),
                ("Quiver", 1),
                ("Druidic Focus (sprig of mistletoe)", 1),
                ("Explorer's Pack", 1),
            ],
            7,
        ),
        (
            "rogue",
            Some("leather"),
            false,
            &[("dagger", 2), ("shortsword", 1), ("shortbow", 1)],
            &[
                ("Arrows", 20),
                ("Quiver", 1),
                ("Thieves' Tools", 1),
                ("Burglar's Pack", 1),
            ],
            8,
        ),
        (
            "sorcerer",
            None,
            false,
            &[("spear", 1), ("dagger", 2)],
            &[("Arcane Focus (crystal)", 1), ("Dungeoneer's Pack", 1)],
            28,
        ),
        (
            "warlock",
            Some("leather"),
            false,
            &[("sickle", 1), ("dagger", 2)],
            &[
                ("Arcane Focus (orb)", 1),
                ("Book (occult lore)", 1),
                ("Scholar's Pack", 1),
            ],
            15,
        ),
        (
            "wizard",
            None,
            false,
            &[("dagger", 2), ("quarterstaff", 1)],
            &[("Robe", 1), ("Spellbook", 1), ("Scholar's Pack", 1)],
            5,
        ),
    ];
    for (class, armor, shield, weapons, gear, gold) in a_kits {
        let kits = HeroClass::from_key(class).expect("a class").kits();
        let kit = &kits[0];
        assert_eq!(kit.id, "a", "{class}");
        assert_eq!(kit.armor.map(|armor| armor.key()), armor, "{class} armor");
        assert_eq!(kit.shield, shield, "{class} shield");
        let held: Vec<(&str, u16)> = kit
            .weapons
            .iter()
            .map(|(weapon, count)| (weapon.facts().id, *count))
            .collect();
        assert_eq!(held, weapons, "{class} weapons");
        assert_eq!(kit.gear, gear, "{class} gear");
        assert_eq!(kit.gold_gp, gold, "{class} gold");
    }
    let gold_choices: [(&str, &[u32]); 12] = [
        ("barbarian", &[75]),
        ("bard", &[90]),
        ("cleric", &[110]),
        ("druid", &[50]),
        ("fighter", &[155]),
        ("monk", &[50]),
        ("paladin", &[150]),
        ("ranger", &[150]),
        ("rogue", &[100]),
        ("sorcerer", &[50]),
        ("warlock", &[100]),
        ("wizard", &[55]),
    ];
    for (class, golds) in gold_choices {
        let kits = HeroClass::from_key(class).expect("a class").kits();
        let gold_only: Vec<u32> = kits[1..]
            .iter()
            .filter(|kit| kit.armor.is_none() && kit.weapons.is_empty() && kit.gear.is_empty())
            .map(|kit| kit.gold_gp)
            .collect();
        assert_eq!(gold_only, golds, "{class} gold choices");
    }
    // The Fighter's B is the second kit: Studded Leather, Scimitar, Shortsword, Longbow, 20 Arrows,
    // Quiver, Dungeoneer's Pack and 11 GP.
    let fighter_b = &HeroClass::Fighter.kits()[1];
    assert_eq!(
        (fighter_b.id, fighter_b.gold_gp, fighter_b.weapons.len()),
        ("b", 11, 3)
    );
}

#[test]
fn a_kit_pick_names_the_kit_by_its_id_not_its_place() {
    let groups = build_groups(&level_one("fighter"));
    let kits = groups
        .iter()
        .find(|group| group.id == "class-equipment")
        .expect("the class's kits are asked");
    let ids: Vec<_> = kits
        .options
        .iter()
        .map(|option| option.id.as_str())
        .collect();
    assert_eq!(ids, ["a", "b", "c"]);
    let mut built = level_one("fighter");
    built.insert("class-equipment".to_owned(), "b".to_owned());
    let sheet = derive_hero("hero-1", "Brin Ashford", &built).expect("legal");
    assert!(
        sheet.equipment.iter().any(|item| item.contains("Longbow")),
        "{:?}",
        sheet.equipment
    );
}

#[test]
fn low_dexterity_never_lowers_heavy_armor_class() {
    // Paladin: Chain Mail 16 + Shield 2 = 18 whatever the Dexterity modifier (SRD p. 53, 91).
    let mut built = level_one("paladin");
    built.insert("dexterity".to_owned(), "8".to_owned());
    built.insert("intelligence".to_owned(), "10".to_owned());
    let sheet = derive_hero("hero-1", "Brin Ashford", &built).expect("legal");
    assert_eq!(sheet.armor_class.value, 18);
}

#[test]
fn skilled_trains_any_mix_of_skills_and_tools() {
    let mut built = level_one("fighter");
    built.insert("species".to_owned(), "human".to_owned());
    built.insert("versatile".to_owned(), "skilled".to_owned());
    let groups = build_groups(&built);
    let skilled = groups
        .iter()
        .find(|group| group.id == "skilled")
        .expect("Skilled asks for three");
    assert!(
        skilled
            .options
            .iter()
            .any(|option| option.id == "smiths-tools")
    );
    assert!(skilled.options.iter().any(|option| option.id == "arcana"));
}

#[test]
fn the_blowgun_is_martial_so_only_a_class_with_martial_training_may_master_it() {
    use super::catalog::Weapon;
    assert!(Weapon::Blowgun.martial());
    let offers = |class: &str| -> bool {
        build_groups(&level_one(class))
            .iter()
            .find(|group| group.id == "weapon-mastery")
            .is_some_and(|group| group.options.iter().any(|option| option.id == "blowgun"))
    };
    // Fighter, Paladin and Ranger have Martial training; a Rogue only Finesse or Light Martial
    // weapons, and the Blowgun has neither (SRD pp. 28, 47, 57, 62, 91).
    assert!(offers("fighter"));
    assert!(offers("paladin"));
    assert!(offers("ranger"));
    assert!(!offers("rogue"));
    // Its damage is 1 flat; the sheet still writes a line the live dice reader takes.
    let dice: crate::roll::DiceExpression = super::numbers::dice_text_for_test(0, 2);
    assert_eq!((dice.count, dice.modifier), (0, 3));
}

#[test]
fn a_chains_learned_find_familiar_is_not_a_ritual_and_a_cast_names_its_grant() {
    let chain = with(level_one("warlock"), &[("invocation", "pact-of-the-chain")]);
    let sheet = derive_hero("hero-1", "Brin Ashford", &chain).expect("legal");
    // Find Familiar has the Ritual tag, but the Chain grants it at will, as a Magic action.
    assert!(matches!(
        super::plan_cast(&sheet, "find-familiar", 1, true),
        Err(super::CastError::NotARitual { .. })
    ));
    let plan = super::plan_cast_from(&sheet, "find-familiar", 1, false, Some("feature"), &|_| {
        true
    })
    .expect("the Chain's grant casts");
    assert_eq!(plan.casting_time, "Magic action (Pact of the Chain)");
}

#[test]
fn a_forest_gnome_tome_warlock_is_not_offered_the_spell_its_species_already_prepares() {
    let built = with(
        level_one("warlock"),
        &[
            ("species", "gnome"),
            ("gnomish-lineage", "forest-gnome"),
            ("species-spellcasting", "charisma"),
            ("invocation", "pact-of-the-tome"),
        ],
    );
    let groups = build_groups(&built);
    let rituals = groups
        .iter()
        .find(|group| group.id == "tome-rituals")
        .expect("the book holds rituals");
    assert!(
        !rituals
            .options
            .iter()
            .any(|option| option.id == "speak-with-animals")
    );
    // The lineage cantrip is the Warlock's own too, so the book does not offer it.
    let cantrips = groups
        .iter()
        .find(|group| group.id == "tome-cantrips")
        .expect("the book holds cantrips");
    assert!(
        !cantrips
            .options
            .iter()
            .any(|option| option.id == "minor-illusion")
    );
    let picked = with(
        built,
        &[
            ("tome-cantrip-1", "guidance"),
            ("tome-cantrip-2", "sacred-flame"),
            ("tome-cantrip-3", "mending"),
            ("tome-ritual-1", "speak-with-animals"),
            ("tome-ritual-2", "detect-magic"),
        ],
    );
    assert!(problems(&picked).contains(&(
        JourneyRuleError::InvalidChoice,
        Some("tome-ritual-1".to_owned())
    )));
}

#[test]
fn skilled_refuses_a_tool_the_class_or_background_already_trains() {
    // A Rogue has Thieves' Tools; the Criminal background has them too.
    let mut built = level_one("rogue");
    built.insert("species".to_owned(), "human".to_owned());
    built.insert("versatile".to_owned(), "skilled".to_owned());
    let groups = build_groups(&built);
    let skilled = groups
        .iter()
        .find(|group| group.id == "skilled")
        .expect("Skilled asks for three");
    assert!(
        !skilled
            .options
            .iter()
            .any(|option| option.id == "thieves-tools")
    );
    let wasted = with(
        built,
        &[
            ("skilled-1", "thieves-tools"),
            ("skilled-2", "forgery-kit"),
            ("skilled-3", "disguise-kit"),
        ],
    );
    assert!(problems(&wasted).contains(&(
        JourneyRuleError::InvalidChoice,
        Some("skilled-1".to_owned())
    )));
}

#[test]
fn a_quick_build_takes_each_classs_first_kit_by_its_id() {
    // A quick build names the class's first kit by the id the kits file gives it (for the bundled
    // file `a`); the reordered-file case is the loader's (`a_kit_is_known_by_its_id...`).
    let first = |class: HeroClass| class.kits()[0].id;
    for class in HeroClass::ALL {
        let mut pick = |count: usize| count / 2;
        let built = surprise_build(&picks(&[("class", &option_id(class.key()))]), &mut pick);
        assert_eq!(
            built.get("class-equipment").map(String::as_str),
            Some(first(*class)),
            "{class:?}"
        );
    }
}

#[test]
fn class_features_never_mention_dungeon_master_and_name_storyteller() {
    for class in HeroClass::ALL {
        let sheet = sheet_of(class.key());
        for (name, description) in &sheet.class_features {
            assert!(
                !description.to_ascii_lowercase().contains("dungeon master"),
                "class {} feature {name} must not mention dungeon master: {description}",
                class.key()
            );
        }
    }
    assert!(sheet_of("paladin").class_features["lay_on_hands"].contains("Storyteller"));
    assert!(sheet_of("warlock").class_features["eldritch_invocations"].contains("Storyteller"));
    assert!(sheet_of("wizard").class_features["arcane_recovery"].contains("Storyteller"));
}
