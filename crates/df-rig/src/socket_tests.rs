use crate::fixtures::{TEST_CONVENTION, conventions, maren, second_rig};
use crate::math::{Mat4, Quat, Transform, Vec3};
use crate::pose::StandardPose;
use crate::profile::RigProfile;
use crate::rig::Rig;
use crate::skeleton::StandardBone;
use crate::socket::{
    HandTipKind, SOCKET_COUNT, SocketFrame, SocketId, WeaponSocket, wielder_weapon_scale,
};

fn mixamo_profile(rig: &Rig) -> RigProfile {
    RigProfile::new(
        rig,
        conventions().get("mixamo").expect("mixamo is in the table"),
    )
    .expect("the rig matches")
}

fn posed_worlds(rig: &Rig, profile: &RigProfile, pose: &StandardPose) -> Vec<Mat4> {
    let mut locals = Vec::new();
    profile.pose_locals(rig, pose, &mut locals);
    let mut worlds = Vec::new();
    rig.world_matrices(&locals, &mut worlds);
    worlds
}

fn assert_orthonormal_right_handed(frame: SocketFrame, label: &str) {
    let q_len = frame.rotation.dot(frame.rotation).sqrt();
    assert!((q_len - 1.0).abs() < 1e-5, "{label}: quat norm {q_len}");
    let (x, y, z) = frame.basis();
    assert!(
        (x.length() - 1.0).abs() < 1e-5,
        "{label}: |x|={}",
        x.length()
    );
    assert!(
        (y.length() - 1.0).abs() < 1e-5,
        "{label}: |y|={}",
        y.length()
    );
    assert!(
        (z.length() - 1.0).abs() < 1e-5,
        "{label}: |z|={}",
        z.length()
    );
    assert!(x.dot(y).abs() < 1e-5, "{label}: x.y={}", x.dot(y));
    assert!(y.dot(z).abs() < 1e-5, "{label}: y.z={}", y.dot(z));
    assert!(z.dot(x).abs() < 1e-5, "{label}: z.x={}", z.dot(x));
    let handed = x.cross(y).dot(z);
    assert!((handed - 1.0).abs() < 1e-5, "{label}: det={handed}");
}

#[test]
fn weapon_socket_closed_keys_match_serde_serialization() {
    assert_eq!(WeaponSocket::ALL.len(), SOCKET_COUNT);
    for (index, socket) in WeaponSocket::ALL.into_iter().enumerate() {
        assert_eq!(socket.index(), index);
        let serialized = serde_json::to_string(&socket).expect("serializes");
        assert_eq!(serialized, format!("\"{}\"", socket.key()));
        let parsed: SocketId = serde_json::from_str(&serialized).expect("deserializes");
        assert_eq!(parsed, socket);
        assert_eq!(WeaponSocket::from_key(socket.key()), Some(socket));
    }
    assert_eq!(WeaponSocket::from_key("unknown_socket"), None);
}

