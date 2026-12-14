use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::pause::{PauseFigure, Standing, StateChip};
use crate::turn_order::{
    ACTIVE_ROW_VH, GLYPH_RECIPE, GLYPHS_SHOWN, GROUP_ABOVE_ROWS, GlyphChange, GlyphKind,
    GlyphPicture, GlyphTable, LADDER_VH, RowMark, TurnSlot, glyph_log, ladder, shared_name,
};
use crate::wire::{
    BattleView, CombatantView, CreatureSize, GridSource, GridView, ReloadView, Side, VfxPhase,
};

pub(crate) fn combatant(id: &str, side: Side, kind: &str) -> CombatantView {
    CombatantView {
        id: id.to_owned(),
        name: id.to_owned(),
        side,
        kind: kind.to_owned(),
        size: CreatureSize::Medium,
        col: 0,
        row: 0,
        hit_points: 7,
        maximum: 7,
        temporary: 0,
        conditions: Vec::new(),
        death_saves: None,
        visual: None,
    }
}

pub(crate) fn battle(combatants: Vec<CombatantView>, active: Option<&str>) -> BattleView {
    BattleView {
        level: "level".to_owned(),
        grid: GridView {
            cols: 1,
            rows: 1,
            square_m: 1.524,
            origin_m: [0.0; 3],
            heights: vec![Some(0.0)],
            walls: Vec::new(),
            source: GridSource::Flat,
            drape_cm: Vec::new(),
        },
        round: 2,
        active: active.map(str::to_owned),
        initiative: combatants.iter().map(|c| c.id.clone()).collect(),
        turn_order: combatants
            .iter()
            .enumerate()
            .map(|(index, c)| TurnSlot {
                id: c.id.clone(),
                initiative: Some(20 - index as i64),
                reaction_used: c.id == "c",
            })
            .collect(),
        combatants,
        phase: "running".to_owned(),
        winner: None,
        reason: None,
        feed: Vec::new(),
        reload: ReloadView::default(),
        script_error: None,
        unreadable: Vec::new(),
        paused: false,
        tick_ms: 1200,
        scene: None,
        data_failures: Vec::new(),
        music: None,
        opening: None,
        waiting_on: None,
        dice_rolls: Vec::new(),
        narration: None,
        gauntlet: None,
        visibility: None,
    }
}

fn four() -> Vec<CombatantView> {
    vec![
        combatant("a", Side::Heroes, "fighter"),
        combatant("b", Side::Enemies, "goblin"),
        combatant("c", Side::Heroes, "rogue"),
        combatant("d", Side::Enemies, "wolf"),
    ]
}

#[test]
fn the_active_combatant_leads_and_the_order_wraps_into_the_next_round() {
    let (rows, divider) = ladder(&battle(four(), Some("c")));
    let ids: Vec<&str> = rows.iter().map(|row| row.ids[0].as_str()).collect();
    assert_eq!(ids, ["c", "d", "a", "b"]);
    assert_eq!(rows[0].mark, RowMark::Active);
    assert_eq!(rows[0].height_vh, ACTIVE_ROW_VH);
    let wrapped: Vec<bool> = rows.iter().map(|row| row.next_round).collect();
    assert_eq!(wrapped, [false, false, true, true]);
    let divider = divider.expect("a divider");
    assert_eq!(divider.round, 3);
    assert!(divider.top_vh < rows[2].top_vh);
}

#[test]
fn the_next_two_living_combatants_are_marked_next() {
    let mut combatants = four();
    combatants[3].conditions = vec!["dead".to_owned()];
    combatants[3].hit_points = 0;
    let (rows, _) = ladder(&battle(combatants, Some("c")));
    let marks: Vec<RowMark> = rows.iter().map(|row| row.mark).collect();
    assert_eq!(
        marks,
        [
            RowMark::Active,
            RowMark::Next,
            RowMark::Next,
            RowMark::Later
        ]
    );
    assert!(rows[3].dead && rows[3].down);
}

#[test]
fn initiative_and_used_reactions_come_from_the_turn_order() {
    let (rows, _) = ladder(&battle(four(), Some("a")));
    assert_eq!(rows[0].initiative, Some(20));
    assert!(rows.iter().any(|row| row.ids == ["c"] && row.reaction_used));
}

