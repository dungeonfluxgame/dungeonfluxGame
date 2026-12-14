//! Anatomical skin-weight repair: the hand-skinning rules an artist applies to an auto-rigged
//! humanoid, as a deterministic pass run on every rig when it loads
//! ([`RiggedModel::repair_skin`]).
//!
//! Auto-riggers weight by distance, so in an I-pose a hand resting on the thigh takes thigh
//! weight, the inner thighs and a robe between the legs take both legs, and a hip takes a hand:
//! when the limbs move apart the mesh stretches between them. Each vertex belongs to the body
//! region of the joint that weighs it most (its owner); influences from a region it can never
//! bend with are moved onto that owner:
//!
//! - a limb's vertex (arm or leg) keeps only its own limb and the torso where the limb joins it
//!   (an upper arm or shoulder the chest and neck; a thigh the hips and spine); a
//!   forearm, hand, shin, foot or toe keeps only its own limb;
//! - a torso vertex keeps the torso and the neck; the chest also the shoulders and upper arms,
//!   the hips and waist also the thighs (the crotch and a robe's skirt bend with both legs);
//!   never a forearm, hand, shin or foot;
//! - a head or neck vertex keeps the head, neck, chest and shoulders, never an arm or leg.
//!
//! The other leg's weight on a thigh goes to the hips (the inner thigh and a robe between the
//! legs then bend with the pelvis instead of tearing along a seam); every other dropped
//! influence is shared by the influences the vertex keeps, in proportion, so neighbouring
//! vertices near a tie between two owners stay alike. A vertex the hips come to own is checked
//! again as the hips'.
//!
//! Then each vertex's weights are cleared of slivers under [`LEAST_WEIGHT`] and normalised to
//! sum to 1. Joints not in the standard set (a hand or toe tip, a head-front marker) count as
//! their nearest standard ancestor.
//!
//! Last, the welds go: an I-pose generator fuses a hanging hand, forearm or sleeve to the thigh
//! or hip it touches, and those triangles join two body parts that never move together. Once
//! the arm lifts (a swing, a fall) they stretch into a fan of spikes (a cloak "fin"). A triangle
//! with a corner owned by an arm and another owned by a leg or the hips is dropped, and so is one
//! joining the two shins (a robe's hem fused between the legs, torn into a fan by a stride); the
//! surfaces it joined touched, so little that showed is lost.
use crate::math::Vec3;
use crate::profile::RigProfile;
use crate::rig::{Rig, RiggedModel};
use crate::skeleton::StandardBone;

/// Below this, a vertex's influence is noise from the auto-rigger and is folded into its owner.
pub const LEAST_WEIGHT: f32 = 0.01;

/// The body region a standard bone belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Region {
    Torso,
    Head,
    LeftArm,
    RightArm,
    LeftLeg,
    RightLeg,
}

/// Where along its region a bone lies: the joint with the torso (shoulder, upper arm, thigh)
/// or further out (forearm, hand, shin, foot, toes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Root,
    Outer,
}

fn region(bone: StandardBone) -> (Region, Reach) {
    use StandardBone as B;
    match bone {
        B::Hips | B::Spine | B::Chest | B::UpperChest => (Region::Torso, Reach::Root),
        B::Neck | B::Head => (Region::Head, Reach::Root),
        B::LeftShoulder | B::LeftUpperArm => (Region::LeftArm, Reach::Root),
        B::LeftLowerArm | B::LeftHand => (Region::LeftArm, Reach::Outer),
        B::RightShoulder | B::RightUpperArm => (Region::RightArm, Reach::Root),
        B::RightLowerArm | B::RightHand => (Region::RightArm, Reach::Outer),
        B::LeftUpperLeg => (Region::LeftLeg, Reach::Root),
        B::LeftLowerLeg | B::LeftFoot | B::LeftToes => (Region::LeftLeg, Reach::Outer),
        B::RightUpperLeg => (Region::RightLeg, Reach::Root),
        B::RightLowerLeg | B::RightFoot | B::RightToes => (Region::RightLeg, Reach::Outer),
    }
}

