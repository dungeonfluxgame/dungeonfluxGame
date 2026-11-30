//! The 2024 core options a hero is built from, and the SRD 5.2.1 facts each one carries.
//!
//! Owns the closed lists of the core species, classes and backgrounds (the SRD 5.2.1 ones with
//! their creation facts, and the core ones the SRD does not print, by name only), the level 1
//! facts of each class (Core Traits tables, SRD pp. 28-77), the four SRD backgrounds (p. 83), the
//! weapons and armour of the starting kits (pp. 91-92), and the tools a build may name (pp. 93-95).
//! A class's level 1 weapon training, Weapon Mastery, spellcasting numbers, sacred order and
//! Warlock invocations are facts here too, so a class's features are a row of this catalog.
//! Never does: derive a number, read a choice, or offer an option the SRD does not print. A name
//! with no admitted source carries no facts (`HeroBackground::srd` and `CoreSpecies::srd` are
//! `None`), so nothing can be derived from it.
use crate::listed::listed_enum;
use crate::local_journey::{HeroSpecies, OriginFeat};
use crate::roll::{Ability, DieSize, Skill};

listed_enum! {
    keyed
    /// The species of the 2024 core rules. Aasimar is a core species the SRD 5.2.1 does not print.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum CoreSpecies {
        Aasimar,
        Dragonborn,
        Dwarf,
        Elf,
        Gnome,
        Goliath,
        Halfling,
        Human,
        Orc,
        Tiefling,
    }
}

impl CoreSpecies {
    pub fn key(self) -> &'static str {
        match self {
            Self::Aasimar => "aasimar",
            Self::Dragonborn => "dragonborn",
            Self::Dwarf => "dwarf",
            Self::Elf => "elf",
            Self::Gnome => "gnome",
            Self::Goliath => "goliath",
            Self::Halfling => "halfling",
            Self::Human => "human",
            Self::Orc => "orc",
            Self::Tiefling => "tiefling",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Aasimar => "Aasimar",
            Self::Dragonborn => "Dragonborn",
            Self::Dwarf => "Dwarf",
            Self::Elf => "Elf",
            Self::Gnome => "Gnome",
            Self::Goliath => "Goliath",
            Self::Halfling => "Halfling",
            Self::Human => "Human",
            Self::Orc => "Orc",
            Self::Tiefling => "Tiefling",
        }
    }

    /// The SRD 5.2.1 species (pp. 84-86), or `None` for a species the SRD does not print.
    pub fn srd(self) -> Option<HeroSpecies> {
        HeroSpecies::from_key(self.key())
    }
}

listed_enum! {
    keyed
    /// The twelve classes of the 2024 core rules, all printed in SRD 5.2.1 (pp. 28-82).
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum HeroClass {
        Barbarian,
        Bard,
        Cleric,
        Druid,
        Fighter,
        Monk,
        Paladin,
        Ranger,
        Rogue,
        Sorcerer,
        Warlock,
        Wizard,
    }
}

/// The armour a class is trained with (Core Traits tables).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArmorTraining {
    pub light: bool,
    pub medium: bool,
    pub heavy: bool,
    pub shields: bool,
}

impl ArmorTraining {
    /// The training in words for a sheet: "Light armor, Medium armor, Shields"; "None" without any.
    pub fn titles(self) -> Vec<&'static str> {
        let all = [
            (self.light, "Light armor"),
            (self.medium, "Medium armor"),
            (self.heavy, "Heavy armor"),
            (self.shields, "Shields"),
        ];
        all.into_iter()
            .filter_map(|(trained, title)| trained.then_some(title))
            .collect()
    }
}

/// The tool proficiencies a class grants at level 1 (Core Traits tables).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClassTools {
    None,
    /// One named tool (Druid: Herbalism Kit; Rogue: Thieves' Tools).
    Fixed(Tool),
    /// Three Musical Instruments of the player's choice (Bard).
    ThreeInstruments,
    /// One kind of Artisan's Tools or Musical Instrument of the player's choice (Monk).
    ArtisanOrInstrument,
}

