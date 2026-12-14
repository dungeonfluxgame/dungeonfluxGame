//! Swappable articulated ragdoll physics behind one port, [`RagdollSolver`], with two backends
//! picked by [`RagdollBackend`]: [`RagdollBackend::Rapier`] (the default, rigid capsules and
//! limited joints over the `rapier3d` engine, whose types never leave `ragdoll/rapier.rs`) and
//! [`RagdollBackend::Xpbd`] (a dependency-free position-based solver). Both run on native and
//! wasm32, and both build the same 16-body humanoid ([`RagdollBody`]: hips, spine, chest, head,
//! and each arm's and leg's three segments) from a [`RagdollPose`], the figure's posed joint
//! points and bone frames, read from a live rig or a standard pose. They inherit each body's
//! velocity from the pose one frame earlier (no pop on entry), keep knees folding forward and
//! elbows inward within human ranges, collide with a [`TerrainSurface`] (sampled once into a
//! local height field around the body), sleep when settled, and read back as a
//! [`StandardPose`] for the retarget and for a blended get-up. A Rapier ragdoll may also play
//! protective reflexes ([`RagdollReflex`], see `ragdoll/reflex.rs`): muscles that guard the
//! head, brace for the fall and curl up while the body stays fully physical.
mod rapier;
mod reflex;
mod xpbd;

use df_rig::{
    BONE_COUNT, Mat4, Quat, Rig, RigProfile, StandardBone, StandardPose, Vec3,
    enforce_humanoid_limits,
};

pub use rapier::RapierRagdoll;
pub(crate) use reflex::ProtectivePose;
pub use reflex::{DownReaction, RagdollReflex, ReflexAction};
pub use xpbd::XpbdRagdoll;

use crate::body::BodyProportions;
use crate::error::AnimError;
use crate::mask::BoneMask;
use crate::terrain::{HeightFieldSurface, TerrainSurface};

/// Which ragdoll physics backend runs a body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RagdollBackend {
    /// Rigid capsules and limited joints over `rapier3d`.
    #[default]
    Rapier,
    /// Position-based dynamics on the body's joint points, with no dependency.
    Xpbd,
}

/// How a ragdoll behaves once it takes over.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RagdollMode {
    /// Passing out: joints go slack and the body crumples at the knees and slumps.
    Collapse,
    /// Thrown by a blow or blast: free tumbling with light joint friction.
    Knockback,
    /// A hit that staggers without felling: the hips and legs hold their pose while joint
    /// motors of `motor_stiffness` (1/s^2) pull the upper body back toward its pose.
    ActiveStagger { motor_stiffness: f32 },
}

/// How many bodies a ragdoll has.
pub const RAGDOLL_BODY_COUNT: usize = 16;
/// How many joint points a ragdoll pose tracks.
pub const RAGDOLL_POINT_COUNT: usize = 21;

/// One rigid segment of the ragdoll.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RagdollBody {
    Hips,
    Spine,
    Chest,
    Head,
    LeftUpperArm,
    LeftLowerArm,
    LeftHand,
    RightUpperArm,
    RightLowerArm,
    RightHand,
    LeftUpperLeg,
    LeftLowerLeg,
    LeftFoot,
    RightUpperLeg,
    RightLowerLeg,
    RightFoot,
}

/// One joint point of a ragdoll pose: the joints, plus the head's top, the fingertips and the
/// toes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RagdollPoint {
    Hips,
    Spine,
    Chest,
    Neck,
    HeadTop,
    LeftShoulder,
    LeftElbow,
    LeftWrist,
    LeftFingertip,
    RightShoulder,
    RightElbow,
    RightWrist,
    RightFingertip,
    LeftHip,
    LeftKnee,
    LeftAnkle,
    LeftToe,
    RightHip,
    RightKnee,
    RightAnkle,
    RightToe,
}

impl RagdollPoint {
    pub const ALL: [Self; RAGDOLL_POINT_COUNT] = [
        Self::Hips,
        Self::Spine,
        Self::Chest,
        Self::Neck,
        Self::HeadTop,
        Self::LeftShoulder,
        Self::LeftElbow,
        Self::LeftWrist,
        Self::LeftFingertip,
        Self::RightShoulder,
        Self::RightElbow,
        Self::RightWrist,
        Self::RightFingertip,
        Self::LeftHip,
        Self::LeftKnee,
        Self::LeftAnkle,
        Self::LeftToe,
        Self::RightHip,
        Self::RightKnee,
        Self::RightAnkle,
        Self::RightToe,
    ];

