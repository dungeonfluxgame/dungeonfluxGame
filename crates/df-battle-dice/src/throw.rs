//! A throw of the server's dice: launches drawn from the roll's seed, tumbled by a [`DiceTumble`]
//! (the physics port), then each die's numbers relabelled so the face that reads at rest shows
//! the server's value. The physics only decides how a die tumbles, never what it shows.

use crate::playback::{Pose, pose_at};
use crate::solids::Solid;
use crate::wire::{
    DIE_RADIUS_MM, DiceThrowView, DieKind, DieTrackView, QUATERNION_SCALE, TRACK_FRAME_MS,
    TRAY_HALF_LENGTH_MM, TRAY_HALF_WIDTH_MM,
};

/// Most dice in one tray: a fireball's 8d6 doubled by a critical hit would not fit, so a larger
/// roll is split into several throws by the caller.
pub const MAXIMUM_DICE: usize = 12;
/// Most frames of a track: six seconds. A die still moving then is taken as it lies.
pub const MAXIMUM_TRACK_FRAMES: usize = 360;
/// A die resting less flat than this (the cosine of its tilt, about 14 degrees) is cocked: on a
/// wall or another die. A throw with a cocked die is thrown again, as at a table.
pub const MINIMUM_FLATNESS: f32 = 0.97;
/// Most throws made for one roll before a cocked die is shown as it lies.
const MAXIMUM_THROW_ATTEMPTS: u64 = 4;
/// A die rests once it moves less than this from its final place, in millimetres...
const RESTING_MM: f32 = 2.0;
/// ...and its quaternion differs from its final turn by less than this in any component.
const RESTING_TURN: f32 = 0.002;

/// One die's start: where it leaves the hand, how it is turned and how it flies, in the tray's
/// metres (y up from the felt).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Launch {
    pub kind: DieKind,
    pub position_m: [f32; 3],
    /// A unit quaternion `[x, y, z, w]`.
    pub rotation: [f32; 4],
    pub velocity_m_per_s: [f32; 3],
    pub spin_rad_per_s: [f32; 3],
}

/// Each die's poses, one per [`crate::wire::TRACK_FRAME_MS`] from the launch, all the same
/// length, ending when every die rests or at [`MAXIMUM_TRACK_FRAMES`].
#[derive(Debug, Clone, PartialEq)]
pub struct Tumble {
    pub paths: Vec<Vec<Pose>>,
}

/// The physics port: tumbles launched dice in the tray until they rest. The Rapier adapter is
/// [`crate::RapierTumbler`]; [`crate::FakeTumbler`] is its fake for tests.
pub trait DiceTumble: Send + Sync {
    fn tumble(&self, launches: &[Launch]) -> Result<Tumble, TumbleError>;
}

/// Why the physics could not tumble a throw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TumbleError {
    /// The physics refused a die's shape.
    InvalidShape { kind: DieKind, cause: String },
    /// The physics answered with another count of dice or frames than it was asked for.
    InvalidTumble,
}

impl std::fmt::Display for TumbleError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidShape { kind, cause } => {
                write!(
                    formatter,
                    "the physics refused the {} shape: {cause}",
                    kind.key()
                )
            }
            Self::InvalidTumble => formatter.write_str("the physics answered a different throw"),
        }
    }
}

impl std::error::Error for TumbleError {}

/// Why a throw could not be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThrowError {
    /// No dice, or more than [`MAXIMUM_DICE`].
    InvalidCount(usize),
    /// A die was asked to show a number it does not have.
    InvalidValue {
        kind: DieKind,
        value: u32,
    },
    Tumble(TumbleError),
}

impl std::fmt::Display for ThrowError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidCount(count) => {
                write!(
                    formatter,
                    "a throw needs 1 to {MAXIMUM_DICE} dice, not {count}"
                )
            }
            Self::InvalidValue { kind, value } => {
                write!(formatter, "a {} cannot show {value}", kind.key())
            }
            Self::Tumble(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for ThrowError {}

/// One physical die of a throw and the number it must show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DieRoll {
    pub kind: DieKind,
    /// On the percentile die, the tens digit (0 to 9).
    pub value: u8,
}

