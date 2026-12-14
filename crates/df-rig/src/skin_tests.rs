use crate::clip::StandardClip;
use crate::fixtures::{PARTY, conventions, maren, present, read};
use crate::math::{Mat4, Vec3};
use crate::pose::StandardPose;
use crate::profile::RigProfile;
use crate::rig::RiggedModel;
use crate::skeleton::StandardBone;
use crate::skin::{LEAST_WEIGHT, may_share};

fn profile(model: &RiggedModel) -> RigProfile {
    RigProfile::new(&model.rig, conventions().get("mixamo").expect("mixamo"))
        .expect("the rig matches")
}

/// The skin slot of `bone` in `model`.
fn slot(model: &RiggedModel, profile: &RigProfile, bone: StandardBone) -> u16 {
    let node = profile.node(bone).expect("the bone");
    let index = model
        .skin
        .joints
        .iter()
        .position(|&joint| joint == node)
        .expect("the bone is a joint");
    u16::try_from(index).expect("a small skin")
}

/// Every vertex: weights sum to 1, none below the sliver floor, and none from a region its
/// owner cannot bend with.
fn assert_clean(model: &RiggedModel, profile: &RigProfile, label: &str) {
    let bone_of = |slot: u16| {
        let node = model.skin.joints[usize::from(slot)];
        std::iter::successors(Some(node), |&next| model.rig.parent(next))
            .find_map(|next| profile.bone_of(next))
    };
    for (vertex, (slots, weights)) in model
        .mesh
        .joints
        .iter()
        .zip(&model.mesh.weights)
        .enumerate()
    {
        let sum: f32 = weights.iter().sum();
        assert!(
            (sum - 1.0).abs() < 1e-4,
            "{label} vertex {vertex} sums to {sum}"
        );
        let owner = (0..4)
            .max_by(|&a, &b| weights[a].total_cmp(&weights[b]))
            .expect("four slots");
        for index in 0..4 {
            if index == owner || weights[index] == 0.0 {
                continue;
            }
            assert!(
                weights[index] >= LEAST_WEIGHT,
                "{label} vertex {vertex} sliver"
            );
            if let (Some(owner_bone), Some(other)) = (bone_of(slots[owner]), bone_of(slots[index]))
            {
                assert!(
                    may_share(owner_bone, other),
                    "{label} vertex {vertex}: {owner_bone:?} bends with {other:?}"
                );
            }
        }
    }
}

#[test]
fn a_hand_resting_on_a_thigh_and_an_inner_thigh_lose_the_limb_they_cannot_bend_with() {
    let mut model = maren();
    let profile = profile(&model);
    let hand = slot(&model, &profile, StandardBone::LeftHand);
    let thigh = slot(&model, &profile, StandardBone::LeftUpperLeg);
    let other_thigh = slot(&model, &profile, StandardBone::RightUpperLeg);
    let hips = slot(&model, &profile, StandardBone::Hips);
    let chest = slot(&model, &profile, StandardBone::Chest);
    // A hand vertex with thigh weight (an I-pose hand on its leg), an inner thigh with the other
    // leg's weight, a hip vertex with both thighs (the crotch, kept) and unnormalised weights.
    model.mesh.joints[0] = [hand, thigh, 0, 0];
    model.mesh.weights[0] = [0.7, 0.3, 0.0, 0.0];
    model.mesh.joints[1] = [thigh, other_thigh, hips, 0];
    model.mesh.weights[1] = [0.6, 0.25, 0.15, 0.0];
    model.mesh.joints[2] = [hips, thigh, other_thigh, chest];
    model.mesh.weights[2] = [0.495, 0.25, 0.25, 0.005];
    model.mesh.joints[3] = [thigh, hips, 0, 0];
    model.mesh.weights[3] = [1.2, 0.4, 0.0, 0.0];
    // An inner thigh without the hips among its joints takes the hips in the other leg's slot.
    model.mesh.joints[4] = [thigh, other_thigh, hand, hand];
    model.mesh.weights[4] = [0.55, 0.45, 0.0, 0.0];
    model.repair_skin(&profile);
    assert_eq!(model.mesh.joints[4][1], hips);
    assert_eq!(model.mesh.weights[4], [0.55, 0.45, 0.0, 0.0]);
    assert_eq!(model.mesh.weights[0], [1.0, 0.0, 0.0, 0.0]);
    // The other thigh's weight goes to the hips, already in the vertex.
    assert_eq!(model.mesh.weights[1], [0.6, 0.0, 0.4, 0.0]);
    let crotch = model.mesh.weights[2];
    assert!((crotch[0] - 0.5).abs() < 1e-6 && crotch[1] == 0.25 && crotch[2] == 0.25);
    assert_eq!(crotch[3], 0.0);
    assert!((model.mesh.weights[3][0] - 0.75).abs() < 1e-6);
    assert_clean(&model, &profile, "maren");
}