    pub fn index(self) -> usize {
        self as usize
    }
}

impl RagdollBody {
    pub const ALL: [Self; RAGDOLL_BODY_COUNT] = [
        Self::Hips,
        Self::Spine,
        Self::Chest,
        Self::Head,
        Self::LeftUpperArm,
        Self::LeftLowerArm,
        Self::LeftHand,
        Self::RightUpperArm,
        Self::RightLowerArm,
        Self::RightHand,
        Self::LeftUpperLeg,
        Self::LeftLowerLeg,
        Self::LeftFoot,
        Self::RightUpperLeg,
        Self::RightLowerLeg,
        Self::RightFoot,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    /// The standard bone whose frame the body carries (the head's is the neck's: the head
    /// body runs from the neck to the head's top).
    pub fn bone(self) -> StandardBone {
        match self {
            Self::Hips => StandardBone::Hips,
            Self::Spine => StandardBone::Spine,
            Self::Chest => StandardBone::Chest,
            Self::Head => StandardBone::Neck,
            Self::LeftUpperArm => StandardBone::LeftUpperArm,
            Self::LeftLowerArm => StandardBone::LeftLowerArm,
            Self::LeftHand => StandardBone::LeftHand,
            Self::RightUpperArm => StandardBone::RightUpperArm,
            Self::RightLowerArm => StandardBone::RightLowerArm,
            Self::RightHand => StandardBone::RightHand,
            Self::LeftUpperLeg => StandardBone::LeftUpperLeg,
            Self::LeftLowerLeg => StandardBone::LeftLowerLeg,
            Self::LeftFoot => StandardBone::LeftFoot,
            Self::RightUpperLeg => StandardBone::RightUpperLeg,
            Self::RightLowerLeg => StandardBone::RightLowerLeg,
            Self::RightFoot => StandardBone::RightFoot,
        }
    }

    /// The body it hangs from.
    pub fn parent(self) -> Option<Self> {
        Some(match self {
            Self::Hips => return None,
            Self::Spine | Self::LeftUpperLeg | Self::RightUpperLeg => Self::Hips,
            Self::Chest => Self::Spine,
            Self::Head | Self::LeftUpperArm | Self::RightUpperArm => Self::Chest,
            Self::LeftLowerArm => Self::LeftUpperArm,
            Self::LeftHand => Self::LeftLowerArm,
            Self::RightLowerArm => Self::RightUpperArm,
            Self::RightHand => Self::RightLowerArm,
            Self::LeftLowerLeg => Self::LeftUpperLeg,
            Self::LeftFoot => Self::LeftLowerLeg,
            Self::RightLowerLeg => Self::RightUpperLeg,
            Self::RightFoot => Self::RightLowerLeg,
        })
    }

    /// The points the body runs between: its joint, then its tail.
    pub fn endpoints(self) -> (RagdollPoint, RagdollPoint) {
        use RagdollPoint as P;
        match self {
            Self::Hips => (P::Hips, P::Spine),
            Self::Spine => (P::Spine, P::Chest),
            Self::Chest => (P::Chest, P::Neck),
            Self::Head => (P::Neck, P::HeadTop),
            Self::LeftUpperArm => (P::LeftShoulder, P::LeftElbow),
            Self::LeftLowerArm => (P::LeftElbow, P::LeftWrist),
            Self::LeftHand => (P::LeftWrist, P::LeftFingertip),
            Self::RightUpperArm => (P::RightShoulder, P::RightElbow),
            Self::RightLowerArm => (P::RightElbow, P::RightWrist),
            Self::RightHand => (P::RightWrist, P::RightFingertip),
            Self::LeftUpperLeg => (P::LeftHip, P::LeftKnee),
            Self::LeftLowerLeg => (P::LeftKnee, P::LeftAnkle),
            Self::LeftFoot => (P::LeftAnkle, P::LeftToe),
            Self::RightUpperLeg => (P::RightHip, P::RightKnee),
            Self::RightLowerLeg => (P::RightKnee, P::RightAnkle),
            Self::RightFoot => (P::RightAnkle, P::RightToe),
        }
    }

    /// The body's share of a 73 kg figure, in kilograms.
    pub(crate) fn mass_kg(self) -> f32 {
        match self {
            Self::Hips => 11.0,
            Self::Spine => 9.0,
            Self::Chest => 13.0,
            Self::Head => 5.0,
            Self::LeftUpperArm | Self::RightUpperArm => 2.2,
            Self::LeftLowerArm | Self::RightLowerArm => 1.4,
            Self::LeftHand | Self::RightHand => 0.5,
            Self::LeftUpperLeg | Self::RightUpperLeg => 8.5,
            Self::LeftLowerLeg | Self::RightLowerLeg => 3.8,
            Self::LeftFoot | Self::RightFoot => 1.1,
        }
    }

    /// The body's capsule radius at a 0.95 m hip height, in metres.
    pub(crate) fn radius_m(self) -> f32 {
        match self {
            Self::Hips | Self::Chest => 0.13,
            Self::Spine => 0.12,
            Self::Head => 0.10,
            Self::LeftUpperArm | Self::RightUpperArm => 0.05,
            Self::LeftLowerArm | Self::RightLowerArm => 0.045,
            Self::LeftHand | Self::RightHand => 0.04,
            Self::LeftUpperLeg | Self::RightUpperLeg => 0.07,
            Self::LeftLowerLeg | Self::RightLowerLeg => 0.055,
            Self::LeftFoot | Self::RightFoot => 0.045,
        }
    }
}

/// A figure's posed joint points and bone frames in the world, and what reading a ragdoll back
/// into a standard pose needs: the figure's placement and its rig-space hip rest and height.
#[derive(Debug, Clone, PartialEq)]
pub struct RagdollPose {
    points: [Vec3; RAGDOLL_POINT_COUNT],
    /// Each body's bone's standard world turn (the rest frame taken to the world).
    frames: [Quat; RAGDOLL_BODY_COUNT],
    figure_placed: Mat4,
    hips_rest: Vec3,
    hip_height_m: f32,
}

/// The standard turn taking rest direction `rest` and standard front `+Z` onto world bone
/// direction `along` and world front `front`; `None` when either pair is degenerate.
fn frame_from_front(rest: Vec3, along: Vec3, front: Vec3) -> Option<Quat> {
    let standard = basis(rest, Vec3::new(0.0, 0.0, 1.0))?;
    let world = basis(along, front)?;
    Some((world * standard.inverse()).normalized())
}

/// The rotation whose x axis is `along` and whose y axis is `reference` made square to it.
pub(crate) fn basis(along: Vec3, reference: Vec3) -> Option<Quat> {
    let along = along.normalized()?;
    let square = reference - along * reference.dot(along);
    if square.length() < 0.2 * reference.length().max(1e-6) {
        return None;
    }
    let square = square.normalized()?;
    Some(Quat::from_basis(along, square, along.cross(square)))
}

impl RagdollPose {
    /// The pose of a figure whose rig `rig` (profiled by `profile`) stands in rig-space node
    /// matrices `worlds`, placed in the world by `figure_placed`; `None` when the rig lacks a
    /// required bone.
    pub fn from_rig(
        rig: &Rig,
        profile: &RigProfile,
        worlds: &[Mat4],
        figure_placed: &Mat4,
    ) -> Option<Self> {
        let at = |bone: StandardBone| -> Option<Vec3> {
            let node = profile.node(bone)?;
            Some(figure_placed.transform_point(worlds.get(node)?.translation()))
        };
        let scale = Vec3::new(figure_placed.0[0], figure_placed.0[1], figure_placed.0[2])
            .length()
            .max(1e-4);
        let height = profile.hip_height_m() * scale;
        let chest = at(StandardBone::Chest)
            .or_else(|| at(StandardBone::UpperChest))
            .or_else(|| at(StandardBone::Spine))?;
        let head = at(StandardBone::Head)?;
        let neck = at(StandardBone::Neck).unwrap_or(head);
        let skull = (head - neck).normalized().unwrap_or(Vec3::UP);
        let finger = |wrist: Vec3, elbow: Vec3| {
            wrist + (wrist - elbow).normalized().unwrap_or(Vec3::UP) * (0.19 * height)
        };
        let toe = |ankle: Vec3, toes: Option<Vec3>, foot_front: Vec3| {
            toes.unwrap_or(ankle + foot_front * (0.14 * height) - Vec3::UP * (0.07 * height))
        };
        let front_of = |bone: StandardBone| -> Vec3 {
            profile
                .bone_front(bone, worlds)
                .map_or(Vec3::new(0.0, 0.0, 1.0), |front| {
                    figure_placed.transform_vector(front)
                })
        };
        let (left_ankle, right_ankle) = (at(StandardBone::LeftFoot)?, at(StandardBone::RightFoot)?);
        let (left_wrist, right_wrist) = (at(StandardBone::LeftHand)?, at(StandardBone::RightHand)?);
        let (left_elbow, right_elbow) = (
            at(StandardBone::LeftLowerArm)?,
            at(StandardBone::RightLowerArm)?,
        );
        let mut points = [Vec3::ZERO; RAGDOLL_POINT_COUNT];
        for (point, value) in [
            (RagdollPoint::Hips, at(StandardBone::Hips)?),
            (RagdollPoint::Spine, at(StandardBone::Spine)?),
            (RagdollPoint::Chest, chest),
            (RagdollPoint::Neck, neck),
            (RagdollPoint::HeadTop, head + skull * (0.21 * height / 0.95)),
            (RagdollPoint::LeftShoulder, at(StandardBone::LeftUpperArm)?),
            (RagdollPoint::LeftElbow, left_elbow),
            (RagdollPoint::LeftWrist, left_wrist),
            (RagdollPoint::LeftFingertip, finger(left_wrist, left_elbow)),
            (
                RagdollPoint::RightShoulder,
                at(StandardBone::RightUpperArm)?,
            ),
            (RagdollPoint::RightElbow, right_elbow),
            (RagdollPoint::RightWrist, right_wrist),
            (
                RagdollPoint::RightFingertip,
                finger(right_wrist, right_elbow),
            ),
            (RagdollPoint::LeftHip, at(StandardBone::LeftUpperLeg)?),
            (RagdollPoint::LeftKnee, at(StandardBone::LeftLowerLeg)?),
            (RagdollPoint::LeftAnkle, left_ankle),
            (
                RagdollPoint::LeftToe,
                toe(
                    left_ankle,
                    at(StandardBone::LeftToes),
                    front_of(StandardBone::LeftFoot),
                ),
            ),
            (RagdollPoint::RightHip, at(StandardBone::RightUpperLeg)?),
            (RagdollPoint::RightKnee, at(StandardBone::RightLowerLeg)?),
            (RagdollPoint::RightAnkle, right_ankle),
            (
                RagdollPoint::RightToe,
                toe(
                    right_ankle,
                    at(StandardBone::RightToes),
                    front_of(StandardBone::RightFoot),
                ),
            ),
        ] {
            points[point.index()] = value;
        }
        let frames = RagdollBody::ALL.map(|body| {
            let (from, to) = body.endpoints();
            let along = points[to.index()] - points[from.index()];
            let bone = match body {
                RagdollBody::Head if profile.node(StandardBone::Neck).is_none() => {
                    StandardBone::Head
                }
                _ => body.bone(),
            };
            frame_from_front(bone.rest_direction(), along, front_of(bone)).unwrap_or(Quat::IDENTITY)
        });
        let mut rest_locals = Vec::new();
        profile.pose_locals(rig, &StandardPose::REST, &mut rest_locals);
        let mut rest_worlds = Vec::new();
        rig.world_matrices(&rest_locals, &mut rest_worlds);
        let hips_rest = rest_worlds[profile.node(StandardBone::Hips)?].translation();
        Some(Self {
            points,
            frames,
            figure_placed: *figure_placed,
            hips_rest,
            hip_height_m: profile.hip_height_m(),
        })
    }

