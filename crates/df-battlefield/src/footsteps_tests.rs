use crate::figures::Pose;
use crate::footsteps::{
    FOOT_ASIDE_M, FOOTSTEPS_RECIPE, Footsteps, MOST_PUFFS, Puff, RUN_STEP_M, WALK_STEP_M, Walker,
};
use crate::wire::{CreatureSize, GridSource, GridView, VfxLogEntry};

/// A frame every this many milliseconds: the page's 30 frames a second.
const FRAME_MS: f64 = 1000.0 / 30.0;

fn walker(id: &str, base: [f32; 3]) -> Walker<'_> {
    Walker {
        id,
        base,
        size: CreatureSize::Medium,
        pose: Pose::Standing,
        measured_since: None,
    }
}

#[test]
fn measured_run_counts_only_the_reported_landings() {
    let mut steps = Footsteps::default();
    for i in 0..=8 {
        let mut w = walker("runner", [0., 0.13, i as f32 * 0.3]);
        w.measured_since = Some(0.);
        let ms = f64::from(i) * FRAME_MS;
        assert!(steps.follow(&[w], ms).is_empty());
        if [1, 4, 7].contains(&i) {
            steps.plant(&w, 0., true, ms);
        }
    }
    assert_eq!(steps.puffs().count(), 3);
    let log = steps.follow(&[walker("runner", [0., 0.13, 2.4])], 9. * FRAME_MS);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].recipe, FOOTSTEPS_RECIPE);
    assert!(log[0].part.contains("/steps:3/"));
    steps.clear();
    assert_eq!(steps.puffs().count(), 0);
}

/// Walks `id` along +X from x 0 at `speed_mps` for `metres`, a frame at a time, then stands a
/// frame; returns the log and every puff made, in order.
fn walk(
    steps: &mut Footsteps,
    id: &str,
    speed_mps: f32,
    metres: f32,
    y: f32,
) -> (Vec<VfxLogEntry>, Vec<Puff>) {
    let mut log = Vec::new();
    let mut made = Vec::new();
    let mut now = 0.0;
    let mut x = 0.0;
    let mut follow = |steps: &mut Footsteps, x: f32, now: f64| {
        log.extend(steps.follow(&[walker(id, [x, y, 0.0])], now));
        made.extend(steps.puffs().filter(|puff| puff.born_ms == now).copied());
    };
    loop {
        follow(steps, x, now);
        if x >= metres {
            break;
        }
        now += FRAME_MS;
        x = (x + speed_mps * (FRAME_MS / 1000.0) as f32).min(metres);
    }
    follow(steps, x, now + FRAME_MS);
    (log, made)
}

#[test]
fn a_walk_falls_a_foot_every_step_alternating_to_each_side() {
    let mut steps = Footsteps::default();
    let (log, puffs) = walk(&mut steps, "hero", 1.4, 7.0, 0.0);
    // Half a step in, then one every step.
    assert_eq!(puffs.len(), 10, "{puffs:?}");
    for pair in puffs.windows(2) {
        let along = pair[1].at[0] - pair[0].at[0];
        assert!((along - WALK_STEP_M).abs() < 0.06, "{along}");
        assert!(
            (pair[0].at[2] + pair[1].at[2]).abs() < 1e-4,
            "alternating sides: {pair:?}"
        );
        assert!((pair[0].at[2].abs() - FOOT_ASIDE_M).abs() < 1e-4);
    }
    assert_eq!(log.len(), 1, "one line per walk: {log:?}");
    assert_eq!(log[0].recipe, FOOTSTEPS_RECIPE);
    assert!(
        log[0].part.starts_with("walker:hero/steps:10/"),
        "{}",
        log[0].part
    );

    let mut running = Footsteps::default();
    let (_, puffs) = walk(&mut running, "hero", 5.0, 7.0, 0.0);
    let along = puffs[1].at[0] - puffs[0].at[0];
    assert!((along - RUN_STEP_M).abs() < 0.2, "a run's stride: {along}");
    assert!(puffs[0].scale > 1.0, "a run kicks bigger puffs");
}

