//! A gait that follows planned footsteps over any ground. The footsteps come first: each one a
//! foothold the whole sole stands on (one tread, one slope; toes short of the next riser),
//! within what a step may climb, shorter and slower where it climbs, with the pace braking into
//! and easing out of a climb by inertia. The figure then follows them with its own walk or run:
//! one cycle of the clip, replayed a step at a time and warped so each foot lands on its
//! footstep. The hips keep the clip's place between the feet (so its balance, bob and sway),
//! raised step by step with the ground; each swing keeps the clip's arc, stretched between its
//! footholds and lifted over whatever lies under it; a planted foot stays where it was put,
//! rolling over its toes only as the clip does. The legs are solved to the feet with df-rig's
//! leg IK and everything above the legs plays the clip, leaned into the grade. On level ground
//! at the clip's own stride this is the clip itself with its feet pinned.
use std::cell::Cell;
use std::f32::consts::PI;

use df_rig::{
    KNEE_MAX_FLEXION_DEG, Mat4, Quat, Rig, RigProfile, StandardBone, StandardClip, StandardPose,
    Transform, Vec3,
};

use super::params::{HEAD_PITCH, Params, SIDES, SPINE_PITCH, Side};
use crate::body::{BodyProportions, FIGURE_HIP_HEIGHT_M};
use crate::foot_placement::{FootPhase, FootPhases, ankle_holds_of_poses, foot_phases_of_poses};
use crate::pacing::GaitPacerConfig;
use crate::rotation::smoothstep;
use crate::terrain::TerrainSurface;

/// How often [`GaitCycle::of_clip`] samples a clip, a second (the imported clips' rate), and
/// the last share of a cycle over which it closes a clip's loop.
const CLIP_SAMPLES_PER_S: f32 = 30.0;
const SEAM_SHARE: f32 = 0.25;
/// The most one step may climb or drop from the other foot's ground, as a share of the leg: a
/// walk takes a stair a tread at a time, a run may bound up two.
const STEP_RISE_SHARE: f32 = 0.5;
const RUN_STEP_RISE_SHARE: f32 = 0.6;
/// How much longer a step takes, and how much shorter it is, per leg length it climbs or drops.
const CLIMB_STEP_SLOWING: f32 = 1.1;
const RUN_CLIMB_STEP_SLOWING: f32 = 0.3;
const CLIMB_STEP_SHORTENING: f32 = 1.5;
const RUN_CLIMB_STEP_SHORTENING: f32 = 1.5;
/// How a slowed step shortens: its length goes with this power of its speed's share. A run
/// keeps its cadence (its stride takes most of a change of speed), and a walk driven over its
/// clip's speed quickens more than it lengthens (its legs are already near their reach).
const SPEED_STRIDE_POWER: f32 = 0.6;
const RUN_SPEED_STRIDE_POWER: f32 = 0.8;
const FAST_WALK_STRIDE_POWER: f32 = 0.2;
/// Each level of a walk's and of a run's speed, as shares of its clip's own (the stroll, the
/// walk and the brisk walk; the jog, the run and the sprint), and the most of its clip's speed
/// a gait is driven to.
const WALK_LEVEL_SHARES: [f32; 3] = [0.62, 1.0, 1.3];
const RUN_LEVEL_SHARES: [f32; 3] = [0.62, 1.0, 1.25];
const MOST_SPEED_SHARE: f32 = 1.35;
/// How fast a figure leaves and comes to a stand, as a share of its walk clip's speed (its
/// first and last steps), and how fast a paced figure gains and loses speed unless told, in
/// metres a second squared.
const STAND_SPEED_SHARE: f32 = 0.5;
const PACED_ACCELERATION_M_S2: f32 = 2.5;
const PACED_DECELERATION_M_S2: f32 = 3.5;
/// How many samples every cycle is laid out on inside a plan: the left foot lands at 0, the
/// right half way, so two gaits share one clock.
/// How far the hips give toward an even pace where the pace changes between steps (the body
/// sits back of its feet as it brakes and ahead of them as it gains): the share of the way
/// from where the clip has them as a foot lands to midway between the landings either side.
const HIPS_PACE_EASE_SHARE: f32 = 0.5;
/// How far from the fastest walk's speed to the slowest run's the walk turns into the run.
const GAIT_CHANGE_SHARE: f32 = 0.2;
/// How long a walk that came to a stand holds it, in seconds.
const STAND_SETTLE_S: f32 = 0.3;
/// The trunk's lean per metre a second squared the figure gains (back as it brakes) and per
/// metre a second a run goes over the fastest walk, in degrees, and the most of the first.
const LEAN_PER_ACCEL_DEG: f32 = 3.0;
const MOST_ACCEL_LEAN_DEG: f32 = 11.0;
/// Likewise back against braking (a braking runner sits back further than a starting one
/// leans in).
const LEAN_PER_BRAKING_DEG: f32 = 7.0;
const MOST_BRAKING_LEAN_DEG: f32 = 18.0;
const LEAN_PER_RUN_SPEED_DEG: f32 = 2.0;
/// The trunk's further lean per share a run's effort goes over the run clip's speed, in degrees
/// (a sprint drives forward; a run at the clip's pace does not).
const LEAN_PER_SPRINT_SHARE_DEG: f32 = 28.0;
/// How many steps from where a walk stops its steps start sharing what is left of the way, and
/// how much longer than a step here one of them may be before another step is taken instead.
const STOP_SHARING_STEPS: f32 = 6.0;
const STOP_LONGER_STEP_SHARE: f32 = 0.25;
/// The share of a swing out of or into a stand over which the foot's lift eases.
const STAND_SWING_EASE_SHARE: f32 = 0.35;
/// How the arms' swing goes with the pace's share of the clip's speed (a power of it), the
/// least and the most of it, and the bones it turns.
const ARM_SWING_POWER: f32 = 0.7;
const LEAST_ARM_SWING_SHARE: f32 = 0.6;
const MOST_ARM_SWING_SHARE: f32 = 1.4;
/// How much wider the arms swing per share the effort goes over the clip's speed.
const FAST_ARM_SWING_GAIN: f32 = 1.6;
const ARM_BONES: [StandardBone; 6] = [
    StandardBone::LeftShoulder,
    StandardBone::LeftUpperArm,
    StandardBone::LeftLowerArm,
    StandardBone::RightShoulder,
    StandardBone::RightUpperArm,
    StandardBone::RightLowerArm,
];
const CANON_SAMPLES: usize = 32;
/// The least change of level that counts as a step up or down, how far the ground under a
/// sole may stray from one plane, how finely a stride is searched back for a foothold, and how
/// far the toes stop short of whatever rises ahead, in metres for the standard figure
/// ([`FIGURE_HIP_HEIGHT_M`] at the hips): a figure of another size has each by its own size
/// (see `Body::sized`).
const LEVEL_STEP_M: f32 = 0.02;
const SOLE_PLANE_M: f32 = 0.015;
const FOOTHOLD_SEARCH_M: f32 = 0.02;
const TOE_GAP_M: f32 = 0.02;
/// The shortest step and the longest a foot may reach for a foothold, as shares of the leg;
/// the sole's reach behind the ankle and past the
/// toe joint, as shares of the ankle-to-toe length.
const SHORTEST_STEP_SHARE: f32 = 0.2;
/// The least a foot lands aside of the way, as a share of the leg; the slope under which a
/// foothold is a level tread; and the most a planted foot's heel rises, in degrees.
const LEAST_STEP_WIDTH_SHARE: f32 = 0.035;
const LEVEL_TREAD_DEG: f32 = 2.0;
const MOST_HEEL_RISE_DEG: f32 = 55.0;
/// How near where it then stands a clip's ankle is, as a share of the leg, once it has landed.
const ARRIVED_SHARE: f32 = 0.05;
const LONGEST_STEP_SHARE: f32 = 0.9;
const HEEL_SHARE: f32 = 0.45;
const TIP_SHARE: f32 = 0.7;
/// How far behind the toe joint the ball of the foot reaches, as a share of the ankle-to-toe
/// length: what of a sole a tread shorter than it must carry.
const BALL_SHARE: f32 = 0.3;
/// A swinging sole's margin over anything under it, in metres for the standard figure (by
/// its size for another, like the distances above); how many shares of a swing's
/// time its lift is planned at, and over how many of them a lift eases in and out; and how
/// fast a foot stepping up starts across the ground, as a share of its even pace.
const SOLE_MARGIN_M: f32 = 0.03;
const LIFT_SAMPLES: usize = 24;
const LIFT_SPREAD: usize = 6;
/// How many finer places each side of a lift sample the sole is checked at.
const LIFT_FINER: i32 = 3;
const LATE_SWING_SHARE: f32 = 0.35;
/// The least of its height a shortened swing keeps.
const LEAST_SWING_HEIGHT_SHARE: f32 = 0.35;
/// A knee's hinge in its thigh's standard frame (a positive turn folds the shin back), and how
/// near straight a leg is posed, as a share of its full length.
const KNEE_AXIS: Vec3 = Vec3::new(1.0, 0.0, 0.0);
// Reserve a small amount of flexion at full reach. An overextended
// two-link leg otherwise snaps from straight into its swing in one frame.
const LEG_REACH_SHARE: f32 = 0.993;
/// How far a leg may reach, as a share of its length, and how the hips' drop to keep it there
/// is sampled and spread, in seconds; the most the hips drop, as a share of the leg.
const REACH_SHARE: f32 = 0.995;
/// Likewise in a run, whose legs never lock straight: at the speed its hips leave a planted
/// foot, a leg at its full reach is straight for one frame and bent the next.
const RUN_REACH_SHARE: f32 = 0.97;
const DROP_SAMPLE_S: f32 = 1.0 / 240.0;
const DROP_SPREAD_S: f32 = 0.2;
const MOST_DROP_SHARE: f32 = 0.3;
/// The trunk's lean per unit of grade, in degrees, and the foot pitch below which a planted
/// foot is simply flat.
const LEAN_PER_GRADE_DEG: f32 = 20.0;
const FLAT_FOOT_DEG: f32 = 3.0;
/// A level step shorter than this share of its stride is a stutter, shared out over the steps
/// before it unless that would shorten them below the second share.
const STUTTER_SHARE: f32 = 0.75;
const LEAST_SHARED_SCALE: f32 = 0.6;
/// How far either side of a footstep the ground under the hips eases from one slope to the
/// next, as a share of a step, and the shortest stride (as a share of the clip's) the hips'
/// dip between steps still shrinks to.
const HIPS_GROUND_EASE_SHARE: f32 = 0.5;
/// How far behind themselves the hips take their ground from, as a share of how far they are
/// behind a landing foot: the body rises onto a step after its foot is on it.
const HIPS_RISE_LAG_SHARE: f32 = 0.4;
const LEAST_BOB_STRIDE: f32 = 0.4;
/// How far one sample of a clip's hips may stand off its neighbours before it is taken for a
/// glitch, as a share of the hip height.
const SPIKE_SHARE: f32 = 0.015;

/// One cycle of a walk or run (two steps), sampled: the motion a [`ProceduralGait`] warps onto
/// its footsteps.
#[derive(Debug, Clone, PartialEq)]
pub struct GaitCycle {
    poses: Vec<StandardPose>,
    phases: Vec<FootPhases>,
    /// Each sample's feet as the ground holds their ankles: planted for the part of a stance
    /// the ankle does not roll through.
    holds: Vec<FootPhases>,
    frame_s: f32,
    speed_hip_heights_per_s: f32,
}

impl GaitCycle {
    /// A cycle from its `poses` and their foot `phases`, `frame_s` apart, the last the first
    /// again, played in place along +Z; `speed_hip_heights_per_s` is its ground speed.
    pub fn new(
        poses: Vec<StandardPose>,
        phases: Vec<FootPhases>,
        frame_s: f32,
        speed_hip_heights_per_s: f32,
    ) -> Self {
        Self {
            poses,
            holds: phases.clone(),
            phases,
            frame_s,
            speed_hip_heights_per_s,
        }
    }