/// Whether a vertex owned by `owner` may bend with `other` (see the module).
pub(crate) fn may_share(owner: StandardBone, other: StandardBone) -> bool {
    let (owner_region, owner_reach) = region(owner);
    let (other_region, other_reach) = region(other);
    if owner_region == other_region {
        return true;
    }
    match owner_region {
        Region::LeftArm | Region::RightArm => {
            owner_reach == Reach::Root
                && matches!(
                    other,
                    StandardBone::Chest | StandardBone::UpperChest | StandardBone::Neck
                )
        }
        Region::LeftLeg | Region::RightLeg => {
            owner_reach == Reach::Root && matches!(other, StandardBone::Hips | StandardBone::Spine)
        }
        // The chest bends with the shoulders and upper arms, the hips and waist with the
        // thighs; never the waist with an arm (a hand rested on the hip) or the chest with a leg.
        Region::Torso => match other_region {
            Region::LeftArm | Region::RightArm => {
                other_reach == Reach::Root
                    && matches!(owner, StandardBone::Chest | StandardBone::UpperChest)
            }
            Region::LeftLeg | Region::RightLeg => {
                other_reach == Reach::Root
                    && matches!(owner, StandardBone::Hips | StandardBone::Spine)
            }
            Region::Head => matches!(other, StandardBone::Neck),
            Region::Torso => true,
        },
        Region::Head => {
            matches!(
                other,
                StandardBone::Chest
                    | StandardBone::UpperChest
                    | StandardBone::LeftShoulder
                    | StandardBone::RightShoulder
            )
        }
    }
}

/// What [`RiggedModel::repair_skin`] changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SkinRepair {
    /// Vertices that lost an influence from a region they cannot bend with.
    pub cross_region_vertices: usize,
    /// Vertices whose weights did not sum to 1 (or held slivers) and were normalised.
    pub normalised_vertices: usize,
    /// Skirt and crotch vertices whose thigh weight was shared between both thighs.
    pub skirt_vertices: usize,
    /// Triangles welding parts that never touch in life (see [`is_weld`]), dropped.
    pub welded_triangles: usize,
}

/// Whether a triangle whose corners are owned by `bones` welds an arm to a leg, the hips, the
/// waist or the other arm, a shin to the torso or one shin to the other (a robe's hem fused to
/// its skirt or between the legs, a collar bridging the shoulders past the chest).
fn is_weld(bones: [Option<StandardBone>; 3]) -> bool {
    let arm = |bone: Option<StandardBone>| {
        bone.is_some_and(|bone| matches!(region(bone).0, Region::LeftArm | Region::RightArm))
    };
    let lower = |bone: Option<StandardBone>| {
        bone.is_some_and(|bone| {
            bone == StandardBone::Hips
                || matches!(region(bone).0, Region::LeftLeg | Region::RightLeg)
        })
    };
    let waist = |bone: Option<StandardBone>| bone == Some(StandardBone::Spine);
    if bones.into_iter().any(arm) && bones.into_iter().any(waist) {
        return true;
    }
    let shin = |bone: Option<StandardBone>, side: Region| {
        bone.is_some_and(|bone| region(bone) == (side, Reach::Outer))
    };
    let shins = bones.into_iter().any(|bone| shin(bone, Region::LeftLeg))
        && bones.into_iter().any(|bone| shin(bone, Region::RightLeg));
    let torso =
        |bone: Option<StandardBone>| bone.is_some_and(|bone| region(bone).0 == Region::Torso);
    let any_shin = bones
        .into_iter()
        .any(|bone| shin(bone, Region::LeftLeg) || shin(bone, Region::RightLeg));
    if any_shin && bones.into_iter().any(torso) {
        return true;
    }
    let side =
        |bone: Option<StandardBone>, side: Region| bone.is_some_and(|bone| region(bone).0 == side);
    let arms = bones.into_iter().any(|bone| side(bone, Region::LeftArm))
        && bones.into_iter().any(|bone| side(bone, Region::RightArm));
    (bones.into_iter().any(arm) && bones.into_iter().any(lower)) || shins || arms
}

