use crate::clip::StandardClip;
use crate::error::RigError;
use crate::fixtures::{
    LEG_SCALE, TEST_CONVENTION, clip, conventions, direction, maren, pointed_nodes, second_rig,
};
use crate::math::{Mat4, Transform};
use crate::profile::RigProfile;
use crate::rig::{Rig, RigClip};
use crate::skeleton::StandardBone;

const WALK: &str = "maren/maren-walking.glb";
const CAST: &str = "maren/maren-action-125.glb";
/// The frame time clips are imported at (the Meshy clips' own 30 a second).
const FRAME_S: f32 = 1.0 / 30.0;

fn mixamo_profile(rig: &Rig) -> RigProfile {
    RigProfile::new(
        rig,
        conventions().get("mixamo").expect("mixamo is in the table"),
    )
    .expect("the rig matches")
}

fn import(file: &str) -> (RigClip, StandardClip) {
    let source = clip(file);
    let profile = mixamo_profile(source.rig());
    let standard = StandardClip::import(file, &source, &profile, FRAME_S);
    (source, standard)
}

fn worlds(rig: &Rig, locals: &[Transform]) -> Vec<Mat4> {
    let mut worlds = Vec::new();
    rig.world_matrices(locals, &mut worlds);
    worlds
}

/// Sample times across `clip`, on its frames.
fn times(standard: &StandardClip) -> Vec<f32> {
    let frames = (standard.duration_s() / FRAME_S).round() as usize;
    (0..=frames)
        .step_by(3)
        .map(|frame| frame as f32 * FRAME_S)
        .collect()
}

#[test]
fn marens_rig_matches_every_standard_bone_by_its_mixamo_names() {
    let model = maren();
    let profile = mixamo_profile(&model.rig);
    assert_eq!(profile.matched_bones(), StandardBone::ALL.len());
    // Meshy rigged her 1.7 m tall; her hips stand about a metre over her toes.
    assert!(
        (0.9..1.05).contains(&profile.hip_height_m()),
        "{}",
        profile.hip_height_m()
    );
}

#[test]
fn the_node_rest_pose_is_the_skins_bind_pose() {
    let model = maren();
    let rest: Vec<Transform> = (0..model.rig.len())
        .map(|node| model.rig.rest(node))
        .collect();
    let mut joints = Vec::new();
    model
        .skin
        .joint_matrices(&worlds(&model.rig, &rest), &mut joints);
    for matrix in joints {
        for (index, value) in matrix.iter().enumerate() {
            let identity = if index % 5 == 0 { 1.0 } else { 0.0 };
            assert!((value - identity).abs() < 1e-3, "{matrix:?}");
        }
    }
}

#[test]
fn a_clip_round_trips_through_the_standard_skeleton_to_its_own_rig() {
    for file in [WALK, CAST] {
        let (source, standard) = import(file);
        let rig = source.rig();
        let profile = mixamo_profile(rig);
        let (mut expected, mut played) = (Vec::new(), Vec::new());
        for time_s in times(&standard) {
            source.locals_at(time_s, &mut expected);
            profile.pose_locals(rig, &standard.sample(time_s, false), &mut played);
            for bone in StandardBone::ALL {
                let node = profile.node(bone).expect("Maren has every bone");
                let angle = expected[node].rotation.angle_to(played[node].rotation);
                assert!(
                    angle < 0.1_f32.to_radians(),
                    "{file} {bone:?} at {time_s}: {angle}"
                );
            }
            let hips = profile.node(StandardBone::Hips).expect("hips");
            let moved = (expected[hips].translation - played[hips].translation).length();
            assert!(moved < 1e-3, "{file} hips at {time_s}: {moved} m");
        }
    }
}

#[test]
fn walking_and_casting_transfer_to_a_rig_of_other_proportions_names_and_rest_frames() {
    let table = conventions();
    let target = second_rig();
    let target_profile = RigProfile::new(
        &target,
        table.get(TEST_CONVENTION).expect("the test convention"),
    )
    .expect("the test rig matches its convention");
    assert_eq!(target_profile.matched_bones(), StandardBone::ALL.len());
    let target_bones = pointed_nodes(&target, &table, TEST_CONVENTION);
    let (mut source_locals, mut target_locals) = (Vec::new(), Vec::new());
    for file in [WALK, CAST] {
        let (source, standard) = import(file);
        let source_bones = pointed_nodes(source.rig(), &table, "mixamo");
        for time_s in times(&standard) {
            source.locals_at(time_s, &mut source_locals);
            target_profile.pose_locals(
                &target,
                &standard.sample(time_s, false),
                &mut target_locals,
            );
            let (from, to) = (
                worlds(source.rig(), &source_locals),
                worlds(&target, &target_locals),
            );
            for bone in StandardBone::ALL {
                let (Some(source_pair), Some(target_pair)) =
                    (source_bones[bone.index()], target_bones[bone.index()])
                else {
                    panic!("{bone:?} points somewhere on both rigs");
                };
                let cosine = direction(&from, source_pair).dot(direction(&to, target_pair));
                assert!(
                    cosine > 0.5_f32.to_radians().cos(),
                    "{file} {bone:?} at {time_s}: {} degrees apart",
                    cosine.clamp(-1.0, 1.0).acos().to_degrees()
                );
            }
        }
    }
}

