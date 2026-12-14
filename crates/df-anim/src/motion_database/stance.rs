//! A stance's arms, posed by rule. A generated stance carries its weight well and its arms
//! anywhere (a sword over the shoulder, a javelin cocked by the head, a bow held out to the
//! side), so [`with_stance_arms`] keeps a stance's legs, hips, spine and head and poses each
//! arm by its weapon class's rule ([`arm_rules`]): the hand goes to a goal in the body's own
//! level frame (from the hips, in shares of the shoulders' width and the arm's length, so it
//! is the same pose on a body of any size), the elbow where the goal points it, and the
//! clip's own small motion of that hand about its mean is kept, scaled down, so the arm
//! still breathes. A class whose generated stance already holds its weapon well keeps the
//! clip's arms, or has them carried a little further from the body.
//!
//! The rules are for a right-handed figure, as every clip of the database is; a left-handed
//! figure's machine mirrors the stance with every other clip.
use df_rig::{
    ArmSide, BONE_COUNT, Quat, RigError, StandardBone, StandardClip, StandardPose, Vec3,
    WeaponClass,
};

use crate::body::BodyProportions;

/// How much of the clip's own motion of a hand about its mean place a posed arm keeps.
const SWAY_SHARE: f32 = 0.5;
/// The most of its straight length an arm is stretched to, and the least (an elbow folded as
/// far as it goes).
const MOST_REACH_SHARE: f32 = 0.98;
const LEAST_REACH_SHARE: f32 = 0.25;
/// The elbow of an arm at rest: down, a little out from the ribs and a little back.
const ELBOW_DOWN: [f32; 3] = [0.35, -1.0, -0.25];
/// The elbow of an arm that carries a shield: out to the side, level with the forearm.
const ELBOW_OUT: [f32; 3] = [1.0, -0.3, -0.1];
/// How much further ahead of the body a crossbow's generated stance is carried, in arm
/// lengths: it tucks the weapon hand against the belly.
const CROSSBOW_AHEAD: f32 = 0.02;

/// Where a stance puts one arm. Places are in the body's own level frame: from the hips'
/// joint, up as the world is, ahead the way the hips face.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ArmGoal {
    /// The wrist: how far to its own side of the body's middle, in half shoulder widths (1
    /// is under its shoulder joint); how far over the hips' joint and how far ahead of it,
    /// in arm lengths (shoulder to wrist, straight).
    hand: [f32; 3],
    /// The way the elbow leaves the line from shoulder to wrist: out to its side, up,
    /// ahead.
    elbow: [f32; 3],
    /// How far the hand is tipped at the wrist toward its little finger, in degrees: a
    /// gripped shaft, upright in a level fist, leans ahead by this (back when negative).
    tip_deg: f32,
}

impl ArmGoal {
    const fn new(hand: [f32; 3], elbow: [f32; 3], tip_deg: f32) -> Self {
        Self {
            hand,
            elbow,
            tip_deg,
        }
    }
}

/// What a stance does with one arm of the clip.
#[derive(Debug, Clone, Copy, PartialEq)]
enum ArmRule {
    /// The clip's arm, as it is.
    Kept,
    /// The clip's arm with its wrist this many arm lengths further ahead of the body: the
    /// elbow stays on its side of the arm and the hand keeps its turn in the world.
    Carried { ahead: f32 },
    /// The arm put where the goal has it, whatever the clip did with it.
    Posed(ArmGoal),
}

