use crate::follow::{Figure, Subject};
use crate::view_cut::{BIG_SPLAT_M, EASE_S, FLOOR_KEPT_M, ViewCut, ViewCutFollow};

/// A figure standing at `feet`, 1.8 m tall.
fn standing(feet: [f32; 3]) -> Figure {
    Figure {
        feet,
        height_m: 1.8,
    }
}

/// The follow's two-shot: the eye behind the actor's shoulder, 3.8 m from its middle and about 29
/// degrees down, its target 4 m further on.
fn two_shot() -> (ViewCut, [f32; 3], [f32; 3]) {
    let actor = standing([0.0, 0.0, 0.0]);
    let target = standing([0.0, 0.0, -4.0]);
    let cut = ViewCut::filming(&Subject::TwoShot { actor, target });
    let middle = [0.0, 0.9, 0.0];
    let eye = [0.6, 0.9 + 3.8 * 0.48, 3.8 * 0.86];
    (cut, eye, unit(sub(middle, eye)))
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

#[test]
fn a_splat_between_the_eye_and_the_actor_is_cut() {
    let (cut, eye, forward) = two_shot();
    for share in [0.35, 0.5, 0.6] {
        let point = along(eye, [0.0, 0.9, 0.0], share);
        assert_eq!(cut.share(eye, forward, point), 1.0, "{share} of the way");
    }
}

#[test]
fn the_floor_under_and_before_the_actor_is_kept() {
    let (cut, eye, forward) = two_shot();
    for point in [
        [0.2, 0.1, 0.2],
        [0.0, 0.0, 1.5],
        [0.4, FLOOR_KEPT_M - 0.01, 2.0],
        [0.0, 0.05, -2.0],
    ] {
        assert_eq!(cut.share(eye, forward, point), 0.0, "{point:?}");
    }
}

#[test]
fn a_splat_behind_the_target_is_kept() {
    let (cut, eye, forward) = two_shot();
    let target_middle = [0.0, 0.9, -4.0];
    for beyond in [0.6, 1.0, 2.0] {
        let point = along(eye, target_middle, 1.0 + beyond / 8.0);
        assert_eq!(cut.share(eye, forward, point), 0.0, "{beyond} m past");
    }
    // Behind the actor, at its depth, off to its side: the backdrop beside the pair.
    assert_eq!(cut.share(eye, forward, [6.0, 1.0, -1.0]), 0.0);
}

#[test]
fn a_splat_a_metre_before_the_lens_is_cut_at_any_height() {
    let (cut, eye, forward) = two_shot();
    // The camera's right and up, square to its forward: every point below is 1 m deep.
    let right = unit([-forward[2], 0.0, forward[0]]);
    let up = [
        right[1] * forward[2] - right[2] * forward[1],
        right[2] * forward[0] - right[0] * forward[2],
        right[0] * forward[1] - right[1] * forward[0],
    ];
    for side in [-1.5, -0.5, 0.0, 0.5, 1.5] {
        for rise in [-2.0, -1.0, 0.0, 1.0, 3.0] {
            let point: [f32; 3] = std::array::from_fn(|axis| {
                eye[axis] + forward[axis] + right[axis] * side + up[axis] * rise
            });
            assert!(point[1] > FLOOR_KEPT_M, "{point:?} is above the floor");
            assert_eq!(
                cut.share(eye, forward, point),
                1.0,
                "{side} across, {rise} up"
            );
        }
    }
}

#[test]
fn the_soft_edge_stays_between_none_and_whole() {
    let (cut, eye, forward) = two_shot();
    let mut softened = 0;
    for x in -40..=40 {
        for y in 0..=20 {
            for z in -20..=8 {
                let point = [x as f32 * 0.2, y as f32 * 0.2, z as f32 * 0.5];
                let share = cut.share(eye, forward, point);
                assert!((0.0..=1.0).contains(&share), "{point:?}: {share}");
                if share > 0.0 && share < 1.0 {
                    softened += 1;
                }
            }
        }
    }
    assert!(softened > 100, "the edge fades, not a hard line");
    let faint = ViewCut {
        strength: 0.25,
        ..cut
    };
    let point = along(eye, [0.0, 0.9, 0.0], 0.5);
    assert_eq!(faint.share(eye, forward, point), 0.25);
}

#[test]
fn an_area_spell_and_the_battles_end_are_cleared_too() {
    let actor = standing([0.0, 0.0, 0.0]);
    let area = ViewCut::filming(&Subject::Area {
        actor,
        centre: [0.0, 0.0, -5.0],
        radius_m: 2.0,
    });
    let eye = [0.0, 3.0, 4.0];
    let forward = unit(sub([0.0, 0.9, -2.0], eye));
    // Rubble before the ring, off the actor's line.
    assert_eq!(
        area.share(eye, forward, along(eye, [1.5, 0.6, -5.0], 0.4)),
        1.0
    );
    let everyone = [
        standing([-3.0, 0.0, -2.0]),
        standing([3.0, 0.0, -2.0]),
        standing([0.0, 0.0, -6.0]),
    ];
    let end = ViewCut::over(&everyone).expect("figures");
    for figure in everyone {
        let middle = [figure.feet[0], 0.9, figure.feet[2]];
        assert_eq!(end.share(eye, forward, along(eye, middle, 0.45)), 1.0);
    }
    assert!(ViewCut::over(&[]).is_none());
}

#[test]
fn the_cut_eases_in_and_out_and_logs_each_new_subject() {
    let (cut, _, _) = two_shot();
    let mut follow = ViewCutFollow::default();
    let part = follow.step(Some(("two_shot/actor:a".to_owned(), cut)), 0.0);
    assert!(part.is_some_and(|part| part.starts_with("subject:two_shot/actor:a/")));
    for _ in 0..5 {
        assert_eq!(
            follow.step(Some(("two_shot/actor:a".to_owned(), cut)), EASE_S / 10.0),
            None
        );
    }
    let half = follow.shown().expect("easing in").strength;
    assert!((half - 0.5).abs() < 1e-4, "{half}");
    for _ in 0..5 {
        follow.step(Some(("two_shot/actor:a".to_owned(), cut)), EASE_S / 10.0);
    }
    assert_eq!(follow.shown(), Some(&cut));
    // Home's whole-battle view: no cut, eased away.
    assert_eq!(
        follow.step(None, EASE_S / 4.0).as_deref(),
        Some("subject:none")
    );
    assert!(follow.shown().is_some());
    for _ in 0..3 {
        assert_eq!(follow.step(None, EASE_S / 4.0), None);
    }
    assert_eq!(follow.shown(), None);
    // Turned off from the dev panels, it stays off whatever the shot.
    follow.set_enabled(false);
    assert_eq!(
        follow
            .step(Some(("idle/actor:a".to_owned(), cut)), 0.1)
            .as_deref(),
        Some("off")
    );
    assert_eq!(follow.shown(), None);
}

#[test]
fn a_new_subjects_cut_glides_there_and_settles_exactly() {
    let first = ViewCut::filming(&Subject::Idle(standing([0.0, 0.0, 0.0])));
    let second = ViewCut::filming(&Subject::Idle(standing([4.0, 0.0, 0.0])));
    let mut follow = ViewCutFollow::default();
    for _ in 0..10 {
        follow.step(Some(("idle/actor:a".to_owned(), first)), 0.05);
    }
    follow.step(Some(("idle/actor:b".to_owned(), second)), 1.0 / 60.0);
    let moving = follow.shown().expect("shown").from[0];
    assert!(moving > 0.0 && moving < 1.0, "{moving}");
    for _ in 0..90 {
        follow.step(Some(("idle/actor:b".to_owned(), second)), 1.0 / 60.0);
    }
    assert_eq!(follow.shown(), Some(&second));
}

#[test]
fn the_whole_battle_view_clears_the_roof_over_the_area_and_keeps_its_walls_past_it() {
    // A 10 m square area seen from Home: high, about 50 degrees down, from its +z side.
    let (low, high) = ([0.0, 0.0, 0.0], [10.0, 0.0, 10.0]);
    let eye = [5.0, 14.0, 22.0];
    let forward = unit(sub([5.0, 0.0, 5.0], eye));
    let cut = ViewCut::across(low, high, 0.0, eye);
    // The roof over the far and the near half, and a wall before the area.
    for roof in [[5.0, 5.0, 2.5], [2.0, 5.0, 7.5], [8.0, 3.0, 11.0]] {
        assert_eq!(cut.share(eye, forward, roof), 1.0, "{roof:?}");
    }
    // The floor, and the wall and the trees past the far edge.
    for kept in [
        [5.0, 0.1, 5.0],
        [1.0, 0.2, 1.0],
        [5.0, 2.0, -2.0],
        [-1.0, 4.0, -3.0],
    ] {
        assert_eq!(cut.share(eye, forward, kept), 0.0, "{kept:?}");
    }
}

#[test]
fn a_splat_on_the_edge_keeps_some_opacity_and_a_big_one_there_is_cut() {
    let (cut, eye, forward) = two_shot();
    let right = unit([-forward[2], 0.0, forward[0]]);
    // From the line of sight to the actor, 2.5 m from the eye, out across the outline's edge.
    let middle = along(eye, [0.0, 0.9, 0.0], 0.66);
    let at = |side: f32| std::array::from_fn(|axis| middle[axis] + right[axis] * side);
    let sides: Vec<f32> = (0..400).map(|step| step as f32 * 0.005).collect();
    let edge = sides
        .iter()
        .map(|&side| at(side))
        .find(|&point| (0.3..0.7).contains(&cut.share(eye, forward, point)))
        .expect("a point on the edge");
    let share = cut.share(eye, forward, edge);
    assert_eq!(cut.kept(eye, forward, edge, 0.0), 1.0 - share);
    assert_eq!(cut.kept(eye, forward, edge, BIG_SPLAT_M * 2.0), 0.0);
    // Just past a small splat's edge a big one still reaches into the cut, and goes.
    let past = sides
        .iter()
        .map(|&side| at(side))
        .find(|&point| cut.share(eye, forward, point) == 0.0 && point[0].abs() > edge[0].abs())
        .expect("a point past the edge");
    assert_eq!(cut.kept(eye, forward, past, 0.0), 1.0);
    assert_eq!(cut.kept(eye, forward, past, BIG_SPLAT_M * 2.0), 0.0);
}