impl HeroClass {
    pub fn key(self) -> &'static str {
        match self {
            Self::Barbarian => "barbarian",
            Self::Bard => "bard",
            Self::Cleric => "cleric",
            Self::Druid => "druid",
            Self::Fighter => "fighter",
            Self::Monk => "monk",
            Self::Paladin => "paladin",
            Self::Ranger => "ranger",
            Self::Rogue => "rogue",
            Self::Sorcerer => "sorcerer",
            Self::Warlock => "warlock",
            Self::Wizard => "wizard",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Barbarian => "Barbarian",
            Self::Bard => "Bard",
            Self::Cleric => "Cleric",
            Self::Druid => "Druid",
            Self::Fighter => "Fighter",
            Self::Monk => "Monk",
            Self::Paladin => "Paladin",
            Self::Ranger => "Ranger",
            Self::Rogue => "Rogue",
            Self::Sorcerer => "Sorcerer",
            Self::Warlock => "Warlock",
            Self::Wizard => "Wizard",
        }
    }

    /// The printed SRD page of the class's Core Traits table.
    pub fn page(self) -> u16 {
        crate::srd::ruleset().hero().class(self).page
    }

    /// The Hit Point Die (Core Traits; the level 1 maximum is its largest face, SRD p. 23).
    pub fn hit_die(self) -> DieSize {
        crate::srd::ruleset().hero().class(self).hit_die
    }

    pub fn saving_throws(self) -> [Ability; 2] {
        crate::srd::ruleset().hero().class(self).saving_throws
    }

    /// How many skills the class lets the player choose.
    pub fn skill_count(self) -> usize {
        crate::srd::ruleset().hero().class(self).skill_count
    }

    /// The skills the class's choice is made from (the Bard chooses any skill).
    pub fn skill_options(self) -> &'static [Skill] {
        crate::srd::ruleset().hero().class(self).skills
    }

    pub fn armor_training(self) -> ArmorTraining {
        crate::srd::ruleset().hero().class(self).armor
    }

    pub fn tools(self) -> ClassTools {
        crate::srd::ruleset().hero().class(self).tools
    }

    /// The level 1 class features, as the class's features table names them.
    pub fn level_one_features(self) -> &'static [&'static str] {
        crate::srd::ruleset().hero().class(self).features
    }

    /// The class's row of the Standard Array by Class table (SRD p. 21): where the rules suggest
    /// the standard array goes, in the order of `Ability::ALL`.
    pub fn suggested_array(self) -> [u8; 6] {
        crate::srd::ruleset().hero().class(self).suggested_array
    }

    /// The starting equipment choices, in the order the table gives them (A, B, then C).
    pub fn kits(self) -> &'static [Kit] {
        crate::srd::ruleset().hero().class(self).kits
    }
}

/// The weapons a class is trained with at level 1 (Core Traits tables); read from the class file
/// by these snake_case names.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeaponTraining {
    Simple,
    SimpleAndMartial,
    /// Simple weapons and Martial weapons with the Light property (Monk).
    SimpleAndLightMartial,
    /// Simple weapons and Martial weapons with the Finesse or Light property (Rogue).
    SimpleAndFinesseOrLightMartial,
}

impl WeaponTraining {
    /// Whether the training covers `weapon`.
    pub fn includes(self, weapon: Weapon) -> bool {
        if !weapon.martial() {
            return true;
        }
        match self {
            Self::Simple => false,
            Self::SimpleAndMartial => true,
            Self::SimpleAndLightMartial => weapon.light(),
            Self::SimpleAndFinesseOrLightMartial => weapon.facts().finesse || weapon.light(),
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Simple => "Simple weapons",
            Self::SimpleAndMartial => "Simple and Martial weapons",
            Self::SimpleAndLightMartial => "Simple weapons and Martial weapons with Light",
            Self::SimpleAndFinesseOrLightMartial => {
                "Simple weapons and Martial weapons with Finesse or Light"
            }
        }
    }
}

/// How a class casts at level 1 (the class's Core Traits and Features tables, Spellcasting or Pact
/// Magic feature).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClassCasting {
    /// The spellcasting ability the class's spells cast with.
    pub ability: Ability,
    /// The cantrips known (without a Divine or Primal Order's extra one).
    pub cantrips: u8,
    /// The level 1 spells prepared at once (for a Wizard, from the spellbook).
    pub prepared: u8,
    /// The spell slots: their level and how many (a Warlock's are Pact Magic slots).
    pub slot_level: u8,
    pub slot_count: u8,
    /// Whether the slots return on a Short Rest too (Pact Magic).
    pub pact: bool,
    /// Whether the class keeps a spellbook of six level 1 spells (Wizard).
    pub spellbook: bool,
    /// The spell ids the class always has prepared at level 1; they count against no limit.
    pub always_prepared: &'static [&'static str],
}

impl HeroClass {
    /// The weapons the class is trained with (Core Traits tables).
    pub fn weapon_training(self) -> WeaponTraining {
        crate::srd::ruleset().hero().class(self).weapons
    }

    /// How many kinds of weapon the class masters at level 1, or none (Weapon Mastery feature,
    /// SRD pp. 28, 47, 53, 57, 62: two kinds for the Barbarian, Paladin, Ranger and Rogue, three
    /// for the Fighter).
    pub fn mastery_count(self) -> usize {
        crate::srd::ruleset().hero().class(self).mastery_count
    }

    /// Whether the class's Weapon Mastery may name `weapon`: any Melee weapon for the Barbarian
    /// (p. 28), any weapon the class is proficient with for the rest.
    pub fn may_master(self, weapon: Weapon) -> bool {
        match self {
            Self::Barbarian => weapon.facts().reach != WeaponReach::Ranged,
            _ => self.weapon_training().includes(weapon),
        }
    }

    /// How the class casts at level 1, or `None` for a class that casts no spells then.
    pub fn casting(self) -> Option<ClassCasting> {
        crate::srd::ruleset().hero().class(self).casting
    }
}

/// The level 1 spells a Wizard's spellbook starts with (Spellbook, SRD p. 78).
pub const SPELLBOOK_SPELLS: usize = 6;

listed_enum! {
    /// The sacred role a Cleric (Divine Order, SRD p. 37) or a Druid (Primal Order, p. 42) takes at
    /// level 1.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum ClassOrder {
        Protector,
        Thaumaturge,
        Magician,
        Warden,
    }
}

