//! A rig's profile: which of its nodes plays each standard bone, the rest correction of each
//! (the turn that takes the standard bone's rest frame to the model's bind frame), and its hip
//! height. Built from a rig and its naming convention when the model loads; it is what the
//! retarget runs through, forwards to play a standard pose on the rig and backwards to read a
//! rig's pose as a standard one.
//!
//! The retarget: each mapped bone's posed world rotation is `N × A`, where `N` is the standard
//! pose's world turn of that bone (the product of its clip changes down the standard chain) and
//! `A` the bone's rest-aligned bind rotation (its bind rotation turned so the bone points along
//! the standard rest direction). Its local rotation is the posed parent's inverse times that,
//! which for a mapped parent is `bind × correction × change × correction⁻¹` with
//! `correction = A⁻¹` (planning/battle-models.md).
//!
//! `A = Q⁻¹ × bind`, where `Q` is the bone's anatomical frame turn: the full three-axis turn
//! taking the standard rest frame of the bone (its rest direction, and its anatomical reference
//! square to it) onto its bind frame (the direction to the bone it points at, and the same
//! reference measured on the bind skeleton). The reference is the body's side axis (left, +X in
//! the standard frame) for the spine, head and legs (the knee's hinge), and the body's front
//! (+Z) for the shoulders, arms and hands (the elbow's crease and the palm's thumb side), both
//! taken from the bind skeleton's hips and legs. A swing-only `Q` (the shortest turn between
//! the two directions) leaves the bind's roll about the bone in the standard frame, so an
//! I-pose rig and a T-pose rig would read the same clip with differently twisted elbows and
//! wrists; the anatomical frame makes every humanoid share one twist. The shoulders are the
//! exception: a collarbone's bind direction is where the rigger placed its two joints (one rig's
//! sits level, another's 20 deg back), not a pose, so a shoulder's `Q` is the body's frame
//! alone and its clip change is a turn from its own bind; the arms below stay absolute.
//! Computing it through the world rotations also covers nodes outside the standard set between
//! two bones (they keep their bind rotation) and standard bones a rig lacks (their change is
//! carried by the next bone down the chain).
use crate::convention::Convention;
use crate::error::RigError;
use crate::math::{Mat4, Quat, Transform, Vec3};
use crate::pose::StandardPose;
use crate::rig::Rig;
use crate::skeleton::{BONE_COUNT, StandardBone};
use crate::socket::{
    BindContext, HandMetric, ProfileSockets, SOCKET_COUNT, SocketFrame, WeaponSocket,
    build_profile_sockets,
};

/// Stack buffer capacity for per-frame node rotation evaluation before falling back to the heap.
const STACK_NODES: usize = 128;
/// Below this length the anatomical reference left square to a bone (its sine to the bone) is
/// too short to fix the bone's roll, and the frame falls back to the shortest swing.
const LEAST_REFERENCE_SINE: f32 = 0.35;

/// The body's side axis (its left, from the right hip to the left) and front, on the floor
/// plane, from a bind skeleton; the standard frame's +X and +Z when the legs are missing.
fn body_axes(
    nodes: &[Option<usize>; BONE_COUNT],
    position: impl Fn(usize) -> Vec3,
) -> (Vec3, Vec3) {
    let pairs = [
        (StandardBone::LeftUpperLeg, StandardBone::RightUpperLeg),
        (StandardBone::LeftUpperArm, StandardBone::RightUpperArm),
    ];
    let side = pairs
        .into_iter()
        .find_map(|(left, right)| {
            let across = position(nodes[left.index()]?) - position(nodes[right.index()]?);
            Vec3::new(across.x, 0.0, across.z).normalized()
        })
        .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
    (side, side.cross(Vec3::UP))
}

/// Whether `bone`'s roll is fixed by the body's front (shoulders, arms, hands) rather than its
/// side (spine, head, legs, feet).
fn rolls_by_front(bone: StandardBone) -> bool {
    matches!(
        bone,
        StandardBone::LeftShoulder
            | StandardBone::LeftUpperArm
            | StandardBone::LeftLowerArm
            | StandardBone::LeftHand
            | StandardBone::RightShoulder
            | StandardBone::RightUpperArm
            | StandardBone::RightLowerArm
            | StandardBone::RightHand
    )
}

