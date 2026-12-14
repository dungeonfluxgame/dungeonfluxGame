//! Terrain-aware foot placement for standing and moving figures: each frame
//! [`FootPlacementEngine::solve`] probes the ground under both feet, locks a planted foot's
//! contact (no skating; a lock the animation has left too far behind is let go by a quick
//! step to where the animation now stands, one foot at a time, never a jump), lifts a
//! swinging foot over `max(start, landing) + clearance` so it
//! clears risers and ledges, picks each foothold so the whole sole lands on one level of the
//! ground (never across a stair's edge), lowers the pelvis on a critically damped spring so no
//! planted leg over-reaches, solves each leg with df-rig's analytic leg IK (knee pole the hips'
//! posed front, so knees always bend forward), tilts each ankle to the ground's normal within
//! anatomical bounds (pitch 30 degrees, roll 18), and balances the upper body: it leans the
//! trunk into a climb (and back a little going down) so the body's centre of mass, from
//! standard segment masses, moves over the uphill foot that carries it.
use df_rig::{
    LegIkConfig, LegSide, Mat4, Quat, Rig, RigProfile, StandardBone, StandardPose, Transform, Vec3,
    solve_two_bone_leg_ik,
};

use crate::body::{BodyProportions, FIGURE_HIP_HEIGHT_M};
use crate::pacing::{GRADE_REACH_SHARE, ground_grade};
use crate::rotation::smoothstep;
use crate::terrain::{SurfaceHit, TerrainSurface};

// The distances below in metres are the standard figure's ([`FIGURE_HIP_HEIGHT_M`] at the
// hips); the engine uses each by the size of the figure it places (its hip height in the world
// over that one's), so a goblin's sole and an ogre's each land whole on a tread of their own
// size.
/// How far past the toe joint the sole reaches, in metres (probed so a swing clears risers).
const TOE_MARGIN_M: f32 = 0.04;
/// How far behind the ankle joint the heel reaches, in metres.
const HEEL_MARGIN_M: f32 = 0.05;
/// How far ahead of its ankle the toe joint of a rig without toes is taken to be, in metres.
const TOELESS_FOOT_M: f32 = 0.12;
/// How far a foothold may move along the foot to find level ground, in metres, and its step.
const FOOTHOLD_REACH_M: f32 = 0.16;
const FOOTHOLD_STEP_M: f32 = 0.01;
/// How far back a foothold may move to keep a step within one riser of the other foot (a tread
/// and a half), in metres.
const FOOTHOLD_BACK_REACH_M: f32 = 0.48;
/// How much of an arm's swing and elbow bend a slowed gait lets go, per share of stride lost,
/// and the most it lets go: a climber's arms swing less and hang straighter.
const ARM_RELAX_PER_SLOWDOWN: f32 = 1.2;
const ARM_RELAX_MOST: f32 = 0.7;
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

/// How high above its lowest point in a clip an ankle may stand, as a share of hip height, and
/// still count as planted.
const PLANTED_LIFT_SHARE: f32 = 0.06;
/// How fast a planted ankle of a walk played in place may still move forward, as a share of the
/// walk's planted speed (a planted foot slides back; a swinging one moves forward).
const PLANTED_FORWARD_SHARE: f32 = 0.1;
/// How fast an ankle the ground holds slides back at the least in a walk played in place, as a
/// share of the walk's planted speed. A held ankle slides back as fast as the ground passes;
/// one that slides back slower is coming down onto the ground or rolling up off it over the
/// ball of its foot, and is the animation's to carry, not the ground's to hold.
const HELD_BACK_SHARE: f32 = 0.75;
/// How fast a planted ankle of a motion played where it stands may still move across the
/// ground, in hip heights a second: faster, the foot is stepping or shuffling, however low.
const PLANTED_DRIFT_SHARE_PER_S: f32 = 0.5;
/// How long the quick step takes that lets go of a lock the animation has left behind, in
/// seconds.
const CORRECTIVE_STEP_S: f32 = 0.25;
/// The shortest swing that lifts by the whole step clearance, in seconds: a shorter one (a
/// foot a move shifts for a frame or two) lifts by as much less.
// TODO(DEV-12): a test of its own (a two-frame swing lifts less than a step's); the battle mix
// test covers it today (README "Refinements owed").
const FULL_CLEARANCE_SWING_S: f32 = 0.2;
/// How long a foot that a swing cut short puts down takes to come down to its planted
/// height, in seconds.
const LANDING_S: f32 = 0.15;
/// How long the engine takes to let go of the feet of a body that leaves them, and to take
/// them up again, in seconds.
pub const FEET_HANDOVER_S: f32 = 0.25;

/// Where a foot is in its step: planted, or swinging toward its next plant (progress 0 to 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FootPhase {
    Stance { progress: f32 },
    Swing { progress: f32 },
}

impl FootPhase {
    pub fn is_stance(self) -> bool {
        matches!(self, Self::Stance { .. })
    }
}

/// Both feet's phases.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FootPhases {
    pub left: FootPhase,
    pub right: FootPhase,
}

impl FootPhases {
    /// Both feet planted.
    pub const STANDING: Self = Self {
        left: FootPhase::Stance { progress: 0.0 },
        right: FootPhase::Stance { progress: 0.0 },
    };
}

/// Each of `poses`' foot phases, read from the motion itself, for clips that come without
/// phases (imported ones). A foot is planted while its ankle stays within a small lift of its
/// lowest point across the poses and, in a walk played in place along +Z (`planted_speed_m_s`,
/// its ground speed), while it slides back rather than swings forward; in a motion played
/// where it stands (no planted speed), while it moves across the ground slower than half a hip
/// height a second (a faster foot steps or shuffles, however low). Each stance or swing
/// runs its progress from 0 to 1 over its frames, `frame_s` apart; `looping` poses (the last the
/// first again) wrap a stance or swing across the seam. A foot that never lifts or moves (an
/// idle, a strike from set feet) stands throughout.
pub fn foot_phases_of_poses(
    poses: &[StandardPose],
    proportions: &BodyProportions,
    frame_s: f32,
    planted_speed_m_s: Option<f32>,
    looping: bool,
) -> Vec<FootPhases> {
    let most_forward_share = PLANTED_FORWARD_SHARE;
    phases_of_poses(
        poses,
        proportions,
        frame_s,
        planted_speed_m_s,
        looping,
        most_forward_share,
    )
}

