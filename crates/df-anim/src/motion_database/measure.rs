//! What a motion database's build measures from a clip and keeps in the index, so that
//! loading recomputes none of it: the stretch of a dance that loops, what casting a spell
//! looks like, and when a spell leaves the hands.
use df_rig::{Quat, StandardBone, StandardClip, StandardPose, Vec3};

use super::{MotionLoopCut, SpellDirection, SpellEffort, SpellHands, SpellShape};
use crate::body::BodyProportions;

/// The share of a clip left out at each end when looking for the stretch that loops: there a
/// dance starts from and settles back into a stand.
const LOOP_MARGIN_SHARE: f32 = 0.15;
/// The least a loop lasts, in seconds and as a share of its clip.
const LOOP_LEAST_S: f32 = 2.0;
const LOOP_LEAST_SHARE: f32 = 0.35;
/// How many frames on the poses a loop closes on are compared again: the body must be moving
/// the same way there, not only standing the same.
const LOOP_AHEAD_FRAMES: usize = 3;
/// How much a hip height of difference in the hips' height counts against a radian of mean
/// bone turn when two poses are compared.
const LOOP_HEIGHT_WEIGHT: f32 = 2.0;
/// The least the idler hand moves, as a share of what the busier one does, for a spell to be
/// cast with two hands.
const TWO_HANDS_SHARE: f32 = 0.6;
/// How far round the caster the casting hand must sweep, or the caster turn, for a spell to
/// go around, in radians (150 degrees).
const AROUND_SWEEP_RAD: f32 = 150.0 * std::f32::consts::PI / 180.0;
/// How far from the upright line through the hips a hand must be for its bearing round the
/// caster to count, in hip heights.
const AROUND_LEAST_REACH: f32 = 0.2;
/// How near the chest the casting hands are at the release for a spell cast inward, in hip
/// heights.
const INWARD_REACH: f32 = 0.3;
/// How far either side of a hint a spell's release is looked for, and with no hint how much
/// of each end of the clip is left out, in seconds.
const RELEASE_WINDOW_S: f32 = 0.7;
const RELEASE_MARGIN_S: f32 = 0.3;
/// How fast a hand must go out near a hint, as a share of the fastest it goes out anywhere,
/// for the spell to leave there.
const HINTED_SHARE: f32 = 0.5;
/// How long before its release a spell's shape is read from, in seconds.
const SHAPE_WINDOW_S: f32 = 0.35;

/// The way `pose`'s hips face about the vertical, in radians from +Z toward +X.
pub(crate) fn heading_rad(pose: &StandardPose) -> f32 {
    let side = pose
        .rotation(StandardBone::Hips)
        .rotate(Vec3::new(1.0, 0.0, 0.0));
    (-side.z).atan2(side.x)
}

