//! The bone map read from a skeleton's structure alone: no node's name is looked at.
//!
//! The hips are the highest joint with a mirrored pair of limbs (the legs) and another way down
//! that reaches a second such pair (the arms, on the chest). The joints from the hips to the
//! chest are the spine; the chest's most upward other way is the neck and head. A limb is the
//! longest way down from its first joint, without a last joint that carries no skin (a tip
//! marker): three joints are an upper and lower limb and a hand or foot, four add a shoulder
//! before the arm or toes after the leg. A hand with three or more ways down has fingers and
//! ends the arm; its tips are its longest finger's knuckle and end. A limb of any other length
//! is not guessed at, and the map is left without it. Left and right are told in space, from the
//! figure's up and the way its feet point.
use crate::rig::Rig;
use crate::skeleton::StandardBone;

use super::BoneMap;
use super::anatomy::Anatomy;

/// Fewest joints in a limb: upper, lower, end.
const LIMB_LEAST_JOINTS: usize = 3;
/// Fewest ways down from a hand that are fingers.
const FINGERS_LEAST: usize = 3;
/// How unlike two limbs of a pair may be: their lengths' difference, plus the difference of
/// their first joints' distances from the joint they hang on, each as a share of the longer
/// limb. (A share of the longer distance instead parted the ogre's arms: its shoulders stand
/// 0.12 and 0.16 from its chest, on arms 1.2 and 1.3 long.)
const MIRROR_MOST_DIFFERENCE: f32 = 0.2;
/// A last joint is a tip marker when it owns less skin than this share of the joint above it.
const TIP_MOST_SKIN_SHARE: f32 = 0.05;

/// A limb's joints: the shoulder or toes when it has them, and the tips past its end.
struct Limb {
    /// The shoulder of an arm, else `None`.
    before: Option<usize>,
    upper: usize,
    lower: usize,
    end: usize,
    /// The toes of a leg, else `None`.
    after: Option<usize>,
    tips: Vec<usize>,
}

/// Whether `last`, the last joint of a way down, is a marker past the joint `above` it rather
/// than a part of the body: it carries no skin to speak of.
fn is_tip(anatomy: &Anatomy, last: usize, above: usize) -> bool {
    anatomy.children[last].is_empty()
        && (anatomy.owned[last] as f32) <= TIP_MOST_SKIN_SHARE * anatomy.owned[above] as f32
}

/// `chain` without its tip marker, and that marker.
fn without_tip(anatomy: &Anatomy, chain: &[usize]) -> (Vec<usize>, Vec<usize>) {
    match chain {
        [body @ .., above, last] if is_tip(anatomy, *last, *above) => {
            let mut kept = body.to_vec();
            kept.push(*above);
            (kept, vec![*last])
        }
        _ => (chain.to_vec(), Vec::new()),
    }
}

/// The limb starting at `first`: the joints down its longest way without a tip marker, and
/// their length from `first` to the last.
fn limb_joints(anatomy: &Anatomy, first: usize) -> (usize, f32) {
    let (joints, _) = without_tip(anatomy, &anatomy.main_chain(first));
    let length = joints
        .windows(2)
        .map(|pair| (anatomy.positions[pair[1]] - anatomy.positions[pair[0]]).length())
        .sum();
    (joints.len(), length)
}

/// How unlike the limbs hanging from `node` at `a` and `b` are (0 is a mirrored pair); `None`
/// when either is too short to be a limb. A tip marker one of them has and the other lacks
/// does not tell them apart.
fn difference(anatomy: &Anatomy, node: usize, a: usize, b: usize) -> Option<f32> {
    let ((a_joints, a_length), (b_joints, b_length)) =
        (limb_joints(anatomy, a), limb_joints(anatomy, b));
    if a_joints < LIMB_LEAST_JOINTS || b_joints < LIMB_LEAST_JOINTS {
        return None;
    }
    let longer = a_length.max(b_length).max(1e-9);
    let offset = |child: usize| (anatomy.positions[child] - anatomy.positions[node]).length();
    Some(
        ((a_length - b_length).abs() + (offset(a) - offset(b)).abs()) / longer
            + 0.1 * a_joints.abs_diff(b_joints) as f32,
    )
}

