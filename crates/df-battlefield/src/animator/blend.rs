//! Clip/procedural sampling, inertialized crossfade chains, and upper-body pose layering.

use std::collections::BTreeMap;
use std::f32::consts::PI;

use df_rig::{MotionBackend, MotionTransition, Quat, StandardBone, StandardClip, StandardPose};

use crate::models::{AnimState, ClipEntry, Motion, Procedural};

use super::feed::roll_time;
use super::math::{LEGS, UPPER_BODY_BONES, X, about, ease, slerp_bones};
use super::procedural::{FLINCH_MS, STRIKE_MS, breathe, flinch, stand, strike, tuck_roll};

/// How long one motion's switch into the next takes to settle, in milliseconds.
pub const CROSSFADE_MS: f64 = 200.0;
/// How far apart the poses an inertialized switch reads its velocities from, in milliseconds
/// (one clip frame).
pub(crate) const MOTION_FRAME_MS: f64 = 1000.0 / 30.0;
/// How many switches still settling are kept behind the current one (a switch mid-switch starts
/// from the pose the earlier one was blending): a bound on the work of a burst of interrupts,
/// each switch reading the one before it twice.
const FADE_DEPTH: usize = 6;
/// How long a figure fallen by a clip takes to get up: its fall's last pose blended into its
/// stance (no get-up clip yet).
pub const GET_UP_MS: f64 = 600.0;

#[derive(Debug, Clone, Copy)]
pub(crate) struct ActionSpec {
    pub state: AnimState,
    pub at_ms: f64,
    pub variant: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Playing {
    pub variant: u64,
    pub performance: Option<crate::performance::Performance>,
    pub state: AnimState,
    pub motion: Motion,
    pub started_ms: f64,
    pub rate: f32,
    /// When an action ends; `None` for a base state, which loops (or holds its last frame).
    pub until_ms: Option<f64>,
    /// The manifest's entry of the clip it plays: its window and whether it holds.
    pub clip: Option<ClipEntry>,
}

/// A switch from one motion to the one after it: what played, when it switched, and the switch
/// that motion was itself still settling from (so an interrupt starts from the pose on screen).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Fade {
    pub from: Playing,
    pub since_ms: f64,
    pub prior: Option<Box<Fade>>,
}

impl Fade {
    /// Getting up from a held fall is an eased blend of its own, [`GET_UP_MS`] long.
    pub(crate) fn gets_up(&self) -> bool {
        self.from.clip.as_ref().is_some_and(|clip| clip.hold)
    }

    pub(crate) fn length_ms(&self) -> f64 {
        if self.gets_up() {
            GET_UP_MS
        } else {
            CROSSFADE_MS
        }
    }
}

/// The switches of `fade`'s chain a switch reading it from `read_ms` on still sees: each kept
/// while it is still settling when the switch after it reads it (a frame before that switch),
/// at most [`FADE_DEPTH`] deep.
pub(crate) fn still_settling(
    fade: Option<Box<Fade>>,
    read_ms: f64,
    depth: usize,
) -> Option<Box<Fade>> {
    let mut fade =
        fade.filter(|fade| depth <= FADE_DEPTH && read_ms < fade.since_ms + fade.length_ms())?;
    fade.prior = still_settling(
        fade.prior.take(),
        fade.since_ms - MOTION_FRAME_MS,
        depth + 1,
    );
    Some(fade)
}

/// Whether `state` can layer onto the upper body while lower-body locomotion keeps striding.
pub(crate) fn is_upper_body_action(state: AnimState) -> bool {
    matches!(
        state,
        AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical | AnimState::Parry
    )
}

/// Composites `upper`'s torso, head, and arms onto `base` while preserving `base`'s hips and
/// lower-body stride so foot-placement IK remains grounded with zero sliding.
pub(crate) fn blend_upper_body(base: &mut StandardPose, upper: &StandardPose, weight: f32) {
    let w = weight.clamp(0.0, 1.0);
    if w <= 0.0 {
        return;
    }
    let spine_w = w * 0.65;
    base.set_rotation(
        StandardBone::Spine,
        base.rotation(StandardBone::Spine)
            .slerp(upper.rotation(StandardBone::Spine), spine_w),
    );
    slerp_bones(base, upper, &UPPER_BODY_BONES, w);
}

/// What sampling a motion needs besides the motion: its clips, the rig's bind pose, and how far
/// an idle's breath runs ahead of the clock.
pub(crate) struct MotionClock<'a> {
    pub clips: &'a BTreeMap<String, StandardClip>,
    pub bind: &'a StandardPose,
    pub breath_ms: f64,
}