/// The orthonormal right-handed frame of a bone along `along` rolled to `reference`: `along`,
/// the part of `reference` square to it, and their cross; `None` when `reference` lies too near
/// the bone to fix its roll.
fn bone_frame(along: Vec3, reference: Vec3) -> Option<Quat> {
    let along = along.normalized()?;
    let square = reference - along * reference.dot(along);
    if square.length() < LEAST_REFERENCE_SINE {
        return None;
    }
    let square = square.normalized()?;
    Some(Quat::from_basis(along, square, along.cross(square)))
}

/// The anatomical frame turn `Q` taking `bone`'s standard rest frame onto its bind frame, whose
/// direction is `bind_direction` and whose body front and side are `front` and `side` (see the
/// module); the shortest swing when the reference cannot fix the roll. A shoulder's is the
/// body's frame alone, so its bind collarbone is its standard rest.
fn frame_turn(bone: StandardBone, bind_direction: Vec3, side: Vec3, front: Vec3) -> Quat {
    if matches!(
        bone,
        StandardBone::LeftShoulder | StandardBone::RightShoulder
    ) {
        // Where a rigger puts the collarbone's joints is the rig's build, not a pose: the
        // shoulder reads and plays its turn from its own bind, in the body's frame.
        return Quat::from_basis(side, Vec3::UP, front);
    }
    let swing = Quat::from_to(bone.rest_direction(), bind_direction);
    let (standard_reference, bind_reference) = if rolls_by_front(bone) {
        (Vec3::new(0.0, 0.0, 1.0), front)
    } else {
        (Vec3::new(1.0, 0.0, 0.0), side)
    };
    match (
        bone_frame(bone.rest_direction(), standard_reference),
        bone_frame(bind_direction, bind_reference),
    ) {
        (Some(standard), Some(bind)) => (bind * standard.inverse()).normalized(),
        _ => swing,
    }
}

/// A rig's profile (see the module).
#[derive(Debug, Clone, PartialEq)]
pub struct RigProfile {
    /// The node of each standard bone, by `StandardBone::index`.
    nodes: [Option<usize>; BONE_COUNT],
    /// The standard bone each node plays, by node.
    bones: Vec<Option<StandardBone>>,
    /// Each mapped bone's rest-aligned bind world rotation `A` (its anatomical frame turn's
    /// inverse times its bind rotation; see the module).
    aligned: [Quat; BONE_COUNT],
    hips_rest_position: Vec3,
    hip_height_m: f32,
    bind: StandardPose,
    sockets: ProfileSockets,
}

/// The nodes `convention` names for each standard bone in `rig`.
fn match_bones(rig: &Rig, convention: &Convention) -> [Option<usize>; BONE_COUNT] {
    StandardBone::ALL.map(|bone| {
        convention
            .bone_names(bone)
            .iter()
            .find_map(|name| rig.find(name))
    })
}

impl RigProfile {
    /// The profile of `rig`, its bones named by `convention`.
    pub fn new(rig: &Rig, convention: &Convention) -> Result<Self, RigError> {
        let nodes = match_bones(rig, convention);
        let missing: Vec<StandardBone> = StandardBone::REQUIRED
            .into_iter()
            .filter(|bone| nodes[bone.index()].is_none())
            .collect();
        if !missing.is_empty() {
            return Err(RigError::MissingBones { bones: missing });
        }
        let mut bones = vec![None; rig.len()];
        for bone in StandardBone::ALL {
            if let Some(node) = nodes[bone.index()] {
                bones[node] = Some(bone);
            }
        }
        let mut worlds = Vec::new();
        rig.world_matrices(&rig.rest, &mut worlds);
        let mut rotations = Vec::new();
        rig.world_rotations(&rig.rest, &mut rotations);
        let position = |node: usize| worlds[node].translation();
        let (side, front) = body_axes(&nodes, position);
        let aligned = StandardBone::ALL.map(|bone| {
            let Some(node) = nodes[bone.index()] else {
                return Quat::IDENTITY;
            };
            let pointed = std::iter::successors(bone.tail(), |next| next.tail())
                .find_map(|next| nodes[next.index()])
                .or_else(|| {
                    convention
                        .tip_names(bone)
                        .iter()
                        .find_map(|name| rig.find(name))
                });
            let frame = pointed
                .and_then(|target| (position(target) - position(node)).normalized())
                .map_or(Quat::IDENTITY, |direction| {
                    frame_turn(bone, direction, side, front)
                });
            frame.inverse() * rotations[node]
        });
        let hips = nodes[StandardBone::Hips.index()].ok_or(RigError::MissingBones {
            bones: vec![StandardBone::Hips],
        })?;
        let hips_rest_position = position(hips);
        let ground = [
            StandardBone::LeftFoot,
            StandardBone::LeftToes,
            StandardBone::RightFoot,
            StandardBone::RightToes,
        ]
        .into_iter()
        .flat_map(|bone| {
            nodes[bone.index()].into_iter().chain(
                convention
                    .tip_names(bone)
                    .iter()
                    .filter_map(|name| rig.find(name)),
            )
        })
        .map(|node| position(node).y)
        .fold(hips_rest_position.y, f32::min);
        // A rig whose hips sit on its feet still scales travel by something.
        let hip_height_m = (hips_rest_position.y - ground).max(1e-3);
        let sockets = build_profile_sockets(&BindContext {
            rig,
            convention,
            nodes: &nodes,
            aligned: &aligned,
            worlds: &worlds,
            rotations: &rotations,
            hip_height_m,
        });
        let mut profile = Self {
            nodes,
            bones,
            aligned,
            hips_rest_position,
            hip_height_m,
            bind: StandardPose::REST,
            sockets,
        };
        profile.bind = profile.standard_pose(rig, &rig.rest);
        Ok(profile)
    }

