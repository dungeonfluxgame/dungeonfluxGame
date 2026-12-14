//! Clip fitting: surgery on a [`StandardClip`] that needs nothing but the clip, for motion that
//! was not made for the game (a motion model's output, a captured take). Each fit gives a new
//! clip and says what it keeps:
//!
//! * [`StandardClip::cut_gait_cycle`] cuts one cycle out of a travelling walk or run and makes
//!   it a straight loop played in place;
//! * [`StandardClip::overlay_fitted`] turns the hips' turning into a trunk twist, so an action
//!   plays over legs that keep running;
//! * [`StandardClip::facing_held`] keeps the hips facing nearly ahead and turns the rest of
//!   their turning into a trunk twist, so an action is delivered at what the figure faces;
//! * [`StandardClip::eased_to`] eases a clip's ends onto given poses, so chained clips meet on
//!   the same pose;
//! * [`StandardClip::trunk_pitched`] tips the trunk at the hips and leaves the thighs where
//!   they point;
//! * [`StandardClip::within_hinges`] folds every knee and elbow back inside its hinge's range
//!   ([`StandardPose::hinge_excess`] measures how far outside one is).
//!
//! Figures face +Z with Y up; the hips' rotation is in the figure's frame, every other bone's
//! in its parent's.
use std::f32::consts::{PI, TAU};

use crate::clip::{LEAST_PLANTED_SPEED, StandardClip};
use crate::error::{ClipCause, RigError};
use crate::math::{Quat, Vec3};
use crate::pose::StandardPose;
use crate::skeleton::StandardBone;
use crate::solver::HUMAN_HINGES;

/// The bones a trunk twist is shared between, in equal parts.
const TRUNK: [StandardBone; 3] = [
    StandardBone::Spine,
    StandardBone::Chest,
    StandardBone::UpperChest,
];
/// A gait cycle is cut only from stretches that travel at this share of the clip's best pace
/// or more: the first steps from a stand and the last into one are left out.
const STEADY_PACE_SHARE: f32 = 0.8;
/// The share of a gait cycle its loop is closed over: the cycle's last frames are cross-faded
/// into the frames that ran up to its first.
const SEAM_SHARE: f32 = 0.25;
/// How much a difference of hips height (in hip heights) counts beside the bones' turns (in
/// radians) when two poses are compared.
const HEIGHT_WEIGHT: f32 = 10.0;
/// The most [`StandardClip::eased_to`] adds to any bone's turn from one frame to the next.
const EASE_MOST_TURN_RAD: f32 = 12.0 * PI / 180.0;
/// A turn in one frame that [`StandardClip::eased_to`] adds nothing to: where the clip itself
/// turns a bone this fast or faster, the eased frames turn it no faster than the clip does.
const EASE_FAST_TURN_RAD: f32 = 30.0 * PI / 180.0;
/// The most [`StandardClip::eased_to`] adds to the hips' travel from one frame to the next, in
/// hip heights.
const EASE_MOST_TRAVEL: f32 = 0.02;
/// The fewest frames [`StandardClip::eased_to`] eases an end over.
const EASE_LEAST_FRAMES: usize = 6;

/// Where [`StandardClip::cut_gait_cycle`] looks for a cycle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GaitCycleCut {
    /// The shortest cycle (two steps) to take, in seconds.
    pub least_cycle_s: f32,
    /// The longest cycle to take, in seconds.
    pub most_cycle_s: f32,
    /// How much of the clip's start to leave out, in seconds: the first steps from a stand.
    pub lead_in_s: f32,
}

impl Default for GaitCycleCut {
    /// Cycles from a sprint's 0.45 s to a slow walk's 2 s, after 0.4 s.
    fn default() -> Self {
        Self {
            least_cycle_s: 0.45,
            most_cycle_s: 2.0,
            lead_in_s: 0.4,
        }
    }
}

