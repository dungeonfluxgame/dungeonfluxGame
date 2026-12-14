//! The motion database: imported base clips indexed by weapon class and move, fitted for the
//! [`MotionMachine`], and the one front door to all of a figure's motion.
//!
//! # The front door
//!
//! A caller holding a [`MotionDatabase`] asks by typed keys only (a df-rig [`WeaponClass`], a
//! [`MotionMove`], a [`MotionFit`], a [`PaceLevel`](crate::PaceLevel)); a string is only ever
//! a key read from the index file:
//!
//! * [`MotionDatabase::load`] reads and validates the whole index and every clip file, and
//!   reports every problem at once ([`AnimError::InvalidMotionDatabase`]);
//! * a caller that cannot read every clip up front (a page) makes it of the index alone
//!   ([`MotionDatabase::of_index`]), asks which clip files it lacks
//!   ([`MotionDatabase::missing`], [`MotionDatabase::missing_for_machine`],
//!   [`MotionDatabase::missing_for_move`]) and gives each as it arrives
//!   ([`MotionDatabase::insert`]); until then a move is refused as
//!   [`AnimError::MotionNotLoaded`], naming the file, and once every clip is in the database
//!   is the loaded one. Nothing here reads a file or the network;
//! * [`MotionDatabase::answer`] gives everything about one move in one [`MotionAnswer`]: the
//!   shared clip, whether it takes the whole body or the upper body (and through which mask),
//!   when its blow lands or its evasion peaks, how long it is, how far it travels, the guard
//!   it starts from and returns to, what the build did to its source, and where it came from
//!   and under what licence;
//! * a move has one take or several, best first, and the caller chooses: `answer`,
//!   [`MotionDatabase::answers_to`] and [`MotionMachine::play`] take a `variation` the caller
//!   owns (a `u64`: 0 the best take, any other number that take modulo the number of takes),
//!   and the answer says which take it is of how many. Nothing in here is random;
//! * fallbacks are decided in one place: the weapon class's own clip of the move, then the
//!   class's own clip of the weapon move standing for a catalog move
//!   ([`WeaponMove::standing_for`]), then the same two for any weapon, then
//!   [`AnimError::NoMotion`] naming the class and the move;
//! * [`MotionDatabase::weapon_classes`] and [`MotionDatabase::moves`] list what it holds,
//!   [`MotionDatabase::moves_of`] one kind of it (every dance, every taunt) and
//!   [`MotionDatabase::spells`] the spells of a shape ([`SpellQuery`]), and
//!   [`MotionDatabase::answers_to`] pairs an attack with every defence that answers it, each
//!   with the lead that puts the defence's evasion peak on the attack's release;
//! * [`MotionDatabase::machine`] builds a figure's ready [`MotionMachine`] (its guard, its
//!   gaits, its weapon class and hand), and [`MotionMachine::play`] plays a move on it by its
//!   typed key. Every figure shares the database's clips and gait cycles: nothing is copied.
//!
//! ```
//! use df_anim::{
//!     AnimError, BodyProportions, Handedness, MotionDatabase, MotionFit, MotionMachineConfig,
//!     MotionMove, PaceLevel, StrikeDirection, WeaponMove,
//! };
//! use df_rig::WeaponClass;
//!
//! fn swing_and_dodge(database: &MotionDatabase, hip_height_m: f32) -> Result<(), AnimError> {
//!     let blade = Some(WeaponClass::TwoHandedBlade);
//!     let body = BodyProportions::standard(hip_height_m);
//!     let config = MotionMachineConfig::default();
//!     let mut attacker = database.machine(&body, blade, Handedness::Right, config)?;
//!     let mut defender = database.machine(&body, blade, Handedness::Left, config)?;
//!     let cut = MotionMove::Weapon(WeaponMove::Strike(StrikeDirection::Down));
//!     // The caller owns the choice among a move's takes: 0 is the best one.
//!     let variation = 0;
//!     let attack = database.answer(blade, cut, MotionFit::WholeBody, variation)?;
//!     let defences = database.answers_to(&attack, defender.weapon(), variation)?;
//!     let Some(dodge) = defences.first() else {
//!         return Ok(());
//!     };
//!     // Both start in step: whichever comes later waits out the lead.
//!     let (attack_at_s, dodge_at_s) = ((-dodge.lead_s).max(0.0), dodge.lead_s.max(0.0));
//!     let (mut time_s, dt_s) = (0.0, 1.0 / 30.0);
//!     let (mut struck, mut dodged) = (false, false);
//!     while time_s < attack_at_s.max(dodge_at_s) + attack.length_s {
//!         if !struck && time_s >= attack_at_s {
//!             attacker.play(database, cut, variation)?;
//!             struck = true;
//!         }
//!         if !dodged && time_s >= dodge_at_s {
//!             defender.play(database, dodge.answer.motion, variation)?;
//!             dodged = true;
//!         }
//!         let (_strikes, _evades) = (attacker.advance(dt_s), defender.advance(dt_s));
//!         time_s += dt_s;
//!     }
//!     attacker.set_pace(Some(PaceLevel::Walk2));
//!     Ok(())
//! }
//! ```
//!
//! # The file
//!
//! The clips are df-rig standard clips (bone turns and hips travel in hip heights, so any
//! profiled rig plays them). The index (`assets/battle/models/motions.json`,
//! [`MOTION_DATABASE_FORMAT`]) lists one entry a clip:
//!
//! ```json
//! { "format": "df-anim motion database 2", "clips": [ {
//!     "id": "two_handed_blade__strike_down", "file": "motions/<id>.clip.json",
//!     "kind": "attack", "weapon_class": "two_handed_blade", "move": "strike_down",
//!     "variant": 0, "release_s": 1.1,
//!     "fit": { "trunk_pitch_deg": 0.0, "cycle": null, "loop": null },
//!     "spell": null,
//!     "source": { "model": "...", "prompt": "...", "seed": 101, "licence": "..." } } ] }
//! ```
//!
//! An index of an earlier format is refused ([`MotionDatabaseCause::UnknownFormat`]): the
//! build writes the whole index again.
//!
//! `kind` is a [`MotionKind`] key and must be the move's own; `weapon_class` is a df-rig
//! [`WeaponClass`] key, or null for a clip any weapon plays; `move` is a [`MotionMove`] key;
//! `variant` numbers the takes of one weapon class and move from 0, the best (the build
//! names take n over 0 `<id>-v<n>`); `spell` is what casting a spell looks like
//! ([`SpellShape`]: `hands`, `direction`, `effort`, `needs_free_hand`), null for any other
//! clip; `fit.loop` is the stretch of a dance that loops ([`MotionLoopCut`]);
//! `release_s` is when the blow lands (or, on a defence, when its evasion peaks: left out, the
//! peak is read from the clip); `fit` says what the build did to the source
//! ([`MotionImportFit`]); `source` says where the clip came from and under what licence
//! ([`MotionSource`]). `file` is whatever the caller's loader resolves: this crate reads no
//! path.
//!
//! [`MotionDatabase::load`] fits every clip once:
//!
//! * a stance or a looping state is closed into a loop (its last frames eased onto its first
//!   pose);
//! * a dance and a taunt end where and facing as they begin and are free between, and so is
//!   a spell whose hips turn 150 degrees or more, since the turn is the point of it: the
//!   place and the facing they end off by are taken out evenly along the clip, and nothing
//!   else of their turning is touched; a dance also gets its looping form
//!   ([`MotionFit::Loop`]);
//! * any other one-shot move that starts and ends on its feet keeps facing ahead: its hips turn at
//!   most 25 degrees from straight ahead, the rest of the source's turning taken out and its
//!   steps over the ground turned back with it (df-rig's `facing_held`; a generated strike
//!   turns its whole body up to 150 degrees and strikes that way), so a blow is delivered at
//!   what the figure faces and the figure ends facing as it began;
//! * an attack lands straight ahead: up to its release the figure is turned about where it
//!   starts (by no more than 45 degrees, and never so far that its hips face over 25 degrees
//!   off at the release) and its hips carried across what is left, so that its weapon hand at
//!   the release is on the line the figure faced, whichever way the source drifted as it
//!   struck; after the release both are eased out again;
//! * a shield is carried on the left arm: a clip played with a shield (the shield class's
//!   own, and the shield moves for any weapon) whose source blocks with the right arm is
//!   mirrored, and its answer names the arm ([`MotionAnswer::shield_arm`]);
//! * a guard's arms are posed by the rule of its weapon class, whatever the source did with
//!   them (a generated stance carries its weight well and its arms anywhere): the weapon hand
//!   low in front of its hip and the free hand lower, a shield's forearm level across the
//!   front, a bow lowered, a staff or a long haft across the body, each from the hips in
//!   shares of the body's own shoulder width and arm length, with half the clip's own sway
//!   of each hand kept; its legs, hips, spine and head stay the clip's. The two-handed
//!   blade's, the polearm's and the crossbow's stances, and the one for no weapon class,
//!   keep their arms (the crossbow's carried a little ahead of the belly);
//! * a dodge made on the feet gives no ground toward the attacker: what its hips travel
//!   forward of where they start is taken out (a duck ducks where it stands), so a defender
//!   never closes on the blow; [`MotionAnswer::travel`] says where each defence goes;
//! * a one-shot move is eased at each end onto the pose the body rests in there: the guard of
//!   its weapon class where it starts or ends on its feet, the database's lying pose where it
//!   starts or ends on the ground ([`MotionFit::WholeBody`]). A move for any weapon (a dodge,
//!   a flinch, a fall, a taunt, a spell) is eased onto the guard of the weapon class that
//!   plays it, fitted the first time that class asks for it, so every move a figure makes
//!   starts and ends in the one stance it stands and walks in;
//! * a move the machine plays over walking or running legs also gets an overlay form, its
//!   hips' turning made a trunk twist before the same easing ([`MotionFit::Overlay`]);
//! * a walk or run is sampled once into the gait cycle every figure's machine travels by.
//!
//! The clips are right-handed; a left-handed figure's machine plays them mirrored
//! ([`MotionMachine::with_handedness`]).
mod measure;
mod moves;
mod stance;