    /// The pose of a figure of `proportions` in standard `pose`, placed by `figure_placed`.
    pub fn from_standard_pose(
        pose: &StandardPose,
        proportions: &BodyProportions,
        figure_placed: &Mat4,
    ) -> Self {
        let joints = proportions.joint_positions(pose);
        let turns = BodyProportions::world_turns(pose);
        let joint = |bone: StandardBone| figure_placed.transform_point(joints[bone.index()]);
        let tip = |bone: StandardBone| {
            figure_placed.transform_point(
                proportions
                    .tip_position(pose, bone)
                    .unwrap_or(joints[bone.index()]),
            )
        };
        let mut points = [Vec3::ZERO; RAGDOLL_POINT_COUNT];
        for (point, value) in [
            (RagdollPoint::Hips, joint(StandardBone::Hips)),
            (RagdollPoint::Spine, joint(StandardBone::Spine)),
            (RagdollPoint::Chest, joint(StandardBone::Chest)),
            (RagdollPoint::Neck, joint(StandardBone::Neck)),
            (RagdollPoint::HeadTop, tip(StandardBone::Head)),
            (
                RagdollPoint::LeftShoulder,
                joint(StandardBone::LeftUpperArm),
            ),
            (RagdollPoint::LeftElbow, joint(StandardBone::LeftLowerArm)),
            (RagdollPoint::LeftWrist, joint(StandardBone::LeftHand)),
            (RagdollPoint::LeftFingertip, tip(StandardBone::LeftHand)),
            (
                RagdollPoint::RightShoulder,
                joint(StandardBone::RightUpperArm),
            ),
            (RagdollPoint::RightElbow, joint(StandardBone::RightLowerArm)),
            (RagdollPoint::RightWrist, joint(StandardBone::RightHand)),
            (RagdollPoint::RightFingertip, tip(StandardBone::RightHand)),
            (RagdollPoint::LeftHip, joint(StandardBone::LeftUpperLeg)),
            (RagdollPoint::LeftKnee, joint(StandardBone::LeftLowerLeg)),
            (RagdollPoint::LeftAnkle, joint(StandardBone::LeftFoot)),
            (RagdollPoint::LeftToe, joint(StandardBone::LeftToes)),
            (RagdollPoint::RightHip, joint(StandardBone::RightUpperLeg)),
            (RagdollPoint::RightKnee, joint(StandardBone::RightLowerLeg)),
            (RagdollPoint::RightAnkle, joint(StandardBone::RightFoot)),
            (RagdollPoint::RightToe, joint(StandardBone::RightToes)),
        ] {
            points[point.index()] = value;
        }
        let placed_rotation = figure_placed.rotation_quat();
        let frames = RagdollBody::ALL
            .map(|body| (placed_rotation * turns[body.bone().index()]).normalized());
        Self {
            points,
            frames,
            figure_placed: *figure_placed,
            hips_rest: Vec3::new(0.0, proportions.hip_height_m(), 0.0),
            hip_height_m: proportions.hip_height_m(),
        }
    }

