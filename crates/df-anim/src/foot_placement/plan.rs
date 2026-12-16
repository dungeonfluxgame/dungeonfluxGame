use df_rig::{Mat4, StandardBone, Vec3};

use super::engine::FootPlacementEngine;
use super::geometry::{StepRise, TOE_MARGIN_M, foothold_shift};
use super::phases::FootPhase;
use super::types::{FootPlacementFrame, LegNodes, Plan};
use crate::rotation::smoothstep;

/// How far ahead of its ankle the toe joint of a rig without toes is taken to be, in metres.
const TOELESS_FOOT_M: f32 = 0.12;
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

impl FootPlacementEngine {
    #[allow(clippy::too_many_arguments, reason = "one foot's inputs")]
    pub(super) fn plan_foot(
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
                // `FULL_CLEARANCE_SWING_S` (a foot a move shifts for a frame or two) lifts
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
}