pub use measure::{loop_cut, spell_release_s, spell_shape};
pub use moves::{
    AttackLine, BlockLine, DanceMove, DefenceKind, Evasion, GaitMove, MotionDirection,
    MotionFamily, MotionKind, MotionMove, SpellDirection, SpellEffort, SpellHands, SpellMove,
    SpellQuery, SpellShape, StrikeDirection, TauntMove, WeaponMove,
};

use std::sync::{Arc, OnceLock};

use df_rig::{
    ArmSide, Quat, RigError, StandardBone, StandardClip, StandardPose, Vec3, WEAPON_CLASS_COUNT,
    WeaponClass,
};
use serde::{Deserialize, Serialize};

use self::measure::{heading_rad, turning};
use crate::body::BodyProportions;
use crate::combat::{BodyRest, CombatCatalog, CombatMove};
use crate::error::{AnimError, MotionDatabaseCause};
use crate::mask::BoneMask;
use crate::rotation::smoothstep;
use crate::state_machine::{ActionBody, MotionAction, MotionMachine, MotionMachineConfig};
use crate::synth::{GaitCycle, Handedness, PaceLevel, mirror};

/// The `format` every motion database index names.
pub const MOTION_DATABASE_FORMAT: &str = "df-anim motion database 2";
/// How far a spell's hips must turn from the way they first face, counted through whole
/// turns, for the turn to be the point of it (a spin, a warding turn), in radians (150
/// degrees): its turning is then left as it is.
const SPIN_TURN_RAD: f32 = 150.0 * std::f32::consts::PI / 180.0;
/// The most an overlay form twists the trunk for the hips' turning, in radians (70 degrees).
const OVERLAY_MOST_TWIST_RAD: f32 = 70.0 * std::f32::consts::PI / 180.0;
/// The most a move on its feet turns the hips from straight ahead, in radians (25 degrees):
/// a blow is delivered at what the figure faces, whichever way its source turned.
const FACING_MOST_TURN_RAD: f32 = 25.0 * std::f32::consts::PI / 180.0;
/// The most an attack is turned as a whole to land its blow straight ahead, in radians (45
/// degrees), the furthest from straight ahead that may leave its hips at the release (25
/// degrees), and the least its weapon hand must reach from where the figure starts for it to
/// be aimed at all, in hip heights.
const AIM_MOST_TURN_RAD: f32 = 45.0 * std::f32::consts::PI / 180.0;
const AIM_MOST_FACING_RAD: f32 = 25.0 * std::f32::consts::PI / 180.0;
const LEAST_AIM_REACH: f32 = 0.1;
/// The most a gait cycle's source may gap over the stretch its loop is closed across
/// ([`MotionCycleCut::pose_gap`]) for a machine to travel by it: a cycle cut from a source
/// that repeats itself worse is left out, and the figure goes faster on the next slower gait
/// instead. The build leaves out a cycle whose closed seam still shows, so every cycle of a
/// built index is far under this.
const CLEAN_CYCLE_GAP: f32 = 0.5;
/// The share of a defence's greatest evasion ([`Evasion::measure`]) at which it has peaked:
/// the body (or the parrying hand) is then where the blow is not.
const EVASION_PEAK_SHARE: f32 = 0.9;
/// The least a defence must evade, in hip heights, to have an evasion peak at all.
const LEAST_EVASION: f32 = 0.02;
/// The least a defence that takes the body away ([`Evasion::Away`], a roll) must carry it, in
/// hip heights: a body that stays where it stood has not left the blow's way, and when such
/// a clip is furthest off is no moment to time a blow by.
const LEAST_EVASION_AWAY: f32 = 0.5;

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

/// The stretch of a dance that loops ([`loop_cut`]): its clip is filed whole, and
/// [`MotionFit::Loop`] plays these frames round.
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

fn invalid(causes: Vec<MotionDatabaseCause>) -> AnimError {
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

/// Which fitted form of a clip to play.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MotionFit {
    /// The clip as imported, kept facing ahead where it starts and ends on its feet, its ends
    /// eased onto the poses the body rests in (the guard of the weapon class that plays it):
    /// for a figure at a stand, where the move takes the whole body.
    WholeBody,
    /// The hips' turning made a trunk twist and their travel taken out, then the same easing:
    /// for a figure that walks or runs, whose legs keep their gait. A move that always takes
    /// the whole body has no such form and plays [`MotionFit::WholeBody`].
    Overlay,
    /// The stretch of a dance that loops ([`MotionImportFit::loop_cut`]), kept where the
    /// figure stands and closed end to start: it plays round until let go
    /// ([`MotionMachine::release_hold`]). A move with no such stretch plays
    /// [`MotionFit::WholeBody`].
    Loop,
}

/// A clip's forms that are eased onto a stance: the whole body's, and the overlay's where
/// the move has one.
type StanceForms = (Arc<StandardClip>, Option<Arc<StandardClip>>);

/// A move for any weapon as a figure with a weapon class plays it: the clip as read
/// ([`read`]) and, by weapon class in df-rig's order, its forms eased onto that class's own
/// guard, fitted when first asked for (`None`: it could not be fitted). What has been
/// fitted so far is no part of what an entry is: two of the same clip are equal.
#[derive(Debug, Clone)]
struct ClassForms {
    source: Arc<StandardClip>,
    fitted: [OnceLock<Option<StanceForms>>; WEAPON_CLASS_COUNT],
}

impl PartialEq for ClassForms {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source
    }
}

/// One clip of a loaded database: its index entry and its fitted forms.
#[derive(Debug, Clone, PartialEq)]
pub struct MotionEntry {
    record: MotionRecord,
    whole_body: Arc<StandardClip>,
    overlay: Option<Arc<StandardClip>>,
    /// For a one-shot move for any weapon that starts or ends on guard: its forms for each
    /// weapon class.
    by_class: Option<ClassForms>,
    /// The stretch of a dance that loops.
    looped: Option<Arc<StandardClip>>,
    /// The gait cycle of a walk or run.
    cycle: Option<Arc<GaitCycle>>,
    /// Where the hips are when furthest from where the move starts, in hip heights.
    travel: Vec3,
    /// When a defence's evasion peaks, in seconds of the clip.
    evasion_peak_s: Option<f32>,
    /// The arm that carries the shield in a clip played with one.
    shield_arm: Option<ArmSide>,
}

impl MotionEntry {
    pub fn record(&self) -> &MotionRecord {
        &self.record
    }

    /// Its clip in form `fit` (see [`MotionFit`]), shared: for a move for any weapon, the
    /// form eased onto the guard for no weapon class ([`MotionDatabase::answer`] gives the
    /// one for the weapon class that asks).
    pub fn clip(&self, fit: MotionFit) -> &Arc<StandardClip> {
        match (fit, &self.overlay, &self.looped) {
            (MotionFit::Overlay, Some(overlay), _) => overlay,
            (MotionFit::Loop, _, Some(looped)) => looped,
            _ => &self.whole_body,
        }
    }

    /// The form of its clip that answers a call for `fit`: that form where it has it, else
    /// the whole body.
    fn fit(&self, fit: MotionFit) -> MotionFit {
        match (fit, &self.overlay, &self.looped) {
            (MotionFit::Overlay, Some(_), _) => MotionFit::Overlay,
            (MotionFit::Loop, _, Some(_)) => MotionFit::Loop,
            _ => MotionFit::WholeBody,
        }
    }
}

