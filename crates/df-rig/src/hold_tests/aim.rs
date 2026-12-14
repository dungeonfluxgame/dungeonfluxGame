//! Where a held weapon points (`WeaponHold::aim`), on the block figure: away from the body
//! and ahead, on in a straightening arm's line, along the line of the motion's two hands,
//! with neither end in the floor, and trailing in the world as a thing with weight does.
use std::f32::consts::FRAC_PI_2;

use super::arms::{GRIP, Pose, TwoHands, angle_between, assert_sound, place_weapon, smooth};
use super::{ARM_Y_M, Figure, X, Z, close_to, node, weapon};
use crate::hold::{OffHandHold, WeaponHold};
use crate::math::{Mat4, Quat, Transform, Vec3};
use crate::socket::SocketFrame;
use crate::solver::ArmSide;
use crate::weapon::WeaponClass;

/// The block figure's hips stand this high; upright, it faces this way.
const HIPS_Y_M: f32 = 0.95;
const AHEAD: Vec3 = Z;
/// The floor under the standing block figure (its foot bones less 0.08 m), with the 0.03 m a
/// weapon's ends keep above it.
const CLEAR_OF_FLOOR_Y_M: f32 = 0.03;
/// The motion's wrist has the weapon along this.
const POSED_SHAFT: Vec3 = Vec3::new(0.3, 0.8, 0.5);
/// A grip so near the body's middle, before a bent arm, that the weapon is left to the
/// motion's wrist.
const GRIP_AT_BODY: Vec3 = Vec3::new(-0.05, 1.15, 0.1);
const RIGHT_SHOULDER: Vec3 = Vec3::new(-0.18, ARM_Y_M, 0.0);
const ARM_M: f32 = 0.54;

fn unit(way: Vec3) -> Vec3 {
    way.normalized().expect("a direction")
}

/// `from` turned `share` of the way onto `to`.
fn turned(from: Vec3, to: Vec3, share: f32) -> Vec3 {
    Quat::IDENTITY
        .slerp(Quat::from_to(from, to), share)
        .rotate(from)
}

/// Where the body and the weapon arm alone point a weapon gripped at `grip` in the right
/// hand of the upright figure, and how far it is turned there.
fn by_body_and_arm(pose: &Pose, grip: Vec3) -> (Vec3, f32) {
    let [shoulder, _, _] = pose.joints(ArmSide::Right);
    let arm_m = pose.arm_length(ArmSide::Right);
    let hips = pose.worlds[node("hips")].translation();
    let middle = hips.lerp(shoulder.lerp(pose.joints(ArmSide::Left)[0], 0.5), 0.35);
    let away = grip - middle;
    let from_body = 0.75 * smooth((away.length() / arm_m - 0.25) / 0.25);
    let up_and_ahead = unit(unit(away) + Vec3::UP * 0.9 + AHEAD * 0.6);
    let out = grip - shoulder;
    let straight = smooth((out.length() / arm_m - 0.6) / 0.3);
    let carried = unit(unit(out) + AHEAD * (0.6 * (-unit(out).y).max(0.0)));
    (
        turned(up_and_ahead, carried, straight),
        from_body.max(straight),
    )
}

/// How far the motion's two hands are trusted, for an off hand holding at `off_at` whose
/// grip lies `along_m` from the weapon's, and the end of their line nearer `points`.
fn by_hands(points: Vec3, grip: Vec3, off_at: Vec3, along_m: f32) -> (Vec3, f32) {
    let line = unit(off_at - grip);
    let hands_say = if line.dot(points) < 0.0 { -line } else { line };
    let apart = (off_at - grip).length() / along_m.abs();
    let near = 1.0 - smooth((angle_between(points, hands_say) - 0.8) / 0.5);
    (hands_say, smooth((apart - 0.5) / 0.4) * near)
}

/// Where a weapon gripped at `grip` points with the motion's two hands heeded too.
fn by_hands_too(pose: &Pose, grip: Vec3, off_at: Vec3, along_m: f32) -> (Vec3, f32) {
    let (points, share) = by_body_and_arm(pose, grip);
    let (hands_say, sure) = by_hands(points, grip, off_at, along_m);
    (turned(points, hands_say, sure), share.max(sure))
}

/// The block figure with a weapon in its right hand.
struct Armed {
    figure: Figure,
    hold: WeaponHold,
    /// How much of the weapon lies toward its tip of the grip, and toward its butt.
    tip_m: f32,
    butt_m: f32,
}

impl Armed {
    fn new(class: WeaponClass, tip_m: f32, butt_m: f32) -> Self {
        let figure = Figure::new(false, true);
        let mut meta = weapon(class, 0.015, None);
        meta.length_m = tip_m + butt_m;
        meta.tip_offset_m = [0.0, tip_m, 0.0];
        let hold = WeaponHold::new(&figure.hand(ArmSide::Right), &meta, 1.0, 1.75).expect("fits");
        Self {
            figure,
            hold,
            tip_m,
            butt_m,
        }
    }

