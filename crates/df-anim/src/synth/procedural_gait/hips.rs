//! Hip trajectory planning, smooth ground elevation tracking, and leg-reach drop envelopes.
use df_rig::Vec3;

use super::ProceduralGait;
use super::config::{
    DROP_SAMPLE_S, DROP_SPREAD_S, HIPS_GROUND_EASE_SHARE, HIPS_PACE_EASE_SHARE,
    HIPS_RISE_LAG_SHARE, LEAST_BOB_STRIDE, MOST_DROP_SHARE, Mix, REACH_SHARE, RUN_REACH_SHARE,
    raised_cosine, sample_along, side_index,
};
use crate::rotation::smoothstep;
use crate::synth::params::SIDES;

impl ProceduralGait {
    /// Sets where the hips are as each footstep lands: as far behind the landing foot as the
    /// clip has them (for the stride taken).
    pub(super) fn place_hips(&mut self) {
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
    pub(super) fn ease_hips(&mut self) {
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
    pub(super) fn pace_hips(&mut self) {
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

    /// The ground the hips stand over when they are `along` the way: each footstep's ground
    /// as they pass over it and evenly from one to the next between (up a stair as the body
    /// moves onto the foot on it, straight up a slope), eased a little at each footstep.
    fn hips_ground(&self, along: f32) -> f32 {
        let ground = |along: f32| sample_along(&self.steps, along, |i| self.steps[i].ground_y);
        let reach = HIPS_GROUND_EASE_SHARE * self.gaits[0].step_m[0];
        (-2..=2)
            .map(|sample| ground(along + 0.5 * reach * sample as f32))
            .sum::<f32>()
            / 5.0
    }

    /// The hips' progress along the heading at `time_s`, in metres.
    pub(super) fn hips_along_at(&self, time_s: f32) -> f32 {
        (self.hips_at(time_s) - self.origin).dot(self.front)
    }

    /// The hips at `time_s`, before their drop: where the clip has them from the foot that
    /// last landed, its strides scaled to the footsteps', over the ground rising step by step.
    pub(super) fn hips_at(&self, time_s: f32) -> Vec3 {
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

    /// How far the hips come down at each sample so both legs reach their feet: the shortfall
    /// there, spread smoothly over [`DROP_SPREAD_S`] either side so the hips ease down and up.
    pub(super) fn reach_drop(&self) -> Vec<f32> {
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
                            tracks.sample_track(&tracks.hip_joints[side_index(side)], clock)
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
                        shortfall[other] * raised_cosine(distance)
                    })
                    .fold(0.0, f32::max)
            })
            .collect()
    }

    /// The hips' drop at `time_s`, between its samples.
    pub(super) fn drop_at(&self, time_s: f32) -> f32 {
        let at = (time_s / DROP_SAMPLE_S).max(0.0);
        let index = at.floor() as usize;
        let sample = |index: usize| self.hips_drop.get(index).copied().unwrap_or(0.0);
        sample(index) + (sample(index + 1) - sample(index)) * (at - index as f32)
    }
}
