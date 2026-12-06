//! What a hero build asks for: the choice slots, the option ids each slot takes, and the offers of
//! the species, classes and backgrounds of the SRD with whether they are in play.
//!
//! Owns `hero_offers` (every SRD species, class and background with its status; a core option the
//! SRD 5.2.1 does not print is not offered at all), `build_groups`
//! (the groups of choices a build asks for, given the picks made so far: a species asks for its
//! own sub-choices, a class for its skills and kit, a background for its increases) and the
//! conversion between a typed value and its option id. A build is a map from slot to option id;
//! option ids are kebab-case like the rest of the creation vocabulary (`animal-handling`,
//! `high-elf`). Never does: check that the picks agree with one another (`derive` does), or offer
//! an option the SRD does not print.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::catalog::{
    BackgroundTool, ClassCasting, ClassOrder, ClassTools, CoreSpecies, HeroBackground, HeroClass,
    Invocation, Kit, SPELLBOOK_SPELLS, Tool, ToolKind, Weapon, background_gold_gp,
};
use crate::creation_build::{CreationOption, OptionGroup, option_label};
use crate::listed::listed_enum;
use crate::local_journey::{GAMING_SETS, OriginFeat, STANDARD_LANGUAGES};

/// The nine alignments of SRD 5.2.1 p. 21 (including evil alignments, per owner decision).
pub const HERO_ALIGNMENTS: [&str; 9] = [
    "lawful-good",
    "neutral-good",
    "chaotic-good",
    "lawful-neutral",
    "neutral",
    "chaotic-neutral",
    "lawful-evil",
    "neutral-evil",
    "chaotic-evil",
];
use crate::roll::{Ability, Skill};
use crate::species::{SpeciesOptions, choice_groups};
use crate::spells::{SpellFacts, cantrips, class_spells, level_one_rituals, spell};