#[test]
fn every_party_rig_is_clean_after_repair_and_a_second_repair_changes_nothing() {
    let mut repaired = 0;
    for (id, _) in PARTY {
        let file = format!("{id}/{id}-rigged.glb");
        if !present(&file) {
            continue;
        }
        let mut model = RiggedModel::from_glb(&read(&file)).expect("the rig reads");
        let profile = profile(&model);
        let first = model.repair_skin(&profile);
        assert_clean(&model, &profile, id);
        let once = model.mesh.weights.clone();
        let second = model.repair_skin(&profile);
        assert_eq!(second.cross_region_vertices, 0, "{id}");
        assert_eq!(model.mesh.weights, once, "{id}");
        eprintln!("{id}: {first:?}");
        repaired += 1;
    }
    assert!(repaired >= 1);
}

/// `model` posed as `pose`: each vertex skinned.
fn skinned(model: &RiggedModel, profile: &RigProfile, pose: &StandardPose) -> Vec<Vec3> {
    let (mut locals, mut worlds, mut joints) = (Vec::new(), Vec::new(), Vec::new());
    profile.pose_locals(&model.rig, pose, &mut locals);
    model.rig.world_matrices(&locals, &mut worlds);
    model.skin.joint_matrices(&worlds, &mut joints);
    model
        .mesh
        .positions
        .iter()
        .zip(&model.mesh.joints)
        .zip(&model.mesh.weights)
        .map(|((position, slots), weights)| {
            let point = Vec3::from_array(*position);
            slots
                .iter()
                .zip(weights)
                .fold(Vec3::ZERO, |sum, (slot, weight)| {
                    sum + Mat4(joints[usize::from(*slot)]).transform_point(point) * *weight
                })
        })
        .collect()
}

