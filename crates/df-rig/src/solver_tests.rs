use std::path::PathBuf;

use crate::clip::StandardClip;
use crate::fixtures::{TEST_CONVENTION, conventions, maren, second_rig};
use crate::math::{Mat4, Quat, Transform, Vec3};
use crate::pose::StandardPose;
use crate::profile::RigProfile;
use crate::rig::Rig;
use crate::skeleton::StandardBone;
use crate::socket::{SocketFrame, WeaponSocket, wielder_weapon_scale};
use crate::solver::{
    BowAimInput, TwoBoneIkConfig, solve_bow_aim, solve_two_bone_arm_ik, solve_two_hand_chord,
};

fn clip_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/battle/models/clips")
        .join(format!("{name}.clip.json"))
}

fn load_standard_clip(name: &str) -> StandardClip {
    let bytes = std::fs::read(clip_path(name)).expect("clip json exists");
    StandardClip::from_json(&bytes).expect("clip parses")
}

fn mixamo_profile(rig: &Rig) -> RigProfile {
    RigProfile::new(rig, conventions().get("mixamo").unwrap()).unwrap()
}

fn pose_worlds(
    rig: &Rig,
    profile: &RigProfile,
    pose: &StandardPose,
) -> (Vec<Transform>, Vec<Mat4>) {
    let mut locals = Vec::new();
    profile.pose_locals(rig, pose, &mut locals);
    let mut worlds = Vec::new();
    rig.world_matrices(&locals, &mut worlds);
    (locals, worlds)
}

fn point_to_ray_distance(point: Vec3, origin: Vec3, unit_dir: Vec3) -> f32 {
    let rel = point - origin;
    let proj = unit_dir * rel.dot(unit_dir);
    (rel - proj).length()
}

