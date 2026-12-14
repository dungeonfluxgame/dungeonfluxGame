//! [`NativeMotionBlender`]: the pure-Rust [`MotionBlender`], the same algorithms as the Keel
//! backend on this crate's math. Inertialization decays each bone's offset (a rotation vector, and
//! the hips' travel) along its own direction on a quintic that starts at the offset with its
//! velocity and settles with zero velocity and acceleration (Bollo's inertialization); an offset
//! already moving away from zero starts still instead of overshooting, and one closing fast
//! settles sooner.

use super::{MotionBackend, MotionBlender, MotionTransition};
use crate::math::{Quat, Vec3};
use crate::pose::StandardPose;
use crate::skeleton::StandardBone;

/// The pure-Rust motion blender (see the module).
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeMotionBlender;

impl MotionBlender for NativeMotionBlender {
    fn backend(&self) -> MotionBackend {
        MotionBackend::Native
    }

    fn inertialize(
        &self,
        transition: &MotionTransition<'_>,
        elapsed_s: f32,
        pose: &mut StandardPose,
    ) {
        let inv_dt = if transition.frame_s > 1e-6 {
            1.0 / transition.frame_s
        } else {
            0.0
        };
        let blend_s = transition.duration_s.max(0.0);
        let t = elapsed_s.max(0.0);
        for bone in StandardBone::ALL {
            let (from_prev, from) = (
                transition.from_prev.rotation(bone),
                transition.from.rotation(bone),
            );
            let (to, to_next) = (
                transition.to.rotation(bone),
                transition.to_next.rotation(bone),
            );
            let offset = rotation_vector(from, to);
            let velocity =
                (rotation_vector(from, from_prev) - rotation_vector(to_next, to)) * inv_dt;
            let (curve, axis) = vector_curve(offset, velocity, blend_s);
            let angle = curve.eval(t);
            if angle != 0.0 {
                pose.turn(bone, Quat::from_axis_angle(axis, angle));
            }
        }
        let (from_prev, from) = (
            transition.from_prev.hips_travel(),
            transition.from.hips_travel(),
        );
        let (to, to_next) = (
            transition.to.hips_travel(),
            transition.to_next.hips_travel(),
        );
        let (curve, direction) = vector_curve(
            from - to,
            ((from - from_prev) - (to_next - to)) * inv_dt,
            blend_s,
        );
        let travel = curve.eval(t);
        if travel != 0.0 {
            pose.set_hips_travel(pose.hips_travel() + direction * travel);
        }
    }

    fn add_layer(
        &self,
        base: &mut StandardPose,
        additive: &StandardPose,
        reference: &StandardPose,
        weight: f32,
    ) {
        let weight = weight.clamp(0.0, 1.0);
        if weight <= 0.0 || weight.is_nan() {
            return;
        }
        for bone in StandardBone::ALL {
            let delta = reference.rotation(bone).inverse() * additive.rotation(bone);
            let applied = Quat::IDENTITY.slerp(delta, weight);
            base.set_rotation(bone, (base.rotation(bone) * applied).normalized());
        }
        let travel = additive.hips_travel() - reference.hips_travel();
        base.set_hips_travel(base.hips_travel() + travel * weight);
    }

    fn blend(&self, parts: &[(&StandardPose, f32)]) -> StandardPose {
        let total = parts
            .iter()
            .map(|(_, weight)| weight.max(0.0))
            .sum::<f32>()
            .max(1e-6);
        let mut out = StandardPose::REST;
        let mut gathered: Option<f32> = None;
        // Sequential normalized lerp, as the Keel backend blends.
        for (pose, weight) in parts {
            let weight = weight.max(0.0) / total;
            if weight <= 1e-6 {
                continue;
            }
            match gathered {
                None => {
                    out = (*pose).clone();
                    gathered = Some(weight);
                }
                Some(sum) => {
                    let share = weight / (sum + weight).max(1e-6);
                    gathered = Some(sum + weight);
                    for bone in StandardBone::ALL {
                        out.set_rotation(
                            bone,
                            nlerp(out.rotation(bone), pose.rotation(bone), share),
                        );
                    }
                    out.set_hips_travel(out.hips_travel().lerp(pose.hips_travel(), share));
                }
            }
        }
        out
    }
}