    /// The cycle of `clip`, a looping walk or run played in place, sampled 30 times a second
    /// for a figure whose hips stand `hip_height_m` high; `None` for a clip with no planted
    /// speed (it does not walk). A clip whose last frame is not its first again (an imported
    /// walk cut a little off its loop) is closed: over the cycle's last quarter each bone
    /// turns the rest of the way round to where the cycle starts, so the loop has no seam.
    pub fn of_clip(clip: &StandardClip, hip_height_m: f32) -> Option<Self> {
        let speed = clip.planted_speed_hip_heights_per_s()?;
        let frames = (clip.duration_s() * CLIP_SAMPLES_PER_S).round().max(1.0) as usize;
        let frame_s = clip.duration_s() / frames as f32;
        let (first, last) = (
            clip.sample(0.0, false),
            clip.sample(clip.duration_s(), false),
        );
        let poses: Vec<_> = (0..=frames)
            .map(|frame| {
                let share = frame as f32 / frames as f32;
                let closed = smoothstep((share - (1.0 - SEAM_SHARE)) / SEAM_SHARE);
                if frame == frames || closed <= 0.0 {
                    return clip.sample(frame as f32 * frame_s, true);
                }
                let mut pose = clip.sample(frame as f32 * frame_s, false);
                for bone in StandardBone::ALL {
                    let round = first.rotation(bone) * last.rotation(bone).inverse();
                    let turned = Quat::IDENTITY.slerp(round, closed) * pose.rotation(bone);
                    pose.set_rotation(bone, turned.normalized());
                }
                let travel = (first.hips_travel() - last.hips_travel()) * closed;
                pose.set_hips_travel(pose.hips_travel() + travel);
                pose
            })
            .collect();
        let phases = foot_phases_of_poses(
            &poses,
            &BodyProportions::standard(hip_height_m),
            frame_s,
            Some(speed * hip_height_m),
            true,
        );
        let holds = ankle_holds_of_poses(
            &poses,
            &BodyProportions::standard(hip_height_m),
            frame_s,
            speed * hip_height_m,
        );
        Some(Self {
            holds,
            ..Self::new(poses, phases, frame_s, speed)
        })
    }

    /// Each sample's feet as the ground holds their ankles (the last the first again): of a
    /// cycle read from a clip, a foot is planted only while its ankle slides back with the
    /// ground, not while it comes down or rolls up onto its toes; of a cycle made with its
    /// phases, those phases. What a foot placement locks the ankles by.
    pub(crate) fn holds(&self) -> &[FootPhases] {
        &self.holds
    }

    /// How long the cycle takes at its own speed, in seconds.
    pub(crate) fn duration_s(&self) -> f32 {
        self.frame_s * (self.poses.len() - 1) as f32
    }

    /// The pose `share` of the way through the cycle (wrapping).
    pub(crate) fn pose(&self, share: f32) -> StandardPose {
        let at = share.rem_euclid(1.0) * (self.poses.len() - 1) as f32;
        let sample = (at.floor() as usize).min(self.poses.len() - 2);
        self.poses[sample].blend(&self.poses[sample + 1], at - sample as f32)
    }

    pub(crate) fn speed_hip_heights_per_s(&self) -> f32 {
        self.speed_hip_heights_per_s
    }

    /// The share of the cycle at which the left foot lands (the first sample it is planted
    /// at after one it swings at); `None` for a cycle whose left foot never lifts and lands.
    pub(crate) fn left_landing_share(&self) -> Option<f32> {
        let last = self.phases.len().checked_sub(1).filter(|last| *last > 0)?;
        let lands = |sample: usize| self.phases[sample % last].left.is_stance();
        (1..=last)
            .find(|&sample| lands(sample) && !lands(sample - 1))
            .map(|sample| sample as f32 / last as f32)
    }
}

/// How fast a figure goes: three levels of its walk (a stroll, a walk, a brisk walk) and three
/// of its run (a jog, a run, a sprint).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaceLevel {
    Walk1,
    Walk2,
    Walk3,
    Run1,
    Run2,
    Run3,
}

impl PaceLevel {
    /// Slowest first.
    pub const ALL: [Self; 6] = [
        Self::Walk1,
        Self::Walk2,
        Self::Walk3,
        Self::Run1,
        Self::Run2,
        Self::Run3,
    ];

    /// Whether it is a level of the run (not of the walk).
    pub fn runs(self) -> bool {
        matches!(self, Self::Run1 | Self::Run2 | Self::Run3)
    }

    /// Its speed as a share of its clip's own (the walk's or the run's).
    pub fn speed_share(self) -> f32 {
        match self {
            Self::Walk1 => WALK_LEVEL_SHARES[0],
            Self::Walk2 => WALK_LEVEL_SHARES[1],
            Self::Walk3 => WALK_LEVEL_SHARES[2],
            Self::Run1 => RUN_LEVEL_SHARES[0],
            Self::Run2 => RUN_LEVEL_SHARES[1],
            Self::Run3 => RUN_LEVEL_SHARES[2],
        }
    }
}

/// From `at_m` along the way on, the figure goes at `pace`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaceCue {
    pub at_m: f32,
    pub pace: PaceLevel,
}

/// The paces of a walk planned with [`ProceduralGait::plan_paced`], and how fast the figure
/// gains and loses speed between them, in metres a second squared.
#[derive(Debug, Clone, PartialEq)]
pub struct PacePlan {
    /// In any order; before the first the figure goes at the first's pace.
    pub cues: Vec<PaceCue>,
    pub acceleration_m_s2: f32,
    pub deceleration_m_s2: f32,
}

impl PacePlan {
    /// `cues` with a person's usual pick-up and braking.
    pub fn new(cues: Vec<PaceCue>) -> Self {
        Self {
            cues,
            acceleration_m_s2: PACED_ACCELERATION_M_S2,
            deceleration_m_s2: PACED_DECELERATION_M_S2,
        }
    }
}

/// The speed to go at along the way, and the limits on changing it.
#[derive(Debug, Clone, PartialEq)]
struct Schedule {
    /// From how far along, which speed (metres a second), in order.
    targets: Vec<(f32, f32)>,
    acceleration_m_s2: f32,
    deceleration_m_s2: f32,
    /// Whether the figure starts from a stand and comes to one at the end of its way.
    standing: bool,
}

/// How a speed is walked: which gait (0 the first, 1 the second, between them a mix), how
/// long a step and how long it takes.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Gear {
    mix: f32,
    stride_m: f32,
    step_s: f32,
}

/// A value two gaits' tracks are mixed in.
trait Mix: Copy {
    fn mix(self, other: Self, share: f32) -> Self;
}

impl Mix for f32 {
    fn mix(self, other: Self, share: f32) -> Self {
        self + (other - self) * share
    }
}

impl Mix for Vec3 {
    fn mix(self, other: Self, share: f32) -> Self {
        self + (other - self) * share
    }
}

/// What to walk: from where, which way, how far, and how tall.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProceduralGaitSpec {
    /// Where the hips start over the ground, the heading (0 along +Z, turning toward +X) and
    /// how far the hips travel, in metres.
    pub start_xz: [f32; 2],
    pub heading_rad: f32,
    pub distance_m: f32,
    /// The figure's standing hip height in the world, in metres.
    pub hip_height_m: f32,
}

/// One frame of a [`ProceduralGait`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProceduralGaitFrame {
    /// The figure's placement: the posed rig's locals are under it.
    pub figure_placed: Mat4,
    /// Its translation (the figure's root), and its scale.
    pub root: Vec3,
    pub scale: f32,
    pub phases: FootPhases,
}

/// One planned footstep, for drawing or checking: where a sole stands and when.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GaitFootstep {
    pub left: bool,
    /// The heel and the tip of the sole on the ground.
    pub heel: Vec3,
    pub tip: Vec3,
    /// When the foot lands and when it lifts again, in seconds (the last never lifts).
    pub contact_s: f32,
    pub lift_s: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Footstep {
    /// How far along the way the ankle stands, the planted ankle, and the ground under it.
    along: f32,
    ankle: Vec3,
    ground_y: f32,
    /// The foot's pitch to lie on its ground (toes up an uphill slope: negative).
    slope_pitch: f32,
    side: Side,
    contact_s: f32,
    /// When it lifts again.
    off_s: f32,
    /// How high the swing that lands here lifts over the clip's own arc, in metres, at
    /// even shares of its time.
    lift: [f32; LIFT_SAMPLES + 1],
    /// The cycle's clock (in samples, never wrapping) as it lands.
    clock: f32,
    /// The gait it is stepped in (0 the first, 1 the second, between them a mix), and how much
    /// the figure stands there (1 at the start and the end of a walk from and to a stand).
    mix: f32,
    stand: f32,
}

/// What of a sole a foothold carries: all of it, or the ball of the foot and the toes (a foot
/// longer than the tread it stands on, its heel hanging behind the tread's edge).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Hold {
    Sole,
    Ball,
}

/// The rig's legs in the world at its standing scale.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Body {
    scale: f32,
    /// The figure's size: its hip height over the standard figure's.
    size: f32,
    /// The hips' rest position over the root, in the rig.
    hips_rest: Vec3,
    leg: f32,
    ankle_height: f32,
    /// The ankle-to-toe joint, and how far the sole reaches behind the ankle and past the toe.
    toe: Vec3,
    heel_m: f32,
    tip_m: f32,
    /// Each foot's and toes' rest orientation in the rig (flat on the ground, facing +Z).
    foot_rest: [Quat; 2],
    toes_rest: [Quat; 2],
    /// Each leg at rest in the rig: from the hip joint to the knee, and on to the ankle.
    thigh: [Vec3; 2],
    shin: [Vec3; 2],
}

/// The cycle's motion in metres: where the hips and ankles are at each sample, the figure
/// walking on along +Z at its ground speed (so a planted foot stays put), over ground at 0.
#[derive(Debug, Clone, PartialEq)]
struct Tracks {
    /// Samples a cycle (each track holds one more: the first again, a cycle on), their spacing
    /// in seconds, and how far a cycle walks.
    count: usize,
    frame_s: f32,
    cycle_m: f32,
    hips: Vec<Vec3>,
    ankles: [Vec<Vec3>; 2],
    /// Each hip joint from the hips.
    hip_joints: [Vec<Vec3>; 2],
    /// Each foot's pitch from flat (heel up positive).
    pitches: [Vec<f32>; 2],
    /// The sample each foot lands at, how many samples it then stands, and how many samples
    /// pass from its landing to the other foot's.
    landing: [usize; 2],
    stance: [f32; 2],
    half: [usize; 2],
    /// Where each foot settles while it stands: across the way (x), and how far along the
    /// way from where it lands (z).
    settled: [Vec3; 2],
    /// From where a foot settles to where the other next does, along the way (the two steps'
    /// mean: the figure steps evenly), and where the hips are from a foot as it lands.
    step_m: [f32; 2],
    landing_lead_m: f32,
    running: bool,
    /// The highest the hips stand in the cycle.
    hips_top: f32,
}

/// A planned walk over footsteps (see the module).
#[derive(Debug, Clone, PartialEq)]
pub struct ProceduralGait {
    spec: ProceduralGaitSpec,
    body: Body,
    /// Each gait's tracks and poses (a walk; a walk and a run), all on one layout
    /// ([`Tracks::canonical`]), and its clip's ground speed in metres a second.
    gaits: Vec<Tracks>,
    poses: Vec<Vec<StandardPose>>,
    speeds: Vec<f32>,
    /// The pose the figure stands in at the start and end of a paced walk.
    stand: Option<StandardPose>,
    /// Each gait's arms where they hang mid-swing (the middle of the cycle's turns).
    arms_mid: Vec<StandardPose>,
    schedule: Schedule,
    heading: Quat,
    front: Vec3,
    right: Vec3,
    origin: Vec3,
    steps: Vec<Footstep>,
    /// How far along the way the hips are as each footstep lands, and how fast they then go:
    /// between landings they ease from one to the next (their speed never jumps).
    hips_along: Vec<f32>,
    hips_speed: Vec<f32>,
    /// How far the hips come down, sampled every [`DROP_SAMPLE_S`], so every leg reaches.
    hips_drop: Vec<f32>,
    duration_s: f32,
}

/// A foot at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
struct FootAt {
    ankle: Vec3,
    /// The foot's and the toes' pitch (heel up positive).
    pitch: f32,
    toes_pitch: f32,
    phase: FootPhase,
}

/// A pose with each arm bone at the middle of its turns over `cycle` (the rest pose elsewhere).
fn arms_middle(cycle: &[StandardPose]) -> StandardPose {
    let mut middle = StandardPose::REST;
    for bone in ARM_BONES {
        let first = cycle
            .first()
            .map_or(Quat::IDENTITY, |pose| pose.rotation(bone));
        let mut sum = [0.0_f32; 4];
        for pose in cycle {
            let turn = pose.rotation(bone);
            let sign = if turn.dot(first) < 0.0 { -1.0 } else { 1.0 };
            for (total, part) in sum.iter_mut().zip([turn.x, turn.y, turn.z, turn.w]) {
                *total += sign * part;
            }
        }
        let mean = Quat {
            x: sum[0],
            y: sum[1],
            z: sum[2],
            w: sum[3],
        };
        middle.set_rotation(bone, mean.normalized());
    }
    middle
}

impl ProceduralGait {
    /// Plans the walk of `spec` over `terrain` for `rig`, moving as `cycle` does; `None`
    /// without legs and hips, or when the cycle never lifts a foot.
    pub fn plan(
        rig: &Rig,
        profile: &RigProfile,
        spec: ProceduralGaitSpec,
        cycle: &GaitCycle,
        terrain: &dyn TerrainSurface,
    ) -> Option<Self> {
        let inertia = GaitPacerConfig::default();
        let schedule = Schedule {
            targets: vec![(f32::MIN, cycle.speed_hip_heights_per_s * spec.hip_height_m)],
            acceleration_m_s2: inertia.acceleration_m_s2,
            deceleration_m_s2: inertia.deceleration_m_s2,
            standing: false,
        };
        Self::planned(rig, profile, spec, &[cycle], None, schedule, terrain)
    }

