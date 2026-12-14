//! Reads a BVH motion file (Biovision hierarchy, the text format motion models write) as a
//! [`RigClip`]: its joint tree as the clip's [`Rig`], and for every frame one rotation per
//! joint, and one translation per joint that has position channels.
//!
//! The format: `HIERARCHY`, then a `ROOT` joint whose block holds `OFFSET x y z` (its place in
//! its parent's frame), `CHANNELS n` and `n` channel names, nested `JOINT` blocks and `End
//! Site` blocks (a tip's offset; skipped, it is not a node); then `MOTION`, `Frames: n`,
//! `Frame Time: s` and `n` rows of one number per channel, joints in the hierarchy's order.
//! Words are split on white space, so the layout of lines does not matter. A joint's rotation
//! is its rotation channels' turns, in degrees, multiplied in the order the joint lists them
//! (`Zrotation Xrotation Yrotation` is Z × X × Y: it turns about Y first). Its translation is
//! its offset plus its position channels, on any joint.
//!
//! A BVH names no unit and holds no rest rotations: every joint rests unturned at its offset,
//! and one source's zero pose is a T-pose where another's is no figure at all. The convention
//! gives both (`unit_m` and `rest`, see `convention.rs`), so the clip's rig rests in metres in
//! the source's reference pose, as a GLB's does, and the retarget reads it the same way. `rest`
//! places the reference pose only: through the motion every joint stands at its own offset,
//! so the frames are the file's own skeleton wherever the reference pose puts a joint. It
//! does not turn or mirror the motion: a BVH and this crate are both right-handed.
use crate::convention::Convention;
use crate::error::{BvhCause, RigError};
use crate::math::{Quat, Transform, Vec3};
use crate::rig::{MAX_CLIP_DURATION_S, Rig, RigClip};

/// Hard ceiling on joints in one hierarchy.
const MAX_BVH_JOINTS: usize = 512;
/// The most channels the format gives a joint: a position and a rotation on each axis.
const MAX_JOINT_CHANNELS: usize = 6;

/// One word of the text and the line it stands on, counted from 1.
type Word<'a> = (usize, &'a str);

#[derive(Debug, Clone, Copy)]
enum Axis {
    X,
    Y,
    Z,
}

#[derive(Debug, Clone, Copy)]
enum Channel {
    Position(Axis),
    Rotation(Axis),
}

struct Joint {
    name: String,
    parent: Option<usize>,
    offset: Vec3,
    channels: Vec<Channel>,
}

/// A joint's frames as they are read: its rotations, and its translations when it has
/// position channels.
struct JointFrames {
    rotations: Vec<Quat>,
    translations: Vec<Vec3>,
}

fn invalid(cause: BvhCause) -> RigError {
    RigError::InvalidBvh { cause }
}

impl Axis {
    fn unit(self) -> Vec3 {
        match self {
            Self::X => Vec3::new(1.0, 0.0, 0.0),
            Self::Y => Vec3::new(0.0, 1.0, 0.0),
            Self::Z => Vec3::new(0.0, 0.0, 1.0),
        }
    }
}

impl Channel {
    /// The channel named `word` (`Xposition` to `Zrotation`, in any letter case).
    fn from_word(word: &str) -> Option<Self> {
        let axis = match word.get(..1)? {
            "X" | "x" => Axis::X,
            "Y" | "y" => Axis::Y,
            "Z" | "z" => Axis::Z,
            _ => return None,
        };
        let kind = word.get(1..)?;
        if kind.eq_ignore_ascii_case("position") {
            Some(Self::Position(axis))
        } else if kind.eq_ignore_ascii_case("rotation") {
            Some(Self::Rotation(axis))
        } else {
            None
        }
    }
}

fn next_word<'a>(words: &mut impl Iterator<Item = Word<'a>>) -> Result<Word<'a>, RigError> {
    words.next().ok_or_else(|| invalid(BvhCause::Truncated))
}

