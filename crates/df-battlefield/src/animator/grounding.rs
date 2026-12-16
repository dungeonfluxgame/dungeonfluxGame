//! Rig body anchors, mesh support hulls, footing, standing foot IK, and world placement.

use std::f32::consts::FRAC_PI_2;

use df_rig::{
    IkPose, IkSolver, LegIkConfig, LegSide, Mat4, Quat, Rig, RigProfile, RiggedModel, StandardBone,
    Transform, Vec3,
};

use crate::models::AnimState;
use crate::sprites::{FEET_LIFT_M, LYING_LIFT_M};

use super::math::{X, Y, about};
use super::procedural::tip_share;

/// Up to this share of its height above its lower foot, a standing figure's other foot is set
/// down level with it (a crossfade, or a rig's own leg lengths under a clip bought for another,
/// leaves it hovering); the hold eases off to none at twice this, so a lifting foot steps away.
const PLANT_SHARE: f32 = 0.02;

/// Where an action's effect leaves the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseHand {
    /// The weapon hand.
    Right,
    /// The bow hand, held out toward the target.
    Left,
    /// Between the hands (a spell).
    Both,
}

/// Where action `state`'s effect leaves the body: a spell from between the hands, an arrow from
/// the hand held toward the target, a thrown weapon or a blow from the weapon hand (a throw plays
/// the melee swing's arm until a throw clip is bought: `thrown` falls back to `melee`).
pub fn release_hand(state: AnimState) -> ReleaseHand {
    match state {
        AnimState::Cast => ReleaseHand::Both,
        AnimState::Ranged => ReleaseHand::Left,
        _ => ReleaseHand::Right,
    }
}

/// Points on a posed figure that effects leave from and land on, in battlefield metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyAnchors {
    pub right_hand: [f32; 3],
    pub left_hand: [f32; 3],
    pub chest: [f32; 3],
    /// Orientation of the same joint, in world space, for attached props.
    pub chest_rotation: Quat,
    pub head: [f32; 3],
    /// The left shoulder (upper-arm) and elbow joints: how far the off hand reaches.
    pub left_shoulder: [f32; 3],
    pub left_elbow: [f32; 3],
}

impl BodyAnchors {
    /// Where an action's effect leaves from `hand` ([`release_hand`]).
    pub fn release(&self, hand: ReleaseHand) -> [f32; 3] {
        match hand {
            ReleaseHand::Right => self.right_hand,
            ReleaseHand::Left => self.left_hand,
            ReleaseHand::Both => {
                std::array::from_fn(|axis| (self.right_hand[axis] + self.left_hand[axis]) * 0.5)
            }
        }
    }
}

/// The anchors of a figure whose rig (profiled by `profile`) has world matrices `worlds` (in
/// its own space) and is placed by `placed`; `None` when the profile lacks a bone.
pub fn body_anchors(profile: &RigProfile, worlds: &[Mat4], placed: &Mat4) -> Option<BodyAnchors> {
    let point = |bone: StandardBone| {
        let world = worlds.get(profile.node(bone)?)?;
        Some(placed.transform_point(world.translation()).to_array())
    };
    Some(BodyAnchors {
        right_hand: point(StandardBone::RightHand)?,
        left_hand: point(StandardBone::LeftHand)?,
        chest: point(StandardBone::UpperChest)?,
        chest_rotation: (*placed * *worlds.get(profile.node(StandardBone::UpperChest)?)?)
            .rotation_quat(),
        head: point(StandardBone::Head)?,
        left_shoulder: point(StandardBone::LeftUpperArm)?,
        left_elbow: point(StandardBone::LeftLowerArm)?,
    })
}

/// Sample the mesh once at the extremes of each joint's weighted vertices.
/// Keeping all four weights makes long toes, hands and bulky silhouettes
/// follow the same skinning as the renderer at a fraction of a full mesh scan.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SupportPoint {
    joints: [(usize, Vec3, f32); 4],
    pub(crate) leg: Option<LegSide>,
}