/// The physical dice that show `value` rolled on a die of `sides`: one die, or for a d100 the
/// percentile die (tens) and a d10 (units; 00 and 0 read 100). `None` for a die there is no
/// solid for (a d2, a d3) or a value it cannot show.
pub fn dice_for(sides: u32, value: u32) -> Option<Vec<DieRoll>> {
    if value == 0 || value > sides {
        return None;
    }
    let die = |kind: DieKind, value: u32| {
        u8::try_from(value)
            .ok()
            .map(|value| DieRoll { kind, value })
    };
    if sides == 100 {
        let units = match value % 10 {
            0 => 10,
            units => units,
        };
        return Some(vec![
            die(DieKind::Percentile, (value / 10) % 10)?,
            die(DieKind::D10, units)?,
        ]);
    }
    let kind = DieKind::ALL
        .into_iter()
        .find(|kind| *kind != DieKind::Percentile && kind.sides() == sides)?;
    Some(vec![die(kind, value)?])
}

/// Throws `dice` from `seed` through `tumbler`: the same seed and dice give the same throw.
pub fn throw_dice(
    tumbler: &dyn DiceTumble,
    seed: u64,
    dice: &[DieRoll],
) -> Result<DiceThrowView, ThrowError> {
    let solids = checked_solids(dice)?;
    let mut attempt = 0;
    loop {
        let thrown = throw_once(tumbler, seed.wrapping_add(attempt), dice, &solids)?;
        attempt += 1;
        let cocked = thrown.dice.iter().zip(&solids).any(|(track, solid)| {
            pose_at(track, f32::MAX)
                .is_some_and(|rest| solid.flatness(rest.rotation) < MINIMUM_FLATNESS)
        });
        if !cocked || attempt == MAXIMUM_THROW_ATTEMPTS {
            return Ok(thrown);
        }
    }
}

/// The solids of `dice`, once the count and every value are checked.
fn checked_solids(dice: &[DieRoll]) -> Result<Vec<&'static Solid>, ThrowError> {
    if dice.is_empty() || dice.len() > MAXIMUM_DICE {
        return Err(ThrowError::InvalidCount(dice.len()));
    }
    let solids: Vec<&'static Solid> = dice.iter().map(|die| Solid::cached(die.kind)).collect();
    for (die, solid) in dice.iter().zip(&solids) {
        let lowest = solid.lowest_label();
        let highest = lowest + u8::try_from(die.kind.sides()).unwrap_or(u8::MAX) - 1;
        if !(lowest..=highest).contains(&die.value) {
            return Err(ThrowError::InvalidValue {
                kind: die.kind,
                value: u32::from(die.value),
            });
        }
    }
    Ok(solids)
}

fn throw_once(
    tumbler: &dyn DiceTumble,
    seed: u64,
    dice: &[DieRoll],
    solids: &[&Solid],
) -> Result<DiceThrowView, ThrowError> {
    let launches = launches(seed, dice);
    let tumble = tumbler.tumble(&launches).map_err(ThrowError::Tumble)?;
    let frame_count = tumble.paths.first().map_or(0, Vec::len);
    if tumble.paths.len() != dice.len()
        || frame_count == 0
        || tumble.paths.iter().any(|path| path.len() != frame_count)
    {
        return Err(ThrowError::Tumble(TumbleError::InvalidTumble));
    }
    let tracks: Vec<DieTrackView> = dice
        .iter()
        .zip(solids)
        .zip(&tumble.paths)
        .map(|((die, solid), path)| track(solid, die.value, path))
        .collect();
    let settle_ms = tracks
        .iter()
        .map(DieTrackView::settle_ms)
        .fold(0.0, f32::max);
    Ok(DiceThrowView {
        dice: tracks,
        settle_ms: settle_ms.round() as u32,
        seed: None,
    })
}