#[test]
fn alike_foes_in_a_row_share_one_when_the_order_is_long() {
    let mut combatants = vec![combatant("hero", Side::Heroes, "fighter")];
    combatants.extend(
        (1..=GROUP_ABOVE_ROWS + 4)
            .map(|n| combatant(&format!("goblin_{n}"), Side::Enemies, "goblin")),
    );
    let mut view = battle(combatants, Some("hero"));
    for slot in &mut view.turn_order {
        slot.initiative = Some(12);
    }
    let (rows, _) = ladder(&view);
    assert!(rows.len() <= GROUP_ABOVE_ROWS);
    assert_eq!(
        rows.iter().map(|row| row.ids.len()).sum::<usize>(),
        GROUP_ABOVE_ROWS + 5
    );
    let last = rows.last().expect("a row");
    assert!(last.top_vh + last.height_vh <= LADDER_VH + 0.01);
}

#[test]
fn twenty_combatants_fit_the_ladder() {
    let combatants: Vec<CombatantView> = (0..20)
        .map(|n| {
            combatant(
                &format!("c{n}"),
                if n % 2 == 0 {
                    Side::Heroes
                } else {
                    Side::Enemies
                },
                &format!("kind{n}"),
            )
        })
        .collect();
    let (rows, _) = ladder(&battle(combatants, Some("c0")));
    assert_eq!(rows.len(), 20);
    assert!(rows.iter().all(|row| row.height_vh >= 3.0));
}

#[test]
fn tv_rows_fill_the_rail_after_fallen_foes_leave_and_reinforcements_arrive() {
    use crate::turn_order::{DIVIDER_VH, tv_ladder};
    for count in [15, 20, 25] {
        for active in [None, Some("c0"), Some("c7")] {
            let mut actors: Vec<_> = (0..25)
                .map(|n| combatant(&format!("c{n}"), Side::Heroes, "fighter"))
                .collect();
            for actor in &mut actors[count..] {
                actor.hit_points = 0;
                actor.conditions.push("dead".to_owned());
            }
            // A downed hero still takes a turn for death saves.
            actors[3].hit_points = 0;
            let (rows, divider) = tv_ladder(&battle(actors, active));
            assert_eq!(rows.len(), count);
            assert!(rows.iter().all(|row| !row.dead));
            assert!(rows.iter().any(|row| row.ids == ["c3"] && row.down));
            assert_eq!(divider.is_some(), active == Some("c7"));
            let mut bottom = 0.;
            for row in rows {
                if divider.is_some_and(|d| (d.top_vh - bottom).abs() < 0.001) {
                    bottom += DIVIDER_VH;
                }
                assert!((row.top_vh - bottom).abs() < 0.001);
                bottom += row.height_vh;
            }
            assert!(
                (85.9..=86.1).contains(&bottom),
                "{count} rows ended at {bottom}vh"
            );
        }
    }
}

#[test]
fn before_the_first_turn_nothing_is_active_and_nothing_wraps() {
    let (rows, divider) = ladder(&battle(four(), None));
    assert!(
        rows.iter()
            .all(|row| row.mark != RowMark::Active && !row.next_round)
    );
    assert_eq!(divider, None);
}

#[test]
fn a_shared_name_drops_its_number() {
    assert_eq!(shared_name("Goblin 2"), "Goblin");
    assert_eq!(shared_name("Brannoch"), "Brannoch");
    assert_eq!(shared_name("Room 2B"), "Room 2B");
}

fn glyphs() -> GlyphTable {
    GlyphTable::built_in().expect("the status glyphs' manifest parses")
}

fn states(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

/// The repository's `assets/battle` directory.
fn battle_assets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle")
}