/// As [`foot_phases_of_poses`] for a walk or run played in place at `planted_speed_m_s`, but a
/// foot counts as planted only while the ground holds its ankle: while the ankle slides back
/// about as fast as the ground passes. The start of a stance (the foot still coming down) and
/// its end (the heel rolling up onto the toes, the ankle carried forward over them) are not
/// held. These are the phases a foot placement locks an ankle by: an ankle locked through
/// its roll is left behind by the body, its leg pulled straight.
pub(crate) fn ankle_holds_of_poses(
    poses: &[StandardPose],
    proportions: &BodyProportions,
    frame_s: f32,
    planted_speed_m_s: f32,
) -> Vec<FootPhases> {
    phases_of_poses(
        poses,
        proportions,
        frame_s,
        Some(planted_speed_m_s),
        true,
        -HELD_BACK_SHARE,
    )
}

/// [`foot_phases_of_poses`], with the fastest a planted ankle of a walk played in place may
/// move forward as a share of the walk's planted speed (negative: the least it slides back).
fn phases_of_poses(
    poses: &[StandardPose],
    proportions: &BodyProportions,
    frame_s: f32,
    planted_speed_m_s: Option<f32>,
    looping: bool,
    most_forward_share: f32,
) -> Vec<FootPhases> {
    let lift_m = PLANTED_LIFT_SHARE * proportions.hip_height_m();
    let count = poses.len();
    // The frame after `frame`, wrapping a loop past its repeated last frame; `None` at the end
    // of a clip that does not loop.
    let next_of = |frame: usize| match frame + 1 {
        next if next < count => Some(next),
        _ if looping && count > 1 => Some(1),
        _ => None,
    };
    let side_phases = |ankle: StandardBone| {
        let ankles: Vec<Vec3> = poses
            .iter()
            .map(|pose| proportions.joint_positions(pose)[ankle.index()])
            .collect();
        let lowest = ankles.iter().map(|at| at.y).fold(f32::INFINITY, f32::min);
        let planted: Vec<bool> = (0..count)
            .map(|frame| {
                let low = ankles[frame].y - lowest <= lift_m;
                let sliding_back = match (planted_speed_m_s, frame_s > 0.0) {
                    (Some(speed_m_s), true) if speed_m_s > 0.0 => {
                        let (from, to) = match next_of(frame) {
                            Some(next) => (frame, next),
                            None => (frame.saturating_sub(1), frame),
                        };
                        let forward_m_s = (ankles[to].z - ankles[from].z) / frame_s;
                        forward_m_s <= most_forward_share * speed_m_s
                    }
                    (None, true) => {
                        let (from, to) = match next_of(frame) {
                            Some(next) => (frame, next),
                            None => (frame.saturating_sub(1), frame),
                        };
                        let moved = ankles[to] - ankles[from];
                        let across_m_s = Vec3::new(moved.x, 0.0, moved.z).length() / frame_s;
                        across_m_s <= PLANTED_DRIFT_SHARE_PER_S * proportions.hip_height_m()
                    }
                    _ => true,
                };
                low && sliding_back
            })
            .collect();
        phase_runs(&planted, looping)
    };
    let left = side_phases(StandardBone::LeftFoot);
    let right = side_phases(StandardBone::RightFoot);
    left.into_iter()
        .zip(right)
        .map(|(left, right)| FootPhases { left, right })
        .collect()
}

/// Turns each frame's planted flag into a phase whose progress runs 0 to 1 across its run of
/// frames; `looping` runs wrap from the last frame (the first again) to the first.
fn phase_runs(planted: &[bool], looping: bool) -> Vec<FootPhase> {
    // A looping clip's last frame repeats its first; runs are found over the frames before it.
    let cycle = if looping && planted.len() > 1 {
        planted.len() - 1
    } else {
        planted.len()
    };
    let mut phases = vec![FootPhase::Stance { progress: 0.0 }; planted.len()];
    if cycle == 0 {
        return phases;
    }
    // Start at a change of phase so no run is cut in two (any frame when nothing changes).
    let start = if looping {
        (0..cycle)
            .find(|&frame| planted[frame] != planted[(frame + cycle - 1) % cycle])
            .unwrap_or(0)
    } else {
        0
    };
    let mut offset = 0;
    while offset < cycle {
        let first = (start + offset) % cycle;
        let mut length = 1;
        while offset + length < cycle
            && planted[(start + offset + length) % cycle] == planted[first]
        {
            length += 1;
        }
        for step in 0..length {
            let progress = step as f32 / length as f32;
            phases[(start + offset + step) % cycle] = if planted[first] {
                FootPhase::Stance { progress }
            } else {
                FootPhase::Swing { progress }
            };
        }
        offset += length;
    }
    if cycle < planted.len() {
        phases[cycle] = phases[0];
    }
    phases
}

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
struct FootState {
    was_planted: bool,
    lock: Option<Vec3>,
    /// How far the foothold moved the lock from where the animation planted the foot.
    lock_shift: Vec3,
    swing_start_ground_y: f32,
    /// How long ago the swing was first seen, in seconds, and its progress then.
    swing_elapsed_s: f32,
    swing_seen_from: f32,
    /// How far (across the ground) the last planted ankle stood from the animated one when the
    /// swing began; the swing follows the animation and lets this go over its course.
    swing_offset: Vec3,
    /// The swing's progress a frame ago and the share of `swing_offset` it still held then,
    /// and how far over the swing's own height the ankle stood as the swing began again in
    /// the air: a swing begun again goes on from where the foot is.
    swing_progress: f32,
    swing_held: f32,
    swing_over_m: f32,
    /// How far the swinging ankle still stood from where it would land, at the last frame of
    /// its swing: a swing cut short lands there, not on the animation's place.
    swing_residual: Vec3,
    /// The quick step under way that lets go of a lock the animation left behind: where the
    /// ankle stood as it began and how long ago, in seconds.
    step: Option<(Vec3, f32)>,
    last_ground_y: f32,
    /// The animated ankle's height over the root while last planted: how high the ankle stands
    /// over its sole.
    stance_height: f32,
    pitch_rad: f32,
    roll_rad: f32,
    /// How far into its swing the foot was as the swing began: a move that cuts into another
    /// may lift a foot in the middle of its swing, and the swing then eases from there.
    swing_from: f32,
    /// How high the ankle was planned a frame ago.
    last_target_y: Option<f32>,
    /// How far over its planted height the ankle stood as a swing cut short put it down, and
    /// how long ago, in seconds: it comes down over [`LANDING_S`], never in one frame.
    landing: Option<(f32, f32)>,
}

