use crate::follow::{Figure, Subject};
use crate::view_cut::{
    BIG_SPLAT_M, CutHole, EASE_S, FLOOR_GUARD_M, LENS_GUARD_M, MAX_HOLES, SplatSize, ViewCut,
    ViewCutFollow,
};

/// A figure standing at `feet`, 1.75 m tall.
fn standing(feet: [f32; 3]) -> Figure {
    Figure {
        feet,
        height_m: 1.75,
    }
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| a[axis] - b[axis])
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    v.map(|value| value / length)
}

fn along(from: [f32; 3], to: [f32; 3], share: f32) -> [f32; 3] {
    std::array::from_fn(|axis| from[axis] + (to[axis] - from[axis]) * share)
}

/// A follow over one figure at the origin: the eye 7 m off and 5 m up, looking at its middle.
fn follow_shot() -> (ViewCut, [f32; 3], [f32; 3]) {
    let figure = standing([0.0, 0.0, 0.0]);
    let eye = [0.0, 5.0, 7.0];
    (
        ViewCut::filming(&Subject::Idle(figure)),
        eye,
        unit(sub(figure.middle(), eye)),
    )
}

#[test]
fn a_wall_between_the_eye_and_a_figure_is_cut_in_its_peephole() {
    let (cut, eye, forward) = follow_shot();
    let middle = [0.0, 0.875, 0.0];
    // A wall 2 m before the figure on its sight line, its face and its edges near the line.
    for share in [0.5, 0.65, 0.75] {
        let wall = along(eye, middle, share);
        assert_eq!(
            cut.kept(eye, forward, wall, SplatSize::flat(0.3)),
            0.0,
            "{wall:?}"
        );
    }
    // Before the figure's head and its shins too.
    for aim in [[0.0, 1.7, 0.0], [0.0, 0.4, 0.0]] {
        let wall = along(eye, aim, 0.75);
        assert_eq!(cut.share(eye, forward, wall), 1.0, "{wall:?}");
    }
}

#[test]
fn a_wall_or_a_pillar_beside_a_figure_stays_though_it_stands_nearer_the_lens() {
    let (cut, eye, forward) = follow_shot();
    for pillar in [
        [-2.5, 1.0, 1.5],
        [2.5, 1.5, 2.0],
        [-2.5, 2.5, 0.5],
        [3.0, 0.8, 3.0],
    ] {
        assert_eq!(
            cut.kept(eye, forward, pillar, SplatSize::flat(0.3)),
            1.0,
            "{pillar:?}"
        );
    }
}

#[test]
fn a_roof_beam_an_arch_or_an_upper_floor_off_the_sight_line_or_behind_stays() {
    let (cut, eye, forward) = follow_shot();
    for beam in [
        // Over the figure and behind it.
        [0.0, 3.5, -1.0],
        [0.0, 4.0, -3.0],
        // Off to the side, before it.
        [-3.0, 3.5, 2.0],
        [3.5, 3.0, 1.0],
        // Behind the figure on its sight line.
        [0.0, 0.0, -1.5],
    ] {
        assert_eq!(
            cut.kept(eye, forward, beam, SplatSize::flat(0.3)),
            1.0,
            "{beam:?}"
        );
    }
}

#[test]
fn the_floor_a_rising_courtyard_and_stairs_before_the_feet_stay() {
    let (cut, eye, forward) = follow_shot();
    let middle = [0.0, 0.875, 0.0];
    // The floor, ground rising toward the lens and stair treads, under the sight line to the
    // figure's middle, lying flat.
    for ground in [
        [0.0, 0.0, 1.5],
        [0.2, 0.1, 3.0],
        [0.0, 0.5, 3.0],
        [0.0, 0.8, 4.0],
        [-0.3, 1.1, 4.5],
    ] {
        assert_eq!(
            cut.kept(eye, forward, ground, SplatSize::ground(0.4)),
            1.0,
            "{ground:?}"
        );
    }
    // A low kerb, upright, whose sight line lands on the floor before the feet.
    assert_eq!(
        cut.kept(eye, forward, [0.0, 0.4, 2.0], SplatSize::flat(0.2)),
        1.0
    );
    // A wall on the sight line, upright, hides the figure: cut.
    assert_eq!(
        cut.kept(eye, forward, along(eye, middle, 0.7), SplatSize::flat(0.2)),
        0.0
    );
}