impl MotionClock<'_> {
    /// `playing` at `now_ms`, an idle on its breath clock.
    pub(crate) fn sample(&self, playing: &Playing, now_ms: f64) -> StandardPose {
        let at_ms = if playing.state == AnimState::Idle {
            now_ms + self.breath_ms
        } else {
            now_ms
        };
        let mut pose = sample(playing, self.clips, self.bind, at_ms);
        if playing.state == AnimState::Idle {
            // Auto-rigs already crouched in bind (especially the berserker
            // and ogre) straighten when driven by an upright guard. Preserve
            // flexion beyond a relaxed knee, sharing it around each knee so
            // the soles keep the orientation of the clip.
            use StandardBone::*;
            let fold = [LeftLowerLeg, RightLowerLeg]
                .map(|knee| self.bind.rotation(knee).angle_to(Quat::IDENTITY));
            let extra = (fold[0].max(fold[1]) - 21_f32.to_radians()).clamp(0., 0.31);
            if extra > 0. {
                for (thigh, shin, foot) in LEGS {
                    for (bone, angle) in [(thigh, -extra), (shin, 2. * extra), (foot, -extra)] {
                        pose.set_rotation(bone, pose.rotation(bone) * about(X, angle));
                    }
                }
            }
        }
        pose
    }
}

/// `playing`'s pose at `now_ms`, settling from `fade` when one is still in progress: the
/// switch is inertialized (the outgoing pose, itself settling from any earlier switch, and
/// its velocity decay into `playing`), and getting up from a held fall eases over
/// [`GET_UP_MS`].
pub(crate) fn motion_pose(
    motion_backend: MotionBackend,
    clock: &MotionClock<'_>,
    playing: &Playing,
    fade: Option<&Fade>,
    now_ms: f64,
) -> StandardPose {
    let mut pose = clock.sample(playing, now_ms);
    let Some(fade) = fade else {
        return pose;
    };
    let elapsed_ms = now_ms - fade.since_ms;
    if elapsed_ms >= fade.length_ms() {
        return pose;
    }
    let from_at = |at_ms: f64| {
        motion_pose(
            motion_backend,
            clock,
            &fade.from,
            fade.prior.as_deref(),
            at_ms,
        )
    };
    if elapsed_ms < 0.0 {
        return from_at(now_ms);
    }
    let blender = motion_backend.blender();
    if fade.gets_up() {
        let share = ease((elapsed_ms / GET_UP_MS) as f32);
        return blender.blend(&[(&from_at(now_ms), 1.0 - share), (&pose, share)]);
    }
    let since_ms = fade.since_ms;
    let (from_prev, from) = (from_at(since_ms - MOTION_FRAME_MS), from_at(since_ms));
    let (to, to_next) = (
        clock.sample(playing, since_ms),
        clock.sample(playing, since_ms + MOTION_FRAME_MS),
    );
    let transition = MotionTransition {
        from_prev: &from_prev,
        from: &from,
        to: &to,
        to_next: &to_next,
        frame_s: (MOTION_FRAME_MS / 1000.0) as f32,
        duration_s: (CROSSFADE_MS / 1000.0) as f32,
    };
    blender.inertialize(&transition, (elapsed_ms / 1000.0) as f32, &mut pose);
    pose
}

/// `playing`'s pose at `now_ms`.
fn sample(
    playing: &Playing,
    clips: &BTreeMap<String, StandardClip>,
    bind: &StandardPose,
    now_ms: f64,
) -> StandardPose {
    let elapsed_ms = (now_ms - playing.started_ms).max(0.0);
    if let Some(performance) = &playing.performance {
        return performance.sample((elapsed_ms / 1000.0) as f32);
    }
    match &playing.motion {
        Motion::Clip(id) => clips.get(id).map_or_else(
            || stand(bind),
            |clip| {
                let played_s = (elapsed_ms / 1000.0) as f32 * playing.rate;
                let looping = playing.until_ms.is_none();
                match &playing.clip {
                    Some(entry) => {
                        let t = entry.clip_time(played_s, clip.duration_s(), looping);
                        if playing.state == AnimState::Dodge && id == "roll_dodge" {
                            let t = roll_time(t);
                            let mut pose = clip.sample(t, false);
                            tuck_roll(&mut pose, t);
                            pose
                        } else {
                            clip.sample(t, false)
                        }
                    }
                    None => clip.sample(played_s, looping),
                }
            },
        ),
        Motion::Procedural(Procedural::Breathe) => breathe(bind, now_ms),
        Motion::Procedural(Procedural::Strike) => strike(bind, (elapsed_ms / STRIKE_MS) as f32),
        Motion::Procedural(Procedural::Flinch) => {
            let mut pose = stand(bind);
            flinch(&mut pose, (PI * (elapsed_ms / FLINCH_MS) as f32).sin());
            pose
        }
        Motion::Procedural(Procedural::Lie) => stand(bind),
    }
}
