use df_rig::WeaponClass;
use serde::{Deserialize, Serialize};

use super::moves::{MotionKind, MotionMove, SpellDirection, SpellEffort, SpellHands, SpellShape};
use crate::error::{AnimError, MotionDatabaseCause};

/// The `format` every motion database index names.
pub const MOTION_DATABASE_FORMAT: &str = "df-anim motion database 2";

/// Where a clip came from. The licence note travels with the clip: who may be shown it and
/// what it may be used for is the source's to say.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionSource {
    /// The motion model (or capture) that made it.
    pub model: String,
    /// What the model was asked for.
    pub prompt: String,
    pub seed: u64,
    /// The terms its output is used under.
    pub licence: String,
}

/// The gait cycle a locomotion clip was cut to (`df_rig::GaitCycleFit`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionCycleCut {
    /// The source frames the cycle runs from and to.
    pub first_frame: usize,
    pub last_frame: usize,
    /// The way the source travelled, turned to +Z, in degrees.
    pub heading_deg: f32,
    /// The source's turn across the cycle, taken out, in degrees.
    pub turn_deg: f32,
    /// How far apart the source was over the stretch the loop is closed across, pose by
    /// pose, a frame on average (`df_rig::GaitCycleFit::pose_gap`): 0 where the source
    /// repeats itself exactly; a machine travels by a cycle of at most 0.5.
    pub pose_gap: f32,
}

/// The stretch of a dance that loops ([`loop_cut`](super::loop_cut)): its clip is filed whole,
/// and [`MotionFit::Loop`](super::MotionFit::Loop) plays these frames round.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionLoopCut {
    /// The frames of the clip the loop runs from and to.
    pub first_frame: usize,
    pub last_frame: usize,
    /// How far apart the poses the loop closes on are: the mean turn between their bones, in
    /// radians, and twice the difference of their hips' heights in hip heights, there and
    /// three frames on.
    pub pose_gap: f32,
}

/// What the build did to a source clip before it was filed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionImportFit {
    /// How far the trunk was tipped forward at the hips to stand it upright, in degrees (0:
    /// not at all).
    pub trunk_pitch_deg: f32,
    /// The gait cycle cut; null for a clip filed whole.
    pub cycle: Option<MotionCycleCut>,
    /// The stretch that loops, for a dance; null for any other clip.
    #[serde(rename = "loop")]
    pub loop_cut: Option<MotionLoopCut>,
}

/// One entry of the index.
#[derive(Debug, Clone, PartialEq)]
pub struct MotionRecord {
    pub id: String,
    /// The clip file, as the caller's loader names it.
    pub file: String,
    /// The weapon class it is for; `None` for any weapon.
    pub weapon_class: Option<WeaponClass>,
    pub motion: MotionMove,
    /// Which take of the move it is: 0 the best, then each other take in the build's order.
    /// The takes of one weapon class and move are numbered from 0 with none left out.
    pub variant: usize,
    /// When its blow lands or its spell leaves, in seconds of the clip.
    pub release_s: Option<f32>,
    pub fit: MotionImportFit,
    /// What casting it looks like: held by every spell and by nothing else.
    pub spell: Option<SpellShape>,
    pub source: MotionSource,
}

impl MotionRecord {
    pub fn kind(&self) -> MotionKind {
        self.motion.kind()
    }
}