pub const SPECIES: &str = "species";
pub const CLASS: &str = "class";
pub const BACKGROUND: &str = "background";
pub const ABILITY_METHOD: &str = "ability-method";
pub const STANDARD_ARRAY: &str = "standard-array";
pub const POINT_BUY: &str = "point-buy";
pub const ABILITY_INCREASE: &str = "ability-increase";
pub const TWO_AND_ONE: &str = "two-and-one";
pub const ONE_EACH: &str = "one-each";
pub const INCREASE_TWO: &str = "increase-two";
pub const INCREASE_ONE: &str = "increase-one";
pub const CLASS_SKILLS: [&str; 4] = [
    "class-skill-1",
    "class-skill-2",
    "class-skill-3",
    "class-skill-4",
];
pub const LANGUAGES: [&str; 2] = ["language-1", "language-2"];
pub const ALIGNMENT: &str = "alignment";
pub const CLASS_EQUIPMENT: &str = "class-equipment";
pub const BACKGROUND_EQUIPMENT: &str = "background-equipment";
pub const FIGHTING_STYLE: &str = "fighting-style";
pub const GAMING_SET: &str = "gaming-set";
pub const INSTRUMENTS: [&str; 3] = ["instrument-1", "instrument-2", "instrument-3"];
pub const MONK_TOOL: &str = "monk-tool";
/// The Human's Versatile Origin feat (the species group of `species::choice_groups`).
pub const VERSATILE: &str = "versatile";
/// The spell list of a Magic Initiate taken through Versatile.
pub const VERSATILE_SPELL_LIST: &str = "versatile-spell-list";
pub const SKILLED: [&str; 3] = ["skilled-1", "skilled-2", "skilled-3"];
/// The Rogue's two Expertise skills (Rogue level 1, SRD p. 61).
pub const EXPERTISE: [&str; 2] = ["expertise-1", "expertise-2"];
/// The Weapon Mastery weapons of a class (two for the Barbarian, Paladin, Ranger and Rogue, three
/// for the Fighter; `HeroClass::mastery_count`).
pub const WEAPON_MASTERY: [&str; 3] = ["mastery-1", "mastery-2", "mastery-3"];
/// The language a Rogue knows beside Thieves' Cant (Thieves' Cant, SRD p. 62).
pub const ROGUE_LANGUAGE: &str = "rogue-language";
/// The cantrips a caster knows: a Sorcerer's four are the most (Sorcerer Features table, SRD
/// p. 64),
/// a Cleric's or Druid's order may add one to its own (pp. 37, 42).
pub const CANTRIPS: [&str; 4] = ["cantrip-1", "cantrip-2", "cantrip-3", "cantrip-4"];
/// The Cleric's Divine Order (Cleric level 1, SRD p. 37).
pub const DIVINE_ORDER: &str = "divine-order";
/// The Druid's Primal Order (Druid level 1, SRD p. 42).
pub const PRIMAL_ORDER: &str = "primal-order";
/// The Warlock's first Eldritch Invocation (Warlock level 1, SRD p. 70).
pub const INVOCATION: &str = "invocation";
/// The three cantrips of a Pact of the Tome Book of Shadows (SRD p. 73).
pub const TOME_CANTRIPS: [&str; 3] = ["tome-cantrip-1", "tome-cantrip-2", "tome-cantrip-3"];
/// The two level 1 Ritual spells of a Pact of the Tome Book of Shadows (SRD p. 73).
pub const TOME_RITUALS: [&str; 2] = ["tome-ritual-1", "tome-ritual-2"];
/// The six level 1 spells a Wizard's spellbook starts with (Spellbook, SRD p. 78).
pub const SPELLBOOK: [&str; 6] = [
    "spellbook-1",
    "spellbook-2",
    "spellbook-3",
    "spellbook-4",
    "spellbook-5",
    "spellbook-6",
];
/// The four spells a level 1 Wizard prepares from the spellbook (Prepared Spells, SRD pp. 77-78).
pub const PREPARED: [&str; 4] = ["prepared-1", "prepared-2", "prepared-3", "prepared-4"];
/// The picks of one Magic Initiate feat (SRD p. 87): its two cantrips, its level 1 spell and the
/// ability it casts with. A hero has one from its background and one from the Human's Versatile
/// trait at most.
pub(super) struct MagicInitiate {
    /// The group ids, in the order the creator meets them.
    pub(super) groups: [&'static str; 3],
    pub(super) cantrips: [&'static str; 2],
    pub(super) spell: &'static str,
    pub(super) ability: &'static str,
    /// Where the feat comes from, in the words of the sheet.
    pub(super) source: &'static str,
}

pub(super) const BACKGROUND_MAGIC_INITIATE: MagicInitiate = MagicInitiate {
    groups: [
        "background-cantrips",
        "background-spell",
        "background-casting-ability",
    ],
    cantrips: ["background-cantrip-1", "background-cantrip-2"],
    spell: "background-spell",
    ability: "background-casting-ability",
    source: "background",
};

pub(super) const VERSATILE_MAGIC_INITIATE: MagicInitiate = MagicInitiate {
    groups: [
        "versatile-cantrips",
        "versatile-spell",
        "versatile-casting-ability",
    ],
    cantrips: ["versatile-cantrip-1", "versatile-cantrip-2"],
    spell: "versatile-spell",
    ability: "versatile-casting-ability",
    source: "Human Versatile",
};

/// The abilities a Magic Initiate or a species' lineage may cast with (SRD pp. 84-87).
pub(super) const CASTING_ABILITIES: [Ability; 3] =
    [Ability::Intelligence, Ability::Wisdom, Ability::Charisma];

/// The species' spellcasting ability pick (the Elf, Gnome and Tiefling, SRD pp. 84-86).
pub const SPECIES_SPELLCASTING: &str = "species-spellcasting";

/// The Rare Languages table (SRD p. 20), Thieves' Cant aside (a Rogue knows it already).
pub const RARE_LANGUAGES: [&str; 8] = [
    "abyssal",
    "celestial",
    "deep-speech",
    "druidic",
    "infernal",
    "primordial",
    "sylvan",
    "undercommon",
];
/// The two species groups that grant a skill.
pub const SPECIES_SKILL_GROUPS: [&str; 2] = ["keen-senses", "human-skill"];

/// The equipment choices of a class or background, in table order.
pub const KIT_CHOICES: [&str; 3] = ["a", "b", "c"];
/// The standard array (SRD p. 21).
pub const STANDARD_SCORES: [u8; 6] = [15, 14, 13, 12, 10, 8];
/// The lowest and highest score point buy may give, and what each costs (SRD p. 21).
pub const POINT_COSTS: [(u8, u8); 8] = [
    (8, 0),
    (9, 1),
    (10, 2),
    (11, 3),
    (12, 4),
    (13, 5),
    (14, 7),
    (15, 9),
];
/// The points point buy spends (SRD p. 21).
pub const POINT_BUY_BUDGET: u8 = 27;
/// The spell lists Magic Initiate draws from (SRD p. 87).
pub const MAGIC_INITIATE_LISTS: [&str; 3] = ["cleric", "druid", "wizard"];

listed_enum! {
    keyed
    /// The Fighting Style feats of SRD 5.2.1 (pp. 87-88).
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum FightingStyle {
        Archery,
        Defense,
        GreatWeaponFighting,
        TwoWeaponFighting,
    }
}

impl FightingStyle {
    pub fn key(self) -> &'static str {
        match self {
            Self::Archery => "archery",
            Self::Defense => "defense",
            Self::GreatWeaponFighting => "great_weapon_fighting",
            Self::TwoWeaponFighting => "two_weapon_fighting",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Archery => "Archery",
            Self::Defense => "Defense",
            Self::GreatWeaponFighting => "Great Weapon Fighting",
            Self::TwoWeaponFighting => "Two-Weapon Fighting",
        }
    }
}

listed_enum! {
    keyed
    /// Why an offer or a part of a sheet is design only ("Not in play yet").
    #[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
    #[serde(rename_all = "snake_case")]
    pub enum DesignOnlyReason {
        /// The source prints it, but the rules for it are not built yet.
        NotInPlayYet,
        /// The 2024 core rules have it, but its source is not admitted (SRD 5.2.1 does not print
        /// it), so it is a name and a story only.
        SourceNotAdmitted,
    }
}

impl DesignOnlyReason {
    pub fn key(self) -> &'static str {
        match self {
            Self::NotInPlayYet => "not_in_play_yet",
            Self::SourceNotAdmitted => "source_not_admitted",
        }
    }
}

