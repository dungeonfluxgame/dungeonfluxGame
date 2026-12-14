//! The BVH reader on hand-written files (channel orders, positions, units, a convention's rest
//! pose, malformed text) and on one real clip of each motion model, read through its
//! convention in `assets/battle/models/motion-skeletons.json` and played on Kaelen's rig.
use crate::clip::StandardClip;
use crate::convention::Conventions;
use crate::error::{BvhCause, ConventionCause, RigError};
use crate::fixtures::{conventions, direction, pointed_nodes, read};
use crate::math::{Mat4, Quat, Transform, Vec3};
use crate::profile::RigProfile;
use crate::rig::{Rig, RigClip, RiggedModel};
use crate::skeleton::StandardBone;

const FRAME_S: f32 = 1.0 / 30.0;
/// A run HY-Motion made: 60 frames, 3.6 m along +Z.
const HYMOTION_CLIP: &str = include_str!("fixtures/hymotion-43b8ae53.bvh");
/// A walk MotionBricks made on the SOMA skeleton: 18 frames, 0.52 m along +Z.
const SOMA_CLIP: &str = include_str!("fixtures/soma-95170dd7.bvh");

const X: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const Y: Vec3 = Vec3::new(0.0, 1.0, 0.0);
const Z: Vec3 = Vec3::new(0.0, 0.0, 1.0);

/// A two-joint file: a root with a position and a rotation, and under it a joint `Spine` with
/// `spine_channels`, an end site, and one row of numbers per entry of `rows`.
fn small_bvh(spine_channels: &str, rows: &[&str]) -> String {
    let count = spine_channels.split_whitespace().count();
    format!(
        "HIERARCHY\nROOT Hips\n{{\n  OFFSET 1 2 3\n  CHANNELS 6 Xposition Yposition Zposition \
         Zrotation Xrotation Yrotation\n  JOINT Spine\n  {{\n    OFFSET 0 10 0\n    CHANNELS \
         {count} {spine_channels}\n    End Site\n    {{\n      OFFSET 0 5 0\n    }}\n  }}\n}}\n\
         MOTION\nFrames: {}\nFrame Time: 0.05\n{}\n",
        rows.len(),
        rows.join("\n")
    )
}

fn table(json: &str) -> Conventions {
    Conventions::from_json(json.as_bytes()).expect("the table reads")
}

