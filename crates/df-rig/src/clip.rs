//! Standard clips: a clip as a run of standard poses at a fixed frame time, independent of the
//! rig it came from, and its file format. A rig's clip becomes one by the backwards retarget
//! through its source rig's profile ([`StandardClip::import`]).
//!
//! The file (`*.clip.json`) is `{ "format": "df-rig standard clip 1", "id", "frame_s",
//! "planted_speed_hip_heights_per_s" (or null), "bones": [standard bone keys], "frames": [{
//! "rotations": [[x, y, z, w] per bone], "hips_travel": [x, y, z] }] }`. A bone the file does
//! not list stays at rest.
use serde::{Deserialize, Serialize};

use crate::error::{ClipCause, RigError};
use crate::math::{Mat4, Quat, Vec3};
use crate::pose::StandardPose;
use crate::profile::RigProfile;
use crate::rig::{Rig, RigClip};
use crate::skeleton::StandardBone;

/// The `format` every standard clip file names.
pub const CLIP_FORMAT: &str = "df-rig standard clip 1";
/// Below this, in hip heights a second, a clip's planted foot does not travel: it is not
/// locomotion.
pub(crate) const LEAST_PLANTED_SPEED: f32 = 0.05;
/// How high above its lowest point in a clip a foot may stand, in hip heights, and still count
/// as planted.
const PLANTED_LIFT_SHARE: f32 = 0.06;
/// Hard ceiling on frames in a standard clip (10 minutes at 60 fps).
const MAX_STANDARD_CLIP_FRAMES: usize = 36_000;
/// Fallback frame interval when a caller passes a non-finite or non-positive step.
const FALLBACK_FRAME_S: f32 = 1.0 / 30.0;

