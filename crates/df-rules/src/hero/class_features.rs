//! The level 1 class features of a checked build, as the sheet shows them (SRD 5.2.1 pp. 28-82).
//!
//! Owns `class_features` (every class's level 1 feature as a sentence of our own, how it is used,
//! and the uses of the limited ones), `spellcasting_of` (a caster's numbers, slots and spells,
//! generic over the casting classes), `training_of` (the weapons and armour a class is trained
//! with, with a Divine or Primal Order's addition) and `unarmored_defense`. A class's numbers
//! (hit die, saves, skills, spell counts) are rows of `catalog`; this module only reads them.
//! Never does: check a pick (`derive` did), compute Armor Class (`numbers` does) or resolve a
//! feature's effect (rules in play and the dungeon master do).
use super::catalog::{ClassCasting, HeroClass, Invocation, SPELLBOOK_SPELLS};
use super::choices::FightingStyle;
use super::derive::Build;
use super::numbers::LEVEL_ONE_PROFICIENCY_BONUS;
use super::sheet::{
    AbilityTable, FeatureStatus, SheetSpell, SheetUse, SlotCount, SpellSource, Spellcasting,
    short_key,
};
use crate::creation_build::option_label;
use crate::roll::Ability;
use crate::spells::{SpellFacts, spell};

/// A spell save DC is 8 + the spellcasting ability modifier + the Proficiency Bonus (SRD p. 106).
const SPELL_SAVE_BASE: i16 = 8;
/// The Rogue's Sneak Attack at level 1 (Rogue Features table, SRD p. 62).
const SNEAK_ATTACK_LEVEL_ONE: &str = "1d6";
/// Rages at Barbarian level 1 (Barbarian Features table, SRD p. 28).
const RAGES_LEVEL_ONE: u8 = 2;
/// Uses of Second Wind at Fighter level 1 (Fighter Features table, SRD p. 47).
const SECOND_WIND_USES_LEVEL_ONE: u8 = 2;
/// The Hit Points of a Paladin's Lay On Hands pool per Paladin level (SRD p. 53).
const LAY_ON_HANDS_PER_LEVEL: u8 = 5;
/// Uses of Innate Sorcery (Sorcerer level 1, SRD p. 65) and of the Ranger's free Hunter's Mark
/// (Favored Enemy, Ranger Features table, SRD p. 58) at level 1.
const TWO_USES: u8 = 2;
/// The Monk's Martial Arts die at level 1 (Monk Features table, SRD p. 49).
pub(super) const MARTIAL_ARTS_FACES: u8 = 6;

/// The limited feature whose use casts the level 1 spell of a Magic Initiate feat without a slot
/// (SRD p. 87): one per feat, by where the feat comes from.
fn initiate_feature(source: &str) -> &'static str {
    if source == "background" {
        "magic_initiate_background"
    } else {
        "magic_initiate_versatile"
    }
}

/// The limited feature whose use casts a Forest Gnome's Speak with Animals without a slot: the
/// Proficiency Bonus number of times a Long Rest (SRD p. 85).
const GNOMISH_LINEAGE_FEATURE: &str = "gnomish_lineage";

/// A class feature in play: its key, its sentence and how it is used.
pub(super) struct ClassFeature {
    pub(super) key: &'static str,
    pub(super) text: String,
    pub(super) status: FeatureStatus,
}

/// The class features of a build, and the uses of the limited ones.
pub(super) struct ClassFeatures {
    pub(super) features: Vec<ClassFeature>,
    pub(super) uses: Vec<SheetUse>,
}

impl ClassFeatures {
    fn add(&mut self, key: &'static str, text: String, status: FeatureStatus) {
        self.features.push(ClassFeature { key, text, status });
    }

    /// A limited feature with `maximum` uses.
    fn limited(&mut self, feature: &'static str, maximum: u8) {
        self.uses.push(SheetUse { feature, maximum });
    }
}