    /// The guard pose with the weapon's grip at `grip` and its shaft along `shaft`.
    fn posed(&self, grip: Vec3, shaft: Vec3) -> Pose {
        let mut pose = Pose::guard(&self.figure);
        place_weapon(&self.figure, &self.hold, &mut pose, grip, shaft);
        pose
    }

    fn weapon(&self, pose: &Pose) -> SocketFrame {
        self.hold.frame(pose.hand(ArmSide::Right), &Mat4::IDENTITY)
    }

    fn tip(&self, pose: &Pose) -> Vec3 {
        self.weapon(pose).basis().1
    }

    /// One frame of a hold not used before: it takes its direction at once.
    fn aim(&self, pose: &mut Pose) -> f32 {
        aim(
            &self.figure,
            &mut { self.hold },
            None,
            pose,
            &Mat4::IDENTITY,
            0.0,
        )
    }

    /// The weapon in `rest` aimed lies in `pose` with its tip along `tip`, turned about its
    /// grip by `turned_rad` (as the call said).
    fn assert_aimed(&self, rest: &Pose, pose: &Pose, tip: Vec3, turned_rad: f32, label: &str) {
        let (before, after) = (self.weapon(rest), self.weapon(pose));
        let off_rad = angle_between(after.basis().1, tip);
        assert!(off_rad < 2e-3, "{label}: {off_rad} rad off {tip:?}");
        let by_rad = angle_between(before.basis().1, tip);
        assert!(
            (turned_rad - by_rad).abs() < 2e-3,
            "{label}: said {turned_rad} of {by_rad}"
        );
        assert!(
            close_to(after.origin, before.origin, 2e-3),
            "{label}: about its grip"
        );
        assert_sound(&self.figure, pose, rest, label);
    }

    /// The height of the weapon's lower end in `pose`.
    fn low_end_y(&self, pose: &Pose) -> f32 {
        let weapon = self.weapon(pose);
        let (_, tip, _) = weapon.basis();
        let end_y = |along_m: f32| (weapon.origin + tip * along_m).y;
        end_y(self.tip_m).min(end_y(-self.butt_m))
    }
}

/// One frame of `hold`'s aim on `pose`.
fn aim(
    figure: &Figure,
    hold: &mut WeaponHold,
    off: Option<&mut OffHandHold>,
    pose: &mut Pose,
    placed: &Mat4,
    dt_s: f32,
) -> f32 {
    let (locals, worlds) = (&mut pose.locals, &mut pose.worlds);
    hold.aim(
        &figure.model.rig,
        &figure.profile,
        locals,
        worlds,
        placed,
        off,
        dt_s,
    )
}

#[test]
fn a_held_weapon_points_away_from_the_bodys_middle_up_and_ahead_the_more_the_further_its_grip() {
    let armed = Armed::new(WeaponClass::OneHandedBlade, 0.7, 0.2);
    let middle = Vec3::new(0.0, HIPS_Y_M + 0.35 * (ARM_Y_M - HIPS_Y_M), 0.0);
    // Grips before a bent arm, and how far each weapon is turned (in quarters of the way).
    let cases = [
        (GRIP_AT_BODY, 0.0),
        (Vec3::new(-0.1, 1.2, 0.15), 1.5),
        (Vec3::new(-0.2, 1.2, 0.22), 3.0),
    ];
    for (grip, quarters) in cases {
        for shaft in [POSED_SHAFT, Vec3::new(-0.6, -0.3, 0.7)] {
            let rest = armed.posed(grip, shaft);
            let before = armed.weapon(&rest);
            let label = format!("grip {grip:?}, shaft {shaft:?}");
            assert!(close_to(before.origin, grip, 1e-3), "{label}: within reach");
            assert!(
                (grip - RIGHT_SHOULDER).length() < 0.6 * ARM_M,
                "{label}: a bent arm"
            );
            let away = before.origin - middle;
            let share = 0.75 * smooth((away.length() / ARM_M - 0.25) / 0.25);
            assert!(
                (share * 4.0 - quarters).abs() < 0.05,
                "{label}: turned {share}"
            );
            let points = unit(unit(away) + Vec3::UP * 0.9 + AHEAD * 0.6);
            assert!(
                points.y > 0.5 && points.z > 0.5,
                "{label}: up and ahead, {points:?}"
            );
            let mut pose = rest.clone();
            let turned_rad = armed.aim(&mut pose);
            let tip = turned(before.basis().1, points, share);
            armed.assert_aimed(&rest, &pose, tip, turned_rad, &label);
            if quarters == 0.0 {
                assert!(
                    turned_rad == 0.0 && pose == rest,
                    "{label}: left to the motion"
                );
            }
        }
    }
    // Hands drawn back to the hip for a thrust still point the weapon ahead.
    let rest = armed.posed(Vec3::new(-0.3, 1.15, -0.15), Vec3::new(-0.3, 0.2, -0.9));
    let before = armed.weapon(&rest);
    assert!(
        unit(before.origin - middle).z < -0.4,
        "the grip is behind the body's middle"
    );
    let (points, share) = by_body_and_arm(&rest, before.origin);
    assert!(
        points.z > 0.1 && (share - 0.75).abs() < 1e-3,
        "it points {points:?}"
    );
    let mut pose = rest.clone();
    let turned_rad = armed.aim(&mut pose);
    let tip = turned(before.basis().1, points, share);
    armed.assert_aimed(&rest, &pose, tip, turned_rad, "drawn back to the hip");
}