    /// Plans a walk of `spec` that starts from a stand (in the `stand` pose, its feet side by
    /// side at the start), goes at the paces of `pacing` (levels of the `walk` and `run`
    /// cycles, each change no faster than its acceleration and braking allow, the walk turning
    /// into the run in one step where a run is asked for) and comes to a stand at the end of
    /// its distance. `None` as [`Self::plan`].
    #[allow(clippy::too_many_arguments, reason = "one walk's inputs")]
    pub fn plan_paced(
        rig: &Rig,
        profile: &RigProfile,
        spec: ProceduralGaitSpec,
        walk: &GaitCycle,
        run: &GaitCycle,
        stand: &StandardPose,
        pacing: &PacePlan,
        terrain: &dyn TerrainSurface,
    ) -> Option<Self> {
        let speed = |pace: PaceLevel| {
            let cycle = if pace.runs() { run } else { walk };
            pace.speed_share() * cycle.speed_hip_heights_per_s * spec.hip_height_m
        };
        let mut targets: Vec<(f32, f32)> = pacing
            .cues
            .iter()
            .map(|cue| (cue.at_m, speed(cue.pace)))
            .collect();
        targets.sort_by(|one, other| one.0.total_cmp(&other.0));
        if targets.is_empty() {
            targets.push((f32::MIN, speed(PaceLevel::Walk2)));
        }
        let schedule = Schedule {
            targets,
            acceleration_m_s2: pacing.acceleration_m_s2.max(0.1),
            deceleration_m_s2: pacing.deceleration_m_s2.max(0.1),
            standing: true,
        };
        Self::planned(
            rig,
            profile,
            spec,
            &[walk, run],
            Some(stand),
            schedule,
            terrain,
        )
    }

    fn planned(
        rig: &Rig,
        profile: &RigProfile,
        spec: ProceduralGaitSpec,
        cycles: &[&GaitCycle],
        stand: Option<&StandardPose>,
        schedule: Schedule,
        terrain: &dyn TerrainSurface,
    ) -> Option<Self> {
        let body = Body::of(rig, profile, spec.hip_height_m)?;
        let (mut gaits, mut poses) = (Vec::new(), Vec::new());
        for cycle in cycles {
            let (tracks, canonical) =
                Tracks::of(rig, profile, cycle, &body, spec.hip_height_m)?.canonical(&cycle.poses);
            gaits.push(tracks);
            poses.push(canonical);
        }
        let arms_mid = poses.iter().map(|cycle| arms_middle(cycle)).collect();
        let heading = Quat::from_axis_angle(Vec3::UP, spec.heading_rad);
        let mut gait = Self {
            spec,
            body,
            gaits,
            poses,
            speeds: cycles
                .iter()
                .map(|cycle| cycle.speed_hip_heights_per_s * spec.hip_height_m)
                .collect(),
            stand: stand.cloned(),
            arms_mid,
            schedule,
            heading,
            front: heading.rotate(Vec3::new(0.0, 0.0, 1.0)),
            right: heading.rotate(Vec3::new(1.0, 0.0, 0.0)),
            origin: Vec3::new(spec.start_xz[0], 0.0, spec.start_xz[1]),
            steps: Vec::new(),
            hips_along: Vec::new(),
            hips_speed: Vec::new(),
            hips_drop: Vec::new(),
            duration_s: 0.0,
        };
        // Lay the footsteps at the speed asked for, find the pace each can be taken at, then
        // lay them again with every stride sized for the pace there (short steps into a climb
        // or out of a stand, growing again after).
        let full = gait.lay(terrain, &|along| gait.target_speed(along));
        let paces = gait.paces(&full, &|index| full[index].along - full[index - 1].along);
        // A stride is sized for the effort there (the pace it would be on the level): the
        // layout shortens it for what it climbs itself.
        let efforts: Vec<f32> = (0..full.len())
            .map(|index| paces[index] * gait.climb_slowing(&full, index))
            .collect();
        let pace_at = |along: f32| {
            let after = full.partition_point(|step| step.along < along);
            match (after.checked_sub(1), full.get(after)) {
                (Some(before), Some(next)) => {
                    let span = (next.along - full[before].along).max(1e-3);
                    let share = (along - full[before].along) / span;
                    efforts[before] + (efforts[after] - efforts[before]) * share
                }
                (None, _) => efforts[0],
                (Some(before), None) => efforts[before],
            }
        };
        gait.steps = gait.lay(terrain, &pace_at);
        if gait.steps.len() < 4 {
            return None;
        }
        gait.place_hips();
        gait.time_steps();
        gait.ease_hips();
        gait.pace_hips();
        gait.duration_s = if gait.schedule.standing {
            gait.steps[gait.steps.len() - 1].contact_s + STAND_SETTLE_S
        } else {
            gait.time_to_travel(spec.distance_m.max(0.0))
        };
        gait.lift_swings(terrain);
        gait.hips_drop = gait.reach_drop();
        Some(gait)
    }

    /// The speed asked for `along` the way, in metres a second.
    fn target_speed(&self, along: f32) -> f32 {
        let targets = &self.schedule.targets;
        let after = targets.partition_point(|&(from, _)| from <= along);
        targets[after.saturating_sub(1)].1
    }

    /// The gait a pace of `asked_m_s` is taken in: 0 the first, 1 the second (a run).
    fn gait_of(&self, asked_m_s: f32) -> f32 {
        if self.gaits.len() < 2 {
            return 0.0;
        }
        // A walk has no flight, so its legs cannot take a stride between its own and a
        // run's: the gait changes in one step, a little over the fastest walk.
        let top = WALK_LEVEL_SHARES[2] * self.speeds[0];
        let bottom = (RUN_LEVEL_SHARES[0] * self.speeds[1]).max(top + 1e-3);
        if asked_m_s <= top + GAIT_CHANGE_SHARE * (bottom - top) {
            0.0
        } else {
            1.0
        }
    }

    /// How the gait `mix` (0 or 1) is taken at `speed_m_s`: its stride and step time go with
    /// powers of the speed's share of the clip's.
    fn geared(&self, mix: f32, speed_m_s: f32) -> Gear {
        let gait = usize::from(mix > 0.5).min(self.gaits.len() - 1);
        let share = (speed_m_s / self.speeds[gait].max(1e-3)).clamp(0.05, MOST_SPEED_SHARE);
        let tracks = &self.gaits[gait];
        let power = if tracks.running {
            RUN_SPEED_STRIDE_POWER
        } else if share > 1.0 {
            FAST_WALK_STRIDE_POWER
        } else {
            SPEED_STRIDE_POWER
        };
        Gear {
            mix: gait as f32,
            stride_m: tracks.step_m[0] * share.powf(power),
            step_s: 0.5 * tracks.count as f32 * tracks.frame_s * share.powf(power - 1.0),
        }
    }

    /// How a step is taken where `asked_m_s` is the pace asked for and `speed_m_s` the pace it
    /// can be taken at: in the asked pace's gait (a figure asked to run runs, however a climb
    /// slows it), sized and timed for the speed.
    fn gear(&self, asked_m_s: f32, speed_m_s: f32) -> Gear {
        self.geared(self.gait_of(asked_m_s), speed_m_s)
    }

    /// A value of the gaits' tracks at `mix` (0 the first gait's, 1 the second's).
    fn mixed<T: Mix>(&self, mix: f32, of: impl Fn(&Tracks) -> T) -> T {
        let first = of(&self.gaits[0]);
        match self.gaits.get(1) {
            Some(second) if mix > 0.0 => first.mix(of(second), mix.min(1.0)),
            _ => first,
        }
    }

    /// How much of a run `mix` is (1 with a flight between steps).
    fn running(&self, mix: f32) -> f32 {
        self.mixed(mix, |tracks| if tracks.running { 1.0 } else { 0.0 })
    }

    /// Samples a cycle, on the plan's layout.
    fn count(&self) -> f32 {
        self.gaits[0].count as f32
    }

    /// The gait mix `share` of the way through the step after footstep `index` lands.
    fn mix_at(&self, index: usize, share: f32) -> f32 {
        self.steps[index]
            .mix
            .mix(self.steps[index + 1].mix, smoothstep(share))
    }

    /// How much the figure stands, likewise.
    fn stand_at(&self, index: usize, share: f32) -> f32 {
        self.steps[index]
            .stand
            .mix(self.steps[index + 1].stand, smoothstep(share))
    }

    /// The hips' speed along the way at `time_s`, in metres a second.
    pub fn speed_at(&self, time_s: f32) -> f32 {
        let along = |time_s: f32| (self.hips_at(time_s) - self.origin).dot(self.front);
        let (from, to) = (
            (time_s - 1.0 / 60.0).max(0.0),
            (time_s + 1.0 / 60.0).min(self.duration_s),
        );
        if to <= from {
            return 0.0;
        }
        (along(to) - along(from)) / (to - from)
    }

    /// The speed `pace` is walked at in this plan, in metres a second (a run's levels need a
    /// plan with a run: [`Self::plan_paced`]).
    pub fn pace_speed_m_s(&self, pace: PaceLevel) -> f32 {
        let gait = usize::from(pace.runs()).min(self.speeds.len() - 1);
        pace.speed_share() * self.speeds[gait]
    }

    /// The pace the figure is at or changing to at `time_s` (the one asked for where its hips
    /// are); `None` while it stands (before it steps out of a stand and once it has stepped
    /// into one).
    pub fn pace_at(&self, time_s: f32) -> Option<PaceLevel> {
        let (step, share, _) = self.clock_at(time_s);
        if self.stand_at(step, share) > 0.5 {
            return None;
        }
        let speed = self.target_speed((self.hips_at(time_s) - self.origin).dot(self.front));
        PaceLevel::ALL
            .into_iter()
            .filter(|pace| !pace.runs() || self.gaits.len() > 1)
            .min_by(|one, other| {
                (self.pace_speed_m_s(*one) - speed)
                    .abs()
                    .total_cmp(&(self.pace_speed_m_s(*other) - speed).abs())
            })
    }

    /// How long the walk takes to carry the hips its distance, in seconds.
    pub fn duration_s(&self) -> f32 {
        self.duration_s
    }