    /// The node playing `bone`, when the rig has one.
    pub fn node(&self, bone: StandardBone) -> Option<usize> {
        self.nodes[bone.index()]
    }

    /// How many standard bones the rig has.
    pub fn matched_bones(&self) -> usize {
        self.nodes.iter().flatten().count()
    }

    /// How high the hips stand above the feet in the bind pose, in the rig's metres.
    pub fn hip_height_m(&self) -> f32 {
        self.hip_height_m
    }

    /// The rig's own bind pose as a standard pose.
    pub fn bind_pose(&self) -> &StandardPose {
        &self.bind
    }

    /// Precomputed bind-pose hand palm metric for the right hand.
    #[must_use]
    pub fn right_hand_metric(&self) -> HandMetric {
        self.sockets.right_hand
    }

    /// Precomputed bind-pose hand palm metric for the left hand.
    #[must_use]
    pub fn left_hand_metric(&self) -> HandMetric {
        self.sockets.left_hand
    }

    /// Evaluates one strictly rigid orthonormal world-space [`SocketFrame`] (`scale = 1.0`) for
    /// `socket` from the rig's posed node `worlds`, the figure's `figure_placed` matrix, and the
    /// figure's unit `figure_rotation`.
    #[must_use]
    pub fn socket_frame(
        &self,
        socket: WeaponSocket,
        worlds: &[Mat4],
        figure_placed: &Mat4,
        figure_rotation: Quat,
    ) -> Option<SocketFrame> {
        self.sockets.evaluate_one(
            socket,
            &self.aligned,
            worlds,
            figure_placed,
            figure_rotation,
        )
    }

    /// Evaluates all seven canonical [`SocketFrame`]s indexed by [`WeaponSocket::index`].
    #[must_use]
    pub fn socket_frames(
        &self,
        worlds: &[Mat4],
        figure_placed: &Mat4,
        figure_rotation: Quat,
    ) -> [Option<SocketFrame>; SOCKET_COUNT] {
        WeaponSocket::ALL
            .map(|socket| self.socket_frame(socket, worlds, figure_placed, figure_rotation))
    }

    /// The standard bone node `node` plays, when it plays one.
    pub(crate) fn bone_of(&self, node: usize) -> Option<StandardBone> {
        self.bones.get(node).copied().flatten()
    }

    /// Which way `bone`'s standard front (`+Z`, the body's forward in the rest pose) faces in the
    /// rig's posed world matrices `worlds`; `None` when the rig lacks the bone.
    pub fn bone_front(&self, bone: StandardBone, worlds: &[Mat4]) -> Option<Vec3> {
        let world = worlds.get(self.node(bone)?)?;
        let standard_turn = world.rotation_quat() * self.aligned_rotation(bone).inverse();
        Some(standard_turn.rotate(Vec3::new(0.0, 0.0, 1.0)))
    }

