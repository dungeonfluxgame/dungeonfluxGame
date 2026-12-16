//! Foot swing/stance trajectory, foot/toe roll pitch, sole geometry, and swing obstacle clearance.
use df_rig::{Quat, Vec3};

use super::config::{
    FLAT_FOOT_DEG, LATE_SWING_SHARE, LEAST_SWING_HEIGHT_SHARE, LEVEL_STEP_M, LIFT_FINER,
    LIFT_SAMPLES, LIFT_SPREAD, MOST_HEEL_RISE_DEG, Mix, REACH_SHARE, RUN_REACH_SHARE,
    SOLE_MARGIN_M, STAND_SWING_EASE_SHARE, raised_cosine, side_index, smootherstep,
};
use super::{FootAt, Footstep, ProceduralGait};
use crate::foot_placement::FootPhase;
use crate::rotation::smoothstep;
use crate::synth::params::Side;
use crate::terrain::TerrainSurface;

impl ProceduralGait {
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
            let clip = self.mixed(mix, |tracks| {
                tracks.sample_track(&tracks.pitches[index], clock)
            });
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

    pub(super) fn foot_at(&self, side: Side, time_s: f32) -> FootAt {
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
            tracks.sample_track(&tracks.hip_joints[side_index(from.side)], clock)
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
            self.mixed(mix, |tracks| {
                tracks.sample_track(&tracks.pitches[side], clock)
            }),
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
    pub(super) fn lift_swings(&mut self, terrain: &dyn TerrainSurface) {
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
                        need[other] * raised_cosine(apart)
                    })
                    .fold(0.0, f32::max)
                    * ends.min(1.0)
            });
        }
    }
}