/// A table whose convention `plain` names nothing: the file's own offsets, in metres.
fn plain() -> Conventions {
    table(r#"{"conventions":{"plain":{"source":"test","bones":{}}}}"#)
}

fn read_plain(text: &str) -> Result<RigClip, RigError> {
    RigClip::from_bvh(text, plain().get("plain").expect("the convention"))
}

fn cause(text: &str) -> BvhCause {
    match read_plain(text) {
        Err(RigError::InvalidBvh { cause }) => cause,
        other => panic!("read as {other:?}"),
    }
}

fn locals(clip: &RigClip, time_s: f32) -> Vec<Transform> {
    let mut locals = Vec::new();
    clip.locals_at(time_s, &mut locals);
    locals
}

fn worlds(rig: &Rig, locals: &[Transform]) -> Vec<Mat4> {
    let mut worlds = Vec::new();
    rig.world_matrices(locals, &mut worlds);
    worlds
}

fn near(a: Vec3, b: Vec3) -> bool {
    (a - b).length() < 1e-4
}

fn motion_conventions() -> Conventions {
    Conventions::from_json(&read("motion-skeletons.json")).expect("the motion table reads")
}

#[test]
fn a_quarter_turn_on_each_axis_reads_by_the_order_its_channels_are_listed() {
    // Where the turns take +X and +Y when the last listed channel turns first, worked by hand.
    let orders = [
        ("Xrotation Yrotation Zrotation", Z, -Y),
        ("Xrotation Zrotation Yrotation", Y, -X),
        ("Yrotation Xrotation Zrotation", X, Z),
        ("Yrotation Zrotation Xrotation", Y, X),
        ("Zrotation Xrotation Yrotation", -X, Z),
        ("Zrotation Yrotation Xrotation", -Z, Y),
    ];
    for (channels, x_goes, y_goes) in orders {
        let clip = read_plain(&small_bvh(channels, &["0 0 0 0 0 0 90 90 90"])).expect("it reads");
        let spine = locals(&clip, 0.0)[1].rotation;
        assert!(near(spine.rotate(X), x_goes), "{channels}: +X");
        assert!(near(spine.rotate(Y), y_goes), "{channels}: +Y");
    }
}

#[test]
fn unequal_turns_multiply_in_the_listed_order_on_every_frame() {
    let degrees = |axis: char| match axis {
        'X' => 30.0_f32,
        'Y' => 45.0,
        _ => 60.0,
    };
    let unit = |axis: char| match axis {
        'X' => X,
        'Y' => Y,
        _ => Z,
    };
    for order in ["XYZ", "XZY", "YXZ", "YZX", "ZXY", "ZYX"] {
        let channels: Vec<String> = order
            .chars()
            .map(|axis| format!("{axis}rotation"))
            .collect();
        let values: Vec<String> = order
            .chars()
            .map(|axis| degrees(axis).to_string())
            .collect();
        let row = format!("0 0 0 0 0 0 {}", values.join(" "));
        let text = small_bvh(&channels.join(" "), &["0 0 0 0 0 0 0 0 0", &row]);
        let clip = read_plain(&text).expect("it reads");
        let expected = order.chars().fold(Quat::IDENTITY, |turn, axis| {
            turn * Quat::from_axis_angle(unit(axis), degrees(axis).to_radians())
        });
        let spine = locals(&clip, 0.05)[1].rotation;
        assert!(spine.angle_to(expected) < 1e-3, "{order}");
        assert!(locals(&clip, 0.0)[1].rotation.angle_to(Quat::IDENTITY) < 1e-3);
    }
}

#[test]
fn a_small_file_reads_as_its_tree_frames_and_positions_added_to_offsets() {
    let text = small_bvh(
        "Zposition Xposition Yposition Yrotation",
        &["0 0 0 0 0 0 0 0 0 0", "5 6 7 90 0 0 0.5 0.25 -1 90"],
    );
    let clip = read_plain(&text).expect("it reads");
    let rig = clip.rig();
    // The end site is not a node.
    assert_eq!(rig.len(), 2);
    assert_eq!((rig.name(0), rig.name(1)), ("Hips", "Spine"));
    assert_eq!((rig.parent(0), rig.parent(1)), (None, Some(0)));
    assert_eq!(rig.rest(0).translation, Vec3::new(1.0, 2.0, 3.0));
    assert_eq!(rig.rest(1).translation, Vec3::new(0.0, 10.0, 0.0));
    assert_eq!(rig.rest(1).rotation, Quat::IDENTITY);
    assert_eq!(clip.frame_s(), Some(0.05));
    assert!((clip.duration_s() - 0.05).abs() < 1e-6);
    let first = locals(&clip, 0.0);
    assert!(near(first[0].translation, Vec3::new(1.0, 2.0, 3.0)));
    assert!(near(first[1].translation, Vec3::new(0.0, 10.0, 0.0)));
    let last = locals(&clip, 0.05);
    assert!(near(last[0].translation, Vec3::new(6.0, 8.0, 10.0)));
    // The root turns a quarter about Z; the spine's channels are Z, X, Y positions.
    assert!(near(last[0].rotation.rotate(X), Y));
    assert!(near(last[1].translation, Vec3::new(0.25, 9.0, 0.5)));
    assert!(near(last[1].rotation.rotate(Z), X));
    // Between two frames a joint is part of the way.
    let between = locals(&clip, 0.025);
    assert!(near(between[0].translation, Vec3::new(3.5, 5.0, 6.5)));
}

#[test]
fn letter_case_and_line_layout_do_not_matter() {
    let text = "hierarchy root Hips { offset 0 1 0 channels 3 zROTATION xrotation YRotation \
                end site { offset 0 1 0 } } motion frames: 1 frame time: 0.1 90 0 0";
    let clip = read_plain(text).expect("it reads");
    assert!(near(locals(&clip, 0.0)[0].rotation.rotate(X), Y));
    let crlf = small_bvh("Xrotation", &["0 0 0 0 0 0 90"]).replace('\n', "\r\n");
    let clip = read_plain(&crlf).expect("it reads");
    assert!(near(locals(&clip, 0.0)[1].rotation.rotate(Y), Z));
}

#[test]
fn a_convention_scales_lengths_to_metres_and_gives_the_rest_pose() {
    let table = table(
        r#"{"conventions":{"cm":{"source":"test","bones":{},"unit_m":0.01,"rest":{
            "Hips":{"translation":[0.0,0.9,0.0],"rotation":[0.0,0.0,0.7071068,0.7071068]},
            "Spine":{"rotation":[2.0,0.0,0.0,0.0]}}}}}"#,
    );
    let text = small_bvh("Xposition Zrotation", &["100 200 300 0 0 0 50 90"]);
    let clip = RigClip::from_bvh(&text, table.get("cm").expect("cm")).expect("it reads");
    let rig = clip.rig();
    assert_eq!(rig.rest(0).translation, Vec3::new(0.0, 0.9, 0.0));
    assert!(near(rig.rest(0).rotation.rotate(X), Y));
    // A part the convention leaves out keeps the file's, in metres; a rotation is normalised.
    assert!(near(rig.rest(1).translation, Vec3::new(0.0, 0.1, 0.0)));
    assert_eq!(rig.rest(1).rotation, Quat::from_array([1.0, 0.0, 0.0, 0.0]));
    // The frames are the file's own: its offset plus its positions, in metres, and its turns.
    let frame = locals(&clip, 0.0);
    assert!(near(frame[0].translation, Vec3::new(1.01, 2.02, 3.03)));
    assert!(frame[0].rotation.angle_to(Quat::IDENTITY) < 1e-4);
    assert!(near(frame[1].translation, Vec3::new(0.5, 0.1, 0.0)));
    assert!(near(frame[1].rotation.rotate(X), Y));
}