#[test]
fn all_seven_sockets_are_orthonormal_unit_scale_and_canonical_in_t_pose() {
    let model = maren();
    let profile = mixamo_profile(&model.rig);
    let worlds = posed_worlds(&model.rig, &profile, &StandardPose::REST);

    // Simulate a 2.30 m Goliath placed in world space with a 35-degree Y facing turn.
    let figure_rot = Quat::from_axis_angle(Vec3::UP, 35.0_f32.to_radians());
    let goliath_scale = 2.30 / 1.70;
    let figure_placed = Transform {
        translation: Vec3::new(3.5, 0.0, -2.0),
        rotation: figure_rot,
        scale: Vec3::splat(goliath_scale),
    }
    .matrix();

    let frames = profile.socket_frames(&worlds, &figure_placed, figure_rot);
    for socket in WeaponSocket::ALL {
        let frame = frames[socket.index()].expect("every socket resolves on Maren");
        assert_orthonormal_right_handed(frame, socket.key());

        // Unit-scale weapon matrix strips both Mixamo 0.01 scale and goliath_scale.
        let matrix = frame.matrix(1.0);
        let c0 = Vec3::new(matrix.0[0], matrix.0[1], matrix.0[2]).length();
        let c1 = Vec3::new(matrix.0[4], matrix.0[5], matrix.0[6]).length();
        let c2 = Vec3::new(matrix.0[8], matrix.0[9], matrix.0[10]).length();
        assert!((c0 - 1.0).abs() < 1e-5, "{}: col0={c0}", socket.key());
        assert!((c1 - 1.0).abs() < 1e-5, "{}: col1={c1}", socket.key());
        assert!((c2 - 1.0).abs() < 1e-5, "{}: col2={c2}", socket.key());
        assert!(
            (matrix.determinant_3x3() - 1.0).abs() < 1e-4,
            "{}: det={}",
            socket.key(),
            matrix.determinant_3x3()
        );
    }

    // Check exact canonical hand bases in unrotated T-pose.
    let identity_frames = profile.socket_frames(&worlds, &Mat4::IDENTITY, Quat::IDENTITY);
    let right = identity_frames[WeaponSocket::RightHand.index()].expect("right hand");
    let (rx, ry, rz) = right.basis();
    assert!((rx - Vec3::new(0.0, -1.0, 0.0)).length() < 1e-4, "{rx:?}");
    assert!((ry - Vec3::new(0.0, 0.0, 1.0)).length() < 1e-4, "{ry:?}");
    assert!((rz - Vec3::new(-1.0, 0.0, 0.0)).length() < 1e-4, "{rz:?}");

    let left = identity_frames[WeaponSocket::LeftHand.index()].expect("left hand");
    let (lx, ly, lz) = left.basis();
    assert!((lx - Vec3::new(0.0, 1.0, 0.0)).length() < 1e-4, "{lx:?}");
    assert!((ly - Vec3::new(0.0, 0.0, 1.0)).length() < 1e-4, "{ly:?}");
    assert!((lz - Vec3::new(1.0, 0.0, 0.0)).length() < 1e-4, "{lz:?}");

    // Verify palm center offset sits strictly along fingers (-X right, +X left) and palm (-Y).
    let r_wrist = worlds[profile.node(StandardBone::RightHand).unwrap()].translation();
    let r_delta = right.origin - r_wrist;
    assert!(
        r_delta.x < -0.02,
        "right palm extends along -X: {r_delta:?}"
    );
    assert!(
        r_delta.y < -0.005,
        "right palm shifts toward -Y: {r_delta:?}"
    );
    assert!(
        r_delta.z.abs() < 1e-3,
        "right palm stays centered in Z: {r_delta:?}"
    );

    let l_wrist = worlds[profile.node(StandardBone::LeftHand).unwrap()].translation();
    let l_delta = left.origin - l_wrist;
    assert!(l_delta.x > 0.02, "left palm extends along +X: {l_delta:?}");
    assert!(
        l_delta.y < -0.005,
        "left palm shifts toward -Y: {l_delta:?}"
    );
    assert!(
        l_delta.z.abs() < 1e-3,
        "left palm stays centered in Z: {l_delta:?}"
    );
}

#[test]
fn hand_metric_classifies_fingertip_knuckle_and_forearm_fallback_rigs() {
    let base_rig = maren().rig;
    let table = conventions();
    let mixamo = table.get("mixamo").expect("mixamo");

    // 1. Fingerless Meshy rig (only HandMiddle4 present) -> Fingertip.
    let fingertip_profile = RigProfile::new(&base_rig, mixamo).expect("profile");
    assert_eq!(
        fingertip_profile.right_hand_metric().tip_kind,
        HandTipKind::Fingertip
    );
    assert_eq!(
        fingertip_profile.left_hand_metric().tip_kind,
        HandTipKind::Fingertip
    );
    let fingertip_worlds = posed_worlds(&base_rig, &fingertip_profile, &StandardPose::REST);
    let fingertip_palm = fingertip_profile
        .socket_frame(
            WeaponSocket::RightHand,
            &fingertip_worlds,
            &Mat4::IDENTITY,
            Quat::IDENTITY,
        )
        .unwrap()
        .origin;

    // 2. Finger-rigged model (HandMiddle1 at ~52% of full hand length) -> Knuckle.
    let mut knuckle_rig = base_rig.clone();
    for side in ["Left", "Right"] {
        let tip = knuckle_rig
            .find(&format!("mixamorig:{side}HandMiddle4"))
            .expect("tip node");
        knuckle_rig.names[tip] = format!("mixamorig:{side}HandMiddle1");
        knuckle_rig.rest[tip].translation = knuckle_rig.rest[tip].translation * 0.52;
    }
    let knuckle_profile = RigProfile::new(&knuckle_rig, mixamo).expect("knuckle profile");
    assert_eq!(
        knuckle_profile.right_hand_metric().tip_kind,
        HandTipKind::Knuckle
    );
    let knuckle_worlds = posed_worlds(&knuckle_rig, &knuckle_profile, &StandardPose::REST);
    let knuckle_palm = knuckle_profile
        .socket_frame(
            WeaponSocket::RightHand,
            &knuckle_worlds,
            &Mat4::IDENTITY,
            Quat::IDENTITY,
        )
        .unwrap()
        .origin;
    // Knuckle (0.78 * 0.52 = 0.4056) and Fingertip (0.42) agree within ~1 cm!
    assert!(
        (knuckle_palm - fingertip_palm).length() < 0.015,
        "knuckle {knuckle_palm:?} vs fingertip {fingertip_palm:?}"
    );

    // 3. Minimal rig with no hand tip nodes -> ForearmFallback.
    let mut fallback_rig = base_rig;
    for name in &mut fallback_rig.names {
        if name.contains("HandMiddle") {
            *name = format!("unmapped_{name}");
        }
    }
    let fallback_profile = RigProfile::new(&fallback_rig, mixamo).expect("fallback profile");
    assert_eq!(
        fallback_profile.right_hand_metric().tip_kind,
        HandTipKind::ForearmFallback
    );
    let fallback_worlds = posed_worlds(&fallback_rig, &fallback_profile, &StandardPose::REST);
    let fallback_palm = fallback_profile
        .socket_frame(
            WeaponSocket::RightHand,
            &fallback_worlds,
            &Mat4::IDENTITY,
            Quat::IDENTITY,
        )
        .unwrap()
        .origin;
    let wrist =
        fallback_worlds[fallback_profile.node(StandardBone::RightHand).unwrap()].translation();
    assert!((fallback_palm - wrist).length() > 0.03);
}