#[test]
fn a_straightening_weapon_arm_carries_the_weapon_on_in_its_own_line() {
    let armed = Armed::new(WeaponClass::OneHandedHafted, 0.4, 0.1);
    let line = unit(Vec3::new(-0.3, 0.1, 0.9));
    // How far along the arm's length the grip stands from the shoulder, and how straight
    // the arm counts (in halves).
    for (reach, halves) in [(0.55, 0), (0.75, 1), (0.93, 2)] {
        for shaft in [POSED_SHAFT, Vec3::new(-0.6, 0.6, 0.2)] {
            let rest = armed.posed(RIGHT_SHOULDER + line * (reach * ARM_M), shaft);
            let before = armed.weapon(&rest);
            let label = format!("reach {reach}, shaft {shaft:?}");
            let out = before.origin - RIGHT_SHOULDER;
            let straight = smooth((out.length() / ARM_M - 0.6) / 0.3);
            assert_eq!(
                (straight * 2.0).round() as i32,
                halves,
                "{label}: straight {straight}"
            );
            let (points, share) = by_body_and_arm(&rest, before.origin);
            assert!(share >= straight - 1e-4, "{label}");
            let mut pose = rest.clone();
            let turned_rad = armed.aim(&mut pose);
            let tip = turned(before.basis().1, points, share);
            armed.assert_aimed(&rest, &pose, tip, turned_rad, &label);
            if halves == 2 {
                // Straight and level, it lies in the arm's line whatever the wrist said.
                let off_rad = angle_between(armed.tip(&pose), unit(out));
                assert!(
                    straight > 0.98 && off_rad < 0.05,
                    "{label}: {off_rad} rad off"
                );
            }
        }
    }
    // An arm hanging down carries the weapon on ahead of the body, not into the feet.
    let rest = armed.posed(RIGHT_SHOULDER - Vec3::UP * (0.9 * ARM_M), POSED_SHAFT);
    let before = armed.weapon(&rest);
    let hangs = unit(before.origin - RIGHT_SHOULDER);
    assert!(hangs.y < -0.99, "the arm hangs {hangs:?}");
    let carried = unit(hangs + AHEAD * (0.6 * -hangs.y));
    let mut pose = rest.clone();
    let turned_rad = armed.aim(&mut pose);
    assert!(carried.z > 0.45 && angle_between(armed.tip(&pose), carried) < 0.08);
    let (points, share) = by_body_and_arm(&rest, before.origin);
    let tip = turned(before.basis().1, points, share);
    armed.assert_aimed(&rest, &pose, tip, turned_rad, "a hanging arm");
}

/// The two-handed weapon's grip in the tests of the hands' line.
const TWO_HANDED_GRIP: Vec3 = Vec3::new(0.0, 1.2, 0.3);