/// Whether an offer can be played.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum OfferStatus {
    Playable,
    /// Designable and shown on the sheet, marked "Not in play yet", never played as another option.
    DesignOnly {
        reason: DesignOnlyReason,
        note: String,
    },
}

/// One core species, class or background on offer.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HeroOffer {
    pub id: String,
    pub title: String,
    #[serde(flatten)]
    pub status: OfferStatus,
}

/// Every core species, class and background, each with its status.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HeroOffers {
    pub species: Vec<HeroOffer>,
    pub classes: Vec<HeroOffer>,
    pub backgrounds: Vec<HeroOffer>,
}

fn offer(id: &str, title: &str, status: OfferStatus) -> HeroOffer {
    HeroOffer {
        id: id.to_owned(),
        title: title.to_owned(),
        status,
    }
}

/// Every SRD species, class and background, each playable. A core species or background the
/// SRD 5.2.1 does not print (the Aasimar, twelve backgrounds) is not offered: its facts are not
/// admitted, so nothing can be derived from it. Every class is playable at level 1: its features
/// are on the sheet, its casting in the spell lists of `crate::spells`.
pub fn hero_offers() -> HeroOffers {
    let species = CoreSpecies::ALL
        .iter()
        .filter(|species| species.srd().is_some())
        .map(|species| {
            offer(
                &option_id(species.key()),
                species.title(),
                OfferStatus::Playable,
            )
        })
        .collect();
    let classes = HeroClass::ALL
        .iter()
        .map(|class| {
            offer(
                &option_id(class.key()),
                class.title(),
                OfferStatus::Playable,
            )
        })
        .collect();
    let backgrounds = HeroBackground::ALL
        .iter()
        .filter(|background| background.srd().is_some())
        .map(|background| {
            offer(
                &option_id(background.key()),
                background.title(),
                OfferStatus::Playable,
            )
        })
        .collect();
    HeroOffers {
        species,
        classes,
        backgrounds,
    }
}

/// The option id of a value whose key is `key`: the key with `-` for `_`.
pub fn option_id(key: &str) -> String {
    key.replace('_', "-")
}

/// The value of `all` whose option id is `id`.
pub fn from_option_id<T: Copy>(all: &[T], key: fn(T) -> &'static str, id: &str) -> Option<T> {
    all.iter()
        .copied()
        .find(|value| option_id(key(*value)) == id)
}

pub fn skill_of(id: &str) -> Option<Skill> {
    from_option_id(Skill::ALL, Skill::key, id)
}

pub fn ability_of(id: &str) -> Option<Ability> {
    from_option_id(Ability::ALL, Ability::key, id)
}

pub fn tool_of(id: &str) -> Option<Tool> {
    from_option_id(Tool::ALL, Tool::key, id)
}

pub fn feat_of(id: &str) -> Option<OriginFeat> {
    from_option_id(OriginFeat::ALL, OriginFeat::key, id)
}

/// The picks of a build, read as typed values where they name one.
pub(super) struct Picks<'a> {
    pub(super) map: &'a BTreeMap<String, String>,
}

impl<'a> Picks<'a> {
    pub(super) fn get(&self, slot: &str) -> Option<&'a str> {
        self.map.get(slot).map(String::as_str)
    }

    pub(super) fn species(&self) -> Option<CoreSpecies> {
        from_option_id(CoreSpecies::ALL, CoreSpecies::key, self.get(SPECIES)?)
    }

    pub(super) fn class(&self) -> Option<HeroClass> {
        from_option_id(HeroClass::ALL, HeroClass::key, self.get(CLASS)?)
    }

    pub(super) fn background(&self) -> Option<HeroBackground> {
        from_option_id(
            HeroBackground::ALL,
            HeroBackground::key,
            self.get(BACKGROUND)?,
        )
    }

    /// The Divine Order of a Cleric or the Primal Order of a Druid.
    pub(super) fn order(&self) -> Option<ClassOrder> {
        let slot = order_slot(self.class()?)?;
        from_option_id(ClassOrder::ALL, ClassOrder::key, self.get(slot)?)
            .filter(|order| Some(order.class()) == self.class())
    }

    /// The spell list of the Magic Initiate feat `which` the build has, if it has one: the
    /// background's own list, or the one picked for the Versatile feat.
    pub(super) fn magic_initiate_list(&self, which: &MagicInitiate) -> Option<HeroClass> {
        let list = if which.source == BACKGROUND_MAGIC_INITIATE.source {
            let srd = self.background()?.srd()?;
            (srd.feat == OriginFeat::MagicInitiate).then_some(srd.feat_list?)?
        } else {
            (self.get(VERSATILE).and_then(feat_of) == Some(OriginFeat::MagicInitiate))
                .then_some(self.get(VERSATILE_SPELL_LIST)?)?
        };
        HeroClass::from_key(&list.to_lowercase())
    }

    pub(super) fn invocation(&self) -> Option<Invocation> {
        from_option_id(Invocation::ALL, Invocation::key, self.get(INVOCATION)?)
    }
}