impl SupportPoint {
    fn sample(model: &RiggedModel, profile: &RigProfile) -> Vec<Self> {
        use StandardBone::*;
        let skin = &model.skin;
        let mesh = &model.mesh;
        let feet = [LeftFoot, LeftToes, RightFoot, RightToes].map(|bone| profile.node(bone));
        // Six axis extrema, twelve edge normals and eight corners of each bone's support hull.
        let mut best = vec![[(f32::NEG_INFINITY, usize::MAX); 42]; skin.joints.len()];
        for (i, &[x, y, z]) in mesh.positions.iter().enumerate() {
            let mut owner = 0;
            for j in 1..4 {
                if mesh.weights[i][j] > mesh.weights[i][owner] {
                    owner = j;
                }
            }
            let projections = [
                x,
                -x,
                y,
                -y,
                z,
                -z,
                x + y,
                x - y,
                -x + y,
                -x - y,
                y + z,
                y - z,
                -y + z,
                -y - z,
                x + z,
                x - z,
                -x + z,
                -x - z,
                x + y + z,
                x + y - z,
                x - y + z,
                x - y - z,
                -x + y + z,
                -x + y - z,
                -x - y + z,
                -x - y - z,
                // Shallow and steep support angles pick up the curved soles
                // between the axis and diagonal extrema on a sloped tread.
                -y * 3. + x,
                -y * 3. - x,
                -y * 3. + z,
                -y * 3. - z,
                -y + 3. * x,
                -y - 3. * x,
                -y + 3. * z,
                -y - 3. * z,
                -y * 3. + x + z,
                -y * 3. - x + z,
                -y * 3. + x - z,
                -y * 3. - x - z,
                -y + 3. * x + 3. * z,
                -y - 3. * x + 3. * z,
                -y + 3. * x - 3. * z,
                -y - 3. * x - 3. * z,
            ];
            let owner = usize::from(mesh.joints[i][owner]);
            let samples = if feet.contains(&Some(skin.joints[owner])) {
                42
            } else {
                26
            };
            for (point, score) in best[owner][..samples].iter_mut().zip(projections) {
                if score > point.0 {
                    *point = (score, i);
                }
            }
        }
        let mut out = Vec::new();
        for (joint, points) in best.into_iter().enumerate() {
            let leg = feet
                .iter()
                .position(|node| *node == Some(skin.joints[joint]))
                .map(|i| if i < 2 { LegSide::Left } else { LegSide::Right });
            let mut indices = points.map(|(_, i)| i);
            indices.sort_unstable();
            for (n, &i) in indices.iter().enumerate() {
                if i == usize::MAX || (n > 0 && i == indices[n - 1]) {
                    continue;
                }
                let p = Vec3::from_array(mesh.positions[i]);
                let joints = std::array::from_fn(|j| {
                    let k = usize::from(mesh.joints[i][j]);
                    (
                        skin.joints[k],
                        skin.inverse_binds[k].transform_point(p),
                        mesh.weights[i][j],
                    )
                });
                out.push(Self { joints, leg });
            }
        }
        out.sort_unstable_by_key(|probe| probe.leg.is_none());
        out
    }

    pub(crate) fn position(&self, worlds: &[Mat4]) -> Vec3 {
        let mut sum = Vec3::ZERO;
        for &(joint, point, weight) in &self.joints {
            if weight > 0. {
                sum = sum + worlds[joint].transform_point(point) * weight;
            }
        }
        sum
    }
}

/// Where a model stands in its own space, from its bind pose.
#[derive(Debug, Clone, PartialEq)]
pub struct Footing {
    pub(crate) support: Vec<SupportPoint>,
    /// The point between its feet on the ground: its hips' x and z, its lowest y.
    pub feet: [f32; 3],
    /// Its height from its lowest to its highest point.
    pub height: f32,
    /// How far it reaches behind its hips (cloak and back), which it lies on.
    pub back: f32,
    /// The height of its lowest foot joint (ankle or toes) in its bind pose.
    pub sole: f32,
    /// How far its highest point (the crown, or the hair or hat on it) stands over its head
    /// bone in its bind pose, so a name plate goes just over its own head whatever its pose or
    /// base.
    pub crown: f32,
}

