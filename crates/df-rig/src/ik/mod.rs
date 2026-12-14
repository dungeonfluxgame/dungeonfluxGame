//! The inverse-kinematics port (`planning/coding-style.md`, "Swappable boundaries"): every IK
//! solve a battle figure needs (2-bone arm and leg IK, foot placement on uneven ground, upper-body
//! aim and the humanoid joint guard) behind one trait, [`IkSolver`], with this crate's own request
//! and outcome types. Two real backends implement it: [`KeelIkSolver`], the production adapter
//! over the `sylphx-keel-anim` IK library (its types never leave `ik/keel.rs`), and
//! [`NativeIkSolver`], the pure-Rust fallback built from this crate's analytic solvers. Which one
//! runs is a value, [`IkBackend`], so swapping the library is a one-line change.
//!
//! Every solve works on a rig's posed buffers, [`IkPose`]: its local transforms and world matrices
//! (rig space) plus where the figure stands (`placed`, rig space to world). Targets are in world
//! space; each solve writes the moved nodes' locals and their subtree's worlds in place.

mod keel;
mod native;

pub use keel::KeelIkSolver;
pub use native::NativeIkSolver;

use crate::math::{Mat4, Quat, Transform, Vec3};
use crate::pose::StandardPose;
use crate::profile::RigProfile;
use crate::rig::Rig;
use crate::skeleton::StandardBone;
use crate::solver::{LegIkConfig, LegSide, TwoBoneIkConfig, TwoBoneIkOutcome, leg_bones};

/// Which IK library solves (see the module). The default is the production backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IkBackend {
    /// [`KeelIkSolver`], over `sylphx-keel-anim`.
    #[default]
    Keel,
    /// [`NativeIkSolver`], this crate's own pure-Rust solvers.
    Native,
}

impl IkBackend {
    /// This backend's solver. Both are stateless, so one shared instance serves every figure.
    #[must_use]
    pub fn solver(self) -> &'static dyn IkSolver {
        match self {
            Self::Keel => &KeelIkSolver,
            Self::Native => &NativeIkSolver,
        }
    }
}

/// A rig's posed buffers an IK solve reads and moves (see the module).
#[derive(Debug)]
pub struct IkPose<'a> {
    pub rig: &'a Rig,
    pub profile: &'a RigProfile,
    /// Each node's local transform; the solve rewrites the nodes it moves.
    pub locals: &'a mut [Transform],
    /// Each node's world matrix in rig space (`Rig::world_matrices` of `locals`); the solve
    /// refreshes the moved nodes' subtrees.
    pub worlds: &'a mut [Mat4],
    /// Rig space to world: where the figure stands, turned and scaled (uniformly).
    pub placed: Mat4,
}

/// The walkable ground foot placement stands feet on, in world space (a scene's floor, steps and
/// stairs).
pub trait IkGround {
    /// The first walkable surface straight down from `origin` within `max_distance_m`.
    fn cast_down(&self, origin: Vec3, max_distance_m: f32) -> Option<GroundContact>;
}

/// Where a downward probe met the ground, in world space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroundContact {
    pub point: Vec3,
    /// The surface's unit normal.
    pub normal: Vec3,
}

/// Foot placement tuning, in world metres. Ground heights count from the figure's own base (the
/// origin of [`IkPose::placed`]): ground at the base's height leaves a foot where its clip put it,
/// a step under one foot lifts it, the pelvis drops so the lowest foot still reaches, and each
/// knee bends toward its thigh's front (the hips' front when the thigh faces backwards), never
/// backwards.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FootPlacementRequest {
    /// Probes start this far above each animated ankle...
    pub probe_above_m: f32,
    /// ...and reach this far below it.
    pub probe_below_m: f32,
    /// The most the pelvis drops or rises.
    pub max_pelvis_offset_m: f32,
    /// The most one foot rises or drops.
    pub max_foot_offset_m: f32,
    /// Ground steeper than this, in degrees from up, is not stood on.
    pub max_slope_deg: f32,
    /// The ankle's height above the sole of a flat foot.
    pub sole_height_m: f32,
    /// Tilt each foot to its ground's normal.
    pub align_to_ground: bool,
}