#[test]
fn the_motions_two_hands_guide_the_weapon_along_their_line_whichever_hand_is_ahead() {
    let hands = TwoHands::new(WeaponClass::TwoHandedBlade, -0.18);
    let rest = hands.guard_with_weapon(TWO_HANDED_GRIP, POSED_SHAFT);
    let before = hands.weapon(&rest);
    let (points, share) = by_body_and_arm(&rest, before.origin);
    let about = unit(points.cross(X));
    // The hands' line lies this far off where the body and arm point the weapon; the off
    // hand is this share of the grips' spacing from the weapon hand's grip, behind it (-1) or
    // ahead of it (1); and how far the hands are trusted (in halves).
    let cases = [
        (0.5, 1.0, -1.0, 2, "apart as the grips are"),
        (0.5, 1.0, 1.0, 2, "apart, the off hand ahead"),
        (0.5, 0.7, -1.0, 1, "nearer than the grips"),
        (0.5, 0.45, -1.0, 0, "met"),
        (1.05, 1.0, -1.0, 1, "well off the body's line"),
        (1.05, 1.0, 1.0, 1, "well off, the off hand ahead"),
        (1.45, 1.0, -1.0, 0, "across the weapon"),
    ];
    for (off_rad, apart, ahead, halves, name) in cases {
        let line = Quat::from_axis_angle(about, off_rad).rotate(points);
        let mut rest = rest.clone();
        hands.place_off_hand(&mut rest, before.origin + line * (ahead * apart * 0.18));
        let off_at = hands.off_hold_point(&rest);
        let (hands_say, sure) = by_hands(points, before.origin, off_at, hands.along_m);
        assert_eq!(
            (sure * 2.0).round() as i32,
            halves,
            "{name}: trusted {sure}"
        );
        assert!(
            angle_between(hands_say, line) < 0.05,
            "{name}: the end nearer the body's"
        );
        let refined = turned(points, hands_say, sure);
        let mut pose = rest.clone();
        let (mut hold, mut off) = (hands.hold, hands.off);
        let here = Mat4::IDENTITY;
        let turned_rad = aim(
            &hands.figure,
            &mut hold,
            Some(&mut off),
            &mut pose,
            &here,
            0.0,
        );
        let after = hands.weapon(&pose);
        let tip = turned(before.basis().1, refined, share.max(sure));
        let off_tip_rad = angle_between(after.basis().1, tip);
        assert!(off_tip_rad < 2e-3, "{name}: {off_tip_rad} rad off");
        assert!(
            (turned_rad - angle_between(before.basis().1, tip)).abs() < 2e-3,
            "{name}"
        );
        assert!(
            close_to(after.origin, before.origin, 2e-3),
            "{name}: about its grip"
        );
        hands.assert_sound(&pose, &rest, name);
        match halves {
            // Wholly trusted, the weapon lies on the line through the two hands.
            2 => assert!(angle_between(after.basis().1, line) < 0.05, "{name}"),
            // Ignored, it points as it would with one hand.
            0 => {
                let alone = turned(before.basis().1, points, share);
                assert!(angle_between(after.basis().1, alone) < 2e-3, "{name}");
                assert_eq!(pose.arm_turns(ArmSide::Left), rest.arm_turns(ArmSide::Left));
            }
            _ => {}
        }
    }
}

#[test]
fn hands_whose_order_reverses_between_two_frames_do_not_swap_the_weapons_ends() {
    let hands = TwoHands::new(WeaponClass::TwoHandedBlade, -0.18);
    let rest = hands.guard_with_weapon(TWO_HANDED_GRIP, POSED_SHAFT);
    let grip = hands.weapon(&rest).origin;
    let (points, _) = by_body_and_arm(&rest, grip);
    let line = Quat::from_axis_angle(unit(points.cross(X)), 0.4).rotate(points);
    // The off hand behind the weapon hand on the hands' line, then ahead of it.
    let [mut behind, mut ahead] = [-1.0, 1.0].map(|side| {
        let mut pose = rest.clone();
        hands.place_off_hand(&mut pose, grip + line * (side * 0.17));
        pose
    });
    let off_at = [&behind, &ahead].map(|pose| hands.off_hold_point(pose));
    assert!(
        unit(off_at[0] - grip).dot(unit(off_at[1] - grip)) < -0.99,
        "the order reversed"
    );
    let (mut hold, mut off) = (hands.hold, hands.off);
    let here = Mat4::IDENTITY;
    aim(
        &hands.figure,
        &mut hold,
        Some(&mut off),
        &mut behind,
        &here,
        1.0 / 60.0,
    );
    aim(
        &hands.figure,
        &mut hold,
        Some(&mut off),
        &mut ahead,
        &here,
        1.0 / 60.0,
    );
    let (first, second) = (
        hands.weapon(&behind).basis().1,
        hands.weapon(&ahead).basis().1,
    );
    assert!(
        angle_between(first, line) < 0.05,
        "the tip is the end nearer the body's line"
    );
    let swung_rad = angle_between(first, second);
    assert!(swung_rad < 0.03, "the weapon swung {swung_rad} rad");
    // Taken at once, the second frame alone points the weapon the same way.
    let mut alone = rest.clone();
    hands.place_off_hand(&mut alone, off_at[1]);
    aim(
        &hands.figure,
        &mut { hands.hold },
        Some(&mut { hands.off }),
        &mut alone,
        &here,
        0.0,
    );
    assert!(angle_between(hands.weapon(&alone).basis().1, first) < 0.03);
}

