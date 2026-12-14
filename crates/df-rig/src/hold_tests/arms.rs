//! The off hand on a held weapon (`steady_off_hand`) and a strapped shield through a pose
//! (`ShieldStrap::face_out`), on the block figure. Where the weapon points is in `aim`.
use std::collections::BTreeSet;
use std::f32::consts::FRAC_PI_2;

use super::{ARM_Y_M, CELL_M, Figure, KNUCKLE_CELL, X, Z, close_to, node, weapon};
use crate::hold::{ClosedHand, OffHandHold, OffHandOutcome, ShieldStrap, WeaponHold};
use crate::hold::{HandMeasure, steady_off_hand};
use crate::math::{Mat4, Quat, Transform, Vec3};
use crate::rig::RigidMesh;
use crate::socket::SocketFrame;
use crate::solver::{
    ArmSide, TwoBoneChain, TwoBonePass, apply_analytic_two_bone_pass, arm_bones,
    recompute_subtree_worlds,
};
use crate::weapon::{WeaponClass, WeaponMeta};

pub(super) const CHEST: Vec3 = Vec3::new(0.0, ARM_Y_M, 0.0);

fn side_name(side: ArmSide) -> &'static str {
    match side {
        ArmSide::Left => "left",
        ArmSide::Right => "right",
    }
}

