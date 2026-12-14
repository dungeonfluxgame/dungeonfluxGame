//! The one judgement every candidate bone map gets, whoever put it forward: the checks of
//! [`FitCheckId`] in order, and the measures of a map that gets far enough to have them. A
//! check that cannot run because an earlier one failed is left out, and the fit then holds no
//! measures.
use std::collections::BTreeMap;

use crate::convention::Convention;
use crate::hold::HandMeasure;
use crate::math::{Mat4, Quat, Vec3};
use crate::pose::StandardPose;
use crate::profile::RigProfile;
use crate::rig::{Rig, RiggedModel};
use crate::skeleton::{BONE_COUNT, StandardBone};
use crate::socket::WeaponSocket;
use crate::solver::ArmSide;

use super::anatomy::{self, Anatomy};
use super::{
    Axis, BodyMeasure, BoneMap, FitCheck, FitCheckId, FitMeasures, FitOutcome, FitReport,
    FitSource, FittedHand, FittedNode, FittedSocket, HandSummary, RIG_FIT_FORMAT, RestPoseKind,
    RigFit, SkinCounts,
};

/// Left and right limb bones this unlike in length warn, and this unlike fail (shares of the
/// longer).
const SYMMETRY_WARN_SHARE: f32 = 0.08;
const SYMMETRY_FAIL_SHARE: f32 = 0.25;
/// The shares of the stated height a usual figure's sizes lie within; outside them the
/// proportions warn.
const HIP_HEIGHT_SHARES: (f32, f32) = (0.38, 0.65);
const ARM_SHARES: (f32, f32) = (0.24, 0.42);
const LEG_SHARES: (f32, f32) = (0.3, 0.58);
const FOREARM_LEAST_SHARE: f32 = 0.11;
/// A body part with fewer of the skin's vertices than this share warns; with none it fails.
const PART_LEAST_SHARE: f32 = 0.001;
/// How far one ankle may stand above the other, and the lowest foot joint above the skin's
/// floor, as shares of the bind height: past the first of each pair the feet warn, past the
/// second they fail.
const FEET_LEVEL_SHARES: (f32, f32) = (0.03, 0.1);
const FLOOR_GAP_SHARES: (f32, f32) = (0.1, 0.25);
/// A posed bone may differ from its bind length by this share, and point this far off where
/// the pose sends it (degrees).
const SMOKE_MOST_DRIFT_SHARE: f32 = 0.01;
const SMOKE_MOST_AIM_DEG: f32 = 10.0;
/// A vertex is torn when a pose moves it this share of the figure's height nearer to or
/// farther from the joint that owns it; more than this share of the skin torn fails.
const TORN_LEAST_HEIGHT_SHARE: f32 = 0.1;
const TORN_MOST_SKIN_SHARE: f32 = 0.02;
/// Arms hanging less than the first below level rest in a T-pose, less than the second in an
/// A-pose, lower in an I-pose (degrees); arms this unlike rest in none of them.
const T_POSE_MOST_DROP_DEG: f32 = 20.0;
const A_POSE_MOST_DROP_DEG: f32 = 70.0;
const ARMS_MOST_UNLIKE_DEG: f32 = 20.0;

/// A bone map and who put it forward. Axes left `None` are told from the skeleton.
pub(crate) struct Candidate {
    pub(crate) source: FitSource,
    pub(crate) map: BoneMap,
    pub(crate) up: Option<Axis>,
    pub(crate) facing: Option<Axis>,
}

/// A check's outcome with its numbers; a number that is not finite reads `f32::MAX`, so a
/// report always writes and reads back as JSON.
fn check(id: FitCheckId, outcome: FitOutcome, numbers: &[(&str, f32)]) -> FitCheck {
    FitCheck {
        id,
        outcome,
        numbers: numbers
            .iter()
            .map(|(name, value)| {
                let value = if value.is_finite() { *value } else { f32::MAX };
                ((*name).to_owned(), value)
            })
            .collect(),
    }
}

/// Fail past `fail`, warn past `warn`, else pass.
fn graded(value: f32, (warn, fail): (f32, f32)) -> FitOutcome {
    if value.is_nan() || value > fail {
        FitOutcome::Fail
    } else if value > warn {
        FitOutcome::Warn
    } else {
        FitOutcome::Pass
    }
}

fn worst(outcomes: impl IntoIterator<Item = FitOutcome>) -> FitOutcome {
    let rank = |outcome: &FitOutcome| match outcome {
        FitOutcome::Pass => 0,
        FitOutcome::Warn => 1,
        FitOutcome::Fail => 2,
    };
    outcomes
        .into_iter()
        .max_by_key(rank)
        .unwrap_or(FitOutcome::Pass)
}

fn pass_or_fail(passes: bool) -> FitOutcome {
    if passes {
        FitOutcome::Pass
    } else {
        FitOutcome::Fail
    }
}

fn count(value: usize) -> f32 {
    value as f32
}

/// Whether `node` lies below `above` in `rig`'s tree (never itself).
fn descends(rig: &Rig, node: usize, above: usize) -> bool {
    std::iter::successors(rig.parent(node), |at| rig.parent(*at)).any(|at| at == above)
}

