//! Playing a die's track back: its pose at any moment, blended between the sent frames.

use crate::wire::{DieTrackView, QUATERNION_SCALE, TRACK_FRAME_MS};

/// Where a die is and how it is turned, in the tray's metres (y up from the felt) and a unit
/// quaternion `[x, y, z, w]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub position_m: [f32; 3],
    pub rotation: [f32; 4],
}

/// The frame of `track` at `elapsed_ms` from the throw (its last once it rests), as tray metres
/// and a unit quaternion, blended between the two frames around it.
pub fn pose_at(track: &DieTrackView, elapsed_ms: f32) -> Option<Pose> {
    let last = track.frames.len().checked_sub(1)?;
    let at = (elapsed_ms.max(0.0) / TRACK_FRAME_MS).min(last as f32);
    let index = at.floor() as usize;
    let next = (index + 1).min(last);
    let pose = |frame: &[i16; 7]| Pose {
        position_m: [
            f32::from(frame[0]) / 1000.0,
            f32::from(frame[1]) / 1000.0,
            f32::from(frame[2]) / 1000.0,
        ],
        rotation: [
            f32::from(frame[3]) / QUATERNION_SCALE,
            f32::from(frame[4]) / QUATERNION_SCALE,
            f32::from(frame[5]) / QUATERNION_SCALE,
            f32::from(frame[6]) / QUATERNION_SCALE,
        ],
    };
    let from = pose(&track.frames[index]);
    if index == next {
        return Some(Pose {
            position_m: from.position_m,
            rotation: normalize_quaternion(from.rotation),
        });
    }
    let share = at - index as f32;
    let to = pose(&track.frames[next]);
    Some(Pose {
        position_m: [
            from.position_m[0] + (to.position_m[0] - from.position_m[0]) * share,
            from.position_m[1] + (to.position_m[1] - from.position_m[1]) * share,
            from.position_m[2] + (to.position_m[2] - from.position_m[2]) * share,
        ],
        rotation: nlerp(from.rotation, to.rotation, share),
    })
}

fn normalize_quaternion(rotation: [f32; 4]) -> [f32; 4] {
    let length = (rotation[0] * rotation[0]
        + rotation[1] * rotation[1]
        + rotation[2] * rotation[2]
        + rotation[3] * rotation[3])
        .sqrt();
    if length <= f32::EPSILON {
        return rotation;
    }
    [
        rotation[0] / length,
        rotation[1] / length,
        rotation[2] / length,
        rotation[3] / length,
    ]
}

/// The turn `share` of the way from `from` to `to`, by the shorter way, normalized.
fn nlerp(from: [f32; 4], to: [f32; 4], share: f32) -> [f32; 4] {
    let dot = from[0] * to[0] + from[1] * to[1] + from[2] * to[2] + from[3] * to[3];
    let sign = if dot >= 0.0 { 1.0 } else { -1.0 };
    let blended = [
        from[0] + (to[0] * sign - from[0]) * share,
        from[1] + (to[1] * sign - from[1]) * share,
        from[2] + (to[2] * sign - from[2]) * share,
        from[3] + (to[3] * sign - from[3]) * share,
    ];
    let length = (blended[0] * blended[0]
        + blended[1] * blended[1]
        + blended[2] * blended[2]
        + blended[3] * blended[3])
        .sqrt();
    if length <= f32::EPSILON {
        return from;
    }
    [
        blended[0] / length,
        blended[1] / length,
        blended[2] / length,
        blended[3] / length,
    ]
}
