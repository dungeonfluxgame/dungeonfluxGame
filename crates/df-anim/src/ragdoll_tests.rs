use df_rig::{Mat4, StandardBone, StandardPose, Transform, Vec3};

use crate::body::BodyProportions;
use crate::foot_placement_tests::maren;
use crate::mask::BoneMask;
use crate::ragdoll::{
    DownReaction, RagdollBackend, RagdollBody, RagdollMode, RagdollPoint, RagdollPose,
    RagdollReflex, RagdollSetup, RagdollSolver, ReflexAction, create_ragdoll,
};
use crate::synth::{AnimKind, Posture, SynthRequest, synth_pose};
use crate::terrain::{FlatSurface, StairSurface, TerrainSurface};

const BACKENDS: [RagdollBackend; 2] = [RagdollBackend::Rapier, RagdollBackend::Xpbd];
const FRAME_S: f32 = 1.0 / 60.0;
const HIP_HEIGHT_M: f32 = 0.95;

fn standing() -> StandardPose {
    synth_pose(
        &SynthRequest::new(AnimKind::PostureBias(Posture::Standing)),
        0.0,
    )
}

fn placed_at(at: Vec3) -> Mat4 {
    Transform {
        translation: at,
        ..Transform::IDENTITY
    }
    .matrix()
}

fn pose_at(at: Vec3) -> RagdollPose {
    RagdollPose::from_standard_pose(
        &standing(),
        &BodyProportions::standard(HIP_HEIGHT_M),
        &placed_at(at),
    )
}

/// A ragdoll of `backend` taking over a standing figure at `at` that moved at `velocity`.
fn ragdoll(
    backend: RagdollBackend,
    mode: RagdollMode,
    terrain: &dyn TerrainSurface,
    at: Vec3,
    velocity: Vec3,
) -> Box<dyn RagdollSolver> {
    let pose = pose_at(at);
    let previous = pose_at(at - velocity * FRAME_S);
    create_ragdoll(
        backend,
        &RagdollSetup {
            pose: &pose,
            previous: Some(&previous),
            frame_s: FRAME_S,
            mode,
            terrain,
            reflex: RagdollReflex::Off,
        },
    )
    .expect("the ragdoll builds")
}

/// Steps `solver` for `seconds`, checking every frame that no point sinks into `terrain` and
/// that both knees fold forward.
fn run(solver: &mut dyn RagdollSolver, terrain: &dyn TerrainSurface, seconds: f32, context: &str) {
    let frames = (seconds / FRAME_S).round() as usize;
    for frame in 0..frames {
        solver.step(FRAME_S);
        for point in RagdollPoint::ALL {
            let at = solver.point(point);
            assert!(
                at.x.is_finite() && at.y.is_finite() && at.z.is_finite(),
                "{context}: {point:?} is not finite at frame {frame}"
            );
            let ground = terrain.sample(at.x, at.z).height_y_m;
            assert!(
                at.y > ground - 0.03,
                "{context}: {point:?} sinks to {} under {ground} at frame {frame}",
                at.y
            );
        }
        for (thigh, hip, knee, ankle) in [
            (
                RagdollBody::LeftUpperLeg,
                RagdollPoint::LeftHip,
                RagdollPoint::LeftKnee,
                RagdollPoint::LeftAnkle,
            ),
            (
                RagdollBody::RightUpperLeg,
                RagdollPoint::RightHip,
                RagdollPoint::RightKnee,
                RagdollPoint::RightAnkle,
            ),
        ] {
            let fold = knee_fold_deg(solver, thigh, hip, knee, ankle);
            assert!(
                fold > -6.0,
                "{context}: {thigh:?}'s knee bends {fold} degrees backwards"
            );
        }
    }
}

/// The knee's signed fold: the turn from the thigh to the shin about the thigh's own fold
/// (standard +X) axis, positive bending forward.
fn knee_fold_deg(
    solver: &dyn RagdollSolver,
    thigh: RagdollBody,
    hip: RagdollPoint,
    knee: RagdollPoint,
    ankle: RagdollPoint,
) -> f32 {
    let axis = solver.body_frame(thigh).rotate(Vec3::new(1.0, 0.0, 0.0));
    let upper = solver.point(knee) - solver.point(hip);
    let lower = solver.point(ankle) - solver.point(knee);
    axis.dot(upper.cross(lower))
        .atan2(upper.dot(lower))
        .to_degrees()
}