fn one_skeleton(model: &RiggedModel, anatomy: &Anatomy, counts: SkinCounts) -> FitCheck {
    let finite = |place: &Vec3| place.x.is_finite() && place.y.is_finite() && place.z.is_finite();
    let adrift = anatomy
        .positions
        .iter()
        .chain(&anatomy.vertices)
        .filter(|place| !finite(place))
        .count();
    let is_one = counts.skins == 1
        && counts.skinned_meshes == 1
        && anatomy.roots.len() == 1
        && adrift == 0
        && !anatomy.vertices.is_empty();
    check(
        FitCheckId::OneSkeleton,
        pass_or_fail(is_one),
        &[
            ("skins", count(counts.skins)),
            ("skinned_meshes", count(counts.skinned_meshes)),
            ("joint_roots", count(anatomy.roots.len())),
            ("joints", count(model.skin.joints.len())),
            ("vertices", count(anatomy.vertices.len())),
            ("non_finite_places", count(adrift)),
        ],
    )
}

fn bones_mapped(rig: &Rig, anatomy: &Anatomy, map: &BoneMap) -> FitCheck {
    let missing = StandardBone::REQUIRED
        .iter()
        .filter(|bone| map.nodes[bone.index()].is_none())
        .count();
    let named: Vec<usize> = map.nodes.iter().flatten().copied().collect();
    let doubled = named
        .iter()
        .enumerate()
        .filter(|(index, node)| named.iter().take(*index).any(|earlier| earlier == *node))
        .count();
    let absent = named.iter().filter(|node| **node >= rig.len()).count();
    // Told, never failed: the fit goes by node index, so a name two nodes share stands between
    // no bone and its node. A loader that goes by name needs the file conformed first.
    let shared = named
        .iter()
        .chain(map.tips.iter().flatten())
        .filter(|node| **node < rig.len() && rig.find(rig.name(**node)) != Some(**node))
        .count();
    let unbound = named
        .iter()
        .filter(|node| !anatomy.is_joint.get(**node).copied().unwrap_or(false))
        .count();
    check(
        FitCheckId::BonesMapped,
        pass_or_fail(missing + doubled + absent == 0),
        &[
            ("required", count(StandardBone::REQUIRED.len())),
            ("required_missing", count(missing)),
            ("mapped", count(named.len())),
            ("nodes_mapped_twice", count(doubled)),
            ("nodes_absent", count(absent)),
            ("names_shared", count(shared)),
            ("not_joints", count(unbound)),
        ],
    )
}

fn chain_order(rig: &Rig, map: &BoneMap) -> FitCheck {
    let mut checked = 0;
    let mut out_of_order = 0;
    for bone in StandardBone::ALL {
        let Some(node) = map.nodes[bone.index()] else {
            continue;
        };
        let above = std::iter::successors(bone.parent(), |next| next.parent())
            .find_map(|next| map.nodes[next.index()]);
        if let Some(above) = above {
            checked += 1;
            out_of_order += usize::from(!descends(rig, node, above));
        }
        for tip in &map.tips[bone.index()] {
            checked += 1;
            out_of_order += usize::from(!descends(rig, *tip, node));
        }
    }
    check(
        FitCheckId::ChainOrder,
        pass_or_fail(out_of_order == 0),
        &[
            ("links", count(checked)),
            ("out_of_order", count(out_of_order)),
        ],
    )
}

/// The fit's node records of `map` in `rig`.
fn fitted_nodes(
    rig: &Rig,
    map: &BoneMap,
) -> (
    BTreeMap<StandardBone, FittedNode>,
    BTreeMap<StandardBone, Vec<FittedNode>>,
) {
    let fitted = |node: usize| {
        (node < rig.len()).then(|| FittedNode {
            node,
            name: rig.name(node).to_owned(),
        })
    };
    let bones = StandardBone::ALL
        .into_iter()
        .filter_map(|bone| Some((bone, fitted(map.nodes[bone.index()]?)?)))
        .collect();
    let tips = StandardBone::ALL
        .into_iter()
        .map(|bone| {
            let nodes: Vec<FittedNode> = map.tips[bone.index()]
                .iter()
                .filter_map(|tip| fitted(*tip))
                .collect();
            (bone, nodes)
        })
        .filter(|(_, nodes)| !nodes.is_empty())
        .collect();
    (bones, tips)
}

/// What the later checks share: the upright model with its skin repaired, its profile, where
/// its nodes stand, and the sizes everything is a share of.
struct Fitted<'a> {
    model: &'a RiggedModel,
    profile: &'a RigProfile,
    convention: &'a Convention,
    map: &'a BoneMap,
    anatomy: &'a Anatomy,
    /// Metres in one unit of the model's space.
    unit_m: f32,
    height_m: f32,
    /// The skin's height in the model's units.
    bind_height: f32,
}

