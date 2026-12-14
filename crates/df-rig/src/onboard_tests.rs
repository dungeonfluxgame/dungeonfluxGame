//! Tests of the rig fit (`onboard.rs`): every rigged model of the battle's assets and the two
//! custom heroes fit by their convention, and copies of them changed the ways a new rig source
//! may differ (other names, no names, shared names, more nodes, mislabelled sides, a missing
//! marker, centimetres, Z-up, a joint too many in a limb) fit by structure or fail the check
//! that names the fault and are then fitted by a proposal.
use std::path::PathBuf;

use crate::convention::Conventions;
use crate::error::{FitCause, RigError};
use crate::fixtures::{BATTLE_MOBS, PARTY, maren, present, read};
use crate::glb::rewrite_glb_nodes;
use crate::math::{Mat4, Quat, Transform, Vec3};
use crate::onboard::{SkinCounts, fit_model};
use crate::profile::RigProfile;
use crate::rig::{Rig, RiggedModel};
use crate::skeleton::StandardBone;
use crate::{
    Axis, FitCheckId, FitOutcome, FitSource, FittedHand, ProposedBone, RIG_FIT_FORMAT,
    RestPoseKind, RigFit, RigProposal, conform_glb, fit_rig, skeleton_outline,
};

/// The two custom heroes of the rig explorer, with the heights they are meant to stand.
const CUSTOM_HEROES: [(&str, &str, f32); 2] = [
    (
        "bram_custom",
        "scratch/alpha154-samples/bram-z-rigged.glb",
        1.95,
    ),
    (
        "silvain_custom",
        "scratch/alpha154-clips/charged_slash-242.glb",
        1.70,
    ),
];

const ONE_SKIN: SkinCounts = SkinCounts {
    skins: 1,
    skinned_meshes: 1,
};

fn table() -> Conventions {
    Conventions::from_json(&read("skeletons.json")).expect("the table reads")
}

/// The height a model stands when no fixture lists one: a medium figure's. A fit's height
/// only scales its measures.
const UNLISTED_HEIGHT_M: f32 = 1.75;

/// Every real model there is to fit: its id, height and bytes. The battle's models are every
/// `<id>/<id>-rigged.glb` of the assets, so a model that arrives is fitted with no edit here.
/// The custom heroes are scratch files, so a checkout without them fits the assets alone.
fn real_models() -> Vec<(String, f32, Vec<u8>)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut ids: Vec<String> = std::fs::read_dir(root.join("assets/battle/models"))
        .expect("the models folder is in the assets")
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|id| present(&format!("{id}/{id}-rigged.glb")))
        .collect();
    ids.sort();
    let mut models: Vec<(String, f32, Vec<u8>)> = ids
        .into_iter()
        .map(|id| {
            let listed = PARTY
                .iter()
                .chain(&BATTLE_MOBS)
                .find(|(name, _)| *name == id);
            let height = listed.map_or(UNLISTED_HEIGHT_M, |(_, height)| *height);
            let bytes = read(&format!("{id}/{id}-rigged.glb"));
            (id, height, bytes)
        })
        .collect();
    for (id, file, height) in CUSTOM_HEROES {
        if let Ok(bytes) = std::fs::read(root.join(file)) {
            models.push((id.to_owned(), height, bytes));
        }
    }
    models
}

fn fit(model: RiggedModel, height_m: f32, proposal: Option<&RigProposal>) -> RigFit {
    fit_model(model, ONE_SKIN, height_m, &table(), proposal).expect("the model is read")
}

fn failed(fit: &RigFit) -> Vec<FitCheckId> {
    fit.report.with_outcome(FitOutcome::Fail)
}

fn number(fit: &RigFit, id: FitCheckId, name: &str) -> f32 {
    *fit.report
        .check(id)
        .unwrap_or_else(|| panic!("{} ran", id.key()))
        .numbers
        .get(name)
        .unwrap_or_else(|| panic!("{} has {name}", id.key()))
}

/// Each standard bone's node and its tips' nodes.
fn mapped(fit: &RigFit) -> Vec<(StandardBone, Option<usize>, Vec<usize>)> {
    StandardBone::ALL
        .into_iter()
        .map(|bone| {
            let tips = fit.tips.get(&bone).into_iter().flatten();
            (
                bone,
                fit.bones.get(&bone).map(|node| node.node),
                tips.map(|tip| tip.node).collect(),
            )
        })
        .collect()
}

