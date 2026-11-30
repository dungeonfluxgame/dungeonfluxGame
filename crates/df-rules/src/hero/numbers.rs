//! The numbers of a checked build: the level 1 sheet (SRD 5.2.1 pp. 19-23).
//!
//! Owns `sheet_of`: final ability scores (base, then the background's increases, p. 21),
//! modifiers (p. 21), the level 1 Proficiency Bonus (p. 23), saving throws, skills, Hit Points
//! (p. 23), Armor Class from the starting armour and shield (pp. 23, 92), Speed, Initiative,
//! Passive Perception (p. 22), weapon attacks (pp. 23, 91), healing rolls, equipment, coins and the
//! design-only marks. Every class's level 1 features come from `class_features` (Expertise and a
//! Divine or Primal Order's bonus are in the skill totals; spellcasting numbers and spells). Never
//! does: check a pick (`derive` did) or read a number from the player.
use std::collections::{BTreeMap, BTreeSet};

use super::catalog::{
    Armor, BackgroundTool, CHOSEN_TOOL_GEAR, CONSUMABLE_GEAR, HeroClass, Kit, SHIELD_BONUS,
    UNARMORED_BASE, Weapon, WeaponReach,
};
use super::choices::{DesignOnlyReason, FightingStyle};
use super::class_features::{
    ClassFeatures, MARTIAL_ARTS_FACES, class_features, spellcasting_of, training_of,
    unarmored_defense,
};
use super::derive::{Build, Increase};
use super::sheet::{
    AbilityTable, DesignMark, Explained, HeroSheet, HitPoints, SheetAttack, SheetHealing,
    SheetMastery, StartingItem, StartingKit, short_key,
};
use crate::creation_build::option_label;
use crate::local_journey::{HeroSpecies, OriginFeat, ability_modifier};
use crate::roll::{Ability, AttackStyle, DiceExpression, DieSize, Skill, archery_bonus};
use crate::species::{SpeciesOptions, not_in_play};

/// The Proficiency Bonus of a level 1 character (Character Advancement table, SRD p. 23).
pub const LEVEL_ONE_PROFICIENCY_BONUS: u8 = 2;
/// The rules the sheet is derived from.
pub const HERO_RULES_SOURCE: &str = "SRD 5.2.1";
/// The version of the sheet's shape.
pub const HERO_SHEET_SCHEMA: u32 = 1;
/// Passive Perception is 10 plus the Wisdom (Perception) check modifier (SRD p. 22).
const PASSIVE_BASE: i16 = 10;
/// A weapon attack scores a Critical Hit on a 20 (SRD p. 7).
const CRITICAL_FACE: u8 = 20;
/// The level a creation sheet is at.
const CREATION_LEVEL: u8 = 1;
/// The bonus of the Defense Fighting Style to Armor Class while armoured (SRD p. 88).
const DEFENSE_BONUS: i16 = 1;
/// Speed lost in armour whose Strength score the wearer lacks (SRD p. 92).
const HEAVY_ARMOR_SPEED_LOSS_FEET: u16 = 10;
fn mark(subject: &str, reason: DesignOnlyReason, note: String) -> DesignMark {
    DesignMark {
        subject: subject.to_owned(),
        reason,
        note,
    }
}

fn final_scores(build: &Build) -> [u8; 6] {
    let mut scores = build.base_scores;
    match build.increase {
        Increase::None => {}
        Increase::TwoAndOne { two, one } => {
            scores[two.index()] += 2;
            scores[one.index()] += 1;
        }
        Increase::OneEach(abilities) => {
            for ability in abilities {
                scores[ability.index()] += 1;
            }
        }
    }
    scores
}