/// Everything about one move, as [`MotionDatabase::answer`] gives it: what to play, how it
/// takes the body, its key moments, its size, where it starts and ends, and where it came
/// from. It borrows the database; [`MotionAnswer::action`] is what a machine plays.
#[derive(Debug, Clone, PartialEq)]
pub struct MotionAnswer<'a> {
    /// The move asked for: what the action is named in events.
    pub motion: MotionMove,
    /// The index entry of the clip that answers: its id and file, the weapon class it is for
    /// (`None`: the clip for any weapon answered), the move it is filed under (a weapon move
    /// standing for a catalog move asked for), what the build did to its source
    /// ([`MotionRecord::fit`]) and where it came from and under what licence
    /// ([`MotionRecord::source`]).
    pub record: &'a MotionRecord,
    /// Which take of the move this is, and how many the move has for the weapon class that
    /// answered: the variation asked for, wrapped ([`MotionDatabase::answer`]).
    pub variant: usize,
    pub takes: usize,
    /// The form given: the one asked for, or [`MotionFit::WholeBody`] for a move with no
    /// such form.
    pub fit: MotionFit,
    /// The clip in that form, shared with the database.
    pub clip: &'a Arc<StandardClip>,
    /// How much of the body the move takes by its rules.
    pub body: ActionBody,
    /// The bones the form plays through: the whole body, or the upper body feathered into
    /// the hips for the overlay form.
    pub mask: BoneMask,
    /// Whether it loops until let go: a stance, a gait, a state, and a dance in its
    /// [`MotionFit::Loop`] form (one round is then `length_s` long).
    pub loops: bool,
    /// Whether it holds its last pose until let go (a fall).
    pub holds: bool,
    /// When its blow lands or its spell leaves, in seconds of the clip; `None` for a move
    /// with no such moment, and for a defence (see `evasion_peak_s`).
    pub release_s: Option<f32>,
    /// When a defence has taken the body (a dodge) or carried the parrying hand (a parry) to
    /// where the blow is not, in seconds of the clip: the index's `release_s`, else where the
    /// clip itself first evades within a tenth of the most it does, by the defence's own
    /// measure ([`MotionMove::evasion`]). `None` for any other move.
    pub evasion_peak_s: Option<f32>,
    /// How long the clip is, in seconds.
    pub length_s: f32,
    /// Where the hips are when furthest from where the move starts, in hip heights (x the
    /// figure's left, y up, z its front): the room the move needs.
    pub travel: Vec3,
    /// How the body rests as the move starts and as it ends.
    pub starts: BodyRest,
    pub ends: BodyRest,
    /// The arm that carries the shield, for a clip played with one (the shield class's own,
    /// and the shield moves for any weapon): always the left, where the shield is strapped (a
    /// clip whose source blocked with the right arm is mirrored at load). A left-handed
    /// machine plays everything mirrored, the shield with it: on the right. `None` for a clip
    /// played without a shield.
    pub shield_arm: Option<ArmSide>,
    /// What casting it looks like, for a spell ([`MotionKind::Spell`]); `None` for any other
    /// move.
    pub spell: Option<SpellShape>,
    /// The looping guard the move starts from and returns to, for the weapon class asked
    /// with; `None` for a move that starts and ends on the ground, or a database with no
    /// guard.
    pub guard: Option<&'a Arc<StandardClip>>,
}

impl MotionAnswer<'_> {
    /// How the database files the move ([`MotionMove::kind`]).
    pub fn kind(&self) -> MotionKind {
        self.motion.kind()
    }

    /// The moment a caller times the move by, in seconds of the clip: when its blow lands or
    /// its spell leaves, or when a defence's evasion peaks. `None` for a move with no such
    /// moment.
    pub fn key_moment_s(&self) -> Option<f32> {
        self.release_s.or(self.evasion_peak_s)
    }

    /// Whether the move needs a hand free of the weapon: a spell cast with both hands or the
    /// off hand ([`SpellShape::needs_free_hand`]). Every other move is made with what the
    /// figure holds.
    pub fn needs_free_hand(&self) -> bool {
        self.spell.is_some_and(|shape| shape.needs_free_hand)
    }

    /// The lines of attack the move answers as a defence ([`MotionMove::answers`]); none
    /// for a move that is no defence.
    pub fn answers(&self) -> &'static [AttackLine] {
        self.motion.answers()
    }

    /// The machine action that plays the move, by the rules of the catalog move it plays as
    /// ([`MotionMove::plays_as`]) and named by the move's key: hand it to
    /// [`MotionMachine::act`], or let [`MotionMachine::play`] do both. `None` for a stance
    /// or a gait, which the machine stands and travels by.
    pub fn action(&self) -> Option<MotionAction> {
        let rules = self.motion.plays_as()?;
        let mut action = rules.action(Arc::clone(self.clip), self.record.release_s);
        action.id = self.motion.key();
        Some(if self.fit == MotionFit::Loop {
            action.looping()
        } else {
            action
        })
    }
}

/// A defence that answers an attack ([`MotionDatabase::answers_to`]).
#[derive(Debug, Clone, PartialEq)]
pub struct MotionDefence<'a> {
    pub kind: DefenceKind,
    /// The defence, for the defender's weapon class.
    pub answer: MotionAnswer<'a>,
    /// How long after the attack starts the defence must start for its evasion to peak as
    /// the blow lands, in seconds; negative when the defence must start first.
    pub lead_s: f32,
}

/// The first of `records` that answers `motion` for `weapon` with its best take: the weapon
/// class's own clip of the move, then its own clip of the weapon move standing for a catalog
/// move, then the same two for any weapon. The one place fallbacks are decided.
fn place<'a>(
    records: impl Iterator<Item = &'a MotionRecord> + Clone,
    weapon: Option<WeaponClass>,
    motion: MotionMove,
) -> Option<usize> {
    let stand_in = match motion {
        MotionMove::Combat(combat_move) => {
            WeaponMove::standing_for(combat_move).map(MotionMove::Weapon)
        }
        _ => None,
    };
    let held = |class: Option<WeaponClass>| {
        [Some(motion), stand_in]
            .into_iter()
            .flatten()
            .find_map(|motion| {
                records.clone().position(|record| {
                    record.weapon_class == class && record.motion == motion && record.variant == 0
                })
            })
    };
    weapon
        .and_then(|class| held(Some(class)))
        .or_else(|| held(None))
}

/// The move whose first pose is how a body rests in `rest`.
fn rest_motion(rest: BodyRest) -> MotionMove {
    match rest {
        BodyRest::Guard => MotionMove::Weapon(WeaponMove::Guard),
        BodyRest::FaceDown => MotionMove::Combat(CombatMove::ProneHold),
        BodyRest::FaceUp => MotionMove::Combat(CombatMove::SupineHold),
    }
}

/// `clip` with its last frames eased onto its first pose: a loop.
fn closed(clip: &StandardClip) -> StandardClip {
    clip.eased_to(None, clip.poses().first())
}

/// `clip` with each pose changed by `change`: the same id, frame time and planted speed.
fn remade(
    clip: &StandardClip,
    change: impl FnMut(&StandardPose) -> StandardPose,
) -> Result<StandardClip, RigError> {
    StandardClip::from_poses(
        clip.id(),
        clip.frame_s(),
        clip.poses().iter().map(change).collect(),
        clip.planted_speed_hip_heights_per_s(),
    )
}

/// Whether `record`'s clip is played with a shield on the arm: a clip of the shield class, or
/// a shield move for any weapon.
fn carries_shield(record: &MotionRecord) -> bool {
    record.weapon_class == Some(WeaponClass::Shield)
        || matches!(
            record.motion.plays_as(),
            Some(CombatMove::ShieldBlock | CombatMove::ShieldBash)
        )
}

/// The arm `clip` blocks with: the one whose hand is, over the clip, carried higher over the
/// hips and further ahead of them (the way the hips face).
pub(crate) fn blocking_arm(clip: &StandardClip) -> ArmSide {
    // Hip heights: a body one unit tall at the hips.
    let body = BodyProportions::standard(1.0);
    let mut carried = [0.0_f32; 2];
    for pose in clip.poses() {
        let joints = body.joint_positions(pose);
        let hips = joints[StandardBone::Hips.index()];
        let front = pose
            .rotation(StandardBone::Hips)
            .rotate(Vec3::new(0.0, 0.0, 1.0));
        let ahead = Vec3::new(front.x, 0.0, front.z)
            .normalized()
            .unwrap_or(Vec3::new(0.0, 0.0, 1.0));
        for (side, hand) in [StandardBone::LeftHand, StandardBone::RightHand]
            .into_iter()
            .enumerate()
        {
            let reach = joints[hand.index()] - hips;
            carried[side] += reach.y + reach.dot(ahead);
        }
    }
    if carried[1] > carried[0] {
        ArmSide::Right
    } else {
        ArmSide::Left
    }
}