#[test]
fn a_rest_place_moves_the_reference_pose_and_never_the_motion() {
    // A joint the file never moves still stands at its own offset in every frame.
    let table = table(
        r#"{"conventions":{"cm":{"source":"test","bones":{},"unit_m":0.01,"rest":{
            "Spine":{"translation":[0.0,0.2,0.1]}}}}}"#,
    );
    let text = small_bvh("Zrotation", &["0 0 0 0 0 0 90", "0 0 0 0 0 0 45"]);
    let clip = RigClip::from_bvh(&text, table.get("cm").expect("cm")).expect("it reads");
    assert_eq!(clip.rig().rest(1).translation, Vec3::new(0.0, 0.2, 0.1));
    for time_s in [0.0, 0.05] {
        let frame = locals(&clip, time_s);
        assert!(near(frame[1].translation, Vec3::new(0.0, 0.1, 0.0)));
    }
    assert!((clip.duration_s() - 0.05).abs() < 1e-6);
}

#[test]
fn a_convention_with_no_unit_or_a_rest_that_is_no_place_is_refused() {
    let refused = |extra: &str| {
        let json = format!(r#"{{"conventions":{{"odd":{{"source":"t","bones":{{}},{extra}}}}}}}"#);
        match Conventions::from_json(json.as_bytes()) {
            Err(RigError::InvalidConventions { cause }) => cause,
            other => panic!("{extra} read as {other:?}"),
        }
    };
    let unit = ConventionCause::InvalidUnit {
        convention: "odd".to_owned(),
    };
    assert_eq!(refused(r#""unit_m":0.0"#), unit);
    assert_eq!(refused(r#""unit_m":-1.0"#), unit);
    let rest = ConventionCause::InvalidRest {
        convention: "odd".to_owned(),
        node: "Hips".to_owned(),
    };
    assert_eq!(
        refused(r#""rest":{"Hips":{"rotation":[0.0,0.0,0.0,0.0]}}"#),
        rest
    );
    assert_eq!(
        refused(r#""rest":{"Hips":{"translation":[0.0,1e39,0.0]}}"#),
        rest
    );
    assert!(matches!(
        refused(r#""rest":{"Hips":{"scale":[1.0,1.0,1.0]}}"#),
        ConventionCause::UnreadableJson { .. }
    ));
}

#[test]
fn malformed_text_is_refused_with_its_cause_and_line() {
    let good = small_bvh("Xrotation", &["0 0 0 0 0 0 0", "0 0 0 0 0 0 0"]);
    assert!(read_plain(&good).is_ok());
    assert_eq!(cause(""), BvhCause::NotBvh);
    assert_eq!(cause("MOTION\nFrames: 1"), BvhCause::NotBvh);
    assert_eq!(cause("HIERARCHY\nJOINT Hips\n{\n}"), BvhCause::NotBvh);
    assert_eq!(cause("glTF\u{2}\0\0\0"), BvhCause::NotBvh);
    // The text stops inside the hierarchy, and inside the last frame.
    assert_eq!(
        cause("HIERARCHY\nROOT Hips\n{\n  OFFSET 0 0"),
        BvhCause::Truncated
    );
    assert_eq!(
        cause("HIERARCHY\nROOT Hips\n{\n  OFFSET 0 0 0\n}"),
        BvhCause::Truncated
    );
    let cut = good.trim_end().rsplit_once(' ').expect("a last number").0;
    assert_eq!(cause(cut), BvhCause::Truncated);
    assert_eq!(
        cause(&format!("{good}0 0 0 0 0 0 0\n")),
        BvhCause::TrailingNumbers { line: 21 }
    );
    let swapped = |from: &str, to: &str| {
        assert!(good.contains(from), "{from}");
        good.replacen(from, to, 1)
    };
    assert_eq!(
        cause(&swapped("OFFSET 1 2 3", "OFFSET 1 two 3")),
        BvhCause::InvalidNumber { line: 4 }
    );
    assert_eq!(
        cause(&swapped("OFFSET 0 10 0", "OFFSET 0 inf 0")),
        BvhCause::InvalidNumber { line: 8 }
    );
    assert_eq!(
        cause(&swapped("Frames: 2", "Frames: -2")),
        BvhCause::InvalidNumber { line: 17 }
    );
    assert_eq!(
        cause(&swapped("0 0 0 0 0 0 0\n0", "0 0 NaN 0 0 0 0\n0")),
        BvhCause::InvalidNumber { line: 19 }
    );
    assert_eq!(
        cause(&swapped("CHANNELS 1 Xrotation", "CHANNELS 1 Wrotation")),
        BvhCause::UnsupportedChannel { line: 9 }
    );
    assert_eq!(
        cause(&swapped("CHANNELS 1 Xrotation", "CHANNELS 1 Xscale")),
        BvhCause::UnsupportedChannel { line: 9 }
    );
    assert_eq!(
        cause(&swapped("CHANNELS 1", "CHANNELS 7")),
        BvhCause::UnsupportedChannel { line: 9 }
    );
    assert_eq!(
        cause(&swapped("JOINT Spine", "BONE Spine")),
        BvhCause::UnexpectedWord { line: 6 }
    );
    assert_eq!(
        cause(&swapped("End Site", "End Effector")),
        BvhCause::UnexpectedWord { line: 10 }
    );
    assert_eq!(
        cause(&swapped("ROOT Hips\n{", "ROOT Hips\n[")),
        BvhCause::UnexpectedWord { line: 3 }
    );
    assert_eq!(
        cause(&swapped("MOTION", "}\nMOTION")),
        BvhCause::UnexpectedWord { line: 16 }
    );
    assert_eq!(
        cause(&swapped("Frames: 2", "Frame Count: 2")),
        BvhCause::UnexpectedWord { line: 17 }
    );
    let timing = [
        ("Frames: 2", "Frames: 0"),
        ("Frame Time: 0.05", "Frame Time: 0"),
        ("Frame Time: 0.05", "Frame Time: -0.05"),
        ("Frame Time: 0.05", "Frame Time: 601"),
    ];
    for (from, to) in timing {
        assert_eq!(cause(&swapped(from, to)), BvhCause::InvalidTiming, "{to}");
    }
    let chain = "JOINT Bone\n{\nOFFSET 0 1 0\n".repeat(512);
    assert_eq!(
        cause(&format!("HIERARCHY\nROOT Hips\n{{\n{chain}")),
        BvhCause::TooManyJoints
    );
}

/// What a real clip must read as: its file, convention, joints, frames, how far it travels
/// along +Z in hip heights, and how high its hips stand at rest in metres.
struct Sample {
    text: &'static str,
    convention: &'static str,
    joints: usize,
    frames: usize,
    travel: f32,
    rest_hips_m: f32,
}

const SAMPLES: [Sample; 2] = [
    Sample {
        text: HYMOTION_CLIP,
        convention: "hymotion",
        joints: 22,
        frames: 60,
        travel: 3.88,
        rest_hips_m: 1.005,
    },
    Sample {
        text: SOMA_CLIP,
        convention: "soma",
        joints: 30,
        frames: 18,
        travel: 0.52,
        rest_hips_m: 1.01,
    },
];

fn imported(sample: &Sample) -> (RigClip, RigProfile, StandardClip) {
    let table = motion_conventions();
    let convention = table.get(sample.convention).expect("the convention");
    let clip = RigClip::from_bvh(sample.text, convention).expect("the clip reads");
    let profile = RigProfile::new(clip.rig(), convention).expect("the rig matches");
    let standard = StandardClip::import(sample.convention, &clip, &profile, FRAME_S);
    (clip, profile, standard)
}

#[test]
fn each_motion_models_clip_reads_as_a_standing_figure_in_metres_facing_forward() {
    for sample in &SAMPLES {
        let id = sample.convention;
        let (clip, profile, standard) = imported(sample);
        assert_eq!(clip.rig().len(), sample.joints, "{id}");
        assert_eq!(profile.matched_bones(), StandardBone::ALL.len(), "{id}");
        let frame_s = clip.frame_s().expect("a BVH has a frame time");
        assert!((frame_s - FRAME_S).abs() < 1e-6, "{id} {frame_s}");
        let duration_s = (sample.frames - 1) as f32 * FRAME_S;
        assert!((clip.duration_s() - duration_s).abs() < 1e-4, "{id}");
        assert!((standard.duration_s() - duration_s).abs() < 1e-4, "{id}");
        assert_eq!(standard.frame_s(), FRAME_S, "{id}");

        // The rest pose is a T-pose on the ground: hips at a person's hip height, feet at the
        // floor, left hand at +X, and every bone near the standard rest.
        let hip_height_m = profile.hip_height_m();
        assert!((0.9..1.0).contains(&hip_height_m), "{id} {hip_height_m}");
        let rest = worlds(clip.rig(), &clip.rig().rest);
        let at = |bone: StandardBone| rest[profile.node(bone).expect("matched")].translation();
        let hips = at(StandardBone::Hips);
        assert!(near(hips, Vec3::new(hips.x, sample.rest_hips_m, hips.z)));
        assert!(hips.x.abs() < 0.01 && hips.z.abs() < 0.03, "{id} {hips:?}");
        // The toes stand just over the floor, down and ahead of the ankle by as much: the
        // build of the game's rigs, which the table gives every source.
        let (ankle, toes) = (at(StandardBone::LeftFoot), at(StandardBone::LeftToes));
        assert!((0.0..0.08).contains(&toes.y), "{id} {toes:?}");
        let (ahead, down) = (toes.z - ankle.z, ankle.y - toes.y);
        assert!(
            down > 0.04 && (ahead - down).abs() < 0.002,
            "{id} {ahead} {down}"
        );
        assert!(at(StandardBone::LeftHand).x > 0.6, "{id}");
        assert!(at(StandardBone::RightHand).x < -0.6, "{id}");
        assert!(at(StandardBone::Head).y > 1.5, "{id}");
        for bone in StandardBone::ALL {
            let off_deg = profile
                .bind_pose()
                .rotation(bone)
                .angle_to(Quat::IDENTITY)
                .to_degrees();
            assert!(
                off_deg < 25.0,
                "{id} {bone:?} rests {off_deg} deg from the T-pose"
            );
        }

        // Every frame stands upright at about its hip height, facing the way it travels: +Z.
        let frames: Vec<_> = (0..sample.frames)
            .map(|frame| standard.sample(frame as f32 * FRAME_S, false))
            .collect();
        for (frame, pose) in frames.iter().enumerate() {
            let hips_high = 1.0 + pose.hips_travel().y;
            assert!((0.85..1.1).contains(&hips_high), "{id} {frame} {hips_high}");
            let turn = pose.rotation(StandardBone::Hips);
            assert!(turn.rotate(Y).y > 0.9, "{id} {frame} leans over");
            assert!(turn.rotate(Z).z > 0.85, "{id} {frame} faces away");
            assert!(turn.rotate(X).x > 0.85, "{id} {frame} is mirrored");
        }
        let travelled = frames[sample.frames - 1].hips_travel() - frames[0].hips_travel();
        assert!(
            (travelled.z - sample.travel).abs() < 0.03,
            "{id} {travelled:?}"
        );
        assert!(
            travelled.x.abs() < 0.2 && travelled.y.abs() < 0.1,
            "{id} {travelled:?}"
        );
        assert!(
            frames[0].hips_travel().length() < 0.1,
            "{id} starts at the origin"
        );
    }
}

#[test]
fn each_motion_models_clip_plays_on_kaelens_rig_with_its_own_limbs_and_feet_down() {
    let game_table = conventions();
    let motion_table = motion_conventions();
    let kaelen = RiggedModel::from_glb(&read("kaelen/kaelen-rigged.glb")).expect("Kaelen reads");
    let mixamo = game_table.get("mixamo").expect("mixamo");
    let kaelen_profile = RigProfile::new(&kaelen.rig, mixamo).expect("Kaelen matches");
    let kaelen_bones = pointed_nodes(&kaelen.rig, &game_table, "mixamo");
    let hip_height_m = kaelen_profile.hip_height_m();
    let node = |bone: StandardBone| kaelen_profile.node(bone).expect("Kaelen has every bone");
    let kaelen_rest = worlds(&kaelen.rig, &kaelen.rig.rest);
    let mut flat_frames = 0;
    for sample in &SAMPLES {
        let id = sample.convention;
        let (clip, profile, standard) = imported(sample);
        let source_bones = pointed_nodes(clip.rig(), &motion_table, id);
        let source_rest = worlds(clip.rig(), &clip.rig().rest);
        let rest_turns = world_turns(clip.rig(), &clip.rig().rest);
        let mut played = Vec::new();
        let (mut lowest, mut widest_stride) = (f32::MAX, 0.0_f32);
        for frame in 0..sample.frames {
            let time_s = frame as f32 * FRAME_S;
            let pose = standard.sample(time_s, false);
            kaelen_profile.pose_locals(&kaelen.rig, &pose, &mut played);
            let finite = played.iter().all(|local| {
                let numbers = local.translation.to_array().into_iter();
                numbers.chain(local.rotation.to_array()).all(f32::is_finite)
            });
            assert!(finite, "{id} {frame}");
            let file_locals = locals(&clip, time_s);
            let from = worlds(clip.rig(), &file_locals);
            let file_turns = world_turns(clip.rig(), &file_locals);
            let to = worlds(&kaelen.rig, &played);
            let at = |bone: StandardBone| to[node(bone)].translation();
            let source_at =
                |bone: StandardBone| from[profile.node(bone).expect("matched")].translation();

            // Each limb points on Kaelen where the file turns it from the line it rests on
            // (the game rigs' build, which the table's rest gives): nothing is mirrored,
            // turned or swapped. A collarbone turns from its own rig's build instead.
            for bone in StandardBone::ALL {
                let is_shoulder = matches!(
                    bone,
                    StandardBone::LeftShoulder | StandardBone::RightShoulder
                );
                let (Some(a), Some(b)) = (source_bones[bone.index()], kaelen_bones[bone.index()])
                else {
                    continue;
                };
                if is_shoulder {
                    continue;
                }
                // SOMA's second neck joint, between its neck and head, is outside the standard
                // set: its small turn is the head's, not the neck's.
                let tolerance_deg = if bone == StandardBone::Neck {
                    2.0_f32
                } else {
                    0.5
                };
                let from_rest = file_turns[a.0] * rest_turns[a.0].inverse();
                let pointed = from_rest.rotate(direction(&source_rest, a));
                let cosine = pointed.dot(direction(&to, b));
                assert!(
                    cosine > tolerance_deg.to_radians().cos(),
                    "{id} {bone:?} {frame}"
                );
            }

            // The figure stands: head over hips over feet, its left side at its left.
            let hips = at(StandardBone::Hips);
            assert!(
                at(StandardBone::Head).y > hips.y + 0.4 * hip_height_m,
                "{id} {frame}"
            );
            for foot in [StandardBone::LeftFoot, StandardBone::RightFoot] {
                assert!(
                    at(foot).y < hips.y - 0.5 * hip_height_m,
                    "{id} {frame} {foot:?}"
                );
            }
            let across = at(StandardBone::LeftUpperLeg) - at(StandardBone::RightUpperLeg);
            assert!(across.x > 0.0, "{id} {frame} left hip at the right");

            // The foot that leads in the file leads on Kaelen.
            let stride = at(StandardBone::LeftFoot).z - at(StandardBone::RightFoot).z;
            let source_stride =
                source_at(StandardBone::LeftFoot).z - source_at(StandardBone::RightFoot).z;
            if source_stride.abs() > 0.2 {
                assert!(
                    stride * source_stride > 0.0,
                    "{id} {frame} the other foot leads"
                );
            }
            widest_stride = widest_stride.max(source_stride.abs());

            // A foot that stands flat in the file (its ankle and toes at their rest heights)
            // stands flat on Kaelen: its ankle near its bind height, its toes as far below the
            // ankle as in the bind, not lifted.
            for (foot, toes) in [
                (StandardBone::LeftFoot, StandardBone::LeftToes),
                (StandardBone::RightFoot, StandardBone::RightToes),
            ] {
                let is_flat = [foot, toes].into_iter().all(|bone| {
                    let joint = profile.node(bone).expect("matched");
                    let lift = from[joint].translation().y - source_rest[joint].translation().y;
                    lift.abs() < 0.012 * profile.hip_height_m()
                });
                if is_flat {
                    flat_frames += 1;
                    let bind_y = |bone: StandardBone| kaelen_rest[node(bone)].translation().y;
                    let ankle_lift = at(foot).y - bind_y(foot);
                    let toes_lift = at(toes).y - bind_y(toes) - ankle_lift;
                    let most = 0.035 * hip_height_m;
                    assert!(
                        ankle_lift.abs() < most,
                        "{id} {frame} {foot:?} {ankle_lift}"
                    );
                    assert!(toes_lift.abs() < most, "{id} {frame} {toes:?} {toes_lift}");
                }
            }
            let toes = [StandardBone::LeftToes, StandardBone::RightToes];
            lowest = toes
                .into_iter()
                .map(|bone| at(bone).y)
                .fold(lowest, f32::min);
        }
        assert!(
            widest_stride > 0.2,
            "{id} strides {widest_stride} m: its feet differ"
        );
        // Over the clip the lower toes come down to the floor (their height at rest).
        let floor = kaelen_rest[node(StandardBone::LeftToes)].translation().y;
        let off_floor = (lowest - floor) / hip_height_m;
        assert!(
            off_floor.abs() < 0.06,
            "{id} toes {off_floor} hip heights off the floor"
        );
    }
    assert!(flat_frames > 0, "a foot stands flat somewhere in the clips");
}

/// The bones of the trunk, hips to head.
const TRUNK: [StandardBone; 6] = [
    StandardBone::Hips,
    StandardBone::Spine,
    StandardBone::Chest,
    StandardBone::UpperChest,
    StandardBone::Neck,
    StandardBone::Head,
];

/// `text`'s joints with one frame of zeros: every joint unturned, the root at its offset.
fn zero_pose_bvh(text: &str) -> String {
    let hierarchy = text.split("MOTION").next().expect("a hierarchy");
    let channels = hierarchy.matches("rotation").count() + hierarchy.matches("position").count();
    let zeros = vec!["0"; channels].join(" ");
    format!("{hierarchy}MOTION\nFrames: 1\nFrame Time: 0.0333333\n{zeros}\n")
}

fn world_turns(rig: &Rig, locals: &[Transform]) -> Vec<Quat> {
    let mut turns = Vec::new();
    rig.world_rotations(locals, &mut turns);
    turns
}

#[test]
fn each_motion_models_upright_pose_stands_kaelen_in_its_own_bind_posture() {
    let game_table = conventions();
    let motion_table = motion_conventions();
    let kaelen = RiggedModel::from_glb(&read("kaelen/kaelen-rigged.glb")).expect("Kaelen reads");
    let mixamo = game_table.get("mixamo").expect("mixamo");
    let kaelen_profile = RigProfile::new(&kaelen.rig, mixamo).expect("Kaelen matches");
    let node = |bone: StandardBone| kaelen_profile.node(bone).expect("Kaelen has every bone");
    let bind_turns = world_turns(&kaelen.rig, &kaelen.rig.rest);
    let bind = worlds(&kaelen.rig, &kaelen.rig.rest);
    let ahead_of_hips = |of: &[Mat4], foot: StandardBone| {
        of[node(foot)].translation().z - of[node(StandardBone::Hips)].translation().z
    };
    // Kaelen's own bind stands its left foot 5 cm behind its right. An even stance cannot: it
    // sets both feet where the right one stands.
    let bind_left_m = ahead_of_hips(&bind, StandardBone::LeftFoot);
    let bind_right_m = ahead_of_hips(&bind, StandardBone::RightFoot);
    assert!(bind_left_m < bind_right_m - 0.04, "{bind_left_m}");

    // HY-Motion's upright pose is its zero pose: a file whose one frame is all zeros.
    let hymotion = motion_table.get("hymotion").expect("the convention");
    let zero = RigClip::from_bvh(&zero_pose_bvh(HYMOTION_CLIP), hymotion).expect("it reads");
    let profile = RigProfile::new(zero.rig(), hymotion).expect("the rig matches");
    let hymotion_upright =
        StandardClip::import("zero", &zero, &profile, FRAME_S).sample(0.0, false);
    // SOMA's zero pose is no figure. Its upright pose is the T-pose its table's rest gives, the
    // head square on the neck (the rest turns the head to the line of a game rig's head bone).
    let soma = motion_table.get("soma").expect("the convention");
    let clip = RigClip::from_bvh(SOMA_CLIP, soma).expect("it reads");
    let profile = RigProfile::new(clip.rig(), soma).expect("the rig matches");
    let mut t_pose = clip.rig().rest.clone();
    t_pose[profile.node(StandardBone::Head).expect("matched")].rotation = Quat::IDENTITY;
    let soma_upright = profile.standard_pose(clip.rig(), &t_pose);

    for (id, pose) in [("hymotion", hymotion_upright), ("soma", soma_upright)] {
        let mut played = Vec::new();
        kaelen_profile.pose_locals(&kaelen.rig, &pose, &mut played);
        let turns = world_turns(&kaelen.rig, &played);
        for bone in TRUNK {
            let off_deg = turns[node(bone)]
                .angle_to(bind_turns[node(bone)])
                .to_degrees();
            assert!(
                off_deg < 2.0,
                "{id} {bone:?} stands {off_deg} deg off the bind"
            );
        }
        let to = worlds(&kaelen.rig, &played);
        for foot in [StandardBone::LeftFoot, StandardBone::RightFoot] {
            let off_m = ahead_of_hips(&to, foot) - bind_right_m;
            assert!(off_m.abs() < 0.02, "{id} {foot:?} stands {off_m} m off");
        }
    }
}

#[test]
fn the_trunk_turns_as_the_file_turns_it_from_the_upright_rest() {
    for sample in &SAMPLES {
        let id = sample.convention;
        let (clip, profile, standard) = imported(sample);
        let rest_turns = world_turns(clip.rig(), &clip.rig().rest);
        for frame in 0..sample.frames {
            let time_s = frame as f32 * FRAME_S;
            let pose = standard.sample(time_s, false);
            let file_turns = world_turns(clip.rig(), &locals(&clip, time_s));
            let mut turn = Quat::IDENTITY;
            for bone in TRUNK {
                turn = turn * pose.rotation(bone);
                let joint = profile.node(bone).expect("matched");
                let from_rest = file_turns[joint] * rest_turns[joint].inverse();
                let off_deg = turn.angle_to(from_rest).to_degrees();
                assert!(off_deg < 0.5, "{id} {frame} {bone:?} {off_deg}");
            }
        }
    }
}
