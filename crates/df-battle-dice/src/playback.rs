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
    let share = at - index as f32;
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
    let (from, to) = (pose(&track.frames[index]), pose(&track.frames[next]));
    Some(Pose {
        position_m: std::array::from_fn(|axis| {
            from.position_m[axis] + (to.position_m[axis] - from.position_m[axis]) * share
        }),
        rotation: nlerp(from.rotation, to.rotation, share),
    })
}

/// The turn `share` of the way from `from` to `to`, by the shorter way, normalized.
fn nlerp(from: [f32; 4], to: [f32; 4], share: f32) -> [f32; 4] {
    let aligned = from.iter().zip(&to).map(|(a, b)| a * b).sum::<f32>() >= 0.0;
    let sign = if aligned { 1.0 } else { -1.0 };
    let blended: [f32; 4] =
        std::array::from_fn(|axis| from[axis] + (to[axis] * sign - from[axis]) * share);
    let length = blended
        .iter()
        .map(|value| value * value)
        .sum::<f32>()
        .sqrt();
    if length <= f32::EPSILON {
        return from;
    }
    blended.map(|value| value / length)
}