impl ClassOrder {
    pub fn key(self) -> &'static str {
        match self {
            Self::Protector => "protector",
            Self::Thaumaturge => "thaumaturge",
            Self::Magician => "magician",
            Self::Warden => "warden",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Protector => "Protector",
            Self::Thaumaturge => "Thaumaturge",
            Self::Magician => "Magician",
            Self::Warden => "Warden",
        }
    }

    /// The class that takes this order.
    pub fn class(self) -> HeroClass {
        match self {
            Self::Protector | Self::Thaumaturge => HeroClass::Cleric,
            Self::Magician | Self::Warden => HeroClass::Druid,
        }
    }

    /// Whether the order trains the hero with Martial weapons (Protector, Warden).
    pub fn martial_weapons(self) -> bool {
        matches!(self, Self::Protector | Self::Warden)
    }

    /// The armour training the order adds: Heavy for the Protector, Medium for the Warden.
    pub fn armor_added(self) -> Option<&'static str> {
        match self {
            Self::Protector => Some("Heavy armor"),
            Self::Warden => Some("Medium armor"),
            Self::Thaumaturge | Self::Magician => None,
        }
    }

    /// Whether the order gives one extra cantrip and a bonus to two Intelligence skills.
    pub fn extra_cantrip(self) -> bool {
        matches!(self, Self::Thaumaturge | Self::Magician)
    }

    /// The two Intelligence skills the extra-cantrip orders add the Wisdom modifier (minimum +1)
    /// to: Arcana and Religion for the Thaumaturge, Arcana and Nature for the Magician.
    pub fn bonus_skills(self) -> [Skill; 2] {
        match self {
            Self::Magician => [Skill::Arcana, Skill::Nature],
            _ => [Skill::Arcana, Skill::Religion],
        }
    }

    /// What the order gives, in a sentence of our own.
    pub fn effect(self) -> &'static str {
        match self {
            Self::Protector => "Trained for battle: Martial weapons and Heavy armor.",
            Self::Thaumaturge => {
                "One extra cantrip, and your Wisdom modifier (at least +1) added to Arcana and \
                    Religion, on your sheet and at the table."
            }
            Self::Magician => {
                "One extra cantrip, and your Wisdom modifier (at least +1) added to Arcana and \
                    Nature, on your sheet and at the table."
            }
            Self::Warden => "Trained for battle: Martial weapons and Medium armor.",
        }
    }
}

listed_enum! {
    /// The Eldritch Invocations a level 1 Warlock may take: the ones of the "Eldritch Invocation
    /// Options" (SRD pp. 72-74) with no prerequisite.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Invocation {
        ArmorOfShadows,
        EldritchMind,
        PactOfTheBlade,
        PactOfTheChain,
        PactOfTheTome,
    }
}

impl Invocation {
    pub fn key(self) -> &'static str {
        match self {
            Self::ArmorOfShadows => "armor_of_shadows",
            Self::EldritchMind => "eldritch_mind",
            Self::PactOfTheBlade => "pact_of_the_blade",
            Self::PactOfTheChain => "pact_of_the_chain",
            Self::PactOfTheTome => "pact_of_the_tome",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::ArmorOfShadows => "Armor of Shadows",
            Self::EldritchMind => "Eldritch Mind",
            Self::PactOfTheBlade => "Pact of the Blade",
            Self::PactOfTheChain => "Pact of the Chain",
            Self::PactOfTheTome => "Pact of the Tome",
        }
    }

    /// What the invocation gives, in a sentence of our own (SRD pp. 72-73).
    pub fn effect(self) -> &'static str {
        match self {
            Self::ArmorOfShadows => "Cast Mage Armor on yourself at will, with no spell slot.",
            Self::EldritchMind => {
                "Advantage on Constitution saving throws to maintain Concentration."
            }
            Self::PactOfTheBlade => {
                "A Bonus Action conjures a bonded Simple or Martial Melee pact weapon: you are \
                    proficient with it, attack with Charisma, and may deal Necrotic, Psychic or \
                    Radiant damage."
            }
            Self::PactOfTheChain => {
                "You learn Find Familiar and cast it with a Magic action and no slot; the \
                    familiar may take a special form."
            }
            Self::PactOfTheTome => {
                "A Book of Shadows holds three cantrips and two level 1 Ritual spells from any \
                    class's list, prepared as Warlock spells while you hold it."
            }
        }
    }
}

listed_enum! {
    keyed
    /// The sixteen backgrounds of the 2024 core rules. Only Acolyte, Criminal, Sage and Soldier are
    /// printed in SRD 5.2.1 (p. 83); the others are names until their source is admitted.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum HeroBackground {
        Acolyte,
        Artisan,
        Charlatan,
        Criminal,
        Entertainer,
        Farmer,
        Guard,
        Guide,
        Hermit,
        Merchant,
        Noble,
        Sage,
        Sailor,
        Scribe,
        Soldier,
        Wayfarer,
    }
}

/// The tool proficiency a background grants.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BackgroundTool {
    Fixed(Tool),
    /// One kind of Gaming Set of the player's choice (Soldier).
    GamingSet,
}