/// The furthest `clip`'s hips turn from the way they first face, either way, counted through
/// whole turns, and where they face at its end, in radians.
pub(crate) fn turning(clip: &StandardClip) -> (f32, f32) {
    let mut turned = 0.0_f32;
    let mut most = 0.0_f32;
    for pair in clip.poses().windows(2) {
        let step = heading_rad(&pair[1]) - heading_rad(&pair[0]);
        turned +=
            (step + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        most = most.max(turned.abs());
    }
    (most, turned)
}

/// How far apart two poses are: the mean turn between their bones, in radians, and the
/// difference of their hips' heights.
fn pose_gap(first: &StandardPose, second: &StandardPose) -> f32 {
    let turned: f32 = StandardBone::ALL
        .into_iter()
        .map(|bone| first.rotation(bone).angle_to(second.rotation(bone)))
        .sum();
    turned / StandardBone::ALL.len() as f32
        + LOOP_HEIGHT_WEIGHT * (first.hips_travel().y - second.hips_travel().y).abs()
}

/// The stretch of `clip` that loops best: the two poses, away from its ends and at least two
/// seconds (and a third of the clip) apart, that are nearest alike and moving alike. `None`
/// for a clip too short to hold one.
pub fn loop_cut(clip: &StandardClip) -> Option<MotionLoopCut> {
    let poses = clip.poses();
    let frames = poses.len();
    let margin = (frames as f32 * LOOP_MARGIN_SHARE).ceil() as usize;
    let least = ((LOOP_LEAST_S / clip.frame_s()).ceil() as usize)
        .max((frames as f32 * LOOP_LEAST_SHARE).ceil() as usize);
    let last = frames.checked_sub(margin + LOOP_AHEAD_FRAMES + 1)?;
    let mut best: Option<MotionLoopCut> = None;
    for first_frame in margin..last.saturating_sub(least) + 1 {
        for last_frame in first_frame + least..=last {
            let gap = pose_gap(&poses[first_frame], &poses[last_frame])
                + pose_gap(
                    &poses[first_frame + LOOP_AHEAD_FRAMES],
                    &poses[last_frame + LOOP_AHEAD_FRAMES],
                );
            if best.is_none_or(|held| gap < held.pose_gap) {
                best = Some(MotionLoopCut {
                    first_frame,
                    last_frame,
                    pose_gap: gap,
                });
            }
        }
    }
    best
}

/// Where each hand is in each frame of `clip`, from the hips and in the frame the hips face
/// (x the caster's left, y up, z ahead), in hip heights; and the same for the upper chest.
fn hands(clip: &StandardClip) -> Vec<[Vec3; 3]> {
    let body = BodyProportions::standard(1.0);
    clip.poses()
        .iter()
        .map(|pose| {
            let joints = body.joint_positions(pose);
            let unturned = Quat::from_axis_angle(Vec3::UP, -heading_rad(pose));
            let from_hips = |bone: StandardBone| {
                unturned.rotate(joints[bone.index()] - joints[StandardBone::Hips.index()])
            };
            [
                from_hips(StandardBone::LeftHand),
                from_hips(StandardBone::RightHand),
                from_hips(StandardBone::UpperChest),
            ]
        })
        .collect()
}

/// How fast the hands of `placed` go out from the chest from `frame` to the next, the faster
/// hand's: a spell leaves as the hands are thrown out, not as they are brought back.
fn outward(placed: &[[Vec3; 3]], frame: usize) -> f32 {
    let out = |hand: usize| {
        (placed[frame + 1][hand] - placed[frame + 1][2]).length()
            - (placed[frame][hand] - placed[frame][2]).length()
    };
    out(0).max(out(1))
}

/// When the spell of `clip` leaves: the moment at which a hand goes out from the chest
/// fastest, in seconds, anywhere but in the clip's first and last 0.3 s (where the body
/// leaves and returns to its guard); or the like moment within 0.7 s of `hint_s`, when the
/// motion was asked to release, where a hand goes out at least half as fast there (a motion
/// model keeps loosely to the time it is asked for).
pub fn spell_release_s(clip: &StandardClip, hint_s: Option<f32>) -> f32 {
    let frame_s = clip.frame_s();
    let placed = hands(clip);
    let at = |time_s: f32| (time_s / frame_s).round().max(0.0) as usize;
    let last = placed.len().saturating_sub(2);
    let fastest = |from: usize, to: usize| {
        let (from, to) = (from.min(last), to.min(last));
        (from..=to).fold(from, |fastest, frame| {
            if placed.len() > 1 && outward(&placed, frame) > outward(&placed, fastest) {
                frame
            } else {
                fastest
            }
        })
    };
    let mut released = fastest(
        at(RELEASE_MARGIN_S),
        last.saturating_sub(at(RELEASE_MARGIN_S)),
    );
    if let Some(hint_s) = hint_s.filter(|_| placed.len() > 1) {
        let hinted = fastest(at(hint_s - RELEASE_WINDOW_S), at(hint_s + RELEASE_WINDOW_S));
        if outward(&placed, hinted) >= HINTED_SHARE * outward(&placed, released) {
            released = hinted;
        }
    }
    // The hand is fastest between this frame and the next.
    ((released as f32 + 0.5) * frame_s).min(clip.duration_s())
}

/// What casting the spell of `clip` looks like, its release at `release_s` (`None`: a hold
/// that never releases, read at its middle). From 0.35 s before the release until the hands
/// stop going out from the chest after it (the throw's end):
///
/// * two hands when the idler hand gets at least 0.6 as far from where it started the clip
///   as the busier hand does, else the busier hand alone;
/// * around when the casting hand sweeps 150 degrees round the caster over the clip, or the
///   caster turns as far; else by where the casting hands are when furthest from the chest:
///   inward within 0.3 hip heights of it, else forward, up or down, whichever they are
///   furthest;
/// * quick, standard or channel by when it releases ([`SpellShape::QUICK_S`],
///   [`SpellShape::CHANNEL_S`]); a hold is a channel;
/// * needing a free hand when cast with two hands or with the left, the off hand.
pub fn spell_shape(clip: &StandardClip, release_s: Option<f32>) -> SpellShape {
    let placed = hands(clip);
    let last = placed.len().saturating_sub(1);
    let released = release_s.map_or(last / 2, |release_s| {
        ((release_s / clip.frame_s()).round().max(0.0) as usize).min(last)
    });
    let before = (SHAPE_WINDOW_S / clip.frame_s()).round() as usize;
    let thrown = (released..last)
        .find(|frame| outward(&placed, *frame) <= 0.0)
        .unwrap_or(last);
    let window = released.saturating_sub(before)..=thrown;
    let excursion = |hand: usize| {
        window
            .clone()
            .map(|frame| (placed[frame][hand] - placed[0][hand]).length())
            .fold(0.0, f32::max)
    };
    let (left, right) = (excursion(0), excursion(1));
    let two = left.min(right) >= TWO_HANDS_SHARE * left.max(right);
    let casting: &[usize] = match (two, left > right) {
        (true, _) => &[0, 1],
        (false, true) => &[0],
        (false, false) => &[1],
    };
    // How far round the caster a hand sweeps: its bearing, followed through whole turns
    // while the hand is out from the body.
    let sweep = |hand: usize| {
        let (mut swept, mut least, mut most) = (0.0_f32, 0.0_f32, 0.0_f32);
        let mut held: Option<f32> = None;
        for frame in &placed {
            let at = frame[hand];
            if at.x.hypot(at.z) < AROUND_LEAST_REACH {
                continue;
            }
            let bearing = at.x.atan2(at.z);
            if let Some(held) = held {
                swept += (bearing - held + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
                    - std::f32::consts::PI;
                least = least.min(swept);
                most = most.max(swept);
            }
            held = Some(bearing);
        }
        most - least
    };
    let swept = casting.iter().map(|hand| sweep(*hand)).fold(0.0, f32::max);
    let reach_at = |frame: usize| {
        casting
            .iter()
            .fold(Vec3::ZERO, |sum, hand| sum + placed[frame][*hand])
            * (1.0 / casting.len() as f32)
            - placed[frame][2]
    };
    let reach = window.map(reach_at).fold(Vec3::ZERO, |furthest, reach| {
        if reach.length() > furthest.length() {
            reach
        } else {
            furthest
        }
    });
    let direction = if swept.max(turning(clip).0) >= AROUND_SWEEP_RAD {
        SpellDirection::Around
    } else if reach.length() < INWARD_REACH {
        SpellDirection::Inward
    } else if reach.z >= reach.y.abs() {
        SpellDirection::Forward
    } else if reach.y > 0.0 {
        SpellDirection::Up
    } else {
        SpellDirection::Down
    };
    let effort = match release_s {
        Some(release_s) if release_s <= SpellShape::QUICK_S => SpellEffort::Quick,
        Some(release_s) if release_s < SpellShape::CHANNEL_S => SpellEffort::Standard,
        _ => SpellEffort::Channel,
    };
    SpellShape {
        hands: if two {
            SpellHands::Two
        } else {
            SpellHands::One
        },
        direction,
        effort,
        needs_free_hand: two || casting == [0],
    }
}
