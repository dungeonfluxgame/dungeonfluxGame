use df_battlefield::wire::{GridSource, Side};

use crate::battle::{StageError, stage};
use crate::floor::FloorGrid;
use crate::roster::default_roster;

fn flat(cols: u16, rows: u16) -> FloorGrid {
    let side = |squares: u16| f32::from(squares) * crate::limits::SQUARE_M;
    FloorGrid::flat([0.0, 0.0, 0.0], [side(cols), 1.0, side(rows)]).expect("finite bounds")
}

#[test]
fn the_default_roster_is_staged_on_open_squares_heroes_left_and_foes_right() {
    let floor = flat(8, 5);
    let staged = stage(&floor, &default_roster(), 1).expect("the default fight begins");
    let view = staged.view("level");
    assert_eq!(view.grid.source, GridSource::Flat);
    assert_eq!(view.combatants.len(), 5);
    for combatant in &view.combatants {
        assert!(floor.is_open(combatant.col, combatant.row), "{combatant:?}");
        assert!(combatant.hit_points > 0 && combatant.hit_points <= combatant.maximum);
        let expected_side = if combatant.col < 4 {
            Side::Heroes
        } else {
            Side::Enemies
        };
        assert_eq!(combatant.side, expected_side, "{combatant:?}");
    }
    let names: Vec<&str> = view.combatants.iter().map(|c| c.name.as_str()).collect();
    for name in ["Brakka", "Brynn", "Goblin 1", "Goblin 2", "Wolf"] {
        assert!(names.contains(&name), "{names:?}");
    }
    assert_eq!(view.initiative.len(), 5);
    assert!(view.active.is_some_and(|id| view.initiative.contains(&id)));
}

#[test]
fn the_same_seed_stages_the_same_fight() {
    let floor = flat(8, 5);
    let first = stage(&floor, &default_roster(), 7)
        .expect("begins")
        .view("level");
    let second = stage(&floor, &default_roster(), 7)
        .expect("begins")
        .view("level");
    assert_eq!(first, second);
}

#[test]
fn a_floor_with_fewer_open_squares_than_combatants_is_refused() {
    let floor = flat(2, 2);
    let refused = stage(&floor, &default_roster(), 1).map(|_| ());
    assert!(matches!(
        refused,
        Err(StageError::TooFewOpenSquares { open: 4, needed: 5 })
    ));
}