/// `share` held within 0 and 1 and eased at both ends, as the hold fades.
pub(super) fn smooth(share: f32) -> f32 {
    let share = share.clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

pub(super) fn angle_between(a: Vec3, b: Vec3) -> f32 {
    a.dot(b).clamp(-1.0, 1.0).acos()
}

/// The block figure posed: its locals and worlds in rig space.
#[derive(Clone, PartialEq)]
pub(super) struct Pose {
    pub(super) locals: Vec<Transform>,
    pub(super) worlds: Vec<Mat4>,
}

impl Pose {
    /// The arms bent in front of the chest.
    pub(super) fn guard(figure: &Figure) -> Self {
        let rig = &figure.model.rig;
        let mut locals = rig.rest.clone();
        for (side, mirror) in [("left", 1.0), ("right", -1.0)] {
            let rest = Vec3::new(mirror, 0.0, 0.0);
            let upper = Quat::from_to(rest, Vec3::new(0.25 * mirror, -0.75, 0.6));
            let lower = Quat::from_to(rest, Vec3::new(-0.45 * mirror, 0.1, 0.9));
            locals[node(&format!("{side}_upper_arm"))].rotation = upper;
            locals[node(&format!("{side}_lower_arm"))].rotation =
                (upper.inverse() * lower).normalized();
        }
        Self::of(figure, locals)
    }

    pub(super) fn of(figure: &Figure, locals: Vec<Transform>) -> Self {
        let mut worlds = Vec::new();
        figure.model.rig.world_matrices(&locals, &mut worlds);
        Self { locals, worlds }
    }

    /// One arm's shoulder, elbow and wrist.
    pub(super) fn joints(&self, side: ArmSide) -> [Vec3; 3] {
        ["upper_arm", "lower_arm", "hand"]
            .map(|part| self.worlds[node(&format!("{}_{part}", side_name(side)))].translation())
    }

    pub(super) fn arm_length(&self, side: ArmSide) -> f32 {
        let [shoulder, elbow, wrist] = self.joints(side);
        (elbow - shoulder).length() + (wrist - elbow).length()
    }

    pub(super) fn hand(&self, side: ArmSide) -> &Mat4 {
        &self.worlds[node(&format!("{}_hand", side_name(side)))]
    }

    /// One arm's three local turns.
    pub(super) fn arm_turns(&self, side: ArmSide) -> [Quat; 3] {
        ["upper_arm", "lower_arm", "hand"]
            .map(|part| self.locals[node(&format!("{}_{part}", side_name(side)))].rotation)
    }

    /// Bends `side`'s arm so its wrist stands at `wrist`, as near as the arm reaches, with the
    /// hand turned `turn`.
    pub(super) fn place_hand(&mut self, figure: &Figure, side: ArmSide, wrist: Vec3, turn: Quat) {
        let (rig, profile) = (&figure.model.rig, &figure.profile);
        let (upper_bone, _, _, _) = arm_bones(side);
        let part = |part: &str| node(&format!("{}_{part}", side_name(side)));
        let chain = TwoBoneChain {
            upper_bone,
            upper: part("upper_arm"),
            lower: part("lower_arm"),
            end: part("hand"),
            local_tip: Vec3::ZERO,
        };
        let pass = TwoBonePass {
            tip_target: wrist,
            blend: 1.0,
            max_reach_share: 0.995,
            bend_toward: None,
        };
        let (locals, worlds) = (&mut self.locals, &mut self.worlds);
        assert!(apply_analytic_two_bone_pass(
            rig, profile, locals, worlds, chain, pass
        ));
        let above = worlds[chain.lower].rotation_quat();
        locals[chain.end].rotation = (above.inverse() * turn).normalized();
        recompute_subtree_worlds(rig, locals, worlds, chain.end);
    }
}

/// Puts the right hand so `hold`'s weapon has its grip at `origin` and is turned `turn`.
fn place_weapon_turned(
    figure: &Figure,
    hold: &WeaponHold,
    pose: &mut Pose,
    origin: Vec3,
    turn: Quat,
) {
    let hand_turn = (turn * hold.in_hand.rotation.inverse()).normalized();
    let wrist = origin - hand_turn.rotate(hold.in_hand.translation);
    pose.place_hand(figure, ArmSide::Right, wrist, hand_turn);
}

/// Puts the right hand so `hold`'s weapon has its grip at `origin` and its shaft along
/// `shaft`.
pub(super) fn place_weapon(
    figure: &Figure,
    hold: &WeaponHold,
    pose: &mut Pose,
    origin: Vec3,
    shaft: Vec3,
) {
    let shaft = shaft.normalized().expect("a shaft");
    let flat = shaft.cross(X).normalized().expect("not along X");
    let turn = Quat::from_basis(flat, shaft, flat.cross(shaft));
    place_weapon_turned(figure, hold, pose, origin, turn);
}

/// A weapon held in the right hand of the block figure, with the left hand readied for it.
pub(super) struct TwoHands {
    pub(super) figure: Figure,
    pub(super) hold: WeaponHold,
    pub(super) off: OffHandHold,
    left: HandMeasure,
    /// The left hand closed on the second grip (on a handle of the usual size for a hand that
    /// stays open): its handle's middle is the hand's hold point.
    off_closed: ClosedHand,
    /// The second grip along the weapon from its first, as drawn.
    pub(super) along_m: f32,
}

impl TwoHands {
    pub(super) fn new(class: WeaponClass, along_m: f32) -> Self {
        Self::of(&weapon(class, 0.015, Some(along_m)), None, 1.0)
    }

    fn of(meta: &WeaponMeta, stock: Option<&RigidMesh>, scale: f32) -> Self {
        let figure = Figure::new(false, true);
        let hold = WeaponHold::new(&figure.hand(ArmSide::Right), meta, scale, 1.75).expect("fits");
        let left = figure.hand(ArmSide::Left);
        let off = OffHandHold::new(&hold, &left, meta, stock).expect("a second grip");
        let radius_m = off.closing_radius_m().unwrap_or(0.02);
        Self {
            off_closed: left.close(radius_m).expect("closes"),
            along_m: meta.secondary_grip_m.expect("a second grip") * scale,
            left,
            figure,
            hold,
            off,
        }
    }

    /// The weapon's frame, from the hand that holds it.
    pub(super) fn weapon(&self, pose: &Pose) -> SocketFrame {
        self.hold.frame(pose.hand(ArmSide::Right), &Mat4::IDENTITY)
    }

    /// Puts the weapon hand so the weapon's grip is at `origin` and the weapon turned `turn`.
    fn place_weapon_turned(&self, pose: &mut Pose, origin: Vec3, turn: Quat) {
        place_weapon_turned(&self.figure, &self.hold, pose, origin, turn);
    }

    /// Puts the weapon hand so the weapon's grip is at `origin` with its shaft along `shaft`.
    pub(super) fn place_weapon(&self, pose: &mut Pose, origin: Vec3, shaft: Vec3) {
        place_weapon(&self.figure, &self.hold, pose, origin, shaft);
    }

    /// Where the off hand holds, in `pose`.
    pub(super) fn off_hold_point(&self, pose: &Pose) -> Vec3 {
        pose.hand(ArmSide::Left)
            .transform_point(self.off_closed.handle_middle)
    }

    /// Puts the off hand, turned as `pose` has it, so it holds at `point`.
    pub(super) fn place_off_hand(&self, pose: &mut Pose, point: Vec3) {
        let turn = pose.hand(ArmSide::Left).rotation_quat();
        let wrist = point - turn.rotate(self.off_closed.handle_middle);
        pose.place_hand(&self.figure, ArmSide::Left, wrist, turn);
    }

    /// One frame of a hold that keeps its state in `off`.
    pub(super) fn steady_with(
        &self,
        off: &mut OffHandHold,
        pose: &mut Pose,
        dt_s: f32,
    ) -> OffHandOutcome {
        let (rig, profile) = (&self.figure.model.rig, &self.figure.profile);
        let (locals, worlds) = (&mut pose.locals, &mut pose.worlds);
        steady_off_hand(rig, profile, locals, worlds, &Mat4::IDENTITY, off, dt_s)
    }

    /// One frame of a hold not used before: it takes its weight at once.
    fn steady(&self, pose: &mut Pose) -> OffHandOutcome {
        self.steady_with(&mut { self.off }, pose, 0.0)
    }

    /// The guard pose with the weapon's grip at `origin` and its shaft along `shaft`.
    pub(super) fn guard_with_weapon(&self, origin: Vec3, shaft: Vec3) -> Pose {
        let mut pose = Pose::guard(&self.figure);
        self.place_weapon(&mut pose, origin, shaft);
        pose
    }

    /// Turns the weapon in `pose` about its grip at `origin` so its second grip points
    /// `off_by_rad` off the off hand as `pose` has it.
    fn point_second_grip(&self, pose: &mut Pose, origin: Vec3, off_by_rad: f32) {
        let toward = (self.off_hold_point(pose) - origin)
            .normalized()
            .expect("apart");
        let about = toward.cross(Vec3::UP).normalized().expect("not upright");
        let second = Quat::from_axis_angle(about, off_by_rad).rotate(toward);
        self.place_weapon(pose, origin, second * self.along_m.signum());
    }

    pub(super) fn assert_sound(&self, pose: &Pose, rest: &Pose, label: &str) {
        assert_sound(&self.figure, pose, rest, label);
    }
}

/// The pose's buffers agree with each other, and both arms kept their bones' lengths.
pub(super) fn assert_sound(figure: &Figure, pose: &Pose, rest: &Pose, label: &str) {
    let fresh = Pose::of(figure, pose.locals.clone());
    for (world, fresh) in pose.worlds.iter().zip(&fresh.worlds) {
        assert!(
            close_to(world.translation(), fresh.translation(), 1e-5),
            "{label}"
        );
    }
    for side in [ArmSide::Left, ArmSide::Right] {
        let (before, after) = (rest.joints(side), pose.joints(side));
        for bone in 0..2 {
            let lengths = [before, after].map(|at| (at[bone + 1] - at[bone]).length());
            assert!(
                (lengths[0] - lengths[1]).abs() < 1e-5,
                "{label}: a bone's length"
            );
        }
        let reach_m = (after[2] - after[0]).length();
        assert!(
            reach_m <= 0.9951 * pose.arm_length(side),
            "{label}: an arm stretched"
        );
    }
}

pub(super) const GRIP: Vec3 = Vec3::new(-0.12, 1.2, 0.3);
const FAR_GRIP: Vec3 = Vec3::new(-0.66, 1.35, 0.12);

#[test]
fn the_off_hand_takes_the_second_grip_with_its_grip_line_along_the_shaft() {
    let hands = TwoHands::new(WeaponClass::TwoHandedBlade, -0.18);
    for origin in [
        GRIP,
        Vec3::new(-0.05, 1.3, 0.35),
        Vec3::new(-0.2, 1.1, 0.25),
    ] {
        let mut pose = Pose::guard(&hands.figure);
        hands.point_second_grip(&mut pose, origin, 0.7);
        let rest = pose.clone();
        let outcome = hands.steady(&mut pose);
        let label = format!("grip at {origin:?}: {outcome:?}");
        assert_eq!(
            (outcome.weight, outcome.closed_share),
            (1.0, 1.0),
            "{label}"
        );
        assert!(
            outcome.grip_gap_m > 0.01 && outcome.behind_chest_m < 0.0,
            "{label}"
        );
        let weapon = hands.weapon(&pose);
        let (_, shaft, _) = weapon.basis();
        let second_grip = weapon.origin + shaft * hands.along_m;
        let held_at = hands.off_hold_point(&pose);
        assert!(close_to(held_at, second_grip, 1e-3), "{label}: {held_at:?}");
        let grip_line = pose
            .hand(ArmSide::Left)
            .rotation_quat()
            .rotate(hands.left.grip_axis());
        assert!(
            grip_line.dot(shaft) > 0.9999,
            "{label}: thumbs toward the tip"
        );
        // The weapon stays as it was aimed.
        assert_eq!(outcome.weapon_hand_gave_m, 0.0, "{label}");
        assert!(outcome.reach_share <= 0.97, "{label}");
        assert_eq!(
            pose.hand(ArmSide::Right),
            rest.hand(ArmSide::Right),
            "{label}"
        );
        // The elbow stays on its side.
        let elbow_side = |[shoulder, elbow, wrist]: [Vec3; 3]| {
            let along = (wrist - shoulder).normalized().expect("an arm");
            (elbow - shoulder) - along * (elbow - shoulder).dot(along)
        };
        let (before, after) = (rest.joints(ArmSide::Left), pose.joints(ArmSide::Left));
        assert!(
            elbow_side(before).dot(elbow_side(after)) > 0.0,
            "{label}: elbow flipped"
        );
        hands.assert_sound(&pose, &rest, &label);
    }
}

/// The weapon held far out to the weapon arm's side with the motion's off hand before its
/// own shoulder, the second grip pointing `off_by_rad` off it: past the off arm's reach.
fn far_out(hands: &TwoHands, off_by_rad: f32) -> Pose {
    let mut pose = Pose::guard(&hands.figure);
    hands.place_off_hand(&mut pose, Vec3::new(0.25, 1.15, 0.3));
    hands.point_second_grip(&mut pose, FAR_GRIP, off_by_rad);
    pose
}

#[test]
fn the_weapon_hand_gives_way_by_the_shortfall_when_the_grip_is_past_the_off_arms_reach() {
    let hands = TwoHands::new(WeaponClass::TwoHandedBlade, -0.18);
    let rest = far_out(&hands, 0.4);
    let mut pose = rest.clone();
    let before = hands.weapon(&rest);
    let outcome = hands.steady(&mut pose);
    let arm_m = rest.arm_length(ArmSide::Left);
    let short_m = (outcome.reach_share - 0.97) * arm_m;
    let most_m = 0.45 * rest.arm_length(ArmSide::Right);
    assert!(
        short_m > 0.02 && short_m < most_m,
        "out of reach by {short_m} m"
    );
    assert_eq!(outcome.weight, 1.0);
    assert!(
        (outcome.weapon_hand_gave_m - short_m).abs() < 1e-4,
        "{outcome:?}"
    );
    // The weapon moved by the shortfall toward the off shoulder, turned as it was.
    let after = hands.weapon(&pose);
    assert!(after.rotation.angle_to(before.rotation) < 1e-4);
    let gave = after.origin - before.origin;
    assert!(
        (gave.length() - short_m).abs() < 2e-3,
        "the weapon moved {gave:?}"
    );
    assert!(gave.dot(rest.joints(ArmSide::Left)[0] - before.origin) > 0.0);
    // The off hand is on the grip where the weapon now is, at the edge of its reach.
    let second_grip = after.origin + after.basis().1 * hands.along_m;
    assert!(close_to(hands.off_hold_point(&pose), second_grip, 2e-3));
    let [shoulder, _, wrist] = pose.joints(ArmSide::Left);
    assert!((wrist - shoulder).length() <= 0.9701 * arm_m + 1e-4);
    hands.assert_sound(&pose, &rest, "giving way");
}

#[test]
fn a_staffs_weapon_hand_gives_way_less_and_its_off_hand_lets_go_sooner() {
    let hafted = TwoHands::new(WeaponClass::TwoHandedHafted, -0.18);
    let staff = TwoHands::new(WeaponClass::Staff, -0.18);
    let rest = far_out(&hafted, 0.4);
    let (mut with_haft, mut with_staff) = (rest.clone(), far_out(&staff, 0.4));
    assert!(with_staff == rest, "the same pose for both");
    let held = hafted.steady(&mut with_haft);
    let loose = staff.steady(&mut with_staff);
    let weapon_arm_m = rest.arm_length(ArmSide::Right);
    let short_m = (held.reach_share - 0.97) * rest.arm_length(ArmSide::Left);
    let short_share = short_m / weapon_arm_m;
    assert!(
        short_share > 0.17 && short_share < 0.43,
        "the shortfall is {short_share}"
    );
    assert!((loose.reach_share - held.reach_share).abs() < 1e-5);
    assert_eq!(held.weight, 1.0);
    assert!((held.weapon_hand_gave_m - short_m).abs() < 1e-4);
    let weight = smooth((0.15 + 0.35 - short_share) / 0.35);
    assert!((loose.weight - weight).abs() < 1e-3 && weight > 0.0 && weight < 1.0);
    assert!((loose.weapon_hand_gave_m - 0.15 * weapon_arm_m * weight).abs() < 1e-4);
    assert!((loose.closed_share - smooth(weight / 0.7)).abs() < 1e-5);
    staff.assert_sound(&with_staff, &rest, "a staff");
}

#[test]
fn an_arm_is_never_stretched_and_the_off_hand_lets_go_of_a_grip_too_far_to_share() {
    let hands = TwoHands::new(WeaponClass::Polearm, -0.6);
    let mut weights = BTreeSet::new();
    // The second grip swung from the off hand's side round to the far side of the weapon hand.
    for step in 0..=40 {
        let rest = far_out(&hands, 0.075 * step as f32);
        let mut pose = rest.clone();
        let outcome = hands.steady(&mut pose);
        let label = format!("step {step}: {outcome:?}");
        let weapon_arm_m = rest.arm_length(ArmSide::Right);
        let short_m = (outcome.reach_share - 0.97).max(0.0) * rest.arm_length(ArmSide::Left);
        let weight = smooth((0.8 - short_m / weapon_arm_m) / 0.35);
        assert!((outcome.weight - weight).abs() < 1e-3, "{label}");
        let most_m = short_m.min(0.45 * weapon_arm_m) * outcome.weight;
        assert!(
            (outcome.weapon_hand_gave_m - most_m).abs() < 1e-4,
            "{label}"
        );
        if outcome.weight == 0.0 {
            let (left, at_rest) = (pose.arm_turns(ArmSide::Left), rest.arm_turns(ArmSide::Left));
            assert_eq!(left, at_rest, "{label}: the off arm is left as posed");
            assert_eq!(outcome.closed_share, 0.0, "{label}");
        }
        weights.insert((outcome.weight * 2.0).round() as i32);
        hands.assert_sound(&pose, &rest, &label);
    }
    assert_eq!(weights.len(), 3, "it held, let go by degrees, and let go");
}

#[test]
fn the_off_hand_lets_go_of_a_grip_behind_the_chest_but_not_of_one_overhead() {
    let hands = TwoHands::new(WeaponClass::TwoHandedBlade, -0.18);
    let shaft = Vec3::new(-0.8, 0.3, 0.5).normalized().expect("a shaft");
    // The second grip at `past` from the chest, the off hand not far from it.
    let posed = |past: Vec3| {
        let origin = CHEST + past - shaft * hands.along_m;
        let mut pose = hands.guard_with_weapon(origin, shaft);
        hands.place_off_hand(&mut pose, origin + Vec3::new(0.0, 0.0, 0.02));
        pose
    };
    // Upright, the trunk is `+Y` and the chest faces `+Z`.
    let cases = [
        (Vec3::new(0.1, -0.1, 0.2), "in front"),
        (Vec3::new(0.1, -0.1, -0.04), "barely behind"),
        (Vec3::new(0.1, -0.1, -0.15), "behind"),
        (Vec3::new(0.1, -0.1, -0.3), "far behind"),
        (
            Vec3::new(0.05, 0.3, -0.15),
            "overhead, less behind than above",
        ),
        (
            Vec3::new(0.05, 0.05, -0.2),
            "overhead, more behind than above",
        ),
    ];
    let mut weights = BTreeSet::new();
    for (past, name) in cases {
        let rest = posed(past);
        let mut pose = rest.clone();
        let outcome = hands.steady(&mut pose);
        let label = format!("{name}: {outcome:?}");
        let behind_m = -past.z - past.y.max(0.0);
        assert!((outcome.behind_chest_m - behind_m).abs() < 3e-3, "{label}");
        assert!(outcome.reach_share <= 0.97, "{label}: within reach");
        let weight = smooth((0.25 - outcome.behind_chest_m) / 0.2);
        assert!((outcome.weight - weight).abs() < 1e-4, "{label}");
        weights.insert((name, (outcome.weight * 2.0).round() as i32));
        if outcome.weight == 0.0 {
            assert!(pose == rest, "{label}: nothing is written");
        }
    }
    let expected = [2, 2, 1, 0, 2, 1];
    for ((_, name), full_halves) in cases.into_iter().zip(expected) {
        assert!(
            weights.contains(&(name, full_halves)),
            "{name}: {weights:?}"
        );
    }
}

#[test]
fn a_bowed_figure_keeps_both_hands_on_a_weapon_in_front_of_its_chest() {
    let hands = TwoHands::new(WeaponClass::TwoHandedBlade, -0.18);
    let shaft = Vec3::new(-0.8, 0.3, 0.5).normalized().expect("a shaft");
    let origin = CHEST + Vec3::new(0.05, -0.25, 0.15) - shaft * hands.along_m;
    let mut upright = hands.guard_with_weapon(origin, shaft);
    hands.place_off_hand(&mut upright, origin + Vec3::new(0.0, 0.0, 0.02));
    // The whole figure bent forward at the hips.
    let mut locals = upright.locals.clone();
    locals[node("hips")].rotation = Quat::from_axis_angle(X, 80.0_f32.to_radians());
    let mut bowed = Pose::of(&hands.figure, locals);
    let second_grip = {
        let weapon = hands.weapon(&bowed);
        weapon.origin + weapon.basis().1 * hands.along_m
    };
    let [left, right] = [ArmSide::Left, ArmSide::Right].map(|side| bowed.joints(side)[0]);
    let level_front = Vec3::UP
        .cross(right - left)
        .normalized()
        .expect("shoulders");
    let level_behind_m = -(second_grip - left.lerp(right, 0.5)).dot(level_front);
    assert!(
        level_behind_m > 0.15,
        "a level front would call it {level_behind_m} m behind"
    );
    let standing = hands.steady(&mut upright);
    let bent = hands.steady(&mut bowed);
    assert_eq!((standing.weight, bent.weight), (1.0, 1.0));
    assert!(
        (standing.behind_chest_m - -0.15).abs() < 3e-3,
        "{standing:?}"
    );
    assert!(
        (bent.behind_chest_m - standing.behind_chest_m).abs() < 1e-4,
        "{bent:?}"
    );
}

#[test]
fn the_off_hand_takes_and_leaves_its_grip_over_the_motions_time_opening_as_it_goes() {
    let hands = TwoHands::new(WeaponClass::TwoHandedBlade, -0.18);
    let held = hands.guard_with_weapon(GRIP, Vec3::new(0.3, 0.8, 0.5));
    // The weapon behind the hip, its second grip pointing back.
    let lost = hands.guard_with_weapon(Vec3::new(-0.25, 1.05, -0.25), Vec3::new(0.0, 0.3, 1.0));
    assert_eq!(hands.steady(&mut held.clone()).weight, 1.0);
    let low = hands.steady(&mut lost.clone()).weight;
    assert!(
        low < 0.2,
        "at once, the off hand is off a weapon behind the back ({low})"
    );
    let mut off = hands.off;
    let mut frame = |pose: &Pose, dt_s: f32| {
        let mut pose = pose.clone();
        let outcome = hands.steady_with(&mut off, &mut pose, dt_s);
        (outcome, pose)
    };
    let close = |a: f32, b: f32| (a - b).abs() < 1e-5;
    // The first frame takes the weight at once; then five shares a second.
    assert_eq!(frame(&held, 0.016).0.weight, 1.0);
    let (outcome, _) = frame(&lost, 0.05);
    assert!(
        close(outcome.weight, 0.75) && outcome.closed_share == 1.0,
        "{outcome:?}"
    );
    let (outcome, pose) = frame(&lost, 0.05);
    assert!(close(outcome.weight, 0.5), "{outcome:?}");
    assert!(
        close(outcome.closed_share, smooth(0.5 / 0.7)),
        "{outcome:?}"
    );
    assert!(
        pose.arm_turns(ArmSide::Left) != lost.arm_turns(ArmSide::Left),
        "still half on"
    );
    assert!(close(frame(&lost, 0.02).0.weight, 0.4));
    // A jump in the motion's time, forward or back, takes it at once.
    let (outcome, pose) = frame(&lost, 0.3);
    assert!(close(outcome.weight, low) && close(outcome.closed_share, smooth(low / 0.7)));
    if low == 0.0 {
        assert_eq!(pose.arm_turns(ArmSide::Left), lost.arm_turns(ArmSide::Left));
    }
    assert!(close(frame(&held, 0.1).0.weight, (low + 0.5).min(1.0)));
    assert!(close(frame(&held, -0.1).0.weight, 1.0));
    assert!(close(frame(&lost, -0.1).0.weight, 0.5));
    assert!(close(frame(&held, -9.0).0.weight, 1.0));
}

#[test]
fn a_small_move_of_the_motions_off_hand_moves_the_arms_a_little() {
    let hands = TwoHands::new(WeaponClass::TwoHandedBlade, -0.18);
    let weapon_at = Vec3::new(-0.15, 1.05, 0.25);
    // The most any arm joint turns between two steps as the motion's off hand sweeps an arc
    // in front of the chest in `steps` steps.
    let most_turn_deg = |steps: usize| {
        let mut last: Option<Pose> = None;
        let mut most = 0.0_f32;
        for step in 0..=steps {
            let (sin, cos) = (-0.9 + 1.8 * step as f32 / steps as f32).sin_cos();
            let mut pose = hands.guard_with_weapon(weapon_at, Vec3::new(-0.3, -0.6, -0.6));
            hands.place_off_hand(&mut pose, CHEST + Vec3::new(0.3 * sin, -0.15, 0.3 * cos));
            assert_eq!(hands.steady(&mut pose).weight, 1.0, "step {step}");
            if let Some(last) = &last {
                for side in [ArmSide::Left, ArmSide::Right] {
                    for (now, before) in pose.arm_turns(side).into_iter().zip(last.arm_turns(side))
                    {
                        most = most.max(now.angle_to(before).to_degrees());
                    }
                }
            }
            last = Some(pose);
        }
        most
    };
    // A jump is as large however finely the path is walked; a smooth move shrinks with the
    // step.
    let (coarse, fine) = (most_turn_deg(400), most_turn_deg(3200));
    assert!(
        fine < 0.25 * coarse,
        "{fine} deg at an eighth of the step of {coarse}"
    );
}

fn rigid_mesh(positions: Vec<[f32; 3]>) -> RigidMesh {
    RigidMesh {
        normals: vec![[0.0, 1.0, 0.0]; positions.len()],
        tangents: vec![[0.0, 0.0, 0.0, 1.0]; positions.len()],
        uvs: vec![[0.0; 2]; positions.len()],
        indices: Vec::new(),
        positions,
        base_colour: None,
        base_colour_factor: [1.0; 4],
        normal_map: None,
        metallic_roughness: None,
        metallic_factor: 1.0,
        roughness_factor: 1.0,
        normal_scale: 1.0,
        occlusion_map: None,
        occlusion_strength: 1.0,
        emissive_map: None,
        emissive_factor: [0.0; 3],
    }
}

#[test]
fn a_crossbows_stock_rests_on_the_open_off_palm_only_within_its_reach() {
    let mut meta = weapon(WeaponClass::Crossbow, 0.015, Some(0.24));
    meta.secondary_handle_half_m = Some([0.02, 0.03]);
    // The stock hangs 0.05 m below the bolt's line at the second grip; a part elsewhere, or
    // off to the side, does not count.
    let stock = rigid_mesh(vec![
        [0.0, -0.05, 0.25],
        [0.01, 0.02, 0.23],
        [0.0, -0.2, 0.5],
        [0.1, -0.3, 0.24],
    ]);
    let scale = 0.9;
    // Level, its bolt's line forward and a little across the body.
    let bolt = Vec3::new(-0.3, 0.1, 0.95)
        .normalized()
        .expect("a bolt line");
    let above = bolt
        .cross(Vec3::UP)
        .cross(bolt)
        .normalized()
        .expect("level");
    let turn = Quat::from_basis(above.cross(bolt), above, bolt);
    for (stock, drop_m) in [(Some(&stock), 0.05), (None, 0.03)] {
        let hands = TwoHands::of(&meta, stock, scale);
        assert_eq!(hands.off.closing_radius_m(), None, "the palm stays open");
        let mut weights = BTreeSet::new();
        // From before the chest out to the weapon arm's side, away from the off arm.
        for step in 0..=11 {
            let mut pose = Pose::guard(&hands.figure);
            let origin = Vec3::new(0.1 - 0.05 * step as f32, 1.2, 0.15);
            hands.place_weapon_turned(&mut pose, origin, turn);
            let rest = pose.clone();
            let weapon = hands.weapon(&rest);
            let (_, up, along) = weapon.basis();
            let under = weapon.origin + along * hands.along_m - up * (drop_m * scale);
            let outcome = hands.steady(&mut pose);
            let label = format!("step {step}: {outcome:?}");
            // The weapon hand does not give way: the off hand only steadies it.
            assert_eq!(
                pose.arm_turns(ArmSide::Right),
                rest.arm_turns(ArmSide::Right),
                "{label}"
            );
            assert_eq!(outcome.weapon_hand_gave_m, 0.0, "{label}");
            assert_eq!(outcome.closed_share, 0.0, "{label}");
            let short_share = (outcome.reach_share - 0.97).max(0.0);
            assert!(
                (outcome.weight - smooth((0.25 - short_share) / 0.25)).abs() < 1e-4,
                "{label}"
            );
            weights.insert((outcome.weight * 2.0).round() as i32);
            if outcome.weight == 0.0 {
                assert!(pose == rest, "{label}: nothing is written");
            }
            if outcome.weight < 1.0 {
                continue;
            }
            let hand = pose.hand(ArmSide::Left);
            let palm = hand.rotation_quat().rotate(hands.left.palm());
            assert!(
                palm.dot(up) > 0.9999,
                "{label}: the palm faces up into the stock"
            );
            let fingers = hand.rotation_quat().rotate(hands.left.knuckle_heading());
            assert!(
                fingers.dot(along).abs() < 1e-3,
                "{label}: the fingers lie across"
            );
            // The palm is under the stock: a little behind the knuckles, half a finger off.
            let palm_at = under - up * (hands.left.finger_thickness_m() / 2.0);
            let knuckles = hand.transform_point(Vec3::new(KNUCKLE_CELL as f32 * CELL_M, 0.0, 0.0));
            assert!(
                (knuckles - palm_at).dot(up).abs() < 4.0 * CELL_M,
                "{label}: {knuckles:?}"
            );
            assert!(
                (knuckles - palm_at).length() < 0.3 * hands.left.length_m(),
                "{label}"
            );
        }
        assert_eq!(weights.len(), 3, "it rested, left by degrees, and was off");
    }
}

#[test]
fn a_strapped_shield_turns_about_the_forearm_to_face_away_from_the_chest() {
    let figure = Figure::new(false, true);
    let profile = &figure.profile;
    let rest = Pose::of(&figure, figure.model.rig.rest.clone());
    // An arm held forward, the back of the forearm turned `roll_rad` about the arm from up.
    let forward = |side: ArmSide, roll_rad: f32| {
        let mut locals = figure.model.rig.rest.clone();
        let out = if side == ArmSide::Left { X } else { -X };
        locals[node(&format!("{}_upper_arm", side_name(side)))].rotation = Quat::from_to(out, Z);
        locals[node(&format!("{}_lower_arm", side_name(side)))].rotation =
            Quat::from_axis_angle(X, roll_rad);
        Pose::of(&figure, locals)
    };
    // The shield's face and the way of its height, in rig space.
    let faces = |strap: &ShieldStrap, pose: &Pose| {
        let forearm = &pose.worlds[node(&format!("{}_lower_arm", side_name(strap.side)))];
        let turn = forearm.rotation_quat() * strap.on_forearm.rotation;
        (
            turn.rotate(Z),
            turn.rotate(Vec3::UP),
            forearm.transform_point(strap.on_forearm.translation),
        )
    };
    for (side, away) in [(ArmSide::Left, X), (ArmSide::Right, -X)] {
        let strapped = ShieldStrap::new(&figure.hand(side), 0.8).expect("straps");
        // With the arm straight out from the shoulder nothing says which way is away.
        let mut strap = strapped;
        assert_eq!(
            strap.face_out(profile, &rest.worlds, &Mat4::IDENTITY, 0.0),
            0.0
        );
        assert_eq!(strap.on_forearm, strapped.on_forearm);
        // Held forward, the back of the arm is up and the chest beside it: the first frame
        // turns the face a quarter turn, away from the chest, at once.
        let pose = forward(side, 0.0);
        let mut strap = strapped;
        let turned = strap.face_out(profile, &pose.worlds, &Mat4::IDENTITY, 0.0);
        assert!(
            (turned.abs() - FRAC_PI_2).abs() < 1e-4,
            "{side:?}: turned {turned}"
        );
        let (face, height, at) = faces(&strap, &pose);
        assert!(close_to(face, away, 1e-4), "{side:?}: it faces {face:?}");
        assert!(
            close_to(height, Z, 1e-4),
            "{side:?}: its height runs to the wrist"
        );
        let [_, elbow, wrist] = pose.joints(side);
        let standoff_m = 0.3 * (wrist - elbow).length();
        assert!(
            close_to(at, elbow.lerp(wrist, 0.5) + away * standoff_m, 1e-4),
            "{side:?}"
        );
        assert_eq!(strap.on_forearm.scale, strapped.on_forearm.scale);
        // After a frame it follows at six radians a second.
        let mut strap = strapped;
        strap.face_out(profile, &rest.worlds, &Mat4::IDENTITY, 0.0);
        for eased in [0.6, 1.2, FRAC_PI_2, FRAC_PI_2] {
            let turned = strap.face_out(profile, &pose.worlds, &Mat4::IDENTITY, 0.1);
            assert!(
                (turned.abs() - eased).abs() < 1e-4,
                "{side:?}: turned {turned}"
            );
        }
        let mut strap = strapped;
        strap.face_out(profile, &rest.worlds, &Mat4::IDENTITY, 0.0);
        let jumped = strap.face_out(profile, &pose.worlds, &Mat4::IDENTITY, 0.5);
        assert!(
            (jumped - turned).abs() < 1e-4,
            "{side:?}: a jump in time takes it at once"
        );
        // It turns 1.7 radians at most: an arm rolled further leaves the face short of away.
        let rolled = forward(side, 1.0);
        let mut strap = strapped;
        let turned = strap.face_out(profile, &rolled.worlds, &Mat4::IDENTITY, 0.0);
        assert!(
            (turned.abs() - 1.7).abs() < 1e-5,
            "{side:?}: turned {turned}"
        );
        let (face, _, _) = faces(&strap, &rolled);
        let short_rad = FRAC_PI_2 + 1.0 - 1.7;
        assert!(
            (angle_between(face, away) - short_rad).abs() < 1e-3,
            "{side:?}: {face:?}"
        );
        // A rig without the bones leaves it as it is.
        let before = strap;
        assert_eq!(strap.face_out(profile, &[], &Mat4::IDENTITY, 0.1), turned);
        assert!(strap == before);
    }
}