/// `clip` aimed: its weapon hand (the right: clips are right-handed) at `release_s` is put
/// straight ahead of where the figure started, so the blow lands on the line the figure
/// faced, whichever way its source drifted as it struck. The figure is turned about the
/// vertical through where it starts, by no more than [`AIM_MOST_TURN_RAD`] and in no frame
/// further than leaves its hips within [`AIM_MOST_FACING_RAD`] of straight ahead; what the
/// hand is then still aside, the hips are carried across the ground. Both are eased in up
/// to the release and out after it, so the clip starts and ends as it did.
fn aimed(clip: &StandardClip, release_s: f32) -> Result<StandardClip, RigError> {
    // Hip heights: a body one unit tall at the hips.
    let body = BodyProportions::standard(1.0);
    let start = clip
        .poses()
        .first()
        .map_or(Vec3::ZERO, StandardPose::hips_travel);
    let mark = Vec3::new(start.x, 0.0, start.z);
    let delivered = clip.sample(release_s, false);
    let hand = body.joint_positions(&delivered)[StandardBone::RightHand.index()];
    let reach = Vec3::new(hand.x - mark.x, 0.0, hand.z - mark.z);
    if reach.length() < LEAST_AIM_REACH {
        return Ok(clip.clone());
    }
    // A turn about +Y by an angle takes straight ahead (+Z) toward the figure's left (+X).
    // Whatever turn is wanted, a pose is turned no further than leaves its hips within the
    // limit, and one already past it is only ever turned back.
    let wanted_rad = (-reach.x.atan2(reach.z)).clamp(-AIM_MOST_TURN_RAD, AIM_MOST_TURN_RAD);
    let turned = |pose: &StandardPose, carried: f32| {
        let side = pose
            .rotation(StandardBone::Hips)
            .rotate(Vec3::new(1.0, 0.0, 0.0));
        let faces_rad = (-side.z).atan2(side.x);
        let turn_rad = (wanted_rad * carried).clamp(
            (-AIM_MOST_FACING_RAD - faces_rad).min(0.0),
            (AIM_MOST_FACING_RAD - faces_rad).max(0.0),
        );
        Quat::from_axis_angle(Vec3::UP, turn_rad)
    };
    let aside = turned(&delivered, 1.0).rotate(reach).x;
    let length_s = clip.duration_s();
    let frame_s = clip.frame_s();
    let mut frame = 0_usize;
    remade(clip, |pose| {
        let time_s = frame as f32 * frame_s;
        frame += 1;
        let carried = if time_s <= release_s {
            smoothstep(time_s / release_s.max(1e-3))
        } else {
            smoothstep((length_s - time_s) / (length_s - release_s).max(1e-3))
        };
        let turn = turned(pose, carried);
        let mut aimed = pose.clone();
        aimed.turn(StandardBone::Hips, turn);
        let at = pose.hips_travel();
        let moved = turn.rotate(Vec3::new(at.x - mark.x, 0.0, at.z - mark.z));
        aimed.set_hips_travel(Vec3::new(
            mark.x + moved.x - aside * carried,
            at.y,
            mark.z + moved.z,
        ));
        aimed
    })
}

/// `clip` ending where and facing as it starts, free between: what its hips end away from
/// where they start, and what they end turned over a whole number of turns, is taken out
/// evenly along the clip (a dance stays within its own footprint, a spin stays a spin).
fn settled(clip: &StandardClip) -> Result<StandardClip, RigError> {
    let poses = clip.poses();
    let (Some(first), Some(last)) = (poses.first(), poses.last()) else {
        return Ok(clip.clone());
    };
    let drift = last.hips_travel() - first.hips_travel();
    let over = (turning(clip).1 + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
        - std::f32::consts::PI;
    let last_frame = poses.len().saturating_sub(1).max(1) as f32;
    let mut frame = 0_usize;
    remade(clip, |pose| {
        let share = smoothstep(frame as f32 / last_frame);
        frame += 1;
        let mut settled = pose.clone();
        settled.turn(
            StandardBone::Hips,
            Quat::from_axis_angle(Vec3::UP, -over * share),
        );
        let at = pose.hips_travel();
        settled.set_hips_travel(Vec3::new(
            at.x - drift.x * share,
            at.y,
            at.z - drift.z * share,
        ));
        settled
    })
}

/// The stretch `cut` of `clip` as a loop where the figure stands: begun where the clip
/// starts, what the hips travel and turn from its first frame to its last taken out at a
/// steady rate, and its last frames eased onto its first pose.
fn looped(clip: &StandardClip, cut: MotionLoopCut) -> Result<StandardClip, RigError> {
    let stretch = &clip.poses()[cut.first_frame..=cut.last_frame];
    let stands = clip.poses()[0].hips_travel();
    let (first, last) = (&stretch[0], &stretch[stretch.len() - 1]);
    let (from, drift) = (
        first.hips_travel(),
        last.hips_travel() - first.hips_travel(),
    );
    let over = (heading_rad(last) - heading_rad(first) + std::f32::consts::PI)
        .rem_euclid(std::f32::consts::TAU)
        - std::f32::consts::PI;
    let last_frame = (stretch.len() - 1).max(1) as f32;
    let poses = stretch
        .iter()
        .enumerate()
        .map(|(frame, pose)| {
            let share = frame as f32 / last_frame;
            let mut kept = pose.clone();
            kept.turn(
                StandardBone::Hips,
                Quat::from_axis_angle(Vec3::UP, -over * share),
            );
            let at = pose.hips_travel();
            kept.set_hips_travel(Vec3::new(
                stands.x + at.x - from.x - drift.x * share,
                at.y,
                stands.z + at.z - from.z - drift.z * share,
            ));
            kept
        })
        .collect();
    StandardClip::from_poses(clip.id(), clip.frame_s(), poses, None).map(|clip| closed(&clip))
}

/// `clip` with what its hips travel forward of where they start taken out: a dodge that gives
/// no ground toward the attacker it faces.
fn held_back(clip: &StandardClip) -> Result<StandardClip, RigError> {
    let start_z = clip
        .poses()
        .first()
        .map_or(0.0, |pose| pose.hips_travel().z);
    remade(clip, |pose| {
        let at = pose.hips_travel();
        let mut held = pose.clone();
        held.set_hips_travel(Vec3::new(at.x, at.y, at.z.min(start_z)));
        held
    })
}

/// Where the hips are when furthest from where `clip` starts, in hip heights.
fn travel(clip: &StandardClip) -> Vec3 {
    let Some(start) = clip.poses().first().map(StandardPose::hips_travel) else {
        return Vec3::ZERO;
    };
    clip.poses()
        .iter()
        .map(|pose| pose.hips_travel() - start)
        .max_by(|a, b| a.length().total_cmp(&b.length()))
        .unwrap_or(Vec3::ZERO)
}

/// When a defence that evades by `evasion` has peaked in `clip`: the first frame at which it
/// has evaded ([`Evasion::measure`]) within a tenth of the most it ever does. `None` for a clip
/// that hardly evades so.
fn evasion_peak_s(clip: &StandardClip, evasion: Evasion) -> Option<f32> {
    // Hip heights: a body one unit tall at the hips.
    let body = BodyProportions::standard(1.0);
    let start = clip.poses().first()?;
    let evaded: Vec<f32> = clip
        .poses()
        .iter()
        .map(|pose| evasion.measure(&body, start, pose))
        .collect();
    let most = evaded.iter().copied().fold(0.0, f32::max);
    let least = match evasion {
        Evasion::Away => LEAST_EVASION_AWAY,
        Evasion::Under | Evasion::Aside | Evasion::Back | Evasion::Block => LEAST_EVASION,
    };
    if most < least {
        return None;
    }
    let peak = evaded
        .iter()
        .position(|evaded| *evaded >= EVASION_PEAK_SHARE * most)?;
    Some(peak as f32 * clip.frame_s())
}

/// One record's clip file, as [`MotionDatabase::missing`] names it: what a caller fetches
/// and hands to [`MotionDatabase::insert`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MotionFile<'a> {
    /// The record's id: what [`MotionDatabase::insert`] takes.
    pub id: &'a str,
    /// The clip file, as the index names it.
    pub file: &'a str,
}

