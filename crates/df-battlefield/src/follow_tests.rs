use crate::feel::Shot;
use crate::follow::{
    FIGURE_SHARE_BAND, Figure, Frame, HIGHEST_PITCH, MOST_HIDDEN_SHARE, NEAR_FIELD_M,
    NEAREST_FIGURE_M, OVERVIEW_PITCH, Overview, Panel, Pose, Room, Scenery, Spring, Subject,
    TWO_SHOT_LOWEST_PITCH, VICTORY_HIGHEST_PITCH, VICTORY_PITCH, YAW_KEPT, compose, fit_distance,
    framing, hidden_share, in_the_way, lean_into, overview, wrapped,
};
use crate::view_cut::ViewCut;
use crate::wire::{GridSource, GridView};

#[test]
fn a_wave_holds_every_staggered_head_and_foot_clear_of_the_tv_rail() {
    use crate::follow::{Take, reinforcements};
    let actors = [
        (9, 5, 1.85),
        (10, 8, 1.95),
        (10, 9, 1.70),
        (9, 2, 1.7),
        (10, 10, 1.10),
    ];
    let room = Room {
        frame: Frame::around(
            &[Panel {
                edges: [0.78, 0.04, 0.96, 0.94],
                rail: true,
            }],
            [0., 0.69, 0.35, 1.],
        ),
        ..Room::open(1.7)
    };
    let aspect = 16. / 9.;
    let take = Take::reinforcements();
    for rotation in [0_f32, 1.4, 3.0] {
        let (s, c) = rotation.sin_cos();
        let routes: Vec<_> = actors
            .iter()
            .map(|&(col, row, height_m)| {
                let z = (row as f32 - 6.) * 1.524;
                let body = |col: f32| Figure {
                    feet: [(col * c - z * s), 0.07 * z, (col * s + z * c)],
                    height_m,
                };
                (body((col + 1) as f32 * 1.524), body(col as f32 * 1.524))
            })
            .collect();
        let (start, end) = reinforcements(&routes, &[], 0., aspect, &room).expect("wave");
        assert!(start.distance_m > end.distance_m);
        assert!((start.yaw - end.yaw).abs() > 0.04);
        for frame in 0..=45 {
            let t = take.phase(f64::from(frame) * 1000. / 30.);
            let pose = Take::travel(start, end, t);
            assert!(pose.eye()[1] >= room.lowest_eye_m);
            for (first, last) in &routes {
                for f in [first, last] {
                    for point in [f.feet, [f.feet[0], f.feet[1] + f.height_m, f.feet[2]]] {
                        let [x, y] = pose
                            .project(point, take.opening_fov(t), aspect)
                            .expect("in front");
                        let (u, v) = ((1. + x) * 0.5, (1. - y) * 0.5);
                        assert!(
                            (0.04..0.76).contains(&u) && (0.13..0.86).contains(&v),
                            "{u} {v}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn projection_distinguishes_a_blocked_flight_from_a_clear_one() {
    let view = (0.62, 16. / 9.);
    let pose = Pose {
        yaw: 0.,
        pitch: 0.42,
        target: [0., 1., 0.],
        distance_m: 7.,
    };
    let actor = |x, z| Figure {
        feet: [x, 0., z],
        height_m: 1.75,
    };
    let filmed = [actor(-2., 0.), actor(2., 0.)];
    let crosses = |other| crate::follow::crosses_action(&other, &filmed, &pose, view);
    assert!(crosses(actor(0., 0.)));
    let blocked = |other| crate::follow::blocks_subject(&other, &filmed, &pose, view);
    assert!(!blocked(actor(0., 0.)));
    assert!(blocked(actor(-1.7, 1.)));
    assert!(!crosses(actor(3., 0.)));
    assert!(!crosses(actor(0., -4.)));
}

#[test]
fn a_spring_glides_to_its_goal_in_about_the_glide_time_without_overshoot() {
    let mut spring = Spring::at(0.0);
    let mut previous = 0.0;
    let mut steps = Vec::new();
    // 30 frames a second for a second, with a 0.8 s glide.
    for _ in 0..30 {
        let value = spring.step(10.0, 0.8, 1.0 / 30.0);
        assert!(value <= 10.0 + 1e-4, "no overshoot: {value}");
        assert!(value >= previous, "monotonic: {value} after {previous}");
        steps.push(value - previous);
        previous = value;
    }
    assert!(steps[0] < steps[4], "it eases out of rest: {steps:?}");
    let at_glide = {
        let mut spring = Spring::at(0.0);
        (0..24).map(|_| spring.step(10.0, 0.8, 1.0 / 30.0)).last()
    };
    assert!(at_glide.is_some_and(|value| value > 9.5), "{at_glide:?}");
}

#[test]
fn a_spring_tracks_a_moving_goal_smoothly() {
    let mut spring = Spring::at(0.0);
    let mut speeds = Vec::new();
    let mut previous = 0.0;
    for frame in 1..=90 {
        // The goal walks 0.15 m a frame.
        let goal = frame as f32 * 0.15;
        let value = spring.step(goal, 0.8, 1.0 / 30.0);
        speeds.push(value - previous);
        previous = value;
    }
    let late = &speeds[60..];
    let (low, high) = late
        .iter()
        .fold((f32::MAX, f32::MIN), |(low, high), speed| {
            (low.min(*speed), high.max(*speed))
        });
    assert!(high - low < 1e-3, "steady tracking speed: {low}..{high}");
}

#[test]
fn a_framing_holds_its_points_and_fits_the_view() {
    let frame = framing(&[[0.0, 0.0, 0.0], [4.0, 0.0, 0.0]], 1.0).expect("two points");
    assert_eq!(frame.centre, [2.0, 0.0, 0.0]);
    assert!((frame.radius_m - 3.0).abs() < 1e-5);
    assert_eq!(framing(&[], 1.0), None);
    let wide = fit_distance(3.0, 0.9, 2.0);
    let tall = fit_distance(3.0, 0.9, 0.5);
    assert!((wide - 3.0 / 0.45_f32.sin()).abs() < 1e-3, "{wide}");
    assert!(tall > wide, "a narrow view must stand further back");
}

#[test]
fn a_spring_tracks_a_moving_goal_evenly_at_uneven_frame_gaps() {
    // A 24 fps lock on a 60 Hz screen draws frames two and three refreshes apart; the motion
    // blur smears whatever the camera does each frame, so its speed must not wobble with them.
    let mut spring = Spring::at(0.0);
    let (mut now_s, mut previous) = (0.0_f32, 0.0_f32);
    let mut speeds = Vec::new();
    for frame in 0..120 {
        let gap_s = if frame % 2 == 0 {
            2.0 / 60.0
        } else {
            3.0 / 60.0
        };
        now_s += gap_s;
        // The goal walks 3 m a second.
        let value = spring.step(now_s * 3.0, 0.8, gap_s);
        speeds.push((value - previous) / gap_s);
        previous = value;
    }
    let late = &speeds[80..];
    let (low, high) = late
        .iter()
        .fold((f32::MAX, f32::MIN), |(low, high), speed| {
            (low.min(*speed), high.max(*speed))
        });
    assert!(high - low < 0.03, "even metres a second: {late:?}");
}

#[test]
fn a_two_shot_turns_to_its_two_comes_closer_and_lower_and_never_under_the_floor() {
    let target = [0.0, 0.0, 0.0];
    // A high battle view: 12 m out, looking down at about 50 degrees.
    let eye = [0.0, 9.2, 7.7];
    let shot = Shot {
        centre: [2.0, 1.1, 1.0],
        radius_m: 1.6,
        lower_rad: 0.32,
        weight: 1.0,
    };
    let (framed, back) = lean_into(&shot, (eye, target), 0.9, 16.0 / 9.0, 0.5);
    assert_eq!(framed, shot.centre);
    let distance = back.iter().map(|value| value * value).sum::<f32>().sqrt();
    let fit = fit_distance(1.6, 0.9, 16.0 / 9.0);
    assert!(
        (distance - fit).abs() < 1e-3,
        "{distance} frames the two at {fit}"
    );
    let pitch = back[1].atan2(back[0].hypot(back[2]));
    let was = eye[1].atan2(eye[2]);
    assert!(
        (was - pitch - 0.32).abs() < 1e-3,
        "lowered from {was} to {pitch}"
    );
    assert!(back[0].abs() < 1e-4, "it keeps its bearing");

    // Half in, half the way; a camera already close stays close.
    let half = Shot {
        weight: 0.5,
        ..shot
    };
    let (framed, _) = lean_into(&half, (eye, target), 0.9, 16.0 / 9.0, 0.5);
    assert!((framed[0] - 1.0).abs() < 1e-4);
    let close_eye = [0.0, 1.5, 1.5];
    let (_, back) = lean_into(&shot, (close_eye, target), 0.9, 16.0 / 9.0, 0.5);
    let close = back.iter().map(|value| value * value).sum::<f32>().sqrt();
    assert!(
        close <= 1.5f32.hypot(1.5) + 1e-4,
        "never further out: {close}"
    );

    // A low camera does not go lower than the floor lets it or the shallowest look.
    let low = Shot {
        lower_rad: 1.2,
        ..shot
    };
    let (framed, back) = lean_into(&low, (eye, target), 0.9, 16.0 / 9.0, 0.5);
    let pitch = back[1].atan2(back[0].hypot(back[2]));
    assert!(pitch >= TWO_SHOT_LOWEST_PITCH - 1e-4, "{pitch}");
    assert!(framed[1] + back[1] >= 0.5, "the eye stays above the floor");
}

/// The battle camera's vertical field of view (`camera::FIELD_OF_VIEW`, a page-only module), and
/// a 1920 by 1080 view.
const FIELD_OF_VIEW: f32 = 0.76;
const VIEW: (f32, f32) = (1920.0, 1080.0);
/// The roof cutaway's cut (2 m over the floor) and the eye's clearance over it.
const LOWEST_EYE_M: f32 = 2.5;

fn medium(x: f32, z: f32) -> Figure {
    Figure {
        feet: [x, 0.0, z],
        height_m: 1.7,
    }
}

/// `point` on a `VIEW`-sized screen from `pose`, in pixels from the top left, worked out from the
/// eye and a look-at frame here rather than through `Pose::project`.
fn on_screen(pose: &Pose, point: [f32; 3]) -> [f32; 2] {
    let eye = pose.eye();
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let norm = |a: [f32; 3]| {
        let length = dot(a, a).sqrt();
        a.map(|value| value / length)
    };
    let forward = norm(sub(pose.target, eye));
    let right = norm([-forward[2], 0.0, forward[0]]);
    let up = [
        right[1] * forward[2] - right[2] * forward[1],
        right[2] * forward[0] - right[0] * forward[2],
        right[0] * forward[1] - right[1] * forward[0],
    ];
    let offset = sub(point, eye);
    let depth = dot(offset, forward);
    assert!(depth > 0.0, "behind the eye: {point:?}");
    let tan = (FIELD_OF_VIEW * 0.5).tan();
    let aspect = VIEW.0 / VIEW.1;
    [
        (dot(offset, right) / (depth * tan * aspect) * 0.5 + 0.5) * VIEW.0,
        (0.5 - dot(offset, up) / (depth * tan) * 0.5) * VIEW.1,
    ]
}

/// The figure's height on the screen in pixels, after checking it is all on the screen.
fn shown_px(pose: &Pose, figure: &Figure) -> f32 {
    let feet = on_screen(pose, figure.feet);
    let head = on_screen(pose, [figure.feet[0], figure.height_m, figure.feet[2]]);
    for point in [feet, head] {
        assert!(
            (0.0..=VIEW.0).contains(&point[0]) && (0.0..=VIEW.1).contains(&point[1]),
            "off the screen: {point:?} from {pose:?}"
        );
    }
    feet[1] - head[1]
}

fn assert_in_band(what: &str, pose: &Pose, figure: &Figure) {
    let px = shown_px(pose, figure);
    let band = (FIGURE_SHARE_BAND.0 * VIEW.1, FIGURE_SHARE_BAND.1 * VIEW.1);
    assert!(
        px >= band.0 - 1.0 && px <= band.1 + 1.0,
        "{what}: the acting figure is {px:.0} px tall, not {band:?} ({pose:?})"
    );
    let pitch = pose.pitch.to_degrees();
    assert!((35.0..=48.0).contains(&pitch), "{what}: pitch {pitch}");
    // The eye stays above the roof cutaway's cut (2 m) and its clearance.
    assert!(
        pose.eye()[1] >= LOWEST_EYE_M - 1e-3,
        "{what}: eye {:?}",
        pose.eye()
    );
}

/// The least height on a 1080-line screen of each figure of a two-shot across the room: at the
/// follow's heroic tilt a far target cannot leave the actor a third of the view.
const FAR_PAIR_PX: f32 = 120.0;

fn assert_far_pair(what: &str, pose: &Pose, actor: &Figure, target: &Figure) {
    for figure in [actor, target] {
        let px = shown_px(pose, figure);
        assert!(
            px >= FAR_PAIR_PX,
            "{what}: {figure:?} is {px:.0} px ({pose:?})"
        );
    }
    let pitch = pose.pitch.to_degrees();
    assert!((35.0..=48.0).contains(&pitch), "{what}: pitch {pitch}");
}

#[test]
fn the_follow_frames_the_acting_figure_between_a_third_and_a_half_of_the_view() {
    let aspect = VIEW.0 / VIEW.1;
    let actor = medium(3.0, 2.0);
    for yaw in [0.0, 0.6, 2.5, -1.9] {
        let idle = compose(
            &Subject::Idle(actor),
            &[],
            yaw,
            (FIELD_OF_VIEW, aspect),
            &Room::open(LOWEST_EYE_M),
        );
        assert_in_band("idle", &idle, &actor);
        assert!(
            (idle.yaw - yaw).abs() < 1e-5,
            "a standing figure keeps the turn"
        );
        let walking = Subject::Move {
            walker: actor,
            ahead: [6.0, 0.0, 2.0],
        };
        let walk = compose(
            &walking,
            &[],
            yaw,
            (FIELD_OF_VIEW, aspect),
            &Room::open(LOWEST_EYE_M),
        );
        assert_in_band("move", &walk, &actor);
        assert!(
            walk.target[0] > actor.feet[0] + 0.5,
            "framed ahead: {walk:?}"
        );
        // A melee blow on the next square: in the band. A spell or a shot across the room: both
        // figures on the screen, each at least `FAR_PAIR_PX` tall.
        for (what, apart) in [("attack", 1.5), ("cast", 9.0), ("long shot", 14.0)] {
            let target = medium(3.0 + apart, 2.0);
            let pose = compose(
                &Subject::TwoShot { actor, target },
                &[],
                yaw,
                (FIELD_OF_VIEW, aspect),
                &Room::open(LOWEST_EYE_M),
            );
            if apart < 2.0 {
                assert_in_band(what, &pose, &actor);
            } else {
                assert_far_pair(what, &pose, &actor, &target);
            }
        }
    }
}

#[test]
fn an_area_spell_pulls_back_just_enough_to_show_its_area() {
    let aspect = VIEW.0 / VIEW.1;
    let actor = medium(0.0, 0.0);
    let subject = Subject::Area {
        actor,
        centre: [6.0, 0.0, 0.0],
        radius_m: 3.0,
    };
    let pose = compose(
        &subject,
        &[],
        0.6,
        (FIELD_OF_VIEW, aspect),
        &Room::open(LOWEST_EYE_M),
    );
    shown_px(&pose, &actor);
    for edge in [
        [9.0, 0.0, 0.0],
        [3.0, 0.0, 0.0],
        [6.0, 0.0, 3.0],
        [6.0, 0.0, -3.0],
    ] {
        let point = on_screen(&pose, edge);
        assert!((0.0..=VIEW.0).contains(&point[0]) && (0.0..=VIEW.1).contains(&point[1]));
    }
    let idle = compose(
        &Subject::Idle(actor),
        &[],
        0.6,
        (FIELD_OF_VIEW, aspect),
        &Room::open(LOWEST_EYE_M),
    );
    assert!(
        pose.distance_m > idle.distance_m && pose.distance_m < 20.0,
        "{pose:?}"
    );
}

/// The acting figure's share of the view's height from `pose`, after checking it and `others`
/// are all on the screen.
fn share_holding(what: &str, pose: &Pose, actor: &Figure, others: &[Figure]) -> f32 {
    for figure in others {
        shown_px(pose, figure);
    }
    let share = shown_px(pose, actor) / VIEW.1;
    assert!(
        pose.eye()[1] >= LOWEST_EYE_M - 1e-3,
        "{what}: eye {:?}",
        pose.eye()
    );
    share
}

#[test]
fn every_kind_of_action_holds_its_figures_at_1920_by_1080() {
    let aspect = VIEW.0 / VIEW.1;
    let view = (FIELD_OF_VIEW, aspect);
    let actor = medium(3.0, 2.0);
    for yaw in [0.0, 0.6, 2.5, -1.9] {
        // A shot twelve squares away, and a blow on the next square: both figures in frame, the
        // melee actor at least a third of the height, the far pair each `FAR_PAIR_PX` tall.
        for (what, apart) in [("ranged at 12 squares", 18.0), ("melee pair", 1.5)] {
            let target = medium(3.0 + apart * 0.6, 2.0 + apart * 0.8);
            let pose = compose(
                &Subject::TwoShot { actor, target },
                &[],
                yaw,
                view,
                &Room::open(LOWEST_EYE_M),
            );
            let share = share_holding(what, &pose, &actor, &[target]);
            if apart < 2.0 {
                assert!(
                    (FIGURE_SHARE_BAND.0 - 0.005..=FIGURE_SHARE_BAND.1 + 0.005).contains(&share),
                    "{what} from {yaw}: the actor fills {share:.2} ({pose:?})"
                );
            } else {
                assert_far_pair(what, &pose, &actor, &target);
            }
        }
        // A self-buff frames the caster alone; an area spell its area and caster.
        let buff = compose(
            &Subject::Idle(actor),
            &[],
            yaw,
            view,
            &Room::open(LOWEST_EYE_M),
        );
        let share = share_holding("self-buff", &buff, &actor, &[]);
        assert!((FIGURE_SHARE_BAND.0..=FIGURE_SHARE_BAND.1).contains(&share));
        let area = Subject::Area {
            actor,
            centre: [9.0, 0.0, 2.0],
            radius_m: 4.5,
        };
        let pose = compose(&area, &[], yaw, view, &Room::open(LOWEST_EYE_M));
        share_holding("area", &pose, &actor, &[]);
        for edge in [
            [13.5, 0.0, 2.0],
            [4.5, 0.0, 2.0],
            [9.0, 0.0, 6.5],
            [9.0, 0.0, -2.5],
        ] {
            let point = on_screen(&pose, edge);
            assert!(
                (0.0..=VIEW.0).contains(&point[0]) && (0.0..=VIEW.1).contains(&point[1]),
                "area from {yaw}: {edge:?} at {point:?}"
            );
        }
    }
    // Under a high roof cut (an eye 5.5 m up) the eye rises and refits so a target 18 m away
    // still shows; the actor cannot then fill a third, but both still read.
    let target = medium(3.0, 20.0);
    let high_cut = 5.5;
    let pose = compose(
        &Subject::TwoShot { actor, target },
        &[],
        0.6,
        view,
        &Room::open(high_cut),
    );
    assert!(pose.eye()[1] >= high_cut - 1e-3, "{pose:?}");
    for figure in [actor, target] {
        let px = shown_px(&pose, &figure);
        assert!(px >= FAR_PAIR_PX, "{px:.0} px ({pose:?})");
    }
}

#[test]
fn the_follow_turns_so_no_other_figure_stands_in_its_way() {
    let aspect = VIEW.0 / VIEW.1;
    let view = (FIELD_OF_VIEW, aspect);
    let actor = medium(3.0, 2.0);
    let target = medium(3.0, 14.0);
    let subjects = [
        ("shot", Subject::TwoShot { actor, target }),
        ("idle", Subject::Idle(actor)),
    ];
    for (what, subject) in subjects {
        let clear = compose(&subject, &[], 0.6, view, &Room::open(LOWEST_EYE_M));
        // Two allies stand before the actor, 0.6 m and 1 m on along the line to that eye, over
        // its feet on the screen.
        let eye = clear.eye();
        let level = (eye[0] - actor.feet[0]).hypot(eye[2] - actor.feet[2]);
        let on_line = |metres: f32| {
            medium(
                actor.feet[0] + (eye[0] - actor.feet[0]) * metres / level,
                actor.feet[2] + (eye[2] - actor.feet[2]) * metres / level,
            )
        };
        let allies = [on_line(0.6), on_line(1.0)];
        let filmed = subject.figures();
        assert!(
            allies
                .iter()
                .all(|ally| in_the_way(ally, &filmed, &clear, view)),
            "{what}: the allies block the first choice"
        );
        let pose = compose(&subject, &allies, 0.6, view, &Room::open(LOWEST_EYE_M));
        for ally in &allies {
            assert!(
                !in_the_way(ally, &filmed, &pose, view),
                "{what}: {ally:?} still in the way of {pose:?}"
            );
        }
        // The shot across the room keeps both readable; the standing actor stays in the band.
        let least = if what == "shot" {
            FAR_PAIR_PX / VIEW.1
        } else {
            FIGURE_SHARE_BAND.0 - 0.005
        };
        let share = shown_px(&pose, &actor) / VIEW.1;
        assert!(share >= least, "{what}: {share:.2}");
    }
    // One standing beside the eye is in its near field.
    let pose = compose(
        &Subject::Idle(actor),
        &[],
        0.6,
        view,
        &Room::open(LOWEST_EYE_M),
    );
    let eye = pose.eye();
    let beside = medium(eye[0] + 0.5, eye[2]);
    assert!(NEAR_FIELD_M > 2.0 && in_the_way(&beside, &[actor], &pose, view));
}

/// The turn order down the right of a 1920 by 1080 screen, and the dice tray's corner.
const RAIL: [f32; 4] = [0.815, 0.1, 0.985, 0.62];
const TRAY: [f32; 4] = [0.0, 0.56, 0.48, 1.0];

/// `figure`'s box on a `VIEW`-sized screen from `pose`, in shares of it: left, top, right,
/// bottom, its width a little under half its height.
fn screen_share(pose: &Pose, figure: &Figure) -> [f32; 4] {
    let feet = on_screen(pose, figure.feet);
    let head = on_screen(pose, [figure.feet[0], figure.height_m, figure.feet[2]]);
    let half = (feet[1] - head[1]).abs() * 0.22;
    [
        (feet[0].min(head[0]) - half) / VIEW.0,
        head[1].min(feet[1]) / VIEW.1,
        (feet[0].max(head[0]) + half) / VIEW.0,
        head[1].max(feet[1]) / VIEW.1,
    ]
}

#[test]
fn the_follow_keeps_its_figures_off_the_turn_order_and_the_tray_at_1920_by_1080() {
    let aspect = VIEW.0 / VIEW.1;
    let view = (FIELD_OF_VIEW, aspect);
    let rail = Panel {
        edges: RAIL,
        rail: true,
    };
    let room = Room {
        frame: Frame::around(&[rail], TRAY),
        ..Room::open(LOWEST_EYE_M)
    };
    let actor = medium(3.0, 2.0);
    for yaw in [0.0, 0.6, 1.4, 2.5, -1.9, -0.7] {
        let mut shots = vec![("self-buff", Subject::Idle(actor))];
        for (what, apart) in [("ranged at 12 squares", 18.0), ("melee pair", 1.5)] {
            let target = medium(3.0 + apart * 0.6, 2.0 + apart * 0.8);
            shots.push((what, Subject::TwoShot { actor, target }));
        }
        for (what, subject) in shots {
            let pose = compose(&subject, &[], yaw, view, &room);
            for figure in subject.figures() {
                let [left, top, right, bottom] = screen_share(&pose, &figure);
                assert!(
                    left >= 0.03 && right <= RAIL[0] + 0.005 && top >= 0.03 && bottom <= 0.97,
                    "{what} from {yaw}: {figure:?} at {:?} ({pose:?})",
                    [left, top, right, bottom]
                );
                // Clear of the tray, its badge, its chip and its caption: none of it there.
                let across = right.min(TRAY[2]) - left.max(TRAY[0]);
                let down = bottom.min(TRAY[3]) - top.max(TRAY[1]);
                assert!(
                    across <= 0.0 || down <= 0.0,
                    "{what} from {yaw}: {figure:?} at {:?} in the tray's corner ({pose:?})",
                    [left, top, right, bottom]
                );
            }
            if let Subject::TwoShot { target, .. } = subject {
                let share = shown_px(&pose, &actor) / VIEW.1;
                let least = if what == "melee pair" {
                    0.3
                } else {
                    100.0 / VIEW.1
                };
                assert!(
                    share >= least,
                    "{what} from {yaw}: the actor fills {share:.2}"
                );
                // Twelve squares apart in a frame the turn order narrows, even side-on the pair
                // spans the frame's width at about 19 m: some 110 px each is all the lens allows.
                let px = shown_px(&pose, &target);
                let least_px = if what == "melee pair" {
                    FAR_PAIR_PX
                } else {
                    100.0
                };
                assert!(
                    px >= least_px,
                    "{what} from {yaw}: the target is {px:.0} px"
                );
            }
        }
    }
}

#[test]
fn the_follow_turns_to_see_past_a_wall_of_scenery() {
    let aspect = VIEW.0 / VIEW.1;
    let view = (FIELD_OF_VIEW, aspect);
    let actor = medium(9.0, 9.0);
    let open = Room::open(LOWEST_EYE_M);
    let first = compose(&Subject::Idle(actor), &[], 0.0, view, &open);
    // A grid of half-metre squares, those across the line from that eye to the actor solid (no
    // open floor): a stretch of wall a metre and a half wide, a metre and more before the actor.
    let eye = first.eye();
    let mut grid = GridView {
        cols: 36,
        rows: 36,
        square_m: 0.5,
        origin_m: [0.0, 0.0, 0.0],
        heights: vec![Some(0.0); 36 * 36],
        walls: Vec::new(),
        source: GridSource::Flat,
        drape_cm: Vec::new(),
    };
    let (dx, dz) = (eye[0] - actor.feet[0], eye[2] - actor.feet[2]);
    let level = dx.hypot(dz);
    for along in [1.1, 1.3, 1.5] {
        for across in [-0.75, -0.5, -0.25, 0.0, 0.25, 0.5, 0.75] {
            let x = actor.feet[0] + (dx * along - dz * across) / level;
            let z = actor.feet[2] + (dz * along + dx * across) / level;
            let (col, row) = ((x / 0.5) as usize, (z / 0.5) as usize);
            grid.heights[row * 36 + col] = None;
        }
    }
    let scenery = Scenery::of(&grid);
    let middle = [actor.feet[0], 0.85, actor.feet[2]];
    let never = |_: [f32; 3]| false;
    assert!(
        scenery.blocks(eye, middle, &never),
        "the wall stands in the first view"
    );
    let room = Room {
        scenery,
        ..Room::open(LOWEST_EYE_M)
    };
    let pose = compose(&Subject::Idle(actor), &[], 0.0, view, &room);
    assert!(
        !room.scenery.blocks(pose.eye(), middle, &never),
        "still filmed through the wall: {pose:?}"
    );
    shown_px(&pose, &actor);
    // With the view cut on, which would cut that wall away, the follow still swings to the open
    // side: an open sight line beats one the cut must clear.
    let cut = Room {
        view_cut: true,
        ..room
    };
    let pose = compose(&Subject::Idle(actor), &[], 0.0, view, &cut);
    assert!(
        !cut.scenery.blocks(pose.eye(), middle, &never),
        "filmed through the wall with an open side: {pose:?}"
    );
}

#[test]
fn walled_in_all_round_the_follow_films_where_the_view_cut_clears_and_never_from_a_wall() {
    let aspect = VIEW.0 / VIEW.1;
    let view = (FIELD_OF_VIEW, aspect);
    let actor = medium(9.0, 9.0);
    // Half-metre squares: a ring of solid squares 1 to 1.6 m round the actor, and a solid block
    // where the first eye would stand (its own square, whatever the eye's height).
    let mut grid = GridView {
        cols: 36,
        rows: 36,
        square_m: 0.5,
        origin_m: [0.0, 0.0, 0.0],
        heights: vec![Some(0.0); 36 * 36],
        walls: Vec::new(),
        source: GridSource::Flat,
        drape_cm: Vec::new(),
    };
    for row in 0..36_usize {
        for col in 0..36_usize {
            let (x, z) = (col as f32 * 0.5 + 0.25, row as f32 * 0.5 + 0.25);
            let apart = (x - actor.feet[0]).hypot(z - actor.feet[2]);
            if (1.0..=1.6).contains(&apart) {
                grid.heights[row * 36 + col] = None;
            }
        }
    }
    let scenery = Scenery::of(&grid);
    let never = |_: [f32; 3]| false;
    let middle = [actor.feet[0], 0.85, actor.feet[2]];
    let open = Room {
        scenery,
        ..Room::open(0.5)
    };
    let walled = compose(&Subject::Idle(actor), &[], 0.0, view, &open);
    assert!(
        open.scenery.blocks(walled.eye(), middle, &never),
        "every side is walled: {walled:?}"
    );
    let cut = Room {
        view_cut: true,
        ..open
    };
    let pose = compose(&Subject::Idle(actor), &[], 0.0, view, &cut);
    assert!(!cut.scenery.covers(pose.eye()), "{pose:?}");
    let eye = pose.eye();
    let forward = {
        let to = [
            pose.target[0] - eye[0],
            pose.target[1] - eye[1],
            pose.target[2] - eye[2],
        ];
        let length = (to[0] * to[0] + to[1] * to[1] + to[2] * to[2]).sqrt();
        to.map(|value| value / length)
    };
    let view_cut = ViewCut::filming(&Subject::Idle(actor));
    let cleared = |at: [f32; 3]| view_cut.share(eye, forward, at) >= 0.9;
    assert!(
        !cut.scenery.blocks(eye, middle, &cleared),
        "the cut clears the ring before the actor: {pose:?}"
    );
}

#[test]
fn home_and_the_closing_shot_hold_every_figure_clear_of_the_turn_order_and_the_tray() {
    let aspect = VIEW.0 / VIEW.1;
    let view = (FIELD_OF_VIEW, aspect);
    let room = Room {
        frame: Frame::around(
            &[Panel {
                edges: RAIL,
                rail: true,
            }],
            TRAY,
        ),
        ..Room::open(0.5)
    };
    // Standing figures all over a 15 m room, and two bodies lying near its edges.
    let standing = [
        medium(1.0, 1.0),
        medium(13.0, 2.0),
        medium(7.0, 12.0),
        medium(2.0, 14.0),
    ];
    let fallen = [[12.0, 0.0, 13.0], [0.5, 0.0, 7.0]];
    let footprint = [
        [0.0, 0.0, 0.0],
        [15.0, 0.0, 0.0],
        [0.0, 0.0, 15.0],
        [15.0, 0.0, 15.0],
    ];
    for (what, pitch, highest, footprint) in [
        ("home", OVERVIEW_PITCH, HIGHEST_PITCH, &footprint[..]),
        ("victory", VICTORY_PITCH, VICTORY_HIGHEST_PITCH, &[][..]),
    ] {
        let shot = Overview {
            standing: &standing,
            fallen: &fallen,
            footprint,
            facing: None,
            pitch,
            highest_pitch: highest,
        };
        for yaw in [0.0, 0.6, 2.5, -1.9] {
            let pose = overview(&shot, yaw, view, &room).expect("figures");
            let degrees = pose.pitch.to_degrees();
            let window = if what == "home" {
                35.0..=48.0
            } else {
                26.0..=38.0
            };
            assert!(window.contains(&degrees), "{what}: pitch {degrees}");
            let eye = pose.eye();
            for figure in &standing {
                let [left, top, right, bottom] = screen_share(&pose, figure);
                assert!(
                    left >= 0.04 && right <= RAIL[0] && top >= 0.04 && bottom <= 0.96,
                    "{what} from {yaw}: {figure:?} at {:?}",
                    [left, top, right, bottom]
                );
                let apart = (eye[0] - figure.feet[0]).hypot(eye[2] - figure.feet[2]);
                assert!(apart >= NEAREST_FIGURE_M, "{what}: the eye over {figure:?}");
            }
            // A body's whole length (1.2 m round where it lies) stays on the screen, clear of
            // the rail.
            for [x, y, z] in fallen {
                for point in [
                    [x - 1.2, y, z],
                    [x + 1.2, y, z],
                    [x, y, z - 1.2],
                    [x, y, z + 1.2],
                ] {
                    let [across, down] = on_screen(&pose, point);
                    let (across, down) = (across / VIEW.0, down / VIEW.1);
                    assert!(
                        (0.04..=RAIL[0]).contains(&across) && (0.04..=0.96).contains(&down),
                        "{what} from {yaw}: {point:?} at {across:.2}, {down:.2}"
                    );
                }
            }
        }
    }
    let empty = Overview {
        standing: &[],
        fallen: &[],
        footprint: &[],
        facing: None,
        pitch: OVERVIEW_PITCH,
        highest_pitch: HIGHEST_PITCH,
    };
    assert!(overview(&empty, 0.0, view, &room).is_none());
}

#[test]
fn the_closing_shot_films_the_winners_from_the_front_none_hiding_another() {
    let aspect = VIEW.0 / VIEW.1;
    let view = (FIELD_OF_VIEW, aspect);
    // Three winners in a row facing +X; the closing shot starts from behind them.
    let standing = [medium(5.0, 4.0), medium(5.0, 5.0), medium(5.0, 6.0)];
    let shot = Overview {
        standing: &standing,
        fallen: &[[8.0, 0.0, 5.0]],
        footprint: &[],
        facing: Some([1.0, 0.0]),
        pitch: VICTORY_PITCH,
        highest_pitch: VICTORY_HIGHEST_PITCH,
    };
    let pose =
        overview(&shot, -std::f32::consts::FRAC_PI_2, view, &Room::open(0.5)).expect("figures");
    // The eye stands on their +X side, at most a three-quarter turn round.
    let eye = pose.eye();
    assert!(eye[0] > 5.0, "{pose:?}");
    let facing = 1.0_f32.atan2(0.0);
    assert!(wrapped(pose.yaw - facing).abs() <= 0.9, "{pose:?}");
    for (index, figure) in standing.iter().enumerate() {
        for (other, over) in standing.iter().enumerate() {
            assert!(
                other == index || !in_the_way(over, &[*figure], &pose, view),
                "{over:?} hides {figure:?} from {pose:?}"
            );
        }
    }
    let degrees = pose.pitch.to_degrees();
    assert!((26.0..=38.0).contains(&degrees), "{degrees}");
}

#[test]
fn the_closing_shot_turns_off_the_front_when_one_winner_stands_before_another() {
    let aspect = VIEW.0 / VIEW.1;
    let view = (FIELD_OF_VIEW, aspect);
    // Facing +X, one winner a step before the other and barely beside it: straight from the front
    // the nearer hides most of the farther.
    let standing = [medium(6.0, 5.0), medium(5.0, 5.3)];
    let shot = Overview {
        standing: &standing,
        fallen: &[[8.0, 0.0, 6.0], [3.0, 0.0, 4.0]],
        footprint: &[],
        facing: Some([1.0, 0.0]),
        pitch: VICTORY_PITCH,
        highest_pitch: VICTORY_HIGHEST_PITCH,
    };
    let pose = overview(&shot, 0.0, view, &Room::open(0.5)).expect("figures");
    for (index, figure) in standing.iter().enumerate() {
        for (other, over) in standing.iter().enumerate() {
            assert!(
                other == index || !in_the_way(over, &[*figure], &pose, view),
                "{over:?} hides {figure:?} from {pose:?}"
            );
        }
    }
    // Side by side on the screen: their middles further apart than a body and a weapon's width
    // (the closing shot spaces each box 1.2 times its 0.44-height width).
    let eye = pose.eye();
    let level = (pose.target[0] - eye[0]).hypot(pose.target[2] - eye[2]);
    let right = [
        -(pose.target[2] - eye[2]) / level,
        0.0,
        (pose.target[0] - eye[0]) / level,
    ];
    let screen_x = |figure: &Figure, sign: f32| {
        let half = 0.22 * figure.height_m * sign;
        let [x, y, z] = figure.feet;
        let at = [
            x + right[0] * half,
            y + figure.height_m * 0.5,
            z + right[2] * half,
        ];
        pose.project(at, FIELD_OF_VIEW, aspect).expect("in view")[0]
    };
    let apart = (screen_x(&standing[0], 0.0) - screen_x(&standing[1], 0.0)).abs();
    let width = |figure: &Figure| (screen_x(figure, 1.0) - screen_x(figure, -1.0)).abs();
    let needed = (width(&standing[0]) + width(&standing[1])) * 0.5 * 1.2;
    assert!(apart >= needed, "{apart} < {needed} from {pose:?}");
    // Still from their front half.
    assert!(pose.eye()[0] > 5.5, "{pose:?}");
    let degrees = pose.pitch.to_degrees();
    assert!((26.0..=38.0).contains(&degrees), "{degrees}");
}

#[test]
fn the_follow_keeps_bystanders_out_from_under_the_turn_order() {
    let aspect = VIEW.0 / VIEW.1;
    let view = (FIELD_OF_VIEW, aspect);
    let room = Room {
        frame: Frame::around(
            &[Panel {
                edges: RAIL,
                rail: true,
            }],
            TRAY,
        ),
        ..Room::open(LOWEST_EYE_M)
    };
    let actor = medium(3.0, 2.0);
    let first = compose(&Subject::Idle(actor), &[], 0.6, view, &room);
    // A body lying where the first shot shows it under the rail, off to the actor's right.
    let eye = first.eye();
    let level = (first.target[0] - eye[0]).hypot(first.target[2] - eye[2]);
    let right = [
        -(first.target[2] - eye[2]) / level,
        (first.target[0] - eye[0]) / level,
    ];
    let ahead = [-right[1], right[0]];
    let mut under = None;
    for step in 0..60 {
        for reach in -20..=20 {
            let (side, on) = (step as f32 * 0.1, reach as f32 * 0.2);
            let feet = [
                actor.feet[0] + right[0] * side + ahead[0] * on,
                0.0,
                actor.feet[2] + right[1] * side + ahead[1] * on,
            ];
            let [across, down] = on_screen(&first, feet);
            if (RAIL[0] + 0.03..0.97).contains(&(across / VIEW.0))
                && (RAIL[1] + 0.05..RAIL[3]).contains(&(down / VIEW.1))
            {
                under.get_or_insert(feet);
            }
        }
    }
    let feet = under.expect("floor under the rail in the first shot");
    let body = Figure {
        feet,
        height_m: 0.5,
    };
    let pose = compose(&Subject::Idle(actor), &[body], 0.6, view, &room);
    let [left, _, right_edge, _] = screen_share(&pose, &body);
    assert!(
        right_edge <= RAIL[0] + 0.005 || left >= 1.0 || right_edge <= 0.0,
        "the body shows under the rail: {:?} ({pose:?})",
        [left, right_edge]
    );
}

#[test]
fn the_follow_never_puts_its_lens_in_a_bystander_standing_or_fallen() {
    let aspect = VIEW.0 / VIEW.1;
    let view = (FIELD_OF_VIEW, aspect);
    let actor = medium(3.0, 2.0);
    let first = compose(
        &Subject::Idle(actor),
        &[],
        0.6,
        view,
        &Room::open(LOWEST_EYE_M),
    );
    let eye = first.eye();
    // A body fallen right under the first eye, and one standing beside it.
    let fallen = Figure {
        feet: [eye[0], 0.0, eye[2]],
        height_m: 0.5,
    };
    let standing = medium(eye[0] + 0.6, eye[2] - 0.6);
    for other in [fallen, standing] {
        let pose = compose(
            &Subject::Idle(actor),
            &[other],
            0.6,
            view,
            &Room::open(LOWEST_EYE_M),
        );
        let eye = pose.eye();
        let nearest = [
            other.feet[0] - eye[0],
            eye[1].clamp(other.feet[1], other.feet[1] + other.height_m) - eye[1],
            other.feet[2] - eye[2],
        ];
        let apart =
            (nearest[0] * nearest[0] + nearest[1] * nearest[1] + nearest[2] * nearest[2]).sqrt();
        assert!(
            apart >= NEAREST_FIGURE_M,
            "{other:?} {apart:.2} m from {pose:?}"
        );
    }
}

#[test]
fn the_two_shot_and_the_follow_keep_the_actor_and_the_target_each_four_fifths_seen() {
    let view = (FIELD_OF_VIEW, VIEW.0 / VIEW.1);
    let rail = Panel {
        edges: RAIL,
        rail: true,
    };
    let room = Room {
        frame: Frame::around(&[rail], TRAY),
        ..Room::open(LOWEST_EYE_M)
    };
    let actor = medium(3.0, 2.0);
    // Crowded rooms where the shot that keeps every other figure whole and in the frame films
    // the actor or its target mostly behind a bystander.
    let rooms = [
        (
            medium(-0.6, 4.09),
            [(9.53, 9.86), (3.74, 2.25), (5.55, 4.74), (9.75, 1.58)],
            -1.63,
        ),
        (
            medium(5.62, 5.95),
            [(4.73, 9.86), (7.48, 7.5), (2.6, 1.39), (6.59, 5.35)],
            -0.31,
        ),
        (
            medium(2.97, 8.61),
            [(4.23, 1.85), (7.65, 3.8), (3.4, 0.26), (6.53, 7.89)],
            1.86,
        ),
        (
            medium(5.68, 9.84),
            [(4.02, 3.72), (7.32, 5.74), (3.69, 2.19), (3.81, 0.77)],
            -2.32,
        ),
    ];
    for (target, crowd, yaw) in rooms {
        let crowd = crowd.map(|(x, z)| medium(x, z));
        for subject in [Subject::TwoShot { actor, target }, Subject::Idle(actor)] {
            let pose = compose(&subject, &crowd, yaw, view, &room);
            for figure in subject.figures() {
                let hidden = hidden_share(&figure, &crowd, &pose, view);
                assert!(
                    hidden <= MOST_HIDDEN_SHARE,
                    "{figure:?} {hidden:.2} hidden from {pose:?}"
                );
            }
        }
    }
}

#[test]
fn a_tracking_shot_keeps_both_steps_readable_on_an_open_floor() {
    use crate::follow::{Take, compose_take};
    let room = Room::open(0.45);
    let walker = medium(2., 3.);
    let subject = Subject::Move {
        walker,
        ahead: [2., 0., 4.5],
    };
    let take = Take::for_subject(&subject, 0);
    let view = (take.fov, VIEW.0 / VIEW.1);
    for yaw in [0., 0.75, -0.9, 2.1, 3.] {
        let end = compose_take(&subject, &[], yaw, view, &room, Some(take));
        let start = take.entrance(end, &subject, &[], view.1, &room);
        for pose in [start, end] {
            assert!(pose.yaw.sin().abs() > 0.75, "foreshortened stride {pose:?}");
            let [x, y] = pose.project(walker.feet, view.0, view.1).unwrap();
            assert!(x.abs() < 0.9 && y.abs() < 0.9, "feet cropped at {x}, {y}");
        }
    }
}

#[test]
fn a_walk_across_a_crowded_room_keeps_the_camera_on_its_side() {
    let view = (FIELD_OF_VIEW, VIEW.0 / VIEW.1);
    let rail = Panel {
        edges: RAIL,
        rail: true,
    };
    let room = Room {
        frame: Frame::around(&[rail], TRAY),
        ..Room::open(LOWEST_EYE_M)
    };
    let crowd = [
        medium(2.0, 4.0),
        medium(5.5, 3.0),
        medium(4.0, 7.5),
        medium(7.0, 6.0),
        medium(1.0, 8.0),
    ];
    for start_yaw in [0.0, 1.2, 2.6, -2.0, -0.8] {
        let mut yaw = start_yaw;
        for step in 0..10 {
            let at = step as f32 * 0.6;
            let walker = medium(1.0 + at, 1.0 + at * 0.7);
            let ahead = [walker.feet[0] + 1.5, 0.0, walker.feet[2] + 1.05];
            let pose = compose(&Subject::Move { walker, ahead }, &crowd, yaw, view, &room);
            let turn = wrapped(pose.yaw - yaw).abs();
            assert!(
                turn <= YAW_KEPT + 1e-3,
                "from {start_yaw}, step {step}: swung {turn:.2} rad ({pose:?})"
            );
            yaw = pose.yaw;
        }
    }
}

#[test]
fn a_dolly_keeps_both_players_on_the_open_side_of_the_hud() {
    use crate::follow::{Take, compose_take};
    let mut room = Room::open(0.5);
    room.frame.left = 0.05;
    room.frame.right = 0.78;
    room.frame.top = 0.125;
    room.frame.bottom = 0.9;
    let mut coverage = std::collections::BTreeSet::new();
    for gap in [1.52, 7.62] {
        let subject = Subject::TwoShot {
            actor: medium(0., 0.),
            target: medium(gap, 0.),
        };
        for seed in 0..8 {
            let take = Take::for_subject(&subject, seed);
            coverage.insert(take.name);
            let aspect = 16. / 9.;
            let goal = compose_take(&subject, &[], 0.5, (take.fov, aspect), &room, Some(take));
            let start = take.entrance(goal, &subject, &[], aspect, &room);
            let mut previous = 0.;
            for frame in 0..=90 {
                let t = take.phase(frame as f64 * 1000. / 30.);
                assert!(t >= previous && t <= 1.);
                previous = t;
                let pose = Take::travel(start, goal, t);
                for f in subject.figures() {
                    for dy in [0., f.height_m] {
                        let [x, y] = pose
                            .project([f.feet[0], dy, f.feet[2]], take.fov, aspect)
                            .unwrap();
                        assert!((0.03..=0.80).contains(&(x * 0.5 + 0.5)), "{pose:?} at {t}");
                        assert!((0.10..=0.93).contains(&(0.5 - y * 0.5)), "{pose:?} at {t}");
                    }
                }
            }
            assert_eq!(previous, 1.);
        }
    }
    assert_eq!(coverage.len(), 6);
}

#[test]
fn death_closeups_keep_the_settled_body_above_the_damage_card() {
    let mut room = Room::open(0.5);
    room.frame.right = 0.77;
    for height_m in [1.13, 1.72, 2.8] {
        for aspect in [16. / 9., 1.2, 0.7] {
            let actor = Figure {
                feet: [0.; 3],
                height_m,
            };
            let view = (0.76, aspect);
            let upright = compose(&Subject::Idle(actor), &[], 0.32, view, &room);
            let pose = crate::follow::fallen(actor, upright, view, &room.frame);
            assert!(pose.distance_m >= 1.25 * upright.distance_m);
            let radius = (0.72 * height_m).max(1.15);
            for n in 0..64 {
                let (s, c) = (n as f32 * std::f32::consts::TAU / 64.).sin_cos();
                for y in [0., 0.52] {
                    let [x, y] = pose
                        .project([s * radius, y, c * radius], view.0, aspect)
                        .unwrap();
                    assert!((0.0..=0.77).contains(&(0.5 + x * 0.5)));
                    assert!((0.12..=0.73).contains(&(0.5 - y * 0.5)));
                }
            }
        }
    }
}

#[test]
fn repeated_attacks_keep_screen_direction_and_push_in_during_contact() {
    use crate::follow::{Take, compose_take};
    let pair = Subject::TwoShot {
        actor: medium(0., 0.),
        target: medium(1.5, 0.),
    };
    let room = Room::open(0.5);
    let mut yaw = 0.24;
    for seed in [10, 12, 13, 14, 18] {
        let take = Take::for_subject(&pair, seed);
        let pose = compose_take(&pair, &[], yaw, (take.fov, 1.78), &room, Some(take));
        assert!(pose.yaw.cos() > 0.);
        yaw = pose.yaw;
        let wide = take.opening_fov(take.contact_phase(-2200.));
        let tight = take.opening_fov(take.contact_phase(300.));
        assert!(wide > tight && (tight - take.fov).abs() < 1e-5);
    }
}

#[test]
fn a_focus_pull_and_iris_follow_the_contact_on_the_stage_clock() {
    use crate::follow::Take;
    let pair = Subject::TwoShot {
        actor: medium(0., 0.),
        target: medium(7., 0.),
    };
    let take = Take::for_subject(&pair, 0);
    let mut before = 0.;
    for offset in (-1200..=500).step_by(10) {
        let at = Take::focus_point(&pair, f64::from(offset)).unwrap();
        assert!(at[0] >= before && at[0] < 7.);
        before = at[0];
    }
    assert!(before > 6.);
    assert!(take.iris(0.) > take.iris(1.));
    assert!(take.iris(1.) < 2.5);
    assert!(Take::insert(true).pitch < Take::insert(false).pitch);
}

#[test]
fn long_reframes_cut_while_nearby_moves_cross_the_angle_wrap_smoothly() {
    use crate::follow::Take;
    let start = Pose {
        target: [0.; 3],
        distance_m: 5.,
        yaw: 3.1,
        pitch: 0.32,
    };
    let end = Pose { yaw: -3.1, ..start };
    assert!(!Take::requires_cut(start, end));
    assert!(Take::travel(start, end, 0.5).yaw.cos() < -0.99);
    assert!(Take::requires_cut(start, Pose { pitch: 1.09, ..end }));
    assert!(Take::requires_cut(
        start,
        Pose {
            target: [6., 0., 0.],
            ..end
        }
    ));
}

#[test]
fn the_parry_orbit_keeps_both_guards_under_the_banner_and_left_of_initiative() {
    use crate::follow::Take;
    let take = Take::parry();
    let room = Room {
        frame: Frame::around(
            &[Panel {
                edges: [0.78, 0.04, 0.96, 0.94],
                rail: true,
            }],
            [0., 0.77, 0.33, 1.],
        ),
        ..Room::open(1.5)
    };
    let aspect = 16. / 9.;
    for gap in [1.524, 1.524 * 2_f32.sqrt()] {
        let actor = medium(-gap * 0.5, 0.);
        let target = Figure {
            feet: [gap * 0.5, 0.08, 0.],
            height_m: 1.88,
        };
        let subject = Subject::TwoShot { actor, target };
        for yaw in [0., std::f32::consts::PI] {
            let end = crate::follow::compose_take(
                &subject,
                &[],
                yaw,
                (take.fov, aspect),
                &room,
                Some(take),
            );
            let start = take.entrance(end, &subject, &[], aspect, &room);
            let mut last = None;
            for i in -21..=27 {
                let ms = f64::from(i) * 1000. / 30.;
                let phase = take.contact_phase(ms);
                let mut pose = take.impact_pose(Take::travel(start, end, phase), ms);
                let fov = take.opening_fov(phase)
                    * (1. - 0.28 * take.impact_strength() * take.impact_zoom(ms));
                pose.balance_parry(actor, target, (fov, aspect));
                let mut centre = 0.;
                for f in [actor, target] {
                    let [x, _] = pose.project(f.middle(), fov, aspect).unwrap();
                    centre += x * 0.5;
                    let mut head = f.feet;
                    head[1] += f.height_m;
                    for point in [f.feet, head] {
                        let [x, y] = pose.project(point, fov, aspect).unwrap();
                        assert!(
                            (-0.86..0.44).contains(&x) && (-0.43..0.76).contains(&y),
                            "frame {i}: {x} {y}"
                        );
                    }
                }
                assert!((-0.29..-0.09).contains(&centre), "frame {i}: {centre}");
                if let Some(previous) = last {
                    assert!(wrapped(pose.yaw - previous).abs() < 0.048);
                }
                last = Some(pose.yaw);
            }
            assert!(
                wrapped(take.impact_pose(end, 720.).yaw - take.impact_pose(end, -550.).yaw).abs()
                    > 0.39
            );
        }
    }
}

#[test]
fn a_parry_and_an_unequal_pair_hold_the_action_above_the_result() {
    use crate::follow::Take;
    let first = Take::unequal(None);
    let reply = Take::unequal(Some(first));
    assert!(first.fov < reply.fov && first.pitch < reply.pitch);
    assert_eq!(Take::unequal(Some(reply)).name, first.name);
    let rejoin = Take::unequal(Some(Take::parry()));
    let recoil = Take::unequal(Some(rejoin));
    assert!(rejoin.fov > reply.fov && recoil.fov < first.fov);
    for take in [first, reply, rejoin, recoil, Take::parry()] {
        let parry = take.name == "parry";
        let gap = if parry { 1.524 } else { 3.88 };
        let actor = medium(-gap * 0.5, 0.);
        let target = Figure {
            feet: [gap * 0.5, 0., 0.],
            height_m: if parry { 1.7 } else { 3.55 },
        };
        let pair = Subject::TwoShot { actor, target };
        let view = (take.fov, 16. / 9.);
        for yaw in [0., std::f32::consts::PI] {
            let fitted =
                crate::follow::compose_take(&pair, &[], yaw, view, &Room::open(0.5), Some(take));
            let mut shot = take.impact_pose(fitted, 0.);
            let fov = view.0 * (1. - 0.28 * take.impact_strength() * take.impact_zoom(0.));
            let class = Some(df_rig::WeaponClass::Polearm);
            if parry {
                shot.balance_parry(actor, target, (fov, view.1));
            } else {
                shot.balance_melee(actor, target, (fov, view.1), 0., class, false);
            }
            let stepover = crate::animator::sole_contact::Advance::distance(
                df_rig::Vec3::new(gap, 0., 0.),
                actor.height_m,
                class,
            );
            let action = if parry {
                crate::animator::Crossing::between(
                    (df_rig::Vec3::from_array(actor.feet), actor.height_m),
                    (df_rig::Vec3::from_array(target.feet), target.height_m),
                    0.,
                )
                .unwrap()[0]
                    .point
                    .to_array()
            } else {
                target.middle()
            };
            for point in [
                action,
                [actor.feet[0] + stepover.x, 0., 0.],
                [target.feet[0], target.height_m, 0.],
            ] {
                let [x, y] = shot.project(point, fov, view.1).unwrap();
                assert!(
                    (-0.88..0.515).contains(&x) && (-0.55..0.79).contains(&y),
                    "{} {point:?}: {x} {y}",
                    take.name
                );
            }
        }
    }
}

#[test]
fn a_large_defender_and_the_stepping_attacker_share_the_clear_tv_gate() {
    let view = (0.49, 16. / 9.);
    let a = medium(-2., 0.);
    let b = Figure {
        feet: [2., 0., 0.],
        height_m: 3.6,
    };
    for yaw in [0., std::f32::consts::PI] {
        use crate::animator::sole_contact::Advance;
        let class = Some(df_rig::WeaponClass::Polearm);
        let distance = Advance::distance(df_rig::Vec3::new(4., 0., 0.), a.height_m, class);
        for frame in -19..=31 {
            let delta = frame as f32 / 30.;
            let mut camera = Pose {
                target: [0., 1.75, 0.],
                pitch: 0.25,
                yaw,
                distance_m: 10.2,
            };
            camera.balance_melee(a, b, view, delta, class, false);
            let [x, _] = camera.project(b.middle(), view.0, view.1).unwrap();
            let mut actor = a.middle();
            actor[0] += Advance::attack(delta, distance, a.height_m, class).root.x;
            let [u, _] = camera.project(actor, view.0, view.1).unwrap();
            assert!(
                (x + u) * 0.25 + 0.5 < 0.47,
                "yaw {yaw} time {delta} x {x} u {u}"
            );
            assert!(
                x.max(u) < 0.50 && x.min(u) > -0.88,
                "yaw {yaw} time {delta} x {x} u {u}"
            );
        }
    }
}

#[test]
fn melee_dolly_uses_free_headroom_and_releases_after_the_recoil() {
    let view = (0.50, 16. / 9.);
    let a = medium(-2., 0.);
    let b = Figure {
        feet: [2., 0., 0.],
        height_m: 3.6,
    };
    for yaw in [0., std::f32::consts::PI] {
        let start = Pose {
            target: [0., 1.7, 0.],
            pitch: 0.30,
            yaw,
            distance_m: 15.,
        };
        let shot = |time| {
            let mut pose = start;
            pose.balance_melee(a, b, view, time, Some(df_rig::WeaponClass::Polearm), false);
            pose
        };
        assert_eq!(shot(-0.90).distance_m, start.distance_m);
        assert_eq!(shot(1.25).distance_m, start.distance_m);
        let impact = shot(0.);
        assert!(impact.distance_m < start.distance_m * 0.83);
        for time in [0., 0.14, 0.32] {
            let pose = shot(time);
            assert!(pose.distance_m < start.distance_m * 0.90);
            use crate::animator::sole_contact::Advance;
            let travel = Advance::distance(
                df_rig::Vec3::new(4., 0., 0.),
                a.height_m,
                Some(df_rig::WeaponClass::Polearm),
            );
            let x = a.feet[0]
                + Advance::attack(time, travel, a.height_m, Some(df_rig::WeaponClass::Polearm))
                    .root
                    .x;
            for point in [b.feet, [2., 3.6, 0.], [x, 0., 0.], [x, a.height_m, 0.]] {
                let [x, y] = pose.project(point, view.0, view.1).unwrap();
                assert!(
                    (-0.88..0.51).contains(&x) && (-0.62..0.72).contains(&y),
                    "{point:?} {x} {y}"
                );
            }
        }
    }
}

#[test]
fn second_heavy_swing_separates_the_raised_head_from_the_face() {
    use crate::follow::{Take, compose_take};
    let mut room = Room {
        frame: Frame {
            top: 0.125,
            bottom: 0.90,
            ..Frame::around(
                &[
                    Panel {
                        edges: [0.775, 0.04, 0.96, 0.94],
                        rail: true,
                    },
                    Panel {
                        edges: [0.405, 0.04, 0.595, 0.12],
                        rail: false,
                    },
                ],
                [0., 0.69, 0.35, 1.],
            )
        },
        ..Room::open(0.3)
    };
    room.scenery = Scenery::of(&GridView {
        cols: 12,
        rows: 12,
        square_m: 1.524,
        origin_m: [-13.948, -0.15, -9.172],
        heights: (0..144)
            .map(|i| Some(-0.15 - 0.10 * ((i % 12 + i / 12) as f32 - 15.)))
            .collect(),
        walls: Vec::new(),
        source: GridSource::Flat,
        drape_cm: Vec::new(),
    });
    room.view_cut = true;
    // Measured wind-up offsets in metres, relative to the neck, on
    // a diagonal approach. Scale them with the performer's height.
    for scale in [1., 0.68, 1.8] {
        let actor = Figure {
            height_m: 1.95 * scale,
            feet: [-2.518, -0.15, 3.782],
        };
        let target = Figure {
            feet: [
                -2.518 + 1.524 * scale,
                -0.15 - 0.20 * scale,
                3.782 + 1.524 * scale,
            ],
            height_m: 1.8 * scale,
        };
        let subject = Subject::TwoShot { actor, target };
        let take = Take::for_subject(&subject, 17).heavy_exchange(true);
        let view = (take.fov, 16. / 9.);
        let end = compose_take(&subject, &[], -0.45, view, &room, Some(take));
        assert!(take.impact_zoom(-176.) < 0.15);
        assert!(take.impact_zoom(0.) > 0.90);
        let pose = take.impact_pose(end, -176.);
        // A screen-relative correction must cover the exposed tip at
        // the crest without shifting the later recovery by the same amount.
        assert!(pose.target[1] > end.target[1] + 0.017 * end.distance_m);
        assert!(pose.distance_m > end.distance_m * 1.045);
        assert_eq!(take.impact_pose(end, 450.).distance_m, end.distance_m);
        assert!((take.impact_pose(end, 1600.).target[1] - end.target[1]).abs() < 0.001);
        assert!(pose.pitch <= 0.27, "{pose:?}");
        let project = |x: f32, y: f32, z: f32| {
            let [u, v] = pose
                .project(
                    [-2.518 + x * scale, -0.15 + y * scale, 3.782 + z * scale],
                    view.0,
                    view.1,
                )
                .unwrap();
            [u * 640., v * 360.]
        };
        let [x, y] = project(0., 1.52, 0.);
        // The lower heel sweeps across the face before the blade turns.
        // A check at the late downswing alone misses that overlap.
        let [heel_x, heel_y] = project(-0.33, 1.75, 0.62);
        assert!(
            (heel_x - x).hypot(heel_y - y) > 52.,
            "heel at face {pose:?}"
        );
        let [ax, ay] = project(0.028, 1.645, 0.75);
        let [bx, by] = project(0.168, 1.89, 0.94);
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
        let clearance = (x - ax - t * dx).hypot(y - ay - t * dy);
        assert!(
            clearance > 40.,
            "face clearance {clearance}px at {scale}x, {pose:?}"
        );
    }
}

#[test]
fn turning_to_a_second_opponent_keeps_the_actor_on_the_established_side() {
    use crate::follow::{Take, compose_take};
    let attacker = medium(0., 0.);
    for sign in [1., -1.] {
        let old = medium(sign * 1.5, 0.);
        let previous = Pose {
            target: [0., 0.8, 0.],
            distance_m: 8.,
            pitch: 0.28,
            yaw: 0.19,
        };
        for target in [
            medium(-sign * 1.5, 0.),
            medium(sign * 1.5, 1.),
            medium(-sign * 1.5, -1.5),
        ] {
            let subject = Subject::TwoShot {
                actor: attacker,
                target,
            };
            let seed = previous.next_exchange_yaw(attacker, old, target);
            let lens = Take::for_subject(&subject, 17).heavy_exchange(true);
            let view = (lens.fov, 16. / 9.);
            let pose = compose_take(&subject, &[], seed, view, &Room::open(0.3), Some(lens));
            for ms in [-600., 0., 370.] {
                let frame = lens.impact_pose(pose, ms);
                let x = |f: Figure| frame.project(f.middle(), view.0, view.1).unwrap()[0];
                assert!((x(target) - x(attacker)) * sign > 0.15);
            }
        }
    }
}

#[test]
fn a_melee_fall_keeps_the_attacker_across_the_frame_from_the_defender() {
    use crate::follow::{Take, paired_fall};
    let room = Room::open(0.30);
    let lens = Take::paired_landing();
    for h in [1.1, 1.85, 2.8] {
        for side in [1., -1.] {
            let standing = Figure {
                feet: [-side * h, 0., 0.],
                height_m: h,
            };
            let falling = Figure {
                feet: [0.; 3],
                height_m: h,
            };
            let old = Pose {
                target: [0., h * 0.5, 0.],
                pitch: 0.3,
                yaw: 0.,
                distance_m: h * 3.,
            };
            let head = [side * h * 0.33, h * 0.5, 0.08 * h];
            let chest = [side * h * 0.22, h * 0.35, 0.08 * h];
            for aspect in [4. / 3., 16. / 9., 2.35] {
                let pose = paired_fall(
                    [standing, falling],
                    old,
                    head,
                    chest,
                    (lens.fov, aspect),
                    &room,
                )
                .unwrap();
                for n in 0..=36 {
                    let t = f64::from(n) * 1000. / 30.;
                    let sample = lens.drift(pose, t);
                    let fov = lens.opening_fov(lens.phase(t));
                    let project = |p| sample.project(p, fov, aspect).unwrap();
                    for point in [
                        standing.feet,
                        [-side * h, h, 0.],
                        falling.feet,
                        head,
                        chest,
                        [0.63 * side * h, 0., 0.],
                    ] {
                        let [x, y] = project(point);
                        assert!(x.abs() < 0.92 && y.abs() < 0.8, "{point:?} {x} {y}");
                    }
                    assert!((project(head)[0] - project(standing.middle())[0]) * side > 0.2);
                }
            }
            let far = Figure {
                feet: [h * 4., 0., 0.],
                ..standing
            };
            assert!(
                paired_fall([far, falling], old, head, chest, (lens.fov, 1.78), &room).is_none()
            );
        }
    }
}

#[test]
fn fall_insert_changes_angle_and_protects_the_silhouette_through_the_push() {
    let take = crate::follow::Take::insert(false);
    assert!(take.iris(0.) < 3.3);
    for h in [1.1, 1.85, 3.55] {
        for sign in [-1., 1.] {
            let room = Room::open(0.34);
            let actor = Figure {
                feet: [0.; 3],
                height_m: h,
            };
            let old = Pose {
                target: [0., 0.61 * h, 0.],
                pitch: 0.45,
                yaw: 0.2,
                distance_m: 3. * h,
            };
            let view = (take.fov, 16. / 9.);
            let head = [0.46 * h * sign, 0.42 * h, -0.25 * h];
            let chest = [0.29 * h * sign, 0.28 * h, -0.18 * h];
            let pose = crate::follow::fall_insert(actor, old, head, chest, view, &room).unwrap();
            let angle = wrapped(pose.yaw - old.yaw).abs();
            assert!((0.34..0.79).contains(&angle));
            for i in 0..=32 {
                let ms = i as f64 * 33.333;
                let mut shot = take.drift(pose, ms);
                shot.centre_fall(chest, (ms / 430.).min(1.) as f32);
                let fov = take.opening_fov(take.phase(ms));
                for p in [head, chest, [-0.58 * h * sign, 0., 0.25 * h], [0., 0., 0.]] {
                    let [x, y] = shot.project(p, fov, view.1).unwrap();
                    assert!(
                        x.abs() < 0.94 && y.abs() < 0.81,
                        "height {h} frame {i} {p:?} {x} {y}"
                    );
                }
                assert!(shot.eye()[1] >= room.lowest_eye_m);
            }
            assert!(
                crate::follow::fall_insert(actor, old, [0., h, 0.], chest, view, &room).is_none()
            );
        }
    }
}

#[test]
fn a_settling_chest_moves_up_in_frame_without_lowering_the_eye() {
    let start = Pose {
        target: [0., 0.38, 0.],
        pitch: 0.34,
        yaw: 0.33,
        distance_m: 4.2,
    };
    let chest = [0., 0.15, 0.];
    let y = |p: Pose| p.project(chest, 0.48, 16. / 9.).unwrap()[1];
    let mut prev = y(start);
    for i in 0..=30 {
        let mut p = start;
        p.centre_fall(chest, i as f32 / 30.);
        assert!((p.eye()[1] - start.eye()[1]).abs() < 1e-5);
        let next = y(p);
        assert!(next >= prev - 1e-5 && next <= 0.0);
        prev = next;
    }
    assert!(prev.abs() < y(start).abs() * 0.3);
}

#[test]
fn a_landing_move_starts_at_the_exact_impact_pose() {
    let take = crate::follow::Take::insert(false);
    let impact = Pose {
        target: [1., 1.2, -2.],
        yaw: 0.55,
        pitch: 0.24,
        distance_m: 4.0,
    };
    assert_eq!(take.drift(impact, 0.), impact);
    assert_eq!(take.shot_phase(0., None), 0.);
    assert_eq!(take.shot_phase(1000., None), 1.);
}

#[test]
fn reaction_stays_on_the_incoming_axis_and_frames_the_fallen_body() {
    let mut room = Room::open(0.5);
    room.frame.right = 0.77;
    let actor = Figure {
        feet: [1., 0., 0.],
        height_m: 1.13,
    };
    let prior = Pose {
        target: [0., 1., 0.],
        yaw: 0.,
        pitch: 0.33,
        distance_m: 5.,
    };
    let lens = crate::follow::Take::insert(false);
    for aspect in [16. / 9., 1.22, 0.7] {
        let pose = crate::follow::reaction(actor, prior, None, &[], (lens.fov, aspect), &room);
        if aspect > 1.3 {
            let chest = [0.62, 0.29, 0.];
            let mut landing = pose;
            landing.centre_fall(chest, 1.);
            assert!(
                landing.project(chest, lens.fov, aspect).unwrap()[0].abs()
                    < pose.project(chest, lens.fov, aspect).unwrap()[0].abs()
            );
            assert_eq!(landing.target[1], pose.target[1]);
        }
        assert!(wrapped(pose.yaw - prior.yaw).abs() < 0.26);
        assert!(pose.pitch < 0.65);
        if aspect > 1.3 {
            assert!(pose.distance_m < 4.6);
        }
        for angle in 0..32 {
            let (s, c) = (std::f32::consts::TAU * angle as f32 / 32.).sin_cos();
            for y in [0., 0.43] {
                let [x, y] = pose
                    .project([1. + s * 0.81, y, c * 0.81], lens.fov, aspect)
                    .unwrap();
                assert!((0.0..=0.77).contains(&(0.5 + x * 0.5)));
                assert!((0.14..=0.735).contains(&(0.5 - y * 0.5)));
            }
        }
    }
}

#[test]
fn the_blast_insert_frames_a_sideways_fall_clear_of_the_hot_centre() {
    let mut room = Room::open(1.);
    room.frame.right = 0.77;
    let lens = crate::follow::Take::insert(false);
    let origin = [0., 0., 0.];
    for yaw in [-2.4_f32, -0.8, 0., 0.7, 2.5] {
        let (x, z) = yaw.sin_cos();
        let actor = Figure {
            feet: [6. * x, 0., 6. * z],
            height_m: 1.8,
        };
        for previous_yaw in [-2., 1.] {
            let prior = Pose {
                target: origin,
                distance_m: 14.,
                yaw: previous_yaw,
                pitch: 0.91,
            };
            let aspect = 16. / 9.;
            let shot =
                crate::follow::reaction(actor, prior, Some(origin), &[], (lens.fov, aspect), &room);
            let eye = shot.eye();
            assert!((eye[0] - actor.feet[0]) * x + (eye[2] - actor.feet[2]) * z > 0.);
            let [a, _] = shot.project(actor.feet, lens.fov, aspect).unwrap();
            let [b, _] = shot
                .project([7. * x, 0.2, 7. * z], lens.fov, aspect)
                .unwrap();
            assert!((b - a).abs() > 0.18);
            assert!((-0.95..0.53).contains(&b));
        }
    }
}

#[test]
fn archer_establishes_the_side_that_sees_a_sideways_defender() {
    use crate::follow::{Coverage, Receiver};
    let room = Room::open(0.5);
    for heading in [0., std::f32::consts::PI] {
        let receiver = Receiver {
            quadruped: false,
            heading: Some(heading),
        };
        let pair = [medium(0., 0.), medium(8., 0.)];
        let (_, draw) = Coverage::Bow.compose(
            pair,
            &[],
            heading + std::f32::consts::PI,
            16. / 9.,
            &room,
            receiver,
        );
        let (a, b) = Coverage::Receive.compose(pair, &[], draw.yaw, 16. / 9., &room, receiver);
        for yaw in [draw.yaw, a.yaw, b.yaw] {
            assert!((yaw - heading).cos() > 0.5, "facing {heading}, shot {yaw}");
        }
    }
}

#[test]
fn reverse_faces_the_defender_without_crossing_the_shot_axis() {
    use crate::follow::{Coverage, Receiver};
    let pair = [medium(0., 0.), medium(9., 0.)];
    let room = Room::open(0.5);
    for yaw in [0., 3.1] {
        for heading in [-std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2] {
            let (start, end) = Coverage::Receive.compose(
                pair,
                &[],
                yaw,
                16. / 9.,
                &room,
                Receiver {
                    quadruped: false,
                    heading: Some(heading),
                },
            );
            for angle in [start.yaw, end.yaw] {
                assert!(
                    (angle - heading).cos() > 0.28,
                    "rear view {angle} vs {heading}"
                );
                assert!(angle.cos() * yaw.cos() > 0.);
            }
        }
    }
}

#[test]
fn bow_profile_keeps_face_and_arrow_clear_of_the_turn_order() {
    use crate::follow::{Coverage, Take};
    let mut room = Room::open(0.50);
    room.frame.right = 0.77;
    assert!(Coverage::BowReturn.take().fov < Coverage::Bow.take().fov);
    for shot in [Coverage::Bow, Coverage::BowReturn] {
        let take = shot.take();
        for h in [1.05, 1.42, 1.78, 2.12] {
            let archer = Figure {
                feet: [0.; 3],
                height_m: h,
            };
            for yaw in [0., 3.1] {
                let aspect = 16. / 9.;
                let (from, to) = shot.compose(
                    [archer, medium(9., 0.)],
                    &[],
                    yaw,
                    aspect,
                    &room,
                    Default::default(),
                );
                for i in 0..=12 {
                    let t = i as f32 / 12.;
                    let pose = Take::travel(from, to, t);
                    let fov = take.opening_fov(t);
                    let project = |x, y| pose.project([x, y, 0.], fov, aspect).unwrap()[0];
                    let head = project(0., h);
                    let tip = project(0.82, 0.78 * h);
                    let grip = project(0.36 * h, 0.78 * h);
                    let hand = project(0.025 * h, 0.78 * h);
                    assert!((grip - hand).abs() > 0.22);
                    assert!(
                        (-0.98..0.54).contains(&tip) && (-0.98..0.54).contains(&head),
                        "{h} side {yaw} at {t} head {head} tip {tip}"
                    );
                }
            }
        }
    }
}

#[test]
fn draw_and_receive_frame_their_subject_on_one_side_of_the_flight() {
    use crate::follow::{Coverage, Take};
    let mut room = Room::open(0.5);
    room.frame.left = 0.05;
    room.frame.right = 0.77;
    room.frame.top = 0.12;
    room.frame.bottom = 0.90;
    for gap in [3.05, 7.62] {
        let actor = medium(0., 0.);
        let target = Figure {
            feet: [gap, 0., 0.],
            height_m: 1.12,
        };
        let extras = [medium(1.52, 0.18)];
        for initial in [-2.95, 0.2] {
            for aspect in [16. / 9., 1.2, 0.8] {
                let mut yaw = initial;
                for angle in [Coverage::Draw, Coverage::Receive] {
                    let take = angle.take();
                    let principal = angle.figure(actor, target);
                    let (start, end) = angle.compose(
                        [actor, target],
                        &extras,
                        yaw,
                        aspect,
                        &room,
                        Default::default(),
                    );
                    for frame in 0..=12 {
                        let t = frame as f32 / 12.;
                        let p = Take::travel(start, end, t);
                        let fov = take.opening_fov(t);
                        assert!(p.yaw.cos() * initial.cos() > 0., "crossed axis {p:?}");
                        let mut head = principal.feet;
                        head[1] += principal.height_m;
                        let [x, y] = p.project(head, fov, aspect).unwrap();
                        assert!(
                            (0.05..0.77).contains(&(0.5 + x * 0.5)),
                            "outside rail {angle:?} {p:?}"
                        );
                        assert!(
                            (0.11..0.62).contains(&(0.5 - y * 0.5)),
                            "head {angle:?} {p:?}"
                        );
                        assert!(
                            crate::follow::hidden_share(&principal, &extras, &p, (fov, aspect))
                                < 0.15,
                            "ally hides {angle:?} {p:?}"
                        );
                    }
                    if angle == Coverage::Draw {
                        // For an eastward shot a positive x offset puts the
                        // lens in front of the actor. Leave more profile at short range.
                        let offset = end.yaw.sin();
                        assert!(offset > 0., "rear draw {end:?}");
                        if gap > 4.6 {
                            assert!(offset > 0.44, "long draw {end:?}");
                        } else {
                            assert!(offset < 0.40, "short draw {end:?}");
                        }
                    }
                    let share = crate::follow::figure_share(&principal, &end, take.fov, aspect);
                    assert!(
                        share > if angle == Coverage::Draw { 0.66 } else { 0.44 },
                        "undersized {angle:?} {share}"
                    );
                    yaw = end.yaw;
                }
            }
        }
    }
}
#[test]
fn reverse_cuts_after_release_before_impact_and_never_switches_back() {
    use crate::follow::Coverage;
    assert_eq!(Coverage::at(1600., 1900., 1600.), Coverage::Draw);
    assert_eq!(Coverage::at(1600., 1900., 1750.), Coverage::Receive);
    assert_eq!(Coverage::at(1600., 1900., 3500.), Coverage::Receive);
}
#[test]
fn critical_zoom_peaks_at_the_hit_and_clears_for_the_damage_dice() {
    let take = crate::follow::Take::insert(false).melee(true, None);
    assert_eq!(take.impact_zoom(-680.), 0.);
    assert!(take.impact_zoom(0.) > 0.9);
    assert_eq!(take.impact_zoom(280.), 1.);
    assert_eq!(take.impact_zoom(1900.), 0.);
}

#[test]
fn ordinary_melee_moves_closer_without_stealing_the_critical_shot() {
    use crate::follow::Take;
    let pair = Subject::TwoShot {
        actor: medium(0., 0.),
        target: medium(1.5, 0.),
    };
    let far = Subject::TwoShot {
        actor: medium(0., 0.),
        target: medium(7., 0.),
    };
    for seed in 0..8 {
        let ordinary = Take::for_subject(&pair, seed);
        for take in [ordinary, ordinary.melee(false, Some(ordinary))] {
            assert!((0.4..0.6).contains(&take.impact_strength()));
        }
        assert_eq!(ordinary.melee(true, None).impact_strength(), 1.);
        assert_eq!(Take::for_subject(&far, seed).impact_strength(), 0.);
    }
}

#[test]
fn hit_matte_respects_reveal_recoil_and_the_next_roll() {
    let mut shots = crate::follow::Exchange::default();
    shots.push(1, 1300., None);
    shots.mark_hit(980.);
    assert!(!shots.letterbox(979.));
    assert_eq!(shots.hit_pan(979.), 0.);
    assert_eq!(shots.hit_pan(1370.), 1.);
    assert_eq!(shots.hit_pan(2100.), 0.);
    assert!(shots.letterbox(980.) && shots.letterbox(1300.));
    assert!(!shots.letterbox(1840.));
    shots.push(2, 2100., None);
    shots.advance(1710., None);
    assert!(!shots.letterbox(2100.));
    shots.push(3, 3000., Some(2100.));
    shots.mark_hit(2080.);
    shots.advance(2550., None);
    assert!(!shots.letterbox(2099.) && shots.letterbox(2100.));
    assert!(shots.letterbox(2519.) && shots.letterbox(2520.));
    shots.clear();
    assert!(!shots.letterbox(3000.));
}

#[test]
fn a_short_exchange_keeps_room_to_recover_on_both_lenses() {
    use crate::animator::sole_contact::Advance;
    use crate::follow::Take;
    let first = Take::close_exchange(None);
    let second = Take::close_exchange(Some(first));
    assert!(second.fov < first.fov && second.pitch < first.pitch);
    assert_eq!(Take::close_exchange(Some(second)).name, first.name);
    let actor = medium(-1.078, 0.);
    let target = Figure {
        feet: [1.078, 0., 0.],
        height_m: 2.1,
    };
    let class = Some(df_rig::WeaponClass::Dagger);
    let distance = Advance::distance(df_rig::Vec3::new(2.156, 0., 0.), actor.height_m, class);
    for take in [first, second] {
        let view = (take.fov, 16. / 9.);
        let pair = Subject::TwoShot { actor, target };
        let base = crate::follow::compose_take(&pair, &[], 0., view, &Room::open(0.5), Some(take));
        for frame in -16..20 {
            let time = frame as f32 / 30.;
            let mut lens = take.impact_pose(base, f64::from(time) * 1000.);
            let fov = view.0
                * (1. - 0.28 * take.impact_strength() * take.impact_zoom(f64::from(time) * 1000.));
            lens.balance_melee(
                actor,
                target,
                (fov, view.1),
                time,
                class,
                take.name == "answer",
            );
            if frame == 0 {
                let eye = lens.eye();
                if take.name == "engage" {
                    assert!(
                        eye[0] > target.feet[0],
                        "first angle must see the attacker's face: {eye:?}"
                    );
                } else {
                    assert!(
                        lens.distance_m < base.distance_m * 0.86,
                        "no tight reply: {lens:?} vs {base:?}"
                    );
                }
            }
            if take.name == "answer" && (-1..=5).contains(&frame) {
                let [x, _] = lens.project(target.middle(), fov, view.1).unwrap();
                assert!((x - 0.088).abs() < 0.045, "receiver drifts at {frame}: {x}");
            }
            let mut point = actor.middle();
            point[0] += Advance::sample(time, distance, actor.height_m).root.x;
            for p in [point, target.middle()] {
                let [x, y] = lens.project(p, fov, view.1).unwrap();
                assert!(
                    (-0.85..0.49).contains(&x) && y.abs() < 0.73,
                    "{} at {frame} {x} {y}",
                    take.name
                );
            }
        }
    }
}

#[test]
fn the_reply_frames_both_sides_of_an_adjacent_square_exchange() {
    let take = crate::follow::Take::close_exchange(Some(crate::follow::Take::close_exchange(None)));
    for gap in [1.524, 2.156] {
        for yaw in [0., std::f32::consts::PI] {
            let actor = medium(-gap * 0.5, 0.);
            let target = medium(gap * 0.5, 0.);
            let view = (take.fov, 16. / 9.);
            let mut pose = Pose {
                target: [0., 0.85, 0.],
                yaw,
                pitch: take.pitch,
                distance_m: 8.,
            };
            pose.balance_melee(
                actor,
                target,
                view,
                0.,
                Some(df_rig::WeaponClass::Dagger),
                true,
            );
            let [x, _] = pose.project(target.middle(), view.0, view.1).unwrap();
            let expected = if yaw == 0. { 0.088 } else { -0.512 };
            assert!((x - expected).abs() < 0.035, "{gap} m at {yaw}: {x}");
        }
    }
}

#[test]
fn a_short_haft_reply_moves_closer_than_the_wide_guard_and_respects_the_reach() {
    let take = crate::follow::Take::close_exchange(Some(crate::follow::Take::close_exchange(None)));
    let view = (take.fov, 16. / 9.);
    for gap in [1.524, 2.156] {
        for yaw in [0., std::f32::consts::PI] {
            let a = medium(-0.5 * gap, 0.);
            let b = medium(0.5 * gap, 0.);
            let mut shot = Pose {
                target: [0., 0.85, 0.],
                yaw,
                pitch: take.pitch,
                distance_m: 12.,
            };
            shot.balance_melee(
                a,
                b,
                view,
                0.,
                Some(df_rig::WeaponClass::OneHandedHafted),
                true,
            );
            assert!(shot.distance_m < 11.);
            for f in [a, b] {
                let [x, y] = shot
                    .project([f.feet[0], f.height_m, 0.], view.0, view.1)
                    .unwrap();
                assert!(x.abs() < 0.96 && y.abs() < 0.88, "{gap} {x} {y}");
            }
        }
    }
}

#[test]
fn an_overfull_frame_backs_out_instead_of_abandoning_tracking() {
    let view = (0.33, 16. / 9.);
    for yaw in [0., std::f32::consts::PI] {
        let mut pose = Pose {
            target: [0., 0.5, 0.],
            yaw,
            pitch: 0.24,
            distance_m: 5.,
        };
        let a = medium(-2., 0.);
        let b = Figure {
            feet: [2., 0., 0.],
            height_m: 3.55,
        };
        pose.balance_melee(a, b, view, 0.65, Some(df_rig::WeaponClass::Polearm), false);
        assert!(pose.distance_m > 5.);
        for f in [a, b] {
            for point in [f.feet, [f.feet[0], f.height_m, 0.]] {
                let [x, y] = pose.project(point, view.0, view.1).unwrap();
                assert!(
                    (-0.881..0.511).contains(&x) && (-0.611..0.711).contains(&y),
                    "{x} {y}"
                );
            }
        }
    }
}

#[test]
fn a_critical_melee_uses_a_low_35mm_lens() {
    use crate::follow::Take;
    let pair = Subject::TwoShot {
        actor: medium(0., 0.),
        target: medium(1.5, 0.),
    };
    let t = Take::for_subject(&pair, 10).melee(true, None);
    assert!((10.125 / (0.5 * t.fov).tan() - 35.).abs() < 0.1);
    assert!(t.pitch < 0.22);
    let room = Room::open(0.5);
    for aspect in [0.8, 1.2, 16. / 9.] {
        for yaw in [0., 0.8, -2.2] {
            let shot =
                crate::follow::compose_take(&pair, &[], yaw, (t.fov, aspect), &room, Some(t));
            assert!(shot.pitch < 0.29, "overhead {shot:?}");
            assert!(shot.yaw.cos().abs() > 0.85, "foreshortened {shot:?}");
        }
    }
}

#[test]
fn intro_portraits_keep_each_face_clear_with_distinct_lenses() {
    use crate::follow::{Take, portrait};
    let room = Room::open(0.5);
    let mut lenses = std::collections::BTreeSet::new();
    for i in 0..4 {
        let take = Take::introduction(i);
        lenses.insert(take.fov.to_bits());
        let f = medium(0., 0.);
        let view = (take.fov, 16. / 9.);
        let shot = portrait(&[f], 0., take, view, &room).unwrap();
        let [x, y] = shot.project([0., f.height_m, 0.], view.0, view.1).unwrap();
        assert!(x.abs() < 0.15 && y < 0.80 && y > 0.22);
        assert!(shot.yaw.abs() < 1.1);
        assert!(shot.project(f.feet, view.0, view.1).unwrap()[1] > -0.96);
    }
    assert_eq!(lenses.len(), 4);
}

#[test]
fn tv_cast_fills_the_frame_without_cutting_off_tall_or_short_rigs() {
    use crate::follow::{Take, portrait};
    let room = Room::open(0.5);
    for height_m in [0.87, 1.15, 1.76, 2.4, 3.2] {
        for i in 0..4 {
            let take = Take::cast_portrait(i);
            let actor = Figure {
                height_m,
                ..medium(0., 0.)
            };
            let view = (take.fov, 16. / 9.);
            let pose = portrait(&[actor], 0., take, view, &room).unwrap();
            let top = pose.project([0., height_m, 0.], view.0, view.1).unwrap()[1];
            let foot = pose.project(actor.feet, view.0, view.1).unwrap()[1];
            assert!(
                foot > -0.95 && top < 0.95 && top - foot > 1.32,
                "{height_m}: {top} {foot}"
            );
        }
    }
}

#[test]
fn entrance_looks_into_the_survey_without_turning_the_actor_to_profile() {
    use crate::follow::{Take, portrait};
    let room = Room {
        scenery: Scenery::of(&GridView {
            cols: 12,
            rows: 12,
            square_m: 1.524,
            origin_m: [0.; 3],
            heights: vec![Some(0.); 144],
            walls: vec![],
            source: GridSource::Flat,
            drape_cm: vec![],
        }),
        ..Room::open(0.5)
    };
    for i in 0..4 {
        let take = Take::introduction(i);
        let view = (take.fov, 16. / 9.);
        let actor = medium(9., 9.);
        let pose = portrait(&[actor], 0., take, view, &room).unwrap();
        assert!(pose.pitch > take.fov * 0.5 + 0.10, "{pose:?}");
        assert!(pose.yaw.abs() < 0.60, "{pose:?}");
        assert!(pose.project(actor.feet, view.0, view.1).unwrap()[1] > -0.96);
    }
}

#[test]
fn winners_fill_the_portrait_while_heads_clear_the_banner() {
    use crate::follow::{Take, portrait};
    let take = Take::insert(true);
    let room = Room::open(0.5);
    for aspect in [16. / 9., 1.2, 0.70] {
        let actors = [medium(0., 0.), medium(1.52, 0.4)];
        let view = (take.fov, aspect);
        let shot = portrait(&actors, 0., take, view, &room).unwrap();
        for f in actors {
            let mut head = f.feet;
            head[1] += f.height_m;
            let [x, y] = shot.project(head, view.0, view.1).unwrap();
            assert!(
                x.abs() < 0.94 && (0.19..0.70).contains(&(0.5 - y * 0.5)),
                "{shot:?}"
            );
            let [_, y] = shot.project(f.feet, view.0, view.1).unwrap();
            assert!(0.5 - y * 0.5 < 0.97, "cropped feet {shot:?}");
            if aspect > 1.5 {
                let size = crate::follow::figure_share(&f, &shot, view.0, view.1);
                assert!(size > 0.62, "{shot:?} size {size}");
            }
        }
    }
}

#[test]
fn cinematic_moves_continue_during_damage_and_hold_the_winners() {
    use crate::follow::{Coverage, Take, portrait};
    let actors = [
        Figure {
            feet: [0., 0., 0.],
            height_m: 1.40,
        },
        medium(1.52, 0.4),
    ];
    let pair = Subject::TwoShot {
        actor: actors[0],
        target: actors[1],
    };
    let room = Room::open(0.5);
    let take = Take::insert(true);
    let view = (take.fov, 16. / 9.);
    let pose = portrait(&actors, 0., take, view, &room).unwrap();
    for i in 0..=63 {
        let t = f64::from(i) * 100.;
        let shot = take.drift(pose, t);
        for actor in actors {
            for y in [0., actor.height_m] {
                let mut point = actor.feet;
                point[1] += y;
                let [x, y] = shot
                    .project(point, take.opening_fov(take.phase(t)), view.1)
                    .unwrap();
                assert!(
                    x.abs() < 0.94 && (0.175..0.97).contains(&(0.5 - 0.5 * y)),
                    "cropped {shot:?}"
                );
            }
        }
    }
    for t in [
        Take::for_subject(&pair, 0).melee(true, None),
        Coverage::Receive.take(),
    ] {
        let a = t.drift(pose, 1200.);
        let b = t.drift(pose, 2800.);
        assert!((b.yaw - a.yaw).abs() > 0.11);
    }
    assert!((take.drift(pose, 6100.).yaw - take.drift(pose, 0.).yaw).abs() > 0.4);
    let fall = Take::insert(false);
    assert!(fall.drift(pose, 0.).distance_m > 1.15 * fall.drift(pose, 1650.).distance_m);
}

#[test]
fn critical_reaction_sweeps_through_the_slow_motion_frames() {
    use crate::follow::Take;
    let actor = Figure {
        feet: [1.52, 0., 0.],
        height_m: 1.12,
    };
    let target = Figure {
        feet: [0., 0., 0.],
        height_m: 1.40,
    };
    let pair = Subject::TwoShot { actor, target };
    let take = Take::for_subject(&pair, 0).melee(true, None);
    let aspect = 16. / 9.;
    let mut room = Room::open(0.5);
    room.frame.left = 0.04;
    room.frame.top = 0.125;
    room.frame.right = 0.76;
    room.frame.bottom = 0.9;
    room.frame.avoid.push([0., 0.69, 0.35, 1.]);
    let end = crate::follow::compose_take(&pair, &[], 0., (take.fov, aspect), &room, Some(take));
    let start = take.entrance(end, &pair, &[], aspect, &room);
    let mut first = None;
    for i in 0..=24 {
        let ms = f64::from(i) * 25. - 150.;
        let t = take.contact_phase(ms);
        let p = take.drift(Take::travel(start, end, t), 1500. + ms);
        let p = take.impact_pose(p, ms);
        let fov = take.opening_fov(t) * (1. - 0.28 * take.impact_zoom(ms));
        first.get_or_insert(p);
        for f in [actor, target] {
            let mut head = f.feet;
            head[1] += f.height_m;
            let [x, y] = p.project(head, fov, aspect).unwrap();
            assert!(
                (-0.92..0.54).contains(&x) && y < 0.85,
                "head {x} {y}: {p:?}"
            );
            let [_, y] = p.project(f.feet, fov, aspect).unwrap();
            assert!(y > -0.96, "feet {y}: {p:?}");
        }
        if i == 24 {
            assert!(wrapped(p.yaw - first.unwrap().yaw).abs() > 0.17);
            assert!(p.pitch > first.unwrap().pitch + 0.055);
        }
    }
}

#[test]
fn wolf_reaction_separates_the_legs_and_keeps_the_muzzle_in_view() {
    use crate::follow::{Coverage, Take};
    let mut room = Room::open(0.5);
    room.frame.left = 0.04;
    room.frame.right = 0.76;
    let animal = Figure {
        feet: [0., 0., 0.],
        height_m: 1.13,
    };
    let actor = medium(6., 0.);
    let setup = Coverage::Receive;
    let take = setup.take();
    for yaw in [0., 3.1] {
        for aspect in [16. / 9., 1.22, 0.82] {
            let (start, end) = setup.compose(
                [actor, animal],
                &[],
                yaw,
                aspect,
                &room,
                crate::follow::Receiver {
                    quadruped: true,
                    heading: None,
                },
            );
            assert!(
                end.yaw.sin() > 0.40 && end.yaw.cos().abs() > 0.65,
                "profile {end:?}"
            );
            for frame in 0..=18 {
                let ms = f64::from(frame) * 100.;
                let t = take.phase(ms);
                let pose = take.drift(Take::travel(start, end, t), ms);
                for pt in [
                    [-0.93, 0.42, 0.],
                    [0.91, 0.68, 0.],
                    [0.46, 0., 0.15],
                    [-0.43, 0., -0.15],
                ] {
                    let [x, y] = pose.project(pt, take.opening_fov(t), aspect).unwrap();
                    assert!(
                        (-0.93..0.55).contains(&x) && (-0.72..0.79).contains(&y),
                        "wolf {pt:?} -> {x}, {y}: {pose:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn travelling_arrow_keeps_its_silhouette_on_the_tv_until_contact() {
    let fov = 2. * (10.125_f32 / 52.).atan();
    for dist in [-14.4, -7., 7., 14.4] {
        for yaw in [0., std::f32::consts::PI] {
            let pair = [medium(0., 0.), medium(dist, 0.)];
            for i in 0..=24 {
                let t = i as f32 / 24.;
                let at = [dist * t, 1.15 + 1.5 * t * (1. - t), 0.];
                let pose = crate::follow::Coverage::chase(pair, yaw, at, t);
                assert!(
                    pose.pitch > fov * 0.5 + 0.10,
                    "horizon enters the tracking lens"
                );
                let project = |x| pose.project([x, at[1], 0.], fov, 16. / 9.).unwrap()[0];
                let tip = project(at[0]);
                let tail = project(at[0] - dist.signum() * 0.728);
                assert!((-0.92..0.58).contains(&tip) && (-0.92..0.58).contains(&tail));
                assert!((tip - tail).abs() * 640. > 94.);
            }
        }
    }
}

#[test]
fn receiving_move_keeps_the_incoming_point_and_face_visible_through_contact() {
    use crate::follow::Coverage;
    let lens = Coverage::Receive.take().opening_fov(0.);
    let room = Room::open(0.5);
    for dist in [-14.4, -7., 7., 14.4] {
        for aspect in [4. / 3., 16. / 9., 2.35] {
            let a = medium(0., 0.);
            let b = medium(dist, 0.);
            let (pose, _) =
                Coverage::Receive.compose([a, b], &[], 0., aspect, &room, Default::default());
            let lead = Coverage::reverse_lead(0., 575.);
            let start = 1. - lead as f32 / 575.;
            let entry = [dist * start, 1.11 + 1.8 * start * (1. - start), 0.];
            let mut last: Option<f32> = None;
            for step in 0..=24 {
                let t = start + (1. - start) * step as f32 / 24.;
                let tip = [dist * t, 1.11 + 1.8 * t * (1. - t), 0.];
                let (p, lens) = Coverage::receive_move(
                    pose,
                    entry,
                    lens,
                    aspect,
                    lead * step as f64 / 24.,
                    lead,
                );
                if let Some(prev) = last {
                    assert!((p.distance_m - prev).abs() < 0.38);
                }
                last = Some(p.distance_m);
                let [x, y] = p.project(tip, lens, aspect).unwrap();
                assert!(x.abs() < 0.64 && y.abs() < 0.59, "{x} {y}");
                let [x, y] = p
                    .project([b.feet[0], b.feet[1] + b.height_m, b.feet[2]], lens, aspect)
                    .unwrap();
                assert!(x.abs() < 0.87 && y.abs() < 0.87, "face {x} {y}");
                if step == 24 {
                    let (settled, _) =
                        Coverage::receive_move(pose, entry, lens, aspect, lead + 510., lead);
                    assert!((settled.distance_m - pose.distance_m).abs() < 0.01);
                }
            }
        }
    }
}

#[test]
fn long_spell_tracks_the_bolt_in_both_directions_inside_the_hud() {
    use crate::follow::{Coverage, Take};
    assert_eq!(
        Coverage::projectile(100., 650., 140., true, 1.78),
        Coverage::Draw
    );
    assert_eq!(
        Coverage::projectile(100., 650., 198., true, 1.78),
        Coverage::Draw
    );
    assert_eq!(
        Coverage::projectile(100., 650., 211., true, 1.78),
        Coverage::Pass
    );
    assert_ne!(
        Coverage::projectile(100., 650., 161., true, 0.8),
        Coverage::Pass
    );
    assert_ne!(
        Coverage::projectile(100., 650., 161., false, 1.78),
        Coverage::Pass
    );
    let mut room = Room::open(0.5);
    room.frame.right = 0.77;
    for dist in [-14.4, -9., -5., 5., 9., 14.4] {
        let a = medium(0., 0.);
        let b = medium(dist, 0.);
        let angle = Coverage::Pass;
        let take = angle.take();
        let aspect = 16. / 9.;
        let (start, end) = angle.compose([a, b], &[], 0., aspect, &room, Default::default());
        for i in 0..=24 {
            let t = i as f32 / 24.;
            let pose = Take::travel(start, end, t);
            let [x, y] = pose
                .project(
                    [dist * t, 1.14 + 0.4 * t * (1. - t), 0.],
                    take.opening_fov(t),
                    aspect,
                )
                .unwrap();
            assert!(
                (-0.96..0.56).contains(&x) && (-0.86..0.79).contains(&y),
                "{dist}, {t}, {x}, {y}"
            );
        }
    }
}

#[test]
fn short_spell_move_starts_wide_and_never_skips_the_group() {
    use crate::follow::Coverage;
    assert_eq!(
        Coverage::projectile(1000., 1380., 1050., true, 1.29),
        Coverage::Draw
    );
    let shot = Coverage::projectile(1000., 1380., 1080., true, 1.29);
    assert_eq!(shot, Coverage::Pass);
    let take = shot.take();
    assert_eq!(take.shot_phase(0., Some(-330.)), 0.);
    assert!(take.shot_phase(330., Some(0.)) < 0.55);
    assert_eq!(take.shot_phase(900., Some(570.)), 1.);
}

#[test]
fn the_staff_tip_leads_the_gesture_across_the_cut() {
    use crate::follow::Coverage;
    let mut room = Room::open(0.5);
    room.frame.right = 0.77;
    let caster = medium(0., 0.);
    let tip = [0.48, 1.38, 0.52];
    for distance in [5.5, 10., 15.] {
        let pair = [caster, medium(0., distance)];
        for aspect in [1.28, 1.78, 2.1] {
            let (opening, _) = Coverage::burst(pair, &[], -0.91, aspect, &room, Some(tip));
            let fov = Coverage::Pass.take().opening_fov(0.);
            let [x, y] = opening.project(tip, fov, aspect).unwrap();
            let head = opening
                .project([0., caster.height_m, 0.], fov, aspect)
                .unwrap();
            assert!((-0.94..0.54).contains(&x) && y.abs() < 0.88);
            assert!(
                x > head[0] + 0.045,
                "{distance}m, {aspect}, tip {x}, head {head:?}"
            );
        }
    }
}

#[test]
fn the_return_from_a_fall_opens_above_the_board_then_finds_the_next_actor() {
    use crate::follow::Take;
    let actor = Figure {
        feet: [2., 0., -3.],
        height_m: 1.8,
    };
    let take = Take::return_to_play();
    let subject = Subject::Idle(actor);
    for aspect in [1.3, 16. / 9., 2.1] {
        let room = Room::open(1.1);
        let end =
            crate::follow::compose_take(&subject, &[], 0.46, (take.fov, aspect), &room, Some(take));
        let start = take.entrance(end, &subject, &[], aspect, &room);
        assert!(start.pitch > end.pitch + 0.25);
        assert!(start.distance_m > end.distance_m * 1.4);
        assert!(take.iris(0.) > take.iris(1.));
        for frame in 0..=48 {
            let t = take.phase(frame as f64 * 1000. / 30.);
            let shot = Take::travel(start, end, t);
            for point in [
                actor.feet,
                [actor.feet[0], actor.feet[1] + actor.height_m, actor.feet[2]],
            ] {
                let [x, y] = shot.project(point, take.opening_fov(t), aspect).unwrap();
                assert!(x.abs() < 0.94 && y.abs() < 0.86);
            }
        }
    }
}

#[test]
fn tower_blast_stays_over_ground_and_frames_all_nine_targets() {
    use crate::follow::{Coverage, Take};
    let g = GridView {
        cols: 12,
        rows: 12,
        square_m: 1.524,
        origin_m: [-9.144, -0.15, -9.144],
        heights: vec![Some(-0.15); 144],
        walls: vec![],
        source: GridSource::Voxels,
        drape_cm: vec![],
    };
    let room = Room {
        scenery: Scenery::of(&g),
        frame: Frame::around(
            &[Panel {
                edges: [0.78, 0.04, 0.96, 0.94],
                rail: true,
            }],
            [0., 0.66, 0.32, 1.],
        ),
        ..Room::open(1.25)
    };
    let caster = Figure {
        feet: [-5.33, 0.70, -2.29],
        height_m: 1.76,
    };
    let group = [
        [3.81, -0.15, -0.76],
        [3.81, -0.25, 2.29],
        [4.57, -0.30, -3.05],
        [3.81, -0.35, 5.33],
        [3.81, -0.55, -6.86],
        [5.33, -0.30, 0.76],
        [5.33, -0.35, -0.76],
        [5.33, -0.40, 3.81],
        [5.33, -0.30, 2.29],
    ]
    .map(|feet| Figure {
        feet,
        height_m: if feet[0] == 4.57 { 2.9 } else { 1.8 },
    });
    let take = Coverage::Pass.take();
    for side in [-1., 1.] {
        let aspect = 16. / 9.;
        let (a, b) = Coverage::burst(
            [caster, group[0]],
            &group,
            side * 1.9,
            aspect,
            &room,
            Some([-4.54, 2.1, -2.0]),
        );
        for i in 0..=24 {
            let t = i as f32 / 24.;
            let shot = Take::travel(a, b, t);
            let fov = take.opening_fov(t);
            assert!(
                shot.pitch - fov * 0.5 > 0.19,
                "top of the lens points past the ground"
            );
            for actor in group {
                let [x, y] = shot.project(actor.middle(), fov, aspect).unwrap();
                assert!(
                    (-0.99..0.56).contains(&x) && (-0.88..0.88).contains(&y),
                    "at {t}, {actor:?} projects to {x}, {y}"
                );
            }
        }
    }
}

#[test]
fn burst_orbit_holds_all_three_defenders_through_the_saves() {
    use crate::follow::{Coverage, Take};
    let mut room = Room::open(0.5);
    room.frame.right = 0.77;
    let group = [medium(0., 0.), medium(1.52, 3.04), medium(1.52, -3.04)];
    for aspect in [1.28, 1.78, 2.1] {
        let (start, end) =
            Coverage::burst([medium(12., 0.), group[0]], &group, 0., aspect, &room, None);
        let take = Coverage::Pass.take();
        for i in 0..=20 {
            let elapsed = i as f64 * 300.;
            let t = take.shot_phase(elapsed, Some(elapsed - 810.));
            let pose = take.drift(Take::travel(start, end, t), elapsed);
            for f in group {
                let [x, y] = pose
                    .project(f.middle(), take.opening_fov(t), aspect)
                    .unwrap();
                assert!(
                    (-0.99..0.56).contains(&x) && (-0.8..0.8).contains(&y),
                    "aspect {aspect} at {elapsed}ms {x}, {y}"
                );
            }
        }
    }
}

#[test]
fn tv_arrival_moves_through_the_sweep_and_stops_at_the_composed_distance() {
    let fitted = Pose {
        target: [0., 0., 0.],
        yaw: 0.,
        pitch: 0.81,
        distance_m: 14.,
    };
    let end = [5., 0., 0.];
    let mut previous = crate::follow::arrive(fitted, end, 1100.);
    for frame in 0..48 {
        let p = crate::follow::arrive(fitted, end, 1040. - frame as f64 * 1000. / 30.);
        assert!(p.distance_m <= previous.distance_m && p.distance_m >= fitted.distance_m);
        assert!((p.target[0] - previous.target[0]).abs() < 0.012);
        previous = p;
    }
    assert_eq!(crate::follow::arrive(fitted, end, -600.), fitted);
}

#[test]
fn an_arrival_holds_the_ring_on_slopes_in_all_directions_and_tv_safe_areas() {
    let aspect = 16. / 9.;
    for rail in [0.69, 0.74, 0.76, 0.79, 0.83] {
        let lens = crate::follow::ARRIVAL_FOV;
        let edges = [rail, 0.08, 0.96, 0.71];
        let frame = Frame::around(&[Panel { rail: true, edges }], TRAY);
        for footprint in [1., 2., 4.] {
            let path = [
                [0., 0., 0.],
                [1.5, 0.2, 0.],
                [3., 0.4, -1.5],
                [4.5, 0.55, -3.],
                [6., 0.7, -4.5],
            ];
            let end = path[4];
            let walker = Figure {
                feet: end,
                height_m: 1.82 * footprint,
            };
            for i in 0..24 {
                let track = Pose {
                    yaw: i as f32 * std::f32::consts::TAU / 24.,
                    target: end,
                    pitch: 0.37,
                    distance_m: 5.,
                };
                let view = crate::follow::Arrival {
                    path: &path,
                    walker,
                    square: 1.5,
                    footprint,
                    nearby: &[],
                }
                .compose(
                    track,
                    (lens, aspect),
                    &Room {
                        frame: frame.clone(),
                        ..Room::open(0.)
                    },
                );
                let check = |p| {
                    let [x, y] = view.project(p, lens, aspect).unwrap();
                    let (u, v) = (0.5 + 0.5 * x, 0.5 - 0.5 * y);
                    assert!(
                        u > frame.left && u < frame.right && v > frame.top && v < frame.bottom,
                        "aspect {aspect}, heading {i}, footprint {footprint}: {p:?} -> {u},{v}"
                    );
                };
                for p in path {
                    check(p);
                }
                check([end[0], end[1] + walker.height_m, end[2]]);
                let r = 1.5 * (2.24 + 0.19 * footprint);
                for j in 0..64 {
                    let (s, c) = (j as f32 * std::f32::consts::TAU / 64.).sin_cos();
                    for y in [-0.23, 0.23] {
                        check([end[0] + r * s, end[1] + y, end[2] + r * c]);
                    }
                }
            }
        }
    }
}

#[test]
fn a_group_around_the_landing_stays_inside_the_gate() {
    let path = [
        [0., 0., 0.],
        [1.5, 0., -1.5],
        [3., 0., -3.],
        [4.5, 0., -4.5],
        [6., 0., -6.],
    ];
    let nearby = [medium(8., -5.), medium(10., -3.), medium(11., -7.)];
    let walker = medium(6., -6.);
    let shot = crate::follow::Arrival {
        path: &path,
        walker,
        nearby: &nearby,
        footprint: 1.,
        square: 1.5,
    };
    let aspect = 16. / 9.;
    for rail in [0.7, 0.76, 0.82] {
        let mut room = Room::open(0.);
        room.frame.right = rail;
        room.frame.top = 0.16;
        let fov = crate::follow::ARRIVAL_FOV;
        for i in 0..12 {
            let start = Pose {
                target: path[0],
                distance_m: 5.,
                pitch: 0.4,
                yaw: i as f32 * 0.51,
            };
            let end = shot.compose(start, (fov, aspect), &room);
            assert!(wrapped(end.yaw - start.yaw).abs() < 1.12);
            for f in nearby.into_iter().chain([walker]) {
                for p in [f.feet, [f.feet[0], f.height_m, f.feet[2]]] {
                    let [x, y] = end.project(p, fov, aspect).unwrap();
                    let u = 0.5 + 0.5 * x;
                    let v = 0.5 - 0.5 * y;
                    assert!(
                        u > room.frame.left
                            && u < room.frame.right
                            && v > room.frame.top
                            && v < 0.92,
                        "{i} {aspect} {u} {v}"
                    );
                }
            }
        }
    }
}

#[test]
fn an_arrival_keeps_the_whole_diagonal_clear_of_the_right_rail() {
    let path: Vec<[f32; 3]> = (0..6)
        .map(|i| [i as f32 * 1.524, 0., -(i as f32) * 1.524])
        .collect();
    let rail = 0.757;
    let pose = crate::follow::Pose {
        target: path[5],
        distance_m: 7.,
        pitch: 0.45,
        yaw: 0.22,
    };
    for aspect in [1.3, 1.78] {
        let frame = Frame {
            left: 0.05,
            right: rail,
            ..Frame::whole()
        };
        let framed = crate::follow::Arrival {
            path: &path,
            walker: medium(0., 0.),
            square: 1.524,
            footprint: 1.,
            nearby: &[],
        }
        .compose(
            pose,
            (0.71, aspect),
            &Room {
                frame,
                ..Room::open(0.)
            },
        );
        for p in &path {
            let [x, y] = framed.project(*p, 0.71, aspect).unwrap();
            assert!(x < 2. * rail - 1. && x > -1. && y.abs() < 1.);
        }
    }
}

#[test]
fn a_followup_card_releases_the_fallen_target_on_the_slow_stage_clock() {
    let mut beats = crate::follow::Exchange::default();
    beats.push(128, 9090.5, None);
    beats.push(135, 12656.6, None);
    beats.advance(9400., Some(135));
    assert_eq!(beats.contact().unwrap().0, 128, "protect the first recoil");
    beats.advance(10268.3, Some(131));
    assert_eq!(beats.contact().unwrap().0, 128, "ignore the damage card");
    beats.advance(10268.3, Some(135));
    assert_eq!(
        beats.contact().unwrap().0,
        135,
        "new attack already visible"
    );
}

#[test]
fn both_strikes_of_one_turn_get_a_closeup_through_their_own_contact() {
    let mut combo = crate::follow::Exchange::default();
    combo.push(60, 18392., None);
    combo.push(62, 21092., None);
    for at in [16625., 18392., 18812.] {
        combo.advance(at, None);
        assert_eq!(combo.contact(), Some((60, 18392.)));
    }
    combo.advance(19592., None);
    assert_eq!(combo.contact(), Some((62, 21092.)));
    assert_eq!(combo.release(), None);
    combo.clear();
    assert_eq!(combo.contact(), None);
}

#[test]
fn a_release_stays_with_its_own_impact_and_a_late_frame_skips_spent_beats() {
    let mut combo = crate::follow::Exchange::default();
    combo.push(3, 1000., Some(600.));
    combo.push(4, 1000., Some(610.));
    combo.push(6, 1200., None);
    combo.push(8, 1800., Some(1400.));
    combo.advance(1000., None);
    assert_eq!(combo.release(), Some((4, 610.)));
    combo.advance(1100., None);
    assert_eq!(combo.contact(), Some((6, 1200.)));
    assert_eq!(combo.release(), None);
    combo.advance(4000., None);
    assert_eq!(combo.release(), Some((8, 1400.)));
}

#[test]
fn a_second_attack_keeps_the_matte_without_predicting_the_verdict() {
    let mut shots = crate::follow::Exchange::default();
    shots.push(128, 8191., None);
    shots.mark_hit(7976.);
    shots.push(135, 11780., None);
    shots.advance(10000., Some(135));
    assert!(shots.continues_roll(10000., Some(135)));
    assert!(!shots.continues_roll(10000., None));
    assert!(!shots.continues_roll(10000., Some(128)));
    assert!(!shots.continues_roll(11781., Some(135)));
    shots.mark_hit(11600.);
    assert!(shots.continues_roll(10000., Some(135)));
    assert!(!shots.letterbox(10000.));
}

#[test]
fn paired_landing_keeps_room_for_the_head_on_either_side_of_the_cut() {
    for side in [-1., 1.] {
        for aspect in [4. / 3., 16. / 9., 2.35] {
            let mut pose = crate::follow::Pose {
                target: [0., 1., 0.],
                yaw: 0.,
                pitch: 0.31,
                distance_m: 9.,
            };
            let before = pose.eye();
            let heads = [[-1.63 * side, 1.24, 0.], [2.92 * side, 0.20, 0.39]];
            let feet = [[-1.76 * side, 0., 0.], [1.82 * side, 0., 0.]];
            let fov = crate::follow::Take::paired_landing().fov;
            let tip = [-3.2 * side, 0.61, 0.79];
            let after = pose.frame_landing(heads, feet, Some(tip), fov, aspect);
            assert!(pose.yaw * side < 0.);
            assert!(pose.project(tip, after, aspect).unwrap()[0].abs() <= 0.771);
            for (a, b) in before.into_iter().zip(pose.eye()) {
                assert!((a - b).abs() < 1e-4);
            }
            for p in heads.into_iter().chain(feet) {
                let [x, y] = pose.project(p, after, aspect).unwrap();
                assert!(x.abs() <= 0.781 && y.abs() <= 0.741, "{x}, {y}");
            }
        }
    }
}

#[test]
fn landing_uses_the_space_above_a_stooping_pair_without_moving_the_eye() {
    for h in [1.05, 1.85, 2.85] {
        for aspect in [4. / 3., 16. / 9., 2.35] {
            let mut pose = crate::follow::Pose {
                target: [0., 0.53 * h, 0.],
                yaw: 0.,
                pitch: 0.29,
                distance_m: h * 5.9,
            };
            let before = pose.eye();
            let heads = [[-0.42 * h, 0.59 * h, 0.], [0.83 * h, 0.19 * h, 0.]];
            let feet = [[-0.57 * h, 0., 0.], [0.51 * h, 0., 0.]];
            let fov = crate::follow::Take::paired_landing().fov;
            let after = pose.frame_landing(heads, feet, None, fov, aspect);
            assert!(after < fov && pose.pitch > 0.29);
            for (a, b) in before.into_iter().zip(pose.eye()) {
                assert!((a - b).abs() < 0.0001);
            }
            for p in heads.into_iter().chain(feet) {
                let [x, y] = pose.project(p, after, aspect).unwrap();
                assert!(x.abs() < 0.86 && y.abs() < 0.75);
            }
        }
    }
}

#[test]
fn portrait_horizontal_turn_strip_reserves_top_instead_of_inverting_right() {
    // At 948x1182 portrait, the turn order ladder switches to a horizontal top strip.
    let strip = Panel {
        edges: [0.013, 0.06, 0.987, 0.12],
        rail: true,
    };
    let frame = Frame::around(&[strip], [0.02, 0.80, 0.36, 0.98]);
    assert!(
        frame.right - frame.left >= 0.85,
        "horizontal strip must not collapse width: {frame:?}"
    );
    assert!(
        frame.top >= 0.13,
        "horizontal strip must reserve top margin: {frame:?}"
    );
    // In landscape, a vertical right rail still reserves the right side.
    let vertical = Panel {
        edges: RAIL,
        rail: true,
    };
    let wide = Frame::around(&[vertical], TRAY);
    assert!(
        wide.right <= RAIL[0],
        "vertical rail must reserve right edge: {wide:?}"
    );
}