/// The lowest foot joint (ankle or toes) of a rig profiled by `profile` with world matrices
/// `worlds`, in its own space; `None` when the profile has no foot.
fn lowest_foot(profile: &RigProfile, worlds: &[Mat4]) -> Option<f32> {
    [
        StandardBone::LeftFoot,
        StandardBone::LeftToes,
        StandardBone::RightFoot,
        StandardBone::RightToes,
    ]
    .into_iter()
    .filter_map(|bone| worlds.get(profile.node(bone)?))
    .map(|world| world.translation().y)
    .reduce(f32::min)
}

/// Sets a still, standing figure's higher foot down level with its lower one (see
/// [`PLANT_SHARE`]) by `ik`'s leg IK, its ankle lowered and its sole kept as the clip turns it.
/// The knee bends toward its thigh's front, or the hips' front should the thigh face behind them,
/// so it never bends backwards. `locals` and `worlds` are the rig posed in its own space, updated
/// in place; run before [`ground_lift`], which then stands both feet on the base.
pub fn plant_standing_feet(
    ik: &dyn IkSolver,
    rig: &Rig,
    profile: &RigProfile,
    locals: &mut [Transform],
    worlds: &mut [Mat4],
    footing: &Footing,
) {
    let (Some(lowest), Some(hips_front)) = (
        lowest_foot(profile, worlds),
        profile.bone_front(StandardBone::Hips, worlds),
    ) else {
        return;
    };
    let band = PLANT_SHARE * footing.height;
    for (side, upper, foot, toes) in [
        (
            LegSide::Left,
            StandardBone::LeftUpperLeg,
            StandardBone::LeftFoot,
            StandardBone::LeftToes,
        ),
        (
            LegSide::Right,
            StandardBone::RightUpperLeg,
            StandardBone::RightFoot,
            StandardBone::RightToes,
        ),
    ] {
        let height = |bone| Some(worlds.get(profile.node(bone)?)?.translation().y);
        let (Some(ankle), Some(own)) = (
            profile.node(foot).and_then(|node| worlds.get(node)),
            [foot, toes].into_iter().filter_map(height).reduce(f32::min),
        ) else {
            continue;
        };
        let ankle = ankle.translation();
        let gap = own - lowest;
        if !(gap > 0.0 && gap < 2.0 * band) {
            continue;
        }
        let lowered = gap * (2.0 - gap / band).min(1.0);
        let pole = profile
            .bone_front(upper, worlds)
            .filter(|front| front.dot(hips_front) >= 0.0)
            .unwrap_or(hips_front);
        let _ = ik.solve_leg(
            &mut IkPose {
                rig,
                profile,
                locals,
                worlds,
                placed: Mat4::IDENTITY,
            },
            ankle - Vec3::UP * lowered,
            pole,
            LegIkConfig {
                side,
                ..LegIkConfig::default()
            },
        );
    }
}

/// How far up, in the model's own units, a figure posed with `worlds` moves to stay on its base.
/// Use the skin below the feet for a gait, and the entire silhouette for a
/// fallen clip. Rigs without sampled contacts retain anatomical estimates.
pub fn ground_lift(profile: &RigProfile, worlds: &[Mat4], footing: &Footing, fallen: bool) -> f32 {
    if let Some(lowest) = footing
        .support
        .iter()
        .take_while(|p| fallen || p.leg.is_some())
        .map(|p| p.position(worlds).y)
        .reduce(f32::min)
    {
        // Leave a few millimetres for corners between hull samples on a
        // tumbling body. The standing sole stays at its measured height.
        let margin = if fallen { 0.003 * footing.height } else { 0. };
        return footing.feet[1] + margin - lowest;
    }
    if !fallen {
        return lowest_foot(profile, worlds).map_or(0.0, |foot| footing.sole - foot);
    }
    let torso = [
        StandardBone::Hips,
        StandardBone::Spine,
        StandardBone::Chest,
        StandardBone::UpperChest,
    ];
    StandardBone::ALL
        .into_iter()
        .filter_map(|bone| {
            let height = worlds.get(profile.node(bone)?)?.translation().y;
            let rests_at = if torso.contains(&bone) {
                footing.feet[1] + footing.back
            } else {
                footing.sole
            };
            Some(rests_at - height)
        })
        .reduce(f32::max)
        .unwrap_or(0.0)
}

