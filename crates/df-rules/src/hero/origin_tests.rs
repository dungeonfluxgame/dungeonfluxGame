//! Conformance of every SRD species and background to SRD 5.2.1 (pp. 83-87): each species' size,
//! Speed, Darkvision, resistance, Hit Point bonus and lineage cantrips; each background's ability
//! increases, skills, tool, Origin feat (with a Magic Initiate's spells) and equipment; and that
//! nothing the SRD does not print is offered.
use std::collections::BTreeMap;

use super::{HeroSheet, derive_hero, hero_offers};

fn picks(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(slot, value)| ((*slot).to_owned(), (*value).to_owned()))
        .collect()
}

/// A Fighter on the standard array row, with `species` picks and `background` picks added; the
/// class skills are Survival and Perception, which no species or background below grants.
fn fighter(species: &[(&str, &str)], background: &[(&str, &str)]) -> BTreeMap<String, String> {
    let mut built = picks(&[
        ("class", "fighter"),
        ("ability-method", "standard-array"),
        ("strength", "15"),
        ("dexterity", "14"),
        ("constitution", "13"),
        ("intelligence", "8"),
        ("wisdom", "10"),
        ("charisma", "12"),
        ("class-skill-1", "survival"),
        ("class-skill-2", "perception"),
        ("language-1", "dwarvish"),
        ("language-2", "giant"),
        ("alignment", "neutral"),
        ("class-equipment", "a"),
        ("background-equipment", "a"),
        ("fighting-style", "defense"),
        ("mastery-1", "greatsword"),
        ("mastery-2", "flail"),
        ("mastery-3", "longsword"),
    ]);
    for (slot, value) in species.iter().chain(background) {
        built.insert((*slot).to_owned(), (*value).to_owned());
    }
    built
}

fn sheet(built: &BTreeMap<String, String>) -> HeroSheet {
    derive_hero("hero-1", "Brin Ashford", built).unwrap_or_else(|problems| {
        panic!("a legal build: {problems:?}");
    })
}

const CRIMINAL: [(&str, &str); 4] = [
    ("background", "criminal"),
    ("ability-increase", "one-each"),
    ("class-skill-1", "survival"),
    ("class-skill-2", "perception"),
];

/// What SRD 5.2.1 gives each species (and lineage) at level 1: its picks, Speed, size, Darkvision,
/// its Hit Point bonus per level and its lineage cantrips.
type Species = (
    &'static [(&'static str, &'static str)],
    u16,
    &'static str,
    Option<u16>,
    Option<&'static str>,
);

const SPECIES: [Species; 15] = [
    (
        &[("species", "dragonborn"), ("draconic-ancestry", "red")],
        30,
        "medium",
        Some(60),
        None,
    ),
    (&[("species", "dwarf")], 30, "medium", Some(120), None),
    (
        &[
            ("species", "elf"),
            ("elven-lineage", "drow"),
            ("keen-senses", "insight"),
            ("species-spellcasting", "wisdom"),
        ],
        30,
        "medium",
        Some(120),
        Some("Dancing Lights"),
    ),
    (
        &[
            ("species", "elf"),
            ("elven-lineage", "high-elf"),
            ("keen-senses", "insight"),
            ("species-spellcasting", "intelligence"),
        ],
        30,
        "medium",
        Some(60),
        Some("Prestidigitation"),
    ),
    (
        &[
            ("species", "elf"),
            ("elven-lineage", "wood-elf"),
            ("keen-senses", "insight"),
            ("species-spellcasting", "wisdom"),
        ],
        35,
        "medium",
        Some(60),
        Some("Druidcraft"),
    ),
    (
        &[
            ("species", "gnome"),
            ("gnomish-lineage", "forest-gnome"),
            ("species-spellcasting", "intelligence"),
        ],
        30,
        "small",
        Some(60),
        Some("Minor Illusion"),
    ),
    (
        &[
            ("species", "gnome"),
            ("gnomish-lineage", "rock-gnome"),
            ("species-spellcasting", "intelligence"),
        ],
        30,
        "small",
        Some(60),
        Some("Mending and Prestidigitation"),
    ),
    (
        &[("species", "goliath"), ("giant-ancestry", "stone")],
        35,
        "medium",
        None,
        None,
    ),
    (&[("species", "halfling")], 30, "small", None, None),
    (
        &[
            ("species", "human"),
            ("species-size", "medium"),
            ("human-skill", "insight"),
            ("versatile", "savage-attacker"),
        ],
        30,
        "medium",
        None,
        None,
    ),
    (
        &[
            ("species", "human"),
            ("species-size", "small"),
            ("human-skill", "insight"),
            ("versatile", "savage-attacker"),
        ],
        30,
        "small",
        None,
        None,
    ),
    (&[("species", "orc")], 30, "medium", Some(120), None),
    (
        &[
            ("species", "tiefling"),
            ("fiendish-legacy", "infernal"),
            ("species-size", "small"),
            ("species-spellcasting", "charisma"),
        ],
        30,
        "small",
        Some(60),
        Some("Fire Bolt and Thaumaturgy"),
    ),
    (
        &[
            ("species", "tiefling"),
            ("fiendish-legacy", "abyssal"),
            ("species-size", "medium"),
            ("species-spellcasting", "charisma"),
        ],
        30,
        "medium",
        Some(60),
        Some("Poison Spray and Thaumaturgy"),
    ),
    (
        &[
            ("species", "tiefling"),
            ("fiendish-legacy", "chthonic"),
            ("species-size", "medium"),
            ("species-spellcasting", "wisdom"),
        ],
        30,
        "medium",
        Some(60),
        Some("Chill Touch and Thaumaturgy"),
    ),
];