#[test]
fn a_flipped_wrist_does_not_flip_the_weapon() {
    let armed = Armed::new(WeaponClass::OneHandedBlade, 0.7, 0.2);
    // At this grip the weapon is left to the motion's wrist: it would flip with it.
    let (steady, flipped) = (unit(POSED_SHAFT), unit(Vec3::new(-0.25, -0.85, -0.45)));
    let wrist = |shaft: Vec3| armed.posed(GRIP_AT_BODY, shaft);
    assert!(angle_between(armed.tip(&wrist(flipped)), steady) > 3.0);
    let mut hold = armed.hold;
    let dt_s = 1.0 / 60.0;
    let mut frame = |shaft: Vec3| {
        let mut pose = wrist(shaft);
        aim(
            &armed.figure,
            &mut hold,
            None,
            &mut pose,
            &Mat4::IDENTITY,
            dt_s,
        );
        armed.tip(&pose)
    };
    assert!(angle_between(frame(steady), steady) < 2e-3);
    // The wrist flips for a frame and flips back, again and again.
    let mut last = steady;
    let mut furthest_rad = 0.0_f32;
    for step in 0..60 {
        let tip = frame(if step % 6 == 0 { flipped } else { steady });
        let swung_rad = angle_between(tip, last);
        assert!(
            swung_rad <= 25.0 * dt_s + 1e-3,
            "step {step}: swung {swung_rad} rad"
        );
        furthest_rad = furthest_rad.max(angle_between(tip, steady));
        last = tip;
    }
    assert!(furthest_rad > 0.2, "it gave a little ({furthest_rad} rad)");
    assert!(
        furthest_rad < 0.7,
        "it never came near swapping ends ({furthest_rad} rad)"
    );
    // A wrist that stays flipped is followed, by the short way and no faster than a hard cut.
    let mut frames = 0;
    while angle_between(last, flipped) > 0.02 {
        let tip = frame(flipped);
        assert!(
            angle_between(tip, last) <= 25.0 * dt_s + 1e-3,
            "frame {frames}"
        );
        assert!(
            angle_between(tip, flipped) < angle_between(last, flipped),
            "frame {frames}"
        );
        (last, frames) = (tip, frames + 1);
        assert!(frames < 60, "it follows within a second");
    }
    assert!(frames > 6, "over several frames ({frames})");
}

#[test]
fn a_weapon_trails_its_hands_in_the_world_and_a_longer_one_longer() {
    let from = unit(POSED_SHAFT);
    let to = Quat::from_axis_angle(unit(from.cross(X)), 1.2).rotate(from);
    let here = Mat4::IDENTITY;
    // The share of the turn made in a fiftieth of a second, by the weapon's length.
    let mut shares = Vec::new();
    for (tip_m, butt_m) in [(0.4, 0.1), (0.8, 0.2), (1.2, 0.3), (1.6, 0.4)] {
        let armed = Armed::new(WeaponClass::OneHandedBlade, tip_m, butt_m);
        let mut hold = armed.hold;
        let mut frame = |shaft: Vec3, placed: &Mat4, dt_s: f32| {
            let mut pose = armed.posed(GRIP_AT_BODY, shaft);
            aim(&armed.figure, &mut hold, None, &mut pose, placed, dt_s);
            armed.tip(&pose)
        };
        let label = format!("{} m", tip_m + butt_m);
        // The first frame takes its direction at once.
        assert!(
            angle_between(frame(from, &here, 0.02), from) < 2e-3,
            "{label}"
        );
        let trails_s = 0.04 + 0.035 * (tip_m + butt_m);
        let tip = frame(to, &here, 0.02);
        let share = angle_between(tip, from) / 1.2;
        assert!(
            (share - (1.0 - (-0.02 / trails_s).exp())).abs() < 5e-3,
            "{label}: {share}"
        );
        let left_rad = angle_between(tip, to);
        assert!(
            (left_rad + share * 1.2 - 1.2).abs() < 5e-3,
            "{label}: by the short way"
        );
        shares.push(share);
        // Time run backward counts the same; it closes on the direction wanted.
        let tip = frame(to, &here, -0.02);
        let closed = 1.0 - angle_between(tip, to) / left_rad;
        assert!((closed - share).abs() < 0.01, "{label}: {closed}");
        for _ in 0..80 {
            frame(to, &here, 0.02);
        }
        assert!(angle_between(frame(to, &here, 0.02), to) < 3e-3, "{label}");
        // A jump of more than a quarter second takes the direction wanted at once.
        assert!(
            angle_between(frame(from, &here, 0.3), from) < 2e-3,
            "{label}"
        );
        assert!(angle_between(frame(to, &here, -0.3), to) < 2e-3, "{label}");
        // It never turns faster than a hard cut: 25 radians a second.
        let far = Quat::from_axis_angle(unit(from.cross(X)), 2.9).rotate(to);
        let cut_rad = angle_between(frame(far, &here, 0.004), to);
        let uncapped_rad = 2.9 * (1.0 - (-0.004 / trails_s).exp());
        assert!(
            (cut_rad - uncapped_rad.min(0.1)).abs() < 3e-3,
            "{label}: {cut_rad}"
        );
        // The direction is kept in the world: a figure that spins round in one frame leaves
        // its weapon pointing where it did, to follow on.
        let before = frame(from, &here, 0.3);
        let spun = Transform {
            translation: Vec3::new(0.5, 0.0, 2.0),
            rotation: Quat::from_axis_angle(Vec3::UP, 2.0),
            scale: Vec3::ONE,
        }
        .matrix();
        let tip = spun.transform_vector(frame(from, &spun, 0.004));
        let wanted = spun.transform_vector(from);
        let went_rad = angle_between(tip, before);
        assert!(
            went_rad < 0.1 + 3e-3 && went_rad > 0.03,
            "{label}: went {went_rad} rad"
        );
        assert!(
            angle_between(tip, wanted) < angle_between(before, wanted),
            "{label}"
        );
    }
    assert!(
        shares.windows(2).all(|pair| pair[1] < pair[0] - 0.02),
        "{shares:?}"
    );
    assert!(shares[0] > 0.29 && shares[3] < 0.18, "{shares:?}");
}