/// What an SRD 5.2.1 background grants (p. 83).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SrdBackground {
    pub abilities: [Ability; 3],
    pub feat: OriginFeat,
    /// The spell list of a Magic Initiate feat, as the background names it.
    pub feat_list: Option<&'static str>,
    pub skills: [Skill; 2],
    pub tool: BackgroundTool,
    /// Equipment choice A; choice B is `background_gold_gp` gold pieces.
    pub kit: Kit,
}

/// The gold of a background's equipment choice B (p. 83), as the background file gives it.
pub fn background_gold_gp() -> u32 {
    crate::srd::ruleset().hero().background_gold_gp()
}

impl HeroBackground {
    pub fn key(self) -> &'static str {
        match self {
            Self::Acolyte => "acolyte",
            Self::Artisan => "artisan",
            Self::Charlatan => "charlatan",
            Self::Criminal => "criminal",
            Self::Entertainer => "entertainer",
            Self::Farmer => "farmer",
            Self::Guard => "guard",
            Self::Guide => "guide",
            Self::Hermit => "hermit",
            Self::Merchant => "merchant",
            Self::Noble => "noble",
            Self::Sage => "sage",
            Self::Sailor => "sailor",
            Self::Scribe => "scribe",
            Self::Soldier => "soldier",
            Self::Wayfarer => "wayfarer",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Acolyte => "Acolyte",
            Self::Artisan => "Artisan",
            Self::Charlatan => "Charlatan",
            Self::Criminal => "Criminal",
            Self::Entertainer => "Entertainer",
            Self::Farmer => "Farmer",
            Self::Guard => "Guard",
            Self::Guide => "Guide",
            Self::Hermit => "Hermit",
            Self::Merchant => "Merchant",
            Self::Noble => "Noble",
            Self::Sage => "Sage",
            Self::Sailor => "Sailor",
            Self::Scribe => "Scribe",
            Self::Soldier => "Soldier",
            Self::Wayfarer => "Wayfarer",
        }
    }

    /// What the background grants, or `None` for a background SRD 5.2.1 does not print.
    pub fn srd(self) -> Option<SrdBackground> {
        crate::srd::ruleset().hero().background(self)
    }
}

/// One starting equipment choice: its armour, shield, weapons (with counts), other gear (by name,
/// with counts) and gold. A choice that is only gold has nothing else.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Kit {
    /// The kit's id in the kits file (`a`, `b`, `c`): the option a build's pick names. Empty for a
    /// background's two choices, which are always A (its kit) and B (its gold).
    pub id: &'static str,
    pub armor: Option<Armor>,
    pub shield: bool,
    pub weapons: &'static [(Weapon, u16)],
    pub gear: &'static [(&'static str, u16)],
    pub gold_gp: u32,
}

impl Kit {
    /// What the kit holds, in one line: "Chain Mail, Greatsword, Javelin (8), 4 GP".
    pub fn summary(&self) -> String {
        self.summary_for(None)
    }

    /// `summary` for `class`'s own kit: the Druid's and the Wizard's Quarterstaff reads as their
    /// Druidic or Arcane Focus, as the sheet and the inventory name it.
    pub fn summary_for(&self, class: Option<HeroClass>) -> String {
        let counted = |title: &str, count: u16| {
            if count == 1 {
                title.to_owned()
            } else {
                format!("{title} ({count})")
            }
        };
        let mut parts = Vec::new();
        if let Some(armor) = self.armor {
            parts.push(armor.facts().title.to_owned());
        }
        if self.shield {
            parts.push("Shield".to_owned());
        }
        for (weapon, count) in self.weapons {
            let title = class.map_or_else(
                || weapon.facts().title.to_owned(),
                |class| class_weapon_name(class, true, *weapon),
            );
            parts.push(counted(&title, *count));
        }
        for (gear, count) in self.gear {
            let title = if *gear == CHOSEN_TOOL_GEAR {
                "the tool you chose"
            } else {
                gear
            };
            parts.push(counted(title, *count));
        }
        parts.push(format!("{} GP", self.gold_gp));
        parts.join(", ")
    }
}

/// The equipment catalog id of the focus a class kit's weapon is, when it is one: the Wizard's
/// Arcane Focus and the Druid's Druidic Focus are staves (SRD pp. 96-97).
pub(super) fn focus_item_id(
    class: HeroClass,
    class_kit: bool,
    weapon: Weapon,
) -> Option<&'static str> {
    match (class, class_kit, weapon) {
        (HeroClass::Druid, true, Weapon::Quarterstaff) => Some("druidic-focus-wooden-staff"),
        (HeroClass::Wizard, true, Weapon::Quarterstaff) => Some("arcane-focus-staff"),
        _ => None,
    }
}

/// The name of a kit's weapon as an item: the Druid's and the Wizard's Quarterstaff in their class
/// kit is their Druidic or Arcane Focus (SRD p. 91, Starting Equipment), still a Quarterstaff.
pub(super) fn class_weapon_name(class: HeroClass, class_kit: bool, weapon: Weapon) -> String {
    match (class, class_kit, weapon) {
        (HeroClass::Druid, true, Weapon::Quarterstaff) => "Druidic Focus (Quarterstaff)".to_owned(),
        (HeroClass::Wizard, true, Weapon::Quarterstaff) => "Arcane Focus (Quarterstaff)".to_owned(),
        _ => weapon.facts().title.to_owned(),
    }
}