    /// The planned footsteps, in the order they land.
    pub fn footsteps(&self) -> impl Iterator<Item = GaitFootstep> + '_ {
        self.steps.iter().map(|step| {
            let ground = step.ankle - Vec3::UP * self.body.ankle_height;
            let along = Quat::from_axis_angle(self.right, step.slope_pitch).rotate(self.front);
            GaitFootstep {
                left: step.side == Side::Left,
                heel: ground - along * self.body.heel_m,
                tip: ground + along * (self.body.toe.z + self.body.tip_m),
                contact_s: step.contact_s,
                lift_s: (step.off_s < f32::MAX).then_some(step.off_s),
            }
        })
    }

    /// Poses the figure at `time_s`: writes the rig's node `locals` and `worlds` (under the
    /// returned placement).
    pub fn pose_at(
        &self,
        rig: &Rig,
        profile: &RigProfile,
        time_s: f32,
        locals: &mut Vec<Transform>,
        worlds: &mut Vec<Mat4>,
    ) -> ProceduralGaitFrame {
        let time_s = time_s.clamp(0.0, self.duration_s.max(0.0));
        let (step, share, clock) = self.clock_at(time_s);
        let body = &self.body;
        let (index, between) = self.gaits[0].sample(clock);
        let of = |gait: usize| self.poses[gait][index].blend(&self.poses[gait][index + 1], between);
        let mix = self.mix_at(step, share);
        let mut pose = of(0);
        if mix > 0.0 && self.poses.len() > 1 {
            pose = pose.blend(&of(1), mix.min(1.0));
        }
        // The arms swing with the stride: less at a pace slower than the clip's.
        // The body shows the effort: the pace this would be on the level, whatever a climb
        // leaves of it.
        let effort = |at: usize| {
            let at = at.min(self.steps.len() - 1);
            self.hips_speed[at] * self.climb_slowing(&self.steps, at)
        };
        let speed = effort(step) + (effort(step + 1) - effort(step)) * share;
        let clip_speed = match self.speeds.get(1) {
            Some(run) if mix > 0.0 => self.speeds[0].mix(*run, mix.min(1.0)),
            _ => self.speeds[0],
        };
        let swing = (speed / clip_speed.max(1e-3)).max(0.0);
        let swing = if swing > 1.0 {
            1.0 + FAST_ARM_SWING_GAIN * (swing - 1.0)
        } else {
            swing.powf(ARM_SWING_POWER)
        }
        .clamp(LEAST_ARM_SWING_SHARE, MOST_ARM_SWING_SHARE);
        for bone in ARM_BONES {
            let mid = match self.arms_mid.get(1) {
                Some(run) if mix > 0.0 => self.arms_mid[0]
                    .rotation(bone)
                    .slerp(run.rotation(bone), mix.min(1.0)),
                _ => self.arms_mid[0].rotation(bone),
            };
            pose.set_rotation(bone, pose.rotation(bone).slerp(mid, 1.0 - swing));
        }
        let standing = self.stand_at(step, share);
        if let Some(stand) = self.stand.as_ref().filter(|_| standing > 0.0) {
            pose = pose.blend(stand, standing);
        }
        // The clip's own body, leaned into the grade.
        let slope = |at: usize| {
            let (before, after) = (at.saturating_sub(1), (at + 1).min(self.steps.len() - 1));
            let run = (self.steps[after].along - self.steps[before].along).max(1e-3);
            (self.steps[after].ground_y - self.steps[before].ground_y) / run
        };
        let grade = slope(step) + (slope(step + 1) - slope(step)) * share;
        // It leans into gaining speed and back against losing it, and forward the faster it
        // runs.
        let gain = |at: usize| {
            let (before, after) = (at.saturating_sub(1), (at + 1).min(self.steps.len() - 1));
            let time = (self.steps[after].contact_s - self.steps[before].contact_s).max(1e-3);
            (self.hips_speed[after] - self.hips_speed[before]) / time
        };
        let gain = gain(step) + (gain(step + 1) - gain(step)) * share;
        let over = (speed - WALK_LEVEL_SHARES[2] * self.speeds[0]).max(0.0);
        let lean_deg = LEAN_PER_GRADE_DEG * grade.clamp(-0.3, 0.8)
            + (LEAN_PER_ACCEL_DEG * gain.max(0.0)).min(MOST_ACCEL_LEAN_DEG)
            + (LEAN_PER_BRAKING_DEG * gain.min(0.0)).max(-MOST_BRAKING_LEAN_DEG)
            + (LEAN_PER_RUN_SPEED_DEG * over
                + LEAN_PER_SPRINT_SHARE_DEG
                    * (speed / self.speeds[self.speeds.len() - 1].max(1e-3) - 1.0).max(0.0))
                * self.running(mix);
        let mut lean = Params::zero();
        lean.set(SPINE_PITCH, lean_deg);
        lean.set(HEAD_PITCH, -0.6 * lean_deg);
        let lean = lean.build();
        for bone in [
            StandardBone::Spine,
            StandardBone::Chest,
            StandardBone::UpperChest,
            StandardBone::Neck,
            StandardBone::Head,
        ] {
            pose.turn(bone, lean.rotation(bone));
        }
        pose.set_hips_travel(Vec3::ZERO);
        let hips = self.hips_at(time_s) - Vec3::UP * self.drop_at(time_s);
        let root = hips - self.heading.rotate(body.hips_rest * body.scale);
        let figure_placed = Transform {
            translation: root,
            rotation: self.heading,
            scale: Vec3::splat(body.scale),
        }
        .matrix();
        profile.pose_locals(rig, &pose, locals);
        rig.world_matrices(locals, worlds);
        let feet = SIDES.map(|side| self.foot_at(side, time_s));
        // Each leg reaches its foot by its hip and a pure hinge at its knee: the pose is one
        // the joint guard (`df_rig::enforce_humanoid_limits`) leaves as it is, so the foot
        // stays where it was planned.
        let hips_turn = pose.rotation(StandardBone::Hips);
        for (side, foot) in SIDES.into_iter().zip(feet) {
            let (upper_bone, lower_bone) = match side {
                Side::Left => (StandardBone::LeftUpperLeg, StandardBone::LeftLowerLeg),
                Side::Right => (StandardBone::RightUpperLeg, StandardBone::RightLowerLeg),
            };
            let Some(joint) = profile.node(upper_bone) else {
                continue;
            };
            let in_figure =
                self.heading.inverse().rotate(foot.ankle - root) * (1.0 / body.scale.max(1e-6));
            let (thigh_turn, fold) =
                body.leg_turn(side_index(side), in_figure - worlds[joint].translation());
            pose.set_rotation(upper_bone, (hips_turn.inverse() * thigh_turn).normalized());
            pose.set_rotation(lower_bone, Quat::from_axis_angle(KNEE_AXIS, fold));
        }
        profile.pose_locals(rig, &pose, locals);
        rig.world_matrices(locals, worlds);
        let pitched = |radians: f32| Quat::from_axis_angle(Vec3::new(1.0, 0.0, 0.0), radians);
        for (side, foot) in SIDES.into_iter().zip(feet) {
            let (foot_bone, toes_bone) = match side {
                Side::Left => (StandardBone::LeftFoot, StandardBone::LeftToes),
                Side::Right => (StandardBone::RightFoot, StandardBone::RightToes),
            };
            // The foot and toes face the way and pitch as planned, whatever the leg does.
            let index = side_index(side);
            let turns = [
                (foot_bone, pitched(foot.pitch) * body.foot_rest[index]),
                (toes_bone, pitched(foot.toes_pitch) * body.toes_rest[index]),
            ];
            for (bone, rotation) in turns {
                let Some(node) = profile.node(bone) else {
                    continue;
                };
                rig.world_matrices(locals, worlds);
                let parent = rig
                    .parent(node)
                    .map_or(Quat::IDENTITY, |parent| worlds[parent].rotation_quat());
                locals[node].rotation = (parent.inverse() * rotation).normalized();
            }
        }
        rig.world_matrices(locals, worlds);
        ProceduralGaitFrame {
            figure_placed,
            root,
            scale: body.scale,
            phases: FootPhases {
                left: feet[0].phase,
                right: feet[1].phase,
            },
        }
    }

    /// Lays the footsteps along the way: the first two as the clip stands when its left foot
    /// lands with the hips over the start, then each the farthest foothold within its stride
    /// (the clip's, times `stride_share` of how far along it starts) that the step may climb
    /// or drop to. Their times are not set.
    fn lay(&self, terrain: &dyn TerrainSurface, speed: &dyn Fn(f32) -> f32) -> Vec<Footstep> {
        let body = &self.body;
        let (level_step_m, sole_plane_m, search_m, toe_gap_m) = (
            body.sized(LEVEL_STEP_M),
            body.sized(SOLE_PLANE_M),
            body.sized(FOOTHOLD_SEARCH_M),
            body.sized(TOE_GAP_M),
        );
        let standing = self.schedule.standing;
        // The gait the step being laid is taken in.
        let mix = Cell::new(self.gait_of(self.target_speed(0.0)));
        let lateral = |side: Side| {
            let index = side_index(side);
            self.mixed(mix.get(), |tracks| tracks.settled[index].x)
        };
        let point =
            |along: f32, side: Side| self.origin + self.front * along + self.right * lateral(side);
        let height = |along: f32, side: Side| {
            let at = point(along, side);
            terrain.sample(at.x, at.z).height_y_m
        };
        // The ground under a sole whose ankle is `along`: its height under the ankle and its
        // slope, if it is one plane from `back` behind the ankle to `ahead` of it.
        let plane = |along: f32, side: Side, back: f32, ahead: f32| {
            let (low, high) = (height(along - back, side), height(along + ahead, side));
            let slope = (high - low) / (back + ahead);
            let flat = (0..=8).all(|sample| {
                let offset = (back + ahead) * sample as f32 / 8.0;
                (height(along - back + offset, side) - (low + slope * offset)).abs() < sole_plane_m
            });
            flat.then_some((low + slope * back, slope.atan()))
        };
        let step_at = |along: f32, side: Side, ground_y: f32, slope_rad: f32| {
            let at = point(along, side);
            Footstep {
                along,
                ankle: Vec3::new(at.x, ground_y + body.ankle_height, at.z),
                ground_y,
                slope_pitch: -slope_rad,
                side,
                contact_s: 0.0,
                off_s: f32::MAX,
                lift: [0.0; LIFT_SAMPLES + 1],
                clock: 0.0,
                mix: mix.get(),
                stand: 0.0,
            }
        };
        let tip = body.toe.z + body.tip_m;
        let raw = |along: f32, side: Side| {
            let (ground_y, slope_rad) =
                plane(along, side, body.heel_m, tip).unwrap_or((height(along, side), 0.0));
            step_at(along, side, ground_y, slope_rad)
        };
        // The most a step may climb as a share of the leg, and how much a climb shortens it.
        let climb = || {
            let running = self.running(mix.get());
            (
                STEP_RISE_SHARE.mix(RUN_STEP_RISE_SHARE, running),
                CLIMB_STEP_SHORTENING.mix(RUN_CLIMB_STEP_SHORTENING, running),
            )
        };
        let shortest = body.leg * SHORTEST_STEP_SHARE;
        let distance = self.spec.distance_m.max(0.0);
        let (mut steps, end) = if standing {
            // From a stand: both feet side by side under the hips at the start.
            let stood = |side: Side| Footstep {
                stand: 1.0,
                ..raw(0.0, side)
            };
            (vec![stood(Side::Right), stood(Side::Left)], distance)
        } else {
            // The hips start over the start, in a stride that suits the ground there (shorter
            // on a slope): the left foot lands as far ahead of them as the clip has it for
            // that stride, the right a step behind it.
            let stride = self.gear(self.target_speed(0.0), speed(0.0)).stride_m;
            let shortening = climb().1;
            let step_m = self.mixed(mix.get(), |tracks| tracks.step_m[0]);
            let lead = self.mixed(mix.get(), |tracks| tracks.landing_lead_m);
            let mut opening = stride.max(shortest);
            let ahead_of_hips = |stride: f32| -lead * stride / step_m;
            for _ in 0..4 {
                let first = ahead_of_hips(opening);
                let change =
                    (height(first, Side::Left) - height(first - opening, Side::Right)).abs();
                opening = (stride * (1.0 - shortening * change / body.leg)).max(shortest);
            }
            let first = ahead_of_hips(opening);
            (
                vec![raw(first - opening, Side::Right), raw(first, Side::Left)],
                distance + 3.0 * step_m,
            )
        };
        // The footstep at `along` after `last`, if the sole has a foothold there: going up or
        // along, the sole from just behind the ankle to past the toes must stand on one plane
        // (the heel may hang off a tread); going down, the heel to the toe joint. A foothold
        // for the ball of the foot alone carries it from the ball to past the toes: the rest
        // of the sole hangs behind the tread's edge.
        let fits_as = |hold: Hold, last: &Footstep, along: f32, side: Side| {
            let down = height(along, side) < last.ground_y - level_step_m;
            let (back, ahead) = match hold {
                Hold::Sole if down => (body.heel_m, body.toe.z),
                Hold::Sole => (toe_gap_m, tip + toe_gap_m),
                Hold::Ball => ((BALL_SHARE - 1.0) * body.toe.z, tip + toe_gap_m),
            };
            plane(along, side, back, ahead)
                .filter(|(ground_y, _)| {
                    (ground_y - last.ground_y).abs() <= climb().0 * body.leg + 1e-3
                })
                .map(|(ground_y, slope_rad)| step_at(along, side, ground_y, slope_rad))
        };
        let fits = |last: &Footstep, along: f32, side: Side| fits_as(Hold::Sole, last, along, side);
        while let Some(last) = steps.last().copied()
            && last.along < end - if standing { search_m } else { 0.0 }
            && steps.len() < 4096
        {
            let side = other(last.side);
            // A step is taken at the pace asked for where it lands, sized for the slower of the
            // paces at its ends (short into a slowing, long only once out of one).
            let from = speed(last.along);
            let landing = last.along + self.gear(self.target_speed(last.along), from).stride_m;
            let gear = self.gear(self.target_speed(landing), from.min(speed(landing)));
            mix.set(gear.mix);
            let shortening = climb().1;
            let stride = gear.stride_m.max(shortest);
            let searched_as = |hold: Hold, lengths: &mut dyn Iterator<Item = usize>| {
                lengths
                    .map(|count| count as f32 * search_m)
                    .find_map(|length| fits_as(hold, &last, last.along + length, side))
            };
            let searched =
                |lengths: &mut dyn Iterator<Item = usize>| searched_as(Hold::Sole, lengths);
            let (near, far) = (
                (shortest / search_m) as usize,
                (stride / search_m) as usize + 1,
            );
            let reach = (LONGEST_STEP_SHARE * body.leg / search_m) as usize;
            let found = |hold: Hold| {
                let mut fallback = None;
                let mut chosen = None;
                let mut length = stride;
                while length >= shortest - 1e-4 {
                    if let Some(step) = fits_as(hold, &last, last.along + length, side) {
                        // A step up or down is shorter: the body has to rise or sink over it.
                        let change = (step.ground_y - last.ground_y).abs();
                        let longest =
                            (stride * (1.0 - shortening * change / body.leg)).max(shortest);
                        if change <= level_step_m || length <= longest + 1e-4 {
                            chosen = Some(step);
                            break;
                        }
                        fallback.get_or_insert(step);
                    }
                    length -= search_m;
                }
                // No foothold within the stride: the nearest beyond it (a longer step), or
                // failing that the longest short of it (a step up beside the other foot).
                chosen
                    .or(fallback)
                    .or_else(|| searched_as(hold, &mut (far..=reach.max(far))))
                    .or_else(|| searched_as(hold, &mut (1..near).rev()))
            };
            // Where no tread within reach takes the whole sole (a foot longer than the
            // treads), one that takes the ball of the foot.
            let next = found(Hold::Sole)
                .or_else(|| found(Hold::Ball))
                .unwrap_or_else(|| raw(last.along + stride, side));
            let level = |one: &Footstep, other: &Footstep| {
                (one.ground_y - other.ground_y).abs() <= level_step_m
            };
            let tread = |step: &Footstep| step.slope_pitch.abs() < LEVEL_TREAD_DEG.to_radians();
            // Stairs are taken a tread at a time: a step to another level lands on the
            // nearest one that way (one that takes the ball of the foot, if not the sole), as
            // far onto it as that tread lets it.
            let next = if tread(&next) && !level(&next, &last) {
                let mut nearest: Option<Footstep> = None;
                for count in 1..=((next.along - last.along) / search_m) as usize {
                    let along = last.along + count as f32 * search_m;
                    let step = fits(&last, along, side)
                        .or_else(|| fits_as(Hold::Ball, &last, along, side))
                        .filter(|step| tread(step) && !level(step, &last));
                    match (nearest, step) {
                        (Some(first), Some(step)) if !level(&step, &first) => break,
                        (_, Some(step)) => nearest = Some(step),
                        (Some(_), None) => break,
                        (None, None) => {}
                    }
                }
                nearest.unwrap_or(next)
            } else if standing {
                // The last steps share what is left of the way, each near the length the
                // ground gives a step here: the figure stops at its end in whole steps, not a
                // shuffle.
                let natural = (next.along - last.along).max(shortest);
                let left = end - last.along;
                let count = (left / natural).round().max(1.0);
                let count = if left / count > (1.0 + STOP_LONGER_STEP_SHARE) * natural {
                    count + 1.0
                } else {
                    count
                };
                (left < STOP_SHARING_STEPS * natural)
                    .then(|| fits(&last, last.along + left / count, side))
                    .flatten()
                    .unwrap_or(next)
            } else {
                next
            };
            // A level step cut short by an edge ahead would be a stutter: the level steps
            // before it (up to three) each give a little instead, all in proportion.
            let mut first = steps.len();
            while first > 2
                && steps.len() - first < 3
                && level(&steps[first - 1], &steps[first - 2])
            {
                first -= 1;
            }
            let shared = (level(&next, &last)
                && next.along - last.along < STUTTER_SHARE * stride
                && first < steps.len())
            .then(|| {
                let lengths: Vec<f32> = (first..steps.len())
                    .map(|index| steps[index].along - steps[index - 1].along)
                    .chain([stride])
                    .collect();
                let scale = (next.along - steps[first - 1].along) / lengths.iter().sum::<f32>();
                let mut relaid = Vec::with_capacity(lengths.len());
                let mut before = steps[first - 1];
                for length in lengths {
                    let step = fits(&before, before.along + length * scale, other(before.side))
                        .filter(|step| scale >= LEAST_SHARED_SCALE && level(step, &before))?;
                    relaid.push(step);
                    before = step;
                }
                Some(relaid)
            })
            .flatten();
            match shared {
                Some(relaid) => {
                    steps.truncate(first);
                    steps.extend(relaid);
                }
                None if standing && next.along >= end - search_m => steps.push(next),
                None => {
                    // With no level steps behind to give (on a tread), the foot does not
                    // shuffle up beside the other: it reaches on to the next level.
                    let cut_short =
                        level(&next, &last) && next.along - last.along < STUTTER_SHARE * stride;
                    let beyond = cut_short
                        .then(|| searched(&mut (far..=reach.max(far))))
                        .flatten()
                        .filter(|step| !level(step, &last));
                    steps.push(beyond.unwrap_or(next));
                }
            }
        }
        if standing && let Some(last) = steps.last().copied() {
            // To a stand: the other foot comes up beside the last.
            steps.push(Footstep {
                stand: 1.0,
                ..raw(last.along, other(last.side))
            });
        }
        steps
    }

    /// The speed each of `steps` can be reached at (from the one before): its length over the
    /// clip's step time, slowed by what it climbs, and never changing faster than inertia
    /// allows (braking into a slow step, easing out of it).
    fn paces(&self, steps: &[Footstep], length: &dyn Fn(usize) -> f32) -> Vec<f32> {
        let inertia = &self.schedule;
        let length = |index: usize| length(index).max(1e-3);
        let mut paces: Vec<f32> = (0..steps.len())
            .map(|index| {
                let index = index.max(1);
                length(index) / self.step_time(steps, index)
            })
            .collect();
        if self.schedule.standing {
            // The step out of a stand and the step into one are taken at a slow walk.
            let slow = STAND_SPEED_SHARE * self.speeds[0];
            let last = paces.len() - 1;
            (paces[1], paces[last]) = (slow, slow);
        }
        for index in (1..steps.len().saturating_sub(1)).rev() {
            let braking = 2.0 * inertia.deceleration_m_s2 * length(index + 1);
            paces[index] = paces[index].min((paces[index + 1].powi(2) + braking).sqrt());
        }
        for index in 2..steps.len() {
            let gaining = 2.0 * inertia.acceleration_m_s2 * length(index);
            paces[index] = paces[index].min((paces[index - 1].powi(2) + gaining).sqrt());
        }
        paces[0] = paces[1];
        paces
    }

    /// How much slower the step that lands `steps[index]` is for what it climbs or drops: its
    /// pace on the level over its pace there (a shorter step that takes longer).
    fn climb_slowing(&self, steps: &[Footstep], index: usize) -> f32 {
        let index = index.max(1);
        let change = (steps[index].ground_y - steps[index - 1].ground_y).abs() / self.body.leg;
        let running = self.running(steps[index].mix);
        let slowing = CLIMB_STEP_SLOWING.mix(RUN_CLIMB_STEP_SLOWING, running);
        let shortening = CLIMB_STEP_SHORTENING.mix(RUN_CLIMB_STEP_SHORTENING, running);
        (1.0 + slowing * change) / (1.0 - shortening * change).max(0.4)
    }

    /// The least time the step that lands `steps[index]` takes: the clip's, longer by what it
    /// climbs or drops.
    fn step_time(&self, steps: &[Footstep], index: usize) -> f32 {
        let gear = self.geared(steps[index].mix, self.target_speed(steps[index].along));
        let change = (steps[index].ground_y - steps[index - 1].ground_y).abs();
        let slowing = CLIMB_STEP_SLOWING.mix(RUN_CLIMB_STEP_SLOWING, self.running(gear.mix));
        gear.step_s * (1.0 + slowing * change / self.body.leg)
    }

    /// Sets each footstep's landing time, clock and lift-off: the left foot's first landing at
    /// 0, each step taking its length at its pace, each foot lifting when the clip's does.
    fn time_steps(&mut self) {
        // A step's pace is the hips' over it (where the gait changes they also move from a
        // walk's place over the feet to a run's).
        let paces = self.paces(&self.steps, &|index| {
            self.hips_along[index] - self.hips_along[index - 1]
        });
        let count = self.steps.len();
        // On the plan's layout the left foot lands at 0 and each step is half a cycle.
        let (cycle, half) = (self.count(), 0.5 * self.count());
        let mut contacts = vec![0.0; count];
        let mut clocks = vec![0.0; count];
        clocks[1] = cycle;
        clocks[0] = cycle - half;
        for index in 1..count {
            let length = (self.hips_along[index] - self.hips_along[index - 1]).max(1e-3);
            let mut time =
                (length / paces[index].max(1e-3)).max(self.step_time(&self.steps, index));
            if self.steps[index].stand > 0.0 {
                // A foot comes up beside the other no faster than a walking step.
                time = time.max(half * self.gaits[0].frame_s);
            }
            if index == 1 {
                contacts[0] = -time;
            } else {
                contacts[index] = contacts[index - 1] + time;
                clocks[index] = clocks[index - 1] + half;
            }
        }
        for index in 0..count {
            let stance = self.stood(index);
            // The clip's clock runs evenly within each step: find when it reaches the lift.
            let off = if stance <= half {
                contacts
                    .get(index + 1)
                    .map(|next| contacts[index] + (next - contacts[index]) * stance / half)
            } else {
                contacts
                    .get(index + 1)
                    .zip(contacts.get(index + 2))
                    .map(|(next, after)| next + (after - next) * (stance - half) / (cycle - half))
            };
            let step = &mut self.steps[index];
            step.contact_s = contacts[index];
            step.clock = clocks[index];
            step.off_s = off.unwrap_or(f32::MAX);
        }
    }

    /// How long the foot on footstep `index` stands, in samples of the cycle: its gait's
    /// stance, or the next footstep's where that is more of a run (the last walking foot
    /// pushes off into the run's flight; it does not stand on while the body runs from it).
    fn stance(&self, index: usize) -> f32 {
        let side = side_index(self.steps[index].side);
        let next = self.steps.get(index + 1).map_or(0.0, |step| step.mix);
        self.mixed(self.steps[index].mix.max(next), |tracks| {
            tracks.stance[side]
        })
    }

    /// How much longer than the clip's the strides either side of footstep `index` are, for a
    /// run (1 for a walk, or strides no longer than the clip's). A run faster than its clip
    /// flies further between steps; its legs reach no further on the ground, so its feet
    /// stand for less of each step and land no further ahead of the hips.
    fn over_stride(&self, index: usize) -> f32 {
        self.over_stride_between(index, index.saturating_sub(1), index + 1)
    }

    /// How long the foot on footstep `index` stands, in samples of the cycle: the same for
    /// either foot (the mean of the clip's two, which may differ by a third in a run and lock
    /// the longer-standing leg straight behind the hips), and less in a run that flies
    /// further than its clip.
    fn stood(&self, index: usize) -> f32 {
        // (The last walking foot before a run, and the last running one before a walk, stands
        // between the two: long enough to push off from behind the hips, short enough to
        // leave the ground before the body has run from it.)
        let own = self.steps[index].mix;
        let next = self.steps.get(index + 1).map_or(own, |step| step.mix);
        let stance = self.mixed(0.5 * (own + next), |tracks| {
            0.5 * (tracks.stance[0] + tracks.stance[1])
        });
        stance / self.stance_over_stride(index)
    }

    /// As [`Self::over_stride`], of the stride the foot on footstep `index` stands through
    /// (the one to the next footstep): what its time on the ground goes by.
    fn stance_over_stride(&self, index: usize) -> f32 {
        self.over_stride_between(index, index, index + 1)
    }

    fn over_stride_between(&self, index: usize, before: usize, after: usize) -> f32 {
        let (before, after) = (before, after.min(self.steps.len() - 1));
        let mix = self.steps[index].mix;
        let stride = (self.steps[after].along - self.steps[before].along)
            / ((after - before).max(1) as f32 * self.mixed(mix, |tracks| tracks.step_m[0]));
        1.0 + self.running(mix) * (stride.max(1.0) - 1.0)
    }

    /// Sets where the hips are as each footstep lands: as far behind the landing foot as the
    /// clip has them (for the stride taken).
    fn place_hips(&mut self) {
        let count = self.steps.len();
        let stride = |index: usize| {
            let index = index.clamp(1, count - 1);
            (self.steps[index].along - self.steps[index - 1].along)
                / self.mixed(self.steps[index].mix, |tracks| tracks.step_m[0])
        };
        let behind = |index: usize| {
            let lead = self.mixed(self.steps[index].mix, |tracks| tracks.landing_lead_m);
            lead * stride(index) / self.over_stride(index)
        };
        // A walk's hips are not where a run's are as a foot lands: where the gait changes
        // they move from one to the other over the steps either side, not in one.
        let near = |index: usize, offset: usize| (index + offset).saturating_sub(2).min(count - 1);
        let eased = |index: usize| {
            let changes = (0..5).any(|offset| {
                (self.steps[near(index, offset)].mix - self.steps[index].mix).abs() > 0.5
            });
            if !changes {
                return behind(index);
            }
            (0..5)
                .map(|offset| [1.0, 2.0, 3.0, 2.0, 1.0][offset] / 9.0 * behind(near(index, offset)))
                .sum::<f32>()
        };
        self.hips_along = (0..count)
            .map(|index| self.steps[index].along + eased(index))
            .collect();
    }

    /// Eases the hips' places toward an even pace where it changes from one step to the next:
    /// a body does not take up a new speed in one step, whatever its feet do.
    fn ease_hips(&mut self) {
        let count = self.steps.len();
        let eased: Vec<f32> = (0..count)
            .map(|index| {
                let here = self.hips_along[index];
                if index < 2 || index + 2 >= count {
                    return here;
                }
                let (before, after) = (&self.steps[index - 1], &self.steps[index + 1]);
                if before.stand > 0.0 || self.steps[index].stand > 0.0 || after.stand > 0.0 {
                    return here;
                }
                let share = (self.steps[index].contact_s - before.contact_s)
                    / (after.contact_s - before.contact_s).max(1e-3);
                let even = self.hips_along[index - 1]
                    + (self.hips_along[index + 1] - self.hips_along[index - 1]) * share;
                here + HIPS_PACE_EASE_SHARE * (even - here)
            })
            .collect();
        self.hips_along = eased;
    }

    /// Sets how fast the hips go as each footstep lands: at a speed between the steps' either
    /// side (none where they would turn back).
    fn pace_hips(&mut self) {
        let count = self.steps.len();
        let pace = |index: usize| {
            let time = (self.steps[index + 1].contact_s - self.steps[index].contact_s).max(1e-3);
            (self.hips_along[index + 1] - self.hips_along[index]) / time
        };
        self.hips_speed = (0..count)
            .map(|index| match (index.checked_sub(1), index + 1 < count) {
                (Some(before), true) => {
                    let (into, out) = (pace(before), pace(index));
                    if into * out <= 0.0 {
                        0.0
                    } else {
                        2.0 * into * out / (into + out)
                    }
                }
                (None, _) => pace(0),
                (Some(before), false) => pace(before),
            })
            .collect();
        if self.schedule.standing {
            // The figure comes to rest.
            self.hips_speed[count - 1] = 0.0;
        }
    }

    /// When the hips have travelled `distance_m` along the way.
    fn time_to_travel(&self, distance_m: f32) -> f32 {
        let end_s = self.steps[self.steps.len() - 2].contact_s;
        let along = |time_s: f32| (self.hips_at(time_s) - self.origin).dot(self.front);
        let mut time_s = 0.0;
        while time_s < end_s && along(time_s + 1.0 / 120.0) < distance_m {
            time_s += 1.0 / 120.0;
        }
        time_s.min(end_s)
    }

    /// The step under way at `time_s` (the index of the footstep that last landed), how far
    /// through it, and the cycle's clock.
    fn clock_at(&self, time_s: f32) -> (usize, f32, f32) {
        let landed = self
            .steps
            .partition_point(|step| step.contact_s <= time_s)
            .saturating_sub(1)
            .clamp(1, self.steps.len() - 2);
        let (from, to) = (&self.steps[landed], &self.steps[landed + 1]);
        let share =
            ((time_s - from.contact_s) / (to.contact_s - from.contact_s).max(1e-3)).clamp(0.0, 1.0);
        (landed, share, from.clock + (to.clock - from.clock) * share)
    }

    /// The ground the hips stand over when they are `along` the way: each footstep's ground
    /// as they pass over it and evenly from one to the next between (up a stair as the body
    /// moves onto the foot on it, straight up a slope), eased a little at each footstep.
    fn hips_ground(&self, along: f32) -> f32 {
        let ground = |along: f32| {
            let after = self.steps.partition_point(|step| step.along < along);
            match (after.checked_sub(1), self.steps.get(after)) {
                (Some(before), Some(next)) => {
                    let before = &self.steps[before];
                    let share = (along - before.along) / (next.along - before.along).max(1e-3);
                    before.ground_y + (next.ground_y - before.ground_y) * share
                }
                (None, Some(next)) => next.ground_y,
                (Some(before), None) => self.steps[before].ground_y,
                (None, None) => 0.0,
            }
        };
        let reach = HIPS_GROUND_EASE_SHARE * self.gaits[0].step_m[0];
        (-2..=2)
            .map(|sample| ground(along + 0.5 * reach * sample as f32))
            .sum::<f32>()
            / 5.0
    }

    /// The hips at `time_s`, before their drop: where the clip has them from the foot that
    /// last landed, its strides scaled to the footsteps', over the ground rising step by step.
    fn hips_at(&self, time_s: f32) -> Vec3 {
        let (index, share, clock) = self.clock_at(time_s);
        let (before, landed, next) = (
            &self.steps[index - 1],
            &self.steps[index],
            &self.steps[index + 1],
        );
        let (mix, standing) = (self.mix_at(index, share), self.stand_at(index, share));
        let hips = self.mixed(mix, |tracks| tracks.point(&tracks.hips, clock));
        let (hips_top, lead) = (
            self.mixed(mix, |tracks| tracks.hips_top),
            self.mixed(mix, |tracks| tracks.landing_lead_m),
        );
        let stride_in =
            (landed.along - before.along) / self.mixed(landed.mix, |tracks| tracks.step_m[0]);
        let stride_out =
            (next.along - landed.along) / self.mixed(next.mix, |tracks| tracks.step_m[0]);
        let eased = smoothstep(share);
        // From one landing's place and speed to the next's (a cubic through both).
        let span = (next.contact_s - landed.contact_s).max(1e-3);
        let (square, cube) = (share * share, share * share * share);
        let along = (2.0 * cube - 3.0 * square + 1.0) * self.hips_along[index]
            + (cube - 2.0 * square + share) * span * self.hips_speed[index]
            + (3.0 * square - 2.0 * cube) * self.hips_along[index + 1]
            + (cube - square) * span * self.hips_speed[index + 1];
        // The hips dip between steps by how far apart the feet are: a shortened stride dips
        // less (as the square of its length).
        // (A standing figure's hips are still: up and over its feet.)
        let stride = (stride_in + (stride_out - stride_in) * eased).clamp(LEAST_BOB_STRIDE, 1.0);
        let moving = 1.0 - standing;
        let height = hips_top - (hips_top - hips.y) * stride * stride * moving;
        // (Its ground is the ground its feet stand on.)
        let stood = landed.ground_y + (next.ground_y - landed.ground_y) * eased;
        // On a steep climb the pelvis has to start rising before the
        // advancing toe crosses the lip. Blend the lead across consecutive
        // treads so crossing the landing never introduces a vertical step.
        let high = |rise: f32| (rise - self.body.leg * 0.25).max(0.0);
        let advance = 0.4
            * (high(landed.ground_y - before.ground_y) * (1.0 - eased)
                + high(next.ground_y - landed.ground_y) * eased);
        let ground = self.hips_ground(along + (HIPS_RISE_LAG_SHARE * lead + advance) * moving)
            * moving
            + stood * standing;
        self.origin
            + self.front * along
            + self.right * (hips.x * moving)
            + Vec3::UP * (ground + height)
    }

    /// Where `side`'s foot is at `time_s`; its swing without its extra lift unless `lifted`.
    fn foot(&self, side: Side, time_s: f32, lifted: bool) -> FootAt {
        let index = side_index(side);
        let (step, step_share, clock) = self.clock_at(time_s);
        let mix = self.mix_at(step, step_share);
        // A standing figure's feet are flat.
        let flat = 1.0 - self.stand_at(step, step_share);
        // This side's footsteps are every other one.
        let first = if self.steps[0].side == side { 0 } else { 1 };
        let landed = (first..self.steps.len())
            .step_by(2)
            .take_while(|&step| self.steps[step].contact_s <= time_s)
            .last()
            .unwrap_or(first);
        let from = &self.steps[landed];
        let landing = self.steps.get(landed + 2).filter(|_| time_s >= from.off_s);
        let Some(to) = landing else {
            let pitch = self.stood_pitch(landed, time_s, flat);
            let progress =
                (time_s - from.contact_s) / (from.off_s.min(1e9) - from.contact_s).max(1e-3);
            return FootAt {
                ankle: self.planted(from, pitch),
                pitch: from.slope_pitch + pitch,
                toes_pitch: from.slope_pitch + pitch.min(0.0),
                phase: FootPhase::Stance {
                    progress: progress.clamp(0.0, 1.0),
                },
            };
        };
        // The swing: across the ground as far as the clip's foot has swung, at the clip's
        // height over ground that changes from one foothold's to the other's.
        let (lift_clock, land_clock) =
            (from.clock + self.stance(landed), from.clock + self.count());
        // A foot that leaves the ground before or after the clip's does takes the clip's whole
        // swing from when it left.
        let left_clock = from.clock + self.stood(landed);
        let swing_clock = lift_clock
            + (clock - left_clock).clamp(0.0, land_clock - left_clock)
                * ((land_clock - lift_clock) / (land_clock - left_clock).max(1e-3));
        let at = |clock: f32| self.mixed(mix, |tracks| tracks.point(&tracks.ankles[index], clock));
        let (lifts, lands, now) = (at(lift_clock), at(land_clock), at(swing_clock));
        let share = ((now.z - lifts.z) / (lands.z - lifts.z).max(1e-3)).clamp(0.0, 1.0);
        let lift_pitch = self.stood_pitch(landed, from.off_s, flat);
        let land_pitch = flat * self.planted_pitch(landed + 2, land_clock, to.mix);
        let (start, end) = (self.planted(from, lift_pitch), self.planted(to, land_pitch));
        let (start_ground, end_ground) = (start.y - lifts.y, end.y - lands.y);
        let level_step_m = self.body.sized(LEVEL_STEP_M);
        // Up early onto a higher foothold, down late onto a lower one.
        let risen = if end_ground > start_ground + level_step_m {
            smootherstep(share / 0.55)
        } else if end_ground < start_ground - level_step_m {
            smootherstep((share - 0.45) / 0.55)
        } else {
            share
        };
        // A foot going up lifts before it swings forward (over the edge above it); one going
        // down swings out before it drops.
        // (A swing longer than the leg, a run's, cannot hang back: the hips would leave it.)
        let span = (end - start).dot(self.front).abs() / self.body.leg;
        let slow = LATE_SWING_SHARE + (1.0 - LATE_SWING_SHARE) * smoothstep(span - 1.0);
        let late = |share: f32| share * (slow + (1.0 - slow) * share);
        let forward = if end_ground > start_ground + level_step_m {
            late(share)
        } else if end_ground < start_ground - level_step_m {
            1.0 - late(1.0 - share)
        } else {
            share
        };
        let across = start + (end - start) * forward;
        let progress =
            ((time_s - from.off_s) / (to.contact_s - from.off_s).max(1e-3)).clamp(0.0, 1.0);
        let lift = if lifted {
            let at = progress * LIFT_SAMPLES as f32;
            let sample = (at.floor() as usize).min(LIFT_SAMPLES - 1);
            to.lift[sample] + (to.lift[sample + 1] - to.lift[sample]) * (at - sample as f32)
        } else {
            0.0
        };
        // The clip's own swing height over the line from its lift-off to its landing, and the
        // climb to a higher foothold: a foot going up takes the greater of the two (a run's
        // heel kick is already most of the way up a step), not one on top of the other.
        // A swing much shorter than the clip's kicks up less (a run's heel kick on a stair).
        let level = lifts.y + (lands.y - lifts.y) * share;
        let step_m = self.mixed(mix, |tracks| tracks.step_m[0]);
        let shortened = ((end - start).dot(self.front).abs() / (2.0 * step_m))
            .clamp(LEAST_SWING_HEIGHT_SHARE, 1.0);
        // A foot leaves a stand, and comes to one, from rest: no sudden lift or drop.
        let eased = (1.0 - from.stand * (1.0 - smoothstep(progress / STAND_SWING_EASE_SHARE)))
            * (1.0 - to.stand * (1.0 - smoothstep((1.0 - progress) / STAND_SWING_EASE_SHARE)));
        let (swung, climbed) = (
            (now.y - level) * shortened * eased,
            (end_ground - start_ground) * risen,
        );
        let raised = if climbed > 0.0 && swung > 0.0 {
            (swung.powi(4) + climbed.powi(4)).powf(0.25)
        } else {
            swung + climbed
        };
        let height = start_ground + level + raised + lift * eased;
        // The clip's pitch, easing out of however much less the planted heel had risen.
        let swinging = |clock: f32| {
            let clip = self.mixed(mix, |tracks| tracks.scalar(&tracks.pitches[index], clock));
            flat * self.used_pitch(landed + 2, clip)
        };
        let held = swinging(lift_clock) - lift_pitch;
        let pitch = swinging(swing_clock) - held * (1.0 - smoothstep(progress / 0.35));
        let slope = from.slope_pitch + (to.slope_pitch - from.slope_pitch) * share;
        FootAt {
            ankle: Vec3::new(across.x, height, across.z),
            pitch: slope + pitch,
            // The toes, bent flat at lift-off, straighten as the foot leaves the ground.
            toes_pitch: slope + pitch - pitch.max(0.0) * (1.0 - smoothstep(share / 0.28)),
            phase: FootPhase::Swing { progress },
        }
    }

    fn foot_at(&self, side: Side, time_s: f32) -> FootAt {
        self.foot(side, time_s, true)
    }

    /// The pitch of the foot planted on footstep `step` at the cycle's `clock`: the clip's
    /// roll over its heel and toes.
    fn planted_pitch(&self, step: usize, clock: f32, mix: f32) -> f32 {
        self.clip_pitch(step, clock, mix)
            .min(MOST_HEEL_RISE_DEG.to_radians())
    }

    /// The pitch of the foot planted on footstep `step` at `time_s` (`flat` of the clip's roll:
    /// none of it in a stand): its heel comes up further where its leg would not reach it
    /// otherwise. On level ground a leg at its reach behind the hips rises onto its toes
    /// before the hips come down to it.
    fn stood_pitch(&self, step: usize, time_s: f32, flat: f32) -> f32 {
        let from = &self.steps[step];
        let (index, share, clock) = self.clock_at(time_s);
        let pitch = flat * self.planted_pitch(step, clock, from.mix);
        let most = flat * MOST_HEEL_RISE_DEG.to_radians();
        // (On level ground: a foot on a stair or a slope below the next is left to the climb.)
        let level = self.steps.get(step + 1).is_none_or(|next| {
            (next.ground_y - from.ground_y).abs() <= self.body.sized(LEVEL_STEP_M)
        });
        if pitch >= most || !level {
            return pitch;
        }
        let mix = self.mix_at(index, share);
        let joint = self.mixed(mix, |tracks| {
            tracks.offset(&tracks.hip_joints[side_index(from.side)], clock)
        });
        let hip = self.hips_at(time_s) + self.heading.rotate(joint);
        let length =
            self.body.reach(from.side) * REACH_SHARE.mix(RUN_REACH_SHARE, self.running(mix));
        let reaches = |pitch: f32| (hip - self.planted(from, pitch)).length() <= length;
        if reaches(pitch) || (self.planted(from, pitch) - hip).dot(self.front) > 0.0 {
            return pitch;
        }
        let (mut short, mut enough) = (pitch.max(0.0), most);
        if !reaches(enough) {
            return enough;
        }
        for _ in 0..8 {
            let middle = 0.5 * (short + enough);
            if reaches(middle) {
                enough = middle;
            } else {
                short = middle;
            }
        }
        enough
    }

    /// The clip's foot pitch at `clock`, as used on footstep `step`.
    fn clip_pitch(&self, step: usize, clock: f32, mix: f32) -> f32 {
        let side = side_index(self.steps[step].side);
        self.used_pitch(
            step,
            self.mixed(mix, |tracks| tracks.scalar(&tracks.pitches[side], clock)),
        )
    }

    /// The clip's foot `pitch` as used heading for or standing on footstep `step`: flat when
    /// nearly flat, and landing flat (not heel first) on a step up or down.
    fn used_pitch(&self, step: usize, pitch: f32) -> f32 {
        let flat = FLAT_FOOT_DEG.to_radians();
        let pitch = pitch - pitch.clamp(-flat, flat);
        if pitch >= 0.0 {
            return pitch;
        }
        let change = step.checked_sub(1).map_or(0.0, |before| {
            (self.steps[step].ground_y - self.steps[before].ground_y).abs()
        });
        pitch * (1.0 - (change / (2.0 * self.body.sized(LEVEL_STEP_M))).clamp(0.0, 1.0))
    }

    /// The ankle of a foot planted on `step`, its heel raised `pitch` about the toe joint (the
    /// toes stay flat) or, negative, its toes raised about the heel.
    fn planted(&self, step: &Footstep, pitch: f32) -> Vec3 {
        let body = &self.body;
        let pivot = if pitch >= 0.0 {
            body.toe
        } else {
            Vec3::new(0.0, -body.ankle_height, -body.heel_m)
        };
        let pivot = self.heading.rotate(pivot);
        let turned = |radians: f32| Quat::from_axis_angle(self.right, radians).rotate(pivot);
        step.ankle + turned(step.slope_pitch) - turned(step.slope_pitch + pitch)
    }

    /// The sole's underside, heel to toe joint and on to the tip of the toes, of `foot`.
    fn sole_points(&self, foot: &FootAt) -> [Vec3; 8] {
        let body = &self.body;
        let turn = |pitch: f32| Quat::from_axis_angle(self.right, pitch);
        let under = |along: f32| {
            foot.ankle + turn(foot.pitch).rotate(self.front * along - Vec3::UP * body.ankle_height)
        };
        std::array::from_fn(|sample| match sample {
            7 => under(body.toe.z) + turn(foot.toes_pitch).rotate(self.front * body.tip_m),
            _ => under(-body.heel_m + (body.toe.z + body.heel_m) * sample as f32 / 6.0),
        })
    }

    /// Lifts each swing, where it would not, enough that its sole clears everything under
    /// its path, easing up to and down from each such place.
    fn lift_swings(&mut self, terrain: &dyn TerrainSurface) {
        for index in 2..self.steps.len() {
            let (from, to) = (self.steps[index - 2], self.steps[index]);
            if from.off_s >= to.contact_s {
                continue;
            }
            // The most the sole dips under the ground (and its margin) near each sample: a fast
            // swing crosses an edge between two of them.
            let dip = |share: f32| {
                let time_s = from.off_s + (to.contact_s - from.off_s) * share;
                self.sole_points(&self.foot(to.side, time_s, false))
                    .into_iter()
                    .map(|point| terrain.sample(point.x, point.z).height_y_m - point.y)
                    .fold(f32::MIN, f32::max)
                    + self.body.sized(SOLE_MARGIN_M)
            };
            let need: [f32; LIFT_SAMPLES + 1] = std::array::from_fn(|sample| {
                if sample == 0 || sample == LIFT_SAMPLES {
                    return 0.0;
                }
                (-LIFT_FINER..=LIFT_FINER)
                    .map(|finer| {
                        dip((sample as f32 + 0.5 * finer as f32 / LIFT_FINER as f32)
                            / LIFT_SAMPLES as f32)
                    })
                    .fold(f32::MIN, f32::max)
            });
            self.steps[index].lift = std::array::from_fn(|sample| {
                let ends = sample.min(LIFT_SAMPLES - sample) as f32 / 2.0;
                (0..=LIFT_SAMPLES)
                    .map(|other| {
                        let apart = sample.abs_diff(other) as f32 / LIFT_SPREAD as f32;
                        need[other] * (0.5 + 0.5 * (PI * apart.min(1.0)).cos())
                    })
                    .fold(0.0, f32::max)
                    * ends.min(1.0)
            });
        }
    }

    /// How far the hips come down at each sample so both legs reach their feet: the shortfall
    /// there, spread smoothly over [`DROP_SPREAD_S`] either side so the hips ease down and up.
    fn reach_drop(&self) -> Vec<f32> {
        let count = (self.duration_s / DROP_SAMPLE_S).ceil() as usize + 2;
        let shortfall: Vec<f32> = (0..count)
            .map(|sample| {
                let time_s = sample as f32 * DROP_SAMPLE_S;
                let hips = self.hips_at(time_s);
                let (step, share, clock) = self.clock_at(time_s);
                let mix = self.mix_at(step, share);
                let extension = REACH_SHARE.mix(RUN_REACH_SHARE, self.running(mix));
                SIDES
                    .into_iter()
                    .map(|side| {
                        let joint = self.mixed(mix, |tracks| {
                            tracks.offset(&tracks.hip_joints[side_index(side)], clock)
                        });
                        let length = self.body.reach(side) * extension;
                        let hip_joint = hips + self.heading.rotate(joint);
                        let ankle = self.foot_at(side, time_s).ankle;
                        let across = hip_joint - ankle;
                        let across = (across - Vec3::UP * across.y).length();
                        let highest = ankle.y + (length * length - across * across).max(0.0).sqrt();
                        (hip_joint.y - highest).clamp(0.0, self.body.leg * MOST_DROP_SHARE)
                    })
                    .fold(0.0, f32::max)
            })
            .collect();
        let spread = ((DROP_SPREAD_S / DROP_SAMPLE_S).round() as usize).max(1);
        (0..count)
            .map(|sample| {
                let from = sample.saturating_sub(spread);
                let to = (sample + spread).min(count - 1);
                (from..=to)
                    .map(|other| {
                        let distance = sample.abs_diff(other) as f32 / spread as f32;
                        shortfall[other] * (0.5 + 0.5 * (PI * distance).cos())
                    })
                    .fold(0.0, f32::max)
            })
            .collect()
    }

    /// The hips' drop at `time_s`, between its samples.
    fn drop_at(&self, time_s: f32) -> f32 {
        let at = (time_s / DROP_SAMPLE_S).max(0.0);
        let index = at.floor() as usize;
        let sample = |index: usize| self.hips_drop.get(index).copied().unwrap_or(0.0);
        sample(index) + (sample(index + 1) - sample(index)) * (at - index as f32)
    }
}

