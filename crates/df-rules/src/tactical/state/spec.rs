use serde::{Deserialize, Serialize};

use crate::listed::listed_enum;
use crate::local_journey::{HeroSpecies, SpeciesCombatTraits, SpeciesSize};
use crate::tactical::{Cell, RuleError, Weapon};

use super::validate_source_profile;

listed_enum! {
    keyed
    /// The two sides of a battle.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Side {
        Heroes,
        Enemies,
    }
}

impl Side {
    /// The stable key of this side, as it is serialized.
    pub fn key(self) -> &'static str {
        match self {
            Self::Heroes => "heroes",
            Self::Enemies => "enemies",
        }
    }
}

listed_enum! {
    keyed
    /// A creature size; Large and Huge occupy 2 by 2 and 3 by 3 cells (SRD p. 14).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Size {
        Small,
        Medium,
        Large,
        Huge,
    }
}

impl Size {
    /// The stable key of this size, as it is serialized.
    pub fn key(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
            Self::Huge => "huge",
        }
    }
}

listed_enum! {
    keyed
    /// Source stat blocks; departures in the old adjacent journey are not imported here.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum CreatureKind {
        Hero,
        Bandit,
        Cultist,
        Guard,
        Goblin,
        Kobold,
        Skeleton,
        Zombie,
        Wolf,
        GiantRat,
        GiantWeasel,
        Mastiff,
        Scout,
        Commoner,
        Ogre,
        Owlbear,
        Wight,
        HillGiant,
        Troll,
    }
}

/// Caller-owned combatant data. Construction validates the bounded supported subset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CombatantSpec {
    pub id: u32,
    pub side: Side,
    pub cell: Cell,
    pub size: Size,
    pub kind: CreatureKind,
    #[serde(default)]
    pub species: Option<HeroSpecies>,
    #[serde(default)]
    pub species_options: crate::species::SpeciesOptions,
    pub abilities: [u8; 6],
    pub armor_class: u16,
    pub hit_points: u16,
    pub speed_ft: u16,
    pub weapons: Vec<Weapon>,
    pub masteries: Vec<Weapon>,
    pub arrows: u16,
    pub bolts: u16,
    pub archery: bool,
    pub savage_attacker: bool,
    pub second_wind_uses: u8,
    #[serde(default)]
    pub healers_kit_uses: u8,
    #[serde(default)]
    pub relentless_endurance_available: bool,
    /// An equipped shield bars a hero's two-handed attacks; creature attacks follow
    /// their stat blocks.
    pub shield: bool,
}

impl CreatureKind {
    /// The stable key of this kind, as it is serialized.
    pub fn key(self) -> &'static str {
        match self {
            Self::Hero => "hero",
            Self::Bandit => "bandit",
            Self::Cultist => "cultist",
            Self::Guard => "guard",
            Self::Goblin => "goblin",
            Self::Kobold => "kobold",
            Self::Skeleton => "skeleton",
            Self::Zombie => "zombie",
            Self::Wolf => "wolf",
            Self::GiantRat => "giant_rat",
            Self::GiantWeasel => "giant_weasel",
            Self::Mastiff => "mastiff",
            Self::Scout => "scout",
            Self::Commoner => "commoner",
            Self::Ogre => "ogre",
            Self::Owlbear => "owlbear",
            Self::Wight => "wight",
            Self::HillGiant => "hill_giant",
            Self::Troll => "troll",
        }
    }

    /// The compiled SRD 5.2.1 creature id, none for a hero. This is a content id of the creature
    /// catalog ("goblin-warrior"), not the key.
    pub fn srd_id(self) -> Option<&'static str> {
        Some(match self {
            Self::Hero => return None,
            Self::Bandit => "bandit",
            Self::Cultist => "cultist",
            Self::Guard => "guard",
            Self::Goblin => "goblin-warrior",
            Self::Kobold => "kobold-warrior",
            Self::Skeleton => "skeleton",
            Self::Zombie => "zombie",
            Self::Wolf => "wolf",
            Self::GiantRat => "giant-rat",
            Self::GiantWeasel => "giant-weasel",
            Self::Mastiff => "mastiff",
            Self::Scout => "scout",
            Self::Commoner => "commoner",
            Self::Ogre => "ogre",
            Self::Owlbear => "owlbear",
            Self::Wight => "wight",
            Self::HillGiant => "hill-giant",
            Self::Troll => "troll",
        })
    }

    /// SRD 5.2.1 pp. 313, 353, 355: the Owlbear climbs 40 ft.; Rat/Weasel 30 ft.
    /// The current battle grid is flat, so callers must use this only when a
    /// vertical movement model is admitted.
    pub fn climb_speed_ft(self) -> Option<u16> {
        match self {
            Self::GiantRat | Self::GiantWeasel => Some(30),
            Self::Owlbear => Some(40),
            _ => None,
        }
    }

    /// SRD 5.2.1 pp. 290, 302, 325, 343, 353, 355, 357, 364: these creature
    /// stat blocks have Darkvision 60 ft.; hero sight is selected by species.
    pub fn darkvision_ft(self) -> Option<u16> {
        match self {
            Self::Hero => None,
            Self::Goblin
            | Self::Kobold
            | Self::Skeleton
            | Self::Zombie
            | Self::Wolf
            | Self::GiantRat
            | Self::GiantWeasel
            | Self::Mastiff
            | Self::Ogre
            | Self::Owlbear
            | Self::Wight
            | Self::Troll => Some(60),
            _ => None,
        }
    }
}