/// The kit gear that using uses up: ammunition and writing paper. Every other item of a kit
/// (armour, weapons, tools, packs, clothes) is kept when used.
pub const CONSUMABLE_GEAR: [&str; 2] = ["Arrows", "Parchment (sheets)"];

/// The place in a kit of the tool the player chose for the proficiency: the Bard's first
/// instrument, the Monk's tool, the Soldier's gaming set ("same as above").
pub const CHOSEN_TOOL_GEAR: &str = "(the tool chosen for the proficiency)";

/// Whether a weapon is swung or shot (Weapons table, p. 91).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WeaponReach {
    Melee,
    /// A melee weapon with the Thrown property.
    MeleeOrThrown,
    Ranged,
}

/// The weapon mastery properties (SRD p. 90).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MasteryProperty {
    Cleave,
    Graze,
    Nick,
    Push,
    Sap,
    Slow,
    Topple,
    Vex,
}

impl MasteryProperty {
    pub fn title(self) -> &'static str {
        match self {
            Self::Cleave => "Cleave",
            Self::Graze => "Graze",
            Self::Nick => "Nick",
            Self::Push => "Push",
            Self::Sap => "Sap",
            Self::Slow => "Slow",
            Self::Topple => "Topple",
            Self::Vex => "Vex",
        }
    }

    /// What the property does, in a sentence of our own (SRD p. 90).
    pub fn effect(self) -> &'static str {
        match self {
            Self::Cleave => {
                "On a melee hit, one more attack at a second creature within 5 feet, once a turn."
            }
            Self::Graze => {
                "On a miss, the target still takes damage equal to your ability modifier."
            }
            Self::Nick => {
                "The Light weapon's extra attack is part of the Attack action, once a turn."
            }
            Self::Push => "On a hit, push a Large or smaller creature up to 10 feet away.",
            Self::Sap => "On a hit, the target has Disadvantage on its next attack roll.",
            Self::Slow => "On a damaging hit, the target's Speed drops by 10 feet until your turn.",
            Self::Topple => "On a hit, the target makes a Constitution save or falls Prone.",
            Self::Vex => {
                "On a damaging hit, Advantage on your next attack roll against the target."
            }
        }
    }
}

listed_enum! {
    /// The weapons of the Weapons table (p. 91) a build may name, as a starting kit or a Weapon
    /// Mastery pick.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Weapon {
        Battleaxe,
        Blowgun,
        Club,
        Dagger,
        Dart,
        Flail,
        Glaive,
        Greataxe,
        Greatclub,
        Greatsword,
        Halberd,
        HandCrossbow,
        Handaxe,
        HeavyCrossbow,
        Javelin,
        Lance,
        LightCrossbow,
        LightHammer,
        Longbow,
        Longsword,
        Mace,
        Maul,
        Morningstar,
        Musket,
        Pike,
        Pistol,
        Quarterstaff,
        Rapier,
        Scimitar,
        Shortbow,
        Shortsword,
        Sickle,
        Sling,
        Spear,
        Trident,
        WarPick,
        Warhammer,
        Whip,
    }
}

/// One weapon's row of the Weapons table that a sheet reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WeaponFacts {
    pub id: &'static str,
    pub title: &'static str,
    /// How many dice the damage rolls; none for the Blowgun's flat 1 damage, which no die writes.
    pub dice: u8,
    pub die: DieSize,
    pub damage_type: &'static str,
    pub reach: WeaponReach,
    pub finesse: bool,
}