/// The ability a class's Unarmored Defense adds to 10 plus Dexterity, and whether a Shield keeps
/// it (Barbarian and Monk level 1, SRD pp. 28, 49).
pub(super) fn unarmored_defense(class: HeroClass) -> Option<(Ability, bool)> {
    match class {
        HeroClass::Barbarian => Some((Ability::Constitution, true)),
        HeroClass::Monk => Some((Ability::Wisdom, false)),
        _ => None,
    }
}

/// The weapons and the armour a build is trained with: its class's training, and the Martial
/// weapons and Heavy or Medium armor a Protector or Warden adds (SRD pp. 37, 42).
pub(super) fn training_of(build: &Build) -> (Vec<String>, Vec<String>) {
    let mut weapons = vec![build.class.weapon_training().title().to_owned()];
    let mut armor: Vec<String> = build
        .class
        .armor_training()
        .titles()
        .into_iter()
        .map(str::to_owned)
        .collect();
    if let Some(order) = build.order {
        if order.martial_weapons() {
            weapons = vec![
                super::catalog::WeaponTraining::SimpleAndMartial
                    .title()
                    .to_owned(),
            ];
        }
        if let Some(added) = order.armor_added() {
            armor.insert(armor.len().saturating_sub(1), added.to_owned());
        }
    }
    if armor.is_empty() {
        armor.push("None".to_owned());
    }
    (weapons, armor)
}

/// Words for a count of abilities or skills joined: "A and B".
fn joined(mut parts: Vec<String>) -> String {
    match parts.pop() {
        Some(last) if !parts.is_empty() => format!("{} and {last}", parts.join(", ")),
        Some(last) => last,
        None => String::new(),
    }
}

/// The sentence of the Weapon Mastery a build has: the properties of its weapons.
fn mastery_text(build: &Build) -> String {
    let masteries = joined(
        build
            .masteries
            .iter()
            .map(|weapon| format!("{} ({})", weapon.facts().title, weapon.mastery().title()))
            .collect(),
    );
    // The Barbarian and the Fighter change one weapon; the others change the kinds (SRD pp. 28,
    // 47, 53, 57, 62).
    let change = match build.class {
        HeroClass::Barbarian | HeroClass::Fighter => "one of those weapons",
        _ => "the kinds of weapons you chose",
    };
    format!(
        "You use the mastery properties of {masteries}; after a Long Rest you may change \
            {change}."
    )
}

/// The spellcasting ability modifier and the Proficiency Bonus, added: the spell attack bonus
/// (SRD p. 106); the save DC is 8 more.
fn spell_numbers(ability: Ability, modifiers: &AbilityTable<i8>) -> (i16, i16) {
    let attack = i16::from(modifiers.get(ability)) + i16::from(LEVEL_ONE_PROFICIENCY_BONUS);
    (SPELL_SAVE_BASE + attack, attack)
}

/// The level 1 features of the build's class.
pub(super) fn class_features(build: &Build, modifiers: &AbilityTable<i8>) -> ClassFeatures {
    let mut features = ClassFeatures {
        features: Vec::new(),
        uses: Vec::new(),
    };
    if let Some((ability, with_shield)) = unarmored_defense(build.class) {
        let shield = if with_shield {
            "a Shield keeps it"
        } else {
            "not with a Shield"
        };
        features.add(
            "unarmored_defense",
            format!(
                "Without armor, Armor Class is 10 + Dexterity + {} ({shield}).",
                option_label(ability.key())
            ),
            FeatureStatus::InPlay,
        );
    }
    match build.class {
        HeroClass::Barbarian => barbarian_features(build, &mut features),
        HeroClass::Bard => bard_features(modifiers, &mut features),
        HeroClass::Cleric | HeroClass::Druid => order_features(build, &mut features),
        HeroClass::Fighter => fighter_features(build, &mut features),
        HeroClass::Monk => monk_features(&mut features),
        HeroClass::Paladin => paladin_features(build, &mut features),
        HeroClass::Ranger => ranger_features(build, &mut features),
        HeroClass::Rogue => rogue_features(build, &mut features),
        HeroClass::Sorcerer => sorcerer_features(&mut features),
        HeroClass::Warlock => warlock_features(build, &mut features),
        HeroClass::Wizard => wizard_features(&mut features),
    }
    for initiate in &build.magic_initiates {
        features.limited(initiate_feature(initiate.source), 1);
    }
    if build
        .species_options
        .is_some_and(|options| options.forest_gnome())
    {
        features.limited(GNOMISH_LINEAGE_FEATURE, LEVEL_ONE_PROFICIENCY_BONUS);
    }
    if let Some(casting) = build.class.casting() {
        let text = spellcasting_text(build, casting, modifiers);
        let key = if casting.pact {
            "pact_magic"
        } else {
            "spellcasting"
        };
        features.add(key, text, FeatureStatus::InPlay);
    }
    features
}