/// The two children of `node` that are most nearly a mirrored pair of limbs.
fn limb_pair(anatomy: &Anatomy, node: usize) -> Option<(usize, usize)> {
    let children = &anatomy.children[node];
    let mut best: Option<(f32, usize, usize)> = None;
    for (index, &a) in children.iter().enumerate() {
        for &b in children.iter().skip(index + 1) {
            let Some(unlike) = difference(anatomy, node, a, b) else {
                continue;
            };
            if unlike <= MIRROR_MOST_DIFFERENCE && best.is_none_or(|(held, ..)| unlike < held) {
                best = Some((unlike, a, b));
            }
        }
    }
    best.map(|(_, a, b)| (a, b))
}

/// The arm starting at `first`.
fn arm(anatomy: &Anatomy, first: usize) -> Option<Limb> {
    let chain = anatomy.main_chain(first);
    let fingered = chain
        .iter()
        .position(|joint| anatomy.children[*joint].len() >= FINGERS_LEAST);
    let (joints, tips) = match fingered {
        Some(hand) => {
            let finger = anatomy.main_chain(anatomy.longest_child(*chain.get(hand)?)?);
            let mut tips = vec![*finger.first()?];
            tips.extend(finger.last().filter(|_| finger.len() > 1));
            (chain.get(..=hand)?.to_vec(), tips)
        }
        None => without_tip(anatomy, &chain),
    };
    let (before, upper, lower, end) = match joints[..] {
        [upper, lower, end] => (None, upper, lower, end),
        [shoulder, upper, lower, end] => (Some(shoulder), upper, lower, end),
        _ => return None,
    };
    Some(Limb {
        before,
        upper,
        lower,
        end,
        after: None,
        tips,
    })
}

/// The leg starting at `first`.
fn leg(anatomy: &Anatomy, first: usize) -> Option<Limb> {
    let (joints, tips) = without_tip(anatomy, &anatomy.main_chain(first));
    let (upper, lower, end, after) = match joints[..] {
        [upper, lower, end] => (upper, lower, end, None),
        [upper, lower, end, toes] => (upper, lower, end, Some(toes)),
        _ => return None,
    };
    Some(Limb {
        before: None,
        upper,
        lower,
        end,
        after,
        tips,
    })
}

/// The joints from `first` up the body: at each, the child that climbs most along the line from
/// `hips` to `chest`.
fn upward_chain(anatomy: &Anatomy, first: usize, hips: usize, chest: usize) -> Vec<usize> {
    let up = anatomy.positions[chest] - anatomy.positions[hips];
    let climb = |from: usize, to: usize| (anatomy.positions[to] - anatomy.positions[from]).dot(up);
    std::iter::successors(Some(first), |at| {
        anatomy.children[*at]
            .iter()
            .copied()
            .max_by(|a, b| climb(*at, *a).total_cmp(&climb(*at, *b)))
    })
    .collect()
}

/// The hips, the spine's joints from the first above the hips to the chest the arms hang on,
/// and both limb pairs.
struct Trunk {
    hips: usize,
    spine: Vec<usize>,
    legs: (usize, usize),
    arms: (usize, usize),
}

fn trunk(rig: &Rig, anatomy: &Anatomy) -> Option<Trunk> {
    rig.order()
        .iter()
        .copied()
        .filter(|node| anatomy.is_joint[*node])
        .find_map(|hips| {
            let legs = limb_pair(anatomy, hips)?;
            anatomy.children[hips]
                .iter()
                .copied()
                .filter(|child| *child != legs.0 && *child != legs.1)
                .find_map(|first| {
                    let mut spine = Vec::new();
                    let mut at = Some(first);
                    while let Some(joint) = at {
                        spine.push(joint);
                        if let Some(arms) = limb_pair(anatomy, joint) {
                            return Some(Trunk {
                                hips,
                                spine,
                                legs,
                                arms,
                            });
                        }
                        at = anatomy.longest_child(joint);
                    }
                    None
                })
        })
}

