//! Terrain-aware footstep placement: foothold plane tests, stair-tread alignment, stop-distance
//! sharing, and stutter-step redistribution.
use std::cell::Cell;

use df_rig::Vec3;

use super::config::{
    BALL_SHARE, CLIMB_STEP_SHORTENING, FOOTHOLD_SEARCH_M, LEAST_SHARED_SCALE, LEVEL_STEP_M,
    LEVEL_TREAD_DEG, LIFT_SAMPLES, LONGEST_STEP_SHARE, Mix, RUN_CLIMB_STEP_SHORTENING,
    RUN_STEP_RISE_SHARE, SHORTEST_STEP_SHARE, SOLE_PLANE_M, STEP_RISE_SHARE,
    STOP_LONGER_STEP_SHARE, STOP_SHARING_STEPS, STUTTER_SHARE, TOE_GAP_M, other, side_index,
};
use super::{Footstep, ProceduralGait};
use crate::synth::params::Side;
use crate::terrain::TerrainSurface;

/// What of a sole a foothold carries: all of it, or the ball of the foot and the toes (a foot
/// longer than the tread it stands on, its heel hanging behind the tread's edge).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Hold {
    Sole,
    Ball,
}

impl ProceduralGait {
    /// Lays the footsteps along the way: the first two as the clip stands when its left foot
    /// lands with the hips over the start, then each the farthest foothold within its stride
    /// (the clip's, times `stride_share` of how far along it starts) that the step may climb
    /// or drop to. Their times are not set.
    pub(super) fn lay(
        &self,
        terrain: &dyn TerrainSurface,
        speed: &dyn Fn(f32) -> f32,
    ) -> Vec<Footstep> {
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
}