#[test]
fn neither_end_of_a_standing_figures_weapon_goes_under_the_floor() {
    // A long blade on an arm hanging down: carried ahead, its tip would pass under.
    let long = Armed::new(WeaponClass::OneHandedBlade, 1.2, 0.2);
    let rest = long.posed(RIGHT_SHOULDER - Vec3::UP * (0.9 * ARM_M), POSED_SHAFT);
    let before = long.weapon(&rest);
    let (points, share) = by_body_and_arm(&rest, before.origin);
    let least_y = -(before.origin.y - CLEAR_OF_FLOOR_Y_M) / 1.2;
    assert!(
        share > 0.98 && points.y < least_y - 0.05,
        "{points:?} would pass under"
    );
    let heading = Vec3::new(points.x, 0.0, points.z);
    assert!(heading.length() > 0.5, "it has a heading of its own");
    let lifted = unit(heading) * (1.0 - least_y * least_y).sqrt() + Vec3::UP * least_y;
    let mut pose = rest.clone();
    let turned_rad = long.aim(&mut pose);
    let wanted = turned(before.basis().1, points, share);
    assert!(
        angle_between(long.tip(&pose), lifted) < 0.03,
        "lifted, keeping its heading"
    );
    assert!(turned_rad > 0.5 && wanted.y < least_y);
    let low_y = long.low_end_y(&pose);
    assert!(
        (low_y - CLEAR_OF_FLOOR_Y_M).abs() < 3e-3,
        "the tip is at {low_y}"
    );
    assert_sound(&long.figure, &pose, &rest, "a hanging arm");
    // The floor is under the lower foot, wherever the figure stands and faces.
    let mut one_legged = rest.locals.clone();
    one_legged[node("left_upper_leg")].rotation = Quat::from_axis_angle(X, -FRAC_PI_2);
    let mut raised = Pose::of(&long.figure, one_legged);
    assert!(raised.worlds[node("left_foot")].translation().y > 0.8);
    long.aim(&mut raised);
    assert!(angle_between(long.tip(&raised), long.tip(&pose)) < 2e-3);
    let placed = Transform {
        translation: Vec3::new(3.0, 2.0, -1.0),
        rotation: Quat::from_axis_angle(Vec3::UP, 1.1),
        scale: Vec3::ONE,
    }
    .matrix();
    let mut elsewhere = rest.clone();
    aim(
        &long.figure,
        &mut { long.hold },
        None,
        &mut elsewhere,
        &placed,
        0.0,
    );
    assert!(angle_between(long.tip(&elsewhere), long.tip(&pose)) < 2e-3);
    // A short weapon in the same hand clears the floor and is carried as the arm says.
    let short = Armed::new(WeaponClass::Dagger, 0.25, 0.05);
    let mut pose = short.posed(before.origin, POSED_SHAFT);
    short.aim(&mut pose);
    assert!(angle_between(short.tip(&pose), wanted) < 0.03);
    // Pointing straight down from a grip at the body, a weapon has no heading of its own: it
    // is laid toward the way the body faces.
    let rest = long.posed(Vec3::new(-0.0525, 1.193, 0.0), -Vec3::UP);
    let before = long.weapon(&rest);
    assert_eq!(
        by_body_and_arm(&rest, before.origin).1,
        0.0,
        "left to the motion's wrist"
    );
    assert!(before.basis().1.y < -0.9999);
    let least_y = -(before.origin.y - CLEAR_OF_FLOOR_Y_M) / 1.2;
    let laid = AHEAD * (1.0 - least_y * least_y).sqrt() + Vec3::UP * least_y;
    let mut pose = rest.clone();
    let turned_rad = long.aim(&mut pose);
    long.assert_aimed(&rest, &pose, laid, turned_rad, "straight down");
}