/// A standard clip (see the module).
#[derive(Debug, Clone, PartialEq)]
pub struct StandardClip {
    id: String,
    frame_s: f32,
    frames: Vec<StandardPose>,
    planted_speed: Option<f32>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipRecord {
    format: String,
    id: String,
    frame_s: f32,
    planted_speed_hip_heights_per_s: Option<f32>,
    bones: Vec<String>,
    frames: Vec<FrameRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FrameRecord {
    rotations: Vec<[f32; 4]>,
    hips_travel: [f32; 3],
}

fn invalid(cause: ClipCause) -> RigError {
    RigError::InvalidClip { cause }
}

impl StandardClip {
    /// `clip` as a standard clip named `id`, sampled every `frame_s` seconds through `profile`,
    /// the profile of the clip's own node tree ([`RigClip::rig`]).
    pub fn import(id: &str, clip: &RigClip, profile: &RigProfile, frame_s: f32) -> Self {
        let frame_s = if frame_s.is_finite() && frame_s > 0.0 {
            frame_s.max(1e-3)
        } else {
            FALLBACK_FRAME_S
        };
        let duration_s = clip.duration_s();
        let count = if duration_s.is_finite()
            && (0.0..=crate::rig::MAX_CLIP_DURATION_S).contains(&duration_s)
        {
            let steps = (duration_s / frame_s).round();
            if steps.is_finite() && steps >= 0.0 {
                let bounded = steps.min((MAX_STANDARD_CLIP_FRAMES - 1) as f32) as usize;
                bounded + 1
            } else {
                1
            }
        } else {
            1
        };
        let rig = clip.rig();
        let mut locals = Vec::new();
        let mut worlds = Vec::new();
        let mut frames = Vec::with_capacity(count);
        let mut contacts = Vec::with_capacity(count);
        for frame in 0..count {
            clip.locals_at(frame as f32 * frame_s, &mut locals);
            frames.push(profile.standard_pose(rig, &locals));
            rig.world_matrices(&locals, &mut worlds);
            contacts.push(foot_contacts(profile, &worlds));
        }
        let planted_speed = planted_speed(&contacts, frame_s, profile.hip_height_m());
        Self {
            id: id.to_owned(),
            frame_s,
            frames,
            planted_speed,
        }
    }

    /// The clip with its planted speed measured again on `rig` (profiled by `profile`) posed
    /// with each frame, as [`StandardClip::import`] measures it: for a clip file whose stored
    /// speed was measured another way.
    pub fn remeasured(mut self, rig: &Rig, profile: &RigProfile) -> Self {
        let (mut locals, mut worlds) = (Vec::new(), Vec::new());
        let contacts: Vec<_> = self
            .frames
            .iter()
            .map(|pose| {
                profile.pose_locals(rig, pose, &mut locals);
                rig.world_matrices(&locals, &mut worlds);
                foot_contacts(profile, &worlds)
            })
            .collect();
        self.planted_speed = planted_speed(&contacts, self.frame_s, profile.hip_height_m());
        self
    }

    /// A clip named `id` of `poses`, one every `frame_s` seconds, with the ground speed its
    /// planted foot needs in hip heights a second (`None` for a clip that does not walk).
    /// Refused as [`ClipCause::Empty`], as a file is: no poses or more than a clip holds, a
    /// frame time that is not positive, or a planted speed that is not finite.
    pub fn from_poses(
        id: &str,
        frame_s: f32,
        poses: Vec<StandardPose>,
        planted_speed_hip_heights_per_s: Option<f32>,
    ) -> Result<Self, RigError> {
        if poses.is_empty()
            || poses.len() > MAX_STANDARD_CLIP_FRAMES
            || !frame_s.is_finite()
            || frame_s <= 0.0
            || planted_speed_hip_heights_per_s.is_some_and(|speed| !speed.is_finite())
        {
            return Err(invalid(ClipCause::Empty));
        }
        Ok(Self {
            id: id.to_owned(),
            frame_s,
            frames: poses,
            planted_speed: planted_speed_hip_heights_per_s,
        })
    }

    /// The clip with each pose replaced by `change(frame, pose)` and its planted speed by
    /// `planted_speed`: the same id, frame time and length, so it stays a valid clip.
    pub(crate) fn remade(
        &self,
        planted_speed: Option<f32>,
        mut change: impl FnMut(usize, &StandardPose) -> StandardPose,
    ) -> Self {
        Self {
            id: self.id.clone(),
            frame_s: self.frame_s,
            frames: self
                .frames
                .iter()
                .enumerate()
                .map(|(frame, pose)| change(frame, pose))
                .collect(),
            planted_speed: planted_speed.filter(|speed| speed.is_finite()),
        }
    }

    /// The clip in file `json`.
    pub fn from_json(json: &[u8]) -> Result<Self, RigError> {
        let record: ClipRecord = serde_json::from_slice(json).map_err(|error| {
            invalid(ClipCause::UnreadableJson {
                line: error.line(),
                column: error.column(),
            })
        })?;
        if record.format != CLIP_FORMAT {
            return Err(invalid(ClipCause::UnknownFormat));
        }
        if record.frames.is_empty()
            || record.frames.len() > MAX_STANDARD_CLIP_FRAMES
            || !record.frame_s.is_finite()
            || record.frame_s <= 0.0
            || record
                .planted_speed_hip_heights_per_s
                .is_some_and(|speed| !speed.is_finite())
        {
            return Err(invalid(ClipCause::Empty));
        }
        let bones = record
            .bones
            .iter()
            .map(|key| {
                StandardBone::from_key(key).ok_or_else(|| {
                    invalid(ClipCause::UnknownBone {
                        bone: key.to_owned(),
                    })
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let frames = record
            .frames
            .iter()
            .map(|frame| {
                if frame.rotations.len() != bones.len() {
                    return Err(invalid(ClipCause::FrameWidth));
                }
                let mut pose = StandardPose::REST;
                for (bone, rotation) in bones.iter().zip(&frame.rotations) {
                    pose.set_rotation(*bone, Quat::from_array(*rotation));
                }
                pose.set_hips_travel(Vec3::from_array(frame.hips_travel));
                Ok(pose)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            id: record.id,
            frame_s: record.frame_s,
            frames,
            planted_speed: record.planted_speed_hip_heights_per_s,
        })
    }

    /// The clip as its file's JSON.
    pub fn to_json(&self) -> String {
        let record = ClipRecord {
            format: CLIP_FORMAT.to_owned(),
            id: self.id.clone(),
            frame_s: self.frame_s,
            planted_speed_hip_heights_per_s: self.planted_speed,
            bones: StandardBone::ALL
                .iter()
                .map(|bone| bone.key().to_owned())
                .collect(),
            frames: self
                .frames
                .iter()
                .map(|pose| FrameRecord {
                    rotations: StandardBone::ALL
                        .iter()
                        .map(|bone| pose.rotation(*bone).to_array())
                        .collect(),
                    hips_travel: pose.hips_travel().to_array(),
                })
                .collect(),
        };
        // A record of strings and finite floats always serialises.
        serde_json::to_string(&record).unwrap_or_default()
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn frame_s(&self) -> f32 {
        self.frame_s
    }

    /// Its poses, `frame_s` apart, first to last.
    pub fn poses(&self) -> &[StandardPose] {
        &self.frames
    }

    /// From its first frame to its last.
    pub fn duration_s(&self) -> f32 {
        self.frame_s * self.frames.len().saturating_sub(1) as f32
    }

    /// How fast the planted foot slides back in a clip played in place, in hip heights a
    /// second: the ground speed a figure must move at for its feet not to skate. `None` for a
    /// clip that does not walk.
    pub fn planted_speed_hip_heights_per_s(&self) -> Option<f32> {
        self.planted_speed
    }

    /// The pose at `time_s`: wrapped round the clip when `looping` (its last frame is its
    /// first), else held at either end.
    pub fn sample(&self, time_s: f32, looping: bool) -> StandardPose {
        let duration_s = self.duration_s();
        let last = self.frames.len().saturating_sub(1);
        if self.frames.is_empty() {
            return StandardPose::REST;
        }
        let time_s = if looping && duration_s > 0.0 {
            time_s.rem_euclid(duration_s)
        } else {
            time_s.clamp(0.0, duration_s)
        };
        let position = time_s / self.frame_s;
        let before = (position.floor() as usize).min(last);
        let after = (before + 1).min(last);
        if before == after {
            return self.frames[before].clone();
        }
        self.frames[before].blend(&self.frames[after], position - before as f32)
    }
}

/// Each foot's lowest point (ankle or toes), left then right, in `worlds`.
fn foot_contacts(profile: &RigProfile, worlds: &[Mat4]) -> [Option<Vec3>; 2] {
    let lowest = |bones: [StandardBone; 2]| {
        bones
            .into_iter()
            .filter_map(|bone| profile.node(bone))
            .map(|node| worlds[node].translation())
            .min_by(|a, b| a.y.total_cmp(&b.y))
    };
    [
        lowest([StandardBone::LeftFoot, StandardBone::LeftToes]),
        lowest([StandardBone::RightFoot, StandardBone::RightToes]),
    ]
}

/// How fast a planted foot slides back over `contacts` (one per frame, `frame_s` apart, of a
/// figure whose hips stand `hip_height_m` high), in hip heights a second: its mean backward
/// speed over the frames it is planted, that is low (within a small lift of its lowest point in
/// the clip) and not moving forward. A swinging foot, even the lower one in a run's flight, is
/// left out. `None` when the clip is not locomotion: the lower foot, taken frame by frame, does
/// not travel back on the whole (a strike or a dodge whose feet only shuffle).
fn planted_speed(contacts: &[[Option<Vec3>; 2]], frame_s: f32, hip_height_m: f32) -> Option<f32> {
    let net_m_s = lower_foot_travel(contacts, frame_s)?;
    let net_share = net_m_s / hip_height_m.max(1e-3);
    if net_share.is_nan() || net_share < LEAST_PLANTED_SPEED {
        return None;
    }
    let lift_m = PLANTED_LIFT_SHARE * hip_height_m;
    let (mut sum, mut count) = (0.0_f32, 0_usize);
    for side in 0..2 {
        let lowest = contacts
            .iter()
            .filter_map(|contact| contact[side])
            .map(|at| at.y)
            .fold(f32::INFINITY, f32::min);
        for pair in contacts.windows(2) {
            let (Some(now), Some(next)) = (pair[0][side], pair[1][side]) else {
                continue;
            };
            let backward_m_s = (now.z - next.z) / frame_s;
            if now.y - lowest <= lift_m && next.y - lowest <= lift_m && backward_m_s >= 0.0 {
                sum += backward_m_s;
                count += 1;
            }
        }
    }
    (count > 0)
        .then(|| sum / count as f32 / hip_height_m.max(1e-3))
        .filter(|speed| speed.is_finite() && *speed >= LEAST_PLANTED_SPEED)
}

/// The lower foot's mean backward speed over `contacts`, frame by frame, in metres a second:
/// how far a clip played in place carries its feet back on the whole. `None` with fewer than two
/// frames.
fn lower_foot_travel(contacts: &[[Option<Vec3>; 2]], frame_s: f32) -> Option<f32> {
    let (sum, count) = contacts
        .windows(2)
        .filter_map(|pair| {
            let lower = match pair[0] {
                [Some(left), Some(right)] => usize::from(right.y < left.y),
                [Some(_), None] => 0,
                [None, Some(_)] => 1,
                [None, None] => return None,
            };
            let (now, next) = (pair[0][lower]?, pair[1][lower]?);
            Some((now.z - next.z) / frame_s)
        })
        .fold((0.0_f32, 0_usize), |(sum, count), speed| {
            (sum + speed, count + 1)
        });
    (count > 0).then(|| sum / count as f32)
}