impl CombatantSpec {
    /// The cell is the north-west corner of the source creature's space (SRD p. 14).
    pub fn space_cells(&self, origin: Cell) -> Vec<Cell> {
        self.space_cells_iter(origin).collect()
    }

    pub(crate) fn space_cells_iter(&self, origin: Cell) -> impl Iterator<Item = Cell> {
        let width = self.space_width_cells();
        (0..width).flat_map(move |x| {
            (0..width).map(move |y| Cell(origin.0.saturating_add(x), origin.1.saturating_add(y)))
        })
    }

    pub(super) fn space_width_cells(&self) -> u16 {
        match self.size {
            Size::Small | Size::Medium => 1,
            Size::Large => 2,
            Size::Huge => 3,
        }
    }

    /// Grid distance in feet between the nearest cells of two spaces.
    pub fn distance_from(&self, origin: Cell, other: &CombatantSpec, target: Cell) -> u32 {
        let width = self.space_width_cells();
        let other_width = other.space_width_cells();
        let col = origin
            .0
            .saturating_sub(target.0.saturating_add(other_width - 1))
            .max(target.0.saturating_sub(origin.0.saturating_add(width - 1)));
        let row = origin
            .1
            .saturating_sub(target.1.saturating_add(other_width - 1))
            .max(target.1.saturating_sub(origin.1.saturating_add(width - 1)));
        u32::from(col.max(row)) * 5
    }

    pub fn initiative_modifier(&self) -> i32 {
        match self.kind {
            CreatureKind::Wight => 4,
            CreatureKind::HillGiant => 2,
            _ => crate::local_journey::ability_modifier(self.abilities[1]),
        }
    }

    /// Attacks per Attack action from the stat block's Multiattack, 1 without one.
    pub fn multiattack_count(&self) -> u8 {
        match self.kind {
            CreatureKind::Scout
            | CreatureKind::Owlbear
            | CreatureKind::Wight
            | CreatureKind::HillGiant => 2,
            CreatureKind::Troll => 3,
            _ => 1,
        }
    }

    /// Melee reach with `weapon`, in feet.
    pub fn melee_reach_ft(&self, weapon: Weapon) -> u32 {
        if matches!(
            (self.kind, weapon),
            (CreatureKind::Troll, Weapon::Rend) | (CreatureKind::HillGiant, Weapon::TreeClub)
        ) {
            10
        } else {
            5
        }
    }

    /// The shared Fighter maximum (SRD 5.2.1 pp. 47, 84) at `level`, with the species' bonus per
    /// level.
    pub(super) fn maximum_hit_points(&self, level: u8, species: HeroSpecies) -> u32 {
        crate::local_journey::maximum_hit_points(
            level,
            crate::local_journey::FIGHTER_FIRST_LEVEL_HIT_POINTS,
            self.abilities[2],
            self.species_options
                .combat_traits(species)
                .hit_points_per_level,
        )
    }

    /// The supported fixed-HP Fighter profiles identify their level without changing legacy
    /// caller construction or snapshot schemas. Source validation checks every derived field.
    pub fn fighter_level(&self) -> Option<crate::local_journey::FighterProgression> {
        if self.kind != CreatureKind::Hero {
            return None;
        }
        let species = self.species?;
        (1..=5)
            .filter_map(|level| crate::local_journey::FighterProgression::new(level).ok())
            .find(|progression| {
                self.maximum_hit_points(progression.level(), species) == u32::from(self.hit_points)
            })
    }