/// What became of a clip given to [`MotionDatabase::insert`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MotionArrival {
    /// It is fitted and plays from now.
    Ready,
    /// It is kept until the clips it is eased onto arrive (its class's guard, a lying hold:
    /// [`MotionDatabase::missing_for_move`] names them), and is fitted when they do.
    Waiting,
    /// The database had it already; nothing changed.
    AlreadyIn,
}

/// A clip that has arrived and is not fitted yet.
#[derive(Debug, Clone, PartialEq)]
struct Arrived {
    /// Its record's place in the index.
    place: usize,
    clip: StandardClip,
    cycle: Option<Arc<GaitCycle>>,
}

/// A motion database: the front door to a figure's motion (see the module). It holds its
/// whole index and the clips given to it so far: all of them after [`MotionDatabase::load`],
/// those that have arrived after [`MotionDatabase::of_index`].
#[derive(Debug, Clone, PartialEq)]
pub struct MotionDatabase {
    /// Every record of the index, in its order.
    records: Vec<MotionRecord>,
    /// The fitted entries, in the index's order, and each one's place in the index.
    entries: Vec<MotionEntry>,
    places: Vec<usize>,
    /// By place in the index: the pose a body rests in, of each arrived clip that is one (a
    /// guard, a lying hold): what other clips are eased onto.
    rests: Vec<Option<StandardPose>>,
    /// The clips that have arrived before the rests they are eased onto.
    waiting: Vec<Arrived>,
}

/// Whether `motion` is one a body rests in ([`rest_motion`]).
fn is_rest(motion: MotionMove) -> bool {
    [BodyRest::Guard, BodyRest::FaceDown, BodyRest::FaceUp]
        .into_iter()
        .any(|rest| rest_motion(rest) == motion)
}

/// `record`'s clip file `bytes` read and made ready to fit: no hinge folded the wrong way,
/// a shield on the left arm, a guard's arms posed by rule, a gait's cycle sampled. Every
/// cause it is refused for.
fn read(
    record: &MotionRecord,
    bytes: &[u8],
) -> Result<(StandardClip, Option<Arc<GaitCycle>>), Vec<MotionDatabaseCause>> {
    let id = || record.id.clone();
    let invalid = |source| vec![MotionDatabaseCause::InvalidClip { id: id(), source }];
    // A generated motion may fold a knee or an elbow the wrong way: no clip the database
    // hands out does.
    let clip = StandardClip::from_json(bytes)
        .map_err(invalid)?
        .within_hinges();
    // A shield is carried on the left arm, whichever arm the source blocked with.
    let clip = if carries_shield(record) && blocking_arm(&clip) == ArmSide::Right {
        remade(&clip, mirror).map_err(invalid)?
    } else {
        clip
    };
    // A guard's arms are posed by the rule of its weapon class, whatever the source did
    // with them.
    let clip = if record.motion == rest_motion(BodyRest::Guard) {
        stance::stance_clip(&clip, record.weapon_class).map_err(invalid)?
    } else {
        clip
    };
    let mut causes = Vec::new();
    let mut cycle = None;
    if record.kind() == MotionKind::Locomotion {
        // Phases, shares and speeds in hip heights are the same for a body of any size, so
        // one cycle serves every figure.
        match GaitCycle::of_clip(&clip, 1.0) {
            None => causes.push(MotionDatabaseCause::NoPlantedSpeed { id: id() }),
            Some(sampled) if sampled.left_landing_share().is_none() => {
                causes.push(MotionDatabaseCause::NoStep { id: id() });
            }
            Some(sampled) => cycle = Some(Arc::new(sampled)),
        }
    }
    let inside =
        |release_s: f32| release_s.is_finite() && (0.0..=clip.duration_s()).contains(&release_s);
    if record.release_s.is_some_and(|release_s| !inside(release_s)) {
        causes.push(MotionDatabaseCause::InvalidRelease { id: id() });
    }
    let loops = |cut: MotionLoopCut| {
        cut.first_frame < cut.last_frame && cut.last_frame < clip.poses().len()
    };
    if record.fit.loop_cut.is_some_and(|cut| !loops(cut)) {
        causes.push(MotionDatabaseCause::InvalidLoop { id: id() });
    }
    if causes.is_empty() {
        Ok((clip, cycle))
    } else {
        Err(causes)
    }
}

/// `record`'s `clip` (as [`read`] gives it) in its whole-body form and, where the move has
/// one, its overlay form (see the module), its ends eased onto the poses `rest_pose` gives
/// for where it starts and ends.
fn stance_forms<'a>(
    record: &MotionRecord,
    clip: &StandardClip,
    rest_pose: impl Fn(BodyRest) -> Option<&'a StandardPose>,
) -> Result<(StandardClip, Option<StandardClip>), RigError> {
    Ok(match record.motion.plays_as() {
        None if record.kind() == MotionKind::Locomotion => (clip.clone(), None),
        None => (closed(clip), None),
        Some(rules) => {
            let eased = |clip: &StandardClip| {
                if rules.loops() {
                    return closed(clip);
                }
                clip.eased_to(rest_pose(rules.starts()), rest_pose(rules.ends()))
            };
            let overlay = (rules.body() == ActionBody::UpperBodyWhenMoving)
                .then(|| eased(&clip.overlay_fitted(OVERLAY_MOST_TWIST_RAD)));
            let on_feet = !rules.loops()
                && rules.starts() == BodyRest::Guard
                && rules.ends() == BodyRest::Guard;
            let dodges = record.motion.defence_kind() == Some(DefenceKind::Dodge)
                && rules.body() != ActionBody::OffFeet;
            // An emote's turning is its own, and so is a spun spell's: they end as they
            // began and are free between.
            let emote = matches!(record.kind(), MotionKind::Dance | MotionKind::Taunt);
            let spins = record.kind() == MotionKind::Spell && turning(clip).0 >= SPIN_TURN_RAD;
            let whole_body = if on_feet && (emote || spins) {
                eased(&settled(clip)?)
            } else if on_feet {
                let faced = clip.facing_held(FACING_MOST_TURN_RAD, 0.0);
                let blow_s = record
                    .release_s
                    .filter(|_| record.kind() == MotionKind::Attack);
                if dodges {
                    eased(&held_back(&faced)?)
                } else if let Some(release_s) = blow_s {
                    aimed(&eased(&faced), release_s)?
                } else {
                    eased(&faced)
                }
            } else {
                eased(clip)
            };
            (whole_body, overlay)
        }
    })
}

/// Whether `record` is a move for any weapon that each weapon class plays from and back to
/// its own guard: a one-shot move that starts or ends on its feet.
fn eases_by_class(record: &MotionRecord) -> bool {
    record.weapon_class.is_none()
        && record.motion.plays_as().is_some_and(|rules| {
            !rules.loops() && (rules.starts() == BodyRest::Guard || rules.ends() == BodyRest::Guard)
        })
}

/// `record`'s entry: `clip` (as [`read`] gives it) in each of its fitted forms (see the
/// module), its ends eased onto the poses `rest_pose` gives for where it starts and ends.
fn fitted<'a>(
    record: &MotionRecord,
    clip: &StandardClip,
    cycle: Option<Arc<GaitCycle>>,
    rest_pose: impl Fn(BodyRest) -> Option<&'a StandardPose>,
) -> Result<MotionEntry, MotionDatabaseCause> {
    let unfit = |source| MotionDatabaseCause::InvalidClip {
        id: record.id.clone(),
        source,
    };
    let (whole_body, overlay) = stance_forms(record, clip, rest_pose).map_err(unfit)?;
    let looped = record
        .fit
        .loop_cut
        .map(|cut| looped(clip, cut))
        .transpose()
        .map_err(unfit)?;
    let evasion_peak_s = record.motion.evasion().and_then(|evasion| {
        record
            .release_s
            .or_else(|| evasion_peak_s(&whole_body, evasion))
    });
    Ok(MotionEntry {
        record: record.clone(),
        travel: travel(&whole_body),
        evasion_peak_s,
        shield_arm: carries_shield(record).then_some(ArmSide::Left),
        whole_body: Arc::new(whole_body),
        overlay: overlay.map(Arc::new),
        by_class: eases_by_class(record).then(|| ClassForms {
            source: Arc::new(clip.clone()),
            fitted: Default::default(),
        }),
        looped: looped.map(Arc::new),
        cycle,
    })
}