impl Fitted<'_> {
    fn node(&self, bone: StandardBone) -> Option<usize> {
        self.map.nodes[bone.index()]
    }

    fn place(&self, bone: StandardBone) -> Option<Vec3> {
        self.anatomy.positions.get(self.node(bone)?).copied()
    }

    /// The node `bone` points at: the next mapped bone down its chain, else its first tip.
    fn pointed(&self, bone: StandardBone) -> Option<usize> {
        std::iter::successors(bone.tail(), |next| next.tail())
            .find_map(|next| self.node(next))
            .or_else(|| self.map.tips[bone.index()].first().copied())
    }

    /// `bone`'s length to the next mapped bone down its chain, else to its last tip, in the
    /// model's units.
    fn length(&self, bone: StandardBone) -> Option<f32> {
        let end = std::iter::successors(bone.tail(), |next| next.tail())
            .find_map(|next| self.node(next))
            .or_else(|| self.map.tips[bone.index()].last().copied())?;
        Some((*self.anatomy.positions.get(end)? - self.place(bone)?).length())
    }
}

fn sides(fitted: &Fitted<'_>) -> FitCheck {
    use StandardBone as B;
    let pairs = [
        (B::LeftUpperArm, B::RightUpperArm),
        (B::LeftHand, B::RightHand),
        (B::LeftUpperLeg, B::RightUpperLeg),
        (B::LeftFoot, B::RightFoot),
    ];
    let across: Vec<f32> = pairs
        .into_iter()
        .filter_map(|(left, right)| Some((fitted.place(left)? - fitted.place(right)?).x))
        .collect();
    let wrong = across.iter().filter(|across| **across <= 0.0).count();
    let least = across.iter().copied().fold(f32::INFINITY, f32::min);
    check(
        FitCheckId::Sides,
        pass_or_fail(wrong == 0 && across.len() == pairs.len()),
        &[
            ("pairs", count(across.len())),
            ("on_the_wrong_side", count(wrong)),
            ("least_apart_share", least / fitted.bind_height),
        ],
    )
}

fn symmetry(fitted: &Fitted<'_>) -> FitCheck {
    use StandardBone as B;
    let pairs = [
        (B::LeftShoulder, B::RightShoulder),
        (B::LeftUpperArm, B::RightUpperArm),
        (B::LeftLowerArm, B::RightLowerArm),
        (B::LeftUpperLeg, B::RightUpperLeg),
        (B::LeftLowerLeg, B::RightLowerLeg),
        (B::LeftFoot, B::RightFoot),
    ];
    let unlike: Vec<f32> = pairs
        .into_iter()
        .filter_map(|(left, right)| {
            let (left, right) = (fitted.length(left)?, fitted.length(right)?);
            Some((left - right).abs() / left.max(right).max(1e-9))
        })
        .collect();
    let most = unlike.iter().copied().fold(0.0, f32::max);
    check(
        FitCheckId::Symmetry,
        graded(most, (SYMMETRY_WARN_SHARE, SYMMETRY_FAIL_SHARE)),
        &[("pairs", count(unlike.len())), ("most_unlike_share", most)],
    )
}

/// The mean of both sides' `left` and `right` bone lengths, in metres.
fn mean_length_m(fitted: &Fitted<'_>, left: StandardBone, right: StandardBone) -> f32 {
    let lengths: Vec<f32> = [left, right]
        .into_iter()
        .filter_map(|bone| fitted.length(bone))
        .collect();
    lengths.iter().sum::<f32>() / count(lengths.len()).max(1.0) * fitted.unit_m
}

fn proportions(fitted: &Fitted<'_>, body: &BodyMeasure) -> FitCheck {
    use StandardBone as B;
    let height = fitted.height_m;
    let forearm = mean_length_m(fitted, B::LeftLowerArm, B::RightLowerArm);
    let arm = mean_length_m(fitted, B::LeftUpperArm, B::RightUpperArm) + forearm;
    let leg = mean_length_m(fitted, B::LeftUpperLeg, B::RightUpperLeg)
        + mean_length_m(fitted, B::LeftLowerLeg, B::RightLowerLeg);
    let within = |share: f32, (least, most): (f32, f32)| share >= least && share <= most;
    let usual = within(body.hip_height_m / height, HIP_HEIGHT_SHARES)
        && within(arm / height, ARM_SHARES)
        && within(leg / height, LEG_SHARES)
        && forearm / height >= FOREARM_LEAST_SHARE;
    check(
        FitCheckId::Proportions,
        if usual {
            FitOutcome::Pass
        } else {
            FitOutcome::Warn
        },
        &[
            ("hip_height_share", body.hip_height_m / height),
            ("arm_share", arm / height),
            ("leg_share", leg / height),
            ("forearm_share", forearm / height),
            ("forearm_m", forearm),
            ("shoulder_width_share", body.shoulder_width_m / height),
            ("arm_span_share", body.arm_span_m / height),
        ],
    )
}