    pub fn point(&self, point: RagdollPoint) -> Vec3 {
        self.points[point.index()]
    }

    pub fn body_frame(&self, body: RagdollBody) -> Quat {
        self.frames[body.index()]
    }

    /// The figure's hip height in its rig's (or proportions') metres.
    pub fn hip_height_m(&self) -> f32 {
        self.hip_height_m
    }

    /// The figure's world scale (its placement's x axis length).
    pub(crate) fn scale(&self) -> f32 {
        let placed = &self.figure_placed;
        Vec3::new(placed.0[0], placed.0[1], placed.0[2])
            .length()
            .max(1e-4)
    }

    pub(crate) fn points(&self) -> &[Vec3; RAGDOLL_POINT_COUNT] {
        &self.points
    }

    pub(crate) fn frames(&self) -> &[Quat; RAGDOLL_BODY_COUNT] {
        &self.frames
    }
}

/// What a ragdoll is made from.
#[derive(Clone, Copy)]
pub struct RagdollSetup<'a> {
    /// The figure's pose as the ragdoll takes over.
    pub pose: &'a RagdollPose,
    /// Its pose `frame_s` earlier, for the bodies' starting velocities; `None` starts at rest.
    pub previous: Option<&'a RagdollPose>,
    pub frame_s: f32,
    pub mode: RagdollMode,
    pub terrain: &'a dyn TerrainSurface,
    /// The protective reflexes its muscles play (Rapier, collapse or knockback only).
    pub reflex: RagdollReflex,
}