impl MotionDatabase {
    /// The database of index file `index`, each entry's clip file read by `loader` (given
    /// the entry's `file`; `None` when the caller has no such file) and fitted once (see the
    /// module). The whole file is checked before anything is refused: the error lists every
    /// [`MotionDatabaseCause`] found, in the index's order: what [`MotionIndex::from_json`]
    /// refuses, then, entry by entry, a missing or unreadable clip file, a locomotion clip
    /// with no planted speed or that never steps, and a release time outside its clip.
    ///
    /// It is the database [`MotionDatabase::of_index`] becomes once every clip has been
    /// given to it, in whatever order.
    pub fn load(
        index: &[u8],
        mut loader: impl FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<Self, AnimError> {
        let mut database = Self::of_index(MotionIndex::from_json(index)?);
        let mut causes = Vec::new();
        for place in 0..database.records.len() {
            let record = &database.records[place];
            let Some(bytes) = loader(&record.file) else {
                causes.push(MotionDatabaseCause::MissingFile {
                    id: record.id.clone(),
                    file: record.file.clone(),
                });
                continue;
            };
            if let Err(found) = database.arrive(place, &bytes) {
                causes.extend(found);
            }
        }
        if !causes.is_empty() {
            return Err(invalid(causes));
        }
        // Every clip is in: each is fitted, and the first that cannot be is the error.
        match database.settle().into_iter().next() {
            Some(cause) => Err(invalid(vec![cause])),
            None => Ok(database),
        }
    }

    /// A database of `index` with no clip in it yet: the form for a caller that cannot read
    /// every clip file up front (a page that fetches them). It lists its moves at once
    /// ([`MotionDatabase::moves`], [`MotionDatabase::spells`]); [`MotionDatabase::missing`],
    /// [`MotionDatabase::missing_for_machine`] and [`MotionDatabase::missing_for_move`] name
    /// the clip files to fetch, and [`MotionDatabase::insert`] takes each as it arrives.
    /// Until a move's clip is in, [`MotionDatabase::answer`], [`MotionDatabase::machine`] and
    /// [`MotionMachine::play`] refuse it as [`AnimError::MotionNotLoaded`], naming the file.
    /// Nothing here reads a file or the network: the caller hands over bytes.
    pub fn of_index(index: MotionIndex) -> Self {
        Self {
            rests: vec![None; index.clips.len()],
            records: index.clips,
            entries: Vec::new(),
            places: Vec::new(),
            waiting: Vec::new(),
        }
    }

    /// Gives the database the clip file `clip` of record `id`. It is checked and fitted as
    /// [`MotionDatabase::load`] does it, at once where the clips it is eased onto are in
    /// ([`MotionArrival::Ready`]), and when they arrive otherwise
    /// ([`MotionArrival::Waiting`]); a clip the database has is left as it is
    /// ([`MotionArrival::AlreadyIn`]). Refused as [`AnimError::UnknownMotionRecord`] for an
    /// id the index does not hold, and as [`AnimError::InvalidMotionDatabase`] with every
    /// cause found: this clip's own (it is not kept, and may be given again), and that of
    /// any clip that waited for this one and cannot be fitted (this one is kept).
    pub fn insert(&mut self, id: &str, clip: &[u8]) -> Result<MotionArrival, AnimError> {
        let place = self
            .records
            .iter()
            .position(|record| record.id == id)
            .ok_or_else(|| AnimError::UnknownMotionRecord { id: id.to_owned() })?;
        if self.has_arrived(place) {
            return Ok(MotionArrival::AlreadyIn);
        }
        self.arrive(place, clip).map_err(invalid)?;
        let causes = self.settle();
        if !causes.is_empty() {
            return Err(invalid(causes));
        }
        Ok(if self.places.binary_search(&place).is_ok() {
            MotionArrival::Ready
        } else {
            MotionArrival::Waiting
        })
    }

    /// Whether the clip of the record at `place` has been given (fitted or waiting).
    fn has_arrived(&self, place: usize) -> bool {
        self.places.binary_search(&place).is_ok()
            || self.waiting.iter().any(|arrived| arrived.place == place)
    }

    /// Reads the clip file of the record at `place` and keeps it to be fitted.
    fn arrive(&mut self, place: usize, bytes: &[u8]) -> Result<(), Vec<MotionDatabaseCause>> {
        let record = &self.records[place];
        let (clip, cycle) = read(record, bytes)?;
        if record.variant == 0 && is_rest(record.motion) {
            self.rests[place] = clip.poses().first().cloned();
        }
        self.waiting.push(Arrived { place, clip, cycle });
        Ok(())
    }

    /// The places in the index of the clips the record at `place` is eased onto: where its
    /// move starts and ends, for its own weapon class ([`place`]'s fallbacks).
    fn rests_of(&self, place: usize) -> Vec<usize> {
        let record = &self.records[place];
        let Some(rules) = record.motion.plays_as().filter(|rules| !rules.loops()) else {
            return Vec::new();
        };
        let mut rests = Vec::new();
        for rest in [rules.starts(), rules.ends()] {
            let held = self::place(self.records.iter(), record.weapon_class, rest_motion(rest));
            if let Some(held) = held.filter(|held| !rests.contains(held)) {
                rests.push(held);
            }
        }
        rests
    }

    /// Fits every waiting clip whose rests have arrived, in the index's order. Returns why
    /// each that could not be fitted was refused (it is dropped).
    fn settle(&mut self) -> Vec<MotionDatabaseCause> {
        let mut causes = Vec::new();
        self.waiting.sort_by_key(|arrived| arrived.place);
        let waiting = std::mem::take(&mut self.waiting);
        for arrived in waiting {
            let ready = self
                .rests_of(arrived.place)
                .into_iter()
                .all(|rest| self.rests[rest].is_some());
            if !ready {
                self.waiting.push(arrived);
                continue;
            }
            let record = &self.records[arrived.place];
            let rest_pose = |rest: BodyRest| {
                let held = place(self.records.iter(), record.weapon_class, rest_motion(rest))?;
                self.rests[held].as_ref()
            };
            match fitted(record, &arrived.clip, arrived.cycle, rest_pose) {
                Ok(entry) => {
                    let at = self.places.partition_point(|place| *place < arrived.place);
                    self.entries.insert(at, entry);
                    self.places.insert(at, arrived.place);
                }
                Err(cause) => causes.push(cause),
            }
        }
        causes
    }

    /// `places` of the index as the files to fetch: those whose clips have not arrived,
    /// each once, in the order given.
    fn files(&self, places: impl IntoIterator<Item = usize>) -> Vec<MotionFile<'_>> {
        let mut listed = Vec::new();
        for place in places {
            if !self.has_arrived(place) && !listed.contains(&place) {
                listed.push(place);
            }
        }
        listed
            .into_iter()
            .map(|place| MotionFile {
                id: &self.records[place].id,
                file: &self.records[place].file,
            })
            .collect()
    }

    /// The places in the index of what [`MotionDatabase::machine`] needs for `weapon`: the
    /// guard and each walk and run.
    fn machine_places(&self, weapon: Option<WeaponClass>) -> Vec<usize> {
        let guard = MotionMove::Weapon(WeaponMove::Guard);
        std::iter::once(guard)
            .chain(GaitMove::ALL.into_iter().map(MotionMove::Gait))
            .filter_map(|motion| place(self.records.iter(), weapon, motion))
            .collect()
    }