/// The mean of the body's points.
fn centroid(solver: &dyn RagdollSolver) -> Vec3 {
    let sum = RagdollPoint::ALL
        .iter()
        .fold(Vec3::ZERO, |sum, point| sum + solver.point(*point));
    sum * (1.0 / RagdollPoint::ALL.len() as f32)
}

fn assert_pose_finite(pose: &StandardPose, context: &str) {
    for bone in StandardBone::ALL {
        let rotation = pose.rotation(bone).to_array();
        assert!(
            rotation.iter().all(|value| value.is_finite()),
            "{context}: {bone:?}"
        );
        let length = rotation
            .iter()
            .map(|value| value * value)
            .sum::<f32>()
            .sqrt();
        assert!(
            (length - 1.0).abs() < 1e-3,
            "{context}: {bone:?} is not a unit turn"
        );
    }
    let travel = pose.hips_travel();
    assert!(travel.x.is_finite() && travel.y.is_finite() && travel.z.is_finite());
}

fn settle(solver: &mut dyn RagdollSolver, terrain: &dyn TerrainSurface, context: &str) {
    for _ in 0..12 {
        if solver.is_settled() {
            return;
        }
        run(solver, terrain, 1.0, context);
    }
    assert!(solver.is_settled(), "{context}: still moving after 12 s");
}

#[test]
fn collapse_crumples_forward_kneed_and_settles_on_flat_ground_for_both_backends() {
    let flat = FlatSurface { height_y_m: 0.0 };
    let mut rests = Vec::new();
    for backend in BACKENDS {
        let context = format!("{backend:?} collapse");
        let mut solver = ragdoll(
            backend,
            RagdollMode::Collapse,
            &flat,
            Vec3::ZERO,
            Vec3::ZERO,
        );
        let solver: &mut dyn RagdollSolver = solver.as_mut();
        assert_eq!(solver.backend(), backend);
        assert_eq!(solver.mode(), RagdollMode::Collapse);
        let start = solver.point(RagdollPoint::Hips);
        run(solver, &flat, 3.0, &context);
        settle(solver, &flat, &context);
        let rest = solver.point(RagdollPoint::Hips);
        assert!(
            rest.y < 0.4 * start.y,
            "{context}: the hips only fell to {}",
            rest.y
        );
        let pose = solver.to_standard_pose();
        assert_pose_finite(&pose, &context);
        assert!(
            pose.hips_travel().y < -0.5,
            "{context}: travel {:?}",
            pose.hips_travel()
        );
        let blended = solver.blend_to_pose(&standing(), 0.5);
        assert_pose_finite(&blended, &context);
        rests.push(rest);
    }
    // Parity: both backends crumple to the floor in about the same place.
    let (rapier, xpbd) = (rests[0], rests[1]);
    assert!(
        (rapier.y - xpbd.y).abs() < 0.25,
        "rest heights {rapier:?} and {xpbd:?}"
    );
    let drift = Vec3::new(rapier.x - xpbd.x, 0.0, rapier.z - xpbd.z).length();
    assert!(drift < 0.8, "the backends' bodies end {drift} m apart");
}