/// The slot of the sacred order of `class`, for a class that takes one.
pub(super) fn order_slot(class: HeroClass) -> Option<&'static str> {
    match class {
        HeroClass::Cleric => Some(DIVINE_ORDER),
        HeroClass::Druid => Some(PRIMAL_ORDER),
        _ => None,
    }
}

/// How many cantrips of its own list `class` knows with `order`: the class's number, and one more
/// for a Thaumaturge or Magician (SRD pp. 37, 42).
pub(super) fn cantrip_count(class: HeroClass, order: Option<ClassOrder>) -> usize {
    let base = class
        .casting()
        .map_or(0, |casting| usize::from(casting.cantrips));
    base + usize::from(order.is_some_and(ClassOrder::extra_cantrip))
}

fn options_of(ids: impl IntoIterator<Item = String>) -> Vec<CreationOption> {
    ids.into_iter()
        .map(|id| CreationOption {
            label: option_label(&id),
            id,
        })
        .collect()
}

fn group(id: &str, label: &str, slots: &[&str], options: Vec<CreationOption>) -> OptionGroup {
    OptionGroup {
        id: id.to_owned(),
        label: label.to_owned(),
        slots: slots.iter().map(|slot| (*slot).to_owned()).collect(),
        options,
    }
}

fn titled<T: Copy>(
    all: &[T],
    key: fn(T) -> &'static str,
    title: fn(T) -> &'static str,
) -> Vec<CreationOption> {
    all.iter()
        .map(|value| CreationOption {
            id: option_id(key(*value)),
            label: title(*value).to_owned(),
        })
        .collect()
}

/// The options of `all` that the SRD prints (`printed`), as `titled` lists them.
fn srd_titled<T: Copy>(
    all: &[T],
    key: fn(T) -> &'static str,
    title: fn(T) -> &'static str,
    printed: fn(&T) -> bool,
) -> Vec<CreationOption> {
    let printed: Vec<T> = all.iter().copied().filter(printed).collect();
    titled(&printed, key, title)
}

/// The equipment choices of `kits`, `a` first, each labelled with what it holds.
/// A class's kits as options, each by the id the kits file gives it: a pick means that kit, however
/// the file orders its rows.
fn class_kit_options(class: HeroClass, kits: &[Kit]) -> Vec<CreationOption> {
    kits.iter()
        .map(|kit| CreationOption {
            id: kit.id.to_owned(),
            label: format!(
                "{}: {}",
                kit.id.to_uppercase(),
                kit.summary_for(Some(class))
            ),
        })
        .collect()
}

fn kit_options(kits: &[Kit]) -> Vec<CreationOption> {
    KIT_CHOICES
        .iter()
        .zip(kits)
        .map(|(id, kit)| CreationOption {
            id: (*id).to_owned(),
            label: format!("{}: {}", id.to_uppercase(), kit.summary()),
        })
        .collect()
}

/// One line on why a group of the build matters, for the creator's "because" (SRD pp. 19-23).
pub fn because(group: &str) -> Option<&'static str> {
    Some(match group {
        BACKGROUND => "Your background raises three abilities and gives skills, a tool and a feat.",
        ABILITY_METHOD => "The standard array or 27 points of point buy make the six scores.",
        "ability-scores" => "Your scores set every check, save and attack you make.",
        ABILITY_INCREASE => "Your background raises its abilities: +2 and +1, or +1 to all three.",
        "increases" => "Raise what you will use most.",
        "class-skills" => "Your class trains you in these skills; you add your Proficiency Bonus.",
        "languages" => "You speak Common and two more languages.",
        ALIGNMENT => "How your hero tends to act.",
        CLASS_EQUIPMENT => "What your class starts with, or its gold to buy your own.",
        BACKGROUND_EQUIPMENT => "What your background starts with, or 50 GP.",
        FIGHTING_STYLE => "A Fighter's first trick of the trade.",
        DIVINE_ORDER => {
            "Your sacred role: a battle-trained Protector, or a Thaumaturge of wonders."
        }
        PRIMAL_ORDER => {
            "Your sacred role: a cantrip-wielding Magician, or a battle-trained Warden."
        }
        INVOCATION => {
            "Your first Eldritch Invocation: forbidden knowledge that changes how you fight or \
                cast."
        }
        "tome-cantrips" => "Your Book of Shadows holds three cantrips from any class's list.",
        "tome-rituals" => {
            "Your Book of Shadows holds two level 1 Ritual spells from any class's list."
        }
        GAMING_SET | "instruments" | MONK_TOOL => "A tool you are proficient with.",
        VERSATILE => "Humans start with an Origin feat of their choice.",
        "skilled" => "Skilled trains you in any mix of three skills or tools.",
        VERSATILE_SPELL_LIST => "Magic Initiate draws on one spell list.",
        "background-cantrips" | "versatile-cantrips" => {
            "Magic Initiate gives two cantrips of its spell list."
        }
        "background-spell" | "versatile-spell" => {
            "Magic Initiate gives a level 1 spell you can cast once a Long Rest without a slot."
        }
        "background-casting-ability" | "versatile-casting-ability" | SPECIES_SPELLCASTING => {
            "The ability your feat's or lineage's spells cast with."
        }
        "expertise" => "Expertise doubles your Proficiency Bonus for two skills you know.",
        "weapon-mastery" => "You use the mastery property of the kinds of weapons you pick.",
        ROGUE_LANGUAGE => "You know Thieves' Cant and one more language of your choice.",
        "cantrips" => "Cantrips cost no spell slot: cast them as often as you like.",
        "spellbook" => "Your spellbook holds six level 1 spells; its rituals need no slot.",
        "prepared-spells" => "You can cast these level 1 spells with a spell slot.",
        _ => return None,
    })
}