impl Body {
    fn of(rig: &Rig, profile: &RigProfile, hip_height_m: f32) -> Option<Self> {
        let mut locals = Vec::new();
        let mut worlds = Vec::new();
        profile.pose_locals(rig, &StandardPose::REST, &mut locals);
        rig.world_matrices(&locals, &mut worlds);
        let at = |bone| profile.node(bone).map(|node| worlds[node].translation());
        let facing = |bone| {
            profile
                .node(bone)
                .map_or(Quat::IDENTITY, |node| worlds[node].rotation_quat())
        };
        let hips = at(StandardBone::Hips)?;
        let scale = hip_height_m.max(0.1) / profile.hip_height_m().max(1e-3);
        let mut leg = 0.0;
        let mut ankle_height = 0.0;
        let mut toe = Vec3::ZERO;
        let mut toes = 0.0;
        let (mut thigh, mut shin) = ([Vec3::ZERO; 2], [Vec3::ZERO; 2]);
        for (side, (upper, lower, foot, toes_bone)) in [
            (
                StandardBone::LeftUpperLeg,
                StandardBone::LeftLowerLeg,
                StandardBone::LeftFoot,
                StandardBone::LeftToes,
            ),
            (
                StandardBone::RightUpperLeg,
                StandardBone::RightLowerLeg,
                StandardBone::RightFoot,
                StandardBone::RightToes,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let (hip, knee, ankle) = (at(upper)?, at(lower)?, at(foot)?);
            (thigh[side], shin[side]) = (knee - hip, ankle - knee);
            leg += 0.5 * ((knee - hip).length() + (ankle - knee).length());
            ankle_height += 0.5 * ankle.y;
            if let Some(tip) = at(toes_bone) {
                toe = toe + (tip - ankle);
                toes += 1.0;
            }
        }
        // The toe joint straight ahead of the ankle, on the ground side of it.
        let toe = if toes > 0.0 {
            let toe = toe * (1.0 / toes);
            Vec3::new(0.0, toe.y, toe.z.abs().max(0.02))
        } else {
            Vec3::new(0.0, -0.5 * ankle_height, 0.16 * leg)
        };
        Some(Self {
            scale,
            size: hip_height_m.max(0.1) / FIGURE_HIP_HEIGHT_M,
            hips_rest: hips,
            leg: leg * scale,
            ankle_height: ankle_height * scale,
            toe: toe * scale,
            heel_m: HEEL_SHARE * toe.z * scale,
            tip_m: TIP_SHARE * toe.z * scale,
            foot_rest: [
                facing(StandardBone::LeftFoot),
                facing(StandardBone::RightFoot),
            ],
            toes_rest: [
                facing(StandardBone::LeftToes),
                facing(StandardBone::RightToes),
            ],
            thigh,
            shin,
        })
    }
}

impl Body {
    // A shared stride keeps the rhythm even. Each hip, however, must be
    // constrained by the length of the leg that actually supports it.
    fn reach(&self, side: Side) -> f32 {
        let i = side_index(side);
        (self.thigh[i].length() + self.shin[i].length()) * self.scale
    }