/// A one-handed weapon at the ready: the hand in front of its own hip at navel height, a
/// forearm ahead of the body, the elbow bent by the ribs.
const WEAPON_HAND: ArmGoal = ArmGoal::new([0.65, 0.20, 0.50], ELBOW_DOWN, 30.0);
/// A thrown weapon (a javelin held near its butt): as [`WEAPON_HAND`], its point further
/// ahead, since no hold aims it.
const THROWING_HAND: ArmGoal = ArmGoal::new([0.65, 0.20, 0.50], ELBOW_DOWN, 50.0);
/// An empty hand, relaxed: lower, in front of its own hip, the arm a little bent.
const FREE_HAND: ArmGoal = ArmGoal::new([0.95, 0.05, 0.44], ELBOW_DOWN, 0.0);
/// A shield arm: the forearm level across the front at the lower chest.
const SHIELD_ARM: ArmGoal = ArmGoal::new([0.15, 0.48, 0.72], ELBOW_OUT, 0.0);
/// A bow, lowered: the hand in front of its hip with the arm a little bent, tipped back at
/// the wrist so the bow stands roughly upright in front of the leg.
const BOW_HAND: ArmGoal = ArmGoal::new([0.85, 0.05, 0.50], ELBOW_DOWN, -20.0);
/// A staff across the body: the weapon hand low in front of its hip, the other in front of
/// the chest, the two a staff's grips apart.
const STAFF_LOW_HAND: ArmGoal = ArmGoal::new([0.75, 0.05, 0.46], ELBOW_DOWN, 0.0);
const STAFF_HIGH_HAND: ArmGoal = ArmGoal::new([0.85, 0.60, 0.50], ELBOW_DOWN, 0.0);
/// A long haft across the body, as a staff, its grips nearer each other.
const HAFT_LOW_HAND: ArmGoal = ArmGoal::new([0.75, 0.05, 0.46], ELBOW_DOWN, 0.0);
const HAFT_HIGH_HAND: ArmGoal = ArmGoal::new([0.60, 0.52, 0.50], ELBOW_DOWN, 0.0);

/// The rule for each arm of a right-handed figure standing with `weapon` (`None`: no weapon
/// class): the right arm's, then the left's. The weapon is in the right hand, but a bow, in
/// the left (df-rig's sockets). The two-handed blade and the polearm, whose generated
/// stances hold both hands on the weapon in front of the body, keep the clip's arms, and so
/// does the stance for no weapon class.
fn arm_rules(weapon: Option<WeaponClass>) -> [ArmRule; 2] {
    let posed = |right, left| [ArmRule::Posed(right), ArmRule::Posed(left)];
    match weapon {
        Some(
            WeaponClass::OneHandedBlade
            | WeaponClass::OneHandedHafted
            | WeaponClass::Dagger
            | WeaponClass::Wand,
        ) => posed(WEAPON_HAND, FREE_HAND),
        Some(WeaponClass::Thrown) => posed(THROWING_HAND, FREE_HAND),
        Some(WeaponClass::Shield) => posed(WEAPON_HAND, SHIELD_ARM),
        Some(WeaponClass::Bow) => posed(FREE_HAND, BOW_HAND),
        Some(WeaponClass::Staff) => posed(STAFF_LOW_HAND, STAFF_HIGH_HAND),
        Some(WeaponClass::TwoHandedHafted) => posed(HAFT_LOW_HAND, HAFT_HIGH_HAND),
        Some(WeaponClass::Crossbow) => {
            [ArmRule::Carried {
                ahead: CROSSBOW_AHEAD,
            }; 2]
        }
        Some(WeaponClass::TwoHandedBlade | WeaponClass::Polearm) | None => [ArmRule::Kept; 2],
    }
}

/// An arm's bones, shoulder to hand, and which way its side lies (the left at +X).
fn arm(side: ArmSide) -> ([StandardBone; 4], f32) {
    match side {
        ArmSide::Left => (
            [
                StandardBone::LeftShoulder,
                StandardBone::LeftUpperArm,
                StandardBone::LeftLowerArm,
                StandardBone::LeftHand,
            ],
            1.0,
        ),
        ArmSide::Right => (
            [
                StandardBone::RightShoulder,
                StandardBone::RightUpperArm,
                StandardBone::RightLowerArm,
                StandardBone::RightHand,
            ],
            -1.0,
        ),
    }
}

/// A pose of the standard body, measured for one arm.
struct Measured {
    joints: [Vec3; BONE_COUNT],
    turns: [Quat; BONE_COUNT],
    /// The hips' joint, and the body's level frame as a turn from the figure's own: up as
    /// the world is, ahead the way the hips face.
    origin: Vec3,
    facing: Quat,
    /// Half the shoulders' width, and the arm's straight length, shoulder to wrist.
    half_width: f32,
    reach: f32,
}