/// The keys of the `M.<table> = { ... }` table of `assets/battle/data/conditions.lua`: its lines
/// indented four spaces that name a key.
fn conditions_data_keys(table: &str) -> Vec<String> {
    let source = std::fs::read_to_string(battle_assets().join("data/conditions.lua"))
        .expect("the conditions data");
    let opening = format!("M.{table} = {{");
    let body = source
        .split_once(&opening)
        .and_then(|(_, rest)| rest.split_once("\n}"))
        .map(|(body, _)| body)
        .expect("the table");
    body.lines()
        .filter_map(|line| line.strip_prefix("    "))
        .filter_map(|line| line.split_once(" = "))
        .map(|(key, _)| key)
        .filter(|key| key.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
        .map(str::to_owned)
        .collect()
}

/// The ids the rules' Lua puts on a combatant by name: `conditions.add(ctx, <who>, "<id>"`.
fn added_condition_ids(directory: &Path, found: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(directory).expect("the rules directory") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            added_condition_ids(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "lua") {
            let source = std::fs::read_to_string(&path).expect("a rules file");
            for (at, call) in source.match_indices("conditions.add(ctx, ") {
                let after = &source[at + call.len()..];
                let Some((_, rest)) = after.split_once(',') else {
                    continue;
                };
                let Some(quoted) = rest.trim_start().strip_prefix('"') else {
                    continue;
                };
                if let Some((id, _)) = quoted.split_once('"') {
                    found.insert(id.to_owned());
                }
            }
        }
    }
}

#[test]
fn every_rules_condition_and_status_has_its_own_glyph() {
    let table = glyphs();
    assert_eq!(table.view_box, 24);
    let conditions = conditions_data_keys("conditions");
    assert_eq!(
        conditions.len(),
        15,
        "the 15 SRD conditions: {conditions:?}"
    );
    let statuses: Vec<String> = conditions_data_keys("statuses")
        .into_iter()
        .filter(|key| key != "dead")
        .collect();
    assert!(statuses.len() > 20, "the statuses: {statuses:?}");
    for id in conditions
        .iter()
        .chain(&statuses)
        .map(String::as_str)
        .chain([
            "bloodied",
            "raging",
            "hasted",
            "hex",
            "bardic_inspiration",
            "invisible",
        ])
    {
        let row = table.row(&states(&[id]));
        let glyph = &row.shown[0];
        assert!(
            matches!(&glyph.picture, GlyphPicture::Path(path) if !path.is_empty()),
            "{id} has a drawn glyph"
        );
    }
    let ids: BTreeSet<&str> = table.glyphs.iter().map(|glyph| glyph.id.as_str()).collect();
    assert_eq!(ids.len(), table.glyphs.len(), "each state has one glyph");
}

#[test]
fn every_state_the_rules_add_shows_a_glyph_or_a_named_initial() {
    let table = glyphs();
    let mut added = BTreeSet::new();
    added_condition_ids(&battle_assets().join("rules"), &mut added);
    assert!(added.len() > 30, "the rules' added states: {added:?}");
    for id in &added {
        let row = table.row(&states(&[id]));
        assert_eq!(row.shown.len(), 1, "{id} shows");
        let glyph = &row.shown[0];
        match &glyph.picture {
            GlyphPicture::Path(path) => assert!(!path.is_empty(), "{id}"),
            GlyphPicture::Initial(initial) => assert!(initial.is_ascii_uppercase(), "{id}"),
        }
    }
    let fallback = table.row(&states(&["pass_without_trace"]));
    assert_eq!(fallback.shown[0].picture, GlyphPicture::Initial('P'));
    assert_eq!(fallback.shown[0].label, "Pass without trace");
    assert_eq!(fallback.shown[0].kind, GlyphKind::Neutral);
}

#[test]
fn a_glyph_label_is_a_plain_name_never_a_raw_id() {
    let table = glyphs();
    let mut ids: Vec<String> = table.glyphs.iter().map(|glyph| glyph.id.clone()).collect();
    ids.extend(states(&["summoned", "pass_without_trace", "x"]));
    for id in &ids {
        let label = &table.row(std::slice::from_ref(id)).shown[0].label;
        assert_ne!(label, id);
        assert!(!label.contains('_'), "{id}: {label}");
        assert!(
            label.starts_with(|c: char| c.is_ascii_uppercase()),
            "{id}: {label}"
        );
    }
    let label = |id: &str| table.row(&states(&[id])).shown[0].label.clone();
    assert_eq!(label("hunters_mark"), "Hunter's Mark");
    assert_eq!(label("knocked_out"), "Knocked out");
}