fn proposal_of(fit: &RigFit) -> RigProposal {
    RigProposal {
        bones: fit
            .bones
            .iter()
            .map(|(bone, node)| ProposedBone {
                bone: *bone,
                node: node.node,
            })
            .collect(),
        up: None,
        facing: None,
    }
}

fn strip_names(rig: &mut Rig) {
    for (index, name) in rig.names.iter_mut().enumerate() {
        *name = format!("joint_{index}");
    }
}

/// Lists `rig`'s nodes again, each after its parent.
fn reorder(rig: &mut Rig) {
    let below = |parent: Option<usize>| {
        let parents = rig.parents.clone();
        (0..parents.len())
            .rev()
            .filter(move |node| parents[*node] == parent)
    };
    let mut order = Vec::new();
    let mut stack: Vec<usize> = below(None).collect();
    while let Some(node) = stack.pop() {
        order.push(node);
        stack.extend(below(Some(node)));
    }
    rig.order = order;
}

fn add_node(rig: &mut Rig, name: &str, parent: Option<usize>, rest: Transform) -> usize {
    rig.names.push(name.to_owned());
    rig.parents.push(parent);
    rig.rest.push(rest);
    rig.len() - 1
}

fn node(rig: &Rig, name: &str) -> usize {
    rig.find(name).expect("the rig has the node")
}

/// A root above every root, a helper between the hips and a leg, a target under a hand, and a
/// joint on the chest that binds no skin.
fn add_root_and_helpers(model: &mut RiggedModel) {
    let rig = &mut model.rig;
    let roots: Vec<usize> = (0..rig.len())
        .filter(|node| rig.parents[*node].is_none())
        .collect();
    let root = add_node(rig, "scene_root", None, Transform::IDENTITY);
    for old in roots {
        rig.parents[old] = Some(root);
    }
    let hips = node(rig, "mixamorig:Hips");
    let helper = add_node(rig, "leg_helper", Some(hips), Transform::IDENTITY);
    let leg = node(rig, "mixamorig:LeftUpLeg");
    rig.parents[leg] = Some(helper);
    let hand = node(rig, "mixamorig:RightHand");
    add_node(rig, "ik_target", Some(hand), Transform::IDENTITY);
    let chest = node(rig, "mixamorig:Spine2");
    let prop = add_node(
        rig,
        "prop",
        Some(chest),
        Transform {
            translation: Vec3::new(0.0, 0.05, -0.1),
            ..Transform::IDENTITY
        },
    );
    reorder(rig);
    model.skin.joints.push(prop);
    model.skin.inverse_binds.push(Mat4::IDENTITY);
}

fn swap_side_names(rig: &mut Rig) {
    for name in &mut rig.names {
        *name = name
            .replace("Left", "\u{0}")
            .replace("Right", "Left")
            .replace('\u{0}', "Right");
    }
}

/// Takes leaf `removed` out of the model: the node, its joint, and its slot in every vertex.
fn remove_leaf(model: &mut RiggedModel, removed: usize) {
    let rig = &mut model.rig;
    assert!(!rig.parents.contains(&Some(removed)), "a leaf");
    rig.names.remove(removed);
    rig.parents.remove(removed);
    rig.rest.remove(removed);
    let shift = |index: usize| if index > removed { index - 1 } else { index };
    for parent in rig.parents.iter_mut().flatten() {
        *parent = shift(*parent);
    }
    rig.order.retain(|at| *at != removed);
    for at in &mut rig.order {
        *at = shift(*at);
    }
    let skin = &mut model.skin;
    let slot = skin
        .joints
        .iter()
        .position(|joint| *joint == removed)
        .expect("a joint");
    skin.joints.remove(slot);
    skin.inverse_binds.remove(slot);
    for joint in &mut skin.joints {
        *joint = shift(*joint);
    }
    let mesh = &mut model.mesh;
    for (slots, weights) in mesh.joints.iter_mut().zip(&mut mesh.weights) {
        for (at, weight) in slots.iter_mut().zip(weights) {
            if usize::from(*at) == slot {
                (*at, *weight) = (0, 0.0);
            } else if usize::from(*at) > slot {
                *at -= 1;
            }
        }
    }
}