/// The body parts whose skin a fit counts, each with the bones that make it up.
const PARTS: [(&str, &[StandardBone]); 14] = {
    use StandardBone as B;
    [
        (
            "torso_vertices",
            &[B::Hips, B::Spine, B::Chest, B::UpperChest],
        ),
        ("head_vertices", &[B::Neck, B::Head]),
        (
            "left_upper_arm_vertices",
            &[B::LeftShoulder, B::LeftUpperArm],
        ),
        ("left_lower_arm_vertices", &[B::LeftLowerArm]),
        ("left_hand_vertices", &[B::LeftHand]),
        (
            "right_upper_arm_vertices",
            &[B::RightShoulder, B::RightUpperArm],
        ),
        ("right_lower_arm_vertices", &[B::RightLowerArm]),
        ("right_hand_vertices", &[B::RightHand]),
        ("left_upper_leg_vertices", &[B::LeftUpperLeg]),
        ("left_lower_leg_vertices", &[B::LeftLowerLeg]),
        ("left_foot_vertices", &[B::LeftFoot, B::LeftToes]),
        ("right_upper_leg_vertices", &[B::RightUpperLeg]),
        ("right_lower_leg_vertices", &[B::RightLowerLeg]),
        ("right_foot_vertices", &[B::RightFoot, B::RightToes]),
    ]
};

/// `owners` (the node that weighs each vertex most) as the standard bone each plays: its
/// node's, else its nearest mapped node's above.
fn owner_bones(
    rig: &Rig,
    profile: &RigProfile,
    owners: &[Option<usize>],
) -> Vec<Option<StandardBone>> {
    owners
        .iter()
        .map(|owner| {
            std::iter::successors(owner.filter(|node| *node < rig.len()), |at| rig.parent(*at))
                .find_map(|at| profile.bone_of(at))
        })
        .collect()
}

fn skin_coverage(
    bones: &[Option<StandardBone>],
    welded_triangles: usize,
    cross_region_vertices: usize,
) -> FitCheck {
    let mut by_bone = [0_usize; BONE_COUNT];
    for bone in bones.iter().flatten() {
        by_bone[bone.index()] += 1;
    }
    let unowned = bones.iter().filter(|bone| bone.is_none()).count();
    let parts = PARTS.map(|(name, bones)| {
        let vertices: usize = bones.iter().map(|bone| by_bone[bone.index()]).sum();
        (name, count(vertices))
    });
    let total = count(bones.len()).max(1.0);
    let least = parts
        .iter()
        .map(|part| part.1)
        .fold(f32::INFINITY, f32::min);
    let outcome = if least <= 0.0 {
        FitOutcome::Fail
    } else if least / total < PART_LEAST_SHARE || unowned > 0 {
        FitOutcome::Warn
    } else {
        FitOutcome::Pass
    };
    let mut numbers = vec![
        ("vertices", count(bones.len())),
        ("unowned_vertices", count(unowned)),
        ("least_part_share", least / total),
        ("welded_triangles_dropped", count(welded_triangles)),
        (
            "cross_region_vertices_repaired",
            count(cross_region_vertices),
        ),
    ];
    numbers.extend(parts);
    check(FitCheckId::SkinCoverage, outcome, &numbers)
}

fn hand(fitted: &Fitted<'_>, side: ArmSide) -> FittedHand {
    let bone = match side {
        ArmSide::Left => StandardBone::LeftHand,
        ArmSide::Right => StandardBone::RightHand,
    };
    let measured = HandMeasure::new(
        fitted.model,
        fitted.profile,
        fitted.convention,
        side,
        fitted.unit_m,
    );
    match measured {
        Ok(measure) => {
            let to_hand = fitted.profile.aligned_rotation(bone).inverse();
            let thumb_way = to_hand.rotate(Vec3::new(0.0, 0.0, 1.0));
            let palm_way = to_hand.rotate(Vec3::new(0.0, -1.0, 0.0));
            FittedHand::Measured {
                measure: HandSummary {
                    length_m: measure.length_m(),
                    walk_length_m: measure.walk_length_m(),
                    finger_thickness_m: measure.finger_thickness_m(),
                    finger_places: measure.finger_places(),
                    thumb_places: measure.thumb_places(),
                    grip_axis: measure.grip_axis().to_array(),
                    palm: measure.palm().to_array(),
                    knuckle_heading: measure.knuckle_heading().to_array(),
                    thumb_side_agrees: measure.grip_axis().dot(thumb_way) > 0.0,
                    palm_side_agrees: measure.palm().dot(palm_way) > 0.0,
                },
            }
        }
        Err(crate::RigError::InvalidHold { cause }) => FittedHand::Unmeasured { cause },
        // The fit's own hand bone is mapped, so nothing else comes back; a hand whose bone
        // does not bind the skin reads as one with no skin.
        Err(_) => FittedHand::Unmeasured {
            cause: crate::HoldCause::NoHandSkin,
        },
    }
}

fn hands(left: &FittedHand, right: &FittedHand) -> FitCheck {
    let summaries: Vec<&HandSummary> = [left, right]
        .into_iter()
        .filter_map(|hand| match hand {
            FittedHand::Measured { measure } => Some(measure),
            FittedHand::Unmeasured { .. } => None,
        })
        .collect();
    let agreeing = summaries
        .iter()
        .filter(|hand| hand.thumb_side_agrees && hand.palm_side_agrees)
        .count();
    let length = |hand: &FittedHand| match hand {
        FittedHand::Measured { measure } => measure.length_m,
        FittedHand::Unmeasured { .. } => 0.0,
    };
    check(
        FitCheckId::Hands,
        if agreeing == 2 {
            FitOutcome::Pass
        } else {
            FitOutcome::Warn
        },
        &[
            ("measured", count(summaries.len())),
            ("sides_agreeing", count(agreeing)),
            ("left_length_m", length(left)),
            ("right_length_m", length(right)),
        ],
    )
}

