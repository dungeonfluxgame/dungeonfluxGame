//! Who fights on a staged battlefield: the default party and foes, built through the rules' own
//! creation checks from the source-pinned hero builds (`df_rules::tactical::LEVEL_FIVE_BUILDS`) and
//! SRD stat blocks.
use std::fmt;

use df_rules::local_journey::{CreationRules, validate_character};
use df_rules::tactical::{
    Cell, CombatantSpec, LEVEL_FIVE_BUILDS, RuleError, Side, validate_archer,
};
use serde::Deserialize;

use crate::limits::MONSTER_AMMUNITION;

/// The Fighter level the default heroes fight at.
pub const HERO_LEVEL: u8 = 3;

/// How a hero build becomes a combatant: the two creation paths the rules admit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeroPath {
    /// `CombatantSpec::melee_hero` over the journey's creation receipt.
    Melee,
    /// `validate_archer` and its derived profile.
    Archer,
}

/// One combatant of a roster, before it has a square.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Member {
    /// A hero from the build file whose `id` is `build`.
    Hero {
        name: &'static str,
        build: &'static str,
        path: HeroPath,
    },
    /// A creature from its SRD stat block.
    Monster {
        name: &'static str,
        srd_id: &'static str,
    },
}

impl Member {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Hero { name, .. } | Self::Monster { name, .. } => name,
        }
    }

    pub fn side(&self) -> Side {
        match self {
            Self::Hero { .. } => Side::Heroes,
            Self::Monster { .. } => Side::Enemies,
        }
    }
}

/// Two level-3 dwarf Fighters, a greatsword and a longbow, against two goblins and a wolf.
pub fn default_roster() -> Vec<Member> {
    vec![
        Member::Hero {
            name: "Brakka",
            build: "dwarf-stalwart-level5",
            path: HeroPath::Melee,
        },
        Member::Hero {
            name: "Brynn",
            build: "dwarf-archer-level5",
            path: HeroPath::Archer,
        },
        Member::Monster {
            name: "Goblin 1",
            srd_id: "goblin-warrior",
        },
        Member::Monster {
            name: "Goblin 2",
            srd_id: "goblin-warrior",
        },
        Member::Monster {
            name: "Wolf",
            srd_id: "wolf",
        },
    ]
}

/// Why a roster member could not be built.
#[derive(Debug, Eq, PartialEq)]
pub enum RosterError {
    /// No build file in `LEVEL_FIVE_BUILDS` has this id.
    UnknownBuild(&'static str),
    /// A build file is not a progression file with starting choices.
    InvalidBuildFile,
    /// The rules refused the build or stat block.
    Rules(RuleError),
}

impl fmt::Display for RosterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownBuild(id) => write!(formatter, "no hero build has the id {id}"),
            Self::InvalidBuildFile => formatter.write_str("a hero build file is invalid"),
            Self::Rules(error) => write!(formatter, "the rules refused a combatant: {error:?}"),
        }
    }
}

impl std::error::Error for RosterError {}

/// The parts of a fighter progression file a roster reads.
#[derive(Deserialize)]
struct BuildFile {
    id: String,
    starting_choices: Vec<(String, String)>,
}

fn starting_choices(build: &'static str) -> Result<Vec<(String, String)>, RosterError> {
    for text in LEVEL_FIVE_BUILDS {
        let file: BuildFile =
            serde_json::from_str(text).map_err(|_| RosterError::InvalidBuildFile)?;
        if file.id == build {
            return Ok(file.starting_choices);
        }
    }
    Err(RosterError::UnknownBuild(build))
}

/// The rules' combatant for `member` with `id` at `cell`.
pub fn combatant(member: &Member, id: u32, cell: Cell) -> Result<CombatantSpec, RosterError> {
    match *member {
        Member::Hero { name, build, path } => {
            let owned = starting_choices(build)?;
            let choices: Vec<(&str, &str)> = owned
                .iter()
                .map(|(group, value)| (group.as_str(), value.as_str()))
                .collect();
            let level_one = match path {
                HeroPath::Melee => {
                    let character = validate_character(&CreationRules::srd_521(), name, &choices)
                        .map_err(|_| RosterError::Rules(RuleError::InvalidBuild))?;
                    CombatantSpec::melee_hero(&character, id, cell).map_err(RosterError::Rules)?
                }
                HeroPath::Archer => validate_archer(name, &choices)
                    .map_err(RosterError::Rules)?
                    .combatant(id, cell),
            };
            level_one
                .at_fighter_level(HERO_LEVEL)
                .map_err(RosterError::Rules)
        }
        Member::Monster { srd_id, .. } => {
            CombatantSpec::creature(id, srd_id, cell, MONSTER_AMMUNITION)
                .map_err(RosterError::Rules)
        }
    }
}
