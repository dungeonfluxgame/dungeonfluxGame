use crate::feel::Shot;
use crate::follow::{
    FIGURE_SHARE_BAND, Figure, Frame, NEAR_FIELD_M, Panel, Pose, Room, Scenery, Spring, Subject,
    TWO_SHOT_LOWEST_PITCH, compose, fit_distance, framing, in_the_way, lean_into,
};
use crate::wire::{GridSource, GridView};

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

/// The battle camera's vertical field of view, and a 1920 by 1080 view.
const FIELD_OF_VIEW: f32 = 0.9;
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
    assert!((20.0..=35.0).contains(&pitch), "{what}: pitch {pitch}");
    // The eye stays above the roof cutaway's cut (2 m) and its clearance.
    assert!(
        pose.eye()[1] >= LOWEST_EYE_M - 1e-3,
        "{what}: eye {:?}",
        pose.eye()
    );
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
        // A melee blow on the next square, and a spell or a shot across the room.
        for (what, apart) in [("attack", 1.5), ("cast", 9.0), ("long shot", 14.0)] {
            let target = medium(3.0 + apart, 2.0);
            let pose = compose(
                &Subject::TwoShot { actor, target },
                &[],
                yaw,
                (FIELD_OF_VIEW, aspect),
                &Room::open(LOWEST_EYE_M),
            );
            assert_in_band(what, &pose, &actor);
            shown_px(&pose, &target);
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
        // actor at least a third of the height.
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
            assert!(
                (FIGURE_SHARE_BAND.0 - 0.005..=FIGURE_SHARE_BAND.1 + 0.005).contains(&share),
                "{what} from {yaw}: the actor fills {share:.2} ({pose:?})"
            );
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
    // still shows; the actor cannot then fill a third, so it is as large as both allow (a fifth).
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
    shown_px(&pose, &target);
    let share = shown_px(&pose, &actor) / VIEW.1;
    assert!(share >= 0.195, "{share:.2} ({pose:?})");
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
        // Two allies stand on the line from that eye to the actor, one of them near the eye.
        let eye = clear.eye();
        let on_line = |share: f32| {
            medium(
                actor.feet[0] + (eye[0] - actor.feet[0]) * share,
                actor.feet[2] + (eye[2] - actor.feet[2]) * share,
            )
        };
        let allies = [on_line(0.35), on_line(0.8)];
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
        let share = shown_px(&pose, &actor) / VIEW.1;
        assert!(share >= FIGURE_SHARE_BAND.0 - 0.005, "{what}: {share:.2}");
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
const TRAY: [f32; 4] = [0.04, 0.61, 0.37, 1.0];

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
                let across = right.min(TRAY[2]) - left.max(TRAY[0]);
                let down = bottom.min(TRAY[3]) - top.max(TRAY[1]);
                let inside = across.max(0.0) * down.max(0.0) / ((right - left) * (bottom - top));
                assert!(
                    inside <= 0.25,
                    "{what} from {yaw}: {inside:.2} of {figure:?} in the tray's corner"
                );
            }
            if let Subject::TwoShot { .. } = subject {
                let share = shown_px(&pose, &actor) / VIEW.1;
                assert!(
                    share >= 0.3,
                    "{what} from {yaw}: the actor fills {share:.2}"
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
    // With the view cut on, the wall between the eye and the actor is cut away: the first view
    // stands.
    let cut = Room {
        view_cut: true,
        ..room
    };
    let pose = compose(&Subject::Idle(actor), &[], 0.0, view, &cut);
    assert!(
        (pose.yaw - first.yaw).abs() < 1e-4,
        "{pose:?} turned from {first:?}"
    );
}
