//! Body parameters, the synthesizer's working form of a pose: hip drop and turn, spine and
//! head angles, and each arm's and leg's joint angles (degrees; hip offsets in hip heights).
//! Parameters interpolate linearly, and [`Params::build`] turns them into a standard pose
//! inside the humanoid limits. A two-handed grip ([`Params::hold_grip`]) is solved there: the
//! off arm is turned and folded (its elbow still a pure hinge) until its wrist sits the grip's
//! spacing down the shaft the main hand holds, so both hands stay on the weapon however the
//! main arm swings. That shaft is the one the game's hand socket draws (df-rig's
//! `canonical_socket_rotation`): along the standard hand's +Z, canted toward its fingers.
use df_rig::{Quat, StandardBone, StandardPose, Vec3};

use crate::body::BodyProportions;
use crate::rotation::{turn_x, turn_y, turn_z};

pub(super) const HIPS_DROP: usize = 0;
pub(super) const HIPS_FORWARD: usize = 1;
pub(super) const HIPS_SIDE: usize = 2;
pub(super) const HIPS_YAW: usize = 3;
pub(super) const HIPS_PITCH: usize = 4;
pub(super) const HIPS_ROLL: usize = 5;
pub(super) const SPINE_PITCH: usize = 6;
pub(super) const SPINE_YAW: usize = 7;
pub(super) const SPINE_ROLL: usize = 8;
pub(super) const HEAD_PITCH: usize = 9;
pub(super) const HEAD_YAW: usize = 10;
pub(super) const HEAD_ROLL: usize = 11;
/// How much the feet are kept level with the ground (1) or follow the shins (0).
pub(super) const FOOT_FLATTEN: usize = 12;
/// How much the hips' height is given outright by [`HIPS_DROP`] (1: a body off its feet)
/// rather than by what the legs reach down to the ground (0).
const HIPS_FREE: usize = 13;
/// How much the off (left) hand holds the weapon below the main hand (1) or goes where its
/// own arm parameters put it (0).
const GRIP: usize = 14;
/// How far apart a two-handed grip holds the wrists, in hip heights (0: no such grip).
const GRIP_SPACING: usize = 15;
/// How far the held weapon's shaft is canted toward the fingers in the hand, in degrees.
const GRIP_CANT: usize = 16;
const ARM_BASE: usize = 17;
const ARM_FIELDS: usize = 10;
const LEG_BASE: usize = ARM_BASE + 2 * ARM_FIELDS;
const LEG_FIELDS: usize = 6;
const PARAM_COUNT: usize = LEG_BASE + 2 * LEG_FIELDS;

/// An arm's parameter: collarbone raise and reach, the arm lowered from the T-pose, swung
/// forward, swung across the body, twisted about itself, the elbow's fold, the wrist's bend,
/// the hand tipped toward its little finger (which points a held blade along the forearm) and
/// turned palm up about the forearm (which lays a held blade flat, out to the hand's side).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Arm {
    ClavicleRaise,
    ClavicleForward,
    Down,
    Forward,
    Across,
    Twist,
    Elbow,
    Wrist,
    Deviate,
    Turn,
}

/// A leg's parameter: the thigh swung forward, out to the side, twisted, the knee's fold, the
/// foot's pitch (toe down positive) on top of its levelling, the toes' bend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Leg {
    Thigh,
    Abduct,
    Twist,
    Knee,
    Foot,
    Toes,
}

/// The body's left or right side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Left,
    Right,
}

impl Side {
    fn index(self) -> usize {
        match self {
            Self::Left => 0,
            Self::Right => 1,
        }
    }

    /// `+1` on the left (+X), `-1` on the right.
    fn sign(self) -> f32 {
        match self {
            Self::Left => 1.0,
            Self::Right => -1.0,
        }
    }
}

pub(super) const SIDES: [Side; 2] = [Side::Left, Side::Right];

