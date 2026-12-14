//! The fake of the physics port: each die glides from its launch to a rest on a face (a d4 on
//! the face under its reading corner) in a fixed time, with no physics. Tests use it where the
//! tumble itself does not matter; its tumbles have the shape the Rapier adapter's have.

use crate::playback::Pose;
use crate::solids::{Solid, cross, dot, normalized, rotate};
use crate::throw::{DiceTumble, Launch, Tumble, TumbleError};
use crate::wire::DIE_RADIUS_MM;

/// Frames of every fake tumble: one second.
pub const FAKE_TUMBLE_FRAMES: usize = 60;

#[derive(Debug, Default)]
pub struct FakeTumbler;

impl DiceTumble for FakeTumbler {
    fn tumble(&self, launches: &[Launch]) -> Result<Tumble, TumbleError> {
        let paths = launches
            .iter()
            .map(|launch| {
                let rest = rest_of(launch);
                (0..FAKE_TUMBLE_FRAMES)
                    .map(|frame| {
                        let share = frame as f32 / (FAKE_TUMBLE_FRAMES - 1) as f32;
                        Pose {
                            position_m: std::array::from_fn(|axis| {
                                launch.position_m[axis]
                                    + (rest.position_m[axis] - launch.position_m[axis]) * share
                            }),
                            rotation: if frame + 1 == FAKE_TUMBLE_FRAMES {
                                rest.rotation
                            } else {
                                launch.rotation
                            },
                        }
                    })
                    .collect()
            })
            .collect();
        Ok(Tumble { paths })
    }
}

/// Where a launched die comes to rest: on the felt below its launch, on the face its launch turn
/// points most nearly down.
fn rest_of(launch: &Launch) -> Pose {
    let solid = Solid::cached(launch.kind);
    let down = [0.0, -1.0, 0.0];
    let resting = solid
        .normals
        .iter()
        .enumerate()
        .map(|(face, normal)| (face, dot(rotate(launch.rotation, *normal), down)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(0, |(face, _)| face);
    let rotation = arc(solid.normals[resting], down);
    let radius_m = DIE_RADIUS_MM / 1000.0;
    let lowest = solid
        .corners
        .iter()
        .map(|corner| rotate(rotation, *corner)[1])
        .fold(f32::INFINITY, f32::min);
    Pose {
        position_m: [
            launch.position_m[0],
            -lowest * radius_m,
            launch.position_m[2],
        ],
        rotation,
    }
}

/// The shortest turn taking unit vector `from` to unit vector `to`.
fn arc(from: [f32; 3], to: [f32; 3]) -> [f32; 4] {
    let cosine = dot(from, to);
    if cosine < -0.9999 {
        // Opposite: half a turn about any axis square to `from`.
        let side = if from[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 0.0, 1.0]
        };
        let axis = normalized(cross(from, side));
        return [axis[0], axis[1], axis[2], 0.0];
    }
    let axis = cross(from, to);
    let w = 1.0 + cosine;
    let length = (dot(axis, axis) + w * w).sqrt();
    [
        axis[0] / length,
        axis[1] / length,
        axis[2] / length,
        w / length,
    ]
}