    pub(crate) fn aligned_rotation(&self, bone: StandardBone) -> Quat {
        self.aligned[bone.index()]
    }

    pub(crate) fn socket_local_offset(&self, socket: WeaponSocket) -> Option<Vec3> {
        self.sockets.bindings[socket.index()].map(|binding| binding.local_offset)
    }

    /// Each standard bone's world turn in `pose`, parents first.
    fn world_turns(pose: &StandardPose) -> [Quat; BONE_COUNT] {
        let mut turns = [Quat::IDENTITY; BONE_COUNT];
        for bone in StandardBone::ALL {
            let parent = bone
                .parent()
                .map_or(Quat::IDENTITY, |parent| turns[parent.index()]);
            turns[bone.index()] = parent * pose.rotation(bone);
        }
        turns
    }

    /// The retarget: each node's local place on `rig` (this profile's rig) in standard `pose`,
    /// into `out`. Nodes outside the standard set keep their bind place; the hips travel by the
    /// pose's travel times this rig's hip height.
    pub fn pose_locals(&self, rig: &Rig, pose: &StandardPose, out: &mut Vec<Transform>) {
        let turns = Self::world_turns(pose);
        out.clear();
        out.extend_from_slice(&rig.rest);
        let mut stack_rotations = [Quat::IDENTITY; STACK_NODES];
        let mut heap_rotations;
        let rotations: &mut [Quat] = if rig.len() <= STACK_NODES {
            &mut stack_rotations[..rig.len()]
        } else {
            heap_rotations = vec![Quat::IDENTITY; rig.len()];
            &mut heap_rotations
        };
        let hips = self.nodes[StandardBone::Hips.index()];
        for &node in rig.order() {
            let parent = rig.parent(node);
            let parent_rotation = parent.map_or(Quat::IDENTITY, |parent| rotations[parent]);
            if let Some(bone) = self.bones[node] {
                let world = turns[bone.index()] * self.aligned[bone.index()];
                out[node].rotation = (parent_rotation.inverse() * world).normalized();
            }
            if Some(node) == hips {
                let travelled = self.hips_rest_position + pose.hips_travel() * self.hip_height_m;
                if let Some(mut ancestor) = parent {
                    let mut parent_matrix = out[ancestor].matrix();
                    while let Some(next) = rig.parent(ancestor) {
                        parent_matrix = out[next].matrix() * parent_matrix;
                        ancestor = next;
                    }
                    if let Some(inverse) = parent_matrix.inverse_affine() {
                        out[node].translation = inverse.transform_point(travelled);
                    }
                } else {
                    out[node].translation = travelled;
                }
            }
            rotations[node] = parent_rotation * out[node].rotation;
        }
    }

    /// The backwards retarget: `rig`'s pose `locals` (one per node) as a standard pose.
    pub fn standard_pose(&self, rig: &Rig, locals: &[Transform]) -> StandardPose {
        let mut stack_rotations = [Quat::IDENTITY; STACK_NODES];
        let mut heap_rotations;
        let rotations: &mut [Quat] = if rig.len() <= STACK_NODES {
            &mut stack_rotations[..rig.len()]
        } else {
            heap_rotations = vec![Quat::IDENTITY; rig.len()];
            &mut heap_rotations
        };
        rig.write_world_rotations(locals, rotations);
        let mut turns = [Quat::IDENTITY; BONE_COUNT];
        let mut pose = StandardPose::REST;
        for bone in StandardBone::ALL {
            let parent = bone
                .parent()
                .map_or(Quat::IDENTITY, |parent| turns[parent.index()]);
            turns[bone.index()] = match self.nodes[bone.index()] {
                Some(node) => rotations[node] * self.aligned[bone.index()].inverse(),
                None => parent,
            };
            pose.set_rotation(bone, (parent.inverse() * turns[bone.index()]).normalized());
        }
        if let Some(hips) = self.nodes[StandardBone::Hips.index()] {
            let mut world = locals.get(hips).copied().unwrap_or(rig.rest[hips]).matrix();
            let mut ancestor = rig.parent(hips);
            while let Some(node) = ancestor {
                world = locals.get(node).copied().unwrap_or(rig.rest[node]).matrix() * world;
                ancestor = rig.parent(node);
            }
            pose.set_hips_travel(
                (world.translation() - self.hips_rest_position) * (1.0 / self.hip_height_m),
            );
        }
        pose
    }
}