fn feet(fitted: &Fitted<'_>) -> FitCheck {
    use StandardBone as B;
    let height_of = |bone: B| fitted.place(bone).map(|place| place.y);
    let (Some(hips), Some(left), Some(right)) = (
        height_of(B::Hips),
        height_of(B::LeftFoot),
        height_of(B::RightFoot),
    ) else {
        return check(FitCheckId::Feet, FitOutcome::Fail, &[]);
    };
    let floor = fitted.anatomy.skin_least.y;
    let lowest = [B::LeftFoot, B::LeftToes, B::RightFoot, B::RightToes]
        .into_iter()
        .flat_map(|bone| {
            fitted
                .node(bone)
                .into_iter()
                .chain(fitted.map.tips[bone.index()].iter().copied())
        })
        .filter_map(|node| fitted.anatomy.positions.get(node))
        .map(|place| place.y)
        .fold(f32::INFINITY, f32::min);
    let level = (left - right).abs() / fitted.bind_height;
    let gap = (lowest - floor) / fitted.bind_height;
    let below_hips = left < hips && right < hips;
    check(
        FitCheckId::Feet,
        worst([
            pass_or_fail(below_hips),
            graded(level, FEET_LEVEL_SHARES),
            graded(gap, FLOOR_GAP_SHARES),
        ]),
        &[
            ("below_hips", count(usize::from(below_hips))),
            ("level_difference_share", level),
            ("floor_gap_share", gap),
        ],
    )
}

fn about(axis: Vec3, degrees: f32) -> Quat {
    Quat::from_axis_angle(axis, degrees.to_radians())
}

const X: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const Y: Vec3 = Vec3::new(0.0, 1.0, 0.0);
const Z: Vec3 = Vec3::new(0.0, 0.0, 1.0);

/// A walk's passing frame: the left leg forward, the arms down and swung against the legs.
fn walk_pose() -> StandardPose {
    use StandardBone as B;
    let mut pose = StandardPose::REST;
    pose.set_rotation(B::LeftUpperLeg, about(X, -30.0));
    pose.set_rotation(B::LeftLowerLeg, about(X, 15.0));
    pose.set_rotation(B::RightUpperLeg, about(X, 20.0));
    pose.set_rotation(B::RightLowerLeg, about(X, 10.0));
    pose.set_rotation(B::LeftUpperArm, about(X, 20.0) * about(Z, -75.0));
    pose.set_rotation(B::RightUpperArm, about(X, -20.0) * about(Z, 75.0));
    pose
}

/// An overhead strike at its top: both arms up, elbows bent, the back arched.
fn strike_pose() -> StandardPose {
    use StandardBone as B;
    let mut pose = StandardPose::REST;
    pose.set_rotation(B::Spine, about(X, -8.0));
    pose.set_rotation(B::LeftUpperArm, about(Z, 80.0));
    pose.set_rotation(B::RightUpperArm, about(Z, -80.0));
    pose.set_rotation(B::LeftLowerArm, about(Y, -30.0));
    pose.set_rotation(B::RightLowerArm, about(Y, 30.0));
    pose
}

/// A crouch: the hips dropped, the knees bent, the feet flat, the back leaning in.
fn crouch_pose() -> StandardPose {
    use StandardBone as B;
    let mut pose = StandardPose::REST;
    pose.set_hips_travel(Vec3::new(0.0, -0.4, 0.0));
    pose.set_rotation(B::Spine, about(X, 15.0));
    for (upper, lower, foot) in [
        (B::LeftUpperLeg, B::LeftLowerLeg, B::LeftFoot),
        (B::RightUpperLeg, B::RightLowerLeg, B::RightFoot),
    ] {
        pose.set_rotation(upper, about(X, -70.0));
        pose.set_rotation(lower, about(X, 110.0));
        pose.set_rotation(foot, about(X, -40.0));
    }
    pose
}

/// What one smoke pose showed.
#[derive(Default)]
struct Smoke {
    non_finite: usize,
    drift_share: f32,
    aim_deg: f32,
    stretch_m: f32,
    torn_share: f32,
    misplaced: usize,
}