fn score_note(build: &Build) -> String {
    let method = if build.method == super::choices::STANDARD_ARRAY {
        "Standard array".to_owned()
    } else {
        let spent: u8 = build
            .base_scores
            .iter()
            .filter_map(|score| {
                super::choices::POINT_COSTS
                    .iter()
                    .find(|(costed, _)| costed == score)
                    .map(|(_, cost)| *cost)
            })
            .sum();
        format!("Point buy ({spent} points)")
    };
    let base = build
        .base_scores
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join("/");
    let background = build.background.title();
    let increase = match build.increase {
        Increase::None => format!(
            "the {background} background's increases are not in play yet (its source is not \
                admitted)"
        ),
        Increase::TwoAndOne { two, one } => format!(
            "the {background} background raises {} by 2 and {} by 1",
            two.key(),
            one.key()
        ),
        Increase::OneEach(abilities) => format!(
            "the {background} background raises {}, {} and {} by 1",
            abilities[0].key(),
            abilities[1].key(),
            abilities[2].key()
        ),
    };
    format!("{method} {base}, then {increase}.")
}

/// The modifier of every ability.
fn modifiers_of(scores: [u8; 6]) -> [i8; 6] {
    scores.map(|score| i8::try_from(ability_modifier(score)).unwrap_or(i8::MAX))
}

/// The spells of a Magic Initiate feat in words: its cantrips, its level 1 spell and its ability.
fn magic_initiate_text(build: &Build, source: &str) -> String {
    build
        .magic_initiates
        .iter()
        .find(|initiate| initiate.source == source)
        .map_or_else(String::new, |initiate| {
            let cantrips = initiate
                .cantrips
                .iter()
                .map(|spell| spell.name)
                .collect::<Vec<_>>()
                .join(" and ");
            format!(
                ": {cantrips}, and {} once per Long Rest without a slot; {} is the \
                    spellcasting ability",
                initiate.spell.name,
                option_label(initiate.ability.key())
            )
        })
}

fn feats_of(build: &Build) -> Vec<(OriginFeat, String)> {
    let mut feats = Vec::new();
    if let Some(srd) = build.srd_background {
        let list = srd
            .feat_list
            .map(|list| format!(" ({list})"))
            .unwrap_or_default();
        let spells = magic_initiate_text(build, "background");
        feats.push((
            srd.feat,
            format!(
                "{}{list} ({} background){spells}",
                srd.feat.title(),
                build.background.title()
            ),
        ));
    }
    if let Some(feat) = build.versatile {
        let list = build
            .versatile_list
            .as_deref()
            .map(|list| format!(" ({})", option_label(list)))
            .unwrap_or_default();
        let spells = magic_initiate_text(build, "Human Versatile");
        feats.push((
            feat,
            format!("{}{list} (Human Versatile){spells}", feat.title()),
        ));
    }
    feats
}

/// The kits the build carries: the class's choice, then the background's.
fn kits_of(build: &Build) -> Vec<Kit> {
    let mut kits = Vec::new();
    if let Some(kit) = build.class.kits().get(build.class_kit) {
        kits.push(*kit);
    }
    if let (Some(srd), Some(index)) = (build.srd_background, build.background_kit) {
        // Choice A is the background's kit; choice B is its gold.
        kits.push(match index {
            0 => srd.kit,
            _ => Kit {
                id: "",
                armor: None,
                shield: false,
                weapons: &[],
                gear: &[],
                gold_gp: super::catalog::background_gold_gp(),
            },
        });
    }
    kits
}

/// The tool a kit's "chosen tool" stands for: the Bard's first instrument, the Monk's tool, the
/// Soldier's gaming set.
fn chosen_tool_title(build: &Build, is_class_kit: bool) -> String {
    if is_class_kit {
        build
            .class_tools
            .first()
            .map_or_else(String::new, |tool| tool.title().to_owned())
    } else {
        build.gaming_set.as_deref().map_or_else(String::new, |set| {
            format!("Gaming Set ({})", option_label(set))
        })
    }
}

fn counted(title: &str, count: u16) -> String {
    if count == 1 {
        title.to_owned()
    } else {
        format!("{title} ({count})")
    }
}

/// The price in copper of one `id` from the SRD equipment catalog, when it lists one (the catalog
/// reads a kit's own ids, such as `arrows`, itself).
fn price_of(id: &str) -> Option<u64> {
    crate::srd_equipment_prices::price_cp(id).map(|price| price.copper())
}