/// A motion database's index: what it holds, without the clips.
#[derive(Debug, Clone, PartialEq)]
pub struct MotionIndex {
    pub clips: Vec<MotionRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IndexFile {
    format: String,
    clips: Vec<RecordFile>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordFile {
    id: String,
    file: String,
    kind: String,
    weapon_class: Option<String>,
    #[serde(rename = "move")]
    motion: String,
    variant: usize,
    release_s: Option<f32>,
    fit: MotionImportFit,
    spell: Option<SpellFile>,
    source: MotionSource,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SpellFile {
    hands: String,
    direction: String,
    effort: String,
    needs_free_hand: bool,
}

impl SpellFile {
    /// The shape these keys name; else the first key that names nothing.
    fn shape(&self) -> Result<SpellShape, &str> {
        Ok(SpellShape {
            hands: SpellHands::from_key(&self.hands).ok_or(self.hands.as_str())?,
            direction: SpellDirection::from_key(&self.direction).ok_or(self.direction.as_str())?,
            effort: SpellEffort::from_key(&self.effort).ok_or(self.effort.as_str())?,
            needs_free_hand: self.needs_free_hand,
        })
    }
}

pub(super) fn invalid(causes: Vec<MotionDatabaseCause>) -> AnimError {
    AnimError::InvalidMotionDatabase { causes }
}

impl MotionIndex {
    /// The index in file `json`. Refused with every [`MotionDatabaseCause`] found: JSON of
    /// another shape or another format (alone; an index of an earlier format is refused, not
    /// read), else, entry by entry, an unknown kind, weapon class, move or spell shape key, a
    /// kind that is not the move's, an id listed twice, two entries for one take of a weapon
    /// class and move, a spell without its shape or a shape on a clip that is no spell, and
    /// then a take whose move lacks the take before it.
    pub fn from_json(json: &[u8]) -> Result<Self, AnimError> {
        let file: IndexFile = serde_json::from_slice(json).map_err(|error| {
            invalid(vec![MotionDatabaseCause::UnreadableJson {
                line: error.line(),
                column: error.column(),
            }])
        })?;
        if file.format != MOTION_DATABASE_FORMAT {
            return Err(invalid(vec![MotionDatabaseCause::UnknownFormat]));
        }
        let mut causes = Vec::new();
        let mut clips: Vec<MotionRecord> = Vec::with_capacity(file.clips.len());
        for record in file.clips {
            let id = record.id;
            let kind = MotionKind::from_key(&record.kind);
            if kind.is_none() {
                causes.push(MotionDatabaseCause::UnknownKind {
                    id: id.clone(),
                    key: record.kind.clone(),
                });
            }
            let weapon_class = match &record.weapon_class {
                None => Some(None),
                Some(key) => {
                    let class = WeaponClass::from_key(key);
                    if class.is_none() {
                        causes.push(MotionDatabaseCause::UnknownWeaponClass {
                            id: id.clone(),
                            key: key.clone(),
                        });
                    }
                    class.map(Some)
                }
            };
            let motion = MotionMove::from_key(&record.motion);
            if motion.is_none() {
                causes.push(MotionDatabaseCause::UnknownMove {
                    id: id.clone(),
                    key: record.motion.clone(),
                });
            }
            let spell = match record.spell.as_ref().map(SpellFile::shape) {
                None => Some(None),
                Some(Ok(shape)) => Some(Some(shape)),
                Some(Err(key)) => {
                    causes.push(MotionDatabaseCause::UnknownSpellShape {
                        id: id.clone(),
                        key: key.to_owned(),
                    });
                    None
                }
            };
            if clips.iter().any(|listed| listed.id == id) {
                causes.push(MotionDatabaseCause::DuplicateId { id });
                continue;
            }
            let (Some(kind), Some(weapon_class), Some(motion), Some(spell)) =
                (kind, weapon_class, motion, spell)
            else {
                continue;
            };
            if motion.kind() != kind {
                causes.push(MotionDatabaseCause::KindMismatch { id });
                continue;
            }
            if spell.is_some() != (kind == MotionKind::Spell) {
                causes.push(MotionDatabaseCause::SpellShapeMismatch { id });
                continue;
            }
            if let Some(listed) = clips.iter().find(|listed| {
                listed.weapon_class == weapon_class
                    && listed.motion == motion
                    && listed.variant == record.variant
            }) {
                causes.push(MotionDatabaseCause::DuplicateMotion {
                    id,
                    other: listed.id.clone(),
                });
                continue;
            }
            clips.push(MotionRecord {
                id,
                file: record.file,
                weapon_class,
                motion,
                variant: record.variant,
                release_s: record.release_s,
                fit: record.fit,
                spell,
                source: record.source,
            });
        }
        for record in &clips {
            let before = |listed: &&MotionRecord| {
                listed.weapon_class == record.weapon_class
                    && listed.motion == record.motion
                    && listed.variant + 1 == record.variant
            };
            if record.variant > 0 && !clips.iter().any(|listed| before(&listed)) {
                causes.push(MotionDatabaseCause::MissingVariant {
                    id: record.id.clone(),
                });
            }
        }
        if causes.is_empty() {
            Ok(Self { clips })
        } else {
            Err(invalid(causes))
        }
    }

    /// The index as its file's JSON: one entry after another in the order held, indented,
    /// with a newline at its end.
    pub fn to_json(&self) -> String {
        let file = IndexFile {
            format: MOTION_DATABASE_FORMAT.to_owned(),
            clips: self
                .clips
                .iter()
                .map(|record| RecordFile {
                    id: record.id.clone(),
                    file: record.file.clone(),
                    kind: record.kind().key().to_owned(),
                    weapon_class: record.weapon_class.map(|class| class.key().to_owned()),
                    motion: record.motion.key(),
                    variant: record.variant,
                    release_s: record.release_s,
                    fit: record.fit,
                    spell: record.spell.map(|shape| SpellFile {
                        hands: shape.hands.key().to_owned(),
                        direction: shape.direction.key().to_owned(),
                        effort: shape.effort.key().to_owned(),
                        needs_free_hand: shape.needs_free_hand,
                    }),
                    source: record.source.clone(),
                })
                .collect(),
        };
        // A record of strings, integers and finite floats always serialises.
        let mut json = serde_json::to_string_pretty(&file).unwrap_or_default();
        json.push('\n');
        json
    }
}