impl Weapon {
    /// The weapon whose `facts().id` is `id`, if any.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|weapon| weapon.facts().id == id)
    }

    /// Whether the weapon has the Two-Handed property (Weapons table, p. 91).
    pub fn two_handed(self) -> bool {
        matches!(
            self,
            Self::Glaive
                | Self::Greataxe
                | Self::Greatclub
                | Self::Greatsword
                | Self::Halberd
                | Self::HeavyCrossbow
                | Self::LightCrossbow
                | Self::Longbow
                | Self::Maul
                | Self::Musket
                | Self::Pike
                | Self::Shortbow
        )
    }

    /// Whether the weapon has the Light property (Weapons table, p. 91).
    pub fn light(self) -> bool {
        matches!(
            self,
            Self::Club
                | Self::Dagger
                | Self::HandCrossbow
                | Self::Handaxe
                | Self::LightHammer
                | Self::Scimitar
                | Self::Shortsword
                | Self::Sickle
        )
    }

    /// Whether the weapon is a Martial weapon (the Blowgun is Martial Ranged); every other weapon
    /// here is Simple (p. 91).
    pub fn martial(self) -> bool {
        matches!(
            self,
            Self::Battleaxe
                | Self::Blowgun
                | Self::Flail
                | Self::Glaive
                | Self::Greataxe
                | Self::Greatsword
                | Self::Halberd
                | Self::HandCrossbow
                | Self::HeavyCrossbow
                | Self::Lance
                | Self::Longbow
                | Self::Longsword
                | Self::Maul
                | Self::Morningstar
                | Self::Musket
                | Self::Pike
                | Self::Pistol
                | Self::Rapier
                | Self::Scimitar
                | Self::Shortsword
                | Self::Trident
                | Self::WarPick
                | Self::Warhammer
                | Self::Whip
        )
    }

    /// The weapon's mastery property (Weapons table, p. 91).
    pub fn mastery(self) -> MasteryProperty {
        use MasteryProperty::{Cleave, Graze, Nick, Push, Sap, Slow, Topple, Vex};
        match self {
            Self::Club
            | Self::Javelin
            | Self::LightCrossbow
            | Self::Longbow
            | Self::Musket
            | Self::Sling
            | Self::Whip => Slow,
            Self::Dagger | Self::LightHammer | Self::Scimitar | Self::Sickle => Nick,
            Self::Blowgun
            | Self::Dart
            | Self::HandCrossbow
            | Self::Handaxe
            | Self::Pistol
            | Self::Rapier
            | Self::Shortbow
            | Self::Shortsword => Vex,
            Self::Flail
            | Self::Longsword
            | Self::Mace
            | Self::Morningstar
            | Self::Spear
            | Self::WarPick => Sap,
            Self::Greataxe | Self::Halberd => Cleave,
            Self::Greatclub | Self::HeavyCrossbow | Self::Pike | Self::Warhammer => Push,
            Self::Glaive | Self::Greatsword => Graze,
            Self::Battleaxe | Self::Lance | Self::Maul | Self::Quarterstaff | Self::Trident => {
                Topple
            }
        }
    }

    pub fn facts(self) -> WeaponFacts {
        use WeaponReach::{Melee, MeleeOrThrown, Ranged};
        let row = |id, title, dice, die, damage_type, reach, finesse| WeaponFacts {
            id,
            title,
            dice,
            die,
            damage_type,
            reach,
            finesse,
        };
        match self {
            Self::Blowgun => row(
                "blowgun",
                "Blowgun",
                0,
                DieSize::D4,
                "piercing",
                Ranged,
                false,
            ),
            Self::Club => row("club", "Club", 1, DieSize::D4, "bludgeoning", Melee, false),
            Self::Dart => row("dart", "Dart", 1, DieSize::D4, "piercing", Ranged, true),
            Self::Greatclub => row(
                "greatclub",
                "Greatclub",
                1,
                DieSize::D8,
                "bludgeoning",
                Melee,
                false,
            ),
            Self::HandCrossbow => row(
                "hand_crossbow",
                "Hand Crossbow",
                1,
                DieSize::D6,
                "piercing",
                Ranged,
                false,
            ),
            Self::LightCrossbow => row(
                "light_crossbow",
                "Light Crossbow",
                1,
                DieSize::D8,
                "piercing",
                Ranged,
                false,
            ),
            Self::LightHammer => row(
                "light_hammer",
                "Light Hammer",
                1,
                DieSize::D4,
                "bludgeoning",
                MeleeOrThrown,
                false,
            ),
            Self::Rapier => row("rapier", "Rapier", 1, DieSize::D8, "piercing", Melee, true),
            Self::Sling => row(
                "sling",
                "Sling",
                1,
                DieSize::D4,
                "bludgeoning",
                Ranged,
                false,
            ),
            Self::Whip => row("whip", "Whip", 1, DieSize::D4, "slashing", Melee, true),
            Self::Dagger => row(
                "dagger",
                "Dagger",
                1,
                DieSize::D4,
                "piercing",
                MeleeOrThrown,
                true,
            ),
            Self::Flail => row(
                "flail",
                "Flail",
                1,
                DieSize::D8,
                "bludgeoning",
                Melee,
                false,
            ),
            Self::Greataxe => row(
                "greataxe",
                "Greataxe",
                1,
                DieSize::D12,
                "slashing",
                Melee,
                false,
            ),
            Self::Greatsword => row(
                "greatsword",
                "Greatsword",
                2,
                DieSize::D6,
                "slashing",
                Melee,
                false,
            ),
            Self::Handaxe => row(
                "handaxe",
                "Handaxe",
                1,
                DieSize::D6,
                "slashing",
                MeleeOrThrown,
                false,
            ),
            Self::Javelin => row(
                "javelin",
                "Javelin",
                1,
                DieSize::D6,
                "piercing",
                MeleeOrThrown,
                false,
            ),
            Self::Longbow => row(
                "longbow",
                "Longbow",
                1,
                DieSize::D8,
                "piercing",
                Ranged,
                false,
            ),
            Self::Longsword => row(
                "longsword",
                "Longsword",
                1,
                DieSize::D8,
                "slashing",
                Melee,
                false,
            ),
            Self::Mace => row("mace", "Mace", 1, DieSize::D6, "bludgeoning", Melee, false),
            Self::Quarterstaff => row(
                "quarterstaff",
                "Quarterstaff",
                1,
                DieSize::D6,
                "bludgeoning",
                Melee,
                false,
            ),
            Self::Scimitar => row(
                "scimitar",
                "Scimitar",
                1,
                DieSize::D6,
                "slashing",
                Melee,
                true,
            ),
            Self::Shortbow => row(
                "shortbow",
                "Shortbow",
                1,
                DieSize::D6,
                "piercing",
                Ranged,
                false,
            ),
            Self::Shortsword => row(
                "shortsword",
                "Shortsword",
                1,
                DieSize::D6,
                "piercing",
                Melee,
                true,
            ),
            Self::Sickle => row("sickle", "Sickle", 1, DieSize::D4, "slashing", Melee, false),
            Self::Battleaxe => row(
                "battleaxe",
                "Battleaxe",
                1,
                DieSize::D8,
                "slashing",
                Melee,
                false,
            ),
            Self::Glaive => row(
                "glaive",
                "Glaive",
                1,
                DieSize::D10,
                "slashing",
                Melee,
                false,
            ),
            Self::Halberd => row(
                "halberd",
                "Halberd",
                1,
                DieSize::D10,
                "slashing",
                Melee,
                false,
            ),
            Self::HeavyCrossbow => row(
                "heavy_crossbow",
                "Heavy Crossbow",
                1,
                DieSize::D10,
                "piercing",
                Ranged,
                false,
            ),
            Self::Lance => row("lance", "Lance", 1, DieSize::D10, "piercing", Melee, false),
            Self::Maul => row("maul", "Maul", 2, DieSize::D6, "bludgeoning", Melee, false),
            Self::Morningstar => row(
                "morningstar",
                "Morningstar",
                1,
                DieSize::D8,
                "piercing",
                Melee,
                false,
            ),
            Self::Musket => row(
                "musket",
                "Musket",
                1,
                DieSize::D12,
                "piercing",
                Ranged,
                false,
            ),
            Self::Pike => row("pike", "Pike", 1, DieSize::D10, "piercing", Melee, false),
            Self::Pistol => row(
                "pistol",
                "Pistol",
                1,
                DieSize::D10,
                "piercing",
                Ranged,
                false,
            ),
            Self::Trident => row(
                "trident",
                "Trident",
                1,
                DieSize::D8,
                "piercing",
                MeleeOrThrown,
                false,
            ),
            Self::WarPick => row(
                "war_pick",
                "War Pick",
                1,
                DieSize::D8,
                "piercing",
                Melee,
                false,
            ),
            Self::Warhammer => row(
                "warhammer",
                "Warhammer",
                1,
                DieSize::D8,
                "bludgeoning",
                Melee,
                false,
            ),
            Self::Spear => row(
                "spear",
                "Spear",
                1,
                DieSize::D6,
                "piercing",
                MeleeOrThrown,
                false,
            ),
        }
    }
}