/// The model with every length `factor` times as long.
fn scale(model: &mut RiggedModel, factor: f32) {
    for rest in &mut model.rig.rest {
        rest.translation = rest.translation * factor;
    }
    for inverse in &mut model.skin.inverse_binds {
        for value in &mut inverse.0[12..15] {
            *value *= factor;
        }
    }
    for position in &mut model.mesh.positions {
        *position = position.map(|value| value * factor);
    }
}

/// The turn that stands a Y-up figure facing +Z on its feet in a Z-up space, facing -Y.
fn z_up_turn() -> Quat {
    Quat::from_axis_angle(Vec3::new(1.0, 0.0, 0.0), 90.0_f32.to_radians())
}

fn turn_roots(rig: &mut Rig, turn: Quat) {
    for node in 0..rig.len() {
        if rig.parents[node].is_none() {
            let rest = &mut rig.rest[node];
            rest.rotation = (turn * rest.rotation).normalized();
            rest.translation = turn.rotate(rest.translation);
        }
    }
}

/// Puts the left hand's fingertip marker between the forearm and the hand, where the hand
/// stands: the arm then has a joint more than a shoulder, an upper arm, a forearm and a hand.
fn splice_marker_into_arm(rig: &mut Rig) {
    let marker = node(rig, "mixamorig:LeftHandMiddle4");
    let hand = node(rig, "mixamorig:LeftHand");
    rig.parents[marker] = rig.parents[hand];
    rig.parents[hand] = Some(marker);
    (rig.rest[marker], rig.rest[hand]) = (rig.rest[hand], Transform::IDENTITY);
    reorder(rig);
}

#[test]
fn every_real_model_fits_by_its_convention_with_no_check_failing() {
    let conventions = table();
    let models = real_models();
    assert!(models.len() >= PARTY.len() + BATTLE_MOBS.len());
    for (id, height_m, glb) in models {
        let fit = fit_rig(&glb, height_m, &conventions, None).expect("the model reads");
        let warned = fit.report.with_outcome(FitOutcome::Warn);
        eprintln!("{id}: {:?}, warnings {warned:?}", fit.source);
        assert!(fit.passes(), "{id}: failed {:?}", failed(&fit));
        assert_eq!(
            fit.source,
            FitSource::Convention {
                name: "mixamo".to_owned()
            },
            "{id}"
        );
        let ran: Vec<FitCheckId> = fit.report.checks.iter().map(|check| check.id).collect();
        assert_eq!(ran, FitCheckId::ALL, "{id}");
        assert!(fit.is_upright(), "{id}");
        assert_eq!(fit.bones.len(), StandardBone::ALL.len(), "{id}");
        let measures = fit.measures.as_ref().expect("a passing fit has measures");
        assert!((measures.body.unit_m - 1.0).abs() < 0.02, "{id}");
        for hand in [measures.left_hand, measures.right_hand] {
            let FittedHand::Measured { measure } = hand else {
                panic!("{id}: {hand:?}");
            };
            assert!(
                measure.thumb_side_agrees && measure.palm_side_agrees,
                "{id}"
            );
        }
        assert_eq!(measures.sockets.len(), crate::SOCKET_COUNT, "{id}");
        let profile = RigProfile::new(
            &RiggedModel::from_glb(&glb).expect("reads").rig,
            &fit.convention().expect("mapped"),
        )
        .expect("the fit's convention names the rig");
        assert!((profile.hip_height_m() - measures.body.hip_height_m).abs() < 0.03);
    }
}

#[test]
fn the_custom_heroes_short_arms_are_flagged_and_not_refused() {
    let conventions = table();
    for (id, height_m, glb) in real_models() {
        if id != "silvain_custom" {
            continue;
        }
        let fit = fit_rig(&glb, height_m, &conventions, None).expect("the model reads");
        assert!(fit.passes());
        let proportions = fit.report.check(FitCheckId::Proportions).expect("it ran");
        assert_eq!(proportions.outcome, FitOutcome::Warn);
        assert!(number(&fit, FitCheckId::Proportions, "forearm_m") < 0.18);
        assert_eq!(
            fit.measures.expect("measured").rest_pose,
            RestPoseKind::TPose
        );
    }
}