/// Each vertex's distance from the nearest bone it is weighted to, `model` posed as `pose`
/// (its bind pose for `None`); a bone is the segment from its joint to its nearest child joint.
fn bone_distances(
    model: &RiggedModel,
    profile: &RigProfile,
    pose: Option<&StandardPose>,
) -> Vec<f32> {
    let rig = &model.rig;
    let (mut locals, mut worlds) = (Vec::new(), Vec::new());
    let points = match pose {
        Some(pose) => {
            profile.pose_locals(rig, pose, &mut locals);
            rig.world_matrices(&locals, &mut worlds);
            skinned(model, profile, pose)
        }
        None => {
            worlds = model
                .skin
                .inverse_binds
                .iter()
                .map(|inverse| inverse.inverse_affine().expect("an invertible bind"))
                .collect();
            model
                .mesh
                .positions
                .iter()
                .map(|p| Vec3::from_array(*p))
                .collect()
        }
    };
    let at = |slot: usize| match pose {
        Some(_) => worlds[model.skin.joints[slot]].translation(),
        None => worlds[slot].translation(),
    };
    let segments: Vec<Vec<(Vec3, Vec3)>> = (0..model.skin.joints.len())
        .map(|slot| {
            let node = model.skin.joints[slot];
            let mut ends: Vec<(Vec3, Vec3)> = (0..model.skin.joints.len())
                .filter(|&child| rig.parent(model.skin.joints[child]) == Some(node))
                .map(|child| (at(slot), at(child)))
                .collect();
            if ends.is_empty() {
                ends.push((at(slot), at(slot)));
            }
            ends
        })
        .collect();
    points
        .iter()
        .zip(model.mesh.joints.iter().zip(&model.mesh.weights))
        .map(|(point, (slots, weights))| {
            slots
                .iter()
                .zip(weights)
                .filter(|(_, weight)| **weight >= LEAST_WEIGHT)
                .flat_map(|(slot, _)| segments[usize::from(*slot)].iter())
                .map(|&(from, to)| {
                    let along = to - from;
                    let share = if along.dot(along) > 1e-12 {
                        ((*point - from).dot(along) / along.dot(along)).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    (*point - (from + along * share)).length()
                })
                .fold(f32::MAX, f32::min)
        })
        .collect()
}

/// The standard poses rubric 29 is judged in: the ready stance, a walk's strides, a swing and
/// the fall's end.
fn rubric_poses() -> Vec<(&'static str, StandardPose)> {
    let mut poses = Vec::new();
    for (id, shares) in [
        ("combat_idle", &[0.0, 0.5][..]),
        ("walk", &[0.25, 0.75][..]),
        ("attack", &[0.2, 0.37, 0.6][..]),
        ("dying_backwards", &[1.0][..]),
    ] {
        let clip = StandardClip::from_json(&read(&format!("clips/{id}.clip.json")))
            .expect("the clip reads");
        for share in shares {
            poses.push((id, clip.sample(clip.duration_s() * share, false)));
        }
    }
    poses
}

/// Rubric 29: once repaired, no rig's cloth tears into spikes. In the ready stance, a walk, a
/// swing and lying dead, no vertex is pulled more than 0.25 m further from the bones it
/// follows than it was modelled, and no triangle edge grows more than 0.25 m (a fan of spikes
/// is long thin triangles). Measured on every built-in rig and the uploaded test rigs.
#[test]
fn no_rig_s_cloth_stretches_into_spikes_standing_walking_swinging_or_dead() {
    const MOST_M: f32 = 0.25;
    let scratch = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scratch");
    let mut rigs: Vec<(String, Vec<u8>, f32)> = PARTY
        .iter()
        .filter(|(id, _)| present(&format!("{id}/{id}-rigged.glb")))
        .map(|(id, height_m)| {
            (
                (*id).to_owned(),
                read(&format!("{id}/{id}-rigged.glb")),
                *height_m,
            )
        })
        .collect();
    for (label, file, height_m) in [
        ("bram-z", "alpha154-samples/bram-z-rigged.glb", 1.95),
        (
            "charged_slash-242",
            "alpha154-clips/charged_slash-242.glb",
            1.7,
        ),
    ] {
        if let Ok(bytes) = std::fs::read(scratch.join(file)) {
            rigs.push((label.to_owned(), bytes, height_m));
        }
    }
    let poses = rubric_poses();
    let mut failures = Vec::new();
    for (label, bytes, height_m) in &rigs {
        let mut model = RiggedModel::from_glb(bytes).expect("the rig reads");
        let profile = profile(&model);
        let repair = model.repair_skin(&profile);
        let (low, high) = model
            .mesh
            .positions
            .iter()
            .fold((f32::MAX, f32::MIN), |(low, high), p| {
                (low.min(p[1]), high.max(p[1]))
            });
        let to_m = height_m / (high - low);
        let modelled = bone_distances(&model, &profile, None);
        let mut row = format!("{label:<18} welds {:5} |", repair.welded_triangles);
        for (clip, pose) in &poses {
            let posed = bone_distances(&model, &profile, Some(pose));
            let pulled = posed
                .iter()
                .zip(&modelled)
                .map(|(now, then)| (now - then) * to_m)
                .fold(0.0_f32, f32::max);
            let points = skinned(&model, &profile, pose);
            let grown = model
                .mesh
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
                .map(|(a, b)| {
                    let (a, b) = (a as usize, b as usize);
                    let then = (Vec3::from_array(model.mesh.positions[a])
                        - Vec3::from_array(model.mesh.positions[b]))
                    .length();
                    ((points[a] - points[b]).length() - then) * to_m
                })
                .fold(0.0_f32, f32::max);
            row += &format!(" {clip} {pulled:.2}/{grown:.2}");
            if pulled > MOST_M || grown > MOST_M {
                failures.push(format!(
                    "{label} {clip}: pulled {pulled:.3} m, edge +{grown:.3} m"
                ));
            }
        }
        eprintln!("{row}");
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
