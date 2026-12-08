use crate::turn_order::{
    ACTIVE_ROW_VH, GROUP_ABOVE_ROWS, LADDER_VH, RowMark, TurnSlot, ladder, shared_name,
};
use crate::wire::{
    BattleView, CombatantView, CreatureSize, GridSource, GridView, ReloadView, Side,
};

fn combatant(id: &str, side: Side, kind: &str) -> CombatantView {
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
    }
}

fn battle(combatants: Vec<CombatantView>, active: Option<&str>) -> BattleView {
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
            RowMark::Later,
            RowMark::Next,
            RowMark::Next
        ]
    );
    assert!(rows[1].dead && rows[1].down);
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
