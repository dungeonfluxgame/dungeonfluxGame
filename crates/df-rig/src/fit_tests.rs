use std::f32::consts::TAU;

use crate::clip::StandardClip;
use crate::error::{ClipCause, RigError};
use crate::fit::GaitCycleCut;
use crate::math::{Quat, Vec3};
use crate::pose::StandardPose;
use crate::skeleton::StandardBone;

const FRAME_S: f32 = 1.0 / 30.0;
const SIDE: Vec3 = Vec3::new(1.0, 0.0, 0.0);

fn yaw(degrees: f32) -> Quat {
    Quat::from_axis_angle(Vec3::UP, degrees.to_radians())
}

fn pitch(degrees: f32) -> Quat {
    Quat::from_axis_angle(SIDE, degrees.to_radians())
}

fn smoothstep(share: f32) -> f32 {
    let share = share.clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

/// The way a pose's hips face about the vertical, in degrees from +Z, by their side axis.
fn heading_deg(pose: &StandardPose) -> f32 {
    let side = pose.rotation(StandardBone::Hips).rotate(SIDE);
    (-side.z).atan2(side.x).to_degrees()
}

/// How far a pose's hips are tipped from upright, in degrees.
fn tilt_deg(pose: &StandardPose) -> f32 {
    let up = pose.rotation(StandardBone::Hips).rotate(Vec3::UP);
    up.dot(Vec3::UP).clamp(-1.0, 1.0).acos().to_degrees()
}

fn clip_of(poses: Vec<StandardPose>) -> StandardClip {
    StandardClip::from_poses("test", FRAME_S, poses, None).expect("the poses make a clip")
}

/// The most any bone turns from each of `poses` to the next, in degrees, frame by frame.
fn steps_deg(poses: &[StandardPose]) -> Vec<f32> {
    poses
        .windows(2)
        .map(|pair| {
            StandardBone::ALL
                .into_iter()
                .map(|bone| pair[0].rotation(bone).angle_to(pair[1].rotation(bone)))
                .fold(0.0, f32::max)
                .to_degrees()
        })
        .collect()
}

/// A walk of `frames` frames stepping once every `cycle` frames, travelling `heading_deg` off
/// +Z at `speed` hip heights a second while it turns slowly and its spine sinks a little (so
/// no two cycles are quite alike).
fn travelling_walk(frames: usize, cycle: usize, heading_deg: f32, speed: f32) -> StandardClip {
    sinking_walk(frames, cycle, heading_deg, speed, 0.02)
}

/// [`travelling_walk`] with its spine sinking `sink_deg` a frame.
fn sinking_walk(
    frames: usize,
    cycle: usize,
    heading_deg: f32,
    speed: f32,
    sink_deg: f32,
) -> StandardClip {
    let along = yaw(heading_deg).rotate(Vec3::new(0.0, 0.0, 1.0));
    let poses = (0..frames)
        .map(|frame| {
            let phase = TAU * frame as f32 / cycle as f32;
            let swing = 28.0 * phase.sin();
            let mut pose = StandardPose::REST;
            pose.set_rotation(StandardBone::Hips, yaw(heading_deg + 0.03 * frame as f32));
            pose.set_rotation(StandardBone::Spine, pitch(sink_deg * frame as f32));
            pose.set_rotation(StandardBone::LeftUpperLeg, pitch(swing));
            pose.set_rotation(StandardBone::RightUpperLeg, pitch(-swing));
            pose.set_rotation(StandardBone::LeftLowerLeg, pitch(20.0 + 20.0 * phase.cos()));
            pose.set_rotation(
                StandardBone::RightLowerLeg,
                pitch(20.0 - 20.0 * phase.cos()),
            );
            pose.set_rotation(StandardBone::LeftUpperArm, pitch(-0.6 * swing));
            pose.set_rotation(StandardBone::RightUpperArm, pitch(0.6 * swing));
            let bob = Vec3::new(0.0, 0.02 * (2.0 * phase).cos(), 0.0);
            pose.set_hips_travel(along * (speed * FRAME_S * frame as f32) + bob);
            pose
        })
        .collect();
    clip_of(poses)
}

/// An action of `frames` frames whose hips start facing `start_deg` and turn `turn_deg` more
/// while they bend `bend_deg` forward and back and drift over the ground.
fn turning_action(frames: usize, start_deg: f32, turn_deg: f32, bend_deg: f32) -> StandardClip {
    let poses = (0..frames)
        .map(|frame| {
            let share = frame as f32 / (frames - 1) as f32;
            let turned = start_deg + turn_deg * smoothstep(share * 1.5);
            let bend = bend_deg * (share * TAU / 2.0).sin();
            let mut pose = StandardPose::REST;
            pose.set_rotation(StandardBone::Hips, yaw(turned) * pitch(bend));
            pose.set_rotation(StandardBone::RightUpperArm, pitch(-90.0 * share));
            pose.set_hips_travel(Vec3::new(0.01 * frame as f32, -0.1 * share, 0.5 * share));
            pose
        })
        .collect();
    clip_of(poses)
}

#[test]
fn a_clip_is_made_from_poses_and_refused_as_a_file_would_be() {
    let poses = vec![StandardPose::REST; 3];
    let clip = StandardClip::from_poses("made", FRAME_S, poses.clone(), Some(1.5))
        .expect("the poses make a clip");
    assert_eq!(clip.id(), "made");
    assert_eq!(clip.poses(), poses.as_slice());
    assert_eq!(clip.planted_speed_hip_heights_per_s(), Some(1.5));
    let read = StandardClip::from_json(clip.to_json().as_bytes()).expect("its file reads back");
    assert_eq!(read, clip);

    let empty = RigError::InvalidClip {
        cause: ClipCause::Empty,
    };
    let refused = |frame_s, poses, speed| StandardClip::from_poses("made", frame_s, poses, speed);
    assert_eq!(refused(FRAME_S, Vec::new(), None), Err(empty.clone()));
    assert_eq!(refused(0.0, poses.clone(), None), Err(empty.clone()));
    assert_eq!(refused(FRAME_S, poses, Some(f32::NAN)), Err(empty));
}

#[test]
fn a_travelling_walk_is_cut_to_a_straight_loop_in_place() {
    let (cycle, speed) = (30, 1.4);
    let walk = travelling_walk(120, cycle, 20.0, speed);
    let fit = walk
        .cut_gait_cycle("walk_cycle", &GaitCycleCut::default())
        .expect("the walk holds a cycle");
    assert_eq!(fit.last_frame - fit.first_frame, cycle, "one cycle");
    assert!(fit.first_frame >= 12, "the lead-in is left out");
    assert!((fit.heading_rad.to_degrees() - 20.0).abs() < 0.5);
    assert!((fit.turn_rad.to_degrees() - 0.03 * cycle as f32).abs() < 0.1);
    assert!(fit.pose_gap < 0.01, "the loop closes on like poses");

    let poses = fit.clip.poses();
    assert_eq!(fit.clip.id(), "walk_cycle");
    assert_eq!(poses.len(), cycle + 1);
    assert_eq!(poses[cycle], poses[0], "the last pose is the first again");

    // The planted speed is the travel taken out, over the cycle's time.
    let source = walk.poses();
    let removed = source[fit.last_frame].hips_travel() - source[fit.first_frame].hips_travel();
    let removed_speed = removed.x.hypot(removed.z) / (cycle as f32 * FRAME_S);
    let planted = fit
        .clip
        .planted_speed_hip_heights_per_s()
        .expect("a cycle has a planted speed");
    assert!((planted - removed_speed).abs() < 1e-4);
    assert!((planted - speed).abs() < 1e-3);

    // It plays in place, travelling along +Z, keeping its bob. The source's hips turn 0.03
    // degrees a frame off the way it travels: the cycle faces as its middle frame did, the
    // turn across it taken out.
    let facing_deg = 0.03 * (fit.first_frame as f32 + 0.5 * cycle as f32);
    let mean = poses[..cycle]
        .iter()
        .fold(Vec3::ZERO, |sum, pose| sum + pose.hips_travel())
        * (1.0 / cycle as f32);
    assert!(mean.x.abs() < 1e-4 && mean.z.abs() < 1e-4);
    for pose in poses {
        let place = pose.hips_travel();
        assert!(place.x.abs() < 0.01 && place.z.abs() < 0.01, "in place");
        assert!(
            (heading_deg(pose) - facing_deg).abs() < 0.1,
            "facing as it did"
        );
    }
    let heights: Vec<f32> = poses.iter().map(|pose| pose.hips_travel().y).collect();
    let bob = heights.iter().copied().fold(f32::MIN, f32::max)
        - heights.iter().copied().fold(f32::MAX, f32::min);
    assert!((bob - 0.04).abs() < 0.005, "the bob is kept");
}

#[test]
fn a_walk_that_does_not_repeat_is_closed_with_no_jump_at_its_seam() {
    // The spine sinks half a degree a frame: a cycle's two ends are 15 degrees apart.
    let (cycle, sink_deg) = (30, 0.5);
    let walk = sinking_walk(120, cycle, 0.0, 1.4, sink_deg);
    let fit = walk
        .cut_gait_cycle("walk_cycle", &GaitCycleCut::default())
        .expect("the walk holds a cycle");
    assert_eq!(fit.last_frame - fit.first_frame, cycle, "one cycle");
    let poses = fit.clip.poses();
    assert_eq!(poses[cycle], poses[0], "the last pose is the first again");

    // Round the loop the spine never turns much faster than it sinks: the 15 degrees are
    // taken up over the cycle's last quarter, not in one frame.
    let spine = |frame: usize| poses[frame % cycle].rotation(StandardBone::Spine);
    let step_deg = |frame: usize| spine(frame).angle_to(spine(frame + 1)).to_degrees();
    let most = (0..cycle).map(step_deg).fold(0.0, f32::max);
    assert!(most < 3.5, "the spine turns {most} degrees in a frame");
    // The cycle leaves its seam as fast as it came to it.
    let (into, out_of) = (step_deg(cycle - 1), step_deg(0));
    assert!(
        (into - out_of).abs() < 0.2,
        "the spine comes to the seam at {into} degrees a frame and leaves at {out_of}"
    );
    // Outside the closing stretch the frames are the source's own.
    let source = walk.poses();
    for frame in 0..cycle * 3 / 4 {
        let own = source[fit.first_frame + frame].rotation(StandardBone::Spine);
        let off = spine(frame).angle_to(own).to_degrees();
        assert!(off < 0.1, "frame {frame} is {off} degrees off its source");
    }
}

#[test]
fn a_clip_with_no_cycle_is_refused() {
    let no_cycle = RigError::InvalidClip {
        cause: ClipCause::NoGaitCycle,
    };
    let cut = GaitCycleCut::default();
    let short = travelling_walk(10, 30, 0.0, 1.4);
    assert_eq!(short.cut_gait_cycle("cycle", &cut), Err(no_cycle.clone()));
    let on_the_spot = travelling_walk(120, 30, 0.0, 0.0);
    assert_eq!(on_the_spot.cut_gait_cycle("cycle", &cut), Err(no_cycle));
}

#[test]
fn the_overlay_fit_turns_a_spin_into_a_limited_trunk_twist() {
    let most_twist_deg = 70.0_f32;
    let action = turning_action(60, 30.0, 150.0, 60.0);
    let fitted = action.overlay_fitted(most_twist_deg.to_radians());
    assert_eq!(fitted.poses().len(), action.poses().len());
    assert_eq!(fitted.planted_speed_hip_heights_per_s(), None);
    let mut most_twisted = 0.0_f32;
    for (pose, source) in fitted.poses().iter().zip(action.poses()) {
        assert!(heading_deg(pose).abs() < 2.0, "the hips keep facing +Z");
        assert!(
            (tilt_deg(pose) - tilt_deg(source)).abs() < 0.5,
            "the bend is kept"
        );
        let twist = pose.rotation(StandardBone::Spine)
            * pose.rotation(StandardBone::Chest)
            * pose.rotation(StandardBone::UpperChest);
        let twisted = twist.angle_to(Quat::IDENTITY).to_degrees();
        assert!(
            twisted <= most_twist_deg + 1e-3,
            "twisted {twisted} degrees"
        );
        most_twisted = most_twisted.max(twisted);
        let (place, was) = (pose.hips_travel(), source.hips_travel());
        assert_eq!((place.x, place.y, place.z), (0.0, was.y, 0.0));
        assert_eq!(
            pose.rotation(StandardBone::RightUpperArm),
            source.rotation(StandardBone::RightUpperArm)
        );
    }
    assert!(most_twisted > 60.0, "the trunk takes the swing");

    // A bend alone is no turn: nothing is twisted.
    let bow = turning_action(60, 0.0, 0.0, 80.0);
    for pose in bow.overlay_fitted(most_twist_deg.to_radians()).poses() {
        let twisted = pose.rotation(StandardBone::Spine).angle_to(Quat::IDENTITY);
        assert!(twisted.to_degrees() < 0.5);
    }
}

#[test]
fn holding_the_facing_limits_the_hips_turn_and_lunges_ahead() {
    let (most_turn_deg, most_twist_deg) = (25.0_f32, 70.0_f32);
    let hold = |clip: &StandardClip| {
        clip.facing_held(most_turn_deg.to_radians(), most_twist_deg.to_radians())
    };
    // The hips turn a quarter turn to the figure's left and lunge that way.
    let frames = 60;
    let poses = (0..frames)
        .map(|frame| {
            let share = frame as f32 / (frames - 1) as f32;
            let turned = (90.0 * smoothstep(share * 2.0)).to_radians();
            let mut pose = StandardPose::REST;
            pose.set_rotation(
                StandardBone::Hips,
                yaw(turned.to_degrees()) * pitch(20.0 * share),
            );
            pose.set_rotation(StandardBone::RightUpperArm, pitch(-90.0 * share));
            let lunged = smoothstep((share - 0.5) * 2.0);
            pose.set_hips_travel(Vec3::new(lunged, -0.1 * share, 0.0));
            pose
        })
        .collect();
    let action = clip_of(poses);
    let fitted = hold(&action);
    assert_eq!(fitted.poses().len(), action.poses().len());
    assert_eq!(fitted.planted_speed_hip_heights_per_s(), None);
    let trunk = |pose: &StandardPose| {
        (pose.rotation(StandardBone::Spine)
            * pose.rotation(StandardBone::Chest)
            * pose.rotation(StandardBone::UpperChest))
        .angle_to(Quat::IDENTITY)
        .to_degrees()
    };
    for (pose, source) in fitted.poses().iter().zip(action.poses()) {
        assert!(
            heading_deg(pose).abs() <= most_turn_deg + 0.01,
            "the hips keep facing ahead"
        );
        assert!(
            (tilt_deg(pose) - tilt_deg(source)).abs() < 0.5,
            "the bend is kept"
        );
        assert!(trunk(pose) <= most_twist_deg + 1e-3);
        assert_eq!(pose.hips_travel().y, source.hips_travel().y);
        assert_eq!(
            pose.rotation(StandardBone::RightUpperArm),
            source.rotation(StandardBone::RightUpperArm)
        );
    }
    // What the hips do not turn, the trunk does: together most of the quarter turn.
    let (last, source) = (&fitted.poses()[frames - 1], &action.poses()[frames - 1]);
    assert!(heading_deg(source) > 89.0);
    assert!(
        heading_deg(last) + trunk(last) > 70.0,
        "the swing still goes round"
    );
    // The lunge the source made the way it had turned (+X) is made as far, nearly ahead.
    let lunge = last.hips_travel();
    assert!(
        (Vec3::new(lunge.x, 0.0, lunge.z).length() - 1.0).abs() < 0.02,
        "{lunge:?}"
    );
    assert!(lunge.z > 0.9 && lunge.x.abs() < 0.45, "{lunge:?}");

    // An action that keeps within the limit's gentle part is all but unchanged.
    let still = turning_action(60, 0.0, 4.0, 30.0);
    for (pose, source) in hold(&still).poses().iter().zip(still.poses()) {
        assert!((heading_deg(pose) - heading_deg(source)).abs() < 0.1);
        assert!((pose.hips_travel() - source.hips_travel()).length() < 1e-3);
    }
    // A spin past half a turn is not lost: the hips stay ahead through all of it.
    let spin = turning_action(90, 0.0, 400.0, 0.0);
    for pose in hold(&spin).poses() {
        assert!(heading_deg(pose).abs() <= most_turn_deg + 0.01);
    }
}

#[test]
fn easing_starts_and_ends_on_the_guard_and_adds_no_jump() {
    let action = turning_action(90, 0.0, 150.0, 20.0);
    let mut guard = StandardPose::REST;
    guard.set_rotation(StandardBone::LeftUpperArm, pitch(-40.0));
    guard.set_hips_travel(Vec3::new(0.0, -0.05, 0.0));
    let eased = action.eased_to(Some(&guard), Some(&guard));
    let (raw, poses) = (action.poses(), eased.poses());
    assert_eq!(poses.len(), raw.len());
    assert_eq!(poses[0], guard);
    assert_eq!(poses[raw.len() - 1], guard);

    // The middle is the clip's own: at least a fifth of it, whatever the ends needed.
    let untouched = (0..raw.len())
        .filter(|&frame| poses[frame] == raw[frame])
        .count();
    assert!(untouched >= raw.len() / 5, "{untouched} frames untouched");
    assert_eq!(poses[raw.len() / 2], raw[raw.len() / 2]);

    // No frame turns over 15 degrees more than the clip itself does there.
    for (frame, (eased_step, raw_step)) in steps_deg(poses).iter().zip(steps_deg(raw)).enumerate() {
        assert!(
            *eased_step <= raw_step + 15.0,
            "frame {frame}: {eased_step} degrees against the clip's {raw_step}"
        );
    }
    let slides = poses
        .windows(2)
        .map(|pair| (pair[1].hips_travel() - pair[0].hips_travel()).length())
        .fold(0.0, f32::max);
    assert!(slides < 0.06, "the hips slide {slides} hip heights a frame");
}

#[test]
fn easing_onto_its_own_first_pose_closes_a_loop() {
    let action = turning_action(60, 0.0, 25.0, 10.0);
    let first = action.poses()[0].clone();
    let looped = action.eased_to(None, Some(&first));
    assert_eq!(looped.poses()[0], first, "the start is left alone");
    assert_eq!(looped.poses()[59], first);
    assert_eq!(looped.poses()[20], action.poses()[20]);
}

#[test]
fn pitching_the_trunk_leaves_the_thighs_where_they_point() {
    let walk = travelling_walk(40, 30, 35.0, 1.4);
    let pitched = walk.trunk_pitched(8.0_f32.to_radians());
    assert_eq!(
        pitched.planted_speed_hip_heights_per_s(),
        walk.planted_speed_hip_heights_per_s()
    );
    for (pose, source) in pitched.poses().iter().zip(walk.poses()) {
        assert!((tilt_deg(pose) - 8.0).abs() < 0.01, "tipped 8 degrees");
        // Forward is the way the hips face: their up axis leans that way.
        let up = pose.rotation(StandardBone::Hips).rotate(Vec3::UP);
        let ahead = source
            .rotation(StandardBone::Hips)
            .rotate(Vec3::new(0.0, 0.0, 1.0));
        assert!(up.dot(ahead) > 0.0, "tipped forward");
        assert!((heading_deg(pose) - heading_deg(source)).abs() < 0.01);
        assert_eq!(pose.hips_travel(), source.hips_travel());
        for leg in [StandardBone::LeftUpperLeg, StandardBone::RightUpperLeg] {
            let thigh = pose.rotation(StandardBone::Hips) * pose.rotation(leg);
            let was = source.rotation(StandardBone::Hips) * source.rotation(leg);
            // (An angle between two near-equal f32 rotations reads up to 0.05 degrees.)
            assert!(thigh.angle_to(was).to_degrees() < 0.1, "{leg:?} moved");
        }
        assert_eq!(
            pose.rotation(StandardBone::Spine),
            source.rotation(StandardBone::Spine)
        );
    }
}

/// A knee bent backwards and an elbow folded over its most are brought back inside their
/// hinges by a turn about the hinge alone: the joints' twist stays, and joints in range and
/// everything else are untouched.
#[test]
fn hinges_are_folded_back_inside_their_range_and_keep_their_twist() {
    let knee = StandardBone::LeftLowerLeg;
    let elbow = StandardBone::RightLowerArm;
    let fine = StandardBone::RightLowerLeg;
    // The forearm's twist is about its length (the right arm lies along -X).
    let twist = Quat::from_axis_angle(SIDE, 40.0_f32.to_radians());
    let poses: Vec<StandardPose> = (0..20)
        .map(|frame| {
            let share = frame as f32 / 19.0;
            let mut pose = StandardPose::REST;
            // The knee goes from 30 degrees folded to 25 degrees bent backwards.
            let fold = 30.0 - 55.0 * share;
            pose.set_rotation(knee, Quat::from_axis_angle(SIDE, fold.to_radians()));
            pose.set_rotation(fine, Quat::from_axis_angle(SIDE, 70.0_f32.to_radians()));
            // The elbow folds from 100 to 170 degrees, the forearm twisted.
            let fold = Quat::from_axis_angle(Vec3::UP, (100.0 + 70.0 * share).to_radians());
            pose.set_rotation(elbow, (twist * fold).normalized());
            pose
        })
        .collect();
    let clip = StandardClip::from_poses("bent", FRAME_S, poses, Some(1.2)).expect("a clip");
    let (worst, joint) = clip.poses()[19].hinge_excess();
    assert_eq!(joint, knee);
    assert!(
        (worst.to_degrees() - 25.0).abs() < 0.1,
        "{}",
        worst.to_degrees()
    );
    assert_eq!(clip.poses()[0].hinge_excess(), (0.0, StandardBone::Hips));

    let within = clip.within_hinges();
    assert_eq!(within.planted_speed_hip_heights_per_s(), Some(1.2));
    for (pose, source) in within.poses().iter().zip(clip.poses()) {
        assert!(pose.hinge_excess().0.to_degrees() < 0.05);
        assert_eq!(pose.rotation(fine), source.rotation(fine));
        assert_eq!(pose.hips_travel(), source.hips_travel());
    }
    // In range it is the source; out of range the knee is straight, and the elbow at its
    // most with its twist kept.
    assert_eq!(within.poses()[0], clip.poses()[0]);
    let last = &within.poses()[19];
    assert!(last.rotation(knee).angle_to(Quat::IDENTITY).to_degrees() < 0.05);
    let most = Quat::from_axis_angle(Vec3::UP, crate::ELBOW_MAX_FLEXION_DEG.to_radians());
    let wanted = (twist * most).normalized();
    assert!(last.rotation(elbow).angle_to(wanted).to_degrees() < 0.1);
}
