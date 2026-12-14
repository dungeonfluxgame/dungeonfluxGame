//! The IK port: both backends, driven only through `&dyn IkSolver`, land the same poses on real
//! rigs and clips; the knee and elbow guards agree; no Keel type is in the public API.
use std::path::PathBuf;

use super::native::within_cone_twist;
use super::{
    AimIkRequest, FootPlacementRequest, GroundContact, IkBackend, IkGround, IkPose, IkSolver,
    UPPER_BODY_AIM_CHAIN,
};
use crate::clip::StandardClip;
use crate::fixtures::{TEST_CONVENTION, conventions, maren, second_rig};
use crate::math::{Mat4, Quat, Transform, Vec3};
use crate::pose::StandardPose;
use crate::profile::RigProfile;
use crate::rig::Rig;
use crate::skeleton::StandardBone;
use crate::socket::WeaponSocket;
use crate::solver::{ArmSide, LegIkConfig, LegSide, TwoBoneIkConfig, arm_bones, leg_bones};

const BACKENDS: [IkBackend; 2] = [IkBackend::Keel, IkBackend::Native];

fn clip(name: &str) -> StandardClip {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/battle/models/clips")
        .join(format!("{name}.clip.json"));
    StandardClip::from_json(&std::fs::read(path).expect("the clip")).expect("the clip reads")
}

/// Maren and the renamed, re-proportioned test rig, with their profiles.
fn rigs() -> Vec<(&'static str, Rig, RigProfile)> {
    let maren = maren().rig;
    let maren_profile = RigProfile::new(&maren, conventions().get("mixamo").unwrap()).unwrap();
    let other = second_rig();
    let other_profile =
        RigProfile::new(&other, conventions().get(TEST_CONVENTION).unwrap()).unwrap();
    vec![
        ("maren", maren, maren_profile),
        ("test rig", other, other_profile),
    ]
}

/// One rig posed by a clip, placed in the world.
#[derive(Clone)]
struct Posed {
    locals: Vec<Transform>,
    worlds: Vec<Mat4>,
    placed: Mat4,
}

fn posed(rig: &Rig, profile: &RigProfile, pose: &StandardPose, placed: Mat4) -> Posed {
    let mut locals = Vec::new();
    profile.pose_locals(rig, pose, &mut locals);
    let mut worlds = Vec::new();
    rig.world_matrices(&locals, &mut worlds);
    Posed {
        locals,
        worlds,
        placed,
    }
}

fn placement(profile: &RigProfile) -> Mat4 {
    Transform {
        translation: Vec3::new(1.5, 0.4, -2.0),
        rotation: Quat::from_axis_angle(Vec3::UP, 0.6),
        scale: Vec3::splat(1.1 / profile.hip_height_m()),
    }
    .matrix()
}

