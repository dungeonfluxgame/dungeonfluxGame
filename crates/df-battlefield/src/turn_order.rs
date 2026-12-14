//! The turn-order tracker (the initiative ladder) the battle page keeps on screen: the active
//! combatant on top, large and lit, the rest in the order they act, the next two marked, a round
//! divider where the order wraps, the downed greyed and the dead with a skull. It is laid out
//! here, free of the page, so it is tested natively; `turn_order_page` draws it.
//!
//! The host sends each combatant's place ([`TurnSlot`], in initiative order); the page only lays
//! it out. Alike foes in a row share a row when the order is long.
//!
//! Each row also shows its combatant's conditions and effects as small glyphs, most severe first
//! (the pause chip's order), a few of them and "+N" for the rest. The glyphs are data, the
//! manifest `assets/battle/ui/status-glyphs.json` ([`GlyphTable`]), built into the page; a state
//! the manifest has no glyph for shows a dot and its initial.

use serde::{Deserialize, Serialize};

use crate::wire::{BattleView, CombatantView, Side, VfxLogEntry, VfxPhase};

/// One combatant's place in the turn order, as the host sends it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
/// The ladder's rows: the active row's height, a row's maximum height, a round
/// divider's height and the height they share, in shares of the screen height (`vh`).
pub const ACTIVE_ROW_VH: f32 = 9.0;
pub const ROW_VH_MOST: f32 = 7.0;
pub const DIVIDER_VH: f32 = 2.8;
/// The heading takes another 4vh. Together they occupy 90% of the TV.
pub const LADDER_VH: f32 = 86.0;
/// How many combatants after the active one are marked "next".
pub const NEXT_MARKED: usize = 2;
/// The condition key of a dead combatant.
const DEAD: &str = "dead";
/// How many status glyphs a row shows before "+N" counts the rest.
pub const GLYPHS_SHOWN: usize = 4;
/// The status glyphs' manifest, built into the page so the ladder needs no fetch to draw them.
const STATUS_GLYPHS: &str = include_str!("../../../assets/battle/ui/status-glyphs.json");
/// The log recipe of a row's glyph change.
pub const GLYPH_RECIPE: &str = "feel:status_glyphs";

/// Where a row stands in the order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowMark {
    Active,
    Next,
    Later,
}

/// One row of the ladder: a combatant, or alike foes acting one after another.
#[derive(Debug, Clone, PartialEq)]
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
    /// Its combatants' conditions and effects by the rules' id, each once, in the order first
    /// listed; none for a dead combatant (the row says it).
    pub states: Vec<String>,
    /// Its top and height on the ladder, in `vh`.
    pub top_vh: f32,
    pub height_vh: f32,
}

/// The round divider: where the order wraps into the next round, in `vh` from the ladder's top.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Divider {
    pub round: u32,
    pub top_vh: f32,
}

/// The ladder for `battle`: its rows from the active combatant on, and the divider before the
/// first row of the next round, when there is one.
pub fn ladder(battle: &BattleView) -> (Vec<LadderRow>, Option<Divider>) {
    layout(battle, true)
}

/// The TV shows only combatants who can still take a turn. Exclude dead
/// figures before grouping and allocating height. Keep those making saves.
pub fn tv_ladder(battle: &BattleView) -> (Vec<LadderRow>, Option<Divider>) {
    layout(battle, false)
}

fn layout(battle: &BattleView, include_dead: bool) -> (Vec<LadderRow>, Option<Divider>) {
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
        if dead && !include_dead {
            continue;
        }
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
            states: if dead {
                Vec::new()
            } else {
                combatant.conditions.clone()
            },
            top_vh: 0.0,
            height_vh: 0.0,
        });
    }
    // Fallen combatants stay available for inspection, below all upcoming turns.
    rows.sort_by_key(|row| row.dead);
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
            for state in row.states {
                if !last.states.contains(&state) {
                    last.states.push(state);
                }
            }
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
    let active = rows.iter().any(|row| row.mark == RowMark::Active);
    let others = rows.len().saturating_sub(usize::from(active)).max(1) as f32;
    let room_vh =
        LADDER_VH - if active { ACTIVE_ROW_VH } else { 0.0 } - if wraps { DIVIDER_VH } else { 0.0 };
    let row_vh = (room_vh / others).min(ROW_VH_MOST);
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

/// How a state bears on its combatant, for its glyph's tint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlyphKind {
    Harmful,
    Helpful,
    Neutral,
}