#[test]
fn the_puffs_alive_are_capped() {
    let mut steps = Footsteps::default();
    let ids: Vec<String> = (0..12).map(|index| format!("goblin_{index}")).collect();
    let mut now = 0.0;
    for frame in 0..60 {
        let walkers: Vec<Walker<'_>> = ids
            .iter()
            .enumerate()
            .map(|(index, id)| walker(id, [frame as f32 * 0.2, 0.0, index as f32 * 2.0]))
            .collect();
        steps.follow(&walkers, now);
        assert!(steps.puffs().count() <= MOST_PUFFS);
        now += FRAME_MS;
    }
    assert_eq!(steps.puffs().count(), MOST_PUFFS, "a crowd fills the pool");
}

#[test]
fn puffs_sit_on_the_floor_where_the_foot_fell() {
    let grid = GridView {
        cols: 8,
        rows: 2,
        square_m: 1.5,
        origin_m: [0.0, 2.0, -1.5],
        heights: (0..16)
            .map(|index| Some(2.0 + (index % 8) as f32 * 0.1))
            .collect(),
        walls: Vec::new(),
        source: GridSource::Flat,
        drape_cm: Vec::new(),
    };
    let mut steps = Footsteps::default();
    steps.set_grid(&grid);
    // A sprite hops as it walks: its base is above the floor.
    let (_, puffs) = walk(&mut steps, "hero", 1.4, 7.0, 2.6);
    assert!(!puffs.is_empty());
    for puff in puffs {
        let col = (puff.at[0] / 1.5).floor();
        let floor = 2.0 + col * 0.1;
        assert!((puff.at[1] - floor).abs() < 1e-4, "{puff:?} on {floor}");
    }
}

#[test]
fn a_figure_that_does_not_move_kicks_no_dust() {
    let mut steps = Footsteps::default();
    let mut log = Vec::new();
    for frame in 0..90 {
        log.extend(steps.follow(
            &[walker("hero", [3.0, 0.0, 3.0])],
            f64::from(frame) * FRAME_MS,
        ));
    }
    assert_eq!(steps.puffs().count(), 0);
    assert!(log.is_empty());
    // A teleport is no walk either.
    steps.follow(&[walker("hero", [9.0, 0.0, 3.0])], 91.0 * FRAME_MS);
    steps.follow(&[walker("hero", [9.0, 0.0, 3.0])], 92.0 * FRAME_MS);
    assert_eq!(steps.puffs().count(), 0);
    // Nor at a scene strength of nothing.
    let mut still = Footsteps::default();
    still.set_strength(0.0);
    let (_, made) = walk(&mut still, "hero", 1.4, 5.0, 0.0);
    assert!(made.is_empty());
}

#[test]
fn a_falling_figure_lands_in_a_heavy_puff_and_the_puffs_draw_faint() {
    let mut steps = Footsteps::default();
    steps.follow(&[walker("ogre", [0.0, 0.0, 0.0])], 0.0);
    let fallen = Walker {
        pose: Pose::Prone,
        ..walker("ogre", [0.0, 0.0, 0.0])
    };
    steps.follow(&[fallen], FRAME_MS);
    let puffs: Vec<_> = steps.puffs().copied().collect();
    assert_eq!(puffs.len(), 1);
    assert!(puffs[0].scale > 1.25);
    let mut quads = Vec::new();
    steps.draw(&mut quads, 3, FRAME_MS + 200.0);
    assert_eq!(quads.len(), 6);
    assert!(quads.iter().all(|vertex| vertex[15] <= 0.25), "faint");
    assert!(
        quads.iter().all(|vertex| vertex[1] < 0.6),
        "low, under knee height"
    );
}