#[test]
fn every_srd_species_and_lineage_has_its_level_one_traits() {
    for (species, speed, size, darkvision, cantrips) in SPECIES {
        let sheet = sheet(&fighter(species, &CRIMINAL));
        let name = format!("{species:?}");
        assert_eq!(sheet.speed_feet, Some(speed), "{name} speed");
        assert_eq!(sheet.size, Some(size), "{name} size");
        assert_eq!(sheet.darkvision_feet, darkvision, "{name} darkvision");
        match cantrips {
            Some(names) => {
                let text = sheet
                    .species_traits
                    .get("lineage_cantrips")
                    .expect("cantrips");
                assert!(text.contains(names), "{name}: {text}");
            }
            None => assert!(
                !sheet.species_traits.contains_key("lineage_cantrips"),
                "{name}"
            ),
        }
    }
}

/// The picks of the first species row that holds `species` and every id of `with`.
fn species_row(species: &str, with: &[&str]) -> &'static [(&'static str, &'static str)] {
    SPECIES
        .iter()
        .map(|row| row.0)
        .find(|row| {
            row.contains(&("species", species))
                && with.iter().all(|id| row.iter().any(|pick| pick.1 == *id))
        })
        .unwrap_or_else(|| panic!("a row for {species} {with:?}"))
}

#[test]
fn each_species_sheet_words_its_level_one_traits_as_the_srd_does_or_says_it_is_not_in_play() {
    let of = |species: &str, with: &[&str]| sheet(&fighter(species_row(species, with), &CRIMINAL));
    let said = |sheet: &HeroSheet, key: &str| -> String {
        sheet.species_traits.get(key).cloned().unwrap_or_default()
    };
    let not_in_play = |sheet: &HeroSheet, subject: &str| {
        sheet
            .not_in_play
            .iter()
            .any(|mark| mark.note.contains(subject))
    };
    // SRD 5.2.1 pp. 84-86.
    let dragonborn = of("dragonborn", &["red"]);
    let breath = said(&dragonborn, "breath_weapon");
    assert!(breath.contains("15-foot Cone") && breath.contains("30-foot Line 5 feet wide"));
    assert!(breath.contains("1d10 fire damage"), "{breath}");
    let elf = of("elf", &["high-elf"]);
    let trance = said(&elf, "trance");
    assert!(trance.contains("magic cannot put you to sleep"), "{trance}");
    assert!(
        trance.contains("4 hours") && !trance.contains("semiconscious"),
        "{trance}"
    );
    assert!(not_in_play(&elf, "Fey Ancestry"));
    let orc = of("orc", &[]);
    let rush = said(&orc, "adrenaline_rush");
    assert!(
        rush.contains("regain all expended uses when you finish a Short or Long Rest")
            && !rush.contains("per Long Rest"),
        "{rush}"
    );
    assert!(said(&orc, "relentless_endurance").contains("1 Hit Point"));
    let dwarf = of("dwarf", &[]);
    assert!(said(&dwarf, "stonecunning").contains("Tremorsense 60 feet"));
    assert!(not_in_play(&dwarf, "Stonecunning"));
    let human = of("human", &[]);
    assert!(said(&human, "resourceful").contains("Heroic Inspiration"));
    assert!(not_in_play(&human, "Resourceful"));
    let rock = of("gnome", &["rock-gnome"]);
    assert!(said(&rock, "gnomish_cunning").contains("Intelligence, Wisdom and Charisma"));
    assert!(!not_in_play(&rock, "Gnomish Cunning"));
    // A Forest Gnome has Speak with Animals always prepared and cast it a Proficiency Bonus number
    // of times a Long Rest with no slot (p. 85).
    let forest = of("gnome", &["forest-gnome"]);
    let granted = forest
        .spellcasting
        .as_ref()
        .expect("a Forest Gnome casts")
        .grants("speak-with-animals")
        .collect::<Vec<_>>();
    assert_eq!(granted.len(), 1);
    assert!(granted[0].always && granted[0].prepared);
    assert_eq!(granted[0].free_use, Some("gnomish_lineage"));
    assert!(
        forest
            .limited_uses
            .iter()
            .any(|uses| uses.feature == "gnomish_lineage" && uses.maximum == 2)
    );
    assert!(!not_in_play(&forest, "Speak with Animals"));
    assert!(
        forest
            .spellcasting
            .as_ref()
            .is_some_and(|casting| casting.grants("minor-illusion").count() == 1)
    );
}