#[test]
fn bodies_inherit_the_figures_velocity_for_both_backends() {
    let flat = FlatSurface { height_y_m: 0.0 };
    let running = Vec3::new(0.0, 0.0, 3.0);
    for backend in BACKENDS {
        let solver = ragdoll(backend, RagdollMode::Knockback, &flat, Vec3::ZERO, running);
        for body in [
            RagdollBody::Hips,
            RagdollBody::Chest,
            RagdollBody::LeftUpperLeg,
        ] {
            let velocity = solver.body_velocity(body);
            assert!(
                (velocity.z - 3.0).abs() < 0.3 && velocity.x.abs() < 0.3,
                "{backend:?}: {body:?} starts at {velocity:?}"
            );
        }
    }
    // A pose read from a real rig carries the same inheritance.
    let (rig, profile) = maren();
    let rig_pose = |z: f32| {
        let (mut locals, mut worlds) = (Vec::new(), Vec::new());
        profile.pose_locals(&rig, &standing(), &mut locals);
        rig.world_matrices(&locals, &mut worlds);
        RagdollPose::from_rig(&rig, &profile, &worlds, &placed_at(Vec3::new(0.0, 0.0, z)))
            .expect("Maren has every ragdoll bone")
    };
    let (now, before) = (rig_pose(0.0), rig_pose(-2.0 * FRAME_S));
    let hips = now.point(RagdollPoint::Hips);
    assert!(
        (hips.y - profile.hip_height_m()).abs() < 0.1,
        "hips at {hips:?}"
    );
    for backend in BACKENDS {
        let solver = create_ragdoll(
            backend,
            &RagdollSetup {
                pose: &now,
                previous: Some(&before),
                frame_s: FRAME_S,
                mode: RagdollMode::Knockback,
                terrain: &flat,
                reflex: RagdollReflex::Off,
            },
        )
        .unwrap();
        let velocity = solver.body_velocity(RagdollBody::Hips);
        assert!(
            (velocity.z - 2.0).abs() < 0.3,
            "{backend:?}: Maren's hips {velocity:?}"
        );
    }
}

#[test]
fn knockback_impulses_and_blasts_throw_the_body_for_both_backends() {
    let flat = FlatSurface { height_y_m: 0.0 };
    for backend in BACKENDS {
        let context = format!("{backend:?} knockback");
        let mut solver = ragdoll(
            backend,
            RagdollMode::Knockback,
            &flat,
            Vec3::ZERO,
            Vec3::ZERO,
        );
        solver.apply_impulse(RagdollBody::Chest, Vec3::new(0.0, 20.0, 160.0));
        let before = centroid(solver.as_ref());
        run(solver.as_mut(), &flat, 0.6, &context);
        let moved = centroid(solver.as_ref()) - before;
        assert!(
            moved.z > 0.3,
            "{context}: the blow moved the body only {moved:?}"
        );
        settle(solver.as_mut(), &flat, &context);
        assert_pose_finite(&solver.to_standard_pose(), &context);

        let context = format!("{backend:?} blast");
        let mut solver = ragdoll(
            backend,
            RagdollMode::Knockback,
            &flat,
            Vec3::ZERO,
            Vec3::ZERO,
        );
        solver.apply_radial_blast(Vec3::new(-1.0, 0.5, 0.0), 60.0, 3.0);
        let thrown = solver.body_velocity(RagdollBody::Chest);
        assert!(thrown.x > 0.5, "{context}: the chest flies at {thrown:?}");
        let before = centroid(solver.as_ref());
        run(solver.as_mut(), &flat, 0.6, &context);
        let moved = centroid(solver.as_ref()) - before;
        assert!(moved.x > 0.2, "{context}: the body moves only {moved:?}");
        // A blast out of reach does nothing.
        let mut calm = ragdoll(
            backend,
            RagdollMode::Knockback,
            &flat,
            Vec3::ZERO,
            Vec3::ZERO,
        );
        calm.apply_radial_blast(Vec3::new(-10.0, 0.5, 0.0), 60.0, 3.0);
        assert!(calm.body_velocity(RagdollBody::Chest).length() < 1e-3);
    }
}

#[test]
fn active_stagger_keeps_the_hips_planted_while_the_upper_body_reels_for_both_backends() {
    let flat = FlatSurface { height_y_m: 0.0 };
    for backend in BACKENDS {
        let context = format!("{backend:?} stagger");
        let mode = RagdollMode::ActiveStagger {
            motor_stiffness: 300.0,
        };
        let mut solver = ragdoll(backend, mode, &flat, Vec3::ZERO, Vec3::ZERO);
        let hips = solver.point(RagdollPoint::Hips);
        let head = solver.point(RagdollPoint::HeadTop);
        solver.apply_impulse(RagdollBody::Chest, Vec3::new(0.0, 0.0, 25.0));
        let mut reeled = 0.0_f32;
        for _ in 0..60 {
            run(solver.as_mut(), &flat, FRAME_S, &context);
            reeled = reeled.max((solver.point(RagdollPoint::HeadTop) - head).length());
            let moved = (solver.point(RagdollPoint::Hips) - hips).length();
            assert!(moved < 0.03, "{context}: the hips slide {moved} m");
        }
        assert!(
            reeled > 0.03,
            "{context}: the head never reels ({reeled} m)"
        );
        let animated = standing();
        let blended = solver.partial_stagger_blend(&animated, &BoneMask::FEATHERED_UPPER, 1.0);
        assert_pose_finite(&blended, &context);
        for bone in [StandardBone::LeftUpperLeg, StandardBone::RightLowerLeg] {
            assert_eq!(
                blended.rotation(bone),
                animated.rotation(bone),
                "{context}: {bone:?}"
            );
        }
    }
}