/// The Barbarian's level 1 features (SRD pp. 28-29).
fn barbarian_features(build: &Build, features: &mut ClassFeatures) {
    features.add(
        "rage",
        format!(
            "Bonus Action, not in Heavy armor; {RAGES_LEVEL_ONE} uses (one back on a Short \
                Rest, all on a Long Rest). While raging: Resistance to Bludgeoning, Piercing and \
                Slashing damage, +2 damage with Strength attacks, Advantage on Strength checks \
                and saves, no spells or Concentration. It lasts until the end of your next turn \
                and can be extended, up to 10 minutes."
        ),
        FeatureStatus::AppliesInCombat,
    );
    features.limited("rage", RAGES_LEVEL_ONE);
    features.add(
        "weapon_mastery",
        mastery_text(build),
        FeatureStatus::AppliesInCombat,
    );
}

/// The Bard's level 1 features (SRD pp. 31-32): Bardic Inspiration (Spellcasting is added for
/// every caster).
fn bard_features(modifiers: &AbilityTable<i8>, features: &mut ClassFeatures) {
    let uses = u8::try_from(modifiers.get(Ability::Charisma).max(1)).unwrap_or(1);
    features.add(
        "bardic_inspiration",
        format!(
            "Bonus Action: another creature within 60 feet who can see or hear you gains a d6 to \
                add to one failed D20 Test within the next hour. {uses} uses (your Charisma \
                modifier, at least 1), all back on a Long Rest."
        ),
        FeatureStatus::AppliesInCombat,
    );
    features.limited("bardic_inspiration", uses);
}

/// The Cleric's Divine Order and the Druid's Primal Order (SRD pp. 37, 42), with the Druid's
/// Druidic.
fn order_features(build: &Build, features: &mut ClassFeatures) {
    if build.class == HeroClass::Druid {
        features.add(
            "druidic",
            "You know Druidic, the secret language of Druids, and always have Speak with Animals \
                prepared."
                .to_owned(),
            FeatureStatus::InPlay,
        );
    }
    let Some(order) = build.order else {
        return;
    };
    let key = if build.class == HeroClass::Cleric {
        "divine_order"
    } else {
        "primal_order"
    };
    features.add(
        key,
        format!("{}: {}", order.title(), order.effect()),
        FeatureStatus::InPlay,
    );
}

fn fighter_features(build: &Build, features: &mut ClassFeatures) {
    if let Some(style) = build.style {
        let effect = match style {
            FightingStyle::Archery => "+2 to attack rolls with Ranged weapons",
            FightingStyle::Defense => "+1 Armor Class while wearing Light, Medium or Heavy armor",
            FightingStyle::GreatWeaponFighting => {
                "a 1 or 2 on a damage die of a two-handed melee attack counts as a 3"
            }
            FightingStyle::TwoWeaponFighting => {
                "the ability modifier is added to the damage of the Light weapon's extra attack"
            }
        };
        features.add(
            "fighting_style",
            format!("{} ({effect}).", style.title()),
            FeatureStatus::InPlay,
        );
    }
    features.add(
        "second_wind",
        "Bonus Action: regain 1d10 + Fighter level Hit Points; 2 uses, one regained on a Short \
            Rest and all on a Long Rest."
            .to_owned(),
        FeatureStatus::InPlay,
    );
    features.limited("second_wind", SECOND_WIND_USES_LEVEL_ONE);
    features.add(
        "weapon_mastery",
        mastery_text(build),
        FeatureStatus::AppliesInCombat,
    );
}

