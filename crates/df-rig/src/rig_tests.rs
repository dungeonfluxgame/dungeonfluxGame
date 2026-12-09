use crate::clip::StandardClip;
use crate::convention::Conventions;
use crate::error::{ClipCause, ConventionCause, GlbCause, RigError};
use crate::fixtures::{maren, read};
use crate::rig::{PictureKind, RigClip, RiggedModel};

#[test]
fn marens_rigged_file_reads_as_a_skinned_mesh_with_its_base_colour() {
    let model = maren();
    assert_eq!(model.skin.joints.len(), 28);
    assert_eq!(model.mesh.positions.len(), 36_263);
    assert_eq!(model.mesh.indices.len() % 3, 0);
    let picture = model.mesh.base_colour.expect("a base colour picture");
    assert_eq!(picture.kind, PictureKind::Jpeg);
    let tallest = model
        .mesh
        .positions
        .iter()
        .map(|position| position[1])
        .fold(0.0, f32::max);
    assert!((tallest - 1.7).abs() < 0.01, "{tallest}");
}

#[test]
fn a_clip_file_without_a_mesh_is_not_a_skinned_model() {
    let refused = RiggedModel::from_glb(&read("maren/maren-walking.glb"));
    assert_eq!(refused.err(), Some(RigError::NotSkinned));
}

#[test]
fn a_model_file_without_an_animation_is_not_a_clip() {
    let refused = RigClip::from_glb(&read("maren/maren-rigged.glb"));
    assert_eq!(refused.err(), Some(RigError::NoAnimation));
}

#[test]
fn bytes_that_are_not_glb_are_refused_with_their_cause() {
    assert_eq!(
        RiggedModel::from_glb(b"{\"asset\":{}}").err(),
        Some(RigError::InvalidGlb {
            cause: GlbCause::NotGlb
        })
    );
    let file = read("maren/maren-walking.glb");
    assert_eq!(
        RigClip::from_glb(&file[..file.len() / 2]).err(),
        Some(RigError::InvalidGlb {
            cause: GlbCause::Truncated
        })
    );
}

#[test]
fn a_convention_naming_a_bone_the_skeleton_lacks_is_refused() {
    let table = br#"{"conventions":{"odd":{"source":"test","bones":{"tail":["Tail"]}}}}"#;
    assert_eq!(
        Conventions::from_json(table),
        Err(RigError::InvalidConventions {
            cause: ConventionCause::UnknownBone {
                convention: "odd".to_owned(),
                bone: "tail".to_owned()
            }
        })
    );
}

#[test]
fn a_clip_file_of_another_format_or_bone_is_refused() {
    let other = br#"{"format":"other","id":"x","frame_s":0.1,
        "planted_speed_hip_heights_per_s":null,"bones":[],
        "frames":[{"rotations":[],"hips_travel":[0,0,0]}]}"#;
    assert_eq!(
        StandardClip::from_json(other).err(),
        Some(RigError::InvalidClip {
            cause: ClipCause::UnknownFormat
        })
    );
    let tail = br#"{"format":"df-rig standard clip 1","id":"x","frame_s":0.1,
        "planted_speed_hip_heights_per_s":null,"bones":["tail"],
        "frames":[{"rotations":[[0,0,0,1]],"hips_travel":[0,0,0]}]}"#;
    assert_eq!(
        StandardClip::from_json(tail).err(),
        Some(RigError::InvalidClip {
            cause: ClipCause::UnknownBone {
                bone: "tail".to_owned()
            }
        })
    );
}