/// The armour of the starting kits (Armor table, p. 92).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Armor {
    Leather,
    StuddedLeather,
    ChainShirt,
    ChainMail,
}

/// One armour's row of the Armor table that a sheet reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArmorFacts {
    pub title: &'static str,
    pub base: u8,
    /// The most Dexterity modifier the armour adds; `None` adds all of it, `Some(0)` none.
    pub dexterity_cap: Option<u8>,
    /// The Strength score under which the armour reduces Speed by 10 feet.
    pub strength_needed: Option<u8>,
    /// Whether the wearer has Disadvantage on Dexterity (Stealth) checks.
    pub stealth_disadvantage: bool,
}

impl Armor {
    /// The armour's id in the content files.
    pub fn key(self) -> &'static str {
        match self {
            Self::Leather => "leather",
            Self::StuddedLeather => "studded_leather",
            Self::ChainShirt => "chain_shirt",
            Self::ChainMail => "chain_mail",
        }
    }

    /// The armour whose `key()` is `text`, if any.
    pub fn from_key(text: &str) -> Option<Self> {
        [
            Self::Leather,
            Self::StuddedLeather,
            Self::ChainShirt,
            Self::ChainMail,
        ]
        .into_iter()
        .find(|armor| armor.key() == text)
    }

    pub fn facts(self) -> ArmorFacts {
        match self {
            Self::Leather => ArmorFacts {
                title: "Leather Armor",
                base: 11,
                dexterity_cap: None,
                strength_needed: None,
                stealth_disadvantage: false,
            },
            Self::StuddedLeather => ArmorFacts {
                title: "Studded Leather Armor",
                base: 12,
                dexterity_cap: None,
                strength_needed: None,
                stealth_disadvantage: false,
            },
            Self::ChainShirt => ArmorFacts {
                title: "Chain Shirt",
                base: 13,
                dexterity_cap: Some(2),
                strength_needed: None,
                stealth_disadvantage: false,
            },
            Self::ChainMail => ArmorFacts {
                title: "Chain Mail",
                base: 16,
                dexterity_cap: Some(0),
                strength_needed: Some(13),
                stealth_disadvantage: true,
            },
        }
    }
}

/// The Shield's bonus to Armor Class (Armor table, p. 92).
pub const SHIELD_BONUS: i32 = 2;
/// The base Armor Class without armour or a shield (SRD p. 23).
pub const UNARMORED_BASE: i32 = 10;

listed_enum! {
    keyed
    /// The tools a build may name (Tools, SRD pp. 93-95): the Artisan's Tools, the Musical
    /// Instruments and the other tools a class or background grants.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Tool {
        AlchemistsSupplies,
        BrewersSupplies,
        CalligraphersSupplies,
        CarpentersTools,
        CartographersTools,
        CobblersTools,
        CooksUtensils,
        GlassblowersTools,
        JewelersTools,
        LeatherworkersTools,
        MasonsTools,
        PaintersSupplies,
        PottersTools,
        SmithsTools,
        TinkersTools,
        WeaversTools,
        WoodcarversTools,
        Bagpipes,
        Drum,
        Dulcimer,
        Flute,
        Horn,
        Lute,
        Lyre,
        PanFlute,
        Shawm,
        Viol,
        HerbalismKit,
        ThievesTools,
        DisguiseKit,
        ForgeryKit,
        NavigatorsTools,
        PoisonersKit,
        DiceSet,
        DragonchessSet,
        PlayingCardSet,
        ThreeDragonAnteSet,
    }
}

