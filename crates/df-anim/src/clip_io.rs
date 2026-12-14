//! Builds df-rig [`StandardClip`]s from pose runs. df-rig offers no constructor from poses, so
//! the run goes through its own clip file format ([`df_rig::CLIP_FORMAT`]) and is read back by
//! [`StandardClip::from_json`], which also validates it.
use df_rig::{CLIP_FORMAT, StandardBone, StandardClip, StandardPose};
use serde_json::{Value, json};

use crate::error::AnimError;

/// A standard clip named `id` of `poses`, one every `frame_s` seconds, with the ground speed
/// its planted foot needs (`None` for a clip that does not walk).
pub fn clip_from_poses(
    id: &str,
    frame_s: f32,
    poses: &[StandardPose],
    planted_speed_hip_heights_per_s: Option<f32>,
) -> Result<StandardClip, AnimError> {
    let bones: Vec<&str> = StandardBone::ALL.iter().map(|bone| bone.key()).collect();
    let frames: Vec<Value> = poses
        .iter()
        .map(|pose| {
            json!({
                "rotations": StandardBone::ALL
                    .iter()
                    .map(|bone| pose.rotation(*bone).to_array())
                    .collect::<Vec<_>>(),
                "hips_travel": pose.hips_travel().to_array(),
            })
        })
        .collect();
    let record = json!({
        "format": CLIP_FORMAT,
        "id": id,
        "frame_s": frame_s,
        "planted_speed_hip_heights_per_s": planted_speed_hip_heights_per_s,
        "bones": bones,
        "frames": frames,
    });
    StandardClip::from_json(record.to_string().as_bytes()).map_err(|_| AnimError::ClipFormat)
}