fn skill_options(skills: &[Skill]) -> Vec<CreationOption> {
    options_of(skills.iter().map(|skill| option_id(skill.key())))
}

fn tool_options(kinds: &[ToolKind]) -> Vec<CreationOption> {
    Tool::ALL
        .iter()
        .filter(|tool| kinds.contains(&tool.kind()))
        .map(|tool| CreationOption {
            id: option_id(tool.key()),
            label: tool.title().to_owned(),
        })
        .collect()
}

/// Every group of choices the build asks for, given the picks made so far, in the order a creator
/// meets them. A group whose owner (species, class, background, method) is not picked, or not
/// one the offers know, is not asked yet.
pub fn build_groups(picks: &BTreeMap<String, String>) -> Vec<OptionGroup> {
    let picks = Picks { map: picks };
    let mut groups = vec![
        group(
            SPECIES,
            "Species",
            &[SPECIES],
            srd_titled(
                CoreSpecies::ALL,
                CoreSpecies::key,
                CoreSpecies::title,
                |species| species.srd().is_some(),
            ),
        ),
        group(
            CLASS,
            "Class",
            &[CLASS],
            titled(HeroClass::ALL, HeroClass::key, HeroClass::title),
        ),
        group(
            BACKGROUND,
            "Background",
            &[BACKGROUND],
            srd_titled(
                HeroBackground::ALL,
                HeroBackground::key,
                HeroBackground::title,
                |background| background.srd().is_some(),
            ),
        ),
    ];
    species_groups(&picks, &mut groups);
    for which in [&BACKGROUND_MAGIC_INITIATE, &VERSATILE_MAGIC_INITIATE] {
        magic_initiate_groups(&picks, which, &mut groups);
    }
    ability_groups(&picks, &mut groups);
    if let Some(class) = picks.class() {
        class_groups(class, &picks, &mut groups);
    }
    groups.push(group(
        "languages",
        "Languages (Common, and two more)",
        &LANGUAGES,
        options_of(STANDARD_LANGUAGES.iter().map(|id| (*id).to_owned())),
    ));
    groups.push(group(
        ALIGNMENT,
        "Alignment",
        &[ALIGNMENT],
        options_of(HERO_ALIGNMENTS.iter().map(|id| (*id).to_owned())),
    ));
    if let Some(background) = picks.background().and_then(HeroBackground::srd) {
        groups.push(group(
            BACKGROUND_EQUIPMENT,
            "Background equipment",
            &[BACKGROUND_EQUIPMENT],
            kit_options(&[
                background.kit,
                Kit {
                    id: "",
                    armor: None,
                    shield: false,
                    weapons: &[],
                    gear: &[],
                    gold_gp: background_gold_gp(),
                },
            ]),
        ));
        if background.tool == BackgroundTool::GamingSet {
            groups.push(group(
                GAMING_SET,
                "Gaming set",
                &[GAMING_SET],
                options_of(GAMING_SETS.iter().map(|id| (*id).to_owned())),
            ));
        }
    }
    groups
}

fn species_groups(picks: &Picks<'_>, groups: &mut Vec<OptionGroup>) {
    let Some(species) = picks.species().and_then(CoreSpecies::srd) else {
        return;
    };
    for species_group in choice_groups(species) {
        groups.push(group(
            species_group.id,
            species_group.label,
            &[species_group.id],
            options_of(species_group.options.iter().map(|id| (*id).to_owned())),
        ));
    }
    match picks.get(VERSATILE).and_then(feat_of) {
        Some(OriginFeat::Skilled) => groups.push(group(
            "skilled",
            "Skilled (three skills or tools)",
            &SKILLED,
            skill_options(Skill::ALL)
                .into_iter()
                .chain(
                    tool_options(&[ToolKind::Artisan, ToolKind::Instrument, ToolKind::Other])
                        .into_iter()
                        .filter(|tool| !super::derive::tools_held(picks).contains(&tool.id)),
                )
                .collect(),
        )),
        Some(OriginFeat::MagicInitiate) => groups.push(group(
            VERSATILE_SPELL_LIST,
            "Magic Initiate spell list",
            &[VERSATILE_SPELL_LIST],
            options_of(MAGIC_INITIATE_LISTS.iter().map(|id| (*id).to_owned())),
        )),
        _ => {}
    }
}

