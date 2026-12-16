//! Pace levels, pace schedules, gait gearing, inertia-bounded step speeds, and step timing.
use super::config::{
    CLIMB_STEP_SHORTENING, CLIMB_STEP_SLOWING, FAST_WALK_STRIDE_POWER, GAIT_CHANGE_SHARE,
    MOST_SPEED_SHARE, Mix, PACED_ACCELERATION_M_S2, PACED_DECELERATION_M_S2,
    RUN_CLIMB_STEP_SHORTENING, RUN_CLIMB_STEP_SLOWING, RUN_LEVEL_SHARES, RUN_SPEED_STRIDE_POWER,
    SPEED_STRIDE_POWER, STAND_SPEED_SHARE, WALK_LEVEL_SHARES, side_index,
};
use super::tracks::Tracks;
use super::{Footstep, ProceduralGait};
use crate::rotation::smoothstep;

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
pub(super) struct Schedule {
    /// From how far along, which speed (metres a second), in order.
    pub(super) targets: Vec<(f32, f32)>,
    pub(super) acceleration_m_s2: f32,
    pub(super) deceleration_m_s2: f32,
    /// Whether the figure starts from a stand and comes to one at the end of its way.
    pub(super) standing: bool,
}

/// How a speed is walked: which gait (0 the first, 1 the second, between them a mix), how
/// long a step and how long it takes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Gear {
    pub(super) mix: f32,
    pub(super) stride_m: f32,
    pub(super) step_s: f32,
}

impl ProceduralGait {
    /// The speed asked for `along` the way, in metres a second.
    pub(super) fn target_speed(&self, along: f32) -> f32 {
        let targets = &self.schedule.targets;
        let after = targets.partition_point(|&(from, _)| from <= along);
        targets[after.saturating_sub(1)].1
    }

    /// The gait a pace of `asked_m_s` is taken in: 0 the first, 1 the second (a run).
    pub(super) fn gait_of(&self, asked_m_s: f32) -> f32 {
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
    pub(super) fn geared(&self, mix: f32, speed_m_s: f32) -> Gear {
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
    pub(super) fn gear(&self, asked_m_s: f32, speed_m_s: f32) -> Gear {
        self.geared(self.gait_of(asked_m_s), speed_m_s)
    }

    /// A value of the gaits' tracks at `mix` (0 the first gait's, 1 the second's).
    pub(super) fn mixed<T: Mix>(&self, mix: f32, of: impl Fn(&Tracks) -> T) -> T {
        let first = of(&self.gaits[0]);
        match self.gaits.get(1) {
            Some(second) if mix > 0.0 => first.mix(of(second), mix.min(1.0)),
            _ => first,
        }
    }

    /// How much of a run `mix` is (1 with a flight between steps).
    pub(super) fn running(&self, mix: f32) -> f32 {
        self.mixed(mix, |tracks| if tracks.running { 1.0 } else { 0.0 })
    }

    /// Samples a cycle, on the plan's layout.
    pub(super) fn count(&self) -> f32 {
        self.gaits[0].count as f32
    }

    /// The gait mix `share` of the way through the step after footstep `index` lands.
    pub(super) fn mix_at(&self, index: usize, share: f32) -> f32 {
        self.steps[index]
            .mix
            .mix(self.steps[index + 1].mix, smoothstep(share))
    }

    /// How much the figure stands, likewise.
    pub(super) fn stand_at(&self, index: usize, share: f32) -> f32 {
        self.steps[index]
            .stand
            .mix(self.steps[index + 1].stand, smoothstep(share))
    }

    /// The speed each of `steps` can be reached at (from the one before): its length over the
    /// clip's step time, slowed by what it climbs, and never changing faster than inertia
    /// allows (braking into a slow step, easing out of it).
    pub(super) fn paces(&self, steps: &[Footstep], length: &dyn Fn(usize) -> f32) -> Vec<f32> {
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
    pub(super) fn climb_slowing(&self, steps: &[Footstep], index: usize) -> f32 {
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
    pub(super) fn time_steps(&mut self) {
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
    pub(super) fn stance(&self, index: usize) -> f32 {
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
    pub(super) fn over_stride(&self, index: usize) -> f32 {
        self.over_stride_between(index, index.saturating_sub(1), index + 1)
    }

    /// How long the foot on footstep `index` stands, in samples of the cycle: the same for
    /// either foot (the mean of the clip's two, which may differ by a third in a run and lock
    /// the longer-standing leg straight behind the hips), and less in a run that flies
    /// further than its clip.
    pub(super) fn stood(&self, index: usize) -> f32 {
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

    /// The step under way at `time_s` (the index of the footstep that last landed), how far
    /// through it, and the cycle's clock.
    pub(super) fn clock_at(&self, time_s: f32) -> (usize, f32, f32) {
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

    /// When the hips have travelled `distance_m` along the way.
    pub(super) fn time_to_travel(&self, distance_m: f32) -> f32 {
        let end_s = self.steps[self.steps.len() - 2].contact_s;
        let mut time_s = 0.0;
        while time_s < end_s && self.hips_along_at(time_s + 1.0 / 120.0) < distance_m {
            time_s += 1.0 / 120.0;
        }
        time_s.min(end_s)
    }
}
