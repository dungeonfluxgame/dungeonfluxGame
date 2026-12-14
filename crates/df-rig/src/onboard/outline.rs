//! What an advisor is shown of a skeleton, and what it may answer: a [`SkeletonOutline`] holds
//! the structure alone (the joints and the nodes above them, by index, with their names,
//! parents, bind places and skin counts; no mesh, no picture, nothing of who the figure is), and
//! a [`RigProposal`] names a node for each standard bone and, when it knows them, the axes. A
//! proposal is a candidate for [`crate::fit_rig`], never a fit.
use serde::{Deserialize, Serialize};

use crate::error::RigError;
use crate::rig::{Rig, RiggedModel};
use crate::skeleton::StandardBone;

use super::anatomy::Anatomy;
use super::{Axis, BoneMap};

/// One node of a [`SkeletonOutline`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutlineNode {
    /// The node's index in the file: what a [`RigProposal`] names it by.
    pub node: usize,
    pub name: String,
    /// The node above it in the file's tree.
    pub parent: Option<usize>,
    /// Whether the skin binds to it; a node that is not a joint only carries the joints below.
    pub is_joint: bool,
    /// Where it stands in the bind pose, in the file's own space and units.
    pub position: [f32; 3],
    /// How far it stands from `parent`.
    pub length: f32,
    /// Vertices it weighs most.
    pub skinned_vertices: usize,
}

/// A skeleton's structure (see the module): every joint and every node above one, each after
/// its parent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkeletonOutline {
    pub nodes: Vec<OutlineNode>,
    /// The corners of the box around the bind skin, in the file's own space and units.
    pub skin_least: [f32; 3],
    pub skin_most: [f32; 3],
}

/// One bone of a [`RigProposal`]: the node that plays it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposedBone {
    pub bone: StandardBone,
    pub node: usize,
}

/// A bone map put forward for a skeleton (see the module). The tips past the end bones are not
/// part of it: the fit reads them off the structure below each end bone.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RigProposal {
    pub bones: Vec<ProposedBone>,
    /// The file's axis that is the figure's up; `None` leaves it to the fit to tell.
    #[serde(default)]
    pub up: Option<Axis>,
    /// The file's axis the figure faces; `None` leaves it to the fit to tell.
    #[serde(default)]
    pub facing: Option<Axis>,
}

impl RigProposal {
    /// The proposal as a bone map of `rig`. A bone named twice keeps its first node; a node the
    /// rig does not have, or one that is no joint, is dropped, so the bone it was to play stays
    /// unmapped and the fit says so.
    pub(crate) fn bone_map(&self, rig: &Rig, anatomy: &Anatomy) -> BoneMap {
        let mut map = BoneMap::default();
        for proposed in &self.bones {
            let slot = &mut map.nodes[proposed.bone.index()];
            let is_joint = anatomy
                .is_joint
                .get(proposed.node)
                .copied()
                .unwrap_or(false);
            if slot.is_none() && proposed.node < rig.len() && is_joint {
                *slot = Some(proposed.node);
            }
        }
        let mapped = |node: usize| map.nodes.contains(&Some(node));
        let mut tips: Vec<(StandardBone, Vec<usize>)> = Vec::new();
        for bone in StandardBone::ALL {
            let Some(node) = map.nodes[bone.index()] else {
                continue;
            };
            // An end bone points at what lies below it: the first joint down its longest way
            // (a knuckle) and the last (a fingertip, a toe tip, the top of the head).
            let is_end = match bone.tail() {
                None => true,
                Some(toes) => {
                    matches!(bone, StandardBone::LeftFoot | StandardBone::RightFoot)
                        && map.nodes[toes.index()].is_none()
                }
            };
            if !is_end {
                continue;
            }
            let below: Vec<usize> = anatomy.straight_chain(node).into_iter().skip(1).collect();
            let mut ends: Vec<usize> = below.first().into_iter().copied().collect();
            ends.extend(below.last().filter(|_| below.len() > 1));
            ends.retain(|tip| !mapped(*tip));
            tips.push((bone, ends));
        }
        for (bone, ends) in tips {
            map.tips[bone.index()] = ends;
        }
        map
    }
}

/// The outline of the skeleton in `glb` (see the module).
///
/// Errors: what [`RiggedModel::from_glb`] gives for a file it cannot read.
pub fn skeleton_outline(glb: &[u8]) -> Result<SkeletonOutline, RigError> {
    let model = RiggedModel::from_glb(glb)?;
    Ok(outline_of(&model))
}

/// [`skeleton_outline`] of a model already read.
pub(crate) fn outline_of(model: &RiggedModel) -> SkeletonOutline {
    let rig = &model.rig;
    let anatomy = Anatomy::of(model);
    let mut shown = anatomy.is_joint.clone();
    for &node in rig.order().iter().rev() {
        if let Some(parent) = rig.parent(node).filter(|_| shown[node]) {
            shown[parent] = true;
        }
    }
    let nodes = rig
        .order()
        .iter()
        .copied()
        .filter(|node| shown[*node])
        .map(|node| {
            let parent = rig.parent(node);
            let place = anatomy.positions[node];
            OutlineNode {
                node,
                name: rig.name(node).to_owned(),
                parent,
                is_joint: anatomy.is_joint[node],
                position: place.to_array(),
                length: parent.map_or(0.0, |parent| (place - anatomy.positions[parent]).length()),
                skinned_vertices: anatomy.owned[node],
            }
        })
        .collect();
    SkeletonOutline {
        nodes,
        skin_least: anatomy.skin_least.to_array(),
        skin_most: anatomy.skin_most.to_array(),
    }
}