    /// A distance given in metres for the standard figure, for this one: by its size.
    fn sized(&self, standard_m: f32) -> f32 {
        standard_m * self.size
    }

    /// How leg `side` reaches an ankle `target` from its hip joint (in the figure, in the
    /// rig's units): the thigh's turn from rest and the knee's fold about its hinge. The knee
    /// is a pure hinge and bends ahead (its axis kept across the figure), and the leg stops
    /// just short of straight or at its fullest fold when the target is out of reach.
    fn leg_turn(&self, side: usize, target: Vec3) -> (Quat, f32) {
        let (thigh, shin) = (self.thigh[side], self.shin[side]);
        // |thigh + fold(shin)|^2 = fixed + 2 (even cos(fold) + odd sin(fold)).
        let even = thigh.y * shin.y + thigh.z * shin.z;
        let odd = thigh.z * shin.y - thigh.y * shin.z;
        let swing = (even * even + odd * odd).sqrt().max(1e-9);
        let fixed = thigh.dot(thigh) + shin.dot(shin) + 2.0 * thigh.x * shin.x;
        let longest = (fixed + 2.0 * swing).max(0.0).sqrt() * LEG_REACH_SHARE;
        let distance = target.length().min(longest);
        let cosine = (0.5 * (distance * distance - fixed) / swing).clamp(-1.0, 1.0);
        let fold = (odd.atan2(even) + cosine.acos()).clamp(0.0, KNEE_MAX_FLEXION_DEG.to_radians());
        let folded = thigh + Quat::from_axis_angle(KNEE_AXIS, fold).rotate(shin);
        let Some(along) = target.normalized() else {
            return (Quat::IDENTITY, fold);
        };
        let aimed = Quat::from_to(folded, along);
        // Swivel about the leg's line until the hinge lies across the figure.
        let across = |vector: Vec3| vector - along * vector.dot(along);
        let (hinge, wanted) = (across(aimed.rotate(KNEE_AXIS)), across(KNEE_AXIS));
        let swivel = along.dot(hinge.cross(wanted)).atan2(hinge.dot(wanted));
        (Quat::from_axis_angle(along, swivel) * aimed, fold)
    }
}

impl Tracks {
    fn of(
        rig: &Rig,
        profile: &RigProfile,
        cycle: &GaitCycle,
        body: &Body,
        hip_height_m: f32,
    ) -> Option<Self> {
        let count = cycle.poses.len().min(cycle.phases.len()).checked_sub(1)?;
        if count < 4 {
            return None;
        }
        let speed = cycle.speed_hip_heights_per_s * hip_height_m;
        let rest_pitch = body.toe.y.atan2(body.toe.z);
        let mut tracks = Self {
            count,
            frame_s: cycle.frame_s,
            cycle_m: speed * cycle.frame_s * count as f32,
            hips: Vec::with_capacity(count + 1),
            ankles: [Vec::new(), Vec::new()],
            hip_joints: [Vec::new(), Vec::new()],
            pitches: [Vec::new(), Vec::new()],
            landing: [0; 2],
            stance: [0.0; 2],
            half: [0; 2],
            settled: [Vec3::ZERO; 2],
            step_m: [0.0; 2],
            landing_lead_m: 0.0,
            running: false,
            hips_top: 0.0,
        };
        let (mut locals, mut worlds) = (Vec::new(), Vec::new());
        let bones = [
            (
                StandardBone::LeftUpperLeg,
                StandardBone::LeftFoot,
                StandardBone::LeftToes,
            ),
            (
                StandardBone::RightUpperLeg,
                StandardBone::RightFoot,
                StandardBone::RightToes,
            ),
        ];
        for sample in 0..=count {
            profile.pose_locals(rig, &cycle.poses[sample], &mut locals);
            rig.world_matrices(&locals, &mut worlds);
            let at = |bone| {
                profile
                    .node(bone)
                    .map(|node| worlds[node].translation() * body.scale)
            };
            let walked = Vec3::new(0.0, 0.0, speed * cycle.frame_s * sample as f32);
            let hips = at(StandardBone::Hips)?;
            tracks.hips.push(hips + walked);
            for (side, (upper, foot, toes)) in bones.into_iter().enumerate() {
                let ankle = at(foot)?;
                tracks.ankles[side].push(ankle + walked);
                tracks.hip_joints[side].push(at(upper)? - hips);
                // Heel up is positive: the toe joint sinks below its rest line from the ankle.
                let pitch = at(toes).map_or(0.0, |tip| {
                    let toe = tip - ankle;
                    rest_pitch - toe.y.atan2(toe.z)
                });
                // Each sample's pitch the nearest turn to the one before (a back-kicked foot
                // turns past upright).
                let pitch = tracks.pitches[side].last().map_or(pitch, |&before| {
                    before + (pitch - before + PI).rem_euclid(2.0 * PI) - PI
                });
                tracks.pitches[side].push(pitch);
            }
        }
        let stands = |side: usize, sample: usize| {
            let phases = cycle.phases[sample % count];
            let phase = if side == 0 { phases.left } else { phases.right };
            matches!(phase, FootPhase::Stance { .. })
        };
        let mut stance = [0_usize; 2];
        for (side, stance) in stance.iter_mut().enumerate() {
            tracks.landing[side] = (0..count)
                .find(|&sample| stands(side, sample) && !stands(side, sample + count - 1))?;
            *stance = (1..count).find(|&after| !stands(side, tracks.landing[side] + after))?;
        }
        // A clip may call a foot planted a sample or two before its ankle is where it then
        // stands (a run's reaching foot): it lands once it is there.
        for (side, stance) in stance.iter_mut().enumerate() {
            let early = {
                let at = |after: usize| {
                    let clock = (tracks.landing[side] + count + after) as f32;
                    tracks.point(&tracks.ankles[side], clock).z
                };
                let mut stood: Vec<f32> = (0..*stance).map(at).collect();
                stood.sort_by(f32::total_cmp);
                let settles = stood[stood.len() / 2];
                (0..stance.saturating_sub(2))
                    .find(|&after| (at(after) - settles).abs() < ARRIVED_SHARE * body.leg)
                    .unwrap_or(0)
            };
            tracks.landing[side] = (tracks.landing[side] + early) % count;
            *stance -= early;
        }
        tracks.stance = stance.map(|samples| samples as f32);
        let between = (tracks.landing[1] + count - tracks.landing[0]) % count;
        if between == 0 {
            return None;
        }
        tracks.half = [between, count - between];
        // Where each foot settles while it stands: the middle of where the clip has its ankle
        // through its stance, across the way and (from where it lands) along it.
        for (side, &stance) in stance.iter().enumerate() {
            let landing = tracks.landing[side] + count;
            let landed = tracks.point(&tracks.ankles[side], landing as f32);
            let mut stood: Vec<Vec3> = (0..stance)
                .map(|after| tracks.point(&tracks.ankles[side], (landing + after) as f32))
                .collect();
            let mut middle = |of: fn(&Vec3) -> f32| {
                stood.sort_by(|one, other| of(one).total_cmp(&of(other)));
                of(&stood[stood.len() / 2])
            };
            tracks.settled[side] = Vec3::new(middle(|at| at.x), 0.0, middle(|at| at.z) - landed.z);
        }
        for side in 0..2 {
            let landing = (tracks.landing[side] + count) as f32;
            let other_lands = landing + tracks.half[side] as f32;
            let step = tracks.point(&tracks.ankles[1 - side], other_lands).z
                + tracks.settled[1 - side].z
                - tracks.point(&tracks.ankles[side], landing).z
                - tracks.settled[side].z;
            if step < 0.05 * body.leg {
                return None;
            }
            tracks.step_m[side] = step;
        }
        // An imported clip's two steps may differ, and its feet may land on one line or
        // across it: the figure steps evenly, its feet as far either side of its way.
        tracks.step_m = [0.5 * (tracks.step_m[0] + tracks.step_m[1]); 2];
        let aside = (0.5 * (tracks.settled[0].x - tracks.settled[1].x))
            .max(LEAST_STEP_WIDTH_SHARE * body.leg);
        (tracks.settled[0].x, tracks.settled[1].x) = (aside, -aside);
        // How far the hips are from a landing foot (behind it: negative), evenly too.
        tracks.landing_lead_m = 0.5
            * (0..2)
                .map(|side| {
                    let landing = (tracks.landing[side] + count) as f32;
                    tracks.point(&tracks.hips, landing).z
                        - tracks.point(&tracks.ankles[side], landing).z
                        - tracks.settled[side].z
                })
                .sum::<f32>();
        tracks.running = (0..count).any(|sample| !stands(0, sample) && !stands(1, sample));
        // An imported clip may hold its standing feet at another pitch and ankle height than
        // this rig's flat foot (its rest): measure the clip's against its own standing feet
        // (the median while planted), so a planted foot is the rig's flat foot on the ground
        // and the hips keep their height over the ankles.
        let standing = |values: &[Vec<f32>; 2]| {
            let mut planted: Vec<f32> = (0..2)
                .flat_map(|side| (0..count).filter(move |&sample| stands(side, sample)))
                .zip((0..2).flat_map(|side| {
                    (0..count)
                        .filter(move |&sample| stands(side, sample))
                        .map(move |sample| values[side][sample])
                }))
                .map(|(_, value)| value)
                .collect();
            planted.sort_by(f32::total_cmp);
            planted[planted.len() / 2]
        };
        let heights = [0, 1].map(|side| {
            tracks.ankles[side]
                .iter()
                .map(|ankle| ankle.y)
                .collect::<Vec<f32>>()
        });
        let (flat_pitch, raised) = (
            standing(&tracks.pitches),
            standing(&heights) - body.ankle_height,
        );
        // A single sample far off its neighbours is a glitch in the clip, not a bob.
        let glitch = SPIKE_SHARE * hip_height_m;
        let hips_y: Vec<f32> = (0..count)
            .map(|sample| {
                let at = |offset: usize| tracks.hips[(sample + offset) % count].y;
                let (before, here, after) = (at(count - 1), at(0), at(1));
                let middle = before.max(after).min(here.max(before.min(after)));
                if (here - middle).abs() > glitch {
                    middle
                } else {
                    here
                }
            })
            .collect();
        for sample in 0..=count {
            tracks.hips[sample].y = hips_y[sample % count] - raised;
            for side in 0..2 {
                tracks.ankles[side][sample].y -= raised;
                tracks.pitches[side][sample] -= flat_pitch;
            }
        }
        tracks.hips_top = tracks
            .hips
            .iter()
            .map(|hips| hips.y)
            .fold(f32::MIN, f32::max);
        Some(tracks)
    }