#[test]
fn a_figure_knocked_down_a_stair_flight_tumbles_down_it_for_both_backends() {
    // Six 0.2 m steps rise along +z; the top landing (1.2 m) starts at z = 1.8.
    let stairs = StairSurface {
        step_height_m: 0.2,
        tread_depth_m: 0.3,
        yaw_rad: 0.0,
        step_count: 6,
    };
    for backend in BACKENDS {
        let context = format!("{backend:?} stair tumble");
        let at = Vec3::new(0.0, 1.2, 1.95);
        let mut solver = ragdoll(backend, RagdollMode::Knockback, &stairs, at, Vec3::ZERO);
        let start = solver.point(RagdollPoint::Hips);
        solver.apply_impulse(RagdollBody::Chest, Vec3::new(0.0, 10.0, -110.0));
        run(solver.as_mut(), &stairs, 4.0, &context);
        let end = solver.point(RagdollPoint::Hips);
        assert!(
            end.y < start.y - 0.8,
            "{context}: the hips only fall from {start:?} to {end:?}"
        );
        assert!(
            end.z < start.z - 0.4,
            "{context}: the body stays on the landing at {end:?}"
        );
        assert_pose_finite(&solver.to_standard_pose(), &context);
    }
}

/// A Rapier knockback with `reflex` muscles, taking over a standing figure at the origin.
fn reflex_ragdoll(reflex: RagdollReflex, flat: &FlatSurface) -> Box<dyn RagdollSolver> {
    let pose = pose_at(Vec3::ZERO);
    create_ragdoll(
        RagdollBackend::Rapier,
        &RagdollSetup {
            pose: &pose,
            previous: None,
            frame_s: FRAME_S,
            mode: RagdollMode::Knockback,
            terrain: flat,
            reflex,
        },
    )
    .expect("the reflex ragdoll builds")
}

/// The thighs' mean swing forward of the spine, in radians.
fn thigh_fold(solver: &dyn RagdollSolver) -> f32 {
    let spine = solver.point(RagdollPoint::Chest) - solver.point(RagdollPoint::Hips);
    let mean = [
        (RagdollPoint::LeftHip, RagdollPoint::LeftKnee),
        (RagdollPoint::RightHip, RagdollPoint::RightKnee),
    ]
    .map(|(hip, knee)| {
        let thigh = solver.point(knee) - solver.point(hip);
        let cos = spine.normalized().unwrap().dot(thigh.normalized().unwrap());
        std::f32::consts::PI - cos.clamp(-1.0, 1.0).acos()
    });
    (mean[0] + mean[1]) * 0.5
}

#[test]
fn a_defending_body_guards_braces_as_it_falls_and_curls_up_once_down() {
    let flat = FlatSurface { height_y_m: 0.0 };
    let mut solver = reflex_ragdoll(
        RagdollReflex::Defend {
            once_down: DownReaction::CoverUp,
        },
        &flat,
    );
    solver.apply_impulse(RagdollBody::Chest, Vec3::new(0.0, 10.0, -120.0));
    let mut seen = vec![solver.reflex_action()];
    for _ in 0..(5.0 / FRAME_S) as usize {
        solver.step(FRAME_S);
        let action = solver.reflex_action();
        if seen.last() != Some(&action) {
            seen.push(action);
        }
    }
    assert_eq!(seen.first(), Some(&ReflexAction::Stunned), "{seen:?}");
    assert!(
        seen.contains(&ReflexAction::Brace),
        "never braced: {seen:?}"
    );
    assert_eq!(seen.last(), Some(&ReflexAction::Curl), "{seen:?}");
    assert_pose_finite(&solver.to_standard_pose(), "defend");
    let mut limp = reflex_ragdoll(RagdollReflex::Off, &flat);
    limp.apply_impulse(RagdollBody::Chest, Vec3::new(0.0, 10.0, -120.0));
    run(limp.as_mut(), &flat, 5.0, "limp");
    assert!(
        thigh_fold(solver.as_ref()) > thigh_fold(limp.as_ref()) + 0.5,
        "curled thighs fold {} against limp {}",
        thigh_fold(solver.as_ref()),
        thigh_fold(limp.as_ref())
    );
}