#[test]
fn grip_hinges_follow_generated_arm_proportions_and_scale() {
    use crate::{ElbowGuard, IkPose};
    use StandardBone::*;
    let source = maren().rig;
    let template = mixamo_profile(&source);
    let mut seed = 32941_u32;
    let mut vary = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed as f32 / u32::MAX as f32
    };
    for sample in 0..48 {
        let mut rig = source.clone();
        let scale = 0.45 + 2.15 * vary();
        for bone in [
            LeftUpperArm,
            RightUpperArm,
            LeftLowerArm,
            RightLowerArm,
            LeftHand,
            RightHand,
        ] {
            let i = template.node(bone).unwrap();
            rig.rest[i].translation = rig.rest[i].translation * (0.65 + vary() * 0.70);
        }
        let profile = mixamo_profile(&rig);
        let mut guard = ElbowGuard::default();
        let placed = Transform {
            scale: Vec3::new(scale, scale, scale),
            ..Transform::IDENTITY
        }
        .matrix();
        for frame in 0..40 {
            let mut pose = StandardPose::REST;
            let t = frame as f32 * 0.16;
            for (upper, lower, sign) in [
                (RightUpperArm, RightLowerArm, 1.),
                (LeftUpperArm, LeftLowerArm, -1.),
            ] {
                pose.set_rotation(
                    upper,
                    Quat::from_axis_angle(Vec3::new(0., 0., 1.), sign * (0.70 + 0.68 * t.cos())),
                );
                pose.set_rotation(
                    lower,
                    Quat::from_axis_angle(Vec3::UP, sign * 1.82 * t.sin()),
                );
            }
            let mut locals = Vec::new();
            profile.pose_locals(&rig, &pose, &mut locals);
            let mut worlds = Vec::new();
            rig.world_matrices(&locals, &mut worlds);
            let sockets = [WeaponSocket::RightHand, WeaponSocket::LeftHand];
            let palms = |worlds: &[Mat4]| {
                sockets.map(|socket| {
                    profile
                        .socket_frame(socket, worlds, &placed, Quat::IDENTITY)
                        .unwrap()
                        .origin
                })
            };
            let before = palms(&worlds);
            // The retargeted wrist includes the convention's bind roll.
            // The elbow pass must preserve that fitted local rotation.
            let wrists = [RightHand, LeftHand].map(|h| locals[profile.node(h).unwrap()].rotation);
            guard.apply_grips(
                &mut IkPose {
                    rig: &rig,
                    profile: &profile,
                    locals: &mut locals,
                    worlds: &mut worlds,
                    placed,
                },
                frame as f64 * 1000. / 30.,
                [true, true],
            );
            for (i, (a, b, c)) in [
                (RightUpperArm, RightLowerArm, RightHand),
                (LeftUpperArm, LeftLowerArm, LeftHand),
            ]
            .into_iter()
            .enumerate()
            {
                let [s, e, w] =
                    [a, b, c].map(|joint| worlds[profile.node(joint).unwrap()].translation());
                let u = (e - s).normalized().unwrap();
                let v = (w - e).normalized().unwrap();
                let front = profile.bone_front(a, &worlds).unwrap();
                assert!(
                    front.dot(v - u * u.dot(v)) >= -0.001,
                    "inversion {sample} {frame}"
                );
                let delta = (palms(&worlds)[i] - before[i]).length();
                assert!(delta < scale * 0.003, "palm {sample} {frame} drift {delta}");
                let hand = profile.node(c).unwrap();
                assert!(
                    locals[hand].rotation.angle_to(wrists[i]) < 0.01,
                    "wrist {sample} {frame}"
                );
            }
        }
    }
}