    /// These tracks and their `poses` on the plan's layout: [`CANON_SAMPLES`] samples a cycle,
    /// the left foot landing at 0 and the right half way (each half of the cycle spread evenly
    /// over half the samples), so every gait of a plan runs on one clock.
    fn canonical(&self, poses: &[StandardPose]) -> (Self, Vec<StandardPose>) {
        let (count, half) = (CANON_SAMPLES, CANON_SAMPLES / 2);
        let (first, second) = (self.half[0] as f32, self.half[1] as f32);
        // This layout's clock at the canonical sample, and the canonical clock so many of
        // this layout's samples after the left foot lands.
        let clock = |sample: usize| {
            let after = if sample <= half {
                first * sample as f32 / half as f32
            } else {
                first + second * (sample - half) as f32 / half as f32
            };
            self.landing[0] as f32 + after
        };
        let warped = |after: f32| {
            let cycles = (after / self.count as f32).floor();
            let within = after - cycles * self.count as f32;
            let at = if within <= first {
                within / first * half as f32
            } else {
                half as f32 + (within - first) / second * half as f32
            };
            cycles * count as f32 + at
        };
        let points = |track: &[Vec3]| -> Vec<Vec3> {
            (0..=count)
                .map(|sample| self.point(track, clock(sample)))
                .collect()
        };
        let offsets = |track: &[Vec3]| -> Vec<Vec3> {
            (0..=count)
                .map(|sample| self.offset(track, clock(sample)))
                .collect()
        };
        let scalars = |track: &[f32]| -> Vec<f32> {
            (0..=count)
                .map(|sample| self.scalar(track, clock(sample)))
                .collect()
        };
        let canonical = Self {
            count,
            frame_s: self.frame_s * self.count as f32 / count as f32,
            cycle_m: self.cycle_m,
            hips: points(&self.hips),
            ankles: [points(&self.ankles[0]), points(&self.ankles[1])],
            hip_joints: [offsets(&self.hip_joints[0]), offsets(&self.hip_joints[1])],
            pitches: [scalars(&self.pitches[0]), scalars(&self.pitches[1])],
            landing: [0, half],
            stance: [
                warped(self.stance[0]),
                warped(first + self.stance[1]) - half as f32,
            ],
            half: [half, half],
            settled: self.settled,
            step_m: self.step_m,
            landing_lead_m: self.landing_lead_m,
            running: self.running,
            hips_top: self.hips_top,
        };
        let poses = (0..=count)
            .map(|sample| {
                let (index, share) = self.sample(clock(sample));
                poses[index].blend(&poses[index + 1], share)
            })
            .collect();
        (canonical, poses)
    }

