use df_rig::{Mat4, Quat, Rig, RigProfile, StandardBone, Transform, Vec3};

use crate::rotation::smoothstep;
use crate::terrain::TerrainSurface;

// The distances below in metres are the standard figure's (`FIGURE_HIP_HEIGHT_M` at the
// hips); the engine uses each by the size of the figure it places (its hip height in the world
// over that one's), so a goblin's sole and an ogre's each land whole on a tread of their own
// size.
/// How far past the toe joint the sole reaches, in metres (probed so a swing clears risers).
pub(super) const TOE_MARGIN_M: f32 = 0.04;
/// How far behind the ankle joint the heel reaches, in metres.
const HEEL_MARGIN_M: f32 = 0.05;
/// How far a foothold may move along the foot to find level ground, in metres, and its step.
const FOOTHOLD_REACH_M: f32 = 0.16;
const FOOTHOLD_STEP_M: f32 = 0.01;
/// How far back a foothold may move to keep a step within one riser of the other foot (a tread
/// and a half), in metres.
const FOOTHOLD_BACK_REACH_M: f32 = 0.48;
/// How far the ground under a sole may stray from a plane, in metres, and still be level ground
/// (one tread, one ramp) rather than an edge.
const FOOTHOLD_FLATNESS_M: f32 = 0.012;
/// How far past heel and toe a foothold's level ground must reach, in metres, so a sole never
/// lands snug against a riser or on a nosing.
const FOOTHOLD_EDGE_MARGIN_M: f32 = 0.03;

/// Segment masses as shares of the body's (Winter, Biomechanics and Motor Control of Human
/// Movement, table 4.1), each at the middle of its bone toward the next joint: the pelvis,
/// abdomen, thorax, head and neck, then one arm's and one leg's segments.
const PELVIS_MASS: f32 = 0.142;
const ABDOMEN_MASS: f32 = 0.139;
const THORAX_MASS: f32 = 0.216;
const HEAD_MASS: f32 = 0.081;
const UPPER_ARM_MASS: f32 = 0.028;
const FOREARM_MASS: f32 = 0.016;
const HAND_MASS: f32 = 0.006;
const THIGH_MASS: f32 = 0.100;
const SHANK_MASS: f32 = 0.0465;
const FOOT_MASS: f32 = 0.0145;

/// How far the hips' front lies along the way a pose's own knee stands off the line from
/// its hip to its ankle for the front alone to say which way the knee bends, and how little
/// for the pose's knee to say it alone.
const POLE_FRONT_ALONE: f32 = 0.7;
const POLE_KNEE_ALONE: f32 = 0.3;
/// How far a pose's knee stands off the line from its hip to its ankle, as a share of that
/// line, for the knee to be trusted fully to say which way it bends.
const POLE_KNEE_TRUSTED_SHARE: f32 = 0.1;
/// The fastest the plane a knee bends in turns about its leg, in radians a second (two turns:
/// 24 degrees a frame at 30 frames a second).
const POLE_TURN_RAD_S: f32 = 4.0 * std::f32::consts::PI;

/// The way a knee bends as its leg reaches from `hip` to `target`: the hips' front, and, as
/// a deep bend of the trunk brings that front onto the leg's line or past it (where it no
/// longer says which side of the line the knee is on, and a small change would flip the leg
/// over), the way the pose's own `knee` stands off the line from its hip to its `ankle`.
pub(crate) fn knee_pole(
    hips_front: Vec3,
    hip: Vec3,
    knee: Vec3,
    ankle: Vec3,
    target: Vec3,
) -> Vec3 {
    let (Some(line), Some(posed)) = ((target - hip).normalized(), (ankle - hip).normalized())
    else {
        return hips_front;
    };
    let stands_off = (knee - hip) - posed * (knee - hip).dot(posed);
    let own = stands_off.length();
    let Some(knee_side) = (stands_off - line * stands_off.dot(line)).normalized() else {
        return hips_front;
    };
    let across = hips_front - line * hips_front.dot(line);
    let taken = smoothstep(
        (POLE_FRONT_ALONE - across.dot(knee_side)) / (POLE_FRONT_ALONE - POLE_KNEE_ALONE),
    ) * smoothstep(own / (POLE_KNEE_TRUSTED_SHARE * (ankle - hip).length()));
    if taken <= 0.0 {
        return hips_front;
    }
    across * (1.0 - taken) + knee_side * taken
}