/// A gait cycle cut from a travelling clip ([`StandardClip::cut_gait_cycle`]).
#[derive(Debug, Clone, PartialEq)]
pub struct GaitCycleFit {
    /// The cycle: a loop in place along +Z whose last pose is its first, with its planted
    /// speed.
    pub clip: StandardClip,
    /// The source frames the cycle runs from and to.
    pub first_frame: usize,
    pub last_frame: usize,
    /// The way the source travelled over the cycle, turned to +Z, in radians.
    pub heading_rad: f32,
    /// How far the source turned over the cycle, taken out evenly, in radians.
    pub turn_rad: f32,
    /// How far apart the source was over the stretch the loop is closed across (the frames up
    /// to the cycle's last against the frames up to its first), a frame on average: the sum
    /// of the bones' squared turns in radians and the weighted hips height.
    pub pose_gap: f32,
}

/// The way the hips face about the vertical, in radians from +Z (positive toward +X). Read
/// from the hips' side axis, so a bend forward or back does not change it.
fn heading_rad(hips: Quat) -> f32 {
    let side = hips.rotate(Vec3::new(1.0, 0.0, 0.0));
    (-side.z).atan2(side.x)
}

fn yaw(radians: f32) -> Quat {
    Quat::from_axis_angle(Vec3::UP, radians)
}

/// `radians` as the same angle within half a turn of zero.
fn wrapped(radians: f32) -> f32 {
    (radians + PI).rem_euclid(TAU) - PI
}

