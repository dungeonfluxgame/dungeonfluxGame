//! Sampled hip, ankle, hip-joint, and foot-pitch tracks extracted from a [`GaitCycle`],
//! normalised onto one canonical clock so multiple gaits can be blended in lockstep.
use std::f32::consts::PI;

use df_rig::{Rig, RigProfile, StandardBone, StandardPose, Vec3};

use super::body::Body;
use super::config::{
    ARRIVED_SHARE, CANON_SAMPLES, LEAST_STEP_WIDTH_SHARE, LEG_BONES, Mix, SPIKE_SHARE, median,
};
use super::cycle::GaitCycle;
use crate::foot_placement::FootPhase;

/// The cycle's motion in metres: where the hips and ankles are at each sample, the figure
/// walking on along +Z at its ground speed (so a planted foot stays put), over ground at 0.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Tracks {
    /// Samples a cycle (each track holds one more: the first again, a cycle on), their spacing
    /// in seconds, and how far a cycle walks.
    pub(super) count: usize,
    pub(super) frame_s: f32,
    pub(super) cycle_m: f32,
    pub(super) hips: Vec<Vec3>,
    pub(super) ankles: [Vec<Vec3>; 2],
    /// Each hip joint from the hips.
    pub(super) hip_joints: [Vec<Vec3>; 2],
    /// Each foot's pitch from flat (heel up positive).
    pub(super) pitches: [Vec<f32>; 2],
    /// The sample each foot lands at, how many samples it then stands, and how many samples
    /// pass from its landing to the other foot's.
    pub(super) landing: [usize; 2],
    pub(super) stance: [f32; 2],
    pub(super) half: [usize; 2],
    /// Where each foot settles while it stands: across the way (x), and how far along the
    /// way from where it lands (z).
    pub(super) settled: [Vec3; 2],
    /// From where a foot settles to where the other next does, along the way (the two steps'
    /// mean: the figure steps evenly), and where the hips are from a foot as it lands.
    pub(super) step_m: [f32; 2],
    pub(super) landing_lead_m: f32,
    pub(super) running: bool,
    /// The highest the hips stand in the cycle.
    pub(super) hips_top: f32,
}

impl Tracks {
    pub(super) fn of(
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
            for (side, (upper, _, foot, toes)) in LEG_BONES.into_iter().enumerate() {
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
                let settles = median((0..*stance).map(at).collect());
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
            let stood: Vec<Vec3> = (0..stance)
                .map(|after| tracks.point(&tracks.ankles[side], (landing + after) as f32))
                .collect();
            let xs = median(stood.iter().map(|at| at.x).collect());
            let zs = median(stood.iter().map(|at| at.z).collect());
            tracks.settled[side] = Vec3::new(xs, 0.0, zs - landed.z);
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
            median(
                (0..2)
                    .flat_map(|side| {
                        (0..count)
                            .filter(move |&sample| stands(side, sample))
                            .map(move |sample| values[side][sample])
                    })
                    .collect(),
            )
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
    pub(super) fn canonical(&self, poses: &[StandardPose]) -> (Self, Vec<StandardPose>) {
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
                .map(|sample| self.sample_track(track, clock(sample)))
                .collect()
        };
        let scalars = |track: &[f32]| -> Vec<f32> {
            (0..=count)
                .map(|sample| self.sample_track(track, clock(sample)))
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
    pub(super) fn point(&self, track: &[Vec3], clock: f32) -> Vec3 {
        let cycles = (clock / self.count as f32).floor();
        self.sample_track(track, clock) + Vec3::new(0.0, 0.0, self.cycle_m * cycles)
    }

    /// `track` at `clock` samples, interpolated linearly within its cycle.
    pub(super) fn sample_track<T: Mix>(&self, track: &[T], clock: f32) -> T {
        let (index, share) = self.sample(clock);
        track[index].mix(track[index + 1], share)
    }

    /// The sample at or before `clock` within the cycle, and the share of the way to the next.
    pub(super) fn sample(&self, clock: f32) -> (usize, f32) {
        let within = clock.rem_euclid(self.count as f32);
        let index = (within.floor() as usize).min(self.count - 1);
        (index, within - index as f32)
    }
}
