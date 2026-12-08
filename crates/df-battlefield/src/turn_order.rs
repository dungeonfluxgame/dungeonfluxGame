//! The turn-order tracker (the initiative ladder) the battle page keeps on screen: the active
//! combatant on top, large and lit, the rest in the order they act, the next two marked, a round
//! divider where the order wraps, the downed greyed and the dead with a skull. It is laid out
//! here, free of the page, so it is tested natively; `turn_order_page` draws it.
//!
//! The host sends each combatant's place ([`TurnSlot`], in initiative order); the page only lays
//! it out. Alike foes in a row share a row when the order is long.

use serde::{Deserialize, Serialize};

use crate::wire::{BattleView, CombatantView, Side};

/// One combatant's place in the turn order, as the host sends it.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TurnSlot {
    pub id: String,
    /// Its initiative total (`battle.turn.initiative`), when the rules rolled one.
    pub initiative: Option<i64>,
    /// It has used its Reaction since its last turn began.
    pub reaction_used: bool,
}

/// How many rows the ladder shows before alike foes in a row share one.
pub const GROUP_ABOVE_ROWS: usize = 10;
/// The ladder's rows: the active row's height, a row's height at most and at least, a round
/// divider's height and the height they share, in shares of the screen height (`vh`).
pub const ACTIVE_ROW_VH: f32 = 9.0;
pub const ROW_VH_MOST: f32 = 5.8;
pub const ROW_VH_LEAST: f32 = 3.2;
pub const DIVIDER_VH: f32 = 2.8;
pub const LADDER_VH: f32 = 70.0;
/// How many combatants after the active one are marked "next".
pub const NEXT_MARKED: usize = 2;
/// The condition key of a dead combatant.
const DEAD: &str = "dead";

/// Where a row stands in the order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RowMark {
    Active,
    Next,
    Later,
}

/// One row of the ladder: a combatant, or alike foes acting one after another.
#[derive(Clone, Debug, PartialEq)]
pub struct LadderRow {
    /// Its combatants, by id; the first names the row.
    pub ids: Vec<String>,
    pub name: String,
    pub side: Side,
    pub kind: String,
    pub mark: RowMark,
    /// The row acts in the next round: the order wrapped before it.
    pub next_round: bool,
    /// Every combatant of the row is at 0 hit points, or dead.
    pub down: bool,
    pub dead: bool,
    pub initiative: Option<i64>,
    pub reaction_used: bool,
    /// Its top and height on the ladder, in `vh`.
    pub top_vh: f32,
    pub height_vh: f32,
}

/// The round divider: where the order wraps into the next round, in `vh` from the ladder's top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Divider {
    pub round: u32,
    pub top_vh: f32,
}

/// The ladder for `battle`: its rows from the active combatant on, and the divider before the
/// first row of the next round, when there is one.
pub fn ladder(battle: &BattleView) -> (Vec<LadderRow>, Option<Divider>) {
    let combatants: Vec<&CombatantView> = battle
        .initiative
        .iter()
        .filter_map(|id| {
            battle
                .combatants
                .iter()
                .find(|combatant| &combatant.id == id)
        })
        .collect();
    let start = battle
        .active
        .as_ref()
        .and_then(|active| {
            combatants
                .iter()
                .position(|combatant| &combatant.id == active)
        })
        .unwrap_or(0);
    let mut rows: Vec<LadderRow> = Vec::new();
    let mut next_marked = 0;
    for step in 0..combatants.len() {
        let combatant = combatants[(start + step) % combatants.len()];
        let next_round = battle.active.is_some() && start + step >= combatants.len();
        let dead = combatant
            .conditions
            .iter()
            .any(|condition| condition == DEAD);
        let mark = if step == 0 && battle.active.is_some() {
            RowMark::Active
        } else if !dead && next_marked < NEXT_MARKED {
            next_marked += 1;
            RowMark::Next
        } else {
            RowMark::Later
        };
        let slot = battle
            .turn_order
            .iter()
            .find(|slot| slot.id == combatant.id);
        rows.push(LadderRow {
            ids: vec![combatant.id.clone()],
            name: combatant.name.clone(),
            side: combatant.side,
            kind: combatant.kind.clone(),
            mark,
            next_round,
            down: combatant.hit_points <= 0,
            dead,
            initiative: slot.and_then(|slot| slot.initiative),
            reaction_used: slot.is_some_and(|slot| slot.reaction_used),
            top_vh: 0.0,
            height_vh: 0.0,
        });
    }
    if rows.len() > GROUP_ABOVE_ROWS {
        rows = grouped(rows);
    }
    let divider = place(&mut rows, battle.round);
    (rows, divider)
}

/// Alike foes acting one after another (the same side, kind, mark, round and initiative, none
/// active) share a row.
fn grouped(rows: Vec<LadderRow>) -> Vec<LadderRow> {
    let mut kept: Vec<LadderRow> = Vec::new();
    for row in rows {
        if let Some(last) = kept.last_mut()
            && row.side == Side::Enemies
            && last.side == row.side
            && last.kind == row.kind
            && last.mark == RowMark::Later
            && row.mark == RowMark::Later
            && last.next_round == row.next_round
            && last.initiative == row.initiative
        {
            last.ids.extend(row.ids);
            last.down &= row.down;
            last.dead &= row.dead;
            last.reaction_used |= row.reaction_used;
            continue;
        }
        kept.push(row);
    }
    kept
}

/// Gives each row its place, the active one taller, the rest sharing the ladder's height; returns
/// the round divider before the first row of the next round.
fn place(rows: &mut [LadderRow], round: u32) -> Option<Divider> {
    let wraps = rows.iter().any(|row| row.next_round);
    let others = rows.len().saturating_sub(1).max(1) as f32;
    let room_vh = LADDER_VH - ACTIVE_ROW_VH - if wraps { DIVIDER_VH } else { 0.0 };
    let row_vh = (room_vh / others).clamp(ROW_VH_LEAST, ROW_VH_MOST);
    let mut top_vh = 0.0;
    let mut divider = None;
    for row in rows.iter_mut() {
        if row.next_round && divider.is_none() {
            divider = Some(Divider {
                round: round + 1,
                top_vh,
            });
            top_vh += DIVIDER_VH;
        }
        row.height_vh = if row.mark == RowMark::Active {
            ACTIVE_ROW_VH
        } else {
            row_vh
        };
        row.top_vh = top_vh;
        top_vh += row.height_vh;
    }
    divider
}

/// `name` without the number the host adds when several share it (`Goblin 2` is `Goblin`), for a
/// row of several.
pub fn shared_name(name: &str) -> &str {
    match name.rsplit_once(' ') {
        Some((base, number))
            if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) =>
        {
            base
        }
        _ => name,
    }
}