/// The block figure on its back, head toward `-Z`, its hips 0.12 m off the floor and its
/// legs in the air: the floor, read under the trunk, is at 0 (the feet would put it higher).
fn lying_on_its_back(figure: &Figure) -> Pose {
    let mut locals = Pose::guard(figure).locals;
    locals[node("hips")] = Transform {
        translation: Vec3::new(0.0, 0.12, 0.0),
        rotation: Quat::from_axis_angle(X, -FRAC_PI_2),
        scale: Vec3::ONE,
    };
    for leg in ["left_upper_leg", "right_upper_leg"] {
        locals[node(leg)].rotation = Quat::from_axis_angle(X, -FRAC_PI_2);
    }
    let lying = Pose::of(figure, locals);
    let y_of = |name: &str| lying.worlds[node(name)].translation().y;
    assert!((y_of("hips") - 0.12).abs() < 1e-4 && (y_of("head") - 0.12).abs() < 1e-4);
    assert!(y_of("left_foot") > 0.8 && y_of("right_foot") > 0.8);
    lying
}

#[test]
fn a_weapon_gripped_too_near_the_floor_for_either_end_is_laid_level() {
    let armed = Armed::new(WeaponClass::OneHandedBlade, 1.2, 0.3);
    let lying = lying_on_its_back(&armed.figure);
    // The grip is under the height its ends keep above the floor: no direction but level
    // keeps both off it, and a long tip does not dip under.
    let grip = Vec3::new(-0.05, 0.01, -0.2);
    assert!(grip.y < CLEAR_OF_FLOOR_Y_M);
    for shaft in [
        POSED_SHAFT,
        -POSED_SHAFT,
        Vec3::new(0.7, -0.7, 0.1),
        -Vec3::UP,
    ] {
        let mut pose = lying.clone();
        place_weapon(&armed.figure, &armed.hold, &mut pose, grip, shaft);
        let before = armed.weapon(&pose);
        assert!(
            close_to(before.origin, grip, 2e-3),
            "{shaft:?}: within reach"
        );
        armed.aim(&mut pose);
        let tip = armed.tip(&pose);
        assert!(tip.y.abs() < 2e-3, "{shaft:?}: it lies {tip:?}");
        assert!((armed.low_end_y(&pose) - grip.y).abs() < 3e-3, "{shaft:?}");
    }
}

#[test]
fn a_lying_figures_weapon_stays_on_the_floor_not_through_it() {
    let armed = Armed::new(WeaponClass::OneHandedBlade, 1.2, 0.3);
    let lying = lying_on_its_back(&armed.figure);
    let clear_y = CLEAR_OF_FLOOR_Y_M;
    let grip = Vec3::new(-0.05, 0.3, -0.2);
    let (least_y, most_y) = ((clear_y - grip.y) / 1.2, (grip.y - clear_y) / 0.3);
    let mut hold = armed.hold;
    let (mut tip_stopped, mut butt_stopped) = (0, 0);
    // The motion's wrist points the weapon every way round, a frame at a time.
    for step in 0..48 {
        let (sin, cos) = (step as f32 * 0.7).sin_cos();
        let shaft = unit(Vec3::new(0.6 * cos, sin, 0.8 * cos + 0.1));
        let mut rest = lying.clone();
        place_weapon(&armed.figure, &armed.hold, &mut rest, grip, shaft);
        assert!(
            close_to(armed.weapon(&rest).origin, grip, 2e-3),
            "step {step}: within reach"
        );
        for (eased, hold) in [(false, &mut { armed.hold }), (true, &mut hold)] {
            let mut pose = rest.clone();
            aim(
                &armed.figure,
                hold,
                None,
                &mut pose,
                &Mat4::IDENTITY,
                1.0 / 60.0,
            );
            let low_y = armed.low_end_y(&pose);
            let label = format!("step {step}, eased {eased}: the lower end at {low_y}");
            assert!(low_y > clear_y - 3e-3, "{label}");
            assert!(close_to(armed.weapon(&pose).origin, grip, 3e-3), "{label}");
            if eased {
                continue;
            }
            // Taken at once, an end the floor stops lies on it, the weapon no higher than
            // it must be.
            let tip_y = armed.tip(&pose).y;
            if (tip_y - least_y).abs() < 2e-3 {
                tip_stopped += 1;
                assert!((low_y - clear_y).abs() < 3e-3, "{label}");
            } else if (tip_y - most_y).abs() < 2e-3 {
                butt_stopped += 1;
                assert!((low_y - clear_y).abs() < 3e-3, "{label}");
            } else {
                assert!(tip_y > least_y && tip_y < most_y, "{label}");
            }
        }
    }
    assert!(
        tip_stopped > 3 && butt_stopped > 3,
        "{tip_stopped} tips, {butt_stopped} butts"
    );
}