    /// Upgrade an admitted level-one profile, retaining equipment and species.
    pub fn at_fighter_level(mut self, level: u8) -> Result<Self, RuleError> {
        validate_source_profile(&self)?;
        if self
            .fighter_level()
            .is_none_or(|progression| progression.level() != 1)
        {
            return Err(RuleError::InvalidBuild);
        }
        let progression = crate::local_journey::FighterProgression::new(level)
            .map_err(|_| RuleError::InvalidBuild)?;
        if level >= 4 {
            self.abilities[if self.archery { 1 } else { 0 }] += 2;
            self.masteries.push(if self.archery {
                Weapon::Javelin
            } else {
                Weapon::Spear
            });
            if self.archery {
                self.armor_class += 1;
            }
        }
        self.hit_points =
            self.maximum_hit_points(level, self.species.ok_or(RuleError::InvalidBuild)?) as u16;
        self.second_wind_uses = progression.second_wind_maximum();
        validate_source_profile(&self)?;
        Ok(self)
    }

    pub fn species_traits(&self) -> Option<SpeciesCombatTraits> {
        self.species
            .map(|species| self.species_options.combat_traits(species))
    }

    /// Whether this combatant has species-granted Advantage on a saving throw of `ability`
    /// (SRD 5.2.1 p. 85: Gnomish Cunning grants Advantage on INT, WIS, and CHA saving throws).
    pub fn has_saving_throw_advantage(&self, ability: crate::roll::Ability) -> bool {
        self.species_traits()
            .is_some_and(|traits| traits.has_saving_throw_advantage(ability))
    }

    pub fn darkvision_ft(&self) -> Option<u16> {
        if self.kind == CreatureKind::Hero {
            self.species_traits()?.darkvision_ft
        } else {
            self.kind.darkvision_ft()
        }
    }

    /// Source-derived hero attack and damage modifiers for a supported carried weapon.
    pub fn hero_attack_modifiers(
        &self,
        weapon: Weapon,
        ranged: bool,
        finesse_dexterity: bool,
    ) -> Result<(i16, i16), RuleError> {
        if self.kind != CreatureKind::Hero
            || (weapon != Weapon::UnarmedStrike && !self.weapons.contains(&weapon))
            || (finesse_dexterity && !weapon.finesse())
        {
            return Err(RuleError::InvalidWeapon);
        }
        let ability = if (ranged && weapon.ranged_weapon()) || finesse_dexterity {
            1
        } else {
            0
        };
        let damage = crate::local_journey::ability_modifier(self.abilities[ability]) as i16;
        Ok((
            damage
                + i16::from(
                    self.fighter_level()
                        .ok_or(RuleError::InvalidBuild)?
                        .proficiency_bonus(),
                )
                + crate::roll::archery_bonus(self.archery, ranged && weapon.ranged_weapon()),
            damage,
        ))
    }

    /// Revalidate the existing journey creation receipt and expose all carried weapons.
    pub fn melee_hero(
        character: &crate::local_journey::LegalCharacter,
        id: u32,
        cell: Cell,
    ) -> Result<Self, RuleError> {
        let choices: Vec<_> = character
            .choices
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        let checked = crate::local_journey::validate_character(
            &crate::local_journey::CreationRules::srd_521(),
            &character.name,
            &choices,
        )
        .map_err(|_| RuleError::InvalidBuild)?;
        if &checked != character {
            return Err(RuleError::InvalidBuild);
        }
        let species = checked
            .choices
            .iter()
            .find(|(key, _)| key == "species")
            .and_then(|(_, value)| HeroSpecies::from_key(value))
            .ok_or(RuleError::InvalidBuild)?;
        let species_options = crate::species::SpeciesOptions::from_choices(species, &choices)
            .map_err(|_| RuleError::InvalidBuild)?;
        let traits = species_options.combat_traits(species);
        Ok(Self {
            id,
            side: Side::Heroes,
            cell,
            size: match traits.size {
                SpeciesSize::Small => Size::Small,
                SpeciesSize::Medium => Size::Medium,
            },
            kind: CreatureKind::Hero,
            species: Some(species),
            species_options,
            abilities: checked.abilities,
            armor_class: 17,
            hit_points: u16::try_from(checked.hit_points).map_err(|_| RuleError::InvalidBuild)?,
            speed_ft: traits.speed_ft,
            weapons: vec![
                Weapon::Greatsword,
                Weapon::Flail,
                Weapon::Javelin,
                Weapon::Spear,
                Weapon::Shortbow,
            ],
            masteries: vec![Weapon::Greatsword, Weapon::Flail, Weapon::Javelin],
            arrows: 20,
            bolts: 0,
            archery: false,
            savage_attacker: true,
            second_wind_uses: 2,
            healers_kit_uses: 10,
            relentless_endurance_available: traits.relentless_endurance,
            shield: false,
        })
    }

