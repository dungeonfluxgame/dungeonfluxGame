use crate::motion::{HOP_M, LUNGE_MS, Lunge, STEP_MS, Walk, heading_between, space_centre};
use crate::wire::{CreatureSize, GridSource, GridView};

fn grid() -> GridView {
    let mut heights = vec![Some(0.0); 16];
    heights[5] = Some(0.6);
    GridView {
        cols: 4,
        rows: 4,
        square_m: 1.5,
        origin_m: [0.0, 0.0, 0.0],
        heights,
        walls: Vec::new(),
        source: GridSource::Voxels,
        drape_cm: Vec::new(),
    }
}

#[test]
fn a_space_centre_stands_on_its_floor_and_covers_its_size() {
    let grid = grid();
    assert_eq!(
        space_centre(&grid, 0, 0, CreatureSize::Medium),
        [0.75, 0.0, 0.75]
    );
    assert_eq!(
        space_centre(&grid, 1, 1, CreatureSize::Small),
        [2.25, 0.6, 2.25]
    );
    assert_eq!(
        space_centre(&grid, 0, 0, CreatureSize::Large),
        [1.5, 0.6, 1.5],
        "a Large creature covers 2x2 and stands on the highest floor"
    );
}

#[test]
fn a_walk_goes_square_by_square_at_its_pace() {
    let walk = Walk::along([0.0, 0.0, 0.0], &[[1.0, 0.0, 0.0], [1.0, 0.6, 1.0]], 1000.0);
    assert_eq!(walk.at(1000.0), [0.0, 0.0, 0.0]);
    let halfway = walk.at(1000.0 + STEP_MS * 0.5);
    assert_eq!([halfway[0], halfway[2]], [0.5, 0.0]);
    assert!(
        (halfway[1] - HOP_M).abs() < 1e-5,
        "it hops at the middle of each step: {halfway:?}"
    );
    let up = walk.at(1000.0 + STEP_MS * 1.5);
    assert!(
        (up[1] - 0.3 - HOP_M).abs() < 1e-5,
        "it follows the floor up: {up:?}"
    );
    assert!(walk.moving(1000.0 + STEP_MS * 1.9));
    assert!(!walk.moving(1000.0 + STEP_MS * 2.0));
    assert_eq!(walk.at(9999.0), [1.0, 0.6, 1.0]);
    let east = walk.heading(1000.0).expect("walking east");
    assert!((east - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    assert_eq!(
        walk.heading(9999.0),
        Some(0.0),
        "the last leg went toward +Z"
    );
    assert_eq!(Walk::still([1.0, 0.0, 1.0]).heading(0.0), None);
}

#[test]
fn a_lunge_reaches_out_and_comes_back() {
    let lunge = Lunge {
        heading: heading_between([0.0, 0.0, 0.0], [0.0, 0.0, 3.0]).expect("toward +Z"),
        started_ms: 0.0,
    };
    assert_eq!(lunge.offset(-1.0), [0.0; 3]);
    let middle = lunge.offset(LUNGE_MS * 0.5);
    assert!(middle[2] > 0.3 && middle[0].abs() < 1e-5, "{middle:?}");
    assert_eq!(lunge.offset(LUNGE_MS), [0.0; 3]);
    assert!(lunge.active(10.0) && !lunge.active(LUNGE_MS));
}

fn line(kind: &str, actor: &str, path: Vec<[u16; 2]>) -> crate::wire::FeedLine {
    crate::wire::FeedLine {
        seq: 1,
        kind: kind.to_owned(),
        text: String::new(),
        actor: Some(actor.to_owned()),
        target: None,
        path,
        shots: Vec::new(),
        area: None,
        cue: None,
    }
}

#[test]
fn an_attack_before_a_move_in_the_same_read_is_acted_out_first() {
    use crate::motion::{attacks_before_moving, moves_after};
    let lines = [
        line("attack_roll", "wren", Vec::new()),
        line("move", "wren", vec![[1, 2]]),
        line("move", "goblin", vec![[3, 2]]),
        line("attack_roll", "goblin", Vec::new()),
    ];
    let lines: Vec<&crate::wire::FeedLine> = lines.iter().collect();
    assert!(attacks_before_moving(&lines, "wren", "attack_roll"));
    assert!(
        !attacks_before_moving(&lines, "goblin", "attack_roll"),
        "it moved, then attacked"
    );
    assert!(!attacks_before_moving(&lines, "kaelen", "attack_roll"));
    assert!(moves_after(&lines, 0, "wren"));
    assert!(!moves_after(&lines, 1, "wren"));
    assert!(moves_after(&lines, 0, "goblin"));
    assert!(!moves_after(&lines, 3, "goblin"));
}