#[test]
fn two_figures_behind_one_wall_get_two_peepholes_and_the_wall_between_stays() {
    let (a, b) = (standing([-4.0, 0.0, 0.0]), standing([4.0, 0.0, 0.0]));
    let cut = ViewCut::of([CutHole::before(&a), CutHole::before(&b)]);
    let eye = [0.0, 4.0, 9.0];
    let forward = unit(sub([0.0, 0.875, 0.0], eye));
    // A wall 3 m before them, along x.
    let wall_at = |x: f32| [x, 1.0, 3.0];
    for figure in [a, b] {
        let on_line = along(eye, figure.middle(), 2.0 / 3.0);
        assert_eq!(
            cut.kept(eye, forward, on_line, SplatSize::flat(0.2)),
            0.0,
            "{figure:?}"
        );
    }
    for x in [-0.5, 0.0, 0.5] {
        assert_eq!(
            cut.kept(eye, forward, wall_at(x), SplatSize::flat(0.2)),
            1.0,
            "{x}"
        );
    }
}

#[test]
fn the_lens_guard_cuts_what_sits_on_the_glass_and_spares_the_ground_a_step_off() {
    let (cut, eye, forward) = follow_shot();
    let right = unit([-forward[2], 0.0, forward[0]]);
    let ahead = |depth: f32| -> [f32; 3] {
        std::array::from_fn(|axis| eye[axis] + forward[axis] * depth + right[axis] * 1.0)
    };
    const { assert!(FLOOR_GUARD_M < 0.4 && 0.4 < LENS_GUARD_M) };
    assert_eq!(cut.share(eye, forward, ahead(0.2)), 1.0);
    let upright = SplatSize::flat(0.02);
    assert_eq!(cut.kept(eye, forward, ahead(0.4), upright), 0.0);
    assert_eq!(
        cut.kept(eye, forward, ahead(0.4), SplatSize::ground(0.02)),
        1.0
    );
    assert_eq!(cut.kept(eye, forward, ahead(1.0), upright), 1.0);
}

#[test]
fn a_splat_on_a_holes_edge_keeps_some_opacity_and_a_big_one_there_is_cut() {
    let (cut, eye, forward) = follow_shot();
    let middle = [0.0, 0.875, 0.0];
    let right = unit([-forward[2], 0.0, forward[0]]);
    let mut softened = 0;
    for step in 0..400 {
        let side = step as f32 * 0.01;
        let point: [f32; 3] =
            std::array::from_fn(|axis| along(eye, middle, 0.7)[axis] + right[axis] * side);
        let share = cut.share(eye, forward, point);
        assert!((0.0..=1.0).contains(&share));
        if share > 0.0 && share < 1.0 {
            softened += 1;
            assert_eq!(
                cut.kept(eye, forward, point, SplatSize::flat(BIG_SPLAT_M * 2.0)),
                0.0
            );
        }
    }
    assert!(softened > 10, "the edge fades, not a hard line");
}

#[test]
fn the_renderers_test_points_keep_what_the_shader_keeps() {
    // `sort`'s GPU test: the eye at the origin looking down -z, figures 6 m ahead and 4 m to its
    // right with 1 m holes over floors at -0.75, points of unknown size.
    let hole = |centre| CutHole {
        centre,
        radius_m: 1.0,
        floor_y_m: -0.75,
        strength: 1.0,
    };
    let cut = ViewCut::of([hole([0.0, 0.0, -6.0]), hole([4.0, 0.0, -6.0])]);
    let (eye, forward) = ([0.0; 3], [0.0, 0.0, -1.0]);
    let points = [
        ([0.0, 0.0, -3.0], 0.0),
        ([0.0, -1.0, -5.5], 1.0),
        ([0.0, 0.0, -9.0], 1.0),
        ([-2.5, 0.0, -4.0], 1.0),
        ([2.0, 0.0, -3.0], 0.0),
        ([3.0, 2.0, -0.15], 0.0),
        ([0.0, 0.0, -5.475], 0.5),
        ([-3.0, 2.0, -5.0], 1.0),
    ];
    for (point, kept) in points {
        let left = cut.kept(eye, forward, point, SplatSize::POINT);
        assert!((left - kept).abs() < 0.01, "{point:?}: {left}");
    }
}

#[test]
fn at_most_eight_figures_get_a_hole() {
    let figures: Vec<Figure> = (0..12)
        .map(|index| standing([index as f32, 0.0, 0.0]))
        .collect();
    let cut = ViewCut::of(figures.iter().map(CutHole::before));
    assert_eq!(cut.holes().len(), MAX_HOLES);
    assert_eq!(cut.holes()[0], CutHole::before(&figures[0]));
}