#[test]
fn two_hand_chord_passes_weapon_shaft_through_both_palms_across_real_2h_clips() {
    let rig_maren = maren().rig;
    let profile_maren = mixamo_profile(&rig_maren);
    let rig_other = second_rig();
    let profile_other =
        RigProfile::new(&rig_other, conventions().get(TEST_CONVENTION).unwrap()).unwrap();

    let clips = [
        "axe_chop",
        "charged_slash",
        "hammer_swing",
        "two_hand_parry",
        "axe_stance",
    ];
    let heights = [1.40_f32, 1.75_f32, 2.30_f32];
    let figure_rot = Quat::from_axis_angle(Vec3::UP, 0.45);

    for clip_name in clips {
        let clip = load_standard_clip(clip_name);
        for step in 0..8 {
            let time_s = clip.duration_s() * (step as f32 / 7.0);
            let pose = clip.sample(time_s, false);

            for &(rig, profile) in &[(&rig_maren, &profile_maren), (&rig_other, &profile_other)] {
                let (_, worlds) = pose_worlds(rig, profile, &pose);
                for height_m in heights {
                    let placed = Transform {
                        translation: Vec3::new(1.0, 0.0, -2.0),
                        rotation: figure_rot,
                        scale: Vec3::splat(height_m / 1.70),
                    }
                    .matrix();
                    let right = profile
                        .socket_frame(WeaponSocket::RightHand, &worlds, &placed, figure_rot)
                        .unwrap();
                    let left = profile
                        .socket_frame(WeaponSocket::LeftHand, &worlds, &placed, figure_rot)
                        .unwrap();

                    let chord = solve_two_hand_chord(right, left, -0.36);
                    assert!((chord.origin - right.origin).length() < 1e-6);
                    let (x, y, z) = chord.basis();
                    assert!((x.cross(y).dot(z) - 1.0).abs() < 1e-4);

                    let sep = (right.origin - left.origin).length();
                    if sep >= 0.08 {
                        let dist = point_to_ray_distance(left.origin, chord.origin, y);
                        assert!(
                            dist < 1e-3,
                            "{clip_name} t={time_s} h={height_m}: left palm {dist} m off shaft"
                        );
                        // Negative secondary_grip_m puts left hand along -Y_w from right hand.
                        let along = (left.origin - chord.origin).dot(y);
                        assert!(
                            along < -0.07,
                            "{clip_name} t={time_s}: expected left trailing, got {along}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn two_hand_chord_handles_positive_secondary_grip_and_overlapping_palms() {
    let right = SocketFrame {
        origin: Vec3::new(0.0, 1.0, 0.0),
        rotation: Quat::IDENTITY,
    };
    let left_ahead = SocketFrame {
        origin: Vec3::new(0.0, 1.0, 0.30),
        rotation: Quat::IDENTITY,
    };
    let forward = solve_two_hand_chord(right, left_ahead, 0.22);
    let (_, y_fwd, _) = forward.basis();
    assert!((y_fwd - Vec3::new(0.0, 0.0, 1.0)).length() < 1e-4);

    // Overlapping palms (< 4 cm) smoothly fall back to RightHand +Y without NaN.
    let overlapping = solve_two_hand_chord(right, right, -0.20);
    let (x, y, z) = overlapping.basis();
    assert!((y - Vec3::UP).length() < 1e-5);
    assert!((x.cross(y).dot(z) - 1.0).abs() < 1e-5);
}

#[test]
fn two_bone_arm_ik_pulls_offhand_palm_onto_short_hilt_target_preserving_limb_lengths() {
    let rig = maren().rig;
    let profile = mixamo_profile(&rig);
    let clip = load_standard_clip("charged_slash");
    let pose = clip.sample(clip.duration_s() * 0.35, false);
    let (mut locals, mut worlds) = pose_worlds(&rig, &profile, &pose);

    let figure_rot = Quat::from_axis_angle(Vec3::UP, -0.3);
    let goliath_scale = 2.30 / 1.70;
    let placed = Transform {
        translation: Vec3::new(2.0, 0.0, 1.5),
        rotation: figure_rot,
        scale: Vec3::splat(goliath_scale),
    }
    .matrix();

    let upper = profile.node(StandardBone::LeftUpperArm).unwrap();
    let lower = profile.node(StandardBone::LeftLowerArm).unwrap();
    let hand = profile.node(StandardBone::LeftHand).unwrap();
    let l1_before = (worlds[lower].translation() - worlds[upper].translation()).length();
    let l2_before = (worlds[hand].translation() - worlds[lower].translation()).length();

    let right = profile
        .socket_frame(WeaponSocket::RightHand, &worlds, &placed, figure_rot)
        .unwrap();
    let left_before = profile
        .socket_frame(WeaponSocket::LeftHand, &worlds, &placed, figure_rot)
        .unwrap();
    // Place a reachable target 0.14 m away from current left palm (well above 0.10 m full_blend).
    let chord = solve_two_hand_chord(right, left_before, -0.18);
    let (_, chord_y, _) = chord.basis();
    let weapon_scale = wielder_weapon_scale(2.30);
    let hilt_target = chord.origin + chord_y * (-0.18 * weapon_scale);
    // Ensure drift exceeds 0.10 m so full_blend = 1.0 is exercised.
    let target = if (hilt_target - left_before.origin).length() >= 0.11 {
        hilt_target
    } else {
        left_before.origin + (right.origin - left_before.origin).normalized().unwrap() * 0.12
    };

    let outcome = solve_two_bone_arm_ik(
        &rig,
        &profile,
        &mut locals,
        &mut worlds,
        &placed,
        target,
        TwoBoneIkConfig::default(),
    );
    assert!(outcome.applied);
    assert!(
        (outcome.blend - 1.0).abs() < 1e-5,
        "blend={}",
        outcome.blend
    );
    assert!(
        outcome.final_error_m < 0.003,
        "palm residual error {} m (initial drift {} m)",
        outcome.final_error_m,
        outcome.initial_drift_m
    );

    // Limb lengths in rig space are strictly preserved.
    let l1_after = (worlds[lower].translation() - worlds[upper].translation()).length();
    let l2_after = (worlds[hand].translation() - worlds[lower].translation()).length();
    assert!((l1_after - l1_before).abs() < 1e-4);
    assert!((l2_after - l2_before).abs() < 1e-4);

    // Socket frame evaluated from updated worlds lands on the target palm position.
    let left_after = profile
        .socket_frame(WeaponSocket::LeftHand, &worlds, &placed, figure_rot)
        .unwrap();
    assert!((left_after.origin - target).length() < 0.003);
}

#[test]
fn two_bone_arm_ik_respects_deadzone_and_keeps_elbow_pole_stable_without_flip() {
    let rig = maren().rig;
    let profile = mixamo_profile(&rig);
    let (mut locals, mut worlds) = pose_worlds(&rig, &profile, &StandardPose::REST);
    let locals_snapshot = locals.clone();
    let worlds_snapshot = worlds.clone();

    let left = profile
        .socket_frame(
            WeaponSocket::LeftHand,
            &worlds,
            &Mat4::IDENTITY,
            Quat::IDENTITY,
        )
        .unwrap();
    // 2 cm drift is inside the 5 cm deadzone -> zero mutation.
    let small_target = left.origin + Vec3::new(-0.02, 0.0, 0.0);
    let skipped = solve_two_bone_arm_ik(
        &rig,
        &profile,
        &mut locals,
        &mut worlds,
        &Mat4::IDENTITY,
        small_target,
        TwoBoneIkConfig::default(),
    );
    assert!(!skipped.applied);
    assert_eq!(locals, locals_snapshot);
    assert_eq!(worlds, worlds_snapshot);

    // Starting from a straight T-pose arm, sweep target across a smooth arc in front of the
    // torso and verify the elbow bends continuously without flipping.
    let shoulder = worlds[profile.node(StandardBone::LeftUpperArm).unwrap()].translation();
    let lower = profile.node(StandardBone::LeftLowerArm).unwrap();
    let mut prev_elbow_offset: Option<Vec3> = None;
    let config = TwoBoneIkConfig {
        deadzone_m: 0.0,
        full_blend_m: 0.0,
        max_reach_share: 0.992,
    };
    for step in 0..8 {
        let t = step as f32 / 7.0;
        let angle = -0.35 + 0.70 * t;
        let target = shoulder + Vec3::new(0.28 * angle.cos(), -0.10 + 0.20 * t, 0.32);
        let (mut step_locals, mut step_worlds) = pose_worlds(&rig, &profile, &StandardPose::REST);
        let out = solve_two_bone_arm_ik(
            &rig,
            &profile,
            &mut step_locals,
            &mut step_worlds,
            &Mat4::IDENTITY,
            target,
            config,
        );
        assert!(out.applied);
        assert!(
            out.final_error_m < 0.005,
            "step {step}: err={}",
            out.final_error_m
        );
        let elbow_dir = (step_worlds[lower].translation() - shoulder)
            .normalized()
            .unwrap();
        if let Some(prev) = prev_elbow_offset {
            assert!(
                prev.dot(elbow_dir) > 0.75,
                "elbow flipped at step {step}: prev={prev:?}, now={elbow_dir:?}"
            );
        }
        prev_elbow_offset = Some(elbow_dir);
    }
}

#[test]
fn bow_aim_solver_converges_onto_target_and_clamps_draw_string_cleanly() {
    let rig = maren().rig;
    let profile = mixamo_profile(&rig);
    let clip = load_standard_clip("archery_shot");
    let pose = clip.sample(clip.duration_s() * 0.5, false);
    let (_, worlds) = pose_worlds(&rig, &profile, &pose);

    let left = profile
        .socket_frame(
            WeaponSocket::LeftHand,
            &worlds,
            &Mat4::IDENTITY,
            Quat::IDENTITY,
        )
        .unwrap();
    let right = profile
        .socket_frame(
            WeaponSocket::RightHand,
            &worlds,
            &Mat4::IDENTITY,
            Quat::IDENTITY,
        )
        .unwrap();

    let target = left.origin + Vec3::new(0.5, 0.2, 6.0);
    let base_input = BowAimInput {
        left_hand: left,
        right_hand: right,
        aim_target_world: Some(target),
        fallback_aim_direction: Vec3::new(0.0, 0.0, 1.0),
        aim_blend: 1.0,
        is_drawing: true,
        bowstring_top_local: Vec3::new(0.0, 0.80, -0.18),
        bowstring_bottom_local: Vec3::new(0.0, -0.80, -0.18),
        arrow_rest_local: Vec3::new(0.0, 0.04, 0.06),
        weapon_scale: 1.0,
    };

    let aimed = solve_bow_aim(&base_input);
    let (bx, by, bz) = aimed.bow_frame.basis();
    assert!((bx.cross(by).dot(bz) - 1.0).abs() < 1e-4);
    assert!((aimed.bow_frame.origin - left.origin).length() < 1e-6);

    let expected_aim = (target - left.origin).normalized().unwrap();
    assert!(
        bz.dot(expected_aim) > 0.9999,
        "bow +Z must converge onto target: dot={}",
        bz.dot(expected_aim)
    );
    assert!(
        (0.18..=0.78).contains(&aimed.draw_length_m),
        "draw_length_m={}",
        aimed.draw_length_m
    );
    let arrow_ray = (aimed.arrow_rest_world - aimed.string_nock_world)
        .normalized()
        .unwrap();
    assert!((arrow_ray - aimed.arrow_direction).length() < 1e-5);
    assert!(aimed.arrow_direction.dot(expected_aim) > 0.95);

    // Over-drawn right hand (1.5 m behind riser) clamps strictly at 0.78 m.
    let mut over_draw = base_input;
    over_draw.right_hand.origin = left.origin - expected_aim * 1.50;
    let clamped_high = solve_bow_aim(&over_draw);
    assert!((clamped_high.draw_length_m - 0.78).abs() < 1e-4);

    // Under-drawn right hand (0.02 m behind riser) clamps strictly at 0.18 m.
    let mut under_draw = base_input;
    under_draw.right_hand.origin = left.origin - expected_aim * 0.02;
    let clamped_low = solve_bow_aim(&under_draw);
    assert!((clamped_low.draw_length_m - 0.18).abs() < 1e-4);

    // Post-release (`is_drawing == false`) snaps string straight to midpoint between tips.
    let mut released = base_input;
    released.is_drawing = false;
    let at_rest = solve_bow_aim(&released);
    assert_eq!(at_rest.draw_length_m, 0.0);
    let mid = (at_rest.string_top_world + at_rest.string_bottom_world) * 0.5;
    assert!((at_rest.string_nock_world - mid).length() < 1e-5);
}