/// `pole` turned no further from `held`, the knee's pole a frame ago, than a knee's plane
/// may turn in `dt_s`: a pole that swings round faster would throw the knee across.
pub(crate) fn slewed(held: Option<Vec3>, pole: Vec3, dt_s: f32) -> Vec3 {
    let (Some(held), Some(wanted)) = (held.and_then(Vec3::normalized), pole.normalized()) else {
        return pole;
    };
    let angle = held.dot(wanted).clamp(-1.0, 1.0).acos();
    let most = POLE_TURN_RAD_S * dt_s;
    if angle <= most {
        return pole;
    }
    Quat::IDENTITY
        .slerp(Quat::from_to(held, wanted), most / angle)
        .rotate(held)
}

/// How high `rig`'s ankle and toe joints stand as the rig was bound (the pose its maker
/// stood it in), in the rig's own units over the rig's origin: the lower of its two feet's.
/// The origin is where a figure's placement puts the ground, and a bound rig stands its
/// soles on it, so these are the heights of the joints over the sole: no lower may a foot
/// on the ground carry them. ([`RigProfile::hip_height_m`] is measured from the lowest foot
/// joint, not from the sole, and is not what a foot stands on.) `None` for a rig with no
/// feet.
pub fn sole_heights(rig: &Rig, profile: &RigProfile) -> Option<(f32, f32)> {
    let locals: Vec<Transform> = (0..rig.len()).map(|node| rig.rest(node)).collect();
    let mut worlds = Vec::new();
    rig.world_matrices(&locals, &mut worlds);
    let bound_y = |bone: StandardBone| Some(worlds[profile.node(bone)?].translation().y);
    let lower = |left: StandardBone, right: StandardBone| match (bound_y(left), bound_y(right)) {
        (Some(left), Some(right)) => Some(left.min(right)),
        (one, other) => one.or(other),
    };
    let ankle = lower(StandardBone::LeftFoot, StandardBone::RightFoot)?;
    let toes = lower(StandardBone::LeftToes, StandardBone::RightToes).unwrap_or(0.0);
    Some((ankle.max(0.0), toes.max(0.0)))
}

/// How far one step may climb or drop: from the other foot's ground, at most `most_m`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct StepRise {
    pub(super) from_y: f32,
    pub(super) most_m: f32,
}

/// Where a foot with its ankle at `ankle` and toe joint at `toe` should move along its length
/// (across the ground) so its whole sole, heel to tip, stands on level ground: the nearest shift
/// within [`FOOTHOLD_REACH_M`] where the ground under the sole is one plane (one tread, one
/// ramp), none where it already is or no shift finds one. The margins, reaches and flatness
/// are the standard figure's times `size`, the figure's.
pub(super) fn foothold_shift(
    terrain: &dyn TerrainSurface,
    ankle: Vec3,
    toe: Vec3,
    front: Vec3,
    rise: Option<StepRise>,
    size: f32,
) -> Vec3 {
    let along = Vec3::new(toe.x - ankle.x, 0.0, toe.z - ankle.z);
    let length = along.length();
    let along = along.normalized().unwrap_or(front);
    let heel = -(HEEL_MARGIN_M + FOOTHOLD_EDGE_MARGIN_M) * size;
    let tip = length + (TOE_MARGIN_M + FOOTHOLD_EDGE_MARGIN_M) * size;
    let level = |shift: f32| {
        let ground = |offset: f32| {
            let at = ankle + along * (shift + offset);
            terrain.sample(at.x, at.z).height_y_m
        };
        let (from, to) = (ground(heel), ground(tip));
        let flat = [0.0, length * 0.5, length].into_iter().all(|offset| {
            let share = (offset - heel) / (tip - heel).max(1e-4);
            (ground(offset) - (from + (to - from) * share)).abs() <= FOOTHOLD_FLATNESS_M * size
        });
        flat && rise.is_none_or(|rise| (ground(length * 0.5) - rise.from_y).abs() <= rise.most_m)
    };
    // The nearest level foothold; one a step may not reach is passed over for a nearer tread
    // behind, as far back as a tread and a half.
    let ahead = (FOOTHOLD_REACH_M / FOOTHOLD_STEP_M).round() as i32;
    let behind = if rise.is_some() {
        (FOOTHOLD_BACK_REACH_M / FOOTHOLD_STEP_M).round() as i32
    } else {
        ahead
    };
    (0..=ahead.max(behind))
        .flat_map(|step| {
            [
                (step <= ahead).then_some(step),
                (step <= behind).then_some(-step),
            ]
        })
        .flatten()
        .map(|step| step as f32 * FOOTHOLD_STEP_M * size)
        .find(|shift| level(*shift))
        .map_or(Vec3::ZERO, |shift| along * shift)
}