#[test]
fn a_skeleton_with_no_names_fits_by_structure_to_the_same_bones() {
    let conventions = table();
    for (id, height_m, glb) in real_models() {
        let named = fit_rig(&glb, height_m, &conventions, None).expect("the model reads");
        let mut model = RiggedModel::from_glb(&glb).expect("the model reads");
        strip_names(&mut model.rig);
        let inferred = fit(model, height_m, None);
        assert_eq!(inferred.source, FitSource::Inferred, "{id}");
        assert!(inferred.passes(), "{id}: failed {:?}", failed(&inferred));
        assert_eq!(mapped(&inferred), mapped(&named), "{id}");
        assert_eq!(
            inferred.measures.expect("measured").body,
            named.measures.expect("measured").body,
            "{id}"
        );
    }
}

#[test]
fn bones_renamed_with_another_prefix_fit_by_structure() {
    let named = fit(maren(), 1.7, None);
    let mut model = maren();
    for name in &mut model.rig.names {
        *name = name.replace("mixamorig:", "Hero_Rig|");
    }
    let renamed = fit(model, 1.7, None);
    assert_eq!(renamed.source, FitSource::Inferred);
    assert!(renamed.passes(), "failed {:?}", failed(&renamed));
    assert_eq!(mapped(&renamed), mapped(&named));
    let hips = &renamed.bones[&StandardBone::Hips];
    assert_eq!(hips.name, "Hero_Rig|Hips");
}

#[test]
fn an_extra_root_and_helper_nodes_do_not_change_the_fit() {
    let named = fit(maren(), 1.7, None);
    let mut model = maren();
    add_root_and_helpers(&mut model);
    strip_names(&mut model.rig);
    let helped = fit(model, 1.7, None);
    assert_eq!(helped.source, FitSource::Inferred);
    assert!(helped.passes(), "failed {:?}", failed(&helped));
    assert_eq!(mapped(&helped), mapped(&named));
    assert_eq!(number(&helped, FitCheckId::OneSkeleton, "joints"), 29.0);
}

#[test]
fn sides_swapped_in_the_names_but_not_in_space_fit_by_where_the_limbs_are() {
    let named = fit(maren(), 1.7, None);
    let mut model = maren();
    swap_side_names(&mut model.rig);
    assert_eq!(
        model.rig.name(named.bones[&StandardBone::LeftHand].node),
        "mixamorig:RightHand"
    );
    let swapped = fit(model, 1.7, None);
    assert_eq!(swapped.source, FitSource::Inferred);
    assert!(swapped.passes(), "failed {:?}", failed(&swapped));
    assert_eq!(mapped(&swapped), mapped(&named));
}

#[test]
fn a_map_with_the_arms_on_the_wrong_sides_fails_the_sides_check() {
    use StandardBone as B;
    let named = fit(maren(), 1.7, None);
    let mut proposal = proposal_of(&named);
    let other = |bone: B| match bone {
        B::LeftShoulder => B::RightShoulder,
        B::LeftUpperArm => B::RightUpperArm,
        B::LeftLowerArm => B::RightLowerArm,
        B::LeftHand => B::RightHand,
        B::RightShoulder => B::LeftShoulder,
        B::RightUpperArm => B::LeftUpperArm,
        B::RightLowerArm => B::LeftLowerArm,
        B::RightHand => B::LeftHand,
        bone => bone,
    };
    for proposed in &mut proposal.bones {
        proposed.bone = other(proposed.bone);
    }
    let wrong = fit(maren(), 1.7, Some(&proposal));
    assert_eq!(wrong.source, FitSource::Advised);
    assert!(!wrong.passes());
    assert!(failed(&wrong).contains(&FitCheckId::Sides));
    assert_eq!(number(&wrong, FitCheckId::Sides, "on_the_wrong_side"), 2.0);
}