/// Plays `pose` on the fitted model and measures it against the bind pose `bind_places` (each
/// vertex's bind place); `expects` says whether the limbs are where this pose sends them, from
/// where each bone's node stands.
fn smoke(
    fitted: &Fitted<'_>,
    pose: &StandardPose,
    owners: &[Option<usize>],
    expects: impl Fn(&dyn Fn(StandardBone) -> Option<Vec3>) -> Option<bool>,
) -> Smoke {
    let rig = &fitted.model.rig;
    let (mut locals, mut worlds) = (Vec::new(), Vec::new());
    fitted.profile.pose_locals(rig, pose, &mut locals);
    rig.world_matrices(&locals, &mut worlds);
    let mut seen = Smoke {
        non_finite: worlds
            .iter()
            .filter(|world| world.0.iter().any(|value| !value.is_finite()))
            .count(),
        ..Smoke::default()
    };
    let at = |node: usize| worlds.get(node).map(Mat4::translation);
    let bind = |node: usize| fitted.anatomy.positions.get(node).copied();
    let mut turns = [Quat::IDENTITY; BONE_COUNT];
    for bone in StandardBone::ALL {
        let above = bone
            .parent()
            .map_or(Quat::IDENTITY, |parent| turns[parent.index()]);
        turns[bone.index()] = above * pose.rotation(bone);
        let (Some(node), Some(pointed)) = (fitted.node(bone), fitted.pointed(bone)) else {
            continue;
        };
        let (Some(posed), Some(rest)) = (
            at(pointed).zip(at(node)).map(|(to, from)| to - from),
            bind(pointed).zip(bind(node)).map(|(to, from)| to - from),
        ) else {
            continue;
        };
        let drift = (posed.length() - rest.length()).abs() / rest.length().max(1e-9);
        seen.drift_share = seen.drift_share.max(drift);
        // A collarbone plays its turn from its own bind, not from the standard rest line.
        if matches!(
            bone,
            StandardBone::LeftShoulder | StandardBone::RightShoulder
        ) {
            continue;
        }
        let sent = turns[bone.index()].rotate(bone.rest_direction());
        if let Some(way) = posed.normalized() {
            let off = way.dot(sent).clamp(-1.0, 1.0).acos().to_degrees();
            seen.aim_deg = seen.aim_deg.max(off);
        }
    }
    let places = anatomy::skinned_places(fitted.model, &worlds);
    let torn_m = TORN_LEAST_HEIGHT_SHARE * fitted.height_m;
    let mut torn = 0_usize;
    for ((place, rest), owner) in places.iter().zip(&fitted.anatomy.vertices).zip(owners) {
        let Some((joint, joint_rest)) = owner.and_then(|owner| at(owner).zip(bind(owner))) else {
            continue;
        };
        let stretch =
            ((*place - joint).length() - (*rest - joint_rest).length()).abs() * fitted.unit_m;
        if !stretch.is_finite() {
            seen.non_finite += 1;
            continue;
        }
        seen.stretch_m = seen.stretch_m.max(stretch);
        torn += usize::from(stretch > torn_m);
    }
    seen.torn_share = count(torn) / count(places.len()).max(1.0);
    let place = |bone: StandardBone| fitted.node(bone).and_then(at);
    seen.misplaced = usize::from(expects(&place) != Some(true));
    seen
}

fn motion_smoke(fitted: &Fitted<'_>, owners: &[Option<usize>]) -> FitCheck {
    use StandardBone as B;
    let hip_height = fitted.profile.hip_height_m();
    let bind = |bone: B| fitted.place(bone);
    type Places<'a> = &'a dyn Fn(B) -> Option<Vec3>;
    let rest = |_: Places<'_>| Some(true);
    let walk = |at: Places<'_>| {
        let hands_down = at(B::LeftHand)?.y < at(B::LeftUpperArm)?.y
            && at(B::RightHand)?.y < at(B::RightUpperArm)?.y;
        Some(at(B::LeftFoot)?.z > at(B::RightFoot)?.z && hands_down)
    };
    let strike = |at: Places<'_>| {
        let head = at(B::Head)?.y;
        Some(at(B::LeftHand)?.y > head && at(B::RightHand)?.y > head)
    };
    let crouch = |at: Places<'_>| {
        let dropped = bind(B::Hips)?.y - at(B::Hips)?.y > 0.25 * hip_height;
        let planted = [B::LeftFoot, B::RightFoot].into_iter().all(|foot| {
            at(foot)
                .zip(bind(foot))
                .is_some_and(|(posed, rest)| (posed.y - rest.y).abs() < 0.2 * hip_height)
        });
        Some(dropped && planted)
    };
    let seen = [
        smoke(fitted, &StandardPose::REST, owners, rest),
        smoke(fitted, &walk_pose(), owners, walk),
        smoke(fitted, &strike_pose(), owners, strike),
        smoke(fitted, &crouch_pose(), owners, crouch),
    ];
    let most = |value: fn(&Smoke) -> f32| seen.iter().map(value).fold(0.0, f32::max);
    let non_finite: usize = seen.iter().map(|pose| pose.non_finite).sum();
    let misplaced: usize = seen.iter().map(|pose| pose.misplaced).sum();
    let (drift, aim) = (most(|pose| pose.drift_share), most(|pose| pose.aim_deg));
    let (stretch, torn) = (most(|pose| pose.stretch_m), most(|pose| pose.torn_share));
    let plays = non_finite == 0
        && misplaced == 0
        && drift <= SMOKE_MOST_DRIFT_SHARE
        && aim <= SMOKE_MOST_AIM_DEG
        && torn <= TORN_MOST_SKIN_SHARE;
    check(
        FitCheckId::MotionSmoke,
        pass_or_fail(plays),
        &[
            ("poses", count(seen.len())),
            ("non_finite", count(non_finite)),
            ("poses_misplaced", count(misplaced)),
            ("most_bone_drift_share", drift),
            ("most_off_aim_deg", aim),
            ("most_skin_stretch_m", stretch),
            ("most_torn_skin_share", torn),
        ],
    )
}