/// The standard bone each skin joint plays: its node's, else its nearest mapped ancestor's.
fn joint_bones(rig: &Rig, joints: &[usize], profile: &RigProfile) -> Vec<Option<StandardBone>> {
    joints
        .iter()
        .map(|&node| {
            std::iter::successors(Some(node), |&next| rig.parent(next))
                .find_map(|next| profile.bone_of(next))
        })
        .collect()
}

/// Whether an influence a vertex owned by `owner` cannot keep from `other` goes to the hips:
/// the other leg on a thigh (the inner thigh and a robe between the legs bend with the pelvis
/// rather than tear along a seam). Every other one is shared by what the vertex keeps.
fn goes_to_hips(owner: StandardBone, other: StandardBone) -> bool {
    let legs = [Region::LeftLeg, Region::RightLeg];
    legs.contains(&region(owner).0)
        && legs.contains(&region(other).0)
        && may_share(owner, StandardBone::Hips)
}

/// How much more than each side's share the torso keeps in the skirt rule, so it owns the vertex
/// outright rather than by a tie.
const TIE_MARGIN: f32 = 1e-3;

/// The most shin and foot weight a skirt vertex may carry and still be blended (a robe's hem
/// brushing the knees); its thigh takes it. A heavier share is a trouser leg, left alone.
const HEM_FOLD: f32 = 0.1;

/// The least torso weight a vertex holds for the skirt rule to blend it: a robe's skirt or a
/// crotch follows the pelvis by a quarter or more. A thigh's own crease vertex holding only the
/// other leg's sliver (moved to the hips) is left its thigh's, as its neighbours are, instead of
/// being handed half to the pelvis, which tore the groin into a spike on a hip flexed past 100
/// degrees.
const SKIRT_LEAST_TORSO: f32 = 0.25;

/// The slot holding `slot` among a vertex's four, or a free one given it.
fn place(slots: &mut [u16; 4], weights: &[f32; 4], slot: u16) -> Option<usize> {
    if let Some(index) = slots.iter().position(|&next| next == slot) {
        return Some(index);
    }
    let free = (0..4).find(|&index| weights[index] <= 0.0)?;
    slots[free] = slot;
    Some(free)
}

/// Passes over one vertex before its owner settles (a hips redirect can make the hips its owner
/// once, which is then checked as the hips').
const REGION_PASSES: usize = 3;