#[test]
fn a_guarding_body_raises_its_hands_to_its_face() {
    let flat = FlatSurface { height_y_m: 0.0 };
    let mut solver = reflex_ragdoll(RagdollReflex::Guard, &flat);
    run(solver.as_mut(), &flat, 0.6, "guard");
    assert_eq!(solver.reflex_action(), ReflexAction::Guard);
    let neck = solver.point(RagdollPoint::Neck);
    for wrist in [RagdollPoint::LeftWrist, RagdollPoint::RightWrist] {
        let at = solver.point(wrist);
        assert!(
            (at - neck).length() < 0.35,
            "{wrist:?} at {at:?} is far from the neck at {neck:?}"
        );
    }
}

#[test]
fn reflexes_need_a_free_rapier_body() {
    let flat = FlatSurface { height_y_m: 0.0 };
    let pose = pose_at(Vec3::ZERO);
    for (backend, mode) in [
        (RagdollBackend::Xpbd, RagdollMode::Knockback),
        (
            RagdollBackend::Rapier,
            RagdollMode::ActiveStagger {
                motor_stiffness: 300.0,
            },
        ),
    ] {
        let built = create_ragdoll(
            backend,
            &RagdollSetup {
                pose: &pose,
                previous: None,
                frame_s: FRAME_S,
                mode,
                terrain: &flat,
                reflex: RagdollReflex::Defend {
                    once_down: DownReaction::CoverUp,
                },
            },
        );
        assert!(built.is_err(), "{backend:?} {mode:?} accepted reflexes");
    }
}

#[test]
fn a_defending_body_that_lands_face_down_lies_flat_instead_of_kneeling() {
    let flat = FlatSurface { height_y_m: 0.0 };
    let mut solver = reflex_ragdoll(
        RagdollReflex::Defend {
            once_down: DownReaction::CoverUp,
        },
        &flat,
    );
    // Shoved from behind (the figure faces +z): it falls on its face.
    solver.apply_impulse(RagdollBody::Chest, Vec3::new(0.0, 5.0, 90.0));
    run(solver.as_mut(), &flat, 5.0, "face down");
    assert_eq!(solver.reflex_action(), ReflexAction::Curl);
    let chest_front = solver
        .body_frame(RagdollBody::Chest)
        .rotate(Vec3::new(0.0, 0.0, 1.0));
    assert!(chest_front.y < -0.5, "not face down: front {chest_front:?}");
    let hips = solver.point(RagdollPoint::Hips);
    assert!(
        hips.y < 0.3 * HIP_HEIGHT_M,
        "the hips are propped up at {hips:?}"
    );
    assert!(
        thigh_fold(solver.as_ref()) < 0.8,
        "the thighs fold {} under the body",
        thigh_fold(solver.as_ref())
    );
}

/// The angle between two segments meeting at `middle`, folded from straight, in radians.
fn fold_at(
    solver: &dyn RagdollSolver,
    root: RagdollPoint,
    middle: RagdollPoint,
    end: RagdollPoint,
) -> f32 {
    let upper = (solver.point(middle) - solver.point(root))
        .normalized()
        .unwrap();
    let lower = (solver.point(end) - solver.point(middle))
        .normalized()
        .unwrap();
    upper.dot(lower).clamp(-1.0, 1.0).acos()
}

/// How far `point` lies from the segment from `from` to `to`.
fn distance_to_segment(point: Vec3, from: Vec3, to: Vec3) -> f32 {
    let along = to - from;
    let share = ((point - from).dot(along) / along.dot(along).max(1e-9)).clamp(0.0, 1.0);
    (point - (from + along * share)).length()
}