#[test]
fn socket_orientations_match_across_different_rig_rolls_and_proportions() {
    let table = conventions();
    let rig_a = maren().rig;
    let profile_a = RigProfile::new(&rig_a, table.get("mixamo").unwrap()).unwrap();

    let rig_b = second_rig();
    let profile_b = RigProfile::new(&rig_b, table.get(TEST_CONVENTION).unwrap()).unwrap();

    let mut pose = StandardPose::REST;
    pose.set_rotation(
        StandardBone::RightUpperArm,
        Quat::from_axis_angle(Vec3::new(0.0, 1.0, 0.0), 0.7),
    );
    pose.set_rotation(
        StandardBone::RightLowerArm,
        Quat::from_axis_angle(Vec3::new(0.0, 1.0, 0.0), 0.9),
    );
    pose.set_rotation(
        StandardBone::LeftUpperArm,
        Quat::from_axis_angle(Vec3::new(0.0, 0.0, 1.0), -0.5),
    );
    pose.set_rotation(
        StandardBone::UpperChest,
        Quat::from_axis_angle(Vec3::UP, 0.35),
    );

    let worlds_a = posed_worlds(&rig_a, &profile_a, &pose);
    let worlds_b = posed_worlds(&rig_b, &profile_b, &pose);

    let frames_a = profile_a.socket_frames(&worlds_a, &Mat4::IDENTITY, Quat::IDENTITY);
    let frames_b = profile_b.socket_frames(&worlds_b, &Mat4::IDENTITY, Quat::IDENTITY);

    for socket in WeaponSocket::ALL {
        let a = frames_a[socket.index()].expect("socket on rig A");
        let b = frames_b[socket.index()].expect("socket on rig B");
        let angle_deg = a.rotation.angle_to(b.rotation).to_degrees();
        assert!(
            angle_deg < 0.5,
            "{}: rigs differed by {angle_deg} deg",
            socket.key()
        );
    }
}

#[test]
fn socket_origins_scale_proportionally_for_halfling_human_and_goliath() {
    let model = maren();
    let profile = mixamo_profile(&model.rig);
    let worlds = posed_worlds(&model.rig, &profile, &StandardPose::REST);

    let heights = [0.90_f32, 1.75_f32, 2.30_f32];
    let mut palm_heights = Vec::new();
    for height_m in heights {
        let scale = height_m / 1.70;
        let placed = Transform {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::splat(scale),
        }
        .matrix();
        let frame = profile
            .socket_frame(WeaponSocket::RightHand, &worlds, &placed, Quat::IDENTITY)
            .expect("right hand socket");
        palm_heights.push(frame.origin.y);
    }

    let ratio_human_halfling = palm_heights[1] / palm_heights[0];
    let expected_human_halfling = 1.75 / 0.90;
    assert!((ratio_human_halfling - expected_human_halfling).abs() < 1e-4);

    let ratio_goliath_human = palm_heights[2] / palm_heights[1];
    let expected_goliath_human = 2.30 / 1.75;
    assert!((ratio_goliath_human - expected_goliath_human).abs() < 1e-4);
}

#[test]
fn wielder_weapon_scale_is_bounded_across_size_categories() {
    assert!((wielder_weapon_scale(0.60) - 0.45).abs() < 1e-5);
    assert!((wielder_weapon_scale(0.90) - 0.78).abs() < 1e-5);
    assert!((wielder_weapon_scale(1.15) - 0.78).abs() < 1e-5);
    assert!((wielder_weapon_scale(1.40) - 0.88).abs() < 1e-5);
    assert!((wielder_weapon_scale(1.75) - 1.00).abs() < 1e-5);
    assert!((wielder_weapon_scale(2.30) - 1.18).abs() < 1e-5);
    assert!((wielder_weapon_scale(2.80) - 1.60).abs() < 1e-5);
    assert!((wielder_weapon_scale(20.0) - 4.00).abs() < 1e-5);
    assert!((wielder_weapon_scale(f32::NAN) - 1.00).abs() < 1e-5);
    assert!((wielder_weapon_scale(-1.0) - 1.00).abs() < 1e-5);
}

#[test]
fn back_sockets_fall_back_to_chest_when_upper_chest_is_absent() {
    let mut rig = maren().rig;
    for name in &mut rig.names {
        if name == "mixamorig:Spine2" {
            *name = "unmapped_spine2".to_owned();
        }
    }
    let profile = mixamo_profile(&rig);
    assert_eq!(profile.node(StandardBone::UpperChest), None);
    let worlds = posed_worlds(&rig, &profile, &StandardPose::REST);
    for socket in [WeaponSocket::BackDiagonal, WeaponSocket::BackCenter] {
        let frame = profile
            .socket_frame(socket, &worlds, &Mat4::IDENTITY, Quat::IDENTITY)
            .expect("falls back to Chest");
        assert_orthonormal_right_handed(frame, socket.key());
    }
}