/// The per-figure solver (see the module).
#[derive(Debug, Clone, PartialEq)]
pub struct FootPlacementEngine {
    config: FootPlacementConfig,
    pelvis_offset_m: f32,
    pelvis_velocity: f32,
    lean_rad: f32,
    lean_velocity: f32,
    feet: [FootState; 2],
    /// Each knee's pole a frame ago, left then right.
    poles: [Option<Vec3>; 2],
    started: bool,
    /// How much of the placement shows, 0 (the pose as animated: a body off its feet) to 1;
    /// `None` before the first frame.
    held_share: Option<f32>,
    /// How high the rig's ankle and toe joints stand over the ground at rest, in the rig's
    /// own units: its sole. Read from the rig on the first frame.
    sole: Option<(f32, f32)>,
    /// The figure's size this frame: its hip height in the world over the standard figure's.
    size: f32,
}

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

/// One leg's nodes and side.
struct LegNodes {
    side: LegSide,
    upper: usize,
    lower: usize,
    foot: usize,
    toes: Option<usize>,
}

fn leg_nodes(profile: &RigProfile, side: LegSide) -> Option<LegNodes> {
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
struct Plan {
    target: Vec3,
    ground: SurfaceHit,
    planted: bool,
    tilt_weight: f32,
    animated_ankle: Vec3,
    /// How far a planted foot's foothold moved it from where the animation planted it.
    foothold_shift: Vec3,
}

impl FootPlacementEngine {
    pub fn new(config: FootPlacementConfig) -> Self {
        Self {
            config,
            pelvis_offset_m: 0.0,
            pelvis_velocity: 0.0,
            lean_rad: 0.0,
            lean_velocity: 0.0,
            feet: [FootState::default(); 2],
            poles: [None; 2],
            started: false,
            held_share: None,
            sole: None,
            size: 1.0,
        }
    }

    /// Forgets locks, tilts and the pelvis spring (after a teleport or a cut).
    pub fn reset(&mut self) {
        *self = Self::new(self.config);
    }

    pub fn pelvis_offset_m(&self) -> f32 {
        self.pelvis_offset_m
    }

    /// Places the feet of `frame`'s pose on its terrain, writing the rig's node `locals` and
    /// rig-space `worlds` (see the module). A rig without both legs is left as animated.
    pub fn solve(
        &mut self,
        frame: FootPlacementFrame<'_>,
        locals: &mut Vec<Transform>,
        worlds: &mut Vec<Mat4>,
    ) -> FootPlacementReport {
        let dt_s = if frame.dt_s.is_finite() {
            frame.dt_s.clamp(0.0, 0.1)
        } else {
            0.0
        };
        let placed = frame.figure_placed;
        let scale = Vec3::new(placed.0[0], placed.0[1], placed.0[2])
            .length()
            .max(1e-4);
        let (Some(left), Some(right)) = (
            leg_nodes(frame.profile, LegSide::Left),
            leg_nodes(frame.profile, LegSide::Right),
        ) else {
            frame.profile.pose_locals(frame.rig, frame.pose, locals);
            frame.rig.world_matrices(locals, worlds);
            return self.untouched(&placed, worlds, frame.terrain);
        };
        if self.sole.is_none() {
            self.sole = Some(sole_heights(frame.rig, frame.profile).unwrap_or((0.0, 0.0)));
        }
        let hip_height_world_m = frame.profile.hip_height_m() * scale;
        let size = hip_height_world_m / FIGURE_HIP_HEIGHT_M;
        frame.profile.pose_locals(frame.rig, frame.pose, locals);
        frame.rig.world_matrices(locals, worlds);
        // A body off its feet is let go of over the hand-over, and taken up again as slowly.
        let goal = if frame.off_feet { 0.0 } else { 1.0 };
        let was = self.held_share.unwrap_or(goal);
        let most = dt_s / FEET_HANDOVER_S;
        let held_share = was + (goal - was).clamp(-most, most);
        self.held_share = Some(held_share);
        if held_share <= 0.0 {
            // Wholly let go: the feet are planted afresh when the body is back on them.
            let sole = self.sole;
            self.reset();
            self.sole = sole;
            self.held_share = Some(0.0);
            return self.untouched(&placed, worlds, frame.terrain);
        }
        self.size = size;
        let animated = (held_share < 1.0).then(|| locals.clone());
        let root_y = placed.translation().y;
        let front = self.figure_front(&frame, &placed, worlds);
        let plans = [
            self.plan_foot(&frame, &left, 0, frame.phases.left, root_y, front, worlds),
            self.plan_foot(&frame, &right, 1, frame.phases.right, root_y, front, worlds),
        ];
        let (desired, ceiling) = self.pelvis_target(&placed, worlds, &[&left, &right], &plans);
        self.spring_pelvis(desired, dt_s);
        // The spring smooths, but a hip never waits on it to stay within reach of its foot.
        if self.pelvis_offset_m > ceiling {
            self.pelvis_offset_m = ceiling;
            self.pelvis_velocity = self.pelvis_velocity.min(0.0);
        }
        let mut lowered = frame.pose.clone();
        lowered.set_hips_travel(
            frame.pose.hips_travel()
                + Vec3::new(0.0, self.pelvis_offset_m / hip_height_world_m, 0.0),
        );
        frame.profile.pose_locals(frame.rig, &lowered, locals);
        frame.rig.world_matrices(locals, worlds);
        let mut reports = [None, None];
        for (index, (leg, plan)) in [(&left, &plans[0]), (&right, &plans[1])]
            .into_iter()
            .enumerate()
        {
            let hips_front = frame
                .profile
                .bone_front(StandardBone::Hips, worlds)
                .map_or(front, |hips_front| placed.transform_vector(hips_front));
            let pole = slewed(
                self.poles[index],
                knee_pole(
                    hips_front,
                    placed.transform_point(worlds[leg.upper].translation()),
                    placed.transform_point(worlds[leg.lower].translation()),
                    placed.transform_point(worlds[leg.foot].translation()),
                    plan.target,
                ),
                dt_s,
            );
            self.poles[index] = Some(pole);
            solve_two_bone_leg_ik(
                frame.rig,
                frame.profile,
                locals,
                worlds,
                &placed,
                plan.target,
                pole,
                LegIkConfig {
                    side: leg.side,
                    max_reach_share: self.config.max_reach_share,
                    ..LegIkConfig::default()
                },
            );
            let (pitch, roll) = self.tilt_foot(&frame, leg, index, plan, front, dt_s, locals);
            frame.rig.world_matrices(locals, worlds);
            let ankle = placed.transform_point(worlds[leg.foot].translation());
            reports[index] = Some(FootReport {
                target_ankle: plan.target,
                ground: plan.ground,
                planted: plan.planted,
                ankle_pitch_rad: pitch,
                ankle_roll_rad: roll,
                ik_error_m: (ankle - plan.target).length(),
            });
        }
        self.balance_trunk(&frame, &placed, front, dt_s, locals, worlds);
        self.started = true;
        if let Some(animated) = animated {
            let share = smoothstep(held_share);
            for (local, animated) in locals.iter_mut().zip(&animated) {
                local.translation = animated.translation.lerp(local.translation, share);
                local.rotation = animated.rotation.slerp(local.rotation, share).normalized();
            }
            frame.rig.world_matrices(locals, worlds);
            // A body taken up again comes down onto the ground, never through it: a foot
            // the animation still carries lower than this rig's sole stands is held there.
            if !frame.off_feet {
                for leg in [&left, &right] {
                    self.hold_over_ground(&frame, leg, front, locals, worlds);
                }
            }
        }
        let [Some(left_report), Some(right_report)] = reports else {
            return self.untouched(&placed, worlds, frame.terrain);
        };
        let planted: Vec<f32> = plans
            .iter()
            .filter(|plan| plan.planted)
            .map(|plan| plan.foothold_shift.dot(front))
            .collect();
        let foothold_lag_m = if planted.is_empty() {
            0.0
        } else {
            planted.iter().sum::<f32>() / planted.len() as f32
        };
        FootPlacementReport {
            pelvis_offset_m: self.pelvis_offset_m,
            trunk_lean_rad: self.lean_rad,
            foothold_lag_m,
            left: left_report,
            right: right_report,
        }
    }

    /// Raises a foot of the pose in `locals` and `worlds` that stands lower over the ground
    /// than the rig's own sole does at rest (its ankle, or its toe joint) by as much: the
    /// leg folds, the foot keeps its turn.
    fn hold_over_ground(
        &self,
        frame: &FootPlacementFrame<'_>,
        leg: &LegNodes,
        front: Vec3,
        locals: &mut [Transform],
        worlds: &mut [Mat4],
    ) {
        let placed = frame.figure_placed;
        let scale = Vec3::new(placed.0[0], placed.0[1], placed.0[2]).length();
        let (ankle_rest_m, toe_rest_m) = self.sole.unwrap_or((0.0, 0.0));
        let point = |node: usize| placed.transform_point(worlds[node].translation());
        let under = |at: Vec3, rest_m: f32| {
            frame.terrain.sample(at.x, at.z).height_y_m + rest_m * scale - at.y
        };
        let ankle = point(leg.foot);
        let sunk_m = leg
            .toes
            .map_or(0.0, |toes| under(point(toes), toe_rest_m))
            .max(under(ankle, ankle_rest_m));
        if sunk_m <= 0.0 {
            return;
        }
        let target = ankle + Vec3::new(0.0, sunk_m, 0.0);
        let hips_front = frame
            .profile
            .bone_front(StandardBone::Hips, worlds)
            .map_or(front, |hips_front| placed.transform_vector(hips_front));
        let pole = knee_pole(
            hips_front,
            point(leg.upper),
            point(leg.lower),
            ankle,
            target,
        );
        solve_two_bone_leg_ik(
            frame.rig,
            frame.profile,
            locals,
            worlds,
            &placed,
            target,
            pole,
            LegIkConfig {
                side: leg.side,
                max_reach_share: self.config.max_reach_share,
                ..LegIkConfig::default()
            },
        );
    }

    /// The figure's horizontal front in the world.
    fn figure_front(&self, frame: &FootPlacementFrame<'_>, placed: &Mat4, worlds: &[Mat4]) -> Vec3 {
        let front = frame
            .profile
            .bone_front(StandardBone::Hips, worlds)
            .map_or(Vec3::new(0.0, 0.0, 1.0), |front| {
                placed.transform_vector(front)
            });
        Vec3::new(front.x, 0.0, front.z)
            .normalized()
            .unwrap_or(Vec3::new(0.0, 0.0, 1.0))
    }

    #[allow(clippy::too_many_arguments, reason = "one foot's inputs")]
    fn plan_foot(
        &mut self,
        frame: &FootPlacementFrame<'_>,
        leg: &LegNodes,
        index: usize,
        phase: FootPhase,
        root_y: f32,
        front: Vec3,
        worlds: &[Mat4],
    ) -> Plan {
        let placed = frame.figure_placed;
        let animated = placed.transform_point(worlds[leg.foot].translation());
        let size = self.size;
        let toe = leg
            .toes
            .map_or(animated + front * (TOELESS_FOOT_M * size), |toes| {
                placed.transform_point(worlds[toes].translation())
            });
        // Stride warping: the foot's distance ahead of or behind the hips scales with the stride.
        let hips = frame
            .profile
            .node(StandardBone::Hips)
            .map_or(animated, |hips| {
                placed.transform_point(worlds[hips].translation())
            });
        let stride_scale = if frame.stride_scale.is_finite() {
            frame.stride_scale.clamp(0.1, 2.0)
        } else {
            1.0
        };
        let ankle = animated + front * ((animated - hips).dot(front) * (stride_scale - 1.0));
        let toe = toe + (ankle - animated);
        // An ankle stands no lower over the ground than the rig's own does at rest, and its
        // toes no lower than theirs (a foot the animation points down is carried higher by as
        // much): a motion made on a body of other proportions never puts this one's sole
        // under the floor.
        let scale = Vec3::new(placed.0[0], placed.0[1], placed.0[2]).length();
        let (ankle_rest_m, toe_rest_m) = self.sole.unwrap_or((0.0, 0.0));
        let height = (ankle.y - root_y)
            .max(ankle_rest_m * scale)
            .max(toe_rest_m * scale - (toe.y - ankle.y));
        // A walking step climbs or drops at most this far from the other foot's planted
        // ground: one tread a step. A run in flight takes the treads its stride carries it over.
        let point = |node: usize| placed.transform_point(worlds[node].translation());
        let leg_length = (point(leg.lower) - point(leg.upper)).length()
            + (point(leg.foot) - point(leg.lower)).length();
        let other = self.feet[1 - index];
        let rise = (self.started && other.was_planted).then_some(StepRise {
            from_y: other.last_ground_y,
            most_m: leg_length * self.config.max_step_rise_share,
        });
        let dt_s = if frame.dt_s.is_finite() {
            frame.dt_s.clamp(0.0, 0.1)
        } else {
            0.0
        };
        let other_steps = other.step.is_some();
        let across = |offset: Vec3| Vec3::new(offset.x, 0.0, offset.z);
        let state = &mut self.feet[index];
        let (target, ground, planted, tilt_weight) = match phase {
            FootPhase::Stance { .. } => {
                // A foot lands where its swing brought it: on the animation's place (and the
                // foothold found for it), less what a swing cut short had not yet let go.
                let lock = match state.lock.filter(|_| state.was_planted) {
                    Some(lock) => lock,
                    None => {
                        let residual = if self.started && state.lock.is_none() {
                            state.swing_residual
                        } else {
                            Vec3::ZERO
                        };
                        state.lock_shift =
                            foothold_shift(frame.terrain, ankle, toe, front, rise, size);
                        state.step = None;
                        ankle + state.lock_shift + residual
                    }
                };
                // A lock lets go once the animation has drifted too far from it (the
                // foothold's own shift aside): the foot takes a quick step to where the
                // animation now stands, while the other foot is not taking one.
                let drift_m = across(lock - state.lock_shift - ankle).length();
                if state.step.is_none()
                    && drift_m > self.config.lock_release_m * size
                    && !other_steps
                {
                    state.step = Some((lock, 0.0));
                }
                let (lock, lift, stepping) = match state.step {
                    Some((from, since_s)) => {
                        let since_s = since_s + dt_s;
                        let progress = (since_s / CORRECTIVE_STEP_S).clamp(0.0, 1.0);
                        state.lock_shift =
                            foothold_shift(frame.terrain, ankle, toe, front, rise, size);
                        let goal = ankle + state.lock_shift;
                        let at = from + across(goal - from) * smoothstep(progress);
                        state.step = (progress < 1.0).then_some((from, since_s));
                        let arc = 4.0 * progress * (1.0 - progress);
                        (
                            at,
                            self.config.step_clearance_m * size * arc,
                            progress < 1.0,
                        )
                    }
                    None => (lock, 0.0, false),
                };
                state.lock = Some(lock);
                let mid = Vec3::new(
                    lock.x + (toe.x - ankle.x) * 0.5,
                    0.0,
                    lock.z + (toe.z - ankle.z) * 0.5,
                );
                let ground = frame.terrain.sample(mid.x, mid.z);
                let under = frame.terrain.sample(lock.x, lock.z);
                let toe_ground = frame
                    .terrain
                    .sample(lock.x + toe.x - ankle.x, lock.z + toe.z - ankle.z);
                let floor = under.height_y_m.max(toe_ground.height_y_m);
                let target = Vec3::new(lock.x, floor + height + lift, lock.z);
                (target, ground, !stepping, 1.0)
            }
            FootPhase::Swing { progress } => {
                let began = state.was_planted || !self.started;
                if began {
                    // A figure that starts in mid-swing lifts from the ground under that foot.
                    state.swing_start_ground_y = if self.started {
                        state.last_ground_y
                    } else {
                        frame.terrain.sample(ankle.x, ankle.z).height_y_m
                    };
                    state.swing_elapsed_s = -dt_s;
                    state.swing_seen_from = progress.clamp(0.0, 1.0);
                    state.swing_offset = match state.lock {
                        Some(lock) if self.started => {
                            Vec3::new(lock.x - ankle.x, 0.0, lock.z - ankle.z)
                        }
                        _ => Vec3::ZERO,
                    };
                    state.swing_from = if self.started {
                        progress.clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    state.swing_over_m = 0.0;
                }
                state.lock = None;
                state.step = None;
                let progress = progress.clamp(0.0, 1.0);
                // A swing that begins again while the foot is in the air (a move starts as a
                // foot steps) goes on from where the foot is: what the swing before still
                // held of its plant's place, and its height, are let go over the new one.
                let begun_again = !began && progress < state.swing_progress;
                if begun_again {
                    state.swing_offset = state.swing_offset * state.swing_held;
                    state.swing_from = progress;
                    state.swing_seen_from = progress;
                    state.swing_elapsed_s = -dt_s;
                }
                state.swing_progress = progress;
                // The foot follows the animation; what its last plant moved it by fades out,
                // and over the swing it heads for the level foothold it will land on, which
                // also sets how high it must lift.
                // A swing that began part of the way through lets go from there on.
                let since = if state.swing_from < 1.0 {
                    ((progress - state.swing_from) / (1.0 - state.swing_from)).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let held = 1.0 - smoothstep(since);
                state.swing_held = held;
                let followed = ankle + state.swing_offset * held;
                let followed_toe = toe + (followed - ankle);
                let shift =
                    foothold_shift(frame.terrain, followed, followed_toe, front, rise, size);
                let at = followed + shift * smoothstep(progress);
                state.swing_residual = across(at - (ankle + shift));
                let toe = toe + (at - ankle);
                let ankle = at;
                let (dest, dest_toe) = (followed + shift, followed_toe + shift);
                let here = frame.terrain.sample(ankle.x, ankle.z);
                let reach = (toe - ankle).normalized().unwrap_or(front);
                let reach = Vec3::new(reach.x, 0.0, reach.z)
                    .normalized()
                    .unwrap_or(front);
                let tip = toe + reach * (TOE_MARGIN_M * size);
                let at_toe = frame.terrain.sample(toe.x, toe.z);
                let at_tip = frame.terrain.sample(tip.x, tip.z);
                let ahead = frame.terrain.sample(dest.x, dest.z);
                let landing = ahead
                    .height_y_m
                    .max(frame.terrain.sample(dest_toe.x, dest_toe.z).height_y_m);
                let start = if self.started {
                    state.swing_start_ground_y
                } else {
                    here.height_y_m
                };
                let base = start + (landing - start) * smoothstep(progress);
                // The clearance is a step's, not a shuffle's: a swing over in less than
                // [`FULL_CLEARANCE_SWING_S`] (a foot a move shifts for a frame or two) lifts
                // by as much less, or its whole lift would come and go in a frame.
                // How long the swing is, by how far it has come since it was first seen; a
                // step's until it has come some way (a swing lifts nothing as it begins).
                state.swing_elapsed_s += dt_s;
                let come = progress - state.swing_seen_from;
                let swing_s = if come > 1e-3 {
                    state.swing_elapsed_s / come
                } else {
                    FULL_CLEARANCE_SWING_S
                };
                let clearance = self.config.step_clearance_m
                    * size
                    * smoothstep(swing_s / FULL_CLEARANCE_SWING_S);
                let peak = start.max(landing) + clearance;
                let arc_at = |progress: f32| 4.0 * progress * (1.0 - progress);
                let arc = (arc_at(progress) - arc_at(state.swing_from) * held).max(0.0);
                let lifted = base + (peak - base) * arc;
                let floor = here
                    .height_y_m
                    .max(at_toe.height_y_m)
                    .max(at_tip.height_y_m);
                // The animation's own lift carries the foot; the arc only adds what clearing the
                // higher ground needs over a standing ankle.
                let standing = if state.stance_height > 0.0 {
                    state.stance_height
                } else {
                    height
                };
                // The ground under the foot only bounds the sole, never adds the animation's
                // lift (a run's heel kick) on top of a higher tread.
                let y = (base + height).max(lifted + standing).max(floor + standing);
                if begun_again {
                    state.swing_over_m =
                        state.last_target_y.map_or(0.0, |was_y| was_y - y).max(0.0);
                }
                let y = y + state.swing_over_m * held;
                let tilt = smoothstep((progress - 0.5) / 0.5);
                (Vec3::new(ankle.x, y, ankle.z), ahead, false, tilt)
            }
        };
        // A foot on a quick step is in its stance still: only its report says it is off the
        // ground.
        let in_stance = phase.is_stance();
        let was_planted = state.was_planted;
        state.was_planted = in_stance;
        if in_stance {
            state.stance_height = height;
        }
        state.last_ground_y = if planted {
            target.y - height
        } else {
            state.last_ground_y
        };
        // A foot put down from the air (a swing cut short by a move that plants it) comes
        // down over a moment.
        let target = if in_stance {
            if !was_planted && self.started {
                let over_m = state.last_target_y.map_or(0.0, |was_y| was_y - target.y);
                state.landing = (over_m > 0.0).then_some((over_m, 0.0));
            }
            match state.landing {
                Some((over_m, since_s)) => {
                    let since_s = since_s + dt_s;
                    let left = 1.0 - smoothstep(since_s / LANDING_S);
                    state.landing = (since_s < LANDING_S).then_some((over_m, since_s));
                    target + Vec3::new(0.0, over_m * left, 0.0)
                }
                None => target,
            }
        } else {
            state.landing = None;
            target
        };
        state.last_target_y = Some(target.y);
        Plan {
            target,
            ground,
            planted,
            tilt_weight,
            animated_ankle: ankle,
            foothold_shift: if planted {
                state.lock_shift
            } else {
                Vec3::ZERO
            },
        }
    }

    /// The pelvis offset between the planted feet's heights, and the highest offset that keeps
    /// every planted hip within reach of its ankle.
    fn pelvis_target(
        &self,
        placed: &Mat4,
        worlds: &[Mat4],
        legs: &[&LegNodes; 2],
        plans: &[Plan; 2],
    ) -> (f32, f32) {
        // Only planted feet carry the body: a swinging foot out of reach stays out of reach
        // rather than pulling the pelvis down after it. The pelvis sits between its planted
        // feet's heights, as a climber straightens the lower leg and bends the upper one; the
        // ceiling below keeps the lower foot within reach.
        let offsets: Vec<f32> = plans
            .iter()
            .filter(|plan| plan.planted)
            .map(|plan| plan.target.y - plan.animated_ankle.y)
            .collect();
        // In flight the body follows the animation's own arc, at the legs' rates.
        let desired = if offsets.is_empty() {
            0.0
        } else {
            offsets.iter().sum::<f32>() / offsets.len() as f32
        };
        let mut ceiling = f32::MAX;
        for (leg, plan) in legs.iter().zip(plans).filter(|(_, plan)| plan.planted) {
            let hip = placed.transform_point(worlds[leg.upper].translation());
            let knee = placed.transform_point(worlds[leg.lower].translation());
            let length = (knee - hip).length() + (plan.animated_ankle - knee).length();
            let reach = length * self.config.max_reach_share;
            let across = Vec3::new(plan.target.x - hip.x, 0.0, plan.target.z - hip.z).length();
            let most_drop = (reach * reach - across * across).max(0.0).sqrt();
            ceiling = ceiling.min(plan.target.y + most_drop - hip.y);
        }
        let desired = if desired.is_finite() { desired } else { 0.0 };
        let ceiling = if ceiling.is_finite() {
            ceiling
        } else {
            f32::MAX
        };
        (desired.min(ceiling), ceiling)
    }

    fn spring_pelvis(&mut self, desired: f32, dt_s: f32) {
        if !self.started || dt_s <= 0.0 {
            self.pelvis_offset_m = desired;
            self.pelvis_velocity = 0.0;
            return;
        }
        let stiffness = self.config.pelvis_stiffness.max(1.0);
        let damping = 2.0 * stiffness.sqrt();
        let acceleration =
            stiffness * (desired - self.pelvis_offset_m) - damping * self.pelvis_velocity;
        self.pelvis_velocity = (self.pelvis_velocity + acceleration * dt_s).clamp(
            -self.config.pelvis_drop_m_s * self.size,
            self.config.pelvis_rise_m_s * self.size,
        );
        self.pelvis_offset_m += self.pelvis_velocity * dt_s;
    }

    /// Leans the trunk so the centre of mass moves over the uphill foot on a grade: the body's
    /// centre of mass (from segment masses) should stand `balance_grade_share` of its height
    /// times the grade's tangent ahead of where the animation (made on level ground) holds it,
    /// and the upper body, pivoting at the lower spine, carries it there. The lean follows on a
    /// critically damped spring; the head turns back by half of it to keep the eyes level, and
    /// the upper arms by all of it so they still hang and swing as animated.
    fn balance_trunk(
        &mut self,
        frame: &FootPlacementFrame<'_>,
        placed: &Mat4,
        front: Vec3,
        dt_s: f32,
        locals: &mut [Transform],
        worlds: &mut Vec<Mat4>,
    ) {
        let (Some(spine), Some(chest)) = (
            frame.profile.node(StandardBone::Spine),
            frame.profile.node(StandardBone::Chest),
        ) else {
            return;
        };
        let Some(mass) = body_mass(frame.profile, worlds, placed) else {
            return;
        };
        let hips = placed.transform_point(
            frame
                .profile
                .node(StandardBone::Hips)
                .map_or(Vec3::ZERO, |hips| worlds[hips].translation()),
        );
        let reach_m = GRADE_REACH_SHARE * frame.profile.hip_height_m() * mass.scale;
        let grade = ground_grade(frame.terrain, hips, front, reach_m);
        let com_height_m =
            mass.whole.y - frame.terrain.sample(mass.whole.x, mass.whole.z).height_y_m;
        let shift_m = self.config.balance_grade_share * com_height_m.max(0.0) * grade;
        let pivot = placed.transform_point(worlds[spine].translation());
        let lever_m = (mass.upper.y - pivot.y).max(0.05);
        let goal = (shift_m / (mass.upper_share * lever_m))
            .clamp(-1.0, 1.0)
            .asin()
            .clamp(
                -self.config.lean_back_limit_rad,
                self.config.lean_forward_limit_rad,
            );
        if !self.started || dt_s <= 0.0 {
            self.lean_rad = goal;
            self.lean_velocity = 0.0;
        } else {
            let stiffness = self.config.lean_stiffness.max(1.0);
            let acceleration =
                stiffness * (goal - self.lean_rad) - 2.0 * stiffness.sqrt() * self.lean_velocity;
            self.lean_velocity += acceleration * dt_s;
            self.lean_rad += self.lean_velocity * dt_s;
        }
        // Forward is a turn about the figure's right-to-left axis that carries up toward front.
        let axis = Vec3::UP
            .cross(front)
            .normalized()
            .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
        let placed_rotation = placed.rotation_quat();
        let turn_rig = |radians: f32| {
            (placed_rotation.inverse() * Quat::from_axis_angle(axis, radians) * placed_rotation)
                .normalized()
        };
        // The arms hang and swing under gravity, not with the trunk: each upper arm turns back
        // by the whole lean so it keeps the animation's swing in the world.
        let bone = |bone| frame.profile.node(bone);
        for (node, share) in [
            (Some(spine), 0.6),
            (Some(chest), 0.4),
            (bone(StandardBone::Head), -0.5),
            (bone(StandardBone::LeftUpperArm), -1.0),
            (bone(StandardBone::RightUpperArm), -1.0),
        ] {
            let Some(node) = node else {
                continue;
            };
            frame.rig.world_matrices(locals, worlds);
            let node_world = worlds[node].rotation_quat();
            let parent_world = frame
                .rig
                .parent(node)
                .map_or(Quat::IDENTITY, |parent| worlds[parent].rotation_quat());
            locals[node].rotation =
                (parent_world.inverse() * turn_rig(self.lean_rad * share) * node_world)
                    .normalized();
        }
        // A slowed gait swings its arms less and lets the elbows hang straighter.
        let stride_scale = if frame.stride_scale.is_finite() {
            frame.stride_scale
        } else {
            1.0
        };
        let relax = ((1.0 - stride_scale) * ARM_RELAX_PER_SLOWDOWN).clamp(0.0, ARM_RELAX_MOST);
        if relax > 0.0 {
            let arms = [
                (
                    StandardBone::LeftUpperArm,
                    StandardBone::LeftLowerArm,
                    StandardBone::LeftHand,
                ),
                (
                    StandardBone::RightUpperArm,
                    StandardBone::RightLowerArm,
                    StandardBone::RightHand,
                ),
            ];
            for (upper, lower, hand) in arms {
                let (Some(upper), Some(lower), Some(hand)) = (bone(upper), bone(lower), bone(hand))
                else {
                    continue;
                };
                let turn_toward =
                    |locals: &mut [Transform], worlds: &mut Vec<Mat4>, node: usize, turn: Quat| {
                        frame.rig.world_matrices(locals, worlds);
                        let parent_world = frame
                            .rig
                            .parent(node)
                            .map_or(Quat::IDENTITY, |parent| worlds[parent].rotation_quat());
                        locals[node].rotation =
                            (parent_world.inverse() * turn * worlds[node].rotation_quat())
                                .normalized();
                    };
                // The swing: the upper arm's pitch from hanging straight down, in the world.
                frame.rig.world_matrices(locals, worlds);
                let world = |node: usize| placed.transform_point(worlds[node].translation());
                let arm = world(lower) - world(upper);
                let pitch = arm.dot(front).atan2(-arm.y);
                turn_toward(locals, worlds, upper, turn_rig(pitch * relax));
                // The elbow: the forearm turns toward the upper arm's line.
                frame.rig.world_matrices(locals, worlds);
                let bone_at = |node: usize| worlds[node].translation();
                let (Some(upper_line), Some(forearm)) = (
                    (bone_at(lower) - bone_at(upper)).normalized(),
                    (bone_at(hand) - bone_at(lower)).normalized(),
                ) else {
                    continue;
                };
                let bend = forearm.dot(upper_line).clamp(-1.0, 1.0).acos();
                if let Some(hinge) = forearm.cross(upper_line).normalized() {
                    turn_toward(
                        locals,
                        worlds,
                        lower,
                        Quat::from_axis_angle(hinge, bend * relax),
                    );
                }
            }
        }
        frame.rig.world_matrices(locals, worlds);
    }

    /// Tilts `leg`'s foot toward its ground's normal, returning the applied pitch and roll.
    #[allow(clippy::too_many_arguments, reason = "one foot's inputs")]
    fn tilt_foot(
        &mut self,
        frame: &FootPlacementFrame<'_>,
        leg: &LegNodes,
        index: usize,
        plan: &Plan,
        front: Vec3,
        dt_s: f32,
        locals: &mut [Transform],
    ) -> (f32, f32) {
        let side = Vec3::UP
            .cross(front)
            .normalized()
            .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
        let normal = plan.ground.normal;
        let pitch_goal = (-normal.dot(front)).atan2(normal.y).clamp(
            -self.config.ankle_pitch_limit_rad,
            self.config.ankle_pitch_limit_rad,
        ) * plan.tilt_weight;
        let roll_goal = (-normal.dot(side)).atan2(normal.y).clamp(
            -self.config.ankle_roll_limit_rad,
            self.config.ankle_roll_limit_rad,
        ) * plan.tilt_weight;
        let state = &mut self.feet[index];
        let follow = if self.started && dt_s > 0.0 {
            1.0 - (-self.config.tilt_rate * dt_s).exp()
        } else {
            1.0
        };
        state.pitch_rad += (pitch_goal - state.pitch_rad) * follow;
        state.roll_rad += (roll_goal - state.roll_rad) * follow;
        let (pitch, roll) = (state.pitch_rad, state.roll_rad);
        let placed_rotation = frame.figure_placed.rotation_quat();
        let tilt_world = Quat::from_axis_angle(front, roll) * Quat::from_axis_angle(side, -pitch);
        let tilt_rig = (placed_rotation.inverse() * tilt_world * placed_rotation).normalized();
        let mut worlds = Vec::new();
        frame.rig.world_matrices(locals, &mut worlds);
        let foot_world = worlds[leg.foot].rotation_quat();
        let parent_world = frame
            .rig
            .parent(leg.foot)
            .map_or(Quat::IDENTITY, |parent| worlds[parent].rotation_quat());
        locals[leg.foot].rotation = (parent_world.inverse() * tilt_rig * foot_world).normalized();
        (pitch, roll)
    }

    fn untouched(
        &self,
        placed: &Mat4,
        worlds: &[Mat4],
        terrain: &dyn TerrainSurface,
    ) -> FootPlacementReport {
        let origin = placed.transform_point(worlds.first().map_or(Vec3::ZERO, Mat4::translation));
        let ground = terrain.sample(origin.x, origin.z);
        let foot = FootReport {
            target_ankle: origin,
            ground,
            planted: false,
            ankle_pitch_rad: 0.0,
            ankle_roll_rad: 0.0,
            ik_error_m: 0.0,
        };
        FootPlacementReport {
            pelvis_offset_m: 0.0,
            trunk_lean_rad: 0.0,
            foothold_lag_m: 0.0,
            left: foot,
            right: foot,
        }
    }
}

/// Where a foot with its ankle at `ankle` and toe joint at `toe` should move along its length
/// (across the ground) so its whole sole, heel to tip, stands on level ground: the nearest shift
/// within [`FOOTHOLD_REACH_M`] where the ground under the sole is one plane (one tread, one
/// ramp), none where it already is or no shift finds one. The margins, reaches and flatness
/// are the standard figure's times `size`, the figure's.
fn foothold_shift(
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
            let share = (offset - heel) / (tip - heel);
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

/// How far one step may climb or drop: from the other foot's ground, at most `most_m`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct StepRise {
    from_y: f32,
    most_m: f32,
}

/// A posed body's centres of mass in the world.
struct BodyMass {
    whole: Vec3,
    /// Everything above the lower spine (abdomen, thorax, head, arms).
    upper: Vec3,
    upper_share: f32,
    /// The figure's scale in the world.
    scale: f32,
}

/// The body's centres of mass from standard segment masses (see the constants), each segment's
/// at the middle of its bone; `None` without hips, spine and both legs.
fn body_mass(profile: &RigProfile, worlds: &[Mat4], placed: &Mat4) -> Option<BodyMass> {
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
    let mut upper = vec![
        ((spine + chest) * 0.5, ABDOMEN_MASS),
        ((chest + neck) * 0.5, THORAX_MASS),
        (head, HEAD_MASS),
    ];
    let mut lower = vec![(hips, PELVIS_MASS)];
    use StandardBone as B;
    for (arm, forearm, hand) in [
        (B::LeftUpperArm, B::LeftLowerArm, B::LeftHand),
        (B::RightUpperArm, B::RightLowerArm, B::RightHand),
    ] {
        upper.extend(mid(arm, forearm).map(|point| (point, UPPER_ARM_MASS)));
        upper.extend(mid(forearm, hand).map(|point| (point, FOREARM_MASS)));
        upper.extend(at(hand).map(|point| (point, HAND_MASS)));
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
        lower.push((mid(thigh, shank)?, THIGH_MASS));
        lower.push((mid(shank, foot)?, SHANK_MASS));
        lower.push((mid(foot, toes).or_else(|| at(foot))?, FOOT_MASS));
    }
    let centre = |parts: &[(Vec3, f32)]| {
        let mass: f32 = parts.iter().map(|(_, mass)| mass).sum();
        let sum = parts
            .iter()
            .fold(Vec3::ZERO, |sum, (point, mass)| sum + *point * *mass);
        (sum * (1.0 / mass.max(1e-6)), mass)
    };
    let (upper_at, upper_mass) = centre(&upper);
    let all: Vec<(Vec3, f32)> = upper.iter().chain(&lower).copied().collect();
    let (whole, whole_mass) = centre(&all);
    let scale = Vec3::new(placed.0[0], placed.0[1], placed.0[2])
        .length()
        .max(1e-4);
    Some(BodyMass {
        whole,
        upper: upper_at,
        upper_share: upper_mass / whole_mass.max(1e-6),
        scale,
    })
}
