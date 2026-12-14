//! Rotation arithmetic the mixer, synthesizer and physics share on top of df-rig's types:
//! rotation vectors (axis times angle), axis turns in degrees and weighted pose averages.
use df_rig::{Quat, StandardPose, Vec3};

pub(crate) const X_AXIS: Vec3 = Vec3::new(1.0, 0.0, 0.0);
pub(crate) const Z_AXIS: Vec3 = Vec3::new(0.0, 0.0, 1.0);

pub(crate) fn turn_x(degrees: f32) -> Quat {
    Quat::from_axis_angle(X_AXIS, degrees.to_radians())
}

pub(crate) fn turn_y(degrees: f32) -> Quat {
    Quat::from_axis_angle(Vec3::UP, degrees.to_radians())
}

pub(crate) fn turn_z(degrees: f32) -> Quat {
    Quat::from_axis_angle(Z_AXIS, degrees.to_radians())
}

/// `rotation` as axis times angle (radians), along the shorter arc.
pub(crate) fn rotation_vector(rotation: Quat) -> Vec3 {
    let rotation = if rotation.w < 0.0 {
        Quat {
            x: -rotation.x,
            y: -rotation.y,
            z: -rotation.z,
            w: -rotation.w,
        }
    } else {
        rotation
    };
    let axis = Vec3::new(rotation.x, rotation.y, rotation.z);
    let sine = axis.length();
    if sine < 1e-7 {
        return axis * 2.0;
    }
    axis * (2.0 * sine.atan2(rotation.w) / sine)
}

/// The rotation whose axis times angle is `vector`.
pub(crate) fn from_rotation_vector(vector: Vec3) -> Quat {
    let angle = vector.length();
    if angle < 1e-7 {
        return Quat {
            x: vector.x * 0.5,
            y: vector.y * 0.5,
            z: vector.z * 0.5,
            w: 1.0,
        }
        .normalized();
    }
    Quat::from_axis_angle(vector, angle)
}

/// The weighted average of `poses` (weights need not sum to one; non-positive ones are
/// skipped); rest when none carry weight.
pub(crate) fn blend_weighted(poses: &[(&StandardPose, f32)]) -> StandardPose {
    let mut total = 0.0_f32;
    let mut out = StandardPose::REST;
    for (pose, weight) in poses {
        if !weight.is_finite() || *weight <= 0.0 {
            continue;
        }
        total += weight;
        out = if total == *weight {
            (*pose).clone()
        } else {
            out.blend(pose, weight / total)
        };
    }
    out
}

/// Smooth 0-to-1 ease with zero slope at both ends (C1).
pub(crate) fn smoothstep(share: f32) -> f32 {
    let share = share.clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}