/// Normalized lerp of unit quaternions along the shorter arc.
fn nlerp(from: Quat, to: Quat, share: f32) -> Quat {
    let to = if from.dot(to) < 0.0 {
        Quat {
            x: -to.x,
            y: -to.y,
            z: -to.z,
            w: -to.w,
        }
    } else {
        to
    };
    let lerp = |a: f32, b: f32| a + (b - a) * share;
    Quat {
        x: lerp(from.x, to.x),
        y: lerp(from.y, to.y),
        z: lerp(from.z, to.z),
        w: lerp(from.w, to.w),
    }
    .normalized()
}

/// The shortest turn `a * b⁻¹` as a rotation vector (axis times angle, radians).
fn rotation_vector(a: Quat, b: Quat) -> Vec3 {
    let mut turn = a * b.inverse();
    if turn.w < 0.0 {
        turn = Quat {
            x: -turn.x,
            y: -turn.y,
            z: -turn.z,
            w: -turn.w,
        };
    }
    let axis = Vec3::new(turn.x, turn.y, turn.z);
    let sin = axis.length();
    if sin <= 1e-9 {
        return Vec3::ZERO;
    }
    axis * (2.0 * sin.atan2(turn.w.min(1.0)) / sin)
}

/// An offset and its velocity split into a magnitude curve along one direction.
fn vector_curve(offset: Vec3, velocity: Vec3, blend_s: f32) -> (Quintic, Vec3) {
    let direction = offset
        .normalized()
        .or_else(|| velocity.normalized())
        .unwrap_or(Vec3::ZERO);
    (
        Quintic::new(offset.length(), velocity.dot(direction), blend_s),
        direction,
    )
}

/// An offset magnitude `x(t)` with `x(0) = x0`, `x'(0) = v0`, and `x = x' = x'' = 0` from `end`.
#[derive(Debug, Clone, Copy, Default)]
struct Quintic {
    x0: f32,
    v0: f32,
    /// Half the starting acceleration.
    h: f32,
    c: f32,
    b: f32,
    a: f32,
    end: f32,
}

impl Quintic {
    fn new(x0: f32, v0: f32, blend_s: f32) -> Self {
        if blend_s <= 0.0 || (x0 == 0.0 && v0 == 0.0) {
            return Self::default();
        }
        let mut v0 = v0;
        let mut t1 = blend_s;
        if x0 != 0.0 && v0 != 0.0 {
            if v0 * x0 > 0.0 {
                v0 = 0.0;
            } else {
                t1 = t1.min(-5.0 * x0 / v0);
            }
        }
        if t1 <= 1e-6 {
            return Self::default();
        }
        let t2 = t1 * t1;
        let a0 = (-8.0 * v0 * t1 - 20.0 * x0) / t2;
        Self {
            x0,
            v0,
            h: a0 * 0.5,
            c: -(3.0 * a0 * t2 + 12.0 * v0 * t1 + 20.0 * x0) / (2.0 * t2 * t1),
            b: (3.0 * a0 * t2 + 16.0 * v0 * t1 + 30.0 * x0) / (2.0 * t2 * t2),
            a: -(a0 * t2 + 6.0 * v0 * t1 + 12.0 * x0) / (2.0 * t2 * t2 * t1),
            end: t1,
        }
    }

    fn eval(&self, t: f32) -> f32 {
        if t >= self.end {
            return 0.0;
        }
        let t = t.max(0.0);
        (((((self.a * t + self.b) * t + self.c) * t + self.h) * t) + self.v0) * t + self.x0
    }
}