/// Half-width of the terrain patch sampled around a ragdoll, in metres.
pub(crate) const TERRAIN_PATCH_HALF_M: f32 = 4.0;
/// Spacing of the terrain patch's samples, in metres.
pub(crate) const TERRAIN_PATCH_CELL_M: f32 = 0.05;

impl RagdollSetup<'_> {
    /// Each point's starting velocity in metres a second.
    pub(crate) fn point_velocities(&self) -> [Vec3; RAGDOLL_POINT_COUNT] {
        let Some(previous) = self.previous else {
            return [Vec3::ZERO; RAGDOLL_POINT_COUNT];
        };
        if !self.frame_s.is_finite() || self.frame_s <= 1e-4 {
            return [Vec3::ZERO; RAGDOLL_POINT_COUNT];
        }
        std::array::from_fn(|index| {
            (self.pose.points[index] - previous.points[index]) * (1.0 / self.frame_s)
        })
    }

    /// Each body's starting angular velocity (rotation vector a second).
    pub(crate) fn body_spins(&self) -> [Vec3; RAGDOLL_BODY_COUNT] {
        let Some(previous) = self.previous else {
            return [Vec3::ZERO; RAGDOLL_BODY_COUNT];
        };
        if !self.frame_s.is_finite() || self.frame_s <= 1e-4 {
            return [Vec3::ZERO; RAGDOLL_BODY_COUNT];
        }
        std::array::from_fn(|index| {
            crate::rotation::rotation_vector(
                self.pose.frames[index] * previous.frames[index].inverse(),
            ) * (1.0 / self.frame_s)
        })
    }

    /// The terrain sampled around the pose's hips.
    pub(crate) fn terrain_patch(&self) -> Result<HeightFieldSurface, AnimError> {
        let hips = self.pose.point(RagdollPoint::Hips);
        HeightFieldSurface::sampled(
            self.terrain,
            hips.x,
            hips.z,
            TERRAIN_PATCH_HALF_M * self.pose.scale().max(1.0),
            TERRAIN_PATCH_CELL_M,
        )
        .ok_or(AnimError::TerrainMesh)
    }
}