/// The hips' height, in metres, of a figure whose rig is `profile` standing `height_m` tall on
/// `footing`.
pub fn hip_height_m(profile: &RigProfile, footing: &Footing, height_m: f32) -> f32 {
    profile.hip_height_m() * height_m / footing.height.max(1e-3)
}

/// Where `model` stands in its own space: its hips over the ground, the ground at its lowest
/// point, its height and how far it reaches behind its hips.
pub fn footing(model: &RiggedModel, profile: &RigProfile) -> Footing {
    let rig = &model.rig;
    let rest: Vec<Transform> = (0..rig.len()).map(|node| rig.rest(node)).collect();
    let mut worlds = Vec::new();
    rig.world_matrices(&rest, &mut worlds);
    let hips = profile
        .node(StandardBone::Hips)
        .and_then(|node| worlds.get(node))
        .map_or(Vec3::ZERO, Mat4::translation);
    let positions = &model.mesh.positions;
    let lowest = |axis: usize| {
        positions
            .iter()
            .map(|point| point[axis])
            .fold(f32::MAX, f32::min)
    };
    let highest = |axis: usize| {
        positions
            .iter()
            .map(|point| point[axis])
            .fold(f32::MIN, f32::max)
    };
    let head = profile
        .node(StandardBone::Head)
        .and_then(|node| worlds.get(node))
        .map_or(highest(1), |world| world.translation().y);
    Footing {
        support: SupportPoint::sample(model, profile),
        feet: [hips.x, lowest(1), hips.z],
        height: highest(1) - lowest(1),
        back: (hips.z - lowest(2)).max(0.0),
        sole: lowest_foot(profile, &worlds).unwrap_or(lowest(1)),
        crown: (highest(1) - head).max(0.0),
    }
}

/// The matrix placing a model standing on `footing` on a base at `base`, facing `heading`, at
/// `scale`, `lie_share` of the way to lying on its back along its base (eased; its head away from
/// where it faces).
pub fn figure_matrix(
    base: [f32; 3],
    heading: f32,
    scale: f32,
    footing: &Footing,
    lie_share: f32,
) -> Mat4 {
    let lying = tip_share(lie_share);
    let tilt = FRAC_PI_2 * lying;
    let facing = about(Y, heading);
    let tipped = about(X, -tilt);
    // It tips back about the ground under its back, so nothing behind it sinks and its feet do
    // not rise; once down it is slid forward to lie centred on its base.
    let pivot = Vec3::new(0.0, 0.0, -footing.back * scale);
    let around = pivot - tipped.rotate(pivot);
    let centred = Vec3::new(
        0.0,
        0.0,
        lying * (footing.back + footing.height * 0.5) * scale,
    );
    let lift = FEET_LIFT_M + lying * (LYING_LIFT_M - FEET_LIFT_M);
    let placed = Transform {
        translation: Vec3::from_array(base)
            + Vec3::new(0.0, lift, 0.0)
            + facing.rotate(around + centred),
        rotation: facing * tipped,
        scale: Vec3::new(scale, scale, scale),
    };
    let to_feet = Transform {
        translation: -Vec3::from_array(footing.feet),
        ..Transform::IDENTITY
    };
    placed.matrix() * to_feet.matrix()
}
