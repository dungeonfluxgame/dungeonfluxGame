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
mod body;
mod config;
mod cycle;
mod foot;
mod hips;
mod lay;
mod pacing;
mod pose;
mod tracks;

pub use cycle::GaitCycle;
pub use pacing::{PaceCue, PaceLevel, PacePlan};

use df_rig::{Mat4, Quat, Rig, RigProfile, StandardPose, Vec3};

use self::body::Body;
use self::config::{LIFT_SAMPLES, STAND_SETTLE_S, sample_along};
use self::cycle::arms_middle;
use self::pacing::Schedule;
use self::tracks::Tracks;
use super::params::Side;
use crate::foot_placement::{FootPhase, FootPhases};
use crate::pacing::GaitPacerConfig;
use crate::terrain::TerrainSurface;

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

/// A foot at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
struct FootAt {
    ankle: Vec3,
    /// The foot's and the toes' pitch (heel up positive).
    pitch: f32,
    toes_pitch: f32,
    phase: FootPhase,
}

/// A planned walk over footsteps (see the module).
#[derive(Debug, Clone, PartialEq)]
pub struct ProceduralGait {
    spec: ProceduralGaitSpec,
    body: Body,
    /// Each gait's tracks and poses (a walk; a walk and a run), all on one layout
    /// (`Tracks::canonical`), and its clip's ground speed in metres a second.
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
    /// How far the hips come down, sampled every `DROP_SAMPLE_S`, so every leg reaches.
    hips_drop: Vec<f32>,
    duration_s: f32,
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
            targets: vec![(
                f32::MIN,
                cycle.speed_hip_heights_per_s() * spec.hip_height_m,
            )],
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
            pace.speed_share() * cycle.speed_hip_heights_per_s() * spec.hip_height_m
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
                .map(|cycle| cycle.speed_hip_heights_per_s() * spec.hip_height_m)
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
        let pace_at = |along: f32| sample_along(&full, along, |index| efforts[index]);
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

    /// The hips' speed along the way at `time_s`, in metres a second.
    pub fn speed_at(&self, time_s: f32) -> f32 {
        let (from, to) = (
            (time_s - 1.0 / 60.0).max(0.0),
            (time_s + 1.0 / 60.0).min(self.duration_s),
        );
        if to <= from {
            return 0.0;
        }
        (self.hips_along_at(to) - self.hips_along_at(from)) / (to - from)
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
        let speed = self.target_speed(self.hips_along_at(time_s));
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
}