    /// Source-pinned SRD 5.2.1 stat block; excluded features are catalogued explicitly.
    /// Night/normal sight only; sunlight/hidden/alternate movement modes are outside this slice.
    pub fn creature(id: u32, srd_id: &str, cell: Cell, ammunition: u16) -> Result<Self, RuleError> {
        // Commoner is an authored scene-NPC profile, intentionally kept out of
        // the generated antagonist table. It is legal only when a caller has
        // already admitted a typed scene combat binding.
        let source = if srd_id == "commoner" {
            &crate::SCENE_COMMONER
        } else {
            crate::SRD_521_CREATURES
                .iter()
                .find(|creature| creature.id == srd_id)
                .ok_or(RuleError::UnsupportedCreature)?
        };
        let (kind, size, speed, weapons, shield) = match srd_id {
            "bandit" => (
                CreatureKind::Bandit,
                Size::Medium,
                30,
                vec![Weapon::Scimitar, Weapon::LightCrossbow],
                false,
            ),
            "cultist" => (
                CreatureKind::Cultist,
                Size::Medium,
                30,
                vec![Weapon::Sickle],
                false,
            ),
            "guard" => (
                CreatureKind::Guard,
                Size::Medium,
                30,
                vec![Weapon::Spear],
                true,
            ),
            "goblin-warrior" => (
                CreatureKind::Goblin,
                Size::Small,
                30,
                vec![Weapon::Scimitar, Weapon::Shortbow],
                true,
            ),
            "kobold-warrior" => (
                CreatureKind::Kobold,
                Size::Small,
                30,
                vec![Weapon::Dagger],
                false,
            ),
            "skeleton" => (
                CreatureKind::Skeleton,
                Size::Medium,
                30,
                vec![Weapon::Shortsword, Weapon::Shortbow],
                false,
            ),
            "zombie" => (
                CreatureKind::Zombie,
                Size::Medium,
                20,
                vec![Weapon::Slam],
                false,
            ),
            "wolf" => (
                CreatureKind::Wolf,
                Size::Medium,
                40,
                vec![Weapon::Bite],
                false,
            ),
            "giant-rat" => (
                CreatureKind::GiantRat,
                Size::Small,
                30,
                vec![Weapon::Bite],
                false,
            ),
            "giant-weasel" => (
                CreatureKind::GiantWeasel,
                Size::Medium,
                40,
                vec![Weapon::Bite],
                false,
            ),
            "mastiff" => (
                CreatureKind::Mastiff,
                Size::Medium,
                40,
                vec![Weapon::Bite],
                false,
            ),
            "scout" => (
                CreatureKind::Scout,
                Size::Medium,
                30,
                vec![Weapon::Shortsword, Weapon::Longbow],
                false,
            ),
            "commoner" => (
                CreatureKind::Commoner,
                Size::Medium,
                30,
                vec![Weapon::Club],
                false,
            ),
            "ogre" => (
                CreatureKind::Ogre,
                Size::Large,
                40,
                vec![Weapon::Greatclub, Weapon::Javelin],
                false,
            ),
            "owlbear" => (
                CreatureKind::Owlbear,
                Size::Large,
                40,
                vec![Weapon::Rend],
                false,
            ),
            "wight" => (
                CreatureKind::Wight,
                Size::Medium,
                30,
                vec![Weapon::NecroticSword, Weapon::NecroticBow],
                false,
            ),
            "hill-giant" => (
                CreatureKind::HillGiant,
                Size::Huge,
                40,
                vec![Weapon::TreeClub],
                false,
            ),
            "troll" => (
                CreatureKind::Troll,
                Size::Large,
                30,
                vec![Weapon::Rend],
                false,
            ),
            _ => return Err(RuleError::UnsupportedCreature),
        };
        Ok(Self {
            id,
            side: Side::Enemies,
            cell,
            size,
            kind,
            species: None,
            species_options: Default::default(),
            abilities: source.rules.abilities,
            armor_class: u16::from(source.rules.armor_class),
            hit_points: u16::from(source.rules.hit_points),
            speed_ft: speed,
            weapons,
            masteries: vec![],
            arrows: ammunition,
            bolts: ammunition,
            archery: false,
            savage_attacker: false,
            second_wind_uses: 0,
            healers_kit_uses: 0,
            relentless_endurance_available: false,
            shield,
        })
    }
}