/// The Monk's level 1 features (SRD pp. 49-50); Unarmored Defense is added for every class that
/// has it.
fn monk_features(features: &mut ClassFeatures) {
    features.add(
        "martial_arts",
        format!(
            "Unarmed or with only Monk weapons (Simple Melee, or Martial Melee with Light), \
                without armor or a Shield: a Bonus Action Unarmed Strike, \
                1d{MARTIAL_ARTS_FACES} in place of the normal damage, and Dexterity in place of \
                Strength for attack and damage rolls and for the save DC of a Grapple or Shove."
        ),
        FeatureStatus::AppliesInCombat,
    );
}

/// The Paladin's level 1 features (SRD pp. 53-54).
fn paladin_features(build: &Build, features: &mut ClassFeatures) {
    features.add(
        "lay_on_hands",
        format!(
            "A pool of {LAY_ON_HANDS_PER_LEVEL} Hit Points of healing, refilled on a Long Rest and \
                counted on the sheet one use per point. As a Bonus Action you touch a creature \
                to restore any part of the pool, or spend 5 of it to end the Poisoned condition. \
                The table keeps the pool but does not spend chosen points or end Poisoned for \
                you yet: the dungeon master applies each use."
        ),
        FeatureStatus::AppliesInCombat,
    );
    features.limited("lay_on_hands", LAY_ON_HANDS_PER_LEVEL);
    features.add(
        "weapon_mastery",
        mastery_text(build),
        FeatureStatus::AppliesInCombat,
    );
}

/// The Ranger's level 1 features (SRD pp. 57-58).
fn ranger_features(build: &Build, features: &mut ClassFeatures) {
    features.add(
        "favored_enemy",
        format!(
            "Hunter's Mark is always prepared for you; cast it {TWO_USES} times without a spell \
                slot, all back on a Long Rest."
        ),
        FeatureStatus::AppliesInCombat,
    );
    features.limited("favored_enemy", TWO_USES);
    features.add(
        "weapon_mastery",
        mastery_text(build),
        FeatureStatus::AppliesInCombat,
    );
}

/// The Rogue's level 1 features (SRD pp. 61-62).
fn rogue_features(build: &Build, features: &mut ClassFeatures) {
    let expertise = joined(
        build
            .expertise
            .iter()
            .map(|skill| option_label(&super::choices::option_id(skill.key())))
            .collect(),
    );
    features.add(
        "expertise",
        format!("{expertise}: your Proficiency Bonus is doubled for these checks."),
        FeatureStatus::InPlay,
    );
    features.add(
        "sneak_attack",
        format!(
            "Once per turn, {SNEAK_ATTACK_LEVEL_ONE} extra damage to one creature you hit with a \
                Finesse or Ranged weapon if you have Advantage, or if an ally is within 5 feet of \
                it and you don't have Disadvantage."
        ),
        FeatureStatus::AppliesInCombat,
    );
    let language = build
        .rogue_language
        .as_deref()
        .map_or_else(String::new, option_label);
    features.add(
        "thieves_cant",
        format!("You know Thieves' Cant and {language}."),
        FeatureStatus::InPlay,
    );
    features.add(
        "weapon_mastery",
        mastery_text(build),
        FeatureStatus::AppliesInCombat,
    );
}