/// The bone map `rig`'s structure gives (see the module); `None` when it has no hips with legs
/// below and arms above. A limb or head that cannot be read is left out of the map.
pub(crate) fn infer_bone_map(rig: &Rig, anatomy: &Anatomy) -> Option<BoneMap> {
    use StandardBone as B;
    let trunk = trunk(rig, anatomy)?;
    let mut map = BoneMap::default();
    let mut set = |bone: B, node: usize| map.nodes[bone.index()] = Some(node);
    set(B::Hips, trunk.hips);
    let chest = *trunk.spine.last()?;
    match trunk.spine[..] {
        [spine] => set(B::Spine, spine),
        [spine, chest] => {
            set(B::Spine, spine);
            set(B::Chest, chest);
        }
        [spine, .., upper] => {
            set(B::Spine, spine);
            set(B::Chest, *trunk.spine.get(trunk.spine.len() / 2)?);
            set(B::UpperChest, upper);
        }
        [] => return None,
    }
    let neck = anatomy.children[chest]
        .iter()
        .copied()
        .filter(|child| *child != trunk.arms.0 && *child != trunk.arms.1)
        .map(|child| upward_chain(anatomy, child, trunk.hips, chest))
        .max_by(|a, b| {
            let top = |chain: &Vec<usize>| {
                let up = anatomy.positions[chest] - anatomy.positions[trunk.hips];
                chain
                    .iter()
                    .map(|joint| (anatomy.positions[*joint] - anatomy.positions[chest]).dot(up))
                    .fold(f32::NEG_INFINITY, f32::max)
            };
            top(a).total_cmp(&top(b))
        });
    let mut head = None;
    let mut head_tips = Vec::new();
    if let Some(chain) = neck {
        let (joints, tips) = without_tip(anatomy, &chain);
        head = joints.last().copied();
        head_tips = tips;
        if let [neck, _, ..] = joints[..] {
            set(B::Neck, neck);
        }
    }
    if let Some(head) = head {
        set(B::Head, head);
    }
    let legs = [leg(anatomy, trunk.legs.0), leg(anatomy, trunk.legs.1)];
    let arms = [arm(anatomy, trunk.arms.0), arm(anatomy, trunk.arms.1)];
    // The figure's left is its up crossed with the way it faces; without both, the pairs keep
    // the order the file lists them in and the axes check fails.
    let left = match (&legs, head) {
        ([Some(a), Some(b)], Some(head)) => {
            match anatomy.body_axes(trunk.hips, head, [a.end, b.end]) {
                (Some(up), Some(facing)) => Some(up.unit().cross(facing.unit())),
                _ => None,
            }
        }
        _ => None,
    };
    let first_is_left = |pair: (usize, usize)| {
        left.is_none_or(|left| {
            (anatomy.positions[pair.0] - anatomy.positions[pair.1]).dot(left) > 0.0
        })
    };
    let sided = |limbs: [Option<Limb>; 2], pair: (usize, usize)| {
        let [first, second] = limbs;
        if first_is_left(pair) {
            [first, second]
        } else {
            [second, first]
        }
    };
    let arm_bones = [
        [
            B::LeftShoulder,
            B::LeftUpperArm,
            B::LeftLowerArm,
            B::LeftHand,
        ],
        [
            B::RightShoulder,
            B::RightUpperArm,
            B::RightLowerArm,
            B::RightHand,
        ],
    ];
    let leg_bones = [
        [B::LeftUpperLeg, B::LeftLowerLeg, B::LeftFoot, B::LeftToes],
        [
            B::RightUpperLeg,
            B::RightLowerLeg,
            B::RightFoot,
            B::RightToes,
        ],
    ];
    let mut tips: Vec<(B, Vec<usize>)> = vec![(B::Head, head_tips)];
    for (limb, [shoulder, upper, lower, hand]) in sided(arms, trunk.arms).into_iter().zip(arm_bones)
    {
        let Some(limb) = limb else {
            continue;
        };
        if let Some(node) = limb.before {
            set(shoulder, node);
        }
        set(upper, limb.upper);
        set(lower, limb.lower);
        set(hand, limb.end);
        tips.push((hand, limb.tips));
    }
    for (limb, [upper, lower, foot, toes]) in sided(legs, trunk.legs).into_iter().zip(leg_bones) {
        let Some(limb) = limb else {
            continue;
        };
        set(upper, limb.upper);
        set(lower, limb.lower);
        set(foot, limb.end);
        if let Some(node) = limb.after {
            set(toes, node);
        }
        tips.push((if limb.after.is_some() { toes } else { foot }, limb.tips));
    }
    for (bone, nodes) in tips {
        map.tips[bone.index()] = nodes;
    }
    Some(map)
}