/// How far `side`'s upper arm hangs below level in the bind pose, in degrees.
fn arm_drop_deg(fitted: &Fitted<'_>, upper: StandardBone, lower: StandardBone) -> Option<f32> {
    let way = (fitted.place(lower)? - fitted.place(upper)?).normalized()?;
    Some((-way.y).clamp(-1.0, 1.0).asin().to_degrees())
}

fn measures(fitted: &Fitted<'_>, left_hand: FittedHand, right_hand: FittedHand) -> FitMeasures {
    use StandardBone as B;
    let unit_m = fitted.unit_m;
    let drops = [
        arm_drop_deg(fitted, B::LeftUpperArm, B::LeftLowerArm),
        arm_drop_deg(fitted, B::RightUpperArm, B::RightLowerArm),
    ];
    let (rest_pose, arm_drop_deg) = match drops {
        [Some(left), Some(right)] => {
            let mean = (left + right) * 0.5;
            let kind =
                if (left - right).abs() > ARMS_MOST_UNLIKE_DEG || mean < -T_POSE_MOST_DROP_DEG {
                    RestPoseKind::Other
                } else if mean <= T_POSE_MOST_DROP_DEG {
                    RestPoseKind::TPose
                } else if mean <= A_POSE_MOST_DROP_DEG {
                    RestPoseKind::APose
                } else {
                    RestPoseKind::IPose
                };
            (kind, mean)
        }
        _ => (RestPoseKind::Other, 0.0),
    };
    let apart = |left: B, right: B| {
        fitted
            .place(left)
            .zip(fitted.place(right))
            .map_or(0.0, |(left, right)| (left - right).length() * unit_m)
    };
    let bone_lengths_m: BTreeMap<B, f32> = B::ALL
        .into_iter()
        .filter_map(|bone| Some((bone, fitted.length(bone)? * unit_m)))
        .collect();
    let shoulder_width_m = apart(B::LeftUpperArm, B::RightUpperArm);
    let arms: f32 = [
        B::LeftUpperArm,
        B::LeftLowerArm,
        B::LeftHand,
        B::RightUpperArm,
        B::RightLowerArm,
        B::RightHand,
    ]
    .iter()
    .filter_map(|bone| bone_lengths_m.get(bone))
    .sum();
    let rig = &fitted.model.rig;
    let mut worlds = Vec::new();
    rig.world_matrices(&rig.rest, &mut worlds);
    let sockets = WeaponSocket::ALL
        .into_iter()
        .filter_map(|socket| {
            let frame =
                fitted
                    .profile
                    .socket_frame(socket, &worlds, &Mat4::IDENTITY, Quat::IDENTITY)?;
            Some(FittedSocket {
                socket,
                origin_m: (frame.origin * unit_m).to_array(),
                rotation: frame.rotation.to_array(),
            })
        })
        .collect();
    FitMeasures {
        rest_pose,
        arm_drop_deg,
        body: BodyMeasure {
            height_m: fitted.height_m,
            unit_m,
            hip_height_m: fitted.profile.hip_height_m() * unit_m,
            shoulder_width_m,
            hip_width_m: apart(B::LeftUpperLeg, B::RightUpperLeg),
            arm_span_m: shoulder_width_m + arms,
            bone_lengths_m,
        },
        sockets,
        left_hand,
        right_hand,
    }
}

/// Every number of `measures` is finite, so the fit writes and reads back as JSON.
fn is_finite(measures: &FitMeasures) -> bool {
    let body = &measures.body;
    let hand = |hand: &FittedHand| match hand {
        FittedHand::Measured { measure } => [
            measure.length_m,
            measure.walk_length_m,
            measure.finger_thickness_m,
        ]
        .into_iter()
        .chain(measure.grip_axis)
        .chain(measure.palm)
        .chain(measure.knuckle_heading)
        .all(f32::is_finite),
        FittedHand::Unmeasured { .. } => true,
    };
    [
        measures.arm_drop_deg,
        body.unit_m,
        body.hip_height_m,
        body.shoulder_width_m,
        body.hip_width_m,
        body.arm_span_m,
    ]
    .into_iter()
    .chain(body.bone_lengths_m.values().copied())
    .chain(
        measures
            .sockets
            .iter()
            .flat_map(|socket| socket.origin_m.into_iter().chain(socket.rotation)),
    )
    .all(f32::is_finite)
        && hand(&measures.left_hand)
        && hand(&measures.right_hand)
}

/// The name the copy of a model under trial gives node `node`: its index, which no two share.
fn index_name(node: usize) -> String {
    format!("node {node}")
}