#[test]
fn a_species_resistance_and_hit_point_bonus_are_applied() {
    let fighter_hp = |species: &[(&str, &str)]| sheet(&fighter(species, &CRIMINAL));
    // d10 + Constitution 14 (+2) = 12; the Dwarf's Dwarven Toughness adds 1.
    assert_eq!(fighter_hp(&[("species", "orc")]).hit_points.maximum, 12);
    assert_eq!(fighter_hp(&[("species", "dwarf")]).hit_points.maximum, 13);
    assert_eq!(
        fighter_hp(&[("species", "dwarf")]).species_traits["damage_resistance"],
        "Resistance to poison damage."
    );
    let dragonborn = fighter_hp(&[("species", "dragonborn"), ("draconic-ancestry", "red")]);
    assert_eq!(
        dragonborn.species_traits["damage_resistance"],
        "Resistance to fire damage."
    );
    let abyssal = fighter_hp(&[
        ("species", "tiefling"),
        ("fiendish-legacy", "abyssal"),
        ("species-size", "medium"),
        ("species-spellcasting", "charisma"),
    ]);
    assert_eq!(
        abyssal.species_traits["damage_resistance"],
        "Resistance to poison damage."
    );
    // Charisma 12 is +1: the lineage cantrips cast with DC 8 + 1 + 2.
    assert!(abyssal.species_traits["lineage_cantrips"].contains("spell save DC 11"));
    assert!(
        fighter_hp(&[("species", "halfling")])
            .species_traits
            .contains_key("luck")
    );
    // The Elf's Keen Senses and the Human's Skillful are proficiencies from the species.
    let elf = fighter_hp(SPECIES[2].0);
    assert_eq!(elf.skill_proficiencies["insight"], "Elf Keen Senses");
    let human = fighter_hp(SPECIES[9].0);
    assert_eq!(human.skill_proficiencies["insight"], "Human Skillful");
    assert_eq!(human.origin_feats.len(), 2);
    assert!(human.origin_feats[1].contains("Savage Attacker (Human Versatile)"));
}

#[test]
fn the_offers_hold_exactly_the_srd_species_and_backgrounds() {
    let offers = hero_offers();
    let species: Vec<_> = offers
        .species
        .iter()
        .map(|offer| offer.title.as_str())
        .collect();
    assert_eq!(
        species,
        [
            "Dragonborn",
            "Dwarf",
            "Elf",
            "Gnome",
            "Goliath",
            "Halfling",
            "Human",
            "Orc",
            "Tiefling"
        ]
    );
    let backgrounds: Vec<_> = offers
        .backgrounds
        .iter()
        .map(|offer| offer.title.as_str())
        .collect();
    assert_eq!(backgrounds, ["Acolyte", "Criminal", "Sage", "Soldier"]);
}