/// Shin and thigh lengths in hip heights for the standard body, and how far the hip joint
/// stands above the ground at rest.
const THIGH_HIP_HEIGHTS: f32 = 0.421;
const SHIN_HIP_HEIGHTS: f32 = 0.432;
const KNEE_MOST_DEG: f32 = 148.0;
const ELBOW_MOST_DEG: f32 = 148.0;
const CLAVICLE_MOST_DEG: f32 = 10.0;
const FOOT_MOST_DEG: f32 = 45.0;
/// The most a hand tips toward its little finger, and toward its thumb, in degrees.
const DEVIATE_MOST_DEG: f32 = 35.0;
const DEVIATE_LEAST_DEG: f32 = -20.0;
/// The most a hand turns palm up or palm down about its forearm, in degrees.
const TURN_MOST_DEG: f32 = 90.0;
/// How far in front of the spine a gripping off wrist stays, in hip heights: clear of the
/// belly and chest.
const GRIP_CLEAR: f32 = 0.17;
/// The side a gripping hand turned off its shaft's line goes to: down and to the left (in
/// the hips' frame), with this much pull for each unit it is turned.
const GRIP_HIPWARD: Vec3 = Vec3::new(0.45, -0.9, 0.0);
const GRIP_HIPWARD_PULL: f32 = 1.5;
/// Where a gripping hand goes when its way is ill-defined: the body's front and a little
/// down (in the hips' frame), with this much pull against the wanted way's own.
const GRIP_FRONT: Vec3 = Vec3::new(0.0, -0.45, 0.9);
const GRIP_FRONT_PULL: f32 = 0.15;

/// A body's parameters (see the module).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Params([f32; PARAM_COUNT]);

impl Default for Params {
    fn default() -> Self {
        let mut values = [0.0; PARAM_COUNT];
        values[FOOT_FLATTEN] = 1.0;
        Self(values)
    }
}

impl Params {
    /// Every parameter zero (a delta; [`Params::default`] levels the feet).
    pub(super) fn zero() -> Self {
        Self([0.0; PARAM_COUNT])
    }

    pub(super) fn set(&mut self, index: usize, value: f32) {
        self.0[index] = value;
    }

    pub(super) fn add(&mut self, index: usize, value: f32) {
        self.0[index] += value;
    }

    pub(super) fn arm(side: Side, field: Arm) -> usize {
        ARM_BASE + side.index() * ARM_FIELDS + field as usize
    }

    pub(super) fn leg(side: Side, field: Leg) -> usize {
        LEG_BASE + side.index() * LEG_FIELDS + field as usize
    }

    pub(super) fn arm_value(&self, side: Side, field: Arm) -> f32 {
        self.0[Self::arm(side, field)]
    }

    pub(super) fn leg_value(&self, side: Side, field: Leg) -> f32 {
        self.0[Self::leg(side, field)]
    }

    pub(super) fn set_arm(&mut self, side: Side, field: Arm, value: f32) {
        self.0[Self::arm(side, field)] = value;
    }

    pub(super) fn add_arm(&mut self, side: Side, field: Arm, value: f32) {
        self.0[Self::arm(side, field)] += value;
    }

    pub(super) fn set_leg(&mut self, side: Side, field: Leg, value: f32) {
        self.0[Self::leg(side, field)] = value;
    }

    pub(super) fn add_leg(&mut self, side: Side, field: Leg, value: f32) {
        self.0[Self::leg(side, field)] += value;
    }

    /// The sum of `terms` (parameters times weights).
    pub(super) fn weighted(terms: &[(&Self, f32)]) -> Self {
        let mut out = [0.0; PARAM_COUNT];
        for (params, weight) in terms {
            for (slot, value) in out.iter_mut().zip(params.0.iter()) {
                *slot += value * weight;
            }
        }
        Self(out)
    }

    /// These parameters `share` of the way to `other`'s.
    pub(super) fn lerp(&self, other: &Self, share: f32) -> Self {
        Self::weighted(&[(self, 1.0 - share), (other, share)])
    }

    /// Each parameter plus `other`'s.
    pub(super) fn plus(&self, other: &Self) -> Self {
        Self::weighted(&[(self, 1.0), (other, 1.0)])
    }