/// The picks of a Magic Initiate feat the build has (SRD p. 87): two cantrips and a level 1 spell
/// of its spell list, and the ability its spells use.
fn magic_initiate_groups(picks: &Picks<'_>, which: &MagicInitiate, groups: &mut Vec<OptionGroup>) {
    let Some(list) = picks.magic_initiate_list(which) else {
        return;
    };
    let [cantrips, spell, ability] = which.groups;
    groups.push(group(
        cantrips,
        &format!("Magic Initiate cantrips ({} list)", list.title()),
        &which.cantrips,
        class_spells(list, 0).map(spell_option).collect(),
    ));
    groups.push(group(
        spell,
        &format!("Magic Initiate level 1 spell ({} list)", list.title()),
        &[which.spell],
        class_spells(list, 1).map(spell_option).collect(),
    ));
    groups.push(group(
        ability,
        "Magic Initiate spellcasting ability",
        &[which.ability],
        titled(&CASTING_ABILITIES, Ability::key, ability_title),
    ));
}

fn ability_title(ability: Ability) -> &'static str {
    match ability {
        Ability::Strength => "Strength",
        Ability::Dexterity => "Dexterity",
        Ability::Constitution => "Constitution",
        Ability::Intelligence => "Intelligence",
        Ability::Wisdom => "Wisdom",
        Ability::Charisma => "Charisma",
    }
}

fn ability_groups(picks: &Picks<'_>, groups: &mut Vec<OptionGroup>) {
    groups.push(group(
        ABILITY_METHOD,
        "How the ability scores are made",
        &[ABILITY_METHOD],
        options_of([STANDARD_ARRAY.to_owned(), POINT_BUY.to_owned()]),
    ));
    let scores: Vec<u8> = match picks.get(ABILITY_METHOD) {
        Some(STANDARD_ARRAY) => STANDARD_SCORES.to_vec(),
        Some(POINT_BUY) => POINT_COSTS.iter().map(|(score, _)| *score).collect(),
        _ => Vec::new(),
    };
    if !scores.is_empty() {
        let slots: Vec<&str> = Ability::ALL.iter().map(|ability| ability.key()).collect();
        groups.push(group(
            "ability-scores",
            "Ability scores",
            &slots,
            options_of(scores.iter().map(u8::to_string)),
        ));
    }
    let Some(background) = picks.background().and_then(HeroBackground::srd) else {
        return;
    };
    groups.push(group(
        ABILITY_INCREASE,
        "Background ability increase",
        &[ABILITY_INCREASE],
        options_of([TWO_AND_ONE.to_owned(), ONE_EACH.to_owned()]),
    ));
    if picks.get(ABILITY_INCREASE) == Some(TWO_AND_ONE) {
        groups.push(group(
            "increases",
            "Increase one by 2 and another by 1",
            &[INCREASE_TWO, INCREASE_ONE],
            options_of(
                background
                    .abilities
                    .iter()
                    .map(|ability| option_id(ability.key())),
            ),
        ));
    }
}

fn class_groups(class: HeroClass, picks: &Picks<'_>, groups: &mut Vec<OptionGroup>) {
    groups.push(group(
        "class-skills",
        "Class skills",
        &CLASS_SKILLS[..class.skill_count()],
        skill_options(class.skill_options()),
    ));
    groups.push(group(
        CLASS_EQUIPMENT,
        "Class equipment",
        &[CLASS_EQUIPMENT],
        class_kit_options(class, class.kits()),
    ));
    match class {
        HeroClass::Fighter => groups.push(group(
            FIGHTING_STYLE,
            "Fighting Style",
            &[FIGHTING_STYLE],
            titled(FightingStyle::ALL, FightingStyle::key, FightingStyle::title),
        )),
        HeroClass::Cleric => groups.push(order_group(DIVINE_ORDER, "Divine Order", class)),
        HeroClass::Druid => groups.push(order_group(PRIMAL_ORDER, "Primal Order", class)),
        HeroClass::Rogue => rogue_expertise_group(picks, groups),
        HeroClass::Warlock => warlock_groups(picks, groups),
        _ => {}
    }
    if class.mastery_count() > 0 {
        mastery_group(class, groups);
    }
    if class == HeroClass::Rogue {
        groups.push(group(
            ROGUE_LANGUAGE,
            "Language beside Thieves' Cant",
            &[ROGUE_LANGUAGE],
            options_of(
                STANDARD_LANGUAGES
                    .iter()
                    .chain(RARE_LANGUAGES.iter())
                    .map(|id| (*id).to_owned()),
            ),
        ));
    }
    if let Some(casting) = class.casting() {
        casting_groups(class, casting, picks, groups);
    }
    match class.tools() {
        ClassTools::ThreeInstruments => groups.push(group(
            "instruments",
            "Musical instruments (three)",
            &INSTRUMENTS,
            tool_options(&[ToolKind::Instrument]),
        )),
        ClassTools::ArtisanOrInstrument => groups.push(group(
            MONK_TOOL,
            "Artisan's tools or a musical instrument",
            &[MONK_TOOL],
            tool_options(&[ToolKind::Artisan, ToolKind::Instrument]),
        )),
        ClassTools::None | ClassTools::Fixed(_) => {}
    }
}