/// A posed body's centres of mass in the world.
pub(super) struct BodyMass {
    pub(super) whole: Vec3,
    /// Everything above the lower spine (abdomen, thorax, head, arms).
    pub(super) upper: Vec3,
    pub(super) upper_share: f32,
    /// The figure's scale in the world.
    pub(super) scale: f32,
}

/// The body's centres of mass from standard segment masses (see the constants), each segment's
/// at the middle of its bone; `None` without hips, spine and both legs.
pub(super) fn body_mass(profile: &RigProfile, worlds: &[Mat4], placed: &Mat4) -> Option<BodyMass> {
    let at = |bone: StandardBone| {
        profile
            .node(bone)
            .map(|node| placed.transform_point(worlds[node].translation()))
    };
    let mid = |from: StandardBone, to: StandardBone| Some((at(from)? + at(to)?) * 0.5);
    let hips = at(StandardBone::Hips)?;
    let spine = at(StandardBone::Spine)?;
    let chest = at(StandardBone::Chest).unwrap_or(spine);
    let neck = at(StandardBone::Neck)
        .or_else(|| at(StandardBone::Head))
        .unwrap_or(chest);
    let head = at(StandardBone::Head).unwrap_or(neck);
    let mut upper = (Vec3::ZERO, 0.0_f32);
    let mut lower = (Vec3::ZERO, 0.0_f32);
    let add = |acc: &mut (Vec3, f32), point: Vec3, mass: f32| {
        acc.0 = acc.0 + point * mass;
        acc.1 += mass;
    };
    add(&mut upper, (spine + chest) * 0.5, ABDOMEN_MASS);
    add(&mut upper, (chest + neck) * 0.5, THORAX_MASS);
    add(&mut upper, head, HEAD_MASS);
    add(&mut lower, hips, PELVIS_MASS);
    use StandardBone as B;
    for (arm, forearm, hand) in [
        (B::LeftUpperArm, B::LeftLowerArm, B::LeftHand),
        (B::RightUpperArm, B::RightLowerArm, B::RightHand),
    ] {
        if let Some(point) = mid(arm, forearm) {
            add(&mut upper, point, UPPER_ARM_MASS);
        }
        if let Some(point) = mid(forearm, hand) {
            add(&mut upper, point, FOREARM_MASS);
        }
        if let Some(point) = at(hand) {
            add(&mut upper, point, HAND_MASS);
        }
    }
    for (thigh, shank, foot, toes) in [
        (B::LeftUpperLeg, B::LeftLowerLeg, B::LeftFoot, B::LeftToes),
        (
            B::RightUpperLeg,
            B::RightLowerLeg,
            B::RightFoot,
            B::RightToes,
        ),
    ] {
        add(&mut lower, mid(thigh, shank)?, THIGH_MASS);
        add(&mut lower, mid(shank, foot)?, SHANK_MASS);
        add(&mut lower, mid(foot, toes).or_else(|| at(foot))?, FOOT_MASS);
    }
    let upper_at = upper.0 * (1.0 / upper.1.max(1e-6));
    let whole_mass = upper.1 + lower.1;
    let whole = (upper.0 + lower.0) * (1.0 / whole_mass.max(1e-6));
    let scale = Vec3::new(placed.0[0], placed.0[1], placed.0[2])
        .length()
        .max(1e-4);
    Some(BodyMass {
        whole,
        upper: upper_at,
        upper_share: upper.1 / whole_mass.max(1e-6),
        scale,
    })
}
