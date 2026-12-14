//! What a fit reads off a model before any bone has a name: where each node stands in the bind
//! pose, the tree of the skin's joints alone (a node that is no joint, an armature root or a
//! helper, is passed through), which joint owns each vertex, and from those the figure's up and
//! facing axes.
use crate::math::{Mat4, Quat, Vec3};
use crate::rig::RiggedModel;

use super::Axis;

/// How near an axis the hips-to-head line has to lie to name the figure's up (a cosine).
const UP_LEAST_COSINE: f32 = 0.8;
/// How near an axis the feet have to point to name the figure's facing (a cosine).
const FACING_LEAST_COSINE: f32 = 0.7;

/// A model's structure in its bind pose (see the module). Every list is by node.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Anatomy {
    /// Where the node stands.
    pub(crate) positions: Vec<Vec3>,
    pub(crate) is_joint: Vec<bool>,
    /// The nearest joint above a joint; `None` for a joint with none and for other nodes.
    pub(crate) parents: Vec<Option<usize>>,
    /// The joints whose nearest joint above is this one.
    pub(crate) children: Vec<Vec<usize>>,
    /// The joints with no joint above them.
    pub(crate) roots: Vec<usize>,
    /// Vertices the joint weighs most.
    pub(crate) owned: Vec<usize>,
    /// The sum of those vertices' bind places.
    owned_sum: Vec<Vec3>,
    /// The longest way down from the joint to a joint with none below it.
    pub(crate) reach: Vec<f32>,
    /// Each vertex's bind place, and the node that weighs it most.
    pub(crate) vertices: Vec<Vec3>,
    pub(crate) owners: Vec<Option<usize>>,
    /// The corners of the box around the bind skin.
    pub(crate) skin_least: Vec3,
    pub(crate) skin_most: Vec3,
}

/// Each vertex of `model` where the node world matrices `worlds` put it.
pub(crate) fn skinned_places(model: &RiggedModel, worlds: &[Mat4]) -> Vec<Vec3> {
    let matrices: Vec<Option<Mat4>> = model
        .skin
        .joints
        .iter()
        .zip(&model.skin.inverse_binds)
        .map(|(node, inverse)| worlds.get(*node).map(|world| *world * *inverse))
        .collect();
    let mesh = &model.mesh;
    mesh.positions
        .iter()
        .zip(mesh.joints.iter().zip(&mesh.weights))
        .map(|(position, (slots, weights))| {
            let point = Vec3::from_array(*position);
            let mut place = Vec3::ZERO;
            let mut total = 0.0;
            for (slot, weight) in slots.iter().zip(weights) {
                let matrix = matrices.get(usize::from(*slot)).copied().flatten();
                if let Some(matrix) = matrix.filter(|_| *weight > 0.0) {
                    place = place + matrix.transform_point(point) * *weight;
                    total += *weight;
                }
            }
            if total > 0.0 {
                place * (1.0 / total)
            } else {
                point
            }
        })
        .collect()
}

/// The node that weighs each vertex of `model` most; `None` for a vertex nothing weighs.
pub(crate) fn vertex_owners(model: &RiggedModel) -> Vec<Option<usize>> {
    let mesh = &model.mesh;
    mesh.joints
        .iter()
        .zip(&mesh.weights)
        .map(|(slots, weights)| {
            slots
                .iter()
                .zip(weights)
                .filter(|(_, weight)| **weight > 0.0)
                .max_by(|a, b| a.1.total_cmp(b.1))
                .and_then(|(slot, _)| model.skin.joints.get(usize::from(*slot)).copied())
        })
        .collect()
}

/// `vector` without its part along unit `up`.
fn flat(vector: Vec3, up: Vec3) -> Vec3 {
    vector - up * vector.dot(up)
}

impl Anatomy {
    pub(crate) fn of(model: &RiggedModel) -> Self {
        let rig = &model.rig;
        let count = rig.len();
        let mut worlds = Vec::new();
        rig.world_matrices(&rig.rest, &mut worlds);
        let positions: Vec<Vec3> = worlds.iter().map(Mat4::translation).collect();
        let mut is_joint = vec![false; count];
        for joint in &model.skin.joints {
            if let Some(slot) = is_joint.get_mut(*joint) {
                *slot = true;
            }
        }
        let mut parents = vec![None; count];
        let mut children = vec![Vec::new(); count];
        let mut roots = Vec::new();
        for &node in rig.order() {
            if !is_joint[node] {
                continue;
            }
            let above = std::iter::successors(rig.parent(node), |next| rig.parent(*next))
                .find(|next| is_joint[*next]);
            parents[node] = above;
            match above {
                Some(above) => children[above].push(node),
                None => roots.push(node),
            }
        }
        let mut reach = vec![0.0_f32; count];
        for &node in rig.order().iter().rev() {
            if let Some(above) = parents[node] {
                let through = reach[node] + (positions[node] - positions[above]).length();
                reach[above] = reach[above].max(through);
            }
        }
        let vertices = skinned_places(model, &worlds);
        let owners = vertex_owners(model);
        let mut owned = vec![0; count];
        let mut owned_sum = vec![Vec3::ZERO; count];
        let mut skin_least = Vec3::splat(f32::INFINITY);
        let mut skin_most = Vec3::splat(f32::NEG_INFINITY);
        for (place, owner) in vertices.iter().zip(&owners) {
            skin_least = Vec3::new(
                skin_least.x.min(place.x),
                skin_least.y.min(place.y),
                skin_least.z.min(place.z),
            );
            skin_most = Vec3::new(
                skin_most.x.max(place.x),
                skin_most.y.max(place.y),
                skin_most.z.max(place.z),
            );
            if let Some(owner) = owner.filter(|owner| *owner < count) {
                owned[owner] += 1;
                owned_sum[owner] = owned_sum[owner] + *place;
            }
        }
        Self {
            positions,
            is_joint,
            parents,
            children,
            roots,
            owned,
            owned_sum,
            reach,
            vertices,
            owners,
            skin_least,
            skin_most,
        }
    }