/// The Cleric's Divine Order or the Druid's Primal Order: one of the two roles of `class`.
fn order_group(id: &str, label: &str, class: HeroClass) -> OptionGroup {
    let orders: Vec<ClassOrder> = ClassOrder::ALL
        .iter()
        .copied()
        .filter(|order| order.class() == class)
        .collect();
    group(
        id,
        label,
        &[id],
        titled(&orders, ClassOrder::key, ClassOrder::title),
    )
}

/// The Rogue's Expertise (SRD p. 61): two of the skills the build is proficient in.
fn rogue_expertise_group(picks: &Picks<'_>, groups: &mut Vec<OptionGroup>) {
    let mut proficient: Vec<Skill> = Vec::new();
    for (_, granted) in super::derive::granted_skills(picks) {
        if !proficient.contains(&granted.skill) {
            proficient.push(granted.skill);
        }
    }
    groups.push(group(
        "expertise",
        "Expertise (two of your skills)",
        &EXPERTISE,
        skill_options(&proficient),
    ));
}

/// The Weapon Mastery of the Barbarian, Fighter, Paladin, Ranger and Rogue (SRD pp. 28, 47, 53,
/// 57, 62): the kinds of weapon the class may master, three for the Fighter and two for the rest.
fn mastery_group(class: HeroClass, groups: &mut Vec<OptionGroup>) {
    let count = class.mastery_count();
    groups.push(group(
        "weapon-mastery",
        &format!("Weapon Mastery ({count} weapons)"),
        &WEAPON_MASTERY[..class.mastery_count()],
        Weapon::ALL
            .iter()
            .filter(|weapon| class.may_master(**weapon))
            .map(|weapon| CreationOption {
                id: option_id(weapon.facts().id),
                label: format!("{} ({})", weapon.facts().title, weapon.mastery().title()),
            })
            .collect(),
    ));
}

/// The Warlock's first Eldritch Invocation (SRD p. 70), and for Pact of the Tome the Book of
/// Shadows' three cantrips and two level 1 Ritual spells (p. 73), each not already prepared.
fn warlock_groups(picks: &Picks<'_>, groups: &mut Vec<OptionGroup>) {
    groups.push(group(
        INVOCATION,
        "Eldritch Invocation",
        &[INVOCATION],
        titled(Invocation::ALL, Invocation::key, Invocation::title),
    ));
    if picks.invocation() != Some(Invocation::PactOfTheTome) {
        return;
    }
    let taken = |slots: &[&str]| -> Vec<&'static str> {
        slots
            .iter()
            .filter_map(|slot| picks.get(slot))
            .filter_map(spell)
            .map(|spell| spell.id)
            .collect()
    };
    // Spells the Warlock has from a Magic Initiate feat are its own too (SRD p. 73).
    let initiate_cantrips = [
        BACKGROUND_MAGIC_INITIATE.cantrips,
        VERSATILE_MAGIC_INITIATE.cantrips,
    ]
    .concat();
    let mut known = taken(&CANTRIPS);
    known.extend(taken(&initiate_cantrips));
    // What the species grants always prepared is the Warlock's own too.
    let granted = species_granted_spells(picks);
    known.extend(granted.iter().copied());
    groups.push(group(
        "tome-cantrips",
        "Book of Shadows cantrips (three)",
        &TOME_CANTRIPS,
        cantrips()
            .filter(|spell| !known.contains(&spell.id))
            .map(spell_option)
            .collect(),
    ));
    let mut prepared = taken(&PREPARED);
    prepared.extend(granted);
    prepared.extend(taken(&[
        BACKGROUND_MAGIC_INITIATE.spell,
        VERSATILE_MAGIC_INITIATE.spell,
    ]));
    groups.push(group(
        "tome-rituals",
        "Book of Shadows rituals (two level 1 spells)",
        &TOME_RITUALS,
        level_one_rituals()
            .filter(|spell| !prepared.contains(&spell.id))
            .map(spell_option)
            .collect(),
    ));
}