impl Measured {
    fn new(pose: &StandardPose, side: ArmSide) -> Self {
        let joints = BodyProportions::standard(1.0).joint_positions(pose);
        let turns = BodyProportions::world_turns(pose);
        let hips = StandardBone::Hips.index();
        let ahead = turns[hips].rotate(Vec3::new(0.0, 0.0, 1.0));
        let ahead = Vec3::new(ahead.x, 0.0, ahead.z)
            .normalized()
            .unwrap_or(Vec3::new(0.0, 0.0, 1.0));
        let ([_, upper, lower, hand], _) = arm(side);
        let ([_, other, ..], _) = arm(match side {
            ArmSide::Left => ArmSide::Right,
            ArmSide::Right => ArmSide::Left,
        });
        let at = |bone: StandardBone| joints[bone.index()];
        Self {
            origin: joints[hips],
            facing: Quat::from_basis(Vec3::UP.cross(ahead), Vec3::UP, ahead),
            half_width: (at(upper) - at(other)).length() / 2.0,
            reach: (at(lower) - at(upper)).length() + (at(hand) - at(lower)).length(),
            joints,
            turns,
        }
    }

    fn at(&self, bone: StandardBone) -> Vec3 {
        self.joints[bone.index()]
    }
}

/// `pose`'s wrist on `side` as an [`ArmGoal`] gives a hand's place.
fn hand_of(pose: &StandardPose, side: ArmSide) -> Vec3 {
    let ([.., hand], sign) = arm(side);
    let body = Measured::new(pose, side);
    let placed = body.facing.inverse().rotate(body.at(hand) - body.origin);
    Vec3::new(
        sign * placed.x / body.half_width,
        placed.y / body.reach,
        placed.z / body.reach,
    )
}

/// Turns the upper arm and folds the elbow of `pose`'s arm on `side` (`body` is that pose,
/// measured) so the wrist stands `wrist` from the shoulder joint, as near as the arm
/// stretches and folds, with the elbow off the line between them the way `pointed` points
/// (both in the figure's frame). The elbow is a hinge about the arm's own up at rest: the
/// upper arm is turned so that hinge lies square to both bones. Gives the forearm's turn in
/// the figure's frame; `None`, and the arm as it was, for a wrist at the shoulder or an
/// elbow pointed along the arm.
fn reach(
    pose: &mut StandardPose,
    side: ArmSide,
    body: &Measured,
    wrist: Vec3,
    pointed: Vec3,
) -> Option<Quat> {
    let ([collar, upper, lower, hand], sign) = arm(side);
    let (upper_m, lower_m) = (
        (body.at(lower) - body.at(upper)).length(),
        (body.at(hand) - body.at(lower)).length(),
    );
    let toward = wrist.normalized()?;
    let apart = wrist.length().clamp(
        LEAST_REACH_SHARE * body.reach,
        MOST_REACH_SHARE * body.reach,
    );
    let aside = (pointed - toward * pointed.dot(toward)).normalized()?;
    let along = (upper_m * upper_m + apart * apart - lower_m * lower_m) / (2.0 * apart);
    let off = (upper_m * upper_m - along * along).max(0.0).sqrt();
    let elbow = toward * along + aside * off;
    let (upper_way, lower_way) = (elbow.normalized()?, (toward * apart - elbow).normalized()?);
    let hinge = upper_way.cross(lower_way).normalized()?;
    let upper_turn = Quat::from_basis(upper_way * sign, hinge * -sign, -upper_way.cross(hinge));
    let fold = Quat::from_axis_angle(
        Vec3::new(0.0, -sign, 0.0),
        upper_way.dot(lower_way).clamp(-1.0, 1.0).acos(),
    );
    let collar_turn = body.turns[collar.index()];
    pose.set_rotation(upper, (collar_turn.inverse() * upper_turn).normalized());
    pose.set_rotation(lower, fold);
    Some((upper_turn * fold).normalized())
}