    /// The clip files a machine for a figure holding `weapon` needs that have not arrived:
    /// its guard and its walks and runs. Empty once [`MotionDatabase::machine`] can be made.
    pub fn missing_for_machine(&self, weapon: Option<WeaponClass>) -> Vec<MotionFile<'_>> {
        self.files(self.machine_places(weapon))
    }

    /// The clip files `motion`'s take `variation` needs, for a figure holding `weapon`, that
    /// have not arrived: its own, and those it is eased onto (the guard of the clip's own
    /// class and, for a move for any weapon, the guard of `weapon`; a lying hold). Empty
    /// once [`MotionDatabase::answer`] answers the move as that figure plays it, and for a
    /// move the index has no clip for.
    pub fn missing_for_move(
        &self,
        weapon: Option<WeaponClass>,
        motion: MotionMove,
        variation: u64,
    ) -> Vec<MotionFile<'_>> {
        let Some((taken, _)) = self.take_place(weapon, motion, variation) else {
            return Vec::new();
        };
        let mut places = self.rests_of(taken);
        if eases_by_class(&self.records[taken]) {
            places.extend(place(
                self.records.iter(),
                weapon,
                rest_motion(BodyRest::Guard),
            ));
        }
        places.push(taken);
        self.files(places)
    }

    /// Every clip file a figure holding `weapon` can play that has not arrived, in the order
    /// to fetch them: what its machine needs ([`MotionDatabase::missing_for_machine`]), the
    /// clips others are eased onto, then every take of every move
    /// [`MotionDatabase::moves`] lists for it, in the index's order. Empty once the class
    /// is whole.
    pub fn missing(&self, weapon: Option<WeaponClass>) -> Vec<MotionFile<'_>> {
        let plays = |candidate: &usize| {
            let record = &self.records[*candidate];
            place(self.records.iter(), weapon, record.motion).is_some_and(|best| {
                let best = &self.records[best];
                best.weapon_class == record.weapon_class && best.motion == record.motion
            })
        };
        let played: Vec<usize> = (0..self.records.len()).filter(plays).collect();
        let rests = played.iter().flat_map(|place| self.rests_of(*place));
        let places: Vec<usize> = self
            .machine_places(weapon)
            .into_iter()
            .chain(rests)
            .chain(played.iter().copied())
            .collect();
        self.files(places)
    }

    /// Every record of the index, in its order: the clips that have arrived and those that
    /// have not.
    pub fn records(&self) -> &[MotionRecord] {
        &self.records
    }

    /// Every entry whose clip is in (all of them after [`MotionDatabase::load`]), in the
    /// index's order.
    pub fn entries(&self) -> &[MotionEntry] {
        &self.entries
    }

    /// The place in the index of the record that answers `motion` for `weapon` (see
    /// [`place`]) with take `variation`, and how many takes the move has there. A variation
    /// past the last take wraps: take `variation` modulo the number of takes, everywhere.
    fn take_place(
        &self,
        weapon: Option<WeaponClass>,
        motion: MotionMove,
        variation: u64,
    ) -> Option<(usize, usize)> {
        let best = &self.records[place(self.records.iter(), weapon, motion)?];
        let of_move = |record: &MotionRecord| {
            record.weapon_class == best.weapon_class && record.motion == best.motion
        };
        let takes = self.records.iter().filter(|record| of_move(record)).count();
        let variant = (variation % takes as u64) as usize;
        let taken = self
            .records
            .iter()
            .position(|record| of_move(record) && record.variant == variant)?;
        Some((taken, takes))
    }

    /// The entry that answers `motion` for `weapon` with take `variation`
    /// ([`MotionDatabase::take_place`]), and how many takes the move has there. Refused as
    /// [`AnimError::NoMotion`] when the index has no clip for the move and as
    /// [`AnimError::MotionNotLoaded`] when its clip is not in yet.
    fn take(
        &self,
        weapon: Option<WeaponClass>,
        motion: MotionMove,
        variation: u64,
    ) -> Result<(&MotionEntry, usize), AnimError> {
        let (taken, takes) = self
            .take_place(weapon, motion, variation)
            .ok_or(AnimError::NoMotion { weapon, motion })?;
        match self.places.binary_search(&taken) {
            Ok(at) => Ok((&self.entries[at], takes)),
            Err(_) => Err(AnimError::MotionNotLoaded {
                id: self.records[taken].id.clone(),
                file: self.records[taken].file.clone(),
            }),
        }
    }

    /// `entry`'s clip in form `fit` (as [`MotionEntry::fit`] gives it) as a figure holding
    /// `weapon` plays it: the entry's own ([`MotionEntry::clip`]), but a move for any
    /// weapon ([`eases_by_class`]) played with a weapon class that has a guard of its own
    /// is eased onto that guard, fitted once, the first time the class asks. While that
    /// guard (or a lying hold the move rests in) is not in, it is the entry's own.
    fn held_clip<'a>(
        &'a self,
        entry: &'a MotionEntry,
        weapon: Option<WeaponClass>,
        fit: MotionFit,
    ) -> &'a Arc<StandardClip> {
        let own = entry.clip(fit);
        let (Some(class), Some(by_class)) = (weapon, &entry.by_class) else {
            return own;
        };
        let Some(rules) = entry.record.motion.plays_as() else {
            return own;
        };
        let rest_place =
            |rest: BodyRest| place(self.records.iter(), Some(class), rest_motion(rest));
        let own_guard = rest_place(BodyRest::Guard)
            .is_some_and(|guard| self.records[guard].weapon_class == Some(class));
        let rest_pose = |rest: BodyRest| self.rests[rest_place(rest)?].as_ref();
        let rests_in = [rules.starts(), rules.ends()]
            .into_iter()
            .all(|rest| rest_place(rest).is_none() || rest_pose(rest).is_some());
        let slot = WeaponClass::ALL.iter().position(|known| *known == class);
        let (true, true, Some(slot)) = (own_guard, rests_in, slot) else {
            return own;
        };
        let fitted = by_class.fitted[slot].get_or_init(|| {
            // The same fitting gave the entry its own forms, so it does not fail here.
            let (whole_body, overlay) =
                stance_forms(&entry.record, &by_class.source, rest_pose).ok()?;
            Some((Arc::new(whole_body), overlay.map(Arc::new)))
        });
        match (fit, fitted) {
            (MotionFit::WholeBody, Some((whole_body, _))) => whole_body,
            (MotionFit::Overlay, Some((_, Some(overlay)))) => overlay,
            _ => own,
        }
    }

    /// The best take that answers `motion` for `weapon`, where its clip is in.
    fn entry(&self, weapon: Option<WeaponClass>, motion: MotionMove) -> Option<&MotionEntry> {
        self.take(weapon, motion, 0).ok().map(|(entry, _)| entry)
    }

    /// Everything about `motion` played with `weapon` (`None`: no weapon class) in form
    /// `fit`: the weapon class's own clip, else the fallbacks the module lists, each in one
    /// [`MotionAnswer`]. A move for any weapon that starts or ends on guard is given eased
    /// onto `weapon`'s own guard (fitted the first time the class asks, and shared after),
    /// so it starts and ends in the stance the figure stands in; while that guard is not in
    /// yet it is the form for no weapon class. Refused as [`AnimError::NoMotion`], naming the
    /// class and the move, when no clip answers, and as [`AnimError::MotionNotLoaded`],
    /// naming the clip file to give [`MotionDatabase::insert`], when the clip that answers
    /// is not in yet.
    ///
    /// `variation` chooses among the move's takes, and is the caller's to own: 0 is the best
    /// take, and any number names take `variation` modulo the number of takes
    /// ([`MotionAnswer::takes`]), so a draw from the caller's own random numbers is a fair
    /// choice and the same number always gives the same take. Nothing here is random.
    pub fn answer(
        &self,
        weapon: Option<WeaponClass>,
        motion: MotionMove,
        fit: MotionFit,
        variation: u64,
    ) -> Result<MotionAnswer<'_>, AnimError> {
        let (entry, takes) = self.take(weapon, motion, variation)?;
        let rules = motion.plays_as();
        let fit = entry.fit(fit);
        let clip = self.held_clip(entry, weapon, fit);
        let (starts, ends) = rules.map_or((BodyRest::Guard, BodyRest::Guard), |rules| {
            (rules.starts(), rules.ends())
        });
        let on_guard = starts == BodyRest::Guard || ends == BodyRest::Guard;
        let guard = on_guard
            .then(|| self.entry(weapon, MotionMove::Weapon(WeaponMove::Guard)))
            .flatten()
            .map(|guard| &guard.whole_body);
        Ok(MotionAnswer {
            motion,
            record: &entry.record,
            variant: entry.record.variant,
            takes,
            fit,
            clip,
            body: rules.map_or(ActionBody::WholeBody, CombatMove::body),
            mask: match fit {
                MotionFit::WholeBody | MotionFit::Loop => BoneMask::FULL_BODY,
                MotionFit::Overlay => BoneMask::FEATHERED_UPPER,
            },
            loops: fit == MotionFit::Loop || rules.is_none_or(CombatMove::loops),
            holds: rules.is_some_and(CombatMove::holds),
            release_s: entry
                .record
                .release_s
                .filter(|_| entry.evasion_peak_s.is_none()),
            evasion_peak_s: entry.evasion_peak_s,
            length_s: clip.duration_s(),
            travel: match fit {
                MotionFit::WholeBody => entry.travel,
                MotionFit::Overlay | MotionFit::Loop => travel(clip),
            },
            starts,
            ends,
            shield_arm: entry.shield_arm,
            spell: entry.record.spell,
            guard,
        })
    }

    /// Every weapon class the index has a clip of its own for, in df-rig's order. A class
    /// not listed still plays the moves for any weapon.
    pub fn weapon_classes(&self) -> Vec<WeaponClass> {
        WeaponClass::ALL
            .into_iter()
            .filter(|class| {
                self.records
                    .iter()
                    .any(|record| record.weapon_class == Some(*class))
            })
            .collect()
    }

    /// Every move a figure holding `weapon` has a clip for, each once: the class's own, in
    /// the index's order, then the moves for any weapon it has none of its own for. With no
    /// weapon class, the moves for any weapon. [`MotionDatabase::answer`] answers each (and
    /// the catalog moves a listed weapon move stands for). It reads the index: a move is
    /// listed whether or not its clip is in yet.
    pub fn moves(&self, weapon: Option<WeaponClass>) -> Vec<MotionMove> {
        let of = |class: Option<WeaponClass>| {
            self.records
                .iter()
                .filter(move |record| record.weapon_class == class && record.variant == 0)
                .map(|record| record.motion)
        };
        let mut moves: Vec<MotionMove> = weapon
            .map(|class| of(Some(class)).collect())
            .unwrap_or_default();
        for motion in of(None) {
            if !moves.contains(&motion) {
                moves.push(motion);
            }
        }
        moves
    }

    /// Every move of `kind` a figure holding `weapon` has a clip for
    /// ([`MotionDatabase::moves`], of that kind only): every dance is
    /// `moves_of(weapon, MotionKind::Dance)`, every taunt `MotionKind::Taunt`.
    pub fn moves_of(&self, weapon: Option<WeaponClass>, kind: MotionKind) -> Vec<MotionMove> {
        let mut moves = self.moves(weapon);
        moves.retain(|motion| motion.kind() == kind);
        moves
    }

    /// Every spell a figure holding `weapon` has a clip for whose shape `query` asks for
    /// (the shape of its best take): the default query lists them all.
    pub fn spells(&self, weapon: Option<WeaponClass>, query: &SpellQuery) -> Vec<MotionMove> {
        let mut spells = self.moves_of(weapon, MotionKind::Spell);
        spells.retain(|motion| {
            self.take_place(weapon, *motion, 0)
                .and_then(|(taken, _)| self.records[taken].spell)
                .is_some_and(|shape| query.admits(&shape))
        });
        spells
    }

    /// Every defence that answers `attack` for a defender holding `defender` (`None`: no
    /// weapon class), dodges first: the defences [`MotionMove::defences`] names for the
    /// attack's line that the database has a clip with an evasion peak for (each clip once),
    /// each in its take `variation` ([`MotionDatabase::answer`]) and with the lead that puts
    /// that peak on the attack's release. Refused as [`AnimError::NotAnAttack`] when `attack`
    /// has no line or no release time. A defence whose clip is not in yet is left out.
    pub fn answers_to(
        &self,
        attack: &MotionAnswer<'_>,
        defender: Option<WeaponClass>,
        variation: u64,
    ) -> Result<Vec<MotionDefence<'_>>, AnimError> {
        let (Some(line), Some(release_s)) = (attack.motion.attack_line(), attack.release_s) else {
            return Err(AnimError::NotAnAttack {
                motion: attack.motion,
            });
        };
        let mut defences: Vec<MotionDefence<'_>> = Vec::new();
        for (defence, kind) in MotionMove::defences(line, defender) {
            let Ok(answer) = self.answer(defender, defence, MotionFit::WholeBody, variation) else {
                continue;
            };
            let Some(peak_s) = answer.evasion_peak_s else {
                continue;
            };
            // A clip that answers two defences' keys is one defence.
            if !defences
                .iter()
                .any(|listed| listed.answer.record == answer.record)
            {
                defences.push(MotionDefence {
                    kind,
                    answer,
                    lead_s: release_s - peak_s,
                });
            }
        }
        Ok(defences)
    }

    /// A ready machine for a figure of proportions `body` holding `weapon` (`None`: no weapon
    /// class) in its `handedness` hand: it stands in the class's guard, travels by the
    /// database's walks and runs (a cycle cut too far from a clean loop is left out) and
    /// plays the database's moves for that class ([`MotionMachine::play`]). The guard and
    /// the gait cycles are shared, not copied.
    ///
    /// With a walk and a run, its paces are its gaits' own speeds: [`PaceLevel::Walk2`] the
    /// walk's, `Walk3` the brisk walk's, `Run1` the jog's, `Run2` the run's and `Run3` the
    /// sprint's. If the two running increments are badly uneven, `Run2` requests
    /// the geometric midpoint for equal proportional steps. `Walk1`, and a pace whose
    /// gait the database lacks, is its share ([`PaceLevel::speed_share`]) of the walk's or
    /// the run's. Without a walk or a run the paces are shares of its slowest and fastest
    /// gaits.
    ///
    /// Refused as [`AnimError::NoMotion`] without a guard, as [`AnimError::NoGaits`]
    /// without a usable walk or run, and as [`AnimError::MotionNotLoaded`] while the guard or
    /// a walk or run of the class is not in yet ([`MotionDatabase::missing_for_machine`]
    /// lists them all).
    pub fn machine(
        &self,
        body: &BodyProportions,
        weapon: Option<WeaponClass>,
        handedness: Handedness,
        config: MotionMachineConfig,
    ) -> Result<MotionMachine, AnimError> {
        if let Some(needed) = self.missing_for_machine(weapon).first() {
            return Err(AnimError::MotionNotLoaded {
                id: needed.id.to_owned(),
                file: needed.file.to_owned(),
            });
        }
        let guard = self.answer(
            weapon,
            MotionMove::Weapon(WeaponMove::Guard),
            MotionFit::WholeBody,
            0,
        )?;
        let gait = |gait: GaitMove| {
            let entry = self.entry(weapon, MotionMove::Gait(gait))?;
            let clean = entry
                .record
                .fit
                .cycle
                .is_none_or(|cut| cut.pose_gap <= CLEAN_CYCLE_GAP);
            let cycle = entry.cycle.as_ref().filter(|_| clean)?;
            Some((entry.record.id.clone(), Arc::clone(cycle)))
        };
        let cycles = GaitMove::ALL.into_iter().filter_map(gait).collect();
        let speed_m_s = |walked: GaitMove| {
            gait(walked).map(|(_, cycle)| cycle.speed_hip_heights_per_s() * body.hip_height_m())
        };
        let machine =
            MotionMachine::of_cycles(Arc::clone(guard.clip), cycles, body.clone(), config)?
                .with_weapon(weapon)
                .with_handedness(handedness);
        // A pace is its own gait's speed where the database has that gait, and otherwise its
        // share of the walk's or the run's.
        let pace_speed_m_s = |pace: PaceLevel| {
            let (own, shared) = match pace {
                PaceLevel::Walk1 => (None, GaitMove::Walk),
                PaceLevel::Walk2 => (Some(GaitMove::Walk), GaitMove::Walk),
                PaceLevel::Walk3 => (Some(GaitMove::WalkBrisk), GaitMove::Walk),
                PaceLevel::Run1 => (Some(GaitMove::Jog), GaitMove::Run),
                PaceLevel::Run2 => (Some(GaitMove::Run), GaitMove::Run),
                PaceLevel::Run3 => (Some(GaitMove::Sprint), GaitMove::Run),
            };
            own.and_then(speed_m_s)
                .or_else(|| speed_m_s(shared).map(|speed_m_s| pace.speed_share() * speed_m_s))
        };
        let paces = PaceLevel::ALL.map(pace_speed_m_s);
        Ok(match paces {
            [
                Some(walk1),
                Some(walk2),
                Some(walk3),
                Some(run1),
                Some(run2),
                Some(run3),
            ] => {
                // Some captures put the jog only 7% below the run and the sprint
                // 58% above it. Retain all the natural cycle speeds for foot sync.
                // Only the requested travel speed changes, so the blend can use
                // both neighbouring cycles and keep phase through the transition.
                let lower = run2 / run1 - 1.0;
                let upper = run3 / run2 - 1.0;
                let run2 = if run3 > run1 && lower.max(upper) > 2.0 * lower.min(upper) {
                    (run1 * run3).sqrt()
                } else {
                    run2
                };
                machine.with_pace_speeds([walk1, walk2, walk3, run1, run2, run3])
            }
            _ => machine,
        })
    }

    /// Replaces in `catalog` every move the database answers for `weapon`, in form `fit`
    /// (as [`MotionDatabase::answer`] gives it), and its stance with the database's guard; a
    /// move the database lacks stays as it was (synthesized). Each move keeps its rules.
    /// Returns the moves replaced. The database's clips are right-handed.
    pub fn fill_catalog(
        &self,
        catalog: &mut CombatCatalog,
        weapon: WeaponClass,
        fit: MotionFit,
    ) -> Vec<CombatMove> {
        if let Some(guard) = self.entry(Some(weapon), MotionMove::Weapon(WeaponMove::Guard)) {
            catalog.set_imported_stand(Arc::clone(&guard.whole_body));
        }
        CombatMove::ALL
            .into_iter()
            .filter(|&combat_move| {
                let Some(entry) = self.entry(Some(weapon), MotionMove::Combat(combat_move)) else {
                    return false;
                };
                catalog.set_imported(
                    combat_move,
                    Arc::clone(self.held_clip(entry, Some(weapon), entry.fit(fit))),
                    entry.record.release_s,
                );
                true
            })
            .collect()
    }
}