/// The ragdoll port (see the module). Every backend implements it identically.
pub trait RagdollSolver {
    fn backend(&self) -> RagdollBackend;

    fn mode(&self) -> RagdollMode;

    /// Advances the simulation `dt_s` seconds (in fixed internal steps).
    fn step(&mut self, dt_s: f32);

    /// Strikes `body` with `impulse_ns` (newton seconds, world frame).
    fn apply_impulse(&mut self, body: RagdollBody, impulse_ns: Vec3);

    /// A blast from `origin`: each body within `radius_m` is pushed away by up to
    /// `strength_ns`, falling off linearly with distance.
    fn apply_radial_blast(&mut self, origin: Vec3, strength_ns: f32, radius_m: f32);

    /// A joint point's world position now.
    fn point(&self, point: RagdollPoint) -> Vec3;

    /// A body's bone's standard world turn now.
    fn body_frame(&self, body: RagdollBody) -> Quat;

    /// A body's linear velocity now (metres a second).
    fn body_velocity(&self, body: RagdollBody) -> Vec3;

    /// Whether the body has come to rest.
    fn is_settled(&self) -> bool;

    /// What its muscles are doing now ([`ReflexAction::Limp`] with no reflexes).
    fn reflex_action(&self) -> ReflexAction;

    /// What the readback needs from the starting pose.
    fn readback(&self) -> &Readback;

    /// The body now as a standard pose for the figure's rig (knees and elbows kept human).
    fn to_standard_pose(&self) -> StandardPose {
        let frames = RagdollBody::ALL.map(|body| self.body_frame(body));
        self.readback()
            .pose(&frames, self.point(RagdollPoint::Hips))
    }

    /// The body's pose `alpha` of the way to `target`: a get-up blends from 0 to 1.
    fn blend_to_pose(&self, target: &StandardPose, alpha: f32) -> StandardPose {
        self.to_standard_pose().blend(target, alpha)
    }