impl Default for FootPlacementRequest {
    fn default() -> Self {
        Self {
            probe_above_m: 0.5,
            probe_below_m: 0.75,
            max_pelvis_offset_m: 0.5,
            max_foot_offset_m: 0.5,
            max_slope_deg: 50.0,
            sole_height_m: 0.07,
            align_to_ground: true,
        }
    }
}

/// Where one foot went, in world space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FootPlant {
    /// The ground its probe met; `None` leaves it at the base's height.
    pub contact: Option<GroundContact>,
    /// How far it was raised (negative: dropped) along up, in metres.
    pub offset_m: f32,
    /// The ankle's target.
    pub ankle_world: Vec3,
    /// Distance from the solved ankle to its target, in metres.
    pub error_m: f32,
}

/// What [`IkSolver::place_feet`] did; `None` when the rig lacks the hips or a leg.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FootPlacementOutcome {
    /// How far the pelvis moved along up, in metres (negative: down).
    pub pelvis_offset_m: f32,
    pub left: FootPlant,
    pub right: FootPlant,
}

/// The upper-body aim chain: the spine bends, then the neck and head turn, so the face looks at
/// the target. Bones a rig lacks are skipped.
pub const UPPER_BODY_AIM_CHAIN: [StandardBone; 5] = [
    StandardBone::Spine,
    StandardBone::Chest,
    StandardBone::UpperChest,
    StandardBone::Neck,
    StandardBone::Head,
];

/// Turn a chain of bones so its last bone's front (its standard `+Z`, the face for the head)
/// points at a world target: a look-at or upper-body aim. Each bone's turn from its incoming pose
/// is limited (a swing of its bone axis and a twist about it, each up to
/// `max_turn_per_bone_deg`), so the turn spreads down the chain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AimIkRequest<'a> {
    /// Root first; the last bone aims. Each bone is an ancestor of the next.
    pub chain: &'a [StandardBone],
    pub target_world: Vec3,
    pub max_turn_per_bone_deg: f32,
    /// Most solver sweeps down the chain.
    pub max_iterations: u32,
    /// Stop once the aim is this close, in degrees.
    pub tolerance_deg: f32,
}

impl<'a> AimIkRequest<'a> {
    /// Aim `chain` at `target_world` with default limits (30 degrees per bone, 32 sweeps, 0.1
    /// degree).
    #[must_use]
    pub fn new(chain: &'a [StandardBone], target_world: Vec3) -> Self {
        Self {
            chain,
            target_world,
            max_turn_per_bone_deg: 30.0,
            max_iterations: 32,
            tolerance_deg: 0.1,
        }
    }
}

/// What [`IkSolver::aim`] did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AimIkOutcome {
    /// Whether the chain moved.
    pub applied: bool,
    /// Angle between the aim bone's front and the target before the solve, in degrees.
    pub initial_error_deg: f32,
    /// The same after it.
    pub final_error_deg: f32,
    pub iterations: u32,
}

/// The IK port (see the module). Implementations are stateless and deterministic.
pub trait IkSolver: Send + Sync + std::fmt::Debug {
    /// Which backend this is.
    fn backend(&self) -> IkBackend;

    /// Analytic 2-bone arm IK: `config.side`'s palm (its hand socket) meets `target_palm_world`,
    /// the elbow keeping the pose's bend plane (see [`crate::solve_two_bone_arm_ik`]).
    fn solve_arm(
        &self,
        pose: &mut IkPose<'_>,
        target_palm_world: Vec3,
        config: TwoBoneIkConfig,
    ) -> TwoBoneIkOutcome;

    /// Analytic 2-bone leg IK: `config.side`'s ankle meets `target_ankle_world`, the knee bent
    /// toward `pole_forward_world` (never backwards) and the foot keeping its world orientation
    /// (see [`crate::solve_two_bone_leg_ik`]).
    fn solve_leg(
        &self,
        pose: &mut IkPose<'_>,
        target_ankle_world: Vec3,
        pole_forward_world: Vec3,
        config: LegIkConfig,
    ) -> TwoBoneIkOutcome;