#[test]
fn a_missing_fingertip_marker_still_fits_and_the_hand_says_how_it_measured() {
    for strip in [false, true] {
        let mut model = maren();
        let marker = node(&model.rig, "mixamorig:LeftHandMiddle4");
        remove_leaf(&mut model, marker);
        if strip {
            strip_names(&mut model.rig);
        }
        let unmarked = fit(model, 1.7, None);
        assert!(unmarked.passes(), "failed {:?}", failed(&unmarked));
        assert_eq!(unmarked.source == FitSource::Inferred, strip);
        assert!(!unmarked.tips.contains_key(&StandardBone::LeftHand));
        assert_eq!(unmarked.tips[&StandardBone::RightHand].len(), 1);
        let measures = unmarked.measures.as_ref().expect("measured");
        match measures.left_hand {
            FittedHand::Measured { measure } => {
                assert!(measure.length_m > 0.1 && measure.length_m < 0.3);
            }
            FittedHand::Unmeasured { cause } => eprintln!("the unmarked hand: {cause:?}"),
        }
        assert!(unmarked.report.check(FitCheckId::Hands).is_some());
    }
}

#[test]
fn a_model_in_centimetres_fits_with_its_unit_measured() {
    let named = fit(maren(), 1.7, None);
    let mut model = maren();
    scale(&mut model, 100.0);
    let scaled = fit(model, 1.7, None);
    assert!(scaled.passes(), "failed {:?}", failed(&scaled));
    let (metres, centimetres) = (
        named.measures.expect("measured").body,
        scaled.measures.expect("measured").body,
    );
    assert!((centimetres.unit_m - 0.01 * metres.unit_m).abs() < 1e-5);
    assert!((centimetres.hip_height_m - metres.hip_height_m).abs() < 1e-3);
    assert!((centimetres.arm_span_m - metres.arm_span_m).abs() < 1e-3);
}

#[test]
fn a_z_up_model_fits_with_a_warning_and_stands_upright_when_asked() {
    let named = fit(maren(), 1.7, None);
    let mut model = maren();
    turn_roots(&mut model.rig, z_up_turn());
    for strip in [false, true] {
        let mut model = model.clone();
        if strip {
            strip_names(&mut model.rig);
        }
        let turned = fit(model.clone(), 1.7, None);
        assert!(turned.passes(), "failed {:?}", failed(&turned));
        assert_eq!(
            (turned.up, turned.facing),
            (Some(Axis::PosZ), Some(Axis::NegY))
        );
        let axes = turned.report.check(FitCheckId::Axes).expect("it ran");
        assert_eq!(axes.outcome, FitOutcome::Warn);
        assert_eq!(mapped(&turned), mapped(&named));
        let (was, now) = (
            &named.measures.as_ref().expect("measured").body,
            &turned.measures.as_ref().expect("measured").body,
        );
        assert!((was.hip_height_m - now.hip_height_m).abs() < 1e-3);
        assert!((was.unit_m - now.unit_m).abs() < 1e-3);
        turned.upright(&mut model);
        let profile = RigProfile::new(&model.rig, &turned.convention().expect("mapped"))
            .expect("the fit's convention names the rig");
        assert!((profile.hip_height_m() * now.unit_m - now.hip_height_m).abs() < 1e-3);
    }
}

