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

fn pack_test_glb(json: &str, binary: &[u8]) -> Vec<u8> {
    let mut json_bytes = json.as_bytes().to_vec();
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let mut bin_bytes = binary.to_vec();
    while !bin_bytes.len().is_multiple_of(4) {
        bin_bytes.push(0);
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin_bytes.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
    out.extend_from_slice(&bin_bytes);
    out
}

#[test]
fn viewless_animation_amplification_fails_before_oom() {
    // 1,000 channels each sampling a 65,536-element viewless VEC4 accessor would allocate ~1.25 GiB
    // without the cumulative decoded byte budget.
    let channels: Vec<&str> = (0..1_000)
        .map(|_| r#"{"sampler":0,"target":{"node":0,"path":"rotation"}}"#)
        .collect();
    let json = format!(
        concat!(
            r#"{{"nodes":[{{"name":"root"}}],"#,
            r#""accessors":["#,
            r#"{{"componentType":5126,"count":65536,"type":"SCALAR"}},"#,
            r#"{{"componentType":5126,"count":65536,"type":"VEC4"}}],"#,
            r#""animations":[{{"samplers":[{{"input":0,"output":1}}],"channels":[{}]}}]}}"#,
        ),
        channels.join(",")
    );
    let raw = pack_test_glb(&json, &[]);
    assert_eq!(
        RigClip::from_glb(&raw).err(),
        Some(RigError::InvalidGlb {
            cause: GlbCause::OutOfRange,
        })
    );

    // Over 1,024 animation channels is refused immediately.
    let too_many_channels: Vec<&str> = (0..1_025)
        .map(|_| r#"{"sampler":0,"target":{"node":0,"path":"rotation"}}"#)
        .collect();
    let json = format!(
        concat!(
            r#"{{"nodes":[{{"name":"root"}}],"#,
            r#""accessors":["#,
            r#"{{"componentType":5126,"count":1,"type":"SCALAR"}},"#,
            r#"{{"componentType":5126,"count":1,"type":"VEC4"}}],"#,
            r#""animations":[{{"samplers":[{{"input":0,"output":1}}],"channels":[{}]}}]}}"#,
        ),
        too_many_channels.join(",")
    );
    let raw = pack_test_glb(&json, &[]);
    assert_eq!(
        RigClip::from_glb(&raw).err(),
        Some(RigError::InvalidGlb {
            cause: GlbCause::OutOfRange,
        })
    );
}

#[test]
fn clip_rejects_non_finite_negative_and_excessive_timestamps_and_values() {
    for bad_time in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN, -0.5, 1e9, 600.1] {
        let mut bin = Vec::new();
        bin.extend_from_slice(&bad_time.to_le_bytes());
        for v in [0.0_f32, 0.0, 0.0, 1.0] {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let json = concat!(
            r#"{"nodes":[{"name":"root"}],"buffers":[{}],"#,
            r#""bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":4},"#,
            r#"{"buffer":0,"byteOffset":4,"byteLength":16}],"#,
            r#""accessors":[{"bufferView":0,"componentType":5126,"count":1,"type":"SCALAR"},"#,
            r#"{"bufferView":1,"componentType":5126,"count":1,"type":"VEC4"}],"#,
            r#""animations":[{"samplers":[{"input":0,"output":1}],"#,
            r#""channels":[{"sampler":0,"target":{"node":0,"path":"rotation"}}]}]}"#,
        );
        let raw = pack_test_glb(json, &bin);
        assert_eq!(
            RigClip::from_glb(&raw).err(),
            Some(RigError::InvalidGlb {
                cause: GlbCause::OutOfRange,
            }),
            "expected timestamp {bad_time:?} to be rejected"
        );
    }

    // Non-finite rotation component must also be rejected.
    let mut bin = Vec::new();
    bin.extend_from_slice(&0.5_f32.to_le_bytes());
    for v in [f32::NAN, 0.0, 0.0, 1.0] {
        bin.extend_from_slice(&v.to_le_bytes());
    }
    let json = concat!(
        r#"{"nodes":[{"name":"root"}],"buffers":[{}],"#,
        r#""bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":4},"#,
        r#"{"buffer":0,"byteOffset":4,"byteLength":16}],"#,
        r#""accessors":[{"bufferView":0,"componentType":5126,"count":1,"type":"SCALAR"},"#,
        r#"{"bufferView":1,"componentType":5126,"count":1,"type":"VEC4"}],"#,
        r#""animations":[{"samplers":[{"input":0,"output":1}],"#,
        r#""channels":[{"sampler":0,"target":{"node":0,"path":"rotation"}}]}]}"#,
    );
    let raw = pack_test_glb(json, &bin);
    assert_eq!(
        RigClip::from_glb(&raw).err(),
        Some(RigError::InvalidGlb {
            cause: GlbCause::OutOfRange,
        })
    );
}

#[test]
fn skin_rejects_excessive_joints_and_mismatched_inverse_bind_count_before_alloc() {
    let nodes: Vec<&str> = (0..513).map(|_| r#"{}"#).collect();
    let joints: Vec<String> = (0..513).map(|i| i.to_string()).collect();
    let json = format!(
        concat!(
            r#"{{"nodes":[{{"mesh":0,"skin":0}},{}],"#,
            r#""skins":[{{"joints":[{}]}}],"meshes":[{{"primitives":[]}}]}}"#,
        ),
        nodes.join(","),
        joints.join(",")
    );
    let raw = pack_test_glb(&json, &[]);
    assert_eq!(
        RiggedModel::from_glb(&raw).err(),
        Some(RigError::InvalidGlb {
            cause: GlbCause::OutOfRange,
        })
    );

    // Mismatched inverseBindMatrices count (65,536 vs 1 joint) is rejected before decoding.
    let mismatch = concat!(
        r#"{"nodes":[{"mesh":0,"skin":0},{"name":"j0"}],"#,
        r#""accessors":[{"componentType":5126,"count":65536,"type":"MAT4"}],"#,
        r#""skins":[{"joints":[1],"inverseBindMatrices":0}],"#,
        r#""meshes":[{"primitives":[]}]}"#,
    );
    let raw = pack_test_glb(mismatch, &[]);
    assert_eq!(
        RiggedModel::from_glb(&raw).err(),
        Some(RigError::InvalidGlb {
            cause: GlbCause::OutOfRange,
        })
    );
}

#[test]
fn standard_clip_from_json_rejects_non_finite_frame_time_and_excessive_frames() {
    // 1e40 overflows f32 to +inf during deserialization and must be rejected.
    let inf_frame = br#"{"format":"df-rig standard clip 1","id":"x","frame_s":1e40,
        "planted_speed_hip_heights_per_s":null,"bones":[],
        "frames":[{"rotations":[],"hips_travel":[0,0,0]}]}"#;
    assert_eq!(
        StandardClip::from_json(inf_frame).err(),
        Some(RigError::InvalidClip {
            cause: ClipCause::Empty,
        })
    );

    // More than 36,000 frames must be rejected.
    let frame = r#"{"rotations":[],"hips_travel":[0,0,0]}"#;
    let mut big = String::from(concat!(
        r#"{"format":"df-rig standard clip 1","id":"big","frame_s":0.016,"#,
        r#""planted_speed_hip_heights_per_s":null,"bones":[],"frames":["#,
    ));
    for i in 0..36_001 {
        if i > 0 {
            big.push(',');
        }
        big.push_str(frame);
    }
    big.push_str("]}");
    assert_eq!(
        StandardClip::from_json(big.as_bytes()).err(),
        Some(RigError::InvalidClip {
            cause: ClipCause::Empty,
        })
    );
}