/// The starting equipment of a checked build, item by item, the gold apart, and the gear a ready
/// pose shows (the worn armour, the shield, the class kit's first weapon).
pub(super) fn starting_kit(build: &Build) -> StartingKit {
    let kits = kits_of(build);
    let mut items: Vec<StartingItem> = Vec::new();
    // An item's catalog id is its `catalog_name`'s (a Druidic Focus is a Quarterstaff).
    let mut add_as =
        |name: String, id: String, count: u16| match items.iter_mut().find(|item| item.id == id) {
            Some(item) => item.count = item.count.saturating_add(count),
            None => items.push(StartingItem {
                price_cp: price_of(&id),
                kept: !CONSUMABLE_GEAR.contains(&name.as_str()),
                id,
                name,
                count,
            }),
        };
    for (index, kit) in kits.iter().enumerate() {
        if let Some(armor) = kit.armor {
            let title = armor.facts().title.to_owned();
            add_as(
                title.clone(),
                crate::srd_equipment_prices::item_id(&title),
                1,
            );
        }
        if kit.shield {
            add_as(
                "Shield".to_owned(),
                crate::srd_equipment_prices::item_id("Shield"),
                1,
            );
        }
        for (weapon, count) in kit.weapons {
            // A focus is its own item (its own id), not a second Quarterstaff stack.
            let name = super::catalog::class_weapon_name(build.class, index == 0, *weapon);
            // The focus staves are the SRD's priced, four-pound gear items (pp. 96-97), chosen by
            // the class and the weapon, never by the words of a label.
            let id = super::catalog::focus_item_id(build.class, index == 0, *weapon).map_or_else(
                || crate::srd_equipment_prices::item_id(weapon.facts().title),
                str::to_owned,
            );
            add_as(name, id, *count);
        }
        for (gear, count) in kit.gear {
            let name = if *gear == CHOSEN_TOOL_GEAR {
                chosen_tool_title(build, index == 0)
            } else {
                (*gear).to_owned()
            };
            add_as(
                name.clone(),
                crate::srd_equipment_prices::item_id(&name),
                *count,
            );
        }
    }
    StartingKit {
        items,
        gold_gp: kits.iter().map(|kit| kit.gold_gp).sum(),
        armor: kits
            .iter()
            .find_map(|kit| kit.armor)
            .map(|armor| armor.facts().title.to_owned()),
        shield: kits.iter().any(|kit| kit.shield),
        main_weapon: kits
            .first()
            .and_then(|kit| kit.weapons.first())
            .map(|(weapon, _)| weapon.facts().title.to_owned()),
    }
}

fn equipment_of(build: &Build, kits: &[Kit]) -> Vec<String> {
    let mut equipment = Vec::new();
    for (index, kit) in kits.iter().enumerate() {
        if let Some(armor) = kit.armor {
            let facts = armor.facts();
            equipment.push(if facts.stealth_disadvantage {
                format!(
                    "{} (Disadvantage on Dexterity (Stealth) checks)",
                    facts.title
                )
            } else {
                facts.title.to_owned()
            });
        }
        if kit.shield {
            equipment.push("Shield".to_owned());
        }
        for (weapon, count) in kit.weapons {
            equipment.push(counted(
                &super::catalog::class_weapon_name(build.class, index == 0, *weapon),
                *count,
            ));
        }
        for (gear, count) in kit.gear {
            let title = if *gear == CHOSEN_TOOL_GEAR {
                chosen_tool_title(build, index == 0)
            } else {
                (*gear).to_owned()
            };
            equipment.push(counted(&title, *count));
        }
    }
    equipment
}