#[test]
fn a_limb_with_a_joint_too_many_fails_its_named_check_until_a_proposal_fits_it() {
    use StandardBone as B;
    let named = fit(maren(), 1.7, None);
    let mut model = maren();
    splice_marker_into_arm(&mut model.rig);
    // By its names the marker is no longer past the hand it is the tip of.
    let by_name = fit(model.clone(), 1.7, None);
    assert_eq!(failed(&by_name), [FitCheckId::ChainOrder]);
    strip_names(&mut model.rig);
    let unnamed = fit(model.clone(), 1.7, None);
    assert!(!unnamed.passes());
    assert_eq!(unnamed.source, FitSource::Inferred);
    assert_eq!(failed(&unnamed), [FitCheckId::BonesMapped]);
    assert_eq!(
        number(&unnamed, FitCheckId::BonesMapped, "required_missing"),
        3.0
    );
    assert!(unnamed.measures.is_none());
    assert!(unnamed.convention().is_err());

    let proposal = proposal_of(&named);
    let advised = fit(model.clone(), 1.7, Some(&proposal));
    assert_eq!(advised.source, FitSource::Advised);
    assert!(advised.passes(), "failed {:?}", failed(&advised));
    for bone in B::ALL {
        assert_eq!(advised.bones[&bone].node, named.bones[&bone].node);
    }
    assert!(!advised.tips.contains_key(&B::LeftHand));

    // The marker put forward as the forearm: in order, and a forearm of no length.
    let mut wrong = proposal.clone();
    let marker = model
        .rig
        .parent(named.bones[&B::LeftHand].node)
        .expect("spliced");
    for proposed in &mut wrong.bones {
        if proposed.bone == B::LeftLowerArm {
            proposed.node = marker;
        }
    }
    let refused = fit(model.clone(), 1.7, Some(&wrong));
    assert!(!refused.passes());
    assert!(failed(&refused).contains(&FitCheckId::Symmetry));

    // A forearm put above its upper arm is out of order.
    let mut reversed = proposal.clone();
    for proposed in &mut reversed.bones {
        proposed.bone = match proposed.bone {
            B::LeftUpperArm => B::LeftLowerArm,
            B::LeftLowerArm => B::LeftUpperArm,
            bone => bone,
        };
    }
    let refused = fit(model.clone(), 1.7, Some(&reversed));
    assert_eq!(failed(&refused), [FitCheckId::ChainOrder]);

    // A proposal that names a node the file lacks, or leaves a bone out, maps too little.
    let mut short = proposal;
    short.bones.retain(|proposed| proposed.bone != B::Head);
    short.bones.push(ProposedBone {
        bone: B::Head,
        node: 10_000,
    });
    let refused = fit(model, 1.7, Some(&short));
    assert_eq!(failed(&refused), [FitCheckId::BonesMapped]);
}

#[test]
fn a_fit_reads_back_from_its_json_and_another_format_is_refused() {
    let fit = fit(maren(), 1.7, None);
    let json = fit.to_json();
    assert_eq!(RigFit::from_json(json.as_bytes()).expect("reads back"), fit);
    assert!(json.contains("\"left_upper_arm\""));
    let other = json.replace(RIG_FIT_FORMAT, "df-rig rig fit 0");
    assert_eq!(
        RigFit::from_json(other.as_bytes()),
        Err(RigError::InvalidFit {
            cause: FitCause::UnknownFormat
        })
    );
    assert!(matches!(
        RigFit::from_json(b"{}"),
        Err(RigError::InvalidFit {
            cause: FitCause::UnreadableJson { .. }
        })
    ));
    let proposal = proposal_of(&fit);
    let text = serde_json::to_string(&proposal).expect("writes");
    assert_eq!(
        serde_json::from_str::<RigProposal>(&text).expect("reads"),
        proposal
    );
}

#[test]
fn a_height_that_is_no_length_is_refused() {
    for height_m in [0.0, -1.7, f32::NAN, f32::INFINITY] {
        assert_eq!(
            fit_rig(&read("maren/maren-rigged.glb"), height_m, &table(), None),
            Err(RigError::InvalidFit {
                cause: FitCause::InvalidHeight
            })
        );
    }
}

#[test]
fn a_file_fitted_by_structure_conforms_to_the_table_and_then_fits_by_name() {
    let conventions = table();
    let glb = read("maren/maren-rigged.glb");
    let named = fit_rig(&glb, 1.7, &conventions, None).expect("reads");
    assert_eq!(
        conform_glb(&glb, &named, &conventions, "mixamo").expect("conforms"),
        glb
    );
    let rig = RiggedModel::from_glb(&glb).expect("reads").rig;
    let names: Vec<(usize, String)> = (0..rig.len())
        .map(|node| (node, format!("joint_{node}")))
        .collect();
    // Unnamed and Z-up: the left hand now called what the table calls the right one.
    let mut names = names;
    let (left, right) = (
        node(&rig, "mixamorig:LeftHand"),
        node(&rig, "mixamorig:RightHand"),
    );
    names[left].1 = "mixamorig:RightHand".to_owned();
    names[right].1 = "stray".to_owned();
    let foreign = rewrite_glb_nodes(&glb, Some(z_up_turn()), &names).expect("rewrites");
    let inferred = fit_rig(&foreign, 1.7, &conventions, None).expect("reads");
    assert_eq!(inferred.source, FitSource::Inferred);
    assert!(inferred.passes() && !inferred.is_upright());

    let conformed = conform_glb(&foreign, &inferred, &conventions, "mixamo").expect("conforms");
    let again = fit_rig(&conformed, 1.7, &conventions, None).expect("reads");
    assert_eq!(
        again.source,
        FitSource::Convention {
            name: "mixamo".to_owned()
        }
    );
    assert!(again.passes() && again.is_upright());
    assert_eq!(mapped(&again), mapped(&named));
    let (was, now) = (
        named.measures.expect("measured").body,
        again.measures.expect("measured").body,
    );
    assert!((was.hip_height_m - now.hip_height_m).abs() < 1e-3);
    let conformed_rig = RiggedModel::from_glb(&conformed).expect("reads").rig;
    RigProfile::new(
        &conformed_rig,
        conventions.get("mixamo").expect("in the table"),
    )
    .expect("the table's convention names the conformed rig");

    assert!(matches!(
        conform_glb(&foreign, &inferred, &conventions, "no_such"),
        Err(RigError::UnknownConvention { .. })
    ));
}