impl DiceThrowView {
    /// A throw of `dice` the page tumbles itself from `seed`: each die's kind and value, no
    /// tracks, and the time the page fits its tumble to ([`SEEDED_SETTLE_MS`] and
    /// [`SEEDED_SETTLE_MS_PER_DIE`]), so the server paces the throw without any physics.
    pub fn seeded(seed: u64, dice: &[DieRoll]) -> Result<Self, ThrowError> {
        checked_solids(dice)?;
        let extra_dice = u32::try_from(dice.len().saturating_sub(1)).unwrap_or(u32::MAX);
        Ok(Self {
            dice: dice
                .iter()
                .map(|die| DieTrackView {
                    kind: die.kind,
                    value: die.value,
                    labels: Vec::new(),
                    frames: Vec::new(),
                })
                .collect(),
            settle_ms: SEEDED_SETTLE_MS + SEEDED_SETTLE_MS_PER_DIE.saturating_mul(extra_dice),
            seed: Some(seed),
        })
    }

    /// This throw with its tracks: a seeded throw ([`Self::needs_tumble`]) tumbled through
    /// `tumbler` from its seed, played back faster or slower so its last die rests at its
    /// [`Self::settle_ms`]; a throw that has its tracks, unchanged.
    pub fn materialize_with(&self, tumbler: &dyn DiceTumble) -> Result<Self, ThrowError> {
        let Some(seed) = self.seed.filter(|_| self.needs_tumble()) else {
            return Ok(self.clone());
        };
        let dice: Vec<DieRoll> = self
            .dice
            .iter()
            .map(|die| DieRoll {
                kind: die.kind,
                value: die.value,
            })
            .collect();
        let tumbled = throw_dice(tumbler, seed, &dice)?;
        if self.settle_ms == 0 || tumbled.settle_ms == 0 {
            return Ok(Self {
                seed: Some(seed),
                ..tumbled
            });
        }
        let pace = tumbled.settle_ms as f32 / self.settle_ms as f32;
        Ok(Self {
            dice: tumbled
                .dice
                .iter()
                .map(|track| retimed(track, pace))
                .collect(),
            settle_ms: self.settle_ms,
            seed: Some(seed),
        })
    }
}

/// How long a seeded throw of one die takes to rest, in milliseconds: about the median Rapier
/// tumble, so most tumbles are played back near their own speed.
pub const SEEDED_SETTLE_MS: u32 = 850;
/// How much longer each further die of a seeded throw makes it, in milliseconds.
pub const SEEDED_SETTLE_MS_PER_DIE: u32 = 50;

/// `track` played `pace` times as fast, still one frame per [`TRACK_FRAME_MS`].
fn retimed(track: &DieTrackView, pace: f32) -> DieTrackView {
    let last = track.frames.len().saturating_sub(1) as f32;
    let count = (last / pace).round() as usize + 1;
    let frames = (0..count)
        .filter_map(|frame| pose_at(track, frame as f32 * TRACK_FRAME_MS * pace))
        .map(|pose| quantized(&pose))
        .collect();
    DieTrackView {
        frames,
        ..track.clone()
    }
}

/// A die's track: its path up to when it rests, its numbers relabelled to read `value` there.
fn track(solid: &Solid, value: u8, path: &[Pose]) -> DieTrackView {
    let rest = path[path.len() - 1];
    let moving = |pose: &Pose| {
        let moved_mm = (0..3)
            .map(|axis| (pose.position_m[axis] - rest.position_m[axis]).abs() * 1000.0)
            .fold(0.0, f32::max);
        let turned = (0..4)
            .map(|axis| (pose.rotation[axis] - rest.rotation[axis]).abs())
            .fold(0.0, f32::max);
        moved_mm > RESTING_MM || turned > RESTING_TURN
    };
    let last_moving = path.iter().rposition(moving).map_or(0, |index| index + 1);
    let frames = path[..=last_moving.min(path.len() - 1)]
        .iter()
        .map(quantized)
        .collect();
    DieTrackView {
        kind: solid.kind,
        value,
        labels: relabelled(solid, rest.rotation, value),
        frames,
    }
}