/// What SRD 5.2.1 gives each background (p. 83): its picks, three abilities, Origin feat, two
/// skills, tool and the gold of its equipment choice A.
type Background = (
    &'static [(&'static str, &'static str)],
    [&'static str; 3],
    &'static str,
    [&'static str; 2],
    &'static str,
    u32,
);

const BACKGROUNDS: [Background; 4] = [
    (
        &[
            ("background", "acolyte"),
            ("background-cantrip-1", "guidance"),
            ("background-cantrip-2", "light"),
            ("background-spell", "bless"),
            ("background-casting-ability", "wisdom"),
        ],
        ["int", "wis", "cha"],
        "Magic Initiate (Cleric) (Acolyte background): Guidance and Light, and Bless once per \
            Long Rest without a slot; Wisdom is the spellcasting ability",
        ["insight", "religion"],
        "Calligrapher's Supplies",
        8,
    ),
    (
        &[("background", "criminal")],
        ["dex", "con", "int"],
        "Alert (Criminal background)",
        ["sleight_of_hand", "stealth"],
        "Thieves' Tools",
        16,
    ),
    (
        &[
            ("background", "sage"),
            ("background-cantrip-1", "fire-bolt"),
            ("background-cantrip-2", "light"),
            ("background-spell", "magic-missile"),
            ("background-casting-ability", "intelligence"),
        ],
        ["con", "int", "wis"],
        "Magic Initiate (Wizard) (Sage background): Fire Bolt and Light, and Magic Missile once \
            per Long Rest without a slot; Intelligence is the spellcasting ability",
        ["arcana", "history"],
        "Calligrapher's Supplies",
        8,
    ),
    (
        &[("background", "soldier"), ("gaming-set", "dice")],
        ["str", "dex", "con"],
        "Savage Attacker (Soldier background)",
        ["athletics", "intimidation"],
        "Gaming Set (Dice)",
        14,
    ),
];

#[test]
fn every_srd_background_gives_its_increases_skills_tool_feat_and_equipment() {
    for (background, abilities, feat, skills, tool, gold) in BACKGROUNDS {
        let name = format!("{background:?}");
        // +1 to each of the three abilities.
        let one_each = sheet(&fighter(
            &[("species", "orc")],
            &with_increase(background, "one-each"),
        ));
        let base = [15_u8, 14, 13, 8, 10, 12];
        let keys = ["str", "dex", "con", "int", "wis", "cha"];
        let scores = [
            one_each.ability_scores.strength,
            one_each.ability_scores.dexterity,
            one_each.ability_scores.constitution,
            one_each.ability_scores.intelligence,
            one_each.ability_scores.wisdom,
            one_each.ability_scores.charisma,
        ];
        for (index, key) in keys.iter().enumerate() {
            let raised = u8::from(abilities.contains(key));
            assert_eq!(scores[index], base[index] + raised, "{name} {key}");
        }
        assert_eq!(one_each.origin_feats, [feat], "{name} feat");
        for skill in skills {
            assert!(
                one_each.skill_proficiencies[skill].ends_with("background"),
                "{name} {skill}"
            );
        }
        assert!(
            one_each.tool_proficiencies.contains(&tool.to_owned()),
            "{name} tool"
        );
        assert_eq!(one_each.coins_gp, 4 + gold, "{name} gold of choice A");
        // +2 and +1 on two of the three.
        let two_and_one = with_pairs(
            background,
            &[
                ("ability-increase", "two-and-one"),
                ("increase-two", increase_id(abilities[0])),
                ("increase-one", increase_id(abilities[1])),
            ],
        );
        let sheet = sheet(&fighter(&[("species", "orc")], &two_and_one));
        let raised = |key: &str| {
            let index = keys
                .iter()
                .position(|candidate| *candidate == key)
                .expect("an ability");
            [
                sheet.ability_scores.strength,
                sheet.ability_scores.dexterity,
                sheet.ability_scores.constitution,
                sheet.ability_scores.intelligence,
                sheet.ability_scores.wisdom,
                sheet.ability_scores.charisma,
            ][index]
                - base[index]
        };
        assert_eq!(
            (
                raised(abilities[0]),
                raised(abilities[1]),
                raised(abilities[2])
            ),
            (2, 1, 0),
            "{name}"
        );
        // Choice B is 50 GP and no gear.
        let mut gold_only = fighter(
            &[("species", "orc")],
            &with_increase(background, "one-each"),
        );
        gold_only.insert("background-equipment".to_owned(), "b".to_owned());
        assert_eq!(
            self::sheet(&gold_only).coins_gp,
            4 + 50,
            "{name} gold alternative"
        );
    }
}

fn increase_id(key: &str) -> &'static str {
    match key {
        "str" => "strength",
        "dex" => "dexterity",
        "con" => "constitution",
        "int" => "intelligence",
        "wis" => "wisdom",
        _ => "charisma",
    }
}

fn with_increase(
    background: &'static [(&'static str, &'static str)],
    increase: &'static str,
) -> Vec<(&'static str, &'static str)> {
    let mut all = background.to_vec();
    all.push(("ability-increase", increase));
    all
}

fn with_pairs(
    background: &'static [(&'static str, &'static str)],
    more: &[(&'static str, &'static str)],
) -> Vec<(&'static str, &'static str)> {
    let mut all = background.to_vec();
    all.extend_from_slice(more);
    all
}

#[test]
fn magic_initiate_asks_for_its_list_spells_and_a_spellcasting_ability() {
    let sage_without = fighter(
        &[("species", "orc")],
        &[("background", "sage"), ("ability-increase", "one-each")],
    );
    let problems: Vec<_> = derive_hero("hero-1", "Brin", &sage_without)
        .expect_err("the spells are not picked")
        .into_iter()
        .filter_map(|problem| problem.group)
        .collect();
    assert_eq!(
        problems,
        [
            "background-cantrip-1",
            "background-cantrip-2",
            "background-spell",
            "background-casting-ability"
        ]
    );
    // A spell off the Sage's Wizard list is refused.
    let off_list = fighter(
        &[("species", "orc")],
        &[
            ("background", "sage"),
            ("ability-increase", "one-each"),
            ("background-cantrip-1", "sacred-flame"),
            ("background-cantrip-2", "light"),
            ("background-spell", "magic-missile"),
            ("background-casting-ability", "intelligence"),
        ],
    );
    let refused: Vec<_> = derive_hero("hero-1", "Brin", &off_list)
        .expect_err("a Cleric cantrip is not on the Wizard list")
        .into_iter()
        .filter_map(|problem| problem.group)
        .collect();
    assert_eq!(refused, ["background-cantrip-1"]);
    // A Human who takes Magic Initiate for its Versatile trait chooses its list and spells too.
    let human = fighter(
        &[
            ("species", "human"),
            ("species-size", "medium"),
            ("human-skill", "insight"),
            ("versatile", "magic-initiate"),
            ("versatile-spell-list", "druid"),
            ("versatile-cantrip-1", "druidcraft"),
            ("versatile-cantrip-2", "guidance"),
            ("versatile-spell", "goodberry"),
            ("versatile-casting-ability", "wisdom"),
        ],
        &CRIMINAL,
    );
    let sheet = sheet(&human);
    assert!(
        sheet.origin_feats[1].starts_with("Magic Initiate (Druid) (Human Versatile): Druidcraft"),
        "{:?}",
        sheet.origin_feats
    );
}

#[test]
fn two_magic_initiates_that_give_one_spell_keep_both_grants_with_their_own_ability() {
    // A Human Sage (Magic Initiate, Wizard list) who also takes Magic Initiate as the Versatile
    // feat from the Druid list: Detect Magic is on both lists (SRD p. 87), with an ability each.
    let both = fighter(
        &[
            ("species", "human"),
            ("species-size", "medium"),
            ("human-skill", "insight"),
            ("versatile", "magic-initiate"),
            ("versatile-spell-list", "druid"),
            ("versatile-cantrip-1", "druidcraft"),
            ("versatile-cantrip-2", "guidance"),
            ("versatile-spell", "detect-magic"),
            ("versatile-casting-ability", "wisdom"),
        ],
        &[
            ("background", "sage"),
            ("ability-increase", "one-each"),
            ("background-cantrip-1", "light"),
            ("background-cantrip-2", "mage-hand"),
            ("background-spell", "detect-magic"),
            ("background-casting-ability", "intelligence"),
        ],
    );
    let sheet = sheet(&both);
    let casting = sheet.spellcasting.as_ref().expect("both feats cast");
    let grants: Vec<_> = casting
        .grants("detect-magic")
        .map(|grant| (grant.source, grant.ability, grant.free_use))
        .collect();
    assert_eq!(
        grants,
        [
            (
                super::SpellSource::Feat,
                "int",
                Some("magic_initiate_background")
            ),
            (
                super::SpellSource::Feat,
                "wis",
                Some("magic_initiate_versatile")
            ),
        ]
    );
    // Each row's button names its own grant, and the cast is paid by exactly that grant.
    let ids: Vec<String> = casting
        .grants("detect-magic")
        .map(|grant| grant.grant_id())
        .collect();
    assert_eq!(
        ids,
        [
            "feat~int~magic_initiate_background",
            "feat~wis~magic_initiate_versatile"
        ]
    );
    let wisdom = super::plan_cast_from(&sheet, "detect-magic", 1, false, Some(&ids[1]), &|_| true)
        .expect("the Versatile grant casts");
    assert_eq!(
        (wisdom.ability, wisdom.feature),
        ("wis", Some("magic_initiate_versatile"))
    );
    let intelligence =
        super::plan_cast_from(&sheet, "detect-magic", 1, false, Some(&ids[0]), &|_| true)
            .expect("the background grant casts");
    assert_eq!(
        (intelligence.ability, intelligence.feature),
        ("int", Some("magic_initiate_background"))
    );
}