/// `map` as a convention of a rig whose nodes are named by [`index_name`]; none when a
/// required bone has no node.
fn indexed_convention(map: &BoneMap) -> Option<Convention> {
    if !map.is_complete() {
        return None;
    }
    let bones = StandardBone::ALL
        .into_iter()
        .filter_map(|bone| Some((bone, vec![index_name(map.nodes[bone.index()]?)])))
        .collect();
    let tips = StandardBone::ALL
        .into_iter()
        .map(|bone| (bone, &map.tips[bone.index()]))
        .filter(|(_, tips)| !tips.is_empty())
        .map(|(bone, tips)| (bone, tips.iter().copied().map(index_name).collect()))
        .collect();
    Some(Convention::from_node_names(bones, tips))
}

/// Judges `candidate` as a bone map of `model`, meant to stand `height_m` (see the module).
/// `anatomy` and `counts` are `model`'s and its file's.
pub(crate) fn evaluate(
    model: &RiggedModel,
    anatomy: &Anatomy,
    counts: SkinCounts,
    height_m: f32,
    candidate: Candidate,
) -> RigFit {
    use StandardBone as B;
    let Candidate {
        source,
        map,
        up,
        facing,
    } = candidate;
    let (bones, tips) = fitted_nodes(&model.rig, &map);
    let mut fit = RigFit {
        format: RIG_FIT_FORMAT.to_owned(),
        source,
        bones,
        tips,
        up: None,
        facing: None,
        measures: None,
        report: FitReport::default(),
    };
    let mut checks = Vec::new();
    for check in [
        one_skeleton(model, anatomy, counts),
        bones_mapped(&model.rig, anatomy, &map),
        chain_order(&model.rig, &map),
    ] {
        let failed = check.outcome == FitOutcome::Fail;
        checks.push(check);
        if failed {
            fit.report.checks = checks;
            return fit;
        }
    }
    let node = |bone: B| map.nodes[bone.index()];
    let told = match (
        node(B::Hips),
        node(B::Head),
        node(B::LeftFoot),
        node(B::RightFoot),
    ) {
        (Some(hips), Some(head), Some(left), Some(right)) => {
            anatomy.body_axes(hips, head, [left, right])
        }
        _ => (None, None),
    };
    let (up, facing) = (up.or(told.0), facing.or(told.1));
    let turn = up
        .zip(facing)
        .and_then(|(up, facing)| anatomy::upright_turn(up, facing));
    (fit.up, fit.facing) = (up, facing);
    let (Some(turn), Some(convention)) = (turn, indexed_convention(&map)) else {
        checks.push(check(
            FitCheckId::Axes,
            FitOutcome::Fail,
            &[
                ("up_told", count(usize::from(up.is_some()))),
                ("facing_told", count(usize::from(facing.is_some()))),
            ],
        ));
        fit.report.checks = checks;
        return fit;
    };
    let is_upright = fit.is_upright();
    checks.push(check(
        FitCheckId::Axes,
        if is_upright {
            FitOutcome::Pass
        } else {
            FitOutcome::Warn
        },
        &[
            ("up_told", 1.0),
            ("facing_told", 1.0),
            ("upright", count(usize::from(is_upright))),
        ],
    ));
    // The copy under trial has every node named by its index, as `indexed_convention` names
    // them: the profile and the hand measure find nodes by name, and the file's own names may
    // be shared.
    let mut upright = model.clone();
    upright.rig.names = (0..upright.rig.len()).map(index_name).collect();
    if !is_upright {
        anatomy::turn_model(&mut upright, turn);
    }
    let Ok(profile) = RigProfile::new(&upright.rig, &convention) else {
        // The bones were mapped by index; their names not finding them is the map's fault.
        if let Some(mapped) = checks
            .iter_mut()
            .find(|check| check.id == FitCheckId::BonesMapped)
        {
            mapped.outcome = FitOutcome::Fail;
        }
        fit.report.checks = checks;
        return fit;
    };
    let repair = upright.repair_skin(&profile);
    let stood = Anatomy::of(&upright);
    let bind_height = (stood.skin_most.y - stood.skin_least.y).max(1e-9);
    let fitted = Fitted {
        model: &upright,
        profile: &profile,
        convention: &convention,
        map: &map,
        anatomy: &stood,
        unit_m: height_m / bind_height,
        height_m,
        bind_height,
    };
    let left_hand = hand(&fitted, ArmSide::Left);
    let right_hand = hand(&fitted, ArmSide::Right);
    let hands_check = hands(&left_hand, &right_hand);
    let measures = measures(&fitted, left_hand, right_hand);
    let owner_bones = owner_bones(&upright.rig, &profile, &stood.owners);
    checks.extend([
        sides(&fitted),
        symmetry(&fitted),
        proportions(&fitted, &measures.body),
        skin_coverage(
            &owner_bones,
            repair.welded_triangles,
            repair.cross_region_vertices,
        ),
        hands_check,
        feet(&fitted),
        motion_smoke(&fitted, &stood.owners),
    ]);
    if is_finite(&measures) {
        fit.measures = Some(measures);
    }
    fit.report.checks = checks;
    fit
}