fn armor_class(
    kits: &[Kit],
    class: HeroClass,
    modifiers: &AbilityTable<i8>,
    style: Option<FightingStyle>,
) -> (Explained<i16>, Option<Armor>) {
    let worn = kits.iter().find_map(|kit| kit.armor);
    let shield = kits.iter().any(|kit| kit.shield);
    let dexterity = i16::from(modifiers.get(Ability::Dexterity));
    let unarmored = unarmored_defense(class)
        .filter(|(_, with_shield)| worn.is_none() && (*with_shield || !shield));
    let (mut value, mut parts) = match worn {
        Some(armor) => {
            let facts = armor.facts();
            // Heavy armor (a cap of 0) adds no Dexterity modifier, a negative one included.
            let added = match facts.dexterity_cap {
                Some(0) => 0,
                Some(cap) => dexterity.min(i16::from(cap)),
                None => dexterity,
            };
            let part = if facts.dexterity_cap == Some(0) {
                format!("{} {}", facts.title, facts.base)
            } else {
                format!("{} {} + Dexterity {added}", facts.title, facts.base)
            };
            (i16::from(facts.base) + added, vec![part])
        }
        None => {
            let base = i16::try_from(UNARMORED_BASE).unwrap_or(i16::MAX);
            match unarmored {
                Some((ability, _)) => {
                    let added = i16::from(modifiers.get(ability));
                    (
                        base + dexterity + added,
                        vec![format!(
                            "Unarmored Defense: {base} + Dexterity {dexterity} + {} {added}",
                            option_label(ability.key())
                        )],
                    )
                }
                None => (
                    base + dexterity,
                    vec![format!("No armor: {base} + Dexterity {dexterity}")],
                ),
            }
        }
    };
    if shield {
        let bonus = i16::try_from(SHIELD_BONUS).unwrap_or(0);
        value += bonus;
        parts.push(format!("Shield +{bonus}"));
    }
    if worn.is_some() && style == Some(FightingStyle::Defense) {
        value += DEFENSE_BONUS;
        parts.push(format!("Defense +{DEFENSE_BONUS}"));
    }
    (
        Explained {
            value,
            note: format!("{}.", parts.join(", ")),
        },
        worn,
    )
}

/// A damage line as the live dice reader takes it. A weapon with no die (the Blowgun's flat 1
/// damage) is `0d4` with the 1 added to the modifier, so the reader still has dice and a modifier.
fn dice_text(count: u8, die: DieSize, modifier: i16) -> String {
    let (count, modifier) = if count == 0 {
        (0, modifier + 1)
    } else {
        (count, modifier)
    };
    DiceExpression {
        count,
        die,
        modifier,
    }
    .to_string()
}

/// `dice_text` read back as the live dice reader reads it.
#[cfg(test)]
pub(super) fn dice_text_for_test(count: u8, modifier: i16) -> DiceExpression {
    dice_text(count, DieSize::D4, modifier)
        .parse()
        .expect("a line the dice reader takes")
}

/// Whether `weapon` is a Monk weapon: a Simple Melee weapon, or a Martial Melee weapon with the
/// Light property (Martial Arts, SRD p. 49).
fn monk_weapon(weapon: Weapon) -> bool {
    HeroClass::Monk.weapon_training().includes(weapon)
        && weapon.facts().reach != WeaponReach::Ranged
}

fn attacks_of(
    kits: &[Kit],
    class: HeroClass,
    modifiers: &AbilityTable<i8>,
    style: Option<FightingStyle>,
) -> Vec<SheetAttack> {
    let mut attacks: Vec<SheetAttack> = Vec::new();
    let strength = modifiers.get(Ability::Strength);
    let dexterity = modifiers.get(Ability::Dexterity);
    let proficiency = i16::from(LEVEL_ONE_PROFICIENCY_BONUS);
    if class == HeroClass::Monk {
        let ability = if dexterity > strength {
            Ability::Dexterity
        } else {
            Ability::Strength
        };
        let modifier = i16::from(modifiers.get(ability));
        attacks.push(SheetAttack {
            id: "unarmed_strike".to_owned(),
            name: "Unarmed Strike".to_owned(),
            kind: "melee",
            ability: short_key(ability),
            attack_bonus: modifier + proficiency,
            damage: dice_text(1, DieSize::D6, modifier),
            damage_type: "bludgeoning",
            style: None,
        });
    }
    let weapons = kits.iter().flat_map(|kit| kit.weapons.iter());
    for (weapon, _) in weapons {
        let facts = weapon.facts();
        if attacks.iter().any(|attack| attack.id == facts.id) {
            continue;
        }
        let martial_arts = class == HeroClass::Monk && monk_weapon(*weapon);
        let ability = match facts.reach {
            WeaponReach::Ranged => Ability::Dexterity,
            _ if (facts.finesse || martial_arts) && dexterity > strength => Ability::Dexterity,
            _ => Ability::Strength,
        };
        let modifier = i16::from(modifiers.get(ability));
        let ranged = facts.reach == WeaponReach::Ranged;
        let attack_style = match style {
            Some(FightingStyle::Archery) if ranged => Some(AttackStyle::Archery),
            Some(FightingStyle::GreatWeaponFighting) if !ranged && weapon.two_handed() => {
                Some(AttackStyle::GreatWeaponFighting)
            }
            _ => None,
        };
        let style_bonus = archery_bonus(attack_style == Some(AttackStyle::Archery), ranged);
        // The Martial Arts die stands in for a Monk weapon's own die when it is larger.
        let (dice, die) = if martial_arts && facts.die.sides() < u16::from(MARTIAL_ARTS_FACES) {
            (1, DieSize::D6)
        } else {
            (facts.dice, facts.die)
        };
        attacks.push(SheetAttack {
            id: facts.id.to_owned(),
            name: facts.title.to_owned(),
            kind: match facts.reach {
                WeaponReach::Melee => "melee",
                WeaponReach::MeleeOrThrown => "melee_or_thrown",
                WeaponReach::Ranged => "ranged",
            },
            ability: short_key(ability),
            attack_bonus: modifier + proficiency + style_bonus,
            damage: dice_text(dice, die, modifier),
            damage_type: facts.damage_type,
            style: attack_style,
        });
    }
    attacks
}

