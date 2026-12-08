//! A fight staged on a level's floor: the rules map from the floor grid, the roster placed on open
//! squares (heroes at the low-column end, foes at the high-column end) and `begin` with seeded
//! initiative. The host keeps the `Battle`; the page is sent its [`BattleView`].
use std::cmp::Reverse;
use std::fmt;

use df_battlefield::wire::{self, BattleView, CombatantView, GridView};
use df_rules::tactical::{
    Battle, BattleMap, BattleSceneData, Cell, GridData, LayoutData, RuleError, Side, SpawnData,
    begin,
};

use crate::dice::SeededDice;
use crate::floor::FloorGrid;
use crate::roster::{Member, RosterError, combatant};

/// The one layout of a staged battlefield.
const LAYOUT_ID: &str = "battlefield";
/// The first id given to a foe; heroes count up from 1.
const FIRST_FOE_ID: u32 = 100;

/// A fight on one level, as the rules hold it.
#[derive(Debug)]
pub struct StagedBattle {
    battle: Battle,
    names: Vec<(u32, String)>,
    grid: GridView,
}

/// Why a fight could not be staged on a level.
#[derive(Debug, Eq, PartialEq)]
pub enum StageError {
    /// The floor has fewer open squares than the roster has members.
    TooFewOpenSquares { open: usize, needed: usize },
    /// A roster member could not be built.
    Roster(RosterError),
    /// The rules refused the map or the start of the fight.
    Rules(RuleError),
}

impl StageError {
    /// The stable key of this error, for log lines.
    pub fn key(&self) -> &'static str {
        match self {
            Self::TooFewOpenSquares { .. } => "too_few_open_squares",
            Self::Roster(_) => "roster",
            Self::Rules(_) => "rules",
        }
    }
}

impl fmt::Display for StageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooFewOpenSquares { open, needed } => {
                write!(formatter, "{open} open squares for {needed} combatants")
            }
            Self::Roster(error) => write!(formatter, "{error}"),
            Self::Rules(error) => write!(formatter, "the rules refused the fight: {error:?}"),
        }
    }
}

impl std::error::Error for StageError {}

/// Places `roster` on `floor` and begins the fight with dice seeded by `seed`.
pub fn stage(floor: &FloorGrid, roster: &[Member], seed: u64) -> Result<StagedBattle, StageError> {
    let (cols, rows) = floor.dimensions();
    let open = floor.open_squares();
    let heroes = roster
        .iter()
        .filter(|member| member.side() == Side::Heroes)
        .count();
    let shortage = StageError::TooFewOpenSquares {
        open: open.len(),
        needed: roster.len(),
    };
    if open.len() < roster.len() {
        return Err(shortage);
    }
    let middle = rows / 2;
    let mut hero_squares = open.clone();
    hero_squares.sort_by_key(|&(col, row)| (col, row.abs_diff(middle), row));
    let hero_squares = &hero_squares[..heroes];
    let mut foe_squares: Vec<(u16, u16)> = open
        .into_iter()
        .filter(|square| !hero_squares.contains(square))
        .collect();
    foe_squares.sort_by_key(|&(col, row)| (Reverse(col), row.abs_diff(middle), row));
    let (mut hero_ids, mut foe_ids) = (1_u32.., FIRST_FOE_ID..);
    let (mut next_hero, mut next_foe) = (hero_squares.iter(), foe_squares.iter());
    let mut specs = Vec::with_capacity(roster.len());
    let mut names = Vec::with_capacity(roster.len());
    for member in roster {
        let (ids, squares) = match member.side() {
            Side::Heroes => (&mut hero_ids, &mut next_hero),
            Side::Enemies => (&mut foe_ids, &mut next_foe),
        };
        // The id ranges are unbounded and the open squares were counted above.
        let (Some(id), Some(&(col, row))) = (ids.next(), squares.next()) else {
            return Err(shortage);
        };
        specs.push(combatant(member, id, Cell(col, row)).map_err(StageError::Roster)?);
        names.push((id, member.name().to_owned()));
    }
    let spawns = |side: Side| -> Vec<Cell> {
        specs
            .iter()
            .filter(|spec| spec.side == side)
            .map(|spec| spec.cell)
            .collect()
    };
    let blocked = (0..rows)
        .flat_map(|row| (0..cols).map(move |col| (col, row)))
        .filter(|&(col, row)| !floor.is_open(col, row))
        .map(|(col, row)| Cell(col, row))
        .collect();
    let scene = BattleSceneData {
        schema: 2,
        grid: GridData {
            cols,
            rows,
            blocked,
            blocked_steps: vec![],
            step_heights_dm: None,
            rendering_fields: Default::default(),
        },
        layouts: vec![LayoutData {
            id: LAYOUT_ID.to_owned(),
            obstacles: vec![],
            difficult: vec![],
            spawns: SpawnData {
                heroes: spawns(Side::Heroes),
                enemies: spawns(Side::Enemies),
                rendering_fields: Default::default(),
            },
            rendering_fields: Default::default(),
        }],
        rendering_fields: Default::default(),
    };
    let map = BattleMap::from_data(&scene, LAYOUT_ID).map_err(StageError::Rules)?;
    let mut dice = SeededDice::new(seed);
    let resolution = dice
        .settle(|binding, draws| begin(map.clone(), specs.clone(), binding, draws))
        .map_err(StageError::Rules)?;
    Ok(StagedBattle {
        battle: resolution.battle,
        names,
        grid: floor.view(),
    })
}

impl StagedBattle {
    pub fn battle(&self) -> &Battle {
        &self.battle
    }

    /// The fight as the page draws it on `level`.
    pub fn view(&self, level: &str) -> BattleView {
        let name = |id: u32| {
            self.names
                .iter()
                .find(|(known, _)| *known == id)
                .map_or_else(|| id.to_string(), |(_, name)| name.clone())
        };
        let combatants = self
            .battle
            .combatants()
            .iter()
            .map(|combatant| {
                let health = combatant.health();
                let Cell(col, row) = combatant.cell();
                CombatantView {
                    id: combatant.id(),
                    name: name(combatant.id()),
                    side: match combatant.side() {
                        Side::Heroes => wire::Side::Heroes,
                        Side::Enemies => wire::Side::Enemies,
                    },
                    col,
                    row,
                    hit_points: health.hit_points,
                    maximum: health.maximum,
                    conditions: combatant
                        .conditions()
                        .into_iter()
                        .map(str::to_owned)
                        .collect(),
                }
            })
            .collect();
        BattleView {
            level: level.to_owned(),
            grid: self.grid.clone(),
            round: self.battle.round(),
            active: self.battle.active_actor(),
            initiative: self.battle.initiative_order().to_vec(),
            combatants,
        }
    }
}