    /// `animated` with the ragdoll's pose laid over it by `mask` times `weight`: active hit
    /// physics on part of the body (such as [`BoneMask::FEATHERED_UPPER`]).
    fn partial_stagger_blend(
        &self,
        animated: &StandardPose,
        mask: &BoneMask,
        weight: f32,
    ) -> StandardPose {
        let physical = self.to_standard_pose();
        let weight = if weight.is_finite() {
            weight.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let mut out = animated.clone();
        for bone in StandardBone::ALL {
            let share = weight * mask.weight(bone);
            out.set_rotation(
                bone,
                animated
                    .rotation(bone)
                    .slerp(physical.rotation(bone), share),
            );
        }
        out.set_hips_travel(animated.hips_travel().lerp(
            physical.hips_travel(),
            weight * mask.weight(StandardBone::Hips),
        ));
        out
    }
}

/// What reading a ragdoll back into a standard pose needs from its starting pose.
#[derive(Debug, Clone, PartialEq)]
pub struct Readback {
    figure_inverse: Mat4,
    figure_rotation: Quat,
    hips_rest: Vec3,
    hip_height_m: f32,
}

impl Readback {
    pub(crate) fn new(pose: &RagdollPose) -> Self {
        Self {
            figure_inverse: pose
                .figure_placed
                .inverse_affine()
                .unwrap_or(Mat4::IDENTITY),
            figure_rotation: pose.figure_placed.rotation_quat(),
            hips_rest: pose.hips_rest,
            hip_height_m: pose.hip_height_m.max(1e-3),
        }
    }

    /// The standard pose of body world frames `frames` with the hips' point at `hips`.
    pub(crate) fn pose(&self, frames: &[Quat; RAGDOLL_BODY_COUNT], hips: Vec3) -> StandardPose {
        let local = |body: RagdollBody| {
            (self.figure_rotation.inverse() * frames[body.index()]).normalized()
        };
        let mut turns = [None; BONE_COUNT];
        for body in RagdollBody::ALL {
            turns[body.bone().index()] = Some(local(body));
        }
        let mut pose = StandardPose::REST;
        let mut world = [Quat::IDENTITY; BONE_COUNT];
        for bone in StandardBone::ALL {
            let parent = bone
                .parent()
                .map_or(Quat::IDENTITY, |parent| world[parent.index()]);
            let own = turns[bone.index()].unwrap_or(parent);
            world[bone.index()] = own;
            pose.set_rotation(bone, (parent.inverse() * own).normalized());
        }
        let travel = (self.figure_inverse.transform_point(hips) - self.hips_rest)
            * (1.0 / self.hip_height_m);
        pose.set_hips_travel(travel);
        enforce_humanoid_limits(&mut pose);
        pose
    }
}

/// A ragdoll of `backend` from `setup`.
pub fn create_ragdoll(
    backend: RagdollBackend,
    setup: &RagdollSetup<'_>,
) -> Result<Box<dyn RagdollSolver>, AnimError> {
    let free = matches!(setup.mode, RagdollMode::Collapse | RagdollMode::Knockback);
    if setup.reflex != RagdollReflex::Off && (backend != RagdollBackend::Rapier || !free) {
        return Err(AnimError::ReflexUnavailable {
            backend,
            reflex: setup.reflex,
        });
    }
    Ok(match backend {
        RagdollBackend::Rapier => Box::new(RapierRagdoll::new(setup)?),
        RagdollBackend::Xpbd => Box::new(XpbdRagdoll::new(setup)?),
    })
}

/// The push a blast from `origin` gives a body at `center`.
pub(crate) fn blast_impulse(origin: Vec3, center: Vec3, strength_ns: f32, radius_m: f32) -> Vec3 {
    let offset = center - origin;
    let distance = offset.length();
    if !strength_ns.is_finite() || !radius_m.is_finite() || distance >= radius_m {
        return Vec3::ZERO;
    }
    let direction = offset.normalized().unwrap_or(Vec3::UP);
    direction * (strength_ns * (1.0 - distance / radius_m.max(1e-3)))
}