/// The Sorcerer's level 1 features (SRD pp. 64-65).
fn sorcerer_features(features: &mut ClassFeatures) {
    features.add(
        "innate_sorcery",
        format!(
            "Bonus Action: for 1 minute your Sorcerer spell save DC is 1 higher and you have \
                Advantage on the attack rolls of Sorcerer spells. {TWO_USES} uses, all back on a \
                Long Rest."
        ),
        FeatureStatus::AppliesInCombat,
    );
    features.limited("innate_sorcery", TWO_USES);
}

/// The Warlock's level 1 features (SRD pp. 70-73): the invocation, and for Pact of the Tome its
/// Book of Shadows.
fn warlock_features(build: &Build, features: &mut ClassFeatures) {
    let Some(invocation) = build.invocation else {
        return;
    };
    let mut text = format!("{}: {}", invocation.title(), invocation.effect());
    if invocation == Invocation::PactOfTheTome {
        let named = |spells: &[&'static SpellFacts]| {
            joined(spells.iter().map(|spell| spell.name.to_owned()).collect())
        };
        text.push_str(&format!(
            " Your book holds {} and, as rituals, {}.",
            named(&build.tome_cantrips),
            named(&build.tome_rituals)
        ));
    }
    // Armor of Shadows, Pact of the Chain and Pact of the Tome work through the spell list; the
    // other two have no hosted action yet, so the sheet says so and the dungeon master applies
    // them.
    let status = match invocation {
        Invocation::EldritchMind | Invocation::PactOfTheBlade => {
            text.push_str(" Not applied by the table yet: the dungeon master applies it.");
            FeatureStatus::NotApplied
        }
        // These work through spells, which the table casts only where a consumer applies a cast.
        _ => {
            text.push_str(
                " Its spells are listed on the sheet; casting opens where the table can apply it.",
            );
            FeatureStatus::NotApplied
        }
    };
    features.add("eldritch_invocations", text, status);
}

/// The Wizard's level 1 features (SRD pp. 78-79): Ritual Adept and Arcane Recovery (Spellcasting
/// is added for every caster).
fn wizard_features(features: &mut ClassFeatures) {
    features.add(
        "ritual_adept",
        "Cast a spell with the Ritual tag from your spellbook as a Ritual, prepared or not: it \
            takes 10 minutes longer and spends no slot. It works only where the table can apply a \
            cast; casting opens later (#1850)."
            .to_owned(),
        FeatureStatus::NotApplied,
    );
    features.add(
        "arcane_recovery",
        "Once per Long Rest, when you finish a Short Rest, recover expended spell slots whose \
            levels add up to half your Wizard level, rounded up (none of level 6 or higher). The \
            table has no action for it yet: the dungeon master applies it."
            .to_owned(),
        FeatureStatus::NotApplied,
    );
    features.limited("arcane_recovery", 1);
}

/// A count a caster knows, in words ("three"): the counts of level 1 are below seven.
fn word(count: usize) -> &'static str {
    ["no", "one", "two", "three", "four", "five", "six"]
        .get(count)
        .copied()
        .unwrap_or("several")
}

/// The Spellcasting (or Pact Magic) sentence: ability, numbers, how many spells and slots.
fn spellcasting_text(build: &Build, casting: ClassCasting, modifiers: &AbilityTable<i8>) -> String {
    let (save_dc, attack_bonus) = spell_numbers(casting.ability, modifiers);
    let mut parts = Vec::new();
    if !build.cantrips.is_empty() {
        parts.push(format!("{} cantrips", word(build.cantrips.len())));
    }
    let source = if casting.spellbook {
        format!(" from a {}-spell spellbook", word(SPELLBOOK_SPELLS))
    } else {
        String::new()
    };
    parts.push(format!(
        "{} spells prepared{source}",
        word(usize::from(casting.prepared))
    ));
    let slots = if casting.slot_count == 1 {
        "one".to_owned()
    } else {
        word(usize::from(casting.slot_count)).to_owned()
    };
    let plural = if casting.slot_count == 1 { "" } else { "s" };
    let rest = if casting.pact {
        "a Short or Long Rest"
    } else {
        "a Long Rest"
    };
    parts.push(format!(
        "{slots} level {} slot{plural} regained on {rest}",
        casting.slot_level
    ));
    let mut list = parts.join(", ");
    if let Some(first) = list.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    format!(
        "{}: spell save DC {save_dc}, spell attack {attack_bonus:+}. {list}.",
        option_label(casting.ability.key())
    )
}