fn solve<R>(
    backend: IkBackend,
    rig: &Rig,
    profile: &RigProfile,
    start: &Posed,
    run: impl FnOnce(&dyn IkSolver, &mut IkPose<'_>) -> R,
) -> (Posed, R) {
    let mut out = start.clone();
    let result = {
        let mut pose = IkPose {
            rig,
            profile,
            locals: &mut out.locals,
            worlds: &mut out.worlds,
            placed: out.placed,
        };
        run(backend.solver(), &mut pose)
    };
    (out, result)
}

fn world(posed: &Posed, node: usize) -> Vec3 {
    posed
        .placed
        .transform_point(posed.worlds[node].translation())
}

/// How far the knee bends toward `forward` off its hip-ankle line (positive: forward).
fn knee_bend(posed: &Posed, profile: &RigProfile, side: LegSide, forward: Vec3) -> f32 {
    let (thigh, shin, foot) = leg_bones(side);
    let at = |bone| world(posed, profile.node(bone).unwrap());
    let (hip, knee, ankle) = (at(thigh), at(shin), at(foot));
    let line = (ankle - hip).normalized().unwrap();
    let off = (knee - hip) - line * (knee - hip).dot(line);
    off.dot(forward)
}

#[test]
fn the_default_backend_is_keel_and_each_backend_names_itself() {
    assert_eq!(IkBackend::default(), IkBackend::Keel);
    for backend in BACKENDS {
        assert_eq!(backend.solver().backend(), backend);
    }
}

#[test]
fn both_backends_land_a_palm_on_its_grip_through_the_port_alike() {
    for (name, rig, profile) in rigs() {
        for clip_name in ["axe_chop", "two_hand_parry", "combat_idle", "sword_thrust"] {
            let clip = clip(clip_name);
            for step in 0..5 {
                let pose = clip.sample(clip.duration_s() * step as f32 / 4.0, false);
                let start = posed(&rig, &profile, &pose, placement(&profile));
                for (side, socket, bone) in [
                    (
                        ArmSide::Left,
                        WeaponSocket::LeftHand,
                        StandardBone::LeftLowerArm,
                    ),
                    (
                        ArmSide::Right,
                        WeaponSocket::RightHand,
                        StandardBone::RightLowerArm,
                    ),
                ] {
                    let palm = |posed: &Posed| {
                        profile
                            .socket_frame(socket, &posed.worlds, &posed.placed, Quat::IDENTITY)
                            .unwrap()
                            .origin
                    };
                    // A grip a fifth of the way in toward the shoulder, a little aside: in reach.
                    let shoulder = world(&start, profile.node(arm_bones(side).0).unwrap());
                    let target = palm(&start).lerp(shoulder, 0.2) + Vec3::new(0.02, -0.03, 0.02);
                    let config = TwoBoneIkConfig {
                        side,
                        deadzone_m: 0.0,
                        full_blend_m: 0.0,
                        ..TwoBoneIkConfig::default()
                    };
                    let solved = BACKENDS.map(|backend| {
                        solve(backend, &rig, &profile, &start, |ik, pose| {
                            ik.solve_arm(pose, target, config)
                        })
                    });
                    for (backend, (after, outcome)) in BACKENDS.iter().zip(&solved) {
                        assert!(
                            outcome.final_error_m <= 1e-3
                                && (palm(after) - target).length() <= 1e-3,
                            "{name} {clip_name} {side:?} {backend:?}: palm off by {}",
                            outcome.final_error_m
                        );
                    }
                    let elbow = |posed: &Posed| world(posed, profile.node(bone).unwrap());
                    let apart = (elbow(&solved[0].0) - elbow(&solved[1].0)).length();
                    assert!(
                        apart <= 2e-3,
                        "{name} {clip_name} {side:?}: the backends' elbows differ by {apart} m"
                    );
                }
            }
        }
    }
}

#[test]
fn both_backends_plant_an_ankle_within_a_millimetre_with_the_knee_forward() {
    for (name, rig, profile) in rigs() {
        for clip_name in ["combat_idle", "walk", "attack", "run"] {
            let clip = clip(clip_name);
            for step in 0..6 {
                let pose = clip.sample(clip.duration_s() * step as f32 / 5.0, false);
                let start = posed(&rig, &profile, &pose, placement(&profile));
                let hips_front = start
                    .placed
                    .transform_vector(
                        profile
                            .bone_front(StandardBone::Hips, &start.worlds)
                            .unwrap(),
                    )
                    .normalized()
                    .unwrap();
                for side in [LegSide::Left, LegSide::Right] {
                    let foot = profile.node(leg_bones(side).2).unwrap();
                    let target = world(&start, foot) + Vec3::new(0.02, 0.09, 0.04);
                    let config = LegIkConfig {
                        side,
                        ..LegIkConfig::default()
                    };
                    let solved = BACKENDS.map(|backend| {
                        solve(backend, &rig, &profile, &start, |ik, pose| {
                            ik.solve_leg(pose, target, hips_front, config)
                        })
                    });
                    for (backend, (after, outcome)) in BACKENDS.iter().zip(&solved) {
                        let off = (world(after, foot) - target).length();
                        assert!(
                            outcome.applied && off <= 1e-3,
                            "{name} {clip_name} {side:?} {backend:?}: ankle off by {off}"
                        );
                        let bend = knee_bend(after, &profile, side, hips_front);
                        assert!(
                            bend > 0.0,
                            "{name} {clip_name} {side:?} {backend:?}: knee bends back {bend}"
                        );
                        let foot_turn = after.worlds[foot]
                            .rotation_quat()
                            .angle_to(start.worlds[foot].rotation_quat());
                        assert!(foot_turn < 1e-3, "{backend:?}: the foot turned {foot_turn}");
                    }
                    let knee = profile.node(leg_bones(side).1).unwrap();
                    let apart = (world(&solved[0].0, knee) - world(&solved[1].0, knee)).length();
                    assert!(
                        apart <= 2e-3,
                        "{name} {clip_name}: knees differ by {apart} m"
                    );
                }
            }
        }
    }
}

/// Church-style steps: a floor at `base_y`, with a step of `rise_m` on the side of `lateral` from
/// `mid`.
struct Steps {
    base_y: f32,
    mid: Vec3,
    lateral: Vec3,
    rise_m: f32,
}

impl IkGround for Steps {
    fn cast_down(&self, origin: Vec3, max_distance_m: f32) -> Option<GroundContact> {
        let height = if (origin - self.mid).dot(self.lateral) > 0.0 {
            self.base_y + self.rise_m
        } else {
            self.base_y
        };
        let drop = origin.y - height;
        (0.0..=max_distance_m)
            .contains(&drop)
            .then_some(GroundContact {
                point: Vec3::new(origin.x, height, origin.z),
                normal: Vec3::UP,
            })
    }
}

#[test]
fn both_backends_stand_feet_on_stairs_alike_with_knees_forward() {
    for (name, rig, profile) in rigs() {
        for clip_name in ["combat_idle", "axe_stance"] {
            let pose = clip(clip_name).sample(0.0, false);
            let start = posed(&rig, &profile, &pose, placement(&profile));
            let feet = [LegSide::Left, LegSide::Right]
                .map(|side| profile.node(leg_bones(side).2).unwrap());
            let (left, right) = (world(&start, feet[0]), world(&start, feet[1]));
            // The floor just under the lower ankle, so it is in every rig's probe (the test
            // rig's short legs stand its feet well above its base).
            let floor_y = left.y.min(right.y) - 0.05;
            let floor_m = floor_y - start.placed.translation().y;
            for rise_m in [0.0, 0.12, -0.10] {
                let steps = Steps {
                    base_y: floor_y,
                    mid: (left + right) * 0.5,
                    lateral: Vec3::new(left.x - right.x, 0.0, left.z - right.z),
                    rise_m,
                };
                let request = FootPlacementRequest {
                    align_to_ground: false,
                    max_pelvis_offset_m: 2.0,
                    max_foot_offset_m: 2.0,
                    ..FootPlacementRequest::default()
                };
                let solved = BACKENDS.map(|backend| {
                    solve(backend, &rig, &profile, &start, |ik, pose| {
                        ik.place_feet(pose, &steps, &request)
                            .expect("the rig has legs")
                    })
                });
                for (backend, (after, outcome)) in BACKENDS.iter().zip(&solved) {
                    let expected = floor_m + rise_m.min(0.0);
                    assert!(
                        (outcome.pelvis_offset_m - expected).abs() < 1e-4,
                        "{name} {backend:?}: pelvis moved {} for a step of {rise_m}",
                        outcome.pelvis_offset_m
                    );
                    assert!((outcome.left.offset_m - (floor_m + rise_m)).abs() < 1e-4);
                    assert!((outcome.right.offset_m - floor_m).abs() < 1e-4);
                    for (side, plant, foot) in [
                        (LegSide::Left, outcome.left, feet[0]),
                        (LegSide::Right, outcome.right, feet[1]),
                    ] {
                        let off = (world(after, foot) - plant.ankle_world).length();
                        assert!(
                            off <= 1e-3 && plant.error_m <= 1e-3,
                            "{name} {clip_name} {backend:?} {side:?}: ankle off by {off}"
                        );
                        let forward = after
                            .placed
                            .transform_vector(super::knee_forward(
                                &profile,
                                &after.worlds,
                                leg_bones(side).0,
                            ))
                            .normalized()
                            .unwrap();
                        assert!(
                            knee_bend(after, &profile, side, forward) > 0.0,
                            "{name} {clip_name} {backend:?} {side:?}: knee bends back"
                        );
                    }
                    let lift = world(after, feet[0]).y - world(&start, feet[0]).y;
                    assert!(
                        (lift - (floor_m + rise_m)).abs() < 1e-3,
                        "{name} {backend:?}: the left foot rose {lift} onto a {rise_m} step"
                    );
                }
                for &foot in &feet {
                    let apart = (world(&solved[0].0, foot) - world(&solved[1].0, foot)).length();
                    assert!(
                        apart <= 1e-3,
                        "{name} {clip_name}: feet differ by {apart} m"
                    );
                }
            }
        }
    }
}

#[test]
fn both_backends_tilt_a_foot_onto_a_slope_alike() {
    struct Slope {
        base_y: f32,
        normal: Vec3,
    }
    impl IkGround for Slope {
        fn cast_down(&self, origin: Vec3, max_distance_m: f32) -> Option<GroundContact> {
            // The plane through (0, base_y, 0) with this normal.
            let height =
                self.base_y - (self.normal.x * origin.x + self.normal.z * origin.z) / self.normal.y;
            let drop = origin.y - height;
            (0.0..=max_distance_m)
                .contains(&drop)
                .then_some(GroundContact {
                    point: Vec3::new(origin.x, height, origin.z),
                    normal: self.normal,
                })
        }
    }
    for (name, rig, profile) in rigs() {
        let pose = clip("combat_idle").sample(0.0, false);
        let start = posed(&rig, &profile, &pose, placement(&profile));
        let feet = [LegSide::Left, LegSide::Right]
            .map(|side| world(&start, profile.node(leg_bones(side).2).unwrap()));
        // The slope passes just under the feet, so it is in every rig's probe.
        let base = (feet[0] + feet[1]) * 0.5 - Vec3::UP * 0.05;
        let normal = Vec3::new(0.15, 1.0, -0.1).normalized().unwrap();
        let slope = Slope {
            base_y: base.y + (normal.x * base.x + normal.z * base.z) / normal.y,
            normal,
        };
        let solved = BACKENDS.map(|backend| {
            solve(backend, &rig, &profile, &start, |ik, pose| {
                let request = FootPlacementRequest {
                    max_pelvis_offset_m: 2.0,
                    max_foot_offset_m: 2.0,
                    ..FootPlacementRequest::default()
                };
                ik.place_feet(pose, &slope, &request)
                    .expect("the rig has legs")
            })
        });
        for side in [LegSide::Left, LegSide::Right] {
            let foot = profile.node(leg_bones(side).2).unwrap();
            let apart = (world(&solved[0].0, foot) - world(&solved[1].0, foot)).length();
            let turn = solved[0].0.worlds[foot]
                .rotation_quat()
                .angle_to(solved[1].0.worlds[foot].rotation_quat());
            assert!(apart <= 1e-3, "{name} {side:?}: ankles differ by {apart} m");
            assert!(
                turn <= 2e-3,
                "{name} {side:?}: feet turned apart {turn} rad"
            );
            let tilt = solved[0].0.worlds[foot]
                .rotation_quat()
                .angle_to(start.worlds[foot].rotation_quat());
            assert!(
                tilt > 0.05,
                "{name} {side:?}: the foot did not tilt ({tilt})"
            );
        }
    }
}

#[test]
fn both_backends_aim_the_face_within_a_degree_and_keep_each_bone_s_limit() {
    for (name, rig, profile) in rigs() {
        for clip_name in ["combat_idle", "walk"] {
            let pose = clip(clip_name).sample(0.0, false);
            let start = posed(&rig, &profile, &pose, placement(&profile));
            let head = profile.node(StandardBone::Head).unwrap();
            let face = start
                .placed
                .transform_vector(
                    profile
                        .bone_front(StandardBone::Head, &start.worlds)
                        .unwrap(),
                )
                .normalized()
                .unwrap();
            for (yaw_deg, rise_m, reachable) in [
                (40.0_f32, 0.3, true),
                (-55.0, -0.4, true),
                (170.0, 0.0, false),
            ] {
                let look = Quat::from_axis_angle(Vec3::UP, yaw_deg.to_radians()).rotate(face);
                let target = world(&start, head) + look * 2.0 + Vec3::UP * rise_m;
                let request = AimIkRequest::new(&UPPER_BODY_AIM_CHAIN, target);
                let solved = BACKENDS.map(|backend| {
                    solve(backend, &rig, &profile, &start, |ik, pose| {
                        ik.aim(pose, &request)
                    })
                });
                let nodes: Vec<usize> = UPPER_BODY_AIM_CHAIN
                    .iter()
                    .filter_map(|&bone| profile.node(bone))
                    .collect();
                let setup = super::AimSetup::new(
                    &IkPose {
                        rig: &rig,
                        profile: &profile,
                        locals: &mut start.locals.clone(),
                        worlds: &mut start.worlds.clone(),
                        placed: start.placed,
                    },
                    &request,
                )
                .unwrap();
                let axes = setup.bone_axes(&start.worlds);
                let limit = request.max_turn_per_bone_deg.to_radians();
                for (backend, (after, outcome)) in BACKENDS.iter().zip(&solved) {
                    assert!(outcome.applied, "{name} {backend:?}");
                    if reachable {
                        assert!(
                            outcome.final_error_deg <= 1.0,
                            "{name} {clip_name} {backend:?} yaw {yaw_deg}: aim off {} deg",
                            outcome.final_error_deg
                        );
                    } else {
                        assert!(outcome.final_error_deg < outcome.initial_error_deg);
                    }
                    for (index, &node) in nodes.iter().enumerate() {
                        let relative =
                            start.locals[node].rotation.inverse() * after.locals[node].rotation;
                        assert!(
                            within_cone_twist(relative, axes[index], limit, limit),
                            "{name} {backend:?}: chain bone {index} turned past its limit"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn both_backends_guard_knees_and_elbows_identically() {
    let mut poses: Vec<StandardPose> = Vec::new();
    for clip_name in [
        "attack",
        "run",
        "dying_backwards",
        "roundhouse_kick",
        "walk",
    ] {
        let clip = clip(clip_name);
        for step in 0..10 {
            poses.push(clip.sample(clip.duration_s() * step as f32 / 9.0, false));
        }
    }
    // Backward bends, sideways bends, twists and overfolds no guard may keep.
    for turn in [
        Quat::from_axis_angle(Vec3::new(1.0, 0.0, 0.0), -0.7),
        Quat::from_axis_angle(Vec3::new(1.0, 0.0, 0.0), 3.0),
        Quat::from_axis_angle(Vec3::new(0.0, 0.0, 1.0), 0.9),
        Quat::from_axis_angle(Vec3::new(0.3, 1.0, 0.2), 2.2),
        Quat {
            x: f32::NAN,
            y: 0.0,
            z: 0.0,
            w: 1.0,
        },
    ] {
        let mut pose = StandardPose::REST;
        for bone in [
            StandardBone::LeftLowerLeg,
            StandardBone::RightLowerLeg,
            StandardBone::LeftLowerArm,
            StandardBone::RightLowerArm,
        ] {
            pose.set_rotation(bone, turn);
        }
        poses.push(pose);
    }
    for pose in poses {
        let guarded = BACKENDS.map(|backend| {
            let mut guarded = pose.clone();
            backend.solver().enforce_limits(&mut guarded);
            guarded
        });
        for bone in StandardBone::ALL {
            let (keel, native) = (guarded[0].rotation(bone), guarded[1].rotation(bone));
            assert!(
                keel.angle_to(native) < 1e-3,
                "{bone:?}: the guards differ ({keel:?} vs {native:?})"
            );
        }
    }
}

/// No Keel type may reach the public API: only the adapters `ik/keel.rs` and `motion/keel.rs`
/// name a Keel crate, and each one's one public item is its unit struct (`KeelIkSolver`,
/// `KeelMotionBlender`; their trait methods are the ports').
#[test]
fn no_keel_type_is_in_the_public_api() {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![src.clone()];
    let mut checked = 0;
    while let Some(path) = files.pop() {
        if path.is_dir() {
            files.extend(
                std::fs::read_dir(&path)
                    .unwrap()
                    .map(|entry| entry.unwrap().path()),
            );
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some("rs")
            || path.ends_with("ik/tests.rs")
            || path.ends_with("motion/tests.rs")
        {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        checked += 1;
        let adapter = if path.ends_with("ik/keel.rs") {
            Some("pub struct KeelIkSolver;")
        } else if path.ends_with("motion/keel.rs") {
            Some("pub struct KeelMotionBlender;")
        } else {
            None
        };
        if let Some(unit) = adapter {
            let public: Vec<&str> = text
                .lines()
                .map(str::trim_start)
                .filter(|line| line.starts_with("pub ") || line.starts_with("pub("))
                .collect();
            assert_eq!(
                public,
                [unit],
                "{} exports only its unit struct",
                path.display()
            );
        } else {
            assert!(
                !text.contains("keel_"),
                "{} names a Keel crate; only ik/keel.rs and motion/keel.rs may",
                path.display()
            );
        }
    }
    assert!(checked > 20, "the crate's sources were scanned");
    let manifest =
        std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
            .unwrap();
    assert!(manifest.contains("sylphx-keel-anim = \"=0.1.7448\""));
}