/// Renumbers `model`'s nodes so that nodes `a` and `b` trade indices.
fn trade_indices(model: &mut RiggedModel, a: usize, b: usize) {
    let trade = |node: usize| match node {
        node if node == a => b,
        node if node == b => a,
        node => node,
    };
    let rig = &mut model.rig;
    rig.names.swap(a, b);
    rig.parents.swap(a, b);
    rig.rest.swap(a, b);
    for parent in rig.parents.iter_mut().flatten() {
        *parent = trade(*parent);
    }
    for node in &mut rig.order {
        *node = trade(*node);
    }
    for joint in &mut model.skin.joints {
        *joint = trade(*joint);
    }
}

#[test]
fn nodes_that_share_a_name_cannot_fail_the_fit() {
    let whole = fit(maren(), 1.7, None);

    // Every node has one name: there is nothing to go by but the structure.
    let mut model = maren();
    for name in &mut model.rig.names {
        *name = "Bone".to_owned();
    }
    let fitted = fit(model, 1.7, None);
    assert_eq!(fitted.source, FitSource::Inferred);
    assert!(fitted.passes(), "failed {:?}", failed(&fitted));
    assert_eq!(mapped(&fitted), mapped(&whole));
    let body = |fit: &RigFit| fit.measures.as_ref().expect("measured").body.clone();
    assert_eq!(body(&fitted), body(&whole));
    assert!(number(&fitted, FitCheckId::BonesMapped, "names_shared") > 20.0);

    // The head has the hips' name and comes before them: the table's names no longer give a
    // whole map, and the hips are not the first node of their name.
    let mut model = maren();
    let (head, hips) = (
        node(&model.rig, "mixamorig:Head"),
        node(&model.rig, "mixamorig:Hips"),
    );
    assert!(head < hips);
    model.rig.names[head] = "mixamorig:Hips".to_owned();
    let fitted = fit(model, 1.7, None);
    assert_eq!(fitted.source, FitSource::Inferred);
    assert!(fitted.passes(), "failed {:?}", failed(&fitted));
    assert_eq!(mapped(&fitted), mapped(&whole));

    // A node that binds no skin has the hips' name and comes before them: of the two the
    // table's name means the joint, and the fit is still by the table.
    let mut model = maren();
    let armature = node(&model.rig, "Armature");
    trade_indices(&mut model, armature, 0);
    model.rig.names[0] = "mixamorig:Hips".to_owned();
    assert_eq!(model.rig.find("mixamorig:Hips"), Some(0));
    let fitted = fit(model, 1.7, None);
    assert_eq!(
        fitted.source,
        FitSource::Convention {
            name: "mixamo".to_owned()
        }
    );
    assert!(fitted.passes(), "failed {:?}", failed(&fitted));
    assert!((body(&fitted).hip_height_m - body(&whole).hip_height_m).abs() < 1e-4);
    assert_eq!(
        number(&fitted, FitCheckId::BonesMapped, "names_shared"),
        1.0
    );
}