fn smoothstep(share: f32) -> f32 {
    let share = share.clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

/// How far apart poses `a` and `b` are, their headings aside: the sum of the bones' squared
/// turns and the weighted hips height.
fn pose_gap(a: &StandardPose, b: &StandardPose) -> f32 {
    let hips = StandardBone::Hips;
    let turn = heading_rad(b.rotation(hips)) - heading_rad(a.rotation(hips));
    let turns: f32 = StandardBone::ALL
        .into_iter()
        .map(|bone| {
            let other = if bone == hips {
                yaw(-turn) * b.rotation(bone)
            } else {
                b.rotation(bone)
            };
            a.rotation(bone).angle_to(other).powi(2)
        })
        .sum();
    let height = HEIGHT_WEIGHT * (a.hips_travel().y - b.hips_travel().y);
    turns + height * height
}

/// How far over the ground the hips go from `a` to `b`, in hip heights.
fn ground_travel(a: &StandardPose, b: &StandardPose) -> f32 {
    let travel = b.hips_travel() - a.hips_travel();
    travel.x.hypot(travel.z)
}

/// The most any bone turns from pose `a` to pose `b`, in radians, and how far the hips travel,
/// in hip heights.
fn step(a: &StandardPose, b: &StandardPose) -> (f32, f32) {
    let turn = StandardBone::ALL
        .into_iter()
        .map(|bone| a.rotation(bone).angle_to(b.rotation(bone)))
        .fold(0.0, f32::max);
    (turn, (b.hips_travel() - a.hips_travel()).length())
}

/// An end of a clip eased onto a pose: the clip's poses from that end inward (the end pose
/// first), each blended toward the wanted pose by a share that fades from all of it at the
/// end to none `frames` in.
struct EasedEnd {
    poses: Vec<StandardPose>,
}

impl EasedEnd {
    /// `inward` (a clip's poses from one end inward) eased onto `wanted` over the fewest
    /// frames, from [`EASE_LEAST_FRAMES`] to `most_frames`, that add no more than the ease's
    /// limits to any step; over `most_frames` when none does.
    fn new(inward: &[&StandardPose], wanted: &StandardPose, most_frames: usize) -> Self {
        let most_frames = most_frames.min(inward.len().saturating_sub(1)).max(1);
        let eased = |frames: usize| -> Vec<StandardPose> {
            (0..frames)
                .map(|frame| {
                    // The end pose is the wanted one itself, free of rounding.
                    if frame == 0 {
                        return wanted.clone();
                    }
                    let share = 1.0 - smoothstep(frame as f32 / frames as f32);
                    inward[frame].blend(wanted, share)
                })
                .collect()
        };
        // Whether easing over `frames` keeps every step within the limits of the clip's own.
        let gentle = |poses: &[StandardPose]| {
            (0..poses.len()).all(|frame| {
                let Some(next) = inward.get(frame + 1) else {
                    return true;
                };
                // The pose after the eased ones is the clip's own.
                let eased_next = poses.get(frame + 1).unwrap_or(*next);
                let (turn, travel) = step(&poses[frame], eased_next);
                let (own_turn, own_travel) = step(inward[frame], next);
                turn <= own_turn + EASE_MOST_TURN_RAD
                    && turn <= own_turn.max(EASE_FAST_TURN_RAD)
                    && travel <= own_travel + EASE_MOST_TRAVEL
            })
        };
        let poses = (EASE_LEAST_FRAMES.min(most_frames)..most_frames)
            .map(eased)
            .find(|poses| gentle(poses))
            .unwrap_or_else(|| eased(most_frames));
        Self { poses }
    }

    /// The eased pose `frames_in` frames from this end; `None` further in, where the clip is
    /// its own.
    fn pose(&self, frames_in: usize) -> Option<&StandardPose> {
        self.poses.get(frames_in)
    }
}

impl StandardClip {
    /// One clean cycle (two steps) of this travelling walk or run, named `id`, as a straight
    /// loop played in place: the fit a [`StandardClip::planted_speed_hip_heights_per_s`] gait
    /// needs.
    ///
    /// The cycle is the pair of frames, a cycle apart within `cut`'s bounds, the clip runs up
    /// to most alike: the stretches before the two frames (a quarter of the cycle long, as
    /// far as the clip has frames before the first) are compared pose by pose, so the two
    /// ends are near in pose and in how the pose is changing. Only stretches that travel at
    /// four fifths of the clip's best pace or more are taken. The cycle is turned to travel
    /// along +Z, the slow turn across it is taken out evenly, its travel is taken out, and
    /// its planted speed is the travel taken out over its time.
    ///
    /// The loop is then closed: over that last stretch the cycle is cross-faded, by a
    /// smooth step, into the frames that ran up to its first, so its last two poses are the
    /// one before its first and its first: it comes to its seam exactly as the clip came to
    /// the first frame. Pose and velocity are continuous round the loop, and a foot planted
    /// in both stretches stays planted.
    ///
    /// Kept: every bone's own motion outside the closing stretch, the hips' sway and bob
    /// about their mean place, and the frame time. Refused as [`ClipCause::NoGaitCycle`]
    /// when the clip is shorter than `cut` asks or does not travel.
    pub fn cut_gait_cycle(&self, id: &str, cut: &GaitCycleCut) -> Result<GaitCycleFit, RigError> {
        let no_cycle = || RigError::InvalidClip {
            cause: ClipCause::NoGaitCycle,
        };
        let poses = self.poses();
        let frame_s = self.frame_s();
        let frames_of = |seconds: f32| {
            let frames = (seconds / frame_s).round();
            if frames.is_finite() && frames > 0.0 {
                frames as usize
            } else {
                0
            }
        };
        let least = frames_of(cut.least_cycle_s).max(2);
        let most = frames_of(cut.most_cycle_s).max(least);
        let lead_in = frames_of(cut.lead_in_s);
        let last_end = poses.len().saturating_sub(1);
        let pairs = || {
            (lead_in..last_end.saturating_sub(least)).flat_map(move |start| {
                (start + least..=(start + most).min(last_end)).map(move |end| (start, end))
            })
        };
        let pace = |(start, end): (usize, usize)| {
            ground_travel(&poses[start], &poses[end]) / (end - start) as f32
        };
        // The frames the loop is closed over: a share of the cycle, no more than the clip
        // has before the cycle's first.
        let closing = |(start, end): (usize, usize)| {
            let frames = ((end - start) as f32 * SEAM_SHARE).round() as usize;
            frames.clamp(1, (end - start) / 2).min(start)
        };
        let best_pace = pairs().map(pace).fold(0.0, f32::max);
        let (gap, start, end) = pairs()
            .filter(|pair| pace(*pair) >= STEADY_PACE_SHARE * best_pace)
            .map(|(start, end)| {
                let frames = closing((start, end));
                let gap = (0..=frames)
                    .map(|back| pose_gap(&poses[start - back], &poses[end - back]))
                    .sum::<f32>()
                    / (frames + 1) as f32;
                (gap, start, end)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .ok_or_else(no_cycle)?;
        let length = end - start;
        let (from, to) = (&poses[start], &poses[end]);
        let travel = to.hips_travel() - from.hips_travel();
        let speed = ground_travel(from, to) / (length as f32 * frame_s);
        if !speed.is_finite() || speed < LEAST_PLANTED_SPEED {
            return Err(no_cycle());
        }
        let heading = travel.x.atan2(travel.z);
        let hips = StandardBone::Hips;
        let turn = wrapped(heading_rad(to.rotation(hips)) - heading_rad(from.rotation(hips)));
        // The source pose `step` frames from the cycle's first (before it when negative),
        // in place.
        let in_place = |step: isize| {
            let share = step as f32 / length as f32;
            let source = &poses[(start as isize + step) as usize];
            let mut pose = source.clone();
            pose.turn(hips, yaw(-heading - turn * (share - 0.5)));
            let place = source.hips_travel() - from.hips_travel() - travel * share;
            let place = yaw(-heading).rotate(place);
            let height = source.hips_travel().y - travel.y * (share - 0.5);
            pose.set_hips_travel(Vec3::new(place.x, height, place.z));
            pose
        };
        let closing = closing((start, end));
        let mut cycle: Vec<StandardPose> = (0..=length)
            .map(|step| {
                let own = in_place(step as isize);
                let left = length - step;
                if left >= closing {
                    return own;
                }
                // The frame as far before the cycle's first as this one is before its last.
                // The frame before the last is already wholly the one before the first, so
                // the cycle comes to its seam exactly as the clip came to the first frame.
                let arriving = in_place(-(left as isize));
                let faded = 1.0 - left.saturating_sub(1) as f32 / (closing - 1).max(1) as f32;
                own.blend(&arriving, smoothstep(faded))
            })
            .collect();
        // The hips sway and bob about the figure's own place.
        let mean = cycle[..length]
            .iter()
            .fold(Vec3::ZERO, |sum, pose| sum + pose.hips_travel())
            * (1.0 / length as f32);
        for pose in &mut cycle {
            let place = pose.hips_travel();
            pose.set_hips_travel(Vec3::new(place.x - mean.x, place.y, place.z - mean.z));
        }
        cycle[length] = cycle[0].clone();
        Ok(GaitCycleFit {
            clip: Self::from_poses(id, frame_s, cycle, Some(speed))?,
            first_frame: start,
            last_frame: end,
            heading_rad: heading,
            turn_rad: turn,
            pose_gap: gap,
        })
    }

    /// This action fitted to play over a moving figure's upper body: the hips' turning about
    /// the vertical is taken off the hips, which face +Z throughout, and given to the spine,
    /// chest and upper chest in thirds as a twist, limited smoothly (by a hyperbolic tangent)
    /// to `most_twist_rad` in all; the hips' travel over the ground is taken out, since the
    /// legs carry the figure. The turning is counted from the hips' side axis, frame to
    /// frame, so a deep bend does not read as a turn and a spin past half a turn is not lost.
    ///
    /// Kept: the hips' bend and lean, their height, every limb's own motion, and the timing.
    /// The clip has no planted speed afterwards. A `most_twist_rad` that is not finite and
    /// positive gives no twist.
    #[must_use]
    pub fn overlay_fitted(&self, most_twist_rad: f32) -> Self {
        let hips = StandardBone::Hips;
        let twists = most_twist_rad.is_finite() && most_twist_rad > 0.0;
        let start = self
            .poses()
            .first()
            .map_or(0.0, |pose| heading_rad(pose.rotation(hips)));
        let (mut turned, mut last) = (0.0_f32, start);
        self.remade(None, |_, source| {
            let now = heading_rad(source.rotation(hips));
            turned += wrapped(now - last);
            last = now;
            let mut pose = source.clone();
            pose.turn(hips, yaw(-(start + turned)));
            if twists {
                let twist = most_twist_rad * (turned / most_twist_rad).tanh();
                for bone in TRUNK {
                    pose.turn(bone, yaw(twist / TRUNK.len() as f32));
                }
            }
            pose.set_hips_travel(Vec3::new(0.0, source.hips_travel().y, 0.0));
            pose
        })
    }

    /// This action fitted to be delivered at what the figure faces: the hips' heading about
    /// the vertical, counted from +Z, is limited smoothly (by a hyperbolic tangent) to
    /// `most_turn_rad` either way; what the source turns further is given to the spine, chest
    /// and upper chest in thirds as a twist, limited the same way to `most_twist_rad` in all,
    /// so the swing still goes round; and each step of the hips over the ground is turned
    /// back by as much as the hips were, so a lunge the source made the way it had turned is
    /// made ahead. The turning is counted from the hips' side axis, frame to frame, so a deep
    /// bend does not read as a turn and a spin past half a turn is not lost.
    ///
    /// Kept: the hips' bend and lean, their height, how far they go over the ground, every
    /// limb's own motion (the legs step as they did, under hips that turn less), and the
    /// timing. The clip has no planted speed afterwards. A limit that is not finite and
    /// positive allows no turn (no twist).
    #[must_use]
    pub fn facing_held(&self, most_turn_rad: f32, most_twist_rad: f32) -> Self {
        let hips = StandardBone::Hips;
        let limited = |angle: f32, most: f32| {
            if most.is_finite() && most > 0.0 {
                most * (angle / most).tanh()
            } else {
                0.0
            }
        };
        let (mut heading, mut last) = (None::<f32>, 0.0_f32);
        let mut places = None::<(Vec3, Vec3)>;
        self.remade(None, |_, source| {
            let now = heading_rad(source.rotation(hips));
            let faced = heading.map_or(now, |heading| heading + wrapped(now - last));
            (heading, last) = (Some(faced), now);
            let excess = faced - limited(faced, most_turn_rad);
            let mut pose = source.clone();
            pose.turn(hips, yaw(-excess));
            let twist = limited(excess, most_twist_rad);
            for bone in TRUNK {
                pose.turn(bone, yaw(twist / TRUNK.len() as f32));
            }
            let at = source.hips_travel();
            let place = match places {
                None => at,
                Some((was, placed)) => {
                    let step = yaw(-excess).rotate(Vec3::new(at.x - was.x, 0.0, at.z - was.z));
                    Vec3::new(placed.x + step.x, at.y, placed.z + step.z)
                }
            };
            places = Some((at, place));
            pose.set_hips_travel(place);
            pose
        })
    }

    /// This clip with its first frames eased from `start` and its last eased onto `end`
    /// (either may be left out), so it starts and ends on exactly those poses: a guard every
    /// action shares, or a loop's own first pose at its end to close the loop.
    ///
    /// Over the N frames next to an eased end, each pose is blended toward the wanted one
    /// by a share that fades (a smoothstep) from all of it at the end to none N frames in, so
    /// the clip's own motion grows out of the wanted pose and settles back into it. N is the
    /// fewest frames, at least 6, at which no step from one frame to the next gains more than
    /// 12 degrees of any bone's turn or 0.02 hip heights of hips travel over the clip's own
    /// step there, nor is made faster than 30 degrees where the clip's own is slower (an
    /// ease next to a fast move makes room for it); it is never more than two fifths of the
    /// clip, and a clip too short for
    /// that to be enough is eased over its two fifths (a clip of 60 frames always has room:
    /// a half turn eased over 24 frames adds under 12 degrees a frame).
    ///
    /// Kept: every frame further than N from an eased end, unchanged (at least the middle
    /// fifth of the clip); the timing and the planted speed.
    #[must_use]
    pub fn eased_to(&self, start: Option<&StandardPose>, end: Option<&StandardPose>) -> Self {
        let poses = self.poses();
        let last = poses.len().saturating_sub(1);
        let most_frames = last * 2 / 5;
        let from_start = start.map(|wanted| {
            let inward: Vec<&StandardPose> = poses.iter().collect();
            EasedEnd::new(&inward, wanted, most_frames)
        });
        let to_end = end.map(|wanted| {
            let inward: Vec<&StandardPose> = poses.iter().rev().collect();
            EasedEnd::new(&inward, wanted, most_frames)
        });
        self.remade(self.planted_speed_hip_heights_per_s(), |frame, source| {
            let at_end = to_end.as_ref().and_then(|ease| ease.pose(last - frame));
            let at_start = from_start.as_ref().and_then(|ease| ease.pose(frame));
            at_end.or(at_start).unwrap_or(source).clone()
        })
    }

    /// This clip with the trunk tipped forward at the hips by `pitch_rad` (back when
    /// negative) in every frame, about the hips' own side axis: a posture correction for a
    /// source that carries the pelvis leaning.
    ///
    /// Kept: the way each thigh points (it is turned back by the same angle, so the legs and
    /// feet stay where they were), the hips' heading and place, the timing and the planted
    /// speed. The spine, arms and head ride with the hips.
    #[must_use]
    pub fn trunk_pitched(&self, pitch_rad: f32) -> Self {
        if !pitch_rad.is_finite() {
            return self.clone();
        }
        let side = Vec3::new(1.0, 0.0, 0.0);
        let (tip, back) = (
            Quat::from_axis_angle(side, pitch_rad),
            Quat::from_axis_angle(side, -pitch_rad),
        );
        self.remade(self.planted_speed_hip_heights_per_s(), |_, source| {
            let mut pose = source.clone();
            let hips = StandardBone::Hips;
            pose.set_rotation(hips, (pose.rotation(hips) * tip).normalized());
            for leg in [StandardBone::LeftUpperLeg, StandardBone::RightUpperLeg] {
                pose.turn(leg, back);
            }
            pose
        })
    }
}

/// How far `turn` folds a joint about its hinge `axis`, in radians: its turn about the axis,
/// whatever it twists or turns sideways besides (the measure
/// [`crate::enforce_humanoid_limits`] folds by).
fn fold_rad(turn: Quat, axis: Vec3) -> f32 {
    let along = Vec3::new(turn.x, turn.y, turn.z).dot(axis);
    let (along, w) = if turn.w < 0.0 {
        (-along, -turn.w)
    } else {
        (along, turn.w)
    };
    let fold = 2.0 * along.atan2(w);
    if fold.is_finite() { fold } else { 0.0 }
}

impl StandardPose {
    /// How far the knee or elbow furthest outside its hinge's range is folded past it (back
    /// past straight, or over the joint's most: [`crate::KNEE_MAX_FLEXION_DEG`],
    /// [`crate::ELBOW_MAX_FLEXION_DEG`]), in radians, and which joint; 0 and the hips when
    /// every one is inside. A joint's twist and sideways turn are not counted.
    #[must_use]
    pub fn hinge_excess(&self) -> (f32, StandardBone) {
        let mut worst = (0.0_f32, StandardBone::Hips);
        for (bone, axis, most_deg) in HUMAN_HINGES {
            let fold = fold_rad(self.rotation(bone), axis);
            let excess = (-fold).max(fold - most_deg.to_radians());
            if excess > worst.0 {
                worst = (excess, bone);
            }
        }
        worst
    }
}

impl StandardClip {
    /// The clip with every knee and elbow inside its hinge's range on every frame: a joint
    /// folded back past straight is opened to straight, and one folded over its most closed
    /// to it, by a turn about its hinge alone.
    ///
    /// Kept: every joint already in range, each joint's twist and sideways turn (unlike
    /// [`crate::enforce_humanoid_limits`], which makes each a pure hinge), the planted speed
    /// and the timing.
    #[must_use]
    pub fn within_hinges(&self) -> Self {
        self.remade(self.planted_speed_hip_heights_per_s(), |_, source| {
            let mut pose = source.clone();
            for (bone, axis, most_deg) in HUMAN_HINGES {
                let turn = pose.rotation(bone);
                let fold = fold_rad(turn, axis);
                let within = fold.clamp(0.0, most_deg.to_radians());
                if within != fold {
                    let back = Quat::from_axis_angle(axis, within - fold);
                    pose.set_rotation(bone, (turn * back).normalized());
                }
            }
            pose
        })
    }
}