/// Reads the next word, which must be `keyword` (in any letter case).
fn expect<'a>(words: &mut impl Iterator<Item = Word<'a>>, keyword: &str) -> Result<(), RigError> {
    let (line, word) = next_word(words)?;
    if word.eq_ignore_ascii_case(keyword) {
        Ok(())
    } else {
        Err(invalid(BvhCause::UnexpectedWord { line }))
    }
}

fn number<'a>(words: &mut impl Iterator<Item = Word<'a>>) -> Result<f32, RigError> {
    let (line, word) = next_word(words)?;
    word.parse::<f32>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or_else(|| invalid(BvhCause::InvalidNumber { line }))
}

fn count<'a>(words: &mut impl Iterator<Item = Word<'a>>) -> Result<(usize, usize), RigError> {
    let (line, word) = next_word(words)?;
    let count = word
        .parse::<usize>()
        .map_err(|_| invalid(BvhCause::InvalidNumber { line }))?;
    Ok((line, count))
}

fn vector<'a>(words: &mut impl Iterator<Item = Word<'a>>) -> Result<Vec3, RigError> {
    Ok(Vec3::new(number(words)?, number(words)?, number(words)?))
}

/// Opens a joint's block: reads its name and `{`, and adds it under the innermost open joint.
fn open_joint<'a>(
    words: &mut impl Iterator<Item = Word<'a>>,
    joints: &mut Vec<Joint>,
    open: &mut Vec<usize>,
) -> Result<(), RigError> {
    if joints.len() >= MAX_BVH_JOINTS {
        return Err(invalid(BvhCause::TooManyJoints));
    }
    let (line, name) = next_word(words)?;
    if name == "{" || name == "}" {
        return Err(invalid(BvhCause::UnexpectedWord { line }));
    }
    expect(words, "{")?;
    let parent = open.last().copied();
    open.push(joints.len());
    joints.push(Joint {
        name: name.to_owned(),
        parent,
        offset: Vec3::ZERO,
        channels: Vec::new(),
    });
    Ok(())
}

fn channels<'a>(words: &mut impl Iterator<Item = Word<'a>>) -> Result<Vec<Channel>, RigError> {
    let (line, count) = count(words)?;
    if count > MAX_JOINT_CHANNELS {
        return Err(invalid(BvhCause::UnsupportedChannel { line }));
    }
    (0..count)
        .map(|_| {
            let (line, word) = next_word(words)?;
            Channel::from_word(word).ok_or_else(|| invalid(BvhCause::UnsupportedChannel { line }))
        })
        .collect()
}

/// The joints of the `HIERARCHY` part, each after its parent, read up to and with `MOTION`.
fn hierarchy<'a>(words: &mut impl Iterator<Item = Word<'a>>) -> Result<Vec<Joint>, RigError> {
    let is_keyword = |word: Option<Word<'a>>, keyword: &str| {
        word.is_some_and(|(_, word)| word.eq_ignore_ascii_case(keyword))
    };
    if !is_keyword(words.next(), "HIERARCHY") || !is_keyword(words.next(), "ROOT") {
        return Err(invalid(BvhCause::NotBvh));
    }
    let mut joints = Vec::new();
    // The joints whose blocks are open, outermost first.
    let mut open = Vec::new();
    open_joint(words, &mut joints, &mut open)?;
    loop {
        let (line, word) = next_word(words)?;
        let inside = open.last().copied();
        match (word.to_ascii_uppercase().as_str(), inside) {
            ("OFFSET", Some(joint)) => joints[joint].offset = vector(words)?,
            ("CHANNELS", Some(joint)) => joints[joint].channels = channels(words)?,
            ("JOINT", Some(_)) | ("ROOT", None) => open_joint(words, &mut joints, &mut open)?,
            ("END", Some(_)) => {
                expect(words, "Site")?;
                expect(words, "{")?;
                expect(words, "OFFSET")?;
                vector(words)?;
                expect(words, "}")?;
            }
            ("}", Some(_)) => {
                open.pop();
            }
            ("MOTION", None) => return Ok(joints),
            _ => return Err(invalid(BvhCause::UnexpectedWord { line })),
        }
    }
}