    /// Stands both feet on `ground` (see [`FootPlacementRequest`]); `None` when the rig lacks the
    /// hips or a leg.
    fn place_feet(
        &self,
        pose: &mut IkPose<'_>,
        ground: &dyn IkGround,
        request: &FootPlacementRequest,
    ) -> Option<FootPlacementOutcome>;

    /// Turns a chain so its last bone faces a target (see [`AimIkRequest`]).
    fn aim(&self, pose: &mut IkPose<'_>, request: &AimIkRequest<'_>) -> AimIkOutcome;

    /// The humanoid joint guard: each knee and elbow becomes a pure fold about its anatomical
    /// hinge between straight and its most (see [`crate::enforce_humanoid_limits`]). Run it on
    /// every pose before the retarget.
    fn enforce_limits(&self, pose: &mut StandardPose);
}

/// Both legs' thigh, shin and foot nodes, left then right, and the hips' node; `None` when the
/// rig or the buffers lack one.
pub(crate) fn leg_nodes(pose: &IkPose<'_>) -> Option<(usize, [[usize; 3]; 2])> {
    let fits = |node: usize| node < pose.locals.len() && node < pose.worlds.len();
    let node = |bone| pose.profile.node(bone).filter(|&node| fits(node));
    let leg = |side| {
        let (thigh, shin, foot) = leg_bones(side);
        Some([node(thigh)?, node(shin)?, node(foot)?])
    };
    Some((
        node(StandardBone::Hips)?,
        [leg(LegSide::Left)?, leg(LegSide::Right)?],
    ))
}

/// A knee's forward pole in rig space: its thigh's front, or the hips' when the thigh faces
/// backwards (a clip turning the leg past sideways), so a knee never bends backwards.
pub(crate) fn knee_forward(profile: &RigProfile, worlds: &[Mat4], thigh: StandardBone) -> Vec3 {
    let hips = profile
        .bone_front(StandardBone::Hips, worlds)
        .unwrap_or(Vec3::new(0.0, 0.0, 1.0));
    profile
        .bone_front(thigh, worlds)
        .filter(|front| front.dot(hips) >= 0.0)
        .unwrap_or(hips)
}

/// Foot placement's request turned into rig space by `placed` (uniform scale assumed).
#[derive(Debug, Clone, Copy)]
pub(crate) struct RigFootRequest {
    pub up: Vec3,
    pub probe_above: f32,
    pub probe_below: f32,
    pub max_pelvis_offset: f32,
    pub max_foot_offset: f32,
    pub max_slope_rad: f32,
    pub sole_height: f32,
    pub align_to_ground: bool,
    /// Rig units per world metre.
    pub per_metre: f32,
}

impl RigFootRequest {
    pub(crate) fn new(request: &FootPlacementRequest, placed: &Mat4) -> Option<Self> {
        let inverse = placed.inverse_affine()?;
        let up = inverse.transform_vector(Vec3::UP);
        let per_metre = up.length();
        let up = up.normalized()?;
        if !per_metre.is_finite() || per_metre <= 0.0 {
            return None;
        }
        Some(Self {
            up,
            probe_above: request.probe_above_m * per_metre,
            probe_below: request.probe_below_m * per_metre,
            max_pelvis_offset: request.max_pelvis_offset_m * per_metre,
            max_foot_offset: request.max_foot_offset_m * per_metre,
            max_slope_rad: request.max_slope_deg.to_radians(),
            sole_height: request.sole_height_m * per_metre,
            align_to_ground: request.align_to_ground,
            per_metre,
        })
    }
}

/// `ground` seen from rig space: a downward probe from a rig-space point; its hit in world space
/// and in rig space.
pub(crate) fn rig_ground_hit(
    ground: &dyn IkGround,
    placed: &Mat4,
    inverse: &Mat4,
    origin: Vec3,
    max_distance: f32,
    per_metre: f32,
) -> Option<(GroundContact, GroundContact)> {
    let hit = ground.cast_down(placed.transform_point(origin), max_distance / per_metre)?;
    let rig = GroundContact {
        point: inverse.transform_point(hit.point),
        normal: inverse.transform_vector(hit.normal).normalized()?,
    };
    Some((hit, rig))
}