#[test]
fn a_file_with_shared_names_conforms_to_one_no_name_is_shared_in() {
    let conventions = table();
    let glb = read("maren/maren-rigged.glb");
    let named = fit_rig(&glb, 1.7, &conventions, None).expect("reads");
    let rig = RiggedModel::from_glb(&glb).expect("reads").rig;
    let by_the_table = FitSource::Convention {
        name: "mixamo".to_owned(),
    };
    // The head named as the hips (fitted by structure), and the mesh's own node named as the
    // left hand (fitted by the table, whose name means the joint).
    let (head, hand) = (
        node(&rig, "mixamorig:Head"),
        node(&rig, "mixamorig:LeftHand"),
    );
    let mesh_node = (0..rig.len())
        .rfind(|node| rig.name(*node).starts_with("tripo_node"))
        .expect("the mesh has its node");
    for (renamed, name, source) in [
        (head, "mixamorig:Hips", FitSource::Inferred),
        (mesh_node, "mixamorig:LeftHand", by_the_table.clone()),
    ] {
        let shared = rewrite_glb_nodes(&glb, None, &[(renamed, name.to_owned())]).expect("writes");
        let fitted = fit_rig(&shared, 1.7, &conventions, None).expect("reads");
        assert_eq!(fitted.source, source);
        assert!(fitted.passes(), "{name}: failed {:?}", failed(&fitted));
        assert_eq!(mapped(&fitted), mapped(&named), "{name}");

        let conformed = conform_glb(&shared, &fitted, &conventions, "mixamo").expect("conforms");
        let conformed_rig = RiggedModel::from_glb(&conformed).expect("reads").rig;
        let mut names: Vec<&str> = (0..conformed_rig.len())
            .map(|node| conformed_rig.name(node))
            .collect();
        names.sort_unstable();
        assert!(names.windows(2).all(|pair| pair[0] != pair[1]), "{name}");
        assert_eq!(conformed_rig.find("mixamorig:LeftHand"), Some(hand));
        let again = fit_rig(&conformed, 1.7, &conventions, None).expect("reads");
        assert_eq!(again.source, by_the_table);
        assert!(again.passes(), "{name}");
        assert_eq!(mapped(&again), mapped(&named), "{name}");
    }
}

#[test]
fn a_fit_that_does_not_pass_conforms_nothing() {
    let conventions = table();
    let glb = read("maren/maren-rigged.glb");
    let mut model = maren();
    splice_marker_into_arm(&mut model.rig);
    strip_names(&mut model.rig);
    let unfitted = fit(model, 1.7, None);
    assert_eq!(
        conform_glb(&glb, &unfitted, &conventions, "mixamo"),
        Err(RigError::InvalidFit {
            cause: FitCause::Unmapped
        })
    );
}

#[test]
fn an_outline_shows_the_skeleton_alone() {
    let glb = read("maren/maren-rigged.glb");
    let model = maren();
    let outline = skeleton_outline(&glb).expect("reads");
    // The 28 joints and the armature above them; not the node that carries the mesh.
    assert_eq!(outline.nodes.len(), 29);
    assert_eq!(
        outline.nodes.iter().filter(|node| node.is_joint).count(),
        28
    );
    let skinned: usize = outline.nodes.iter().map(|node| node.skinned_vertices).sum();
    assert_eq!(skinned, model.mesh.positions.len());
    let hips = outline
        .nodes
        .iter()
        .find(|node| node.name == "mixamorig:Hips")
        .expect("shown");
    assert_eq!(hips.parent, model.rig.parent(hips.node));
    assert!(hips.length > 0.5 && hips.position[1] > 0.5);
    for (index, shown) in outline.nodes.iter().enumerate() {
        let parent_at = shown
            .parent
            .map(|parent| outline.nodes.iter().position(|node| node.node == parent));
        assert!(parent_at.is_none_or(|at| at.is_some_and(|at| at < index)));
    }
    let text = serde_json::to_string(&outline).expect("writes");
    assert!(!text.contains("tripo_node"));
}

#[test]
fn check_and_axis_keys_read_back() {
    for check in FitCheckId::ALL {
        assert_eq!(FitCheckId::from_key(check.key()), Some(check));
        let written = serde_json::to_string(&check).expect("writes");
        assert_eq!(written, format!("\"{}\"", check.key()));
    }
    for axis in Axis::ALL {
        assert_eq!(Axis::from_key(axis.key()), Some(axis));
        let written = serde_json::to_string(&axis).expect("writes");
        assert_eq!(written, format!("\"{}\"", axis.key()));
    }
    assert_eq!(FitCheckId::from_key("nonsense"), None);
}
