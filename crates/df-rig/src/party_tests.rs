//! The shared clips on every real rig of the party that is on disk (owner, 2026-12-08: "make
//! sure to get it tested with multiple characters"); a rig not yet generated is skipped.
use crate::clip::StandardClip;
use crate::fixtures::{
    BATTLE_MOBS, PARTY, clip, conventions, direction, pointed_nodes, present, read,
};
use crate::math::{Mat4, Transform};
use crate::profile::RigProfile;
use crate::rig::{Rig, RiggedModel};
use crate::skeleton::StandardBone;

const FRAME_S: f32 = 1.0 / 30.0;
/// The limbs compared between Maren's walk retargeted and a rig's own Meshy walk.
const LIMBS: [StandardBone; 8] = [
    StandardBone::LeftUpperLeg,
    StandardBone::LeftLowerLeg,
    StandardBone::RightUpperLeg,
    StandardBone::RightLowerLeg,
    StandardBone::LeftUpperArm,
    StandardBone::LeftLowerArm,
    StandardBone::RightUpperArm,
    StandardBone::RightLowerArm,
];

fn is_shoulder(bone: StandardBone) -> bool {
    matches!(
        bone,
        StandardBone::LeftShoulder | StandardBone::RightShoulder
    )
}

fn mixamo(rig: &Rig) -> RigProfile {
    RigProfile::new(rig, conventions().get("mixamo").expect("mixamo")).expect("the rig matches")
}

fn worlds(rig: &Rig, locals: &[Transform]) -> Vec<Mat4> {
    let mut worlds = Vec::new();
    rig.world_matrices(locals, &mut worlds);
    worlds
}

/// The party and battle mob rigs on disk, with their heights.
fn rigs() -> Vec<(&'static str, f32, RiggedModel)> {
    PARTY
        .iter()
        .chain(BATTLE_MOBS.iter())
        .filter(|(id, _)| present(&format!("{id}/{id}-rigged.glb")))
        .map(|(id, height)| {
            let model = RiggedModel::from_glb(&read(&format!("{id}/{id}-rigged.glb")))
                .unwrap_or_else(|error| panic!("{id}: {error}"));
            (*id, *height, model)
        })
        .collect()
}

fn marens(file: &str, id: &str) -> (crate::rig::RigClip, StandardClip) {
    let source = clip(file);
    let standard = StandardClip::import(id, &source, &mixamo(source.rig()), FRAME_S);
    (source, standard)
}

#[test]
fn every_party_rig_plays_marens_walk_and_cast_with_her_bone_directions_and_feet_down() {
    let table = conventions();
    let walk = marens("maren/maren-walking.glb", "walk");
    let cast = marens("maren/maren-action-125.glb", "cast");
    for (id, height_m, model) in rigs() {
        let profile = mixamo(&model.rig);
        assert_eq!(profile.matched_bones(), StandardBone::ALL.len(), "{id}");
        let tallest = model
            .mesh
            .positions
            .iter()
            .map(|p| p[1])
            .fold(0.0, f32::max);
        assert!(
            (tallest - height_m).abs() < 0.05 * height_m,
            "{id} is {tallest} m"
        );
        let share = profile.hip_height_m() / height_m;
        assert!(
            (0.4..0.65).contains(&share),
            "{id} hips at {share} of its height"
        );
        let target_bones = pointed_nodes(&model.rig, &table, "mixamo");
        let mut locals = Vec::new();
        let mut source_locals = Vec::new();
        let target_bind = worlds(&model.rig, &model.rig.rest);
        for (source, standard) in [&walk, &cast] {
            let source_bones = pointed_nodes(source.rig(), &table, "mixamo");
            let source_bind = worlds(source.rig(), &source.rig().rest);
            let frames = (standard.duration_s() / FRAME_S).round() as usize;
            for frame in (0..=frames).step_by(4) {
                let time_s = frame as f32 * FRAME_S;
                source.locals_at(time_s, &mut source_locals);
                profile.pose_locals(&model.rig, &standard.sample(time_s, false), &mut locals);
                let (from, to) = (
                    worlds(source.rig(), &source_locals),
                    worlds(&model.rig, &locals),
                );
                for bone in StandardBone::ALL {
                    let (Some(a), Some(b)) =
                        (source_bones[bone.index()], target_bones[bone.index()])
                    else {
                        panic!("{id} {bone:?} points somewhere");
                    };
                    // A collarbone keeps its own rig's build and turns from it as Maren's does.
                    let (expected, tolerance_deg) = if is_shoulder(bone) {
                        let turn =
                            from[a.0].rotation_quat() * source_bind[a.0].rotation_quat().inverse();
                        (turn.rotate(direction(&target_bind, b)), 2.0_f32)
                    } else {
                        (direction(&from, a), 0.5)
                    };
                    let cosine = expected.dot(direction(&to, b));
                    assert!(
                        cosine > tolerance_deg.to_radians().cos(),
                        "{id} {bone:?} {time_s}"
                    );
                }
                // The lowest foot point stays near the floor (its rest height), scaled to the rig.
                let lowest = [StandardBone::LeftToes, StandardBone::RightToes]
                    .into_iter()
                    .filter_map(|bone| profile.node(bone))
                    .map(|node| to[node].translation().y)
                    .fold(f32::MAX, f32::min);
                assert!(
                    lowest.abs() < 0.08 * height_m,
                    "{id} toes at {lowest} m, {time_s} s"
                );
            }
        }
    }
}

#[test]
fn marens_walk_on_each_rig_is_close_to_its_own_meshy_walk() {
    let table = conventions();
    let (_, walk) = marens("maren/maren-walking.glb", "walk");
    for (id, _, model) in rigs() {
        let file = format!("{id}/{id}-walking.glb");
        if id == "maren" || !present(&file) {
            continue;
        }
        let native = clip(&file);
        let native_bones = pointed_nodes(native.rig(), &table, "mixamo");
        let target_bones = pointed_nodes(&model.rig, &table, "mixamo");
        let profile = mixamo(&model.rig);
        let (mut native_locals, mut locals) = (Vec::new(), Vec::new());
        let mut worst: f32 = 0.0;
        let mut total = 0.0;
        let mut count = 0.0;
        let frames = (walk.duration_s() / FRAME_S).round() as usize;
        for frame in (0..=frames).step_by(2) {
            let time_s = frame as f32 * FRAME_S;
            native.locals_at(time_s, &mut native_locals);
            profile.pose_locals(&model.rig, &walk.sample(time_s, false), &mut locals);
            let (own, played) = (
                worlds(native.rig(), &native_locals),
                worlds(&model.rig, &locals),
            );
            for bone in LIMBS {
                let (Some(a), Some(b)) = (native_bones[bone.index()], target_bones[bone.index()])
                else {
                    panic!("{id} {bone:?}");
                };
                let degrees = direction(&own, a)
                    .dot(direction(&played, b))
                    .clamp(-1.0, 1.0)
                    .acos()
                    .to_degrees();
                worst = worst.max(degrees);
                total += degrees;
                count += 1.0;
            }
        }
        let mean = total / count;
        println!(
            "{id}: Maren's walk against its own, limbs mean {mean:.1} worst {worst:.1} degrees"
        );
        assert!(
            mean < 3.0 && worst < 10.0,
            "{id}: mean {mean} worst {worst}"
        );
    }
}
