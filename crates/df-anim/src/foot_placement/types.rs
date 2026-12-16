use df_rig::{LegSide, Mat4, Rig, RigProfile, StandardBone, StandardPose, Vec3};

use super::phases::FootPhases;
use crate::terrain::{SurfaceHit, TerrainSurface};

/// How long the engine takes to let go of the feet of a body that leaves them, and to take
/// them up again, in seconds.
pub const FEET_HANDOVER_S: f32 = 0.25;

/// The engine's tuning. Its distances and speeds in metres are the standard figure's (1.75 m
/// tall, 0.9275 m at the hips): the engine uses each by the size of the figure it places, its
/// hip height in the world over that one's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FootPlacementConfig {
    /// Extra lift over the higher of a swing's start and landing ground, in metres (less for
    /// a swing shorter than a step's: a foot shifted for a frame or two).
    pub step_clearance_m: f32,
    pub ankle_pitch_limit_rad: f32,
    pub ankle_roll_limit_rad: f32,
    /// The pelvis spring's stiffness (1/s^2); it is critically damped.
    pub pelvis_stiffness: f32,
    /// The fastest the legs' extensors can push the pelvis up (shortening), and let it down
    /// under control (lengthening), in metres a second.
    pub pelvis_rise_m_s: f32,
    pub pelvis_drop_m_s: f32,
    /// A planted foot more than this far (metres) from its animated place relocks there.
    pub lock_release_m: f32,
    /// Most of a leg's length the hip may stand from its ankle.
    pub max_reach_share: f32,
    /// The most one step may climb or drop from the other foot's ground, as a share of the
    /// leg's length: a stair is taken one riser a step, never two.
    pub max_step_rise_share: f32,
    /// How fast ankle tilts follow the ground (1/s).
    pub tilt_rate: f32,
    /// How far the centre of mass moves ahead on a grade, as a share of its height times the
    /// grade's tangent: the balance that sets the trunk's lean into a climb.
    pub balance_grade_share: f32,
    /// The most the trunk leans forward and back, in radians.
    pub lean_forward_limit_rad: f32,
    pub lean_back_limit_rad: f32,
    /// The lean spring's stiffness (1/s^2); it is critically damped.
    pub lean_stiffness: f32,
}

impl Default for FootPlacementConfig {
    fn default() -> Self {
        Self {
            step_clearance_m: 0.06,
            ankle_pitch_limit_rad: 30.0_f32.to_radians(),
            ankle_roll_limit_rad: 18.0_f32.to_radians(),
            pelvis_stiffness: 400.0,
            pelvis_rise_m_s: 0.7,
            pelvis_drop_m_s: 1.2,
            lock_release_m: 0.3,
            max_reach_share: 0.97,
            max_step_rise_share: 0.35,
            tilt_rate: 18.0,
            balance_grade_share: 0.12,
            lean_forward_limit_rad: 35.0_f32.to_radians(),
            lean_back_limit_rad: 12.0_f32.to_radians(),
            lean_stiffness: 60.0,
        }
    }
}

/// What the engine did to one foot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FootReport {
    pub target_ankle: Vec3,
    /// The ground under the foot's contact.
    pub ground: SurfaceHit,
    pub planted: bool,
    /// The applied tilt: toes up positive.
    pub ankle_pitch_rad: f32,
    /// The applied tilt: the foot's left edge up positive.
    pub ankle_roll_rad: f32,
    /// How far the ankle ended from its target, in metres.
    pub ik_error_m: f32,
}

/// What one solve did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FootPlacementReport {
    /// The pelvis's vertical offset from the animation, in metres (down negative).
    pub pelvis_offset_m: f32,
    /// The balance's lean of the trunk from the animation: forward positive, in radians.
    pub trunk_lean_rad: f32,
    /// How far the planted feet's footholds stand ahead of where the animation (with its
    /// stride scale) planted them, along the figure's front, averaged, in metres: negative when
    /// the stride is longer than the footholds allow (a stair is taken one tread a step), which
    /// a pacer slows for ([`crate::GaitPacer::advance`]). 0 with no foot planted.
    pub foothold_lag_m: f32,
    pub left: FootReport,
    pub right: FootReport,
}