    /// How far a leg reaches down from its hip joint, in hip heights.
    fn leg_reach(&self, side: Side) -> f32 {
        let pitch = self.0[HIPS_PITCH];
        let thigh = self.leg_value(side, Leg::Thigh) - pitch;
        let knee = self.leg_value(side, Leg::Knee).clamp(0.0, KNEE_MOST_DEG);
        let abduct = self.leg_value(side, Leg::Abduct).to_radians().cos();
        (THIGH_HIP_HEIGHTS * thigh.to_radians().cos()
            + SHIN_HIP_HEIGHTS * (knee - thigh).to_radians().cos())
            * abduct
    }

    /// The hip drop that keeps the longer leg's foot on the ground: a smooth maximum of both
    /// legs' reach, so it stays C1 as the legs trade places.
    fn ground_drop(&self) -> f32 {
        let (left, right) = (self.leg_reach(Side::Left), self.leg_reach(Side::Right));
        let half = (left - right) * 0.5;
        let softness = 0.01;
        let longest = (left + right) * 0.5 + (half * half + softness * softness).sqrt() - softness;
        (THIGH_HIP_HEIGHTS + SHIN_HIP_HEIGHTS) - longest
    }

    /// Sets the extra hip drop so the hips stand `height` hip heights over the ground whatever
    /// the legs reach (a body off its feet: rolling, sitting, lying).
    pub(super) fn set_hips_height(&mut self, height: f32) {
        self.0[HIPS_FREE] = 1.0;
        self.0[HIPS_DROP] = 1.0 - height;
    }

    /// Puts the body back on its feet: the hips as high as the legs reach.
    pub(super) fn stand_on_feet(&mut self) {
        self.0[HIPS_FREE] = 0.0;
        self.0[HIPS_DROP] = 0.0;
    }

    /// Sets how far apart a two-handed grip holds the wrists, in hip heights.
    pub(super) fn set_grip_spacing(&mut self, spacing: f32) {
        self.0[GRIP_SPACING] = spacing;
    }

    /// How far apart a two-handed grip holds the wrists, in hip heights (0: none set).
    pub(super) fn grip_spacing(&self) -> f32 {
        self.0[GRIP_SPACING]
    }

    /// Sets how far the held weapon's shaft is canted toward the fingers, in degrees.
    pub(super) fn set_grip_cant(&mut self, cant_deg: f32) {
        self.0[GRIP_CANT] = cant_deg;
    }

    /// Puts the off hand on the weapon (see the module); it needs a spacing.
    pub(super) fn hold_grip(&mut self) {
        self.0[GRIP] = 1.0;
    }

    /// Whether the off hand is on the weapon.
    pub(super) fn holds_grip(&self) -> bool {
        self.0[GRIP] > 0.5 && self.0[GRIP_SPACING] > 0.0
    }

