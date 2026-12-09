//! SRD 5.2.1 pp.84-87: source choices and the implemented species combat subset.
use serde::{Deserialize, Serialize};

use crate::hero::LineageRow;
use crate::listed::listed_enum;
use crate::local_journey::{
    HeroSpecies, JourneyRuleError, SOLDIER_SKILLS, SpeciesCombatTraits, SpeciesSize,
};
use crate::tactical::DamageType;

/// A required creation group, offered only for its owning species.
#[derive(Debug, Clone, Copy)]
pub struct SpeciesChoiceGroup {
    pub id: &'static str,
    pub label: &'static str,
    pub options: &'static [&'static str],
}
const DRAGONS: &[&str] = &[
    "black", "blue", "brass", "bronze", "copper", "gold", "green", "red", "silver", "white",
];
const SKILLS: &[&str] = &[
    "acrobatics",
    "animal-handling",
    "arcana",
    "athletics",
    "deception",
    "history",
    "insight",
    "intimidation",
    "investigation",
    "medicine",
    "nature",
    "perception",
    "performance",
    "persuasion",
    "religion",
    "sleight-of-hand",
    "stealth",
    "survival",
];
const SPELL_ABILITIES: &[&str] = &["intelligence", "wisdom", "charisma"];
const SIZE_OPTIONS: &[&str] = &["medium", "small"];
/// The Origin feats of SRD 5.2.1 (p. 87), as the Versatile trait offers them (p. 86).
const ORIGIN_FEATS: &[&str] = &["alert", "magic-initiate", "savage-attacker", "skilled"];
/// The Soldier background's Origin feat (SRD p. 83): not repeatable (p. 87), so the Soldier
/// subset of `from_choices` refuses it as the Human's Versatile feat.
pub(crate) const SOLDIER_FEAT: &str = "savage-attacker";
const fn group(
    id: &'static str,
    label: &'static str,
    options: &'static [&'static str],
) -> SpeciesChoiceGroup {
    SpeciesChoiceGroup { id, label, options }
}
/// Versatile offers the four Origin feats SRD 5.2.1 prints (p. 87); what each does in play is the
/// caller's (`hero` marks what is not in play yet).
pub fn choice_groups(species: HeroSpecies) -> Vec<SpeciesChoiceGroup> {
    match species {
        HeroSpecies::Dragonborn => vec![group("draconic-ancestry", "Draconic Ancestry", DRAGONS)],
        HeroSpecies::Elf => vec![
            group(
                "elven-lineage",
                "Elven Lineage",
                &["drow", "high-elf", "wood-elf"],
            ),
            group(
                "keen-senses",
                "Keen Senses",
                &["insight", "perception", "survival"],
            ),
            group(
                "species-spellcasting",
                "Lineage spellcasting ability",
                SPELL_ABILITIES,
            ),
        ],
        HeroSpecies::Gnome => vec![
            group(
                "gnomish-lineage",
                "Gnomish Lineage",
                &["forest-gnome", "rock-gnome"],
            ),
            group(
                "species-spellcasting",
                "Lineage spellcasting ability",
                SPELL_ABILITIES,
            ),
        ],
        HeroSpecies::Goliath => vec![group(
            "giant-ancestry",
            "Giant Ancestry",
            &["cloud", "fire", "frost", "hill", "stone", "storm"],
        )],
        HeroSpecies::Human => vec![
            group("species-size", "Size", SIZE_OPTIONS),
            group("human-skill", "Skillful", SKILLS),
            group("versatile", "Versatile (an Origin feat)", ORIGIN_FEATS),
        ],
        HeroSpecies::Tiefling => vec![
            group(
                "fiendish-legacy",
                "Fiendish Legacy",
                &["abyssal", "chthonic", "infernal"],
            ),
            group("species-size", "Size", SIZE_OPTIONS),
            group(
                "species-spellcasting",
                "Legacy spellcasting ability",
                SPELL_ABILITIES,
            ),
        ],
        HeroSpecies::Dwarf | HeroSpecies::Halfling | HeroSpecies::Orc => vec![],
    }
}
/// Recognizes the source catalog only; applicability and completeness are checked separately.
pub fn choice_option_is_known(id: &str, option: &str) -> bool {
    HeroSpecies::ALL
        .iter()
        .copied()
        .flat_map(choice_groups)
        .any(|group| group.id == id && group.options.contains(&option))
}
/// Whether `id` names a species choice group of any species.
pub fn is_choice_group(id: &str) -> bool {
    HeroSpecies::ALL
        .iter()
        .copied()
        .flat_map(choice_groups)
        .any(|group| group.id == id)
}