impl GlyphKind {
    /// Its class on the page.
    pub fn key(self) -> &'static str {
        match self {
            Self::Harmful => "harmful",
            Self::Helpful => "helpful",
            Self::Neutral => "neutral",
        }
    }
}

/// One state's glyph in the manifest.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusGlyph {
    /// The rules' condition or status id (`poisoned`, `hunters_mark`).
    pub id: String,
    /// Its plain name, as the feed words it (`Hunter's Mark`).
    pub label: String,
    pub kind: GlyphKind,
    /// SVG path data in a `view_box` square, drawn as a round-capped line.
    pub path: String,
}

/// The status glyphs' manifest: one glyph per state, most severe first.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlyphTable {
    pub version: u32,
    /// The side of the square the paths are drawn in.
    pub view_box: u32,
    pub glyphs: Vec<StatusGlyph>,
}

/// What a glyph draws: its path, or for a state the manifest lacks, its initial by a dot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlyphPicture {
    Path(String),
    Initial(char),
}

/// A glyph a row shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownGlyph {
    pub id: String,
    /// Its plain name, never the raw id.
    pub label: String,
    pub kind: GlyphKind,
    pub picture: GlyphPicture,
}

/// The glyphs a row shows, and the states past them that "+N" counts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RowGlyphs {
    pub shown: Vec<ShownGlyph>,
    /// The plain names of the states not shown, most severe first.
    pub more: Vec<String>,
}

impl GlyphTable {
    /// The manifest built into the page.
    pub fn built_in() -> Result<Self, serde_json::Error> {
        serde_json::from_str(STATUS_GLYPHS)
    }

    /// The glyphs of a row with `states`: most severe first (the manifest's order, states it
    /// lacks after the rest, by id), [`GLYPHS_SHOWN`] of them.
    pub fn row(&self, states: &[String]) -> RowGlyphs {
        let mut ordered: Vec<(usize, &String)> = states
            .iter()
            .map(|state| {
                let rank = self
                    .glyphs
                    .iter()
                    .position(|glyph| &glyph.id == state)
                    .unwrap_or(self.glyphs.len());
                (rank, state)
            })
            .collect();
        ordered.sort();
        ordered.dedup();
        let mut glyphs = ordered.into_iter().map(|(_, state)| self.glyph(state));
        let shown = glyphs.by_ref().take(GLYPHS_SHOWN).collect();
        let more = glyphs.map(|glyph| glyph.label).collect();
        RowGlyphs { shown, more }
    }

    /// The glyph of `state`: the manifest's, or its initial by a dot.
    fn glyph(&self, state: &str) -> ShownGlyph {
        match self.glyphs.iter().find(|glyph| glyph.id == state) {
            Some(glyph) => ShownGlyph {
                id: glyph.id.clone(),
                label: glyph.label.clone(),
                kind: glyph.kind,
                picture: GlyphPicture::Path(glyph.path.clone()),
            },
            None => ShownGlyph {
                id: state.to_owned(),
                label: plain_name(state),
                kind: GlyphKind::Neutral,
                picture: GlyphPicture::Initial(
                    state
                        .chars()
                        .find(char::is_ascii_alphanumeric)
                        .map_or('?', |first| first.to_ascii_uppercase()),
                ),
            },
        }
    }
}

/// A rules id as plain words, first letter upper case (`pass_without_trace` is "Pass without
/// trace").
fn plain_name(id: &str) -> String {
    let words = id.replace('_', " ");
    let mut letters = words.trim().chars();
    letters.next().map_or_else(
        || "Unnamed state".to_owned(),
        |first| first.to_uppercase().chain(letters).collect(),
    )
}

/// A row whose glyphs changed: its first combatant and the states it shows now, most severe
/// first (those past "+N" included).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlyphChange {
    pub actor: String,
    pub states: Vec<String>,
}

/// The log lines of `changes` at `at_ms` (the page's clock), one `feel:status_glyphs` line each,
/// part `<actor>:<state>,<state>` (`<actor>:none` once it has none).
pub fn glyph_log(changes: &[GlyphChange], at_ms: f64) -> Vec<VfxLogEntry> {
    changes
        .iter()
        .map(|change| {
            let states = if change.states.is_empty() {
                "none".to_owned()
            } else {
                change.states.join(",")
            };
            VfxLogEntry {
                seq: 0,
                recipe: GLYPH_RECIPE.to_owned(),
                part: format!("{}:{states}", change.actor),
                phase: VfxPhase::Start,
                at_ms,
                duration_ms: 0.0,
                hit: None,
                play_ms: None,
            }
        })
        .collect()
}