    /// How much of the off arm the grip holds, from 0 (none) to 1: between two keys, one of
    /// which holds the weapon, the hand is on its way to it.
    pub(super) fn grip(&self) -> f32 {
        if self.0[GRIP_SPACING] > 0.0 {
            self.0[GRIP].clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Takes the off hand off the weapon: it goes where its arm parameters put it.
    pub(super) fn release_grip(&mut self) {
        self.0[GRIP] = 0.0;
    }

    /// Turns and folds the left arm of `pose` until its wrist sits the grip's spacing from the
    /// right wrist down the shaft the right hand holds (see the module), as far as the arm
    /// reaches and no nearer the body than [`GRIP_CLEAR`].
    fn solve_grip(&self, pose: &mut StandardPose) {
        let (grip, spacing) = (self.grip(), self.0[GRIP_SPACING]);
        if grip <= 0.0 {
            return;
        }
        let body = BodyProportions::standard(1.0);
        let (upper, lower, hand) = (
            StandardBone::LeftUpperArm,
            StandardBone::LeftLowerArm,
            StandardBone::LeftHand,
        );
        let joints = body.joint_positions(pose);
        let (shoulder, elbow, wrist, main) = (
            joints[upper.index()],
            joints[lower.index()],
            joints[hand.index()],
            joints[StandardBone::RightHand.index()],
        );
        let turns = BodyProportions::world_turns(pose);
        let hips = turns[StandardBone::Hips.index()];
        let cant = self.0[GRIP_CANT].to_radians();
        let shaft =
            turns[StandardBone::RightHand.index()].rotate(Vec3::new(-cant.sin(), 0.0, cant.cos()));
        // Down the shaft from the main hand, turned forward as far as keeps the off wrist in
        // front of the hips and the chest.
        let front = hips.rotate(Vec3::new(0.0, 0.0, 1.0));
        let needed = [StandardBone::Hips, StandardBone::Chest]
            .into_iter()
            .map(|bone| (GRIP_CLEAR - (main - joints[bone.index()]).dot(front)) / spacing)
            .fold(f32::MIN, f32::max)
            .min(0.98);
        // Turned so, the hand leaves the shaft's line on the side it was on, and the more
        // it is turned the more toward the left hip, where a butt points: a shaft held
        // straight at the body has no side of its own.
        let hipward = hips.rotate(GRIP_HIPWARD);
        let off = |way: Vec3, axis: Vec3| way - axis * way.dot(axis);
        let along = (-shaft).dot(front);
        let turned = (needed - along).max(0.0);
        let along = along.max(needed);
        let beside = (off(-shaft, front) + off(hipward, front) * (turned * GRIP_HIPWARD_PULL))
            .normalized()
            .unwrap_or(hipward);
        let wanted = front * along + beside * (1.0 - along * along).max(0.0).sqrt();
        let (upper_m, lower_m) = ((elbow - shoulder).length(), (wrist - elbow).length());
        // The arm reaches from its tightest fold to nearly straight.
        let most_fold = ELBOW_MOST_DEG.to_radians();
        let nearest =
            (upper_m * upper_m + lower_m * lower_m + 2.0 * upper_m * lower_m * most_fold.cos())
                .max(0.0)
                .sqrt();
        let furthest = (upper_m + lower_m) * 0.995;
        // Of the points the spacing away from the main wrist, the one nearest the wanted way
        // that the arm reaches: the way is swung toward (or away from) the shoulder until the
        // point is within the arm's reach.
        let apart = (shoulder - main).length();
        let toward = match (shoulder - main).normalized() {
            Some(to_shoulder) if apart > 1e-4 => {
                let cosine_within = |reach: f32| {
                    (spacing * spacing + apart * apart - reach * reach) / (2.0 * spacing * apart)
                };
                let (least, most) = (cosine_within(furthest), cosine_within(nearest));
                let cosine = wanted.dot(to_shoulder);
                let swung = if least <= most {
                    cosine.clamp(least.min(1.0), most.max(-1.0))
                } else {
                    cosine
                }
                .clamp(-1.0, 1.0);
                // Swung about the shoulder's way toward the wanted one; where the two nearly
                // agree that way is ill-defined, and the hand goes to the body's front.
                let aside = |way: Vec3| way - to_shoulder * way.dot(to_shoulder);
                let ahead = hips.rotate(GRIP_FRONT);
                let across = (aside(wanted) + aside(ahead) * GRIP_FRONT_PULL)
                    .normalized()
                    .or_else(|| to_shoulder.cross(Vec3::UP).normalized())
                    .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
                // Swung so, the hand may have come into the body: it goes round the shoulder's
                // way (which keeps its reach) toward the front until it is clear again.
                let beside = (1.0 - swung * swung).max(0.0).sqrt();
                let forward = aside(front);
                let most = beside * forward.length();
                let short = needed - swung * to_shoulder.dot(front);
                let across = match forward.normalized() {
                    Some(forward) if beside * across.dot(forward) < short && most > 1e-4 => {
                        let cosine = (short / most).clamp(-1.0, 1.0);
                        let turned = (short - beside * across.dot(forward)) / most;
                        let round = (off(across, forward)
                            + off(aside(hipward), forward) * (turned * GRIP_HIPWARD_PULL))
                            .normalized()
                            .or_else(|| to_shoulder.cross(forward).normalized())
                            .unwrap_or(across);
                        forward * cosine + round * (1.0 - cosine * cosine).max(0.0).sqrt()
                    }
                    _ => across,
                };
                to_shoulder * swung + across * beside
            }
            _ => wanted,
        };
        let target = main + toward * spacing;
        // The fold that puts the wrist as far from the shoulder as the target is.
        let reach = (target - shoulder).length().clamp(nearest, furthest);
        let cosine =
            (reach * reach - upper_m * upper_m - lower_m * lower_m) / (2.0 * upper_m * lower_m);
        let fold = cosine.clamp(-1.0, 1.0).acos();
        let own_fold = self
            .arm_value(Side::Left, Arm::Elbow)
            .clamp(0.0, ELBOW_MOST_DEG)
            .to_radians();
        let hinge = |fold: f32| Quat::from_axis_angle(Vec3::new(0.0, -1.0, 0.0), fold);
        let own_upper = pose.rotation(upper);
        pose.set_rotation(lower, hinge(fold));
        // With that fold, the shortest turn of the upper arm that points the wrist at the
        // target keeps the elbow on the side the arm's own parameters put it.
        let folded = body.joint_positions(pose)[hand.index()];
        let (Some(from), Some(to)) = (
            (folded - shoulder).normalized(),
            (target - shoulder).normalized(),
        ) else {
            pose.set_rotation(lower, hinge(own_fold));
            return;
        };
        let turns = BodyProportions::world_turns(pose);
        let parent = turns[StandardBone::LeftShoulder.index()];
        let turned = Quat::from_to(from, to) * turns[upper.index()];
        let solved = (parent.inverse() * turned).normalized();
        pose.set_rotation(upper, own_upper.slerp(solved, grip).normalized());
        pose.set_rotation(lower, hinge(own_fold + (fold - own_fold) * grip));
    }

    /// The standard pose of these parameters (see the module).
    pub(super) fn build(&self) -> StandardPose {
        let value = |index: usize| self.0[index];
        let mut pose = StandardPose::REST;
        pose.set_rotation(
            StandardBone::Hips,
            turn_y(value(HIPS_YAW)) * turn_x(value(HIPS_PITCH)) * turn_z(value(HIPS_ROLL)),
        );
        pose.set_hips_travel(Vec3::new(
            value(HIPS_SIDE),
            -(self.ground_drop() * (1.0 - value(HIPS_FREE).clamp(0.0, 1.0)) + value(HIPS_DROP)),
            value(HIPS_FORWARD),
        ));
        for (bone, share) in [
            (StandardBone::Spine, 0.3),
            (StandardBone::Chest, 0.35),
            (StandardBone::UpperChest, 0.35),
        ] {
            pose.set_rotation(
                bone,
                turn_y(value(SPINE_YAW) * share)
                    * turn_x(value(SPINE_PITCH) * share)
                    * turn_z(value(SPINE_ROLL) * share),
            );
        }
        for (bone, share) in [(StandardBone::Neck, 0.4), (StandardBone::Head, 0.6)] {
            pose.set_rotation(
                bone,
                turn_y(value(HEAD_YAW) * share)
                    * turn_x(value(HEAD_PITCH) * share)
                    * turn_z(value(HEAD_ROLL) * share),
            );
        }
        for side in SIDES {
            self.build_arm(&mut pose, side);
            self.build_leg(&mut pose, side);
        }
        self.solve_grip(&mut pose);
        pose
    }

    fn build_arm(&self, pose: &mut StandardPose, side: Side) {
        let arm = |field| self.arm_value(side, field);
        let sign = side.sign();
        let (shoulder, upper, lower, hand) = match side {
            Side::Left => (
                StandardBone::LeftShoulder,
                StandardBone::LeftUpperArm,
                StandardBone::LeftLowerArm,
                StandardBone::LeftHand,
            ),
            Side::Right => (
                StandardBone::RightShoulder,
                StandardBone::RightUpperArm,
                StandardBone::RightLowerArm,
                StandardBone::RightHand,
            ),
        };
        let raise = arm(Arm::ClavicleRaise).clamp(-CLAVICLE_MOST_DEG, CLAVICLE_MOST_DEG);
        let reach = arm(Arm::ClavicleForward).clamp(-CLAVICLE_MOST_DEG, CLAVICLE_MOST_DEG);
        pose.set_rotation(shoulder, turn_y(-sign * reach) * turn_z(sign * raise));
        pose.set_rotation(
            upper,
            turn_y(-sign * arm(Arm::Across))
                * turn_x(-arm(Arm::Forward))
                * turn_z(-sign * arm(Arm::Down))
                * turn_x(sign * arm(Arm::Twist)),
        );
        let elbow = arm(Arm::Elbow).clamp(0.0, ELBOW_MOST_DEG);
        pose.set_rotation(
            lower,
            Quat::from_axis_angle(Vec3::new(0.0, -sign, 0.0), elbow.to_radians()),
        );
        let deviate = arm(Arm::Deviate).clamp(DEVIATE_LEAST_DEG, DEVIATE_MOST_DEG);
        pose.set_rotation(
            hand,
            turn_x(sign * arm(Arm::Turn).clamp(-TURN_MOST_DEG, TURN_MOST_DEG))
                * turn_y(sign * deviate)
                * turn_z(-sign * arm(Arm::Wrist)),
        );
    }

    fn build_leg(&self, pose: &mut StandardPose, side: Side) {
        let leg = |field| self.leg_value(side, field);
        let sign = side.sign();
        let (upper, lower, foot, toes) = match side {
            Side::Left => (
                StandardBone::LeftUpperLeg,
                StandardBone::LeftLowerLeg,
                StandardBone::LeftFoot,
                StandardBone::LeftToes,
            ),
            Side::Right => (
                StandardBone::RightUpperLeg,
                StandardBone::RightLowerLeg,
                StandardBone::RightFoot,
                StandardBone::RightToes,
            ),
        };
        let knee = leg(Leg::Knee).clamp(0.0, KNEE_MOST_DEG);
        pose.set_rotation(
            upper,
            turn_z(sign * leg(Leg::Abduct)) * turn_x(-leg(Leg::Thigh)) * turn_y(leg(Leg::Twist)),
        );
        pose.set_rotation(lower, turn_x(knee));
        // A body turned right over (a roll) is level again.
        let pitch = (self.0[HIPS_PITCH] + 180.0).rem_euclid(360.0) - 180.0;
        let level = leg(Leg::Thigh) - knee - pitch;
        let foot_deg =
            (level * self.0[FOOT_FLATTEN] + leg(Leg::Foot)).clamp(-FOOT_MOST_DEG, FOOT_MOST_DEG);
        pose.set_rotation(foot, turn_x(foot_deg));
        pose.set_rotation(toes, turn_x(leg(Leg::Toes).clamp(-40.0, 20.0)));
    }
}

/// The parameters at `share` of the way along `keys` ((share, parameters), shares rising from
/// 0 to 1): a cardinal spline (tension 0.5) through them, at rest at both ends.
pub(super) fn keyed(keys: &[(f32, Params)], share: f32) -> Params {
    let Some(first) = keys.first() else {
        return Params::default();
    };
    let last = keys.len() - 1;
    if keys.len() == 1 || share <= first.0 {
        return first.1;
    }
    if share >= keys[last].0 {
        return keys[last].1;
    }
    let index = keys
        .windows(2)
        .position(|pair| share < pair[1].0)
        .unwrap_or(last - 1);
    let (u0, u1) = (keys[index].0, keys[index + 1].0);
    let span = (u1 - u0).max(1e-6);
    let tangent = |at: usize| -> Params {
        if at == 0 || at == last {
            return Params::zero();
        }
        let width = (keys[at + 1].0 - keys[at - 1].0).max(1e-6);
        Params::weighted(&[
            (&keys[at + 1].1, 0.5 * span / width),
            (&keys[at - 1].1, -0.5 * span / width),
        ])
    };
    let s = (share - u0) / span;
    let (s2, s3) = (s * s, s * s * s);
    Params::weighted(&[
        (&keys[index].1, 2.0 * s3 - 3.0 * s2 + 1.0),
        (&tangent(index), s3 - 2.0 * s2 + s),
        (&keys[index + 1].1, -2.0 * s3 + 3.0 * s2),
        (&tangent(index + 1), s3 - s2),
    ])
}