listed_enum! {
    keyed
    /// Dragonborn Draconic Ancestry. The key is also the creation choice option of the ancestry.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum DraconicAncestry {
        Black,
        Blue,
        Brass,
        Bronze,
        Copper,
        Gold,
        Green,
        Red,
        Silver,
        White,
    }
}
impl DraconicAncestry {
    /// The stable key of this ancestry, as it is serialized.
    pub fn key(self) -> &'static str {
        match self {
            Self::Black => "black",
            Self::Blue => "blue",
            Self::Brass => "brass",
            Self::Bronze => "bronze",
            Self::Copper => "copper",
            Self::Gold => "gold",
            Self::Green => "green",
            Self::Red => "red",
            Self::Silver => "silver",
            Self::White => "white",
        }
    }
    /// The damage type this ancestry's breath deals and resists.
    pub fn damage_type(self) -> DamageType {
        match self {
            Self::Black | Self::Copper => DamageType::Acid,
            Self::Blue | Self::Bronze => DamageType::Lightning,
            Self::Brass | Self::Gold | Self::Red => DamageType::Fire,
            Self::Green => DamageType::Poison,
            Self::Silver | Self::White => DamageType::Cold,
        }
    }
}
listed_enum! {
    keyed
    /// Elf lineage. The creation choice options ("high-elf", "wood-elf") are content ids, not
    /// these keys.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum ElvenLineage {
        Drow,
        HighElf,
        WoodElf,
    }
}
impl ElvenLineage {
    /// The stable key of this lineage, as it is serialized.
    pub fn key(self) -> &'static str {
        match self {
            Self::Drow => "drow",
            Self::HighElf => "high_elf",
            Self::WoodElf => "wood_elf",
        }
    }
}
listed_enum! {
    keyed
    /// Gnome lineage. The creation choice options ("forest-gnome", "rock-gnome") are content ids,
    /// not these keys.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum GnomishLineage {
        Forest,
        Rock,
    }
}
impl GnomishLineage {
    /// The stable key of this lineage, as it is serialized.
    pub fn key(self) -> &'static str {
        match self {
            Self::Forest => "forest",
            Self::Rock => "rock",
        }
    }
}
listed_enum! {
    keyed
    /// Goliath Giant Ancestry. The key is also the creation choice option of the ancestry.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum GiantAncestry {
        Cloud,
        Fire,
        Frost,
        Hill,
        Stone,
        Storm,
    }
}
impl GiantAncestry {
    /// The stable key of this ancestry, as it is serialized.
    pub fn key(self) -> &'static str {
        match self {
            Self::Cloud => "cloud",
            Self::Fire => "fire",
            Self::Frost => "frost",
            Self::Hill => "hill",
            Self::Stone => "stone",
            Self::Storm => "storm",
        }
    }
}
listed_enum! {
    keyed
    /// Tiefling Fiendish Legacy. The key is also the creation choice option of the legacy.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum FiendishLegacy {
        Abyssal,
        Chthonic,
        Infernal,
    }
}
impl FiendishLegacy {
    /// The stable key of this legacy, as it is serialized.
    pub fn key(self) -> &'static str {
        match self {
            Self::Abyssal => "abyssal",
            Self::Chthonic => "chthonic",
            Self::Infernal => "infernal",
        }
    }
}
/// The one lineage or ancestry choice a species makes, if it makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ancestry {
    Draconic(DraconicAncestry),
    Elven(ElvenLineage),
    Gnomish(GnomishLineage),
    Giant(GiantAncestry),
    Fiendish(FiendishLegacy),
}
/// Source-validated mechanical choices, never independently client-derived bonuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeciesOptions {
    pub ancestry: Option<Ancestry>,
    pub size: Option<SpeciesSize>,
}
impl SpeciesOptions {
    /// Parses the species choice groups of a build; refuses a missing, repeated, foreign or
    /// unoffered pick.
    pub fn from_choices(
        species: HeroSpecies,
        choices: &[(&str, &str)],
    ) -> Result<Self, JourneyRuleError> {
        let groups = choice_groups(species);
        for group in &groups {
            let selected = choices
                .iter()
                .filter(|(id, _)| *id == group.id)
                .collect::<Vec<_>>();
            if selected.is_empty() {
                return Err(JourneyRuleError::MissingChoice);
            }
            if selected.len() != 1 {
                return Err(JourneyRuleError::DuplicateChoice);
            }
            if !group.options.contains(&selected[0].1) {
                return Err(JourneyRuleError::InvalidChoice);
            }
        }
        if choices
            .iter()
            .any(|(id, _)| is_choice_group(id) && !groups.iter().any(|group| group.id == *id))
        {
            return Err(JourneyRuleError::InvalidChoice);
        }
        let choice_value = |id: &str| {
            choices
                .iter()
                .find(|(key, _)| *key == id)
                .map(|(_, value)| *value)
        };
        // SRD pp.84,86: skill grants are additional proficiencies, not duplicate grants.
        if let Some(skill) = choice_value("human-skill").or_else(|| choice_value("keen-senses"))
            && (SOLDIER_SKILLS.contains(&skill)
                || choice_value("skill-1") == Some(skill)
                || choice_value("skill-2") == Some(skill))
        {
            return Err(JourneyRuleError::InvalidChoice);
        }
        if choice_value("versatile") == Some(SOLDIER_FEAT) {
            return Err(JourneyRuleError::InvalidChoice);
        }
        Self::from_group_picks(species, choice_value)
    }
    /// The options the species' group picks name, read through `choice_value` (a group's id to its
    /// pick). The picks must already be offered ones (`choice_groups`); a missing or unknown
    /// lineage or ancestry is refused.
    pub fn from_group_picks<'a>(
        species: HeroSpecies,
        choice_value: impl Fn(&str) -> Option<&'a str>,
    ) -> Result<Self, JourneyRuleError> {
        let ancestry = match species {
            HeroSpecies::Dragonborn => Some(Ancestry::Draconic(
                choice_value("draconic-ancestry")
                    .and_then(DraconicAncestry::from_key)
                    .ok_or(JourneyRuleError::InvalidChoice)?,
            )),
            HeroSpecies::Elf => Some(Ancestry::Elven(match choice_value("elven-lineage") {
                Some("drow") => ElvenLineage::Drow,
                Some("high-elf") => ElvenLineage::HighElf,
                Some("wood-elf") => ElvenLineage::WoodElf,
                _ => return Err(JourneyRuleError::InvalidChoice),
            })),
            HeroSpecies::Gnome => Some(Ancestry::Gnomish(match choice_value("gnomish-lineage") {
                Some("forest-gnome") => GnomishLineage::Forest,
                Some("rock-gnome") => GnomishLineage::Rock,
                _ => return Err(JourneyRuleError::InvalidChoice),
            })),
            HeroSpecies::Goliath => Some(Ancestry::Giant(
                choice_value("giant-ancestry")
                    .and_then(GiantAncestry::from_key)
                    .ok_or(JourneyRuleError::InvalidChoice)?,
            )),
            HeroSpecies::Tiefling => Some(Ancestry::Fiendish(
                choice_value("fiendish-legacy")
                    .and_then(FiendishLegacy::from_key)
                    .ok_or(JourneyRuleError::InvalidChoice)?,
            )),
            _ => None,
        };
        Ok(Self {
            ancestry,
            size: choice_value("species-size").map(|size| {
                if size == "small" {
                    SpeciesSize::Small
                } else {
                    SpeciesSize::Medium
                }
            }),
        })
    }
    /// Whether these options are exactly the ones `species` asks for.
    pub fn valid_for(self, species: HeroSpecies) -> bool {
        matches!(
            (species, self.ancestry),
            (HeroSpecies::Dragonborn, Some(Ancestry::Draconic(_)))
                | (HeroSpecies::Elf, Some(Ancestry::Elven(_)))
                | (HeroSpecies::Gnome, Some(Ancestry::Gnomish(_)))
                | (HeroSpecies::Goliath, Some(Ancestry::Giant(_)))
                | (HeroSpecies::Tiefling, Some(Ancestry::Fiendish(_)))
                | (
                    HeroSpecies::Dwarf
                        | HeroSpecies::Halfling
                        | HeroSpecies::Human
                        | HeroSpecies::Orc,
                    None
                )
        ) && self.size.is_some() == matches!(species, HeroSpecies::Human | HeroSpecies::Tiefling)
    }
    /// SRD pp.84-86: Wood Elf speed, Drow sight and chosen Human/Tiefling size.
    pub fn combat_traits(self, species: HeroSpecies) -> SpeciesCombatTraits {
        let mut traits = species.combat_traits();
        if let Some(size) = self.size {
            traits.size = size;
        }
        if self.ancestry == Some(Ancestry::Elven(ElvenLineage::WoodElf)) {
            traits.speed_ft = 35;
        }
        if self.ancestry == Some(Ancestry::Elven(ElvenLineage::Drow)) {
            traits.darkvision_ft = Some(120);
        }
        traits
    }
    /// The ids of the cantrips the species' lineage or legacy teaches at level 1 (SRD pp. 84-86):
    /// the Drow's Dancing Lights, the High Elf's Prestidigitation, the Wood Elf's Druidcraft, the
    /// Forest Gnome's Minor Illusion, the Rock Gnome's Mending and Prestidigitation, the Fiendish
    /// Legacies' Poison Spray, Chill Touch and Fire Bolt, and every Tiefling's Thaumaturgy.
    pub fn lineage_cantrips(self, species: HeroSpecies) -> Vec<&'static str> {
        let row = crate::srd::ruleset().hero().species(species);
        let mut cantrips = self
            .lineage_row(species)
            .map_or_else(Vec::new, |lineage| lineage.cantrips.to_vec());
        cantrips.extend_from_slice(row.cantrips);
        cantrips
    }

    /// Every spell the species and lineage grant at level 1, always prepared: the lineage
    /// cantrips, and a Forest Gnome's Speak with Animals.
    pub fn granted_spells(self, species: HeroSpecies) -> Vec<&'static str> {
        let mut spells = self.lineage_cantrips(species);
        if self.forest_gnome() {
            spells.push("speak-with-animals");
        }
        spells
    }

    /// Whether the options hold the Forest Gnome lineage, whose Speak with Animals is always
    /// prepared and cast a Proficiency Bonus number of times a Long Rest without a slot (SRD
    /// p. 85).
    pub fn forest_gnome(self) -> bool {
        self.ancestry == Some(Ancestry::Gnomish(GnomishLineage::Forest))
    }

    /// The species file's row of the lineage or ancestry these options hold, if the file has one.
    fn lineage_row(self, species: HeroSpecies) -> Option<&'static LineageRow> {
        let (group, id) = match self.ancestry? {
            Ancestry::Draconic(ancestry) => ("draconic-ancestry", ancestry.key()),
            Ancestry::Elven(ElvenLineage::Drow) => ("elven-lineage", "drow"),
            Ancestry::Elven(ElvenLineage::HighElf) => ("elven-lineage", "high-elf"),
            Ancestry::Elven(ElvenLineage::WoodElf) => ("elven-lineage", "wood-elf"),
            Ancestry::Gnomish(GnomishLineage::Forest) => ("gnomish-lineage", "forest-gnome"),
            Ancestry::Gnomish(GnomishLineage::Rock) => ("gnomish-lineage", "rock-gnome"),
            Ancestry::Giant(ancestry) => ("giant-ancestry", ancestry.key()),
            Ancestry::Fiendish(legacy) => ("fiendish-legacy", legacy.key()),
        };
        crate::srd::ruleset()
            .hero()
            .species(species)
            .lineages
            .iter()
            .find(|lineage| lineage.group == group && lineage.id == id)
    }

    /// SRD Dragonborn Damage Resistance, Dwarven Resilience and Fiendish Legacies.
    pub fn resistance(self, species: HeroSpecies) -> Option<DamageType> {
        if species.combat_traits().poison_resistance {
            return Some(DamageType::Poison);
        }
        match self.ancestry {
            Some(Ancestry::Draconic(ancestry)) => Some(ancestry.damage_type()),
            Some(Ancestry::Fiendish(legacy)) => Some(match legacy {
                FiendishLegacy::Abyssal => DamageType::Poison,
                FiendishLegacy::Chthonic => DamageType::Necrotic,
                FiendishLegacy::Infernal => DamageType::Fire,
            }),
            _ => None,
        }
    }
}

