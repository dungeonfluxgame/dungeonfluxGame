//! The motion port: both backends agree, and an inertialized switch is continuous in pose and
//! velocity at its moment and lands exactly on the incoming motion when it settles.

use super::{MotionBackend, MotionTransition};
use crate::math::{Quat, Vec3};
use crate::pose::StandardPose;
use crate::skeleton::StandardBone;

const BACKENDS: [MotionBackend; 2] = [MotionBackend::Keel, MotionBackend::Native];
const FRAME_S: f32 = 1.0 / 30.0;
const DURATION_S: f32 = 0.2;

/// A pose whose bones turn smoothly with `t`: motion `kind` 0 or 1 differ in amplitude, rate and
/// phase.
fn moving(kind: usize, t: f32) -> StandardPose {
    let (amplitude, rate, phase) = if kind == 0 {
        (0.4, 2.0, 0.0)
    } else {
        (0.9, 3.5, 1.0)
    };
    let mut pose = StandardPose::REST;
    for (index, bone) in StandardBone::ALL.into_iter().enumerate() {
        let f = index as f32 * 0.37;
        let axis = Vec3::new(f.sin(), 0.6, f.cos());
        pose.set_rotation(
            bone,
            Quat::from_axis_angle(axis, amplitude * (rate * t + phase + f).sin()),
        );
    }
    pose.set_hips_travel(Vec3::new(
        0.05 * (rate * t).sin(),
        0.02 * (rate * t + phase).cos(),
        0.0,
    ));
    pose
}

/// The pose `elapsed_s` after switching from motion 0 to motion 1 at `switch_s`.
fn switched(backend: MotionBackend, switch_s: f32, elapsed_s: f32) -> StandardPose {
    let (from_prev, from) = (moving(0, switch_s - FRAME_S), moving(0, switch_s));
    let (to, to_next) = (moving(1, switch_s), moving(1, switch_s + FRAME_S));
    let transition = MotionTransition {
        from_prev: &from_prev,
        from: &from,
        to: &to,
        to_next: &to_next,
        frame_s: FRAME_S,
        duration_s: DURATION_S,
    };
    let mut pose = moving(1, switch_s + elapsed_s);
    backend
        .blender()
        .inertialize(&transition, elapsed_s, &mut pose);
    pose
}

fn pose_gap(a: &StandardPose, b: &StandardPose) -> f32 {
    StandardBone::ALL
        .into_iter()
        .map(|bone| quat_gap(a.rotation(bone), b.rotation(bone)))
        .fold((a.hips_travel() - b.hips_travel()).length(), f32::max)
}

/// How far apart two rotations are, about half their angle for small gaps, whichever sign each
/// is written in. Unlike `Quat::angle_to` (an arccosine), it resolves gaps far below a milliradian
/// in `f32`.
fn quat_gap(a: Quat, b: Quat) -> f32 {
    let (a, b) = (a.to_array(), b.to_array());
    let apart = |sign: f32| {
        a.iter()
            .zip(b)
            .map(|(x, y)| (x - sign * y).abs())
            .fold(0.0, f32::max)
    };
    apart(1.0).min(apart(-1.0))
}

#[test]
fn the_default_backend_is_keel_and_each_backend_names_itself() {
    assert_eq!(MotionBackend::default(), MotionBackend::Keel);
    for backend in BACKENDS {
        assert_eq!(backend.blender().backend(), backend);
    }
}

#[test]
fn both_backends_inertialize_alike() {
    for switch_s in [0.0, 0.7, 1.9] {
        for elapsed_s in [0.0, 0.01, 0.05, 0.1, 0.15, 0.199, 0.25] {
            let keel = switched(MotionBackend::Keel, switch_s, elapsed_s);
            let native = switched(MotionBackend::Native, switch_s, elapsed_s);
            let gap = pose_gap(&keel, &native);
            assert!(
                gap < 1e-3,
                "at {switch_s}+{elapsed_s}: backends differ by {gap}"
            );
        }
    }
}

#[test]
fn an_inertialized_switch_keeps_pose_and_velocity_then_settles() {
    let switch_s = 0.7;
    for backend in BACKENDS {
        // At the switch the figure is exactly where the outgoing motion had it.
        let at = switched(backend, switch_s, 0.0);
        let gap = pose_gap(&at, &moving(0, switch_s));
        assert!(gap < 1e-3, "{backend:?}: the switch pops by {gap}");
        // Its first step after the switch moves no faster than the outgoing motion did, or the
        // incoming one would: no velocity spike, unlike a crossfade into a far pose.
        let dt = 1e-3;
        let step = pose_gap(&switched(backend, switch_s, dt), &at) / dt;
        let outgoing = pose_gap(&moving(0, switch_s), &moving(0, switch_s - dt)) / dt;
        let incoming = pose_gap(&moving(1, switch_s + dt), &moving(1, switch_s)) / dt;
        assert!(
            step <= outgoing.max(incoming) * 1.05 + 1e-2,
            "{backend:?}: the switch jerks ({step} rad/s vs {outgoing} out, {incoming} in)"
        );
        // Settled, it plays the incoming motion untouched.
        for elapsed_s in [DURATION_S, 0.3, 1.0] {
            let gap = pose_gap(
                &switched(backend, switch_s, elapsed_s),
                &moving(1, switch_s + elapsed_s),
            );
            assert!(gap < 1e-5, "{backend:?}: still offset {gap} at {elapsed_s}");
        }
    }
}

#[test]
fn both_backends_layer_and_blend_alike() {
    let (base, additive, reference) = (moving(0, 0.3), moving(1, 0.8), moving(1, 0.1));
    let mut layered = [base.clone(), base.clone()];
    for (backend, pose) in BACKENDS.into_iter().zip(&mut layered) {
        backend
            .blender()
            .add_layer(pose, &additive, &reference, 0.6);
    }
    let gap = pose_gap(&layered[0], &layered[1]);
    assert!(gap < 1e-4, "additive layers differ by {gap}");
    let mut unlayered = base.clone();
    MotionBackend::Native
        .blender()
        .add_layer(&mut unlayered, &additive, &additive, 1.0);
    assert!(
        pose_gap(&unlayered, &base) < 1e-5,
        "a layer equal to its reference adds nothing"
    );

    let third = moving(0, 1.4);
    let parts = [(&base, 0.5), (&additive, 0.3), (&third, 0.2)];
    let blends = BACKENDS.map(|backend| backend.blender().blend(&parts));
    let gap = pose_gap(&blends[0], &blends[1]);
    assert!(gap < 1e-4, "weighted blends differ by {gap}");
    for backend in BACKENDS {
        let only = backend.blender().blend(&[(&base, 1.0), (&additive, 0.0)]);
        assert!(
            pose_gap(&only, &base) < 1e-5,
            "{backend:?}: a zero weight counts"
        );
    }
}