#[test]
fn feet_travel_scales_with_hip_height() {
    let table = conventions();
    let target = second_rig();
    let target_profile = RigProfile::new(
        &target,
        table.get(TEST_CONVENTION).expect("the test convention"),
    )
    .expect("the test rig matches");
    let (source, standard) = import(WALK);
    let source_profile = mixamo_profile(source.rig());
    let hip_ratio = target_profile.hip_height_m() / source_profile.hip_height_m();
    assert!((hip_ratio - LEG_SCALE).abs() < 0.01, "{hip_ratio}");
    let foot = |profile: &RigProfile| profile.node(StandardBone::LeftFoot).expect("a left foot");
    let (mut source_locals, mut target_locals) = (Vec::new(), Vec::new());
    let (mut source_path, mut target_path) = (Vec::new(), Vec::new());
    for time_s in times(&standard) {
        source.locals_at(time_s, &mut source_locals);
        source_path.push(worlds(source.rig(), &source_locals)[foot(&source_profile)].translation());
        target_profile.pose_locals(&target, &standard.sample(time_s, false), &mut target_locals);
        target_path.push(worlds(&target, &target_locals)[foot(&target_profile)].translation());
    }
    let reach = |path: &[crate::math::Vec3], axis: fn(&crate::math::Vec3) -> f32| {
        let values: Vec<f32> = path.iter().map(axis).collect();
        let high = values.iter().copied().fold(f32::MIN, f32::max);
        let low = values.iter().copied().fold(f32::MAX, f32::min);
        high - low
    };
    for axis in [|v: &crate::math::Vec3| v.y, |v: &crate::math::Vec3| v.z] {
        let ratio = reach(&target_path, axis) / reach(&source_path, axis);
        assert!(
            (ratio - hip_ratio).abs() < 0.01 * hip_ratio,
            "{ratio} vs {hip_ratio}"
        );
    }
}

#[test]
fn a_walk_knows_its_ground_speed_and_a_cast_has_none() {
    let (_, walk) = import(WALK);
    let (_, run) = import("maren/maren-running.glb");
    let (_, cast) = import(CAST);
    let walking = walk
        .planted_speed_hip_heights_per_s()
        .expect("a walk moves its planted foot");
    let running = run
        .planted_speed_hip_heights_per_s()
        .expect("a run moves its planted foot");
    assert!((0.8..2.5).contains(&walking), "{walking}");
    assert!(running > walking * 1.4, "{running} vs {walking}");
    assert_eq!(cast.planted_speed_hip_heights_per_s(), None);
}

#[test]
fn a_standard_clip_reads_back_from_its_file() {
    let (_, walk) = import(WALK);
    let read = StandardClip::from_json(walk.to_json().as_bytes()).expect("the file reads");
    assert_eq!(read.id(), walk.id());
    assert_eq!(read.duration_s(), walk.duration_s());
    for time_s in times(&walk) {
        let (a, b) = (walk.sample(time_s, true), read.sample(time_s, true));
        for bone in StandardBone::ALL {
            // An f32 arc cosine near 1 resolves about 3e-4 radians.
            assert!(a.rotation(bone).angle_to(b.rotation(bone)) < 1e-3);
        }
    }
}

#[test]
fn a_rig_without_the_required_bones_is_refused_by_name() {
    let mut rig = maren().rig;
    for name in &mut rig.names {
        if name.contains("Leg") || name == "mixamorig:Head" {
            *name = format!("unmapped {name}");
        }
    }
    let refused = RigProfile::new(&rig, conventions().get("mixamo").expect("mixamo"));
    assert_eq!(
        refused,
        Err(RigError::MissingBones {
            bones: vec![
                StandardBone::Head,
                StandardBone::LeftUpperLeg,
                StandardBone::LeftLowerLeg,
                StandardBone::RightUpperLeg,
                StandardBone::RightLowerLeg,
            ]
        })
    );
}

#[test]
fn an_unknown_convention_is_a_typed_error() {
    assert_eq!(
        conventions().get("vrm").err(),
        Some(RigError::UnknownConvention {
            name: "vrm".to_owned()
        })
    );
}