impl RiggedModel {
    /// The skirt rule: a vertex that follows only the torso (by at least [`SKIRT_LEAST_TORSO`])
    /// and one or both thighs, between the thigh joints (a robe's front and back, a crotch),
    /// shares the thighs' weight between both by how far it sits toward each (half each on the
    /// midline, all to one at its joint, a
    /// share under [`LEAST_WEIGHT`] folded to the other), so a stride pulls it to the legs'
    /// average instead of tearing it between them. The torso's heaviest bone keeps at least
    /// each side's share (taking the excess), so it still owns the vertex. Returns how many
    /// vertices changed; a second run changes nothing.
    fn blend_skirt(&mut self, profile: &RigProfile, bones: &[Option<StandardBone>]) -> usize {
        let joint_at = |bone: StandardBone| -> Option<(u16, Vec3)> {
            let node = profile.node(bone)?;
            let index = self.skin.joints.iter().position(|&joint| joint == node)?;
            let bind = self.skin.inverse_binds.get(index)?.inverse_affine()?;
            Some((u16::try_from(index).ok()?, bind.translation()))
        };
        let pairs: Vec<((u16, Vec3), (u16, Vec3))> =
            [(StandardBone::LeftUpperLeg, StandardBone::RightUpperLeg)]
                .into_iter()
                .filter_map(|(left, right)| Some((joint_at(left)?, joint_at(right)?)))
                .collect();
        let region_at = |slot: u16| {
            bones
                .get(usize::from(slot))
                .copied()
                .flatten()
                .map(|bone| region(bone).0)
        };
        let is_torso = |slot: u16| region_at(slot) == Some(Region::Torso);
        let mut changed = 0;
        for ((position, slots), weights) in self
            .mesh
            .positions
            .iter()
            .zip(self.mesh.joints.iter_mut())
            .zip(self.mesh.weights.iter_mut())
        {
            for &((left, left_at), (right, right_at)) in &pairs {
                let across = left_at - right_at;
                let Some(side) = across.normalized() else {
                    continue;
                };
                let toward_left = (Vec3::from_array(*position) - (left_at + right_at) * 0.5)
                    .dot(side)
                    / (across.length() * 0.5);
                if toward_left.abs() >= 1.0 {
                    continue;
                }
                let Some(torso_index) = (0..4)
                    .filter(|&index| weights[index] > 0.0 && is_torso(slots[index]))
                    .max_by(|&a, &b| weights[a].total_cmp(&weights[b]))
                else {
                    continue;
                };
                if weights[torso_index] < SKIRT_LEAST_TORSO {
                    continue;
                }
                // Only a vertex following the torso, this pair and at most a light hem of
                // their own shins, which is folded into its thigh.
                let mut hem = [0.0_f32; 2];
                let mut foreign = false;
                for index in (0..4).filter(|&index| weights[index] > 0.0) {
                    let slot = slots[index];
                    if is_torso(slot) || slot == left || slot == right {
                        continue;
                    }
                    match region_at(slot) {
                        Some(Region::LeftLeg) => hem[0] += weights[index],
                        Some(Region::RightLeg) => hem[1] += weights[index],
                        _ => foreign = true,
                    }
                }
                if foreign || hem[0] + hem[1] > HEM_FOLD {
                    continue;
                }
                if hem[0] + hem[1] > 0.0 {
                    let Some(left_index) = place(slots, weights, left) else {
                        continue;
                    };
                    let Some(right_index) = place(slots, weights, right) else {
                        continue;
                    };
                    for index in 0..4 {
                        let slot = slots[index];
                        if index != left_index && index != right_index && !is_torso(slot) {
                            weights[index] = 0.0;
                        }
                    }
                    weights[left_index] += hem[0];
                    weights[right_index] += hem[1];
                    changed += 1;
                }
                let held = |slot: u16| slots.iter().position(|&next| next == slot);
                let weight_at = |index: Option<usize>| index.map_or(0.0, |index| weights[index]);
                let pair = weight_at(held(left)) + weight_at(held(right));
                if pair <= 0.0 {
                    continue;
                }
                let share = 0.5 + 0.5 * toward_left;
                let wider = share.max(1.0 - share);
                // What the pair may keep so the torso's heaviest bone still owns the vertex.
                let kept = pair.min((weights[torso_index] + pair) / (1.0 + wider) - TIE_MARGIN);
                let (to_left, to_right) = match (kept * share, kept * (1.0 - share)) {
                    (_, to_right) if to_right < LEAST_WEIGHT => (kept, 0.0),
                    (to_left, _) if to_left < LEAST_WEIGHT => (0.0, kept),
                    split => split,
                };
                let Some(left_index) = place(slots, weights, left) else {
                    continue;
                };
                let Some(right_index) = place(slots, weights, right) else {
                    continue;
                };
                if (weights[left_index] - to_left).abs() < 1e-4
                    && (weights[right_index] - to_right).abs() < 1e-4
                {
                    continue;
                }
                weights[torso_index] += pair - kept;
                weights[left_index] = to_left;
                weights[right_index] = to_right;
                changed += 1;
            }
        }
        changed
    }