/// `pose` with its arm on `side` put where `goal` has it, the wrist `sway` further (as
/// [`ArmGoal::hand`]): the collar at rest, the arm solved for the wrist's place with the
/// elbow where the goal points it, the hand tipped at the wrist.
fn posed(pose: &StandardPose, side: ArmSide, goal: ArmGoal, sway: Vec3) -> StandardPose {
    let ([collar, upper, _, hand], sign) = arm(side);
    let mut pose = pose.clone();
    pose.set_rotation(collar, Quat::IDENTITY);
    let body = Measured::new(&pose, side);
    let placed = Vec3::from_array(goal.hand) + sway;
    let placed = Vec3::new(
        sign * placed.x * body.half_width,
        placed.y * body.reach,
        placed.z * body.reach,
    );
    let wrist = body.origin + body.facing.rotate(placed) - body.at(upper);
    let [out, up, ahead] = goal.elbow;
    let pointed = body.facing.rotate(Vec3::new(sign * out, up, ahead));
    if reach(&mut pose, side, &body, wrist, pointed).is_some() {
        pose.set_rotation(
            hand,
            Quat::from_axis_angle(Vec3::UP, (sign * goal.tip_deg).to_radians()),
        );
    }
    pose
}

/// `pose` with its arm on `side` carried `ahead` arm lengths further ahead of the body: the
/// wrist moved the way the hips face, the elbow on the side of the arm it was, the hand's
/// turn in the world kept.
fn carried(pose: &StandardPose, side: ArmSide, ahead: f32) -> StandardPose {
    let ([_, upper, lower, hand], _) = arm(side);
    let body = Measured::new(pose, side);
    let ahead = body.facing.rotate(Vec3::new(0.0, 0.0, ahead * body.reach));
    let wrist = body.at(hand) - body.at(upper) + ahead;
    let pointed = body.at(lower) - body.at(upper);
    let hand_turn = body.turns[hand.index()];
    let mut pose = pose.clone();
    if let Some(forearm) = reach(&mut pose, side, &body, wrist, pointed) {
        pose.set_rotation(hand, (forearm.inverse() * hand_turn).normalized());
    }
    pose
}

/// `poses` (a stance of a right-handed figure with `weapon`) with each arm as its class's
/// rule has it ([`arm_rules`]; see the module), and every other bone and the hips' travel as
/// they were. The same poses give the same stance.
fn with_stance_arms(poses: &[StandardPose], weapon: Option<WeaponClass>) -> Vec<StandardPose> {
    let mut stance = poses.to_vec();
    let sides = [ArmSide::Right, ArmSide::Left];
    for (side, rule) in sides.into_iter().zip(arm_rules(weapon)) {
        match rule {
            ArmRule::Kept => {}
            ArmRule::Carried { ahead } => {
                for pose in &mut stance {
                    *pose = carried(pose, side, ahead);
                }
            }
            ArmRule::Posed(goal) => {
                let hands: Vec<Vec3> = poses.iter().map(|pose| hand_of(pose, side)).collect();
                let sum = hands.iter().fold(Vec3::ZERO, |sum, hand| sum + *hand);
                let mean = sum * (1.0 / hands.len().max(1) as f32);
                for (pose, hand) in stance.iter_mut().zip(hands) {
                    *pose = posed(pose, side, goal, (hand - mean) * SWAY_SHARE);
                }
            }
        }
    }
    stance
}

/// `clip` (a stance of a right-handed figure with `weapon`) with its arms as the class's
/// rule has them ([`with_stance_arms`] of its poses), with its id, frame time and planted
/// speed.
pub(super) fn stance_clip(
    clip: &StandardClip,
    weapon: Option<WeaponClass>,
) -> Result<StandardClip, RigError> {
    if arm_rules(weapon) == [ArmRule::Kept; 2] {
        return Ok(clip.clone());
    }
    StandardClip::from_poses(
        clip.id(),
        clip.frame_s(),
        with_stance_arms(clip.poses(), weapon),
        clip.planted_speed_hip_heights_per_s(),
    )
}
