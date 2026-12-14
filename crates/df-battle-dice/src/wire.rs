//! What the page is sent of a throw: each die's kind and the number it rests on, and either the
//! throw's seed (the page tumbles the dice itself, `DiceThrowView::materialize_with`) or the
//! numbers on its faces after the throw and its path through the tray, frame by frame until it
//! rests. The server decides every value; the physics only decides how a die tumbles.

use serde::{Deserialize, Serialize};

/// The time between two frames of a track, in milliseconds (60 frames a second).
pub const TRACK_FRAME_MS: f32 = 1000.0 / 60.0;
/// A track's quaternion components are sent multiplied by this, as whole numbers.
pub const QUATERNION_SCALE: f32 = 32767.0;
/// Half the tray's inside length (along x) and width (along z), in millimetres of the tray.
pub const TRAY_HALF_LENGTH_MM: f32 = 1800.0;
pub const TRAY_HALF_WIDTH_MM: f32 = 1050.0;
/// The height of the tray's walls above its felt, in millimetres of the tray.
pub const TRAY_WALL_MM: f32 = 1200.0;
/// The distance from a die's middle to its farthest corner, in millimetres of the tray.
pub const DIE_RADIUS_MM: f32 = 330.0;

/// A kind of die. The percentile die is the d10 that reads tens (00 to 90) beside a d10 for d100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DieKind {
    D4,
    D6,
    D8,
    D10,
    D12,
    D20,
    Percentile,
}

impl DieKind {
    pub const ALL: [Self; 7] = [
        Self::D4,
        Self::D6,
        Self::D8,
        Self::D10,
        Self::D12,
        Self::D20,
        Self::Percentile,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::D4 => "d4",
            Self::D6 => "d6",
            Self::D8 => "d8",
            Self::D10 => "d10",
            Self::D12 => "d12",
            Self::D20 => "d20",
            Self::Percentile => "percentile",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }

    /// How many faces it has (a d4 reads one of its 4 corners).
    pub fn sides(self) -> u32 {
        match self {
            Self::D4 => 4,
            Self::D6 => 6,
            Self::D8 => 8,
            Self::D10 | Self::Percentile => 10,
            Self::D12 => 12,
            Self::D20 => 20,
        }
    }
}

/// One die of a throw as the page draws it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DieTrackView {
    pub kind: DieKind,
    /// The number it shows at rest: the server's roll (on the percentile die, the tens digit).
    pub value: u8,
    /// The number on each face (on each corner of a d4) after the throw, in
    /// `df_battle_dice::solids::Solid` order; the one reading at rest is [`Self::value`]. Empty
    /// on a seeded throw until the page tumbles it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<u8>,
    /// Its place and turn each frame, [`TRACK_FRAME_MS`] apart, until it rests: x, y, z in
    /// millimetres of the tray (y up from the felt, the tray's middle at x = z = 0), then the
    /// quaternion x, y, z, w times [`QUATERNION_SCALE`]. It stays at its last frame. Empty on a
    /// seeded throw until the page tumbles it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<[i16; 7]>,
}

/// The dice of one throw, tumbling together in one tray.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiceThrowView {
    pub dice: Vec<DieTrackView>,
    /// Milliseconds from the throw until the last die rests: on a seeded throw, the time the
    /// page fits its own tumble to, so the server's pacing and the page's dice agree.
    pub settle_ms: u32,
    /// The seed the page tumbles the dice from when their tracks are not sent (a seeded throw);
    /// `None` on a throw sent with its tracks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
}

impl DiceThrowView {
    /// Whether the page still has to tumble this throw: it carries a seed and a die has no track.
    pub fn needs_tumble(&self) -> bool {
        self.seed.is_some() && self.dice.iter().any(|die| die.frames.is_empty())
    }
}

impl DieTrackView {
    /// When it rests, in milliseconds from the throw.
    pub fn settle_ms(&self) -> f32 {
        self.frames.len().saturating_sub(1) as f32 * TRACK_FRAME_MS
    }
}