/// The spells the picked species and lineage grant always prepared (lineage cantrips, a Forest
/// Gnome's Speak with Animals); none until the species and its choices are picked.
pub(super) fn species_granted_spells(picks: &Picks<'_>) -> Vec<&'static str> {
    let Some(species) = picks.species().and_then(CoreSpecies::srd) else {
        return Vec::new();
    };
    SpeciesOptions::from_group_picks(species, |slot| picks.get(slot))
        .map(|options| options.granted_spells(species))
        .unwrap_or_default()
}

/// The weapon whose option id is `id`.
pub(super) fn weapon_of(id: &str) -> Option<Weapon> {
    Weapon::ALL
        .iter()
        .copied()
        .find(|weapon| option_id(weapon.facts().id) == id)
}

fn spell_option(spell: &SpellFacts) -> CreationOption {
    CreationOption {
        id: spell.id.to_owned(),
        label: spell.name.to_owned(),
    }
}

/// A caster's spell choices (Spellcasting or Pact Magic, SRD pp. 33-77): its cantrips (one more
/// for a Thaumaturge or Magician), then either a Wizard's spellbook of six level 1 spells with four
/// prepared from it, or the level 1 spells a class prepares straight from its list, leaving out the
/// ones it always has prepared.
fn casting_groups(
    class: HeroClass,
    casting: ClassCasting,
    picks: &Picks<'_>,
    groups: &mut Vec<OptionGroup>,
) {
    // A Book of Shadows holds spells the Warlock does not already have prepared (SRD p. 73), so
    // what it holds is left out of the Warlock's own lists.
    let in_book: Vec<&str> = TOME_CANTRIPS
        .iter()
        .chain(&TOME_RITUALS)
        .filter_map(|slot| picks.get(slot))
        .collect();
    let cantrip_slots = cantrip_count(class, picks.order());
    if cantrip_slots > 0 {
        groups.push(group(
            "cantrips",
            &format!("Cantrips ({})", count_word(cantrip_slots)),
            &CANTRIPS[..cantrip_slots],
            class_spells(class, 0)
                .filter(|spell| !in_book.contains(&spell.id))
                .map(spell_option)
                .collect(),
        ));
    }
    if casting.spellbook {
        spellbook_groups(picks, usize::from(casting.prepared), groups);
        return;
    }
    let prepared = usize::from(casting.prepared);
    groups.push(group(
        "prepared-spells",
        &format!("Prepared spells ({} level 1 spells)", count_word(prepared)),
        &PREPARED[..prepared],
        class_spells(class, 1)
            .filter(|spell| !casting.always_prepared.contains(&spell.id))
            .filter(|spell| !in_book.contains(&spell.id))
            .map(spell_option)
            .collect(),
    ));
}

/// A number written out, for a group's label ("three"): the counts a creator meets are below ten.
fn count_word(count: usize) -> &'static str {
    ["no", "one", "two", "three", "four", "five", "six", "seven"]
        .get(count)
        .copied()
        .unwrap_or("several")
}

/// The Wizard's spellbook (SRD p. 78): six level 1 spells, and `prepared` of them prepared.
fn spellbook_groups(picks: &Picks<'_>, prepared: usize, groups: &mut Vec<OptionGroup>) {
    groups.push(group(
        "spellbook",
        &format!(
            "Spellbook ({} level 1 spells)",
            count_word(SPELLBOOK_SPELLS)
        ),
        &SPELLBOOK[..SPELLBOOK_SPELLS],
        class_spells(HeroClass::Wizard, 1)
            .map(spell_option)
            .collect(),
    ));
    let mut in_book: Vec<CreationOption> = Vec::new();
    for spell in SPELLBOOK
        .iter()
        .filter_map(|slot| picks.get(slot))
        .filter_map(spell)
        .filter(|spell| spell.level == 1)
    {
        if !in_book.iter().any(|option| option.id == spell.id) {
            in_book.push(spell_option(spell));
        }
    }
    groups.push(group(
        "prepared-spells",
        &format!(
            "Prepared spells ({} from your spellbook)",
            count_word(prepared)
        ),
        &PREPARED[..prepared],
        in_book,
    ));
}

/// One line on an option of a class's choices, for the creator: a spell's level, school, tags
/// and summary; a weapon's mastery and what it does; the ability an Expertise skill adds; what an
/// order or an invocation gives. None for an option of any other group.
pub fn option_detail(group: &str, id: &str) -> Option<String> {
    match group {
        "cantrips"
        | "spellbook"
        | "prepared-spells"
        | "tome-cantrips"
        | "tome-rituals"
        | "background-cantrips"
        | "background-spell"
        | "versatile-cantrips"
        | "versatile-spell" => {
            let spell = spell(id)?;
            let mut parts = vec![if spell.is_cantrip() {
                "Cantrip".to_owned()
            } else {
                format!("Level {}", spell.level)
            }];
            parts.push(spell.school.title().to_owned());
            if spell.ritual {
                parts.push("ritual".to_owned());
            }
            if spell.concentration {
                parts.push("concentration".to_owned());
            }
            parts.push(spell.summary.to_owned());
            Some(parts.join(" · "))
        }
        "weapon-mastery" => {
            let weapon = weapon_of(id)?;
            Some(format!(
                "{} · {}: {}",
                weapon.facts().title,
                weapon.mastery().title(),
                weapon.mastery().effect()
            ))
        }
        "expertise" => Some(option_label(skill_of(id)?.ability().key())),
        DIVINE_ORDER | PRIMAL_ORDER => Some(
            from_option_id(ClassOrder::ALL, ClassOrder::key, id)?
                .effect()
                .to_owned(),
        ),
        INVOCATION => Some(
            from_option_id(Invocation::ALL, Invocation::key, id)?
                .effect()
                .to_owned(),
        ),
        _ => None,
    }
}