/// How a spell on the sheet is cast: where it comes from, the ability it casts with and what
/// lets it be cast.
struct Grant {
    source: SpellSource,
    ability: Ability,
    prepared: bool,
    always: bool,
    slotless: bool,
    free_use: Option<&'static str>,
    restriction: Option<&'static str>,
    /// The casting time the grant gives in place of the catalog's (Pact of the Chain's Magic
    /// action).
    casting_time: Option<&'static str>,
}

fn sheet_spell(spell: &SpellFacts, grant: Grant) -> SheetSpell {
    SheetSpell {
        source: grant.source,
        ability: short_key(grant.ability),
        always: grant.always,
        slotless: grant.slotless,
        free_use: grant.free_use,
        restriction: grant.restriction,
        id: spell.id,
        name: spell.name,
        level: spell.level,
        school: spell.school.key(),
        ritual: spell.ritual,
        concentration: spell.concentration,
        prepared: grant.prepared,
        casting_time: grant.casting_time.unwrap_or(spell.casting_time),
        range: spell.range,
        components: spell.components,
        duration: spell.duration,
        summary: spell.summary,
        page: spell.page,
    }
}

/// A hero's spellcasting: the class's (SRD pp. 33-77) numbers, slots and spells, then every spell
/// a species, a Magic Initiate feat or an Invocation grants, each keeping its source and what lets
/// it be cast (a lineage cantrip, a Magic Initiate spell once per Long Rest without a slot, Mage
/// Armor from Armor of Shadows, Find Familiar from Pact of the Chain, the Ranger's Hunter's Mark
/// with its free uses). A hero whose class casts nothing but who has a granted spell casts it with
/// no slots, its ability the first grant's. None when the hero has no spell at all.
pub(super) fn spellcasting_of(build: &Build, modifiers: &AbilityTable<i8>) -> Option<Spellcasting> {
    let casting = build.class.casting();
    let class_ability = casting.map(|casting| casting.ability);
    let mut spells: Vec<SheetSpell> = Vec::new();
    // A spell several sources grant is listed once for each grant, each with its own ability and
    // what lets it be cast; the same grant (source, ability and free use) is never listed twice,
    // while two Magic Initiates that give one spell keep both.
    let add = |spells: &mut Vec<SheetSpell>, facts: &SpellFacts, grant: Grant| {
        if spells.iter().all(|known| {
            known.id != facts.id
                || known.source != grant.source
                || known.ability != short_key(grant.ability)
                || known.free_use != grant.free_use
        }) {
            spells.push(sheet_spell(facts, grant));
        }
    };
    if let Some(ability) = class_ability {
        let class = |prepared: bool, always: bool| Grant {
            source: SpellSource::Class,
            ability,
            prepared,
            always,
            slotless: false,
            free_use: None,
            restriction: None,
            casting_time: None,
        };
        for facts in &build.cantrips {
            add(&mut spells, facts, class(true, false));
        }
        let casting = casting.filter(|casting| casting.spellbook);
        if casting.is_some() {
            for facts in &build.spellbook {
                let prepared = build.prepared.iter().any(|chosen| chosen.id == facts.id);
                add(&mut spells, facts, class(prepared, false));
            }
        } else {
            let always = build
                .class
                .casting()
                .map_or(&[][..], |casting| casting.always_prepared);
            for facts in always.iter().filter_map(|id| spell(id)) {
                let mut grant = class(true, true);
                if build.class == HeroClass::Ranger && facts.id == "hunters-mark" {
                    grant.free_use = Some("favored_enemy");
                }
                add(&mut spells, facts, grant);
            }
            for facts in &build.prepared {
                add(&mut spells, facts, class(true, false));
            }
        }
    }
    // The Warlock's invocation spells: always the Warlock's ability (Charisma).
    let feature_ability = class_ability.unwrap_or(Ability::Charisma);
    let feature = |slotless: bool| Grant {
        source: SpellSource::Feature,
        ability: feature_ability,
        prepared: true,
        always: true,
        slotless,
        free_use: None,
        restriction: None,
        casting_time: None,
    };
    // The Book of Shadows' spells are prepared as Warlock spells only while the book is on the
    // hero's person, and
    // never count against the Warlock's own prepared spells.
    let book = Some("Only while your Book of Shadows is on your person.");
    for facts in &build.tome_cantrips {
        add(
            &mut spells,
            facts,
            Grant {
                restriction: book,
                ..feature(false)
            },
        );
    }
    for facts in &build.tome_rituals {
        add(
            &mut spells,
            facts,
            Grant {
                restriction: book,
                ..feature(false)
            },
        );
    }
    match build.invocation {
        Some(Invocation::PactOfTheChain) => {
            if let Some(facts) = spell("find-familiar") {
                let grant = Grant {
                    casting_time: Some("Magic action (Pact of the Chain)"),
                    ..feature(true)
                };
                add(&mut spells, facts, grant);
            }
        }
        Some(Invocation::ArmorOfShadows) => {
            if let Some(facts) = spell("mage-armor") {
                let grant = Grant {
                    restriction: Some("On yourself only."),
                    ..feature(true)
                };
                add(&mut spells, facts, grant);
            }
        }
        _ => {}
    }
    if let (Some(ability), Some(species), Some(options)) = (
        build.species_ability,
        build.species.srd(),
        build.species_options,
    ) {
        for id in options.lineage_cantrips(species) {
            if let Some(facts) = spell(id) {
                let grant = Grant {
                    source: SpellSource::Species,
                    ability,
                    prepared: true,
                    always: true,
                    slotless: false,
                    free_use: None,
                    restriction: None,
                    casting_time: None,
                };
                add(&mut spells, facts, grant);
            }
        }
        if options.forest_gnome()
            && let Some(facts) = spell("speak-with-animals")
        {
            let grant = Grant {
                source: SpellSource::Species,
                ability,
                prepared: true,
                always: true,
                slotless: false,
                free_use: Some(GNOMISH_LINEAGE_FEATURE),
                restriction: None,
                casting_time: None,
            };
            add(&mut spells, facts, grant);
        }
    }
    for initiate in &build.magic_initiates {
        let grant = |free_use: Option<&'static str>| Grant {
            source: SpellSource::Feat,
            ability: initiate.ability,
            prepared: true,
            always: true,
            slotless: false,
            free_use,
            restriction: None,
            casting_time: None,
        };
        for facts in &initiate.cantrips {
            add(&mut spells, facts, grant(None));
        }
        add(
            &mut spells,
            initiate.spell,
            grant(Some(initiate_feature(initiate.source))),
        );
    }
    let first = spells.first()?;
    let ability = class_ability.or_else(|| {
        Ability::ALL
            .iter()
            .copied()
            .find(|ability| short_key(*ability) == first.ability)
    })?;
    let (save_dc, attack_bonus) = spell_numbers(ability, modifiers);
    Some(Spellcasting {
        ability: short_key(ability),
        save_dc,
        attack_bonus,
        prepared_max: casting.map_or(0, |casting| casting.prepared),
        slots: casting
            .map(|casting| {
                vec![SlotCount {
                    level: casting.slot_level,
                    count: casting.slot_count,
                }]
            })
            .unwrap_or_default(),
        spells,
    })
}