/// One frame's inputs.
#[derive(Clone, Copy)]
pub struct FootPlacementFrame<'a> {
    pub rig: &'a Rig,
    pub profile: &'a RigProfile,
    /// The animated pose, before placement.
    pub pose: &'a StandardPose,
    /// The figure's placement in the world; its origin is the animation's ground.
    pub figure_placed: Mat4,
    pub terrain: &'a dyn TerrainSurface,
    pub phases: FootPhases,
    pub dt_s: f32,
    /// How long the animation's strides are taken, as a share of their authored length (1 as
    /// authored; [`crate::GaitPace::stride_scale`] on a climb): each animated foot's distance
    /// ahead of or behind the hips is scaled by it before the feet are placed.
    pub stride_scale: f32,
    /// Whether the body is off its feet ([`crate::MotionFrame::off_feet`]: falling, lying,
    /// getting up). The engine then lets the feet go, easing over [`FEET_HANDOVER_S`] from
    /// where it held them to the pose as animated, and takes them up again as smoothly
    /// (planted afresh) once the body is back on them, holding a foot the animation still
    /// carries under the ground at the ground meanwhile: no caller switches the engine off.
    pub off_feet: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct FootState {
    pub(super) was_planted: bool,
    pub(super) lock: Option<Vec3>,
    /// How far the foothold moved the lock from where the animation planted the foot.
    pub(super) lock_shift: Vec3,
    pub(super) swing_start_ground_y: f32,
    /// How long ago the swing was first seen, in seconds, and its progress then.
    pub(super) swing_elapsed_s: f32,
    pub(super) swing_seen_from: f32,
    /// How far (across the ground) the last planted ankle stood from the animated one when the
    /// swing began; the swing follows the animation and lets this go over its course.
    pub(super) swing_offset: Vec3,
    /// The swing's progress a frame ago and the share of `swing_offset` it still held then,
    /// and how far over the swing's own height the ankle stood as the swing began again in
    /// the air: a swing begun again goes on from where the foot is.
    pub(super) swing_progress: f32,
    pub(super) swing_held: f32,
    pub(super) swing_over_m: f32,
    /// How far the swinging ankle still stood from where it would land, at the last frame of
    /// its swing: a swing cut short lands there, not on the animation's place.
    pub(super) swing_residual: Vec3,
    /// The quick step under way that lets go of a lock the animation left behind: where the
    /// ankle stood as it began and how long ago, in seconds.
    pub(super) step: Option<(Vec3, f32)>,
    pub(super) last_ground_y: f32,
    /// The animated ankle's height over the root while last planted: how high the ankle stands
    /// over its sole.
    pub(super) stance_height: f32,
    pub(super) pitch_rad: f32,
    pub(super) roll_rad: f32,
    /// How far into its swing the foot was as the swing began: a move that cuts into another
    /// may lift a foot in the middle of its swing, and the swing then eases from there.
    pub(super) swing_from: f32,
    /// How high the ankle was planned a frame ago.
    pub(super) last_target_y: Option<f32>,
    /// How far over its planted height the ankle stood as a swing cut short put it down, and
    /// how long ago, in seconds: it comes down over `LANDING_S`, never in one frame.
    pub(super) landing: Option<(f32, f32)>,
}

/// One leg's nodes and side.
pub(super) struct LegNodes {
    pub(super) side: LegSide,
    pub(super) upper: usize,
    pub(super) lower: usize,
    pub(super) foot: usize,
    pub(super) toes: Option<usize>,
}

pub(super) fn leg_nodes(profile: &RigProfile, side: LegSide) -> Option<LegNodes> {
    let (upper, lower, foot, toes) = match side {
        LegSide::Left => (
            StandardBone::LeftUpperLeg,
            StandardBone::LeftLowerLeg,
            StandardBone::LeftFoot,
            StandardBone::LeftToes,
        ),
        LegSide::Right => (
            StandardBone::RightUpperLeg,
            StandardBone::RightLowerLeg,
            StandardBone::RightFoot,
            StandardBone::RightToes,
        ),
    };
    Some(LegNodes {
        side,
        upper: profile.node(upper)?,
        lower: profile.node(lower)?,
        foot: profile.node(foot)?,
        toes: profile.node(toes),
    })
}

/// A foot's planned target before the legs are solved.
pub(super) struct Plan {
    pub(super) target: Vec3,
    pub(super) ground: SurfaceHit,
    pub(super) planted: bool,
    pub(super) tilt_weight: f32,
    pub(super) animated_ankle: Vec3,
    /// How far a planted foot's foothold moved it from where the animation planted it.
    pub(super) foothold_shift: Vec3,
}