#[test]
fn an_out_cold_body_slumps_with_its_limbs_outside_its_trunk_and_off_their_stops() {
    let flat = FlatSurface { height_y_m: 0.0 };
    for push in [
        Vec3::new(0.0, 10.0, -120.0),
        Vec3::new(0.0, 5.0, 90.0),
        Vec3::new(110.0, 8.0, 0.0),
    ] {
        let context = format!("out cold, pushed {push:?}");
        let mut solver = reflex_ragdoll(RagdollReflex::Off, &flat);
        solver.apply_impulse(RagdollBody::Chest, push);
        run(solver.as_mut(), &flat, 4.0, &context);
        for (hip, knee, ankle) in [
            (
                RagdollPoint::LeftHip,
                RagdollPoint::LeftKnee,
                RagdollPoint::LeftAnkle,
            ),
            (
                RagdollPoint::RightHip,
                RagdollPoint::RightKnee,
                RagdollPoint::RightAnkle,
            ),
        ] {
            let fold = fold_at(solver.as_ref(), hip, knee, ankle).to_degrees();
            assert!(fold < 125.0, "{context}: {knee:?} folded {fold} degrees");
        }
        let trunk = [
            (RagdollPoint::Hips, RagdollPoint::Spine, 0.13),
            (RagdollPoint::Spine, RagdollPoint::Chest, 0.12),
            (RagdollPoint::Chest, RagdollPoint::Neck, 0.13),
        ];
        for limb in [
            RagdollPoint::LeftWrist,
            RagdollPoint::RightWrist,
            RagdollPoint::LeftAnkle,
            RagdollPoint::RightAnkle,
        ] {
            for (from, to, radius) in trunk {
                let gap =
                    distance_to_segment(solver.point(limb), solver.point(from), solver.point(to));
                assert!(
                    gap > radius,
                    "{context}: {limb:?} is {gap} m inside the {from:?} capsule"
                );
            }
        }
    }
}

#[test]
fn a_writhing_body_keeps_moving_its_arms_and_legs_once_down() {
    let flat = FlatSurface { height_y_m: 0.0 };
    let mut solver = reflex_ragdoll(
        RagdollReflex::Defend {
            once_down: DownReaction::Writhe,
        },
        &flat,
    );
    solver.apply_impulse(RagdollBody::Chest, Vec3::new(0.0, 10.0, -120.0));
    run(solver.as_mut(), &flat, 2.0, "writhe landing");
    assert_eq!(solver.reflex_action(), ReflexAction::Writhe);
    let limbs = [
        RagdollPoint::LeftWrist,
        RagdollPoint::RightWrist,
        RagdollPoint::LeftAnkle,
        RagdollPoint::RightAnkle,
    ];
    let mut travel = [0.0_f32; 4];
    let mut was = limbs.map(|limb| solver.point(limb));
    for _ in 0..(4.0 / FRAME_S) as usize {
        solver.step(FRAME_S);
        for (index, limb) in limbs.into_iter().enumerate() {
            let now = solver.point(limb);
            travel[index] += (now - was[index]).length();
            was[index] = now;
        }
    }
    assert_pose_finite(&solver.to_standard_pose(), "writhe");
    for (limb, moved) in limbs.into_iter().zip(travel) {
        assert!(
            moved > 0.4,
            "{limb:?} only moved {moved} m in 4 s of writhing"
        );
    }
    assert!(!solver.is_settled(), "the writhing body went still");
}

#[test]
fn a_body_that_blacks_out_on_landing_goes_slack_and_settles() {
    let flat = FlatSurface { height_y_m: 0.0 };
    let mut solver = reflex_ragdoll(
        RagdollReflex::Defend {
            once_down: DownReaction::BlackOut,
        },
        &flat,
    );
    solver.apply_impulse(RagdollBody::Chest, Vec3::new(0.0, 10.0, -120.0));
    run(solver.as_mut(), &flat, 6.0, "black out");
    assert_eq!(solver.reflex_action(), ReflexAction::BlackedOut);
    assert!(solver.is_settled(), "the blacked-out body never settled");
}