    /// `node` and every joint below it.
    pub(crate) fn below(&self, node: usize) -> Vec<usize> {
        let mut found = vec![node];
        let mut next = 0;
        while let Some(&at) = found.get(next) {
            found.extend(self.children.get(at).into_iter().flatten());
            next += 1;
        }
        found
    }

    /// The vertices `node` and the joints below it own, and their middle.
    pub(crate) fn skin_below(&self, node: usize) -> (usize, Option<Vec3>) {
        let (mut count, mut sum) = (0, Vec3::ZERO);
        for joint in self.below(node) {
            count += self.owned[joint];
            sum = sum + self.owned_sum[joint];
        }
        let middle = (count > 0).then(|| sum * (1.0 / count as f32));
        (count, middle)
    }

    /// The child of `node` the longest way down runs through.
    pub(crate) fn longest_child(&self, node: usize) -> Option<usize> {
        self.children[node].iter().copied().max_by(|a, b| {
            let through = |child: usize| {
                self.reach[child] + (self.positions[child] - self.positions[node]).length()
            };
            through(*a).total_cmp(&through(*b))
        })
    }

    /// `node` and the joints down its longest way, to the last.
    pub(crate) fn main_chain(&self, node: usize) -> Vec<usize> {
        std::iter::successors(Some(node), |at| self.longest_child(*at)).collect()
    }

    /// `node` and the joints below it that carry on straightest from the joint above each: past
    /// a hand its middle finger, past a head its top rather than its face.
    pub(crate) fn straight_chain(&self, node: usize) -> Vec<usize> {
        std::iter::successors(Some(node), |at| {
            let Some(above) = self.parents[*at] else {
                return self.longest_child(*at);
            };
            let way = self.positions[*at] - self.positions[above];
            let along = |child: usize| (self.positions[child] - self.positions[*at]).dot(way);
            self.children[*at]
                .iter()
                .copied()
                .max_by(|a, b| along(*a).total_cmp(&along(*b)))
        })
        .collect()
    }

    /// The figure's up axis, from its hips to its head, and the axis it faces, from where its
    /// feet point: the skin below each ankle and the last joint below it, flat on the floor.
    /// Which foot is the left one plays no part.
    pub(crate) fn body_axes(
        &self,
        hips: usize,
        head: usize,
        feet: [usize; 2],
    ) -> (Option<Axis>, Option<Axis>) {
        let place = |node: usize| self.positions.get(node).copied();
        let (Some(hips_at), Some(head_at)) = (place(hips), place(head)) else {
            return (None, None);
        };
        let Some(up) = Axis::nearest(head_at - hips_at, UP_LEAST_COSINE) else {
            return (None, None);
        };
        let mut heading = Vec3::ZERO;
        for foot in feet {
            let Some(ankle) = place(foot) else {
                continue;
            };
            let toe = self.main_chain(foot).last().and_then(|last| place(*last));
            for point in [self.skin_below(foot).1, toe].into_iter().flatten() {
                let way = flat(point - ankle, up.unit()).normalized();
                heading = heading + way.unwrap_or(Vec3::ZERO);
            }
        }
        (Some(up), Axis::nearest(heading, FACING_LEAST_COSINE))
    }
}

/// The turn taking a space whose up is `up` and whose figure faces `facing` to the standard
/// one (Y up, facing +Z, left at +X); `None` when the two are one line.
pub(crate) fn upright_turn(up: Axis, facing: Axis) -> Option<Quat> {
    let left = up.unit().cross(facing.unit()).normalized()?;
    Some(Quat::from_basis(left, up.unit(), facing.unit()).inverse())
}

/// Turns `model` by `turn` at its root nodes, so its skinned figure turns with them.
pub(crate) fn turn_model(model: &mut RiggedModel, turn: Quat) {
    let rig = &mut model.rig;
    for node in 0..rig.parents.len() {
        if rig.parents[node].is_none() {
            let rest = &mut rig.rest[node];
            rest.rotation = (turn * rest.rotation).normalized();
            rest.translation = turn.rotate(rest.translation);
        }
    }
}