#[test]
fn a_staff_is_gripped_on_the_nearer_side_of_the_weapon_hand_and_changes_sides_reluctantly() {
    let hands = TwoHands::new(WeaponClass::Staff, 0.2);
    let origin = Vec3::new(0.0, 1.3, 0.3);
    let shaft = unit(Vec3::new(0.0, 1.0, 0.05));
    let (mut hold, mut off) = (hands.hold, hands.off);
    // Where along the staff the motion has the off hand (1 at the recorded second grip, -1 as
    // far the other side of the weapon hand), and the side it grips after.
    let frames = [
        (0.8, 1.0),
        (-0.15, 1.0),
        (-0.8, -1.0),
        (0.15, -1.0),
        (0.8, 1.0),
    ];
    for (along, side) in frames {
        let mut rest = hands.guard_with_weapon(origin, shaft);
        let before = hands.weapon(&rest);
        let beside = before.origin + shaft * (hands.along_m * along) + X * 0.06;
        hands.place_off_hand(&mut rest, beside);
        let off_at = hands.off_hold_point(&rest);
        let near = |side: f32| (before.origin + shaft * (hands.along_m * side) - off_at).length();
        let nearer_by_m = near(-side) - near(side);
        assert!(
            nearer_by_m.abs() > 0.2 || nearer_by_m.abs() < 0.08,
            "a clear case"
        );
        let mut pose = rest.clone();
        // A second of the motion's time between frames: each takes its direction at once.
        aim(
            &hands.figure,
            &mut hold,
            Some(&mut off),
            &mut pose,
            &Mat4::IDENTITY,
            1.0,
        );
        let label = format!("off hand {along} along");
        let (points, share) = by_hands_too(&rest, before.origin, off_at, hands.along_m);
        let tip = turned(before.basis().1, points, share);
        let aimed = hands.weapon(&pose);
        let off_rad = angle_between(aimed.basis().1, tip);
        assert!(off_rad < 2e-3, "{label}: {off_rad} rad off");
        // The off hand then takes the grip on its side of the weapon as aimed.
        let outcome = hands.steady_with(&mut off, &mut pose, 1.0);
        assert_eq!(outcome.weight, 1.0, "{label}: {outcome:?}");
        let weapon = hands.weapon(&pose);
        let gripped = weapon.origin + weapon.basis().1 * (hands.along_m * side);
        let held_at = hands.off_hold_point(&pose);
        assert!(
            close_to(held_at, gripped, 2e-3),
            "{label}: {held_at:?} for {gripped:?}"
        );
    }
    // Any other weapon is gripped where its record says, however near the other side is.
    let hands = TwoHands::new(WeaponClass::Polearm, 0.2);
    let mut pose = hands.guard_with_weapon(origin, shaft);
    hands.place_off_hand(&mut pose, origin - shaft * 0.16 + X * 0.06);
    let (mut hold, mut off) = (hands.hold, hands.off);
    aim(
        &hands.figure,
        &mut hold,
        Some(&mut off),
        &mut pose,
        &Mat4::IDENTITY,
        0.0,
    );
    let outcome = hands.steady_with(&mut off, &mut pose, 0.0);
    let weapon = hands.weapon(&pose);
    let gripped = weapon.origin + weapon.basis().1 * hands.along_m;
    assert_eq!(outcome.weight, 1.0);
    assert!(close_to(hands.off_hold_point(&pose), gripped, 2e-3));
}

#[test]
fn a_weapon_that_is_not_pointed_or_a_figure_without_its_arm_is_left_as_posed() {
    let figure = Figure::new(false, true);
    let unpointed = [
        WeaponClass::Bow,
        WeaponClass::Crossbow,
        WeaponClass::Shield,
        WeaponClass::Thrown,
    ];
    for class in unpointed {
        let armed = Armed::new(class, 0.7, 0.2);
        let rest = armed.posed(GRIP, Z);
        let mut pose = rest.clone();
        assert_eq!(armed.aim(&mut pose), 0.0, "{class:?}");
        assert!(pose == rest, "{class:?}: nothing is written");
    }
    let armed = Armed::new(WeaponClass::OneHandedBlade, 0.7, 0.2);
    let rest = armed.posed(GRIP, Z);
    let mut pose = rest.clone();
    let flat = Transform {
        scale: Vec3::new(1.0, 0.0, 1.0),
        ..Transform::IDENTITY
    }
    .matrix();
    assert_eq!(
        aim(&figure, &mut { armed.hold }, None, &mut pose, &flat, 0.0),
        0.0
    );
    let (rig, profile) = (&figure.model.rig, &figure.profile);
    let turned_rad = { armed.hold }.aim(rig, profile, &mut [], &mut [], &Mat4::IDENTITY, None, 0.0);
    assert_eq!(turned_rad, 0.0);
    assert!(pose == rest, "nothing is written");
    assert!(
        armed.aim(&mut pose) > 0.1,
        "the same weapon is aimed on a whole figure"
    );
}