    /// Repairs the mesh's skin weights anatomically (see the module), in place, for the rig
    /// profiled by `profile`; deterministic, and a second run changes nothing.
    pub fn repair_skin(&mut self, profile: &RigProfile) -> SkinRepair {
        let bones = joint_bones(&self.rig, &self.skin.joints, profile);
        let slot_of = |bone: StandardBone| {
            let node = profile.node(bone)?;
            let index = self.skin.joints.iter().position(|&joint| joint == node)?;
            u16::try_from(index).ok()
        };
        let hips_slot = slot_of(StandardBone::Hips);
        let mut report = SkinRepair::default();
        for (slots, weights) in self
            .mesh
            .joints
            .iter_mut()
            .zip(self.mesh.weights.iter_mut())
        {
            let bone_at = |slot: u16| bones.get(usize::from(slot)).copied().flatten();
            let owner_of =
                |weights: &[f32; 4]| (0..4).max_by(|&a, &b| weights[a].total_cmp(&weights[b]));
            let mut crossed = false;
            for _ in 0..REGION_PASSES {
                let Some(owner_index) = owner_of(weights) else {
                    break;
                };
                let Some(owner) = bone_at(slots[owner_index]) else {
                    break;
                };
                let mut moved = false;
                let mut dropped = 0.0;
                for index in 0..4 {
                    if index == owner_index || weights[index] <= 0.0 {
                        continue;
                    }
                    let Some(other) = bone_at(slots[index]) else {
                        continue;
                    };
                    if may_share(owner, other) {
                        continue;
                    }
                    moved = true;
                    let hips = hips_slot.filter(|_| goes_to_hips(owner, other));
                    match hips.map(|hips| (hips, slots.iter().position(|&slot| slot == hips))) {
                        Some((_, Some(held))) => {
                            weights[held] += weights[index];
                            weights[index] = 0.0;
                        }
                        Some((hips, None)) => slots[index] = hips,
                        None => {
                            dropped += weights[index];
                            weights[index] = 0.0;
                        }
                    }
                }
                // What the vertex cannot keep is shared by what it keeps, in proportion, so its
                // weights fall off as smoothly as the auto-rigger's did (all of it on the owner
                // would jump a near tie, a waist half thigh and half spine, to a thigh's alone).
                let kept: f32 = weights.iter().sum();
                if dropped > 0.0 && kept > 0.0 {
                    for weight in weights.iter_mut() {
                        *weight += dropped * *weight / kept;
                    }
                }
                crossed |= moved;
                if !moved {
                    break;
                }
            }
            if crossed {
                report.cross_region_vertices += 1;
            }
            let Some(owner_index) = owner_of(weights) else {
                continue;
            };
            let mut changed = false;
            for index in 0..4 {
                if !weights[index].is_finite() || weights[index] < 0.0 {
                    weights[index] = 0.0;
                    changed = true;
                }
                if index != owner_index && weights[index] > 0.0 && weights[index] < LEAST_WEIGHT {
                    weights[owner_index] += weights[index];
                    weights[index] = 0.0;
                    changed = true;
                }
            }
            let sum: f32 = weights.iter().sum();
            if sum > 0.0 && (sum - 1.0).abs() > 1e-5 {
                for weight in weights.iter_mut() {
                    *weight /= sum;
                }
                changed = true;
            }
            if changed {
                report.normalised_vertices += 1;
            }
        }
        report.skirt_vertices = self.blend_skirt(profile, &bones);
        let owners: Vec<Option<StandardBone>> = self
            .mesh
            .joints
            .iter()
            .zip(&self.mesh.weights)
            .map(|(slots, weights)| {
                let owner = (0..4).max_by(|&a, &b| weights[a].total_cmp(&weights[b]))?;
                bones.get(usize::from(slots[owner])).copied().flatten()
            })
            .collect();
        let before = self.mesh.indices.len();
        let mut kept = Vec::with_capacity(before);
        for triangle in self.mesh.indices.as_chunks::<3>().0 {
            let corner = |index: u32| owners.get(index as usize).copied().flatten();
            if !is_weld(triangle.map(corner)) {
                kept.extend_from_slice(triangle);
            }
        }
        report.welded_triangles = (before - kept.len()) / 3;
        self.mesh.indices = kept;
        report
    }
}