/// The `MOTION` part after its keyword: the frame time in seconds and every joint's frames.
fn motion<'a>(
    words: &mut impl Iterator<Item = Word<'a>>,
    joints: &[Joint],
) -> Result<(f32, Vec<JointFrames>), RigError> {
    expect(words, "Frames:")?;
    let (_, frame_count) = count(words)?;
    expect(words, "Frame")?;
    expect(words, "Time:")?;
    let frame_s = number(words)?;
    let duration_s = frame_count.saturating_sub(1) as f32 * frame_s;
    if frame_count == 0 || frame_s <= 0.0 || !(0.0..=MAX_CLIP_DURATION_S).contains(&duration_s) {
        return Err(invalid(BvhCause::InvalidTiming));
    }
    let mut frames: Vec<JointFrames> = joints
        .iter()
        .map(|_| JointFrames {
            rotations: Vec::new(),
            translations: Vec::new(),
        })
        .collect();
    for _ in 0..frame_count {
        for (joint, frames) in joints.iter().zip(&mut frames) {
            let mut rotation = Quat::IDENTITY;
            let mut translation = joint.offset;
            let (mut is_moved, mut is_turned) = (false, false);
            for channel in &joint.channels {
                let value = number(words)?;
                match channel {
                    Channel::Position(axis) => {
                        translation = translation + axis.unit() * value;
                        is_moved = true;
                    }
                    Channel::Rotation(axis) => {
                        let turn = Quat::from_axis_angle(axis.unit(), value.to_radians());
                        rotation = rotation * turn;
                        is_turned = true;
                    }
                }
            }
            if is_turned {
                frames.rotations.push(rotation.normalized());
            }
            if is_moved {
                frames.translations.push(translation);
            }
        }
    }
    if let Some((line, _)) = words.next() {
        return Err(invalid(BvhCause::TrailingNumbers { line }));
    }
    Ok((frame_s, frames))
}

impl RigClip {
    /// The motion of BVH `text` over that file's joint tree, its lengths scaled to metres and
    /// its rig resting in the reference pose `convention` gives (see the module). Sample it
    /// every [`RigClip::frame_s`] to read the file's own frames.
    pub fn from_bvh(text: &str, convention: &Convention) -> Result<Self, RigError> {
        let mut words = text
            .lines()
            .enumerate()
            .flat_map(|(index, line)| line.split_whitespace().map(move |word| (index + 1, word)));
        let joints = hierarchy(&mut words)?;
        let (frame_s, frames) = motion(&mut words, &joints)?;
        let unit_m = convention.unit_m();
        let rest = joints
            .iter()
            .map(|joint| {
                let place = convention.rest_place(&joint.name).unwrap_or_default();
                Transform {
                    translation: place.translation.unwrap_or(joint.offset * unit_m),
                    rotation: place.rotation.unwrap_or(Quat::IDENTITY),
                    scale: Vec3::ONE,
                }
            })
            .collect();
        let rig = Rig {
            names: joints.iter().map(|joint| joint.name.clone()).collect(),
            parents: joints.iter().map(|joint| joint.parent).collect(),
            rest,
            order: (0..joints.len()).collect(),
        };
        let (mut rotations, mut translations) = (Vec::new(), Vec::new());
        for (node, (joint, frames)) in joints.iter().zip(frames).enumerate() {
            rotations.push((node, frames.rotations));
            let mut moved: Vec<Vec3> = frames.translations.iter().map(|at| *at * unit_m).collect();
            // `rest` moves the reference pose only: a joint it rests away from its offset
            // still stands at its offset through the motion (one key, held at either end).
            let rests_elsewhere = convention
                .rest_place(&joint.name)
                .is_some_and(|place| place.translation.is_some());
            if moved.is_empty() && rests_elsewhere {
                moved.push(joint.offset * unit_m);
            }
            translations.push((node, moved));
        }
        Ok(Self::from_frames(rig, frame_s, rotations, translations))
    }
}