#[test]
fn each_hole_opens_follows_its_figure_and_closes_and_each_new_shot_is_logged() {
    let mut follow = ViewCutFollow::default();
    let hole_at = |x: f32| CutHole::before(&standing([x, 0.0, 0.0]));
    let goal = |key: &str, holes: Vec<(&str, CutHole)>| {
        Some((
            key.to_owned(),
            holes
                .into_iter()
                .map(|(id, hole)| (id.to_owned(), hole))
                .collect(),
        ))
    };
    let logged = follow.step(goal("a", vec![("a", hole_at(0.0))]), 0.1);
    assert!(logged.is_some_and(|part| part.starts_with("subject:a/holes:1")));
    let opening = follow.shown().expect("opening").holes()[0].strength;
    assert!(opening > 0.0 && opening < 1.0, "{opening}");
    for _ in 0..10 {
        assert_eq!(follow.step(goal("a", vec![("a", hole_at(0.0))]), 0.1), None);
    }
    assert_eq!(follow.shown().expect("open").holes()[0].strength, 1.0);
    // The figure walks: its hole glides after it, without closing.
    follow.step(goal("a", vec![("a", hole_at(1.0))]), 0.05);
    let moving = follow.shown().expect("open").holes()[0];
    assert!(
        moving.centre[0] > 0.0 && moving.centre[0] < 1.0,
        "{moving:?}"
    );
    assert_eq!(moving.strength, 1.0);
    // A new shot on another figure: the first hole closes as the second opens.
    let logged = follow.step(goal("b", vec![("b", hole_at(5.0))]), 0.1);
    assert!(logged.is_some_and(|part| part.starts_with("subject:b")));
    assert_eq!(follow.shown().expect("both").holes().len(), 2);
    for _ in 0..(EASE_S / 0.1) as usize + 1 {
        follow.step(goal("b", vec![("b", hole_at(5.0))]), 0.1);
    }
    assert_eq!(follow.shown().expect("one").holes().len(), 1);
    // Turned off, every hole closes.
    follow.set_enabled(false);
    for _ in 0..10 {
        follow.step(goal("b", vec![("b", hole_at(5.0))]), 0.1);
    }
    assert_eq!(follow.shown(), None);
}

#[test]
fn a_close_insert_clears_the_near_edge_but_keeps_the_surface() {
    let eye = [0., 2., 3.5];
    let hole = CutHole::foreground(eye, [0., 1., 0.], 0., 0.44, 16. / 9.).unwrap();
    let view = ViewCut::of([hole]);
    let forward = unit([0., -1., -3.5]);
    assert!(view.kept(eye, forward, [0.47, 1.54, 2.1], SplatSize::flat(0.08)) < 0.1);
    assert_eq!(
        view.kept(eye, forward, [0.47, 0.08, 2.1], SplatSize::ground(0.08)),
        1.
    );
    assert_eq!(
        view.kept(eye, forward, [0., 1., 0.], SplatSize::flat(0.08)),
        1.
    );
}

#[test]
fn action_camera_clears_out_of_focus_near_splats_without_clipping_the_floor() {
    let (mut cut, eye, forward) = follow_shot();
    let right = unit([-forward[2], 0., forward[0]]);
    let point = std::array::from_fn(|i| eye[i] + forward[i] * 1.25 + right[i] * 1.4);
    cut.focus_m = Some(8.);
    let side = std::array::from_fn(|i| eye[i] + forward[i] * 2.85 + right[i] * 1.9);
    assert_eq!(cut.kept(eye, forward, side, SplatSize::flat(0.08)), 0.);
    assert_eq!(cut.kept(eye, forward, point, SplatSize::flat(0.1)), 0.);
    assert_eq!(cut.kept(eye, forward, point, SplatSize::ground(0.1)), 0.);
    let ground = [point[0], 0., point[2]];
    assert_eq!(cut.kept(eye, forward, ground, SplatSize::ground(0.1)), 1.);
    assert_eq!(cut.floor_guard(0.5), FLOOR_GUARD_M);
    cut.focus_m = None;
    assert_eq!(cut.kept(eye, forward, point, SplatSize::flat(0.1)), 1.);
}

#[test]
fn a_horizontal_floater_above_the_floor_clears_a_low_action_lens() {
    let (mut cut, _, _) = follow_shot();
    cut.focus_m = Some(6.);
    let low = cut.floor_guard_in_view(1.9, 0.20, 0.24);
    assert!(low > 2.9 && low < 1.9 / 0.44);
    assert!(cut.floor_guard_in_view(1.9, 0.88, 0.34) < low);
    cut.focus_m = None;
    assert_eq!(cut.floor_guard_in_view(1.9, 0.20, 0.24), FLOOR_GUARD_M);
}