/// The shortest turn taking direction `from` onto `to`, exact for tiny angles (the half-way
/// vector).
pub(crate) fn arc(from: Vec3, to: Vec3) -> Quat {
    let (Some(a), Some(b)) = (from.normalized(), to.normalized()) else {
        return Quat::IDENTITY;
    };
    let half = a + b;
    let Some(h) = half.normalized() else {
        return Quat::from_to(a, b);
    };
    let c = a.cross(h);
    Quat {
        x: c.x,
        y: c.y,
        z: c.z,
        w: a.dot(h),
    }
    .normalized()
}

/// The angle between `from` and `to` in degrees (0 when either is zero).
pub(crate) fn angle_deg(from: Vec3, to: Vec3) -> f32 {
    match (from.normalized(), to.normalized()) {
        (Some(a), Some(b)) => a.dot(b).clamp(-1.0, 1.0).acos().to_degrees(),
        _ => 0.0,
    }
}

/// The aim chain's nodes (bones the rig lacks skipped), its aim bone's front in that bone's own
/// local frame, and the aim error before solving; `None` when fewer than one bone is present or
/// the target sits on the aim bone.
pub(crate) struct AimSetup {
    pub nodes: Vec<usize>,
    pub aim_node: usize,
    /// The aim bone's front in its own node frame (unit, before the node's scale).
    pub front_local: Vec3,
    /// The target in rig space.
    pub target: Vec3,
    /// How far ahead of the aim bone the target is, in rig units.
    pub reach: f32,
    pub initial_error_deg: f32,
}

impl AimSetup {
    pub(crate) fn new(pose: &IkPose<'_>, request: &AimIkRequest<'_>) -> Option<Self> {
        let nodes: Vec<usize> = request
            .chain
            .iter()
            .filter_map(|&bone| pose.profile.node(bone))
            .filter(|&node| node < pose.locals.len() && node < pose.worlds.len())
            .collect();
        let aim_bone = *request
            .chain
            .iter()
            .rev()
            .find(|&&bone| pose.profile.node(bone).is_some())?;
        let aim_node = *nodes.last()?;
        let front = pose.profile.bone_front(aim_bone, pose.worlds)?;
        let world = pose.worlds[aim_node];
        let front_local = world
            .inverse_affine()?
            .transform_vector(front)
            .normalized()?;
        let target = pose
            .placed
            .inverse_affine()?
            .transform_point(request.target_world);
        let to_target = target - world.translation();
        let reach = to_target.length();
        if !reach.is_finite() || reach <= 1e-5 {
            return None;
        }
        Some(Self {
            nodes,
            aim_node,
            front_local,
            target,
            reach,
            initial_error_deg: angle_deg(front, to_target),
        })
    }

    /// The aim bone's front in rig space under `worlds`.
    pub(crate) fn front(&self, worlds: &[Mat4]) -> Vec3 {
        worlds[self.aim_node].transform_vector(self.front_local)
    }

    /// The aim error under `worlds`, in degrees.
    pub(crate) fn error_deg(&self, worlds: &[Mat4]) -> f32 {
        angle_deg(
            self.front(worlds),
            self.target - worlds[self.aim_node].translation(),
        )
    }

    /// Each chain node's bone axis in its own local frame: toward the next chain node (the aim
    /// bone toward its front).
    pub(crate) fn bone_axes(&self, worlds: &[Mat4]) -> Vec<Vec3> {
        self.nodes
            .iter()
            .enumerate()
            .map(|(index, &node)| {
                let toward = self.nodes.get(index + 1).map_or_else(
                    || self.front(worlds),
                    |&next| worlds[next].translation() - worlds[node].translation(),
                );
                worlds[node]
                    .inverse_affine()
                    .map(|inverse| inverse.transform_vector(toward))
                    .and_then(Vec3::normalized)
                    .unwrap_or(Vec3::UP)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