/// The parts of `species`' traits (with `options`' lineage) that play does not apply by itself yet,
/// each as a short title for the sheet's "Not in play yet" marks. The sheet words every one of
/// them as a species trait too (`hero` sheet `species_traits`), so the player and the dungeon
/// master read them; a gap is presentation data, never a grant or a substitute for a rules
/// handler.
pub fn not_in_play(species: HeroSpecies, options: SpeciesOptions) -> Vec<&'static str> {
    let mut gaps = crate::srd::ruleset()
        .hero()
        .species(species)
        .not_in_play
        .to_vec();
    if let Some(lineage) = options.lineage_row(species) {
        gaps.extend_from_slice(lineage.not_in_play);
    }
    gaps
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn srd_521_species_choices_keep_every_source_option_and_reject_cross_species_grants() {
        assert_eq!(choice_groups(HeroSpecies::Dragonborn)[0].options.len(), 10);
        assert_eq!(choice_groups(HeroSpecies::Goliath)[0].options.len(), 6);
        assert_eq!(choice_groups(HeroSpecies::Human)[1].options.len(), 18);
        assert_eq!(
            choice_groups(HeroSpecies::Human)[2].options,
            ["alert", "magic-initiate", "savage-attacker", "skilled"]
        );
        assert!(
            SpeciesOptions::from_choices(HeroSpecies::Dwarf, &[("draconic-ancestry", "red")])
                .is_err()
        );
        assert!(SpeciesOptions::from_choices(HeroSpecies::Dragonborn, &[]).is_err());
        assert!(
            SpeciesOptions::from_choices(
                HeroSpecies::Dragonborn,
                &[("draconic-ancestry", "red"), ("draconic-ancestry", "blue")]
            )
            .is_err()
        );
        assert!(
            SpeciesOptions::from_choices(
                HeroSpecies::Dragonborn,
                &[("draconic-ancestry", "purple")]
            )
            .is_err()
        );
        assert!(HeroSpecies::from_key("aasimar").is_none());
    }
    #[test]
    fn srd_521_draconic_ancestry_and_fiendish_legacy_resistances_match_source_tables() {
        for (colour, damage) in [
            ("black", DamageType::Acid),
            ("blue", DamageType::Lightning),
            ("brass", DamageType::Fire),
            ("bronze", DamageType::Lightning),
            ("copper", DamageType::Acid),
            ("gold", DamageType::Fire),
            ("green", DamageType::Poison),
            ("red", DamageType::Fire),
            ("silver", DamageType::Cold),
            ("white", DamageType::Cold),
        ] {
            let options = SpeciesOptions::from_choices(
                HeroSpecies::Dragonborn,
                &[("draconic-ancestry", colour)],
            )
            .unwrap();
            assert_eq!(options.resistance(HeroSpecies::Dragonborn), Some(damage));
        }
        for (legacy, damage) in [
            ("abyssal", DamageType::Poison),
            ("chthonic", DamageType::Necrotic),
            ("infernal", DamageType::Fire),
        ] {
            let options = SpeciesOptions::from_choices(
                HeroSpecies::Tiefling,
                &[
                    ("fiendish-legacy", legacy),
                    ("species-size", "small"),
                    ("species-spellcasting", "wisdom"),
                ],
            )
            .unwrap();
            assert_eq!(options.resistance(HeroSpecies::Tiefling), Some(damage));
            assert_eq!(
                options.combat_traits(HeroSpecies::Tiefling).size,
                SpeciesSize::Small
            );
        }
        assert_eq!(
            SpeciesOptions::default().resistance(HeroSpecies::Dwarf),
            Some(DamageType::Poison)
        );
    }
    #[test]
    fn srd_521_elven_lineage_sight_and_speed_are_not_cosmetic_and_versatile_offers_no_tough() {
        for (lineage, speed, sight) in [
            ("drow", 30, 120),
            ("high-elf", 30, 60),
            ("wood-elf", 35, 60),
        ] {
            let options = SpeciesOptions::from_choices(
                HeroSpecies::Elf,
                &[
                    ("elven-lineage", lineage),
                    ("keen-senses", "insight"),
                    ("species-spellcasting", "intelligence"),
                ],
            )
            .unwrap();
            let traits = options.combat_traits(HeroSpecies::Elf);
            assert_eq!(
                (traits.speed_ft, traits.darkvision_ft),
                (speed, Some(sight))
            );
        }
        let options = SpeciesOptions::from_choices(
            HeroSpecies::Human,
            &[
                ("species-size", "small"),
                ("human-skill", "arcana"),
                ("versatile", "alert"),
            ],
        )
        .unwrap();
        assert_eq!(
            options
                .combat_traits(HeroSpecies::Human)
                .hit_points_per_level,
            0
        );
        // Tough is not an Origin feat of SRD 5.2.1, so Versatile does not offer it.
        assert!(
            SpeciesOptions::from_choices(
                HeroSpecies::Human,
                &[
                    ("species-size", "small"),
                    ("human-skill", "arcana"),
                    ("versatile", "tough")
                ]
            )
            .is_err()
        );
        assert!(
            SpeciesOptions::from_choices(
                HeroSpecies::Human,
                &[
                    ("species-size", "small"),
                    ("human-skill", "arcana"),
                    ("versatile", "savage-attacker")
                ]
            )
            .is_err()
        );
        assert!(
            SpeciesOptions::from_choices(
                HeroSpecies::Human,
                &[
                    ("species-size", "small"),
                    ("human-skill", "athletics"),
                    ("versatile", "alert")
                ]
            )
            .is_err()
        );
    }
}