/// The lineage cantrips the species teaches, as a sentence: which cantrips, the ability they cast
/// with and its numbers (SRD pp. 84-86).
fn lineage_trait(
    build: &Build,
    cantrips: &[&'static str],
    modifiers: &AbilityTable<i8>,
) -> Option<String> {
    let names = cantrips
        .iter()
        .filter_map(|id| crate::spells::spell(id))
        .map(|spell| spell.name)
        .collect::<Vec<_>>();
    if names.is_empty() {
        return None;
    }
    let numbers = build.species_ability.map(|ability| {
        let attack = i16::from(modifiers.get(ability)) + i16::from(LEVEL_ONE_PROFICIENCY_BONUS);
        format!(
            "; {} is the spellcasting ability (spell save DC {}, spell attack {attack:+})",
            option_label(ability.key()),
            8 + attack
        )
    });
    Some(format!(
        "You know the {} cantrip{}{}.",
        names.join(" and "),
        if names.len() > 1 { "s" } else { "" },
        numbers.unwrap_or_default()
    ))
}

fn species_traits(
    build: &Build,
    modifiers: &AbilityTable<i8>,
) -> (BTreeMap<String, String>, Vec<DesignMark>) {
    let mut traits = BTreeMap::new();
    let mut marks = Vec::new();
    let (Some(species), Some(options)) = (build.species.srd(), build.species_options) else {
        marks.push(mark(
            build.species.title(),
            DesignOnlyReason::SourceNotAdmitted,
            format!(
                "The {} is a 2024 core species SRD 5.2.1 does not print; its traits (size, \
                    speed and the rest) wait for the source to be admitted.",
                build.species.title()
            ),
        ));
        return (traits, marks);
    };
    let combat = options.combat_traits(species);
    if let Some(range) = combat.darkvision_ft {
        traits.insert("darkvision".to_owned(), format!("Darkvision {range} feet."));
    }
    if let Some(damage) = options.resistance(species) {
        traits.insert(
            "damage_resistance".to_owned(),
            format!("Resistance to {} damage.", damage.key()),
        );
    }
    if combat.hit_points_per_level > 0 {
        traits.insert(
            "hit_point_bonus".to_owned(),
            format!(
                "Hit Point maximum +{} per level.",
                combat.hit_points_per_level
            ),
        );
    }
    if combat.reroll_natural_ones {
        traits.insert(
            "luck".to_owned(),
            "A 1 on the d20 of a D20 Test may be rerolled; the new roll is used.".to_owned(),
        );
    }
    if let Some(text) = lineage_trait(build, &options.lineage_cantrips(species), modifiers) {
        traits.insert("lineage_cantrips".to_owned(), text);
    }
    for (key, text) in origin_trait_sentences(species, options, modifiers) {
        traits.insert(key.to_owned(), text);
    }
    for gap in not_in_play(species, options) {
        marks.push(mark(
            gap,
            DesignOnlyReason::NotInPlayYet,
            format!("{}: {gap} is not in play yet.", build.species.title()),
        ));
    }
    (traits, marks)
}

/// The inherited traits the sheet words but play cannot yet apply by itself (SRD pp. 84-86): each
/// is shown so the player and the dungeon master read it, and the matching "Not in play yet" mark
/// says the table does not apply it automatically.
fn origin_trait_sentences(
    species: HeroSpecies,
    options: SpeciesOptions,
    modifiers: &AbilityTable<i8>,
) -> Vec<(&'static str, String)> {
    let bonus = i16::from(LEVEL_ONE_PROFICIENCY_BONUS);
    let mut sentences = Vec::new();
    match species {
        HeroSpecies::Dwarf => sentences.push((
            "stonecunning",
            "Bonus Action, a number of times equal to your Proficiency Bonus per Long Rest: \
                Tremorsense 60 feet for 10 minutes while on or touching stone."
                .to_owned(),
        )),
        HeroSpecies::Elf => sentences.push((
            "trance",
            "You do not need to sleep, and magic cannot put you to sleep. You can finish a Long \
                Rest in 4 hours of trancelike meditation, during which you stay conscious."
                .to_owned(),
        )),
        HeroSpecies::Gnome => sentences.push((
            "gnomish_cunning",
            "Advantage on Intelligence, Wisdom and Charisma saving throws.".to_owned(),
        )),
        HeroSpecies::Human => sentences.push((
            "resourceful",
            "You gain Heroic Inspiration whenever you finish a Long Rest.".to_owned(),
        )),
        HeroSpecies::Orc => {
            sentences.push((
                "adrenaline_rush",
                format!(
                    "Take the Dash action as a Bonus Action, {bonus} times (your Proficiency \
                        Bonus), and regain all expended uses when you finish a Short or Long \
                        Rest; each time you gain Temporary Hit Points equal to your Proficiency \
                        Bonus ({bonus})."
                ),
            ));
            sentences.push((
                "relentless_endurance",
                "Once per Long Rest, when damage would drop you to 0 Hit Points without killing \
                    you outright, you drop to 1 Hit Point instead."
                    .to_owned(),
            ));
        }
        HeroSpecies::Dragonborn => {
            let damage = options
                .resistance(species)
                .map_or("the ancestry's", |damage| damage.key());
            let save = 8 + i16::from(modifiers.get(Ability::Constitution)) + bonus;
            sentences.push((
                "breath_weapon",
                format!(
                    "When you take the Attack action you may replace one attack with a \
                        15-foot Cone or a 30-foot Line 5 feet wide (choose each time): Dexterity \
                        save DC {save}, 1d10 {damage} damage (half on a success), {bonus} times \
                        per Long Rest."
                ),
            ));
        }
        _ => {}
    }
    sentences
}

fn masteries_of(build: &Build) -> Vec<SheetMastery> {
    build
        .masteries
        .iter()
        .map(|weapon| SheetMastery {
            id: weapon.facts().id,
            name: weapon.facts().title,
            mastery: weapon.mastery().title(),
        })
        .collect()
}

fn feat_marks(feats: &[(OriginFeat, String)]) -> Vec<DesignMark> {
    feats
        .iter()
        .filter_map(|(feat, named)| {
            let note = match feat {
                OriginFeat::Alert => "Initiative Swap is not in play yet",
                OriginFeat::SavageAttacker => "its damage reroll is not in play yet",
                OriginFeat::MagicInitiate | OriginFeat::Skilled => return None,
            };
            Some(mark(
                feat.title(),
                DesignOnlyReason::NotInPlayYet,
                format!("{named}: {note}."),
            ))
        })
        .collect()
}

fn background_marks(build: &Build) -> Vec<DesignMark> {
    if build.srd_background.is_some() {
        return Vec::new();
    }
    let title = build.background.title();
    vec![mark(
        title,
        DesignOnlyReason::SourceNotAdmitted,
        format!(
            "The {title} background is a 2024 core background SRD 5.2.1 does not print; its \
                ability increases, skills, tool, feat and equipment wait for the source."
        ),
    )]
}

fn tools_of(build: &Build) -> Vec<String> {
    let mut tools = Vec::new();
    match build.srd_background.map(|srd| srd.tool) {
        Some(BackgroundTool::Fixed(tool)) => tools.push(tool.title().to_owned()),
        Some(BackgroundTool::GamingSet) => tools.push(chosen_tool_title(build, false)),
        None => {}
    }
    // A proficiency is had or not: the Criminal's and the Rogue's Thieves' Tools are one.
    for tool in build.class_tools.iter().chain(&build.skilled_tools) {
        let title = tool.title().to_owned();
        if !tools.contains(&title) {
            tools.push(title);
        }
    }
    tools
}

/// The sheet of a checked build.
pub(super) fn sheet_of(id: &str, name: &str, build: &Build) -> HeroSheet {
    let scores = final_scores(build);
    let modifiers = AbilityTable::from_array(modifiers_of(scores));
    let bonus = LEVEL_ONE_PROFICIENCY_BONUS;
    let saves = build.class.saving_throws();
    let saving_throws =
        AbilityTable::from_array(Ability::ALL.iter().fold([0_i8; 6], |mut all, ability| {
            let proficient = if saves.contains(ability) { bonus } else { 0 };
            all[ability.index()] = modifiers.get(*ability).saturating_add_unsigned(proficient);
            all
        }));
    let proficient: BTreeSet<Skill> = build.skills.iter().map(|granted| granted.skill).collect();
    // Expertise doubles the Proficiency Bonus of the skill's checks (SRD p. 182); a Thaumaturge or
    // Magician adds its Wisdom modifier, at least +1, to two Intelligence skills (SRD pp. 37, 42).
    let order_bonus = |skill: Skill| {
        build
            .order
            .filter(|order| order.extra_cantrip() && order.bonus_skills().contains(&skill))
            .map_or(0, |_| modifiers.get(Ability::Wisdom).max(1))
    };
    let skill_total = |skill: Skill| {
        let proficient = if build.expertise.contains(&skill) {
            bonus.saturating_mul(2)
        } else if proficient.contains(&skill) {
            bonus
        } else {
            0
        };
        modifiers
            .get(skill.ability())
            .saturating_add_unsigned(proficient)
            .saturating_add(order_bonus(skill))
    };
    let feats = feats_of(build);
    let alert = feats.iter().any(|(feat, _)| *feat == OriginFeat::Alert);
    let dexterity = modifiers.get(Ability::Dexterity);
    let constitution = modifiers.get(Ability::Constitution);
    let kits = kits_of(build);
    let (armor_class, worn) = armor_class(&kits, build.class, &modifiers, build.style);
    let (species_traits, mut not_in_play) = species_traits(build, &modifiers);
    let ClassFeatures {
        features: in_play,
        uses: limited_uses,
    } = class_features(build, &modifiers);
    let (weapon_proficiencies, armor_training) = training_of(build);
    not_in_play.extend(background_marks(build));
    not_in_play.extend(feat_marks(&feats));
    let combat = build
        .species
        .srd()
        .zip(build.species_options)
        .map(|(species, options)| options.combat_traits(species));
    let species_bonus = combat.map_or(0, |traits| i32::from(traits.hit_points_per_level));
    let hit_die = build.class.hit_die();
    let maximum = (i32::from(hit_die.sides()) + i32::from(constitution) + species_bonus).max(1);
    let heavy = worn
        .and_then(|armor| armor.facts().strength_needed)
        .filter(|needed| scores[Ability::Strength.index()] < *needed);
    let speed_feet = combat.map(|traits| match heavy {
        Some(_) => traits.speed_ft.saturating_sub(HEAVY_ARMOR_SPEED_LOSS_FEET),
        None => traits.speed_ft,
    });
    let initiative = i16::from(dexterity) + if alert { i16::from(bonus) } else { 0 };
    let mut healing = Vec::new();
    if build.class == HeroClass::Fighter {
        healing.push(SheetHealing {
            id: "second_wind",
            dice: dice_text(1, DieSize::D10, i16::from(CREATION_LEVEL)),
            bonus_label: "class_level",
        });
    }
    healing.push(SheetHealing {
        id: "short_rest_hit_die",
        dice: dice_text(1, hit_die, i16::from(constitution)),
        bonus_label: "constitution",
    });
    let mut languages = vec!["Common".to_owned()];
    languages.extend(
        build
            .languages
            .iter()
            .map(|language| option_label(language)),
    );
    if let Some(language) = &build.rogue_language {
        languages.push("Thieves' Cant".to_owned());
        languages.push(option_label(language));
    }
    if build.class == HeroClass::Druid {
        languages.push("Druidic".to_owned());
    }
    HeroSheet {
        schema: HERO_SHEET_SCHEMA,
        id: id.to_owned(),
        name: name.to_owned(),
        rules_source: HERO_RULES_SOURCE,
        species: build.species.title().to_owned(),
        class: build.class.title().to_owned(),
        level: CREATION_LEVEL,
        background: build.background.title().to_owned(),
        alignment: option_label(&build.alignment),
        ability_scores: AbilityTable::from_array(scores),
        ability_score_note: score_note(build),
        ability_modifiers: modifiers,
        proficiency_bonus: bonus,
        saving_throw_proficiencies: saves.iter().map(|ability| short_key(*ability)).collect(),
        saving_throws,
        skill_proficiencies: build
            .skills
            .iter()
            .map(|granted| (granted.skill.key(), granted.source.clone()))
            .collect(),
        expertise: build.expertise.iter().map(|skill| skill.key()).collect(),
        skills: Skill::ALL
            .iter()
            .map(|skill| (skill.key(), skill_total(*skill)))
            .collect(),
        tool_proficiencies: tools_of(build),
        weapon_proficiencies,
        armor_training,
        languages,
        origin_feats: feats.iter().map(|(_, named)| named.clone()).collect(),
        species_traits,
        class_features: in_play
            .iter()
            .map(|feature| (feature.key.to_owned(), feature.text.clone()))
            .collect(),
        feature_status: in_play
            .iter()
            .map(|feature| (feature.key.to_owned(), feature.status))
            .collect(),
        limited_uses,
        weapon_masteries: masteries_of(build),
        spellcasting: spellcasting_of(build, &modifiers),
        hit_die: hit_die.key().to_owned(),
        hit_points: HitPoints {
            maximum: u32::try_from(maximum).unwrap_or(1),
            note: hit_point_note(hit_die, constitution, species_bonus),
        },
        armor_class,
        stealth_disadvantage: kits
            .iter()
            .find_map(|kit| kit.armor)
            .filter(|armor| armor.facts().stealth_disadvantage)
            .map(|armor| armor.facts().title.to_owned()),
        speed_feet,
        size: combat.map(|traits| traits.size.key()),
        darkvision_feet: combat.and_then(|traits| traits.darkvision_ft),
        initiative_modifier: Explained {
            value: initiative,
            note: if alert {
                format!("Dexterity {dexterity} + Proficiency Bonus {bonus} (Alert).")
            } else {
                format!("Dexterity {dexterity}.")
            },
        },
        passive_perception: PASSIVE_BASE + i16::from(skill_total(Skill::Perception)),
        attacks: attacks_of(&kits, build.class, &modifiers, build.style),
        healing,
        equipment: equipment_of(build, &kits),
        coins_gp: kits.iter().map(|kit| kit.gold_gp).sum(),
        critical_range: vec![CRITICAL_FACE],
        not_in_play,
        abilities: scores,
        hit_die_size: hit_die,
        proficient_skills: proficient,
    }
}

fn hit_point_note(hit_die: DieSize, constitution: i8, species_bonus: i32) -> String {
    let mut note = format!(
        "{} (the {} maximum) + {constitution} (Constitution)",
        hit_die.sides(),
        hit_die.key()
    );
    if species_bonus > 0 {
        note.push_str(&format!(" + {species_bonus} (species, per level)"));
    }
    note.push_str(" at level 1.");
    note
}