    /// `track` at `clock` samples: between its samples, a cycle's length further along for
    /// every cycle the clock has run.
    fn point(&self, track: &[Vec3], clock: f32) -> Vec3 {
        let cycles = (clock / self.count as f32).floor();
        self.offset(track, clock) + Vec3::new(0.0, 0.0, self.cycle_m * cycles)
    }

    /// `track` at `clock` samples, between its samples, within its cycle.
    fn offset(&self, track: &[Vec3], clock: f32) -> Vec3 {
        let (index, share) = self.sample(clock);
        track[index] + (track[index + 1] - track[index]) * share
    }

    fn scalar(&self, track: &[f32], clock: f32) -> f32 {
        let (index, share) = self.sample(clock);
        track[index] + (track[index + 1] - track[index]) * share
    }

    /// The sample at or before `clock` within the cycle, and the share of the way to the next.
    fn sample(&self, clock: f32) -> (usize, f32) {
        let within = clock.rem_euclid(self.count as f32);
        let index = (within.floor() as usize).min(self.count - 1);
        (index, within - index as f32)
    }
}

/// Smooth 0-to-1 ease with zero slope and curvature at both ends.
fn smootherstep(share: f32) -> f32 {
    let share = share.clamp(0.0, 1.0);
    share * share * share * (share * (share * 6.0 - 15.0) + 10.0)
}

fn side_index(side: Side) -> usize {
    match side {
        Side::Left => 0,
        Side::Right => 1,
    }
}

fn other(side: Side) -> Side {
    match side {
        Side::Left => Side::Right,
        Side::Right => Side::Left,
    }
}