#[test]
fn glyphs_run_most_severe_first_as_the_pause_chips_do() {
    let table = glyphs();
    let conditions = conditions_data_keys("conditions");
    let rank = |id: &str| {
        table
            .glyphs
            .iter()
            .position(|glyph| glyph.id == id)
            .expect("a glyph")
    };
    let figure = |conditions: Vec<String>| PauseFigure {
        id: "a".to_owned(),
        name: "A".to_owned(),
        kind: "fighter".to_owned(),
        size: CreatureSize::Medium,
        side: Side::Heroes,
        hit_points: 7,
        maximum: 7,
        temporary: 0,
        conditions,
        death_saves: None,
        standing: Standing::Up,
        portrait_url: None,
    };
    for first in &conditions {
        for second in &conditions {
            if rank(first) < rank(second) {
                let chip = figure(vec![second.clone(), first.clone()]).state_chip();
                assert_eq!(chip, Some(StateChip::Condition(first.clone())));
            }
        }
        // Every SRD condition is more severe than any other state, as on the pause screen.
        assert_eq!(
            figure(states(&["blessed", first])).state_chip(),
            Some(StateChip::Condition(first.clone()))
        );
        let shown = table
            .row(&states(&["blessed", "not_in_the_manifest", first]))
            .shown;
        let order: Vec<&str> = shown.iter().map(|glyph| glyph.id.as_str()).collect();
        assert_eq!(order, [first.as_str(), "blessed", "not_in_the_manifest"]);
    }
}

#[test]
fn a_row_shows_four_glyphs_and_counts_the_rest() {
    let table = glyphs();
    let row = table.row(&states(&[
        "blessed",
        "prone",
        "concentrating",
        "poisoned",
        "stunned",
        "hidden",
        "prone",
    ]));
    let shown: Vec<&str> = row.shown.iter().map(|glyph| glyph.id.as_str()).collect();
    assert_eq!(shown.len(), GLYPHS_SHOWN);
    assert_eq!(shown, ["stunned", "poisoned", "prone", "blessed"]);
    assert_eq!(row.more, ["Concentrating", "Hidden"]);
    let kinds: Vec<GlyphKind> = row.shown.iter().map(|glyph| glyph.kind).collect();
    assert_eq!(
        kinds,
        [
            GlyphKind::Harmful,
            GlyphKind::Harmful,
            GlyphKind::Harmful,
            GlyphKind::Helpful
        ]
    );
    assert!(table.row(&states(&["prone"])).more.is_empty());
    assert_eq!(table.row(&[]), Default::default());
}

#[test]
fn a_row_carries_its_states_and_a_dead_row_none() {
    let mut combatants = four();
    combatants[0].conditions = states(&["blessed", "prone"]);
    combatants[1].conditions = states(&["dead", "prone"]);
    combatants[1].hit_points = 0;
    let (rows, _) = ladder(&battle(combatants, Some("a")));
    assert_eq!(rows[0].states, ["blessed", "prone"]);
    assert!(rows[3].dead && rows[3].states.is_empty());
    assert!(rows[2].states.is_empty());
}

#[test]
fn alike_foes_sharing_a_row_show_every_state_among_them_once() {
    let mut combatants = vec![combatant("hero", Side::Heroes, "fighter")];
    combatants.extend(
        (1..=GROUP_ABOVE_ROWS + 2)
            .map(|n| combatant(&format!("goblin_{n}"), Side::Enemies, "goblin")),
    );
    let last = combatants.len() - 1;
    combatants[last].conditions = states(&["frightened", "prone"]);
    combatants[last - 1].conditions = states(&["prone"]);
    let mut view = battle(combatants, Some("hero"));
    for slot in &mut view.turn_order {
        slot.initiative = Some(12);
    }
    let (rows, _) = ladder(&view);
    let shared = rows.last().expect("a row");
    assert!(shared.ids.len() > 1);
    assert_eq!(shared.states, ["prone", "frightened"]);
}

#[test]
fn a_glyph_change_logs_the_actor_and_its_states() {
    let entries = glyph_log(
        &[
            GlyphChange {
                actor: "goblin_2".to_owned(),
                states: states(&["poisoned", "prone"]),
            },
            GlyphChange {
                actor: "hero".to_owned(),
                states: Vec::new(),
            },
        ],
        1250.0,
    );
    let parts: Vec<&str> = entries.iter().map(|entry| entry.part.as_str()).collect();
    assert_eq!(parts, ["goblin_2:poisoned,prone", "hero:none"]);
    assert!(entries.iter().all(|entry| entry.recipe == GLYPH_RECIPE
        && entry.recipe == "feel:status_glyphs"
        && entry.phase == VfxPhase::Start
        && entry.at_ms == 1250.0));
}