/// The die's numbers with `value` on the face (corner) that reads at rest turned by `rotation`,
/// opposite faces still adding up to the same number: the reading number and `value` trade
/// places, and so do the numbers opposite them.
pub fn relabelled(solid: &Solid, rotation: [f32; 4], value: u8) -> Vec<u8> {
    let mut labels = solid.labels.clone();
    let reading = solid.reading_index(rotation);
    let shown = labels[reading];
    if shown == value {
        return labels;
    }
    let position = |labels: &[u8], label: u8| labels.iter().position(|each| *each == label);
    let Some(wanted) = position(&labels, value) else {
        return labels;
    };
    labels.swap(reading, wanted);
    if solid.kind == DieKind::D4 || value == solid.opposite_sum() - shown {
        return labels;
    }
    let sum = solid.opposite_sum();
    if let (Some(across_shown), Some(across_wanted)) = (
        position(&labels, sum - value).filter(|face| *face != reading),
        position(&labels, sum - shown).filter(|face| *face != wanted),
    ) {
        labels.swap(across_shown, across_wanted);
    }
    labels
}

fn quantized(pose: &Pose) -> [i16; 7] {
    let millimetres = |metres: f32| (metres * 1000.0).round().clamp(-32767.0, 32767.0) as i16;
    let turn = |component: f32| (component * QUATERNION_SCALE).round() as i16;
    [
        millimetres(pose.position_m[0]),
        millimetres(pose.position_m[1]),
        millimetres(pose.position_m[2]),
        turn(pose.rotation[0]),
        turn(pose.rotation[1]),
        turn(pose.rotation[2]),
        turn(pose.rotation[3]),
    ]
}

/// The launches of a throw of `dice` from `seed`: thrown from the tray's left end in a loose
/// handful, flying right and slightly inward, each turned and spinning its own way.
pub fn launches(seed: u64, dice: &[DieRoll]) -> Vec<Launch> {
    let mut random = SplitMix(seed);
    let half_length_m = TRAY_HALF_LENGTH_MM / 1000.0;
    let half_width_m = TRAY_HALF_WIDTH_MM / 1000.0;
    let radius_m = DIE_RADIUS_MM / 1000.0;
    let count = dice.len() as f32;
    dice.iter()
        .enumerate()
        .map(|(index, die)| {
            // The handful: a column across the tray's width, staggered left and up.
            let across = if count > 1.0 {
                index as f32 / (count - 1.0) - 0.5
            } else {
                0.0
            };
            let z_m = across * (half_width_m * 1.2).min(count * radius_m * 1.6)
                + random.between(-0.15, 0.15);
            let position_m = [
                -half_length_m + radius_m * 1.6 + random.between(0.0, 0.5),
                0.8 + random.between(0.0, 0.4) + (index % 3) as f32 * radius_m * 0.8,
                z_m,
            ];
            let velocity_m_per_s = [
                random.between(4.2, 6.2),
                random.between(-1.0, 1.0),
                -z_m * random.between(0.6, 1.2) + random.between(-0.8, 0.8),
            ];
            let axis = random.direction();
            let speed = random.between(18.0, 32.0);
            Launch {
                kind: die.kind,
                position_m,
                rotation: random.rotation(),
                velocity_m_per_s,
                spin_rad_per_s: [axis[0] * speed, axis[1] * speed, axis[2] * speed],
            }
        })
        .collect()
}

/// SplitMix64: a small, fixed generator, so a seed gives the same throw on every build.
struct SplitMix(u64);

impl SplitMix {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }

    /// A number in `[0, 1)`.
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1_u64 << 24) as f32
    }

    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }

    fn direction(&mut self) -> [f32; 3] {
        let height = self.between(-1.0, 1.0);
        let angle = self.between(0.0, std::f32::consts::TAU);
        let across = (1.0 - height * height).max(0.0).sqrt();
        [across * angle.cos(), height, across * angle.sin()]
    }

    /// A uniformly random turn (Shoemake's method).
    fn rotation(&mut self) -> [f32; 4] {
        let (a, b, c) = (self.unit(), self.unit(), self.unit());
        let tau = std::f32::consts::TAU;
        let (low, high) = ((1.0 - a).sqrt(), a.sqrt());
        [
            low * (tau * b).sin(),
            low * (tau * b).cos(),
            high * (tau * c).sin(),
            high * (tau * c).cos(),
        ]
    }
}