/// What kind of tool a tool is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolKind {
    Artisan,
    Instrument,
    Other,
}

impl Tool {
    pub fn key(self) -> &'static str {
        match self {
            Self::AlchemistsSupplies => "alchemists_supplies",
            Self::BrewersSupplies => "brewers_supplies",
            Self::CalligraphersSupplies => "calligraphers_supplies",
            Self::CarpentersTools => "carpenters_tools",
            Self::CartographersTools => "cartographers_tools",
            Self::CobblersTools => "cobblers_tools",
            Self::CooksUtensils => "cooks_utensils",
            Self::GlassblowersTools => "glassblowers_tools",
            Self::JewelersTools => "jewelers_tools",
            Self::LeatherworkersTools => "leatherworkers_tools",
            Self::MasonsTools => "masons_tools",
            Self::PaintersSupplies => "painters_supplies",
            Self::PottersTools => "potters_tools",
            Self::SmithsTools => "smiths_tools",
            Self::TinkersTools => "tinkers_tools",
            Self::WeaversTools => "weavers_tools",
            Self::WoodcarversTools => "woodcarvers_tools",
            Self::Bagpipes => "bagpipes",
            Self::Drum => "drum",
            Self::Dulcimer => "dulcimer",
            Self::Flute => "flute",
            Self::Horn => "horn",
            Self::Lute => "lute",
            Self::Lyre => "lyre",
            Self::PanFlute => "pan_flute",
            Self::Shawm => "shawm",
            Self::Viol => "viol",
            Self::HerbalismKit => "herbalism_kit",
            Self::ThievesTools => "thieves_tools",
            Self::DisguiseKit => "disguise_kit",
            Self::ForgeryKit => "forgery_kit",
            Self::NavigatorsTools => "navigators_tools",
            Self::PoisonersKit => "poisoners_kit",
            Self::DiceSet => "dice_set",
            Self::DragonchessSet => "dragonchess_set",
            Self::PlayingCardSet => "playing_card_set",
            Self::ThreeDragonAnteSet => "three_dragon_ante_set",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::AlchemistsSupplies => "Alchemist's Supplies",
            Self::BrewersSupplies => "Brewer's Supplies",
            Self::CalligraphersSupplies => "Calligrapher's Supplies",
            Self::CarpentersTools => "Carpenter's Tools",
            Self::CartographersTools => "Cartographer's Tools",
            Self::CobblersTools => "Cobbler's Tools",
            Self::CooksUtensils => "Cook's Utensils",
            Self::GlassblowersTools => "Glassblower's Tools",
            Self::JewelersTools => "Jeweler's Tools",
            Self::LeatherworkersTools => "Leatherworker's Tools",
            Self::MasonsTools => "Mason's Tools",
            Self::PaintersSupplies => "Painter's Supplies",
            Self::PottersTools => "Potter's Tools",
            Self::SmithsTools => "Smith's Tools",
            Self::TinkersTools => "Tinker's Tools",
            Self::WeaversTools => "Weaver's Tools",
            Self::WoodcarversTools => "Woodcarver's Tools",
            Self::Bagpipes => "Bagpipes",
            Self::Drum => "Drum",
            Self::Dulcimer => "Dulcimer",
            Self::Flute => "Flute",
            Self::Horn => "Horn",
            Self::Lute => "Lute",
            Self::Lyre => "Lyre",
            Self::PanFlute => "Pan Flute",
            Self::Shawm => "Shawm",
            Self::Viol => "Viol",
            Self::HerbalismKit => "Herbalism Kit",
            Self::ThievesTools => "Thieves' Tools",
            Self::DisguiseKit => "Disguise Kit",
            Self::ForgeryKit => "Forgery Kit",
            Self::NavigatorsTools => "Navigator's Tools",
            Self::PoisonersKit => "Poisoner's Kit",
            Self::DiceSet => "Gaming Set (Dice)",
            Self::DragonchessSet => "Gaming Set (Dragonchess)",
            Self::PlayingCardSet => "Gaming Set (Playing Cards)",
            Self::ThreeDragonAnteSet => "Gaming Set (Three-Dragon Ante)",
        }
    }

    pub fn kind(self) -> ToolKind {
        match self {
            Self::Bagpipes
            | Self::Drum
            | Self::Dulcimer
            | Self::Flute
            | Self::Horn
            | Self::Lute
            | Self::Lyre
            | Self::PanFlute
            | Self::Shawm
            | Self::Viol => ToolKind::Instrument,
            Self::HerbalismKit
            | Self::ThievesTools
            | Self::DisguiseKit
            | Self::ForgeryKit
            | Self::NavigatorsTools
            | Self::PoisonersKit
            | Self::DiceSet
            | Self::DragonchessSet
            | Self::PlayingCardSet
            | Self::ThreeDragonAnteSet => ToolKind::Other,
            _ => ToolKind::Artisan,
        }
    }
}
