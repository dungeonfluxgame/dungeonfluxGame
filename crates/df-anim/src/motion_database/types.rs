use std::sync::{Arc, OnceLock};

use df_rig::{ArmSide, StandardClip, Vec3, WEAPON_CLASS_COUNT};

use super::index::MotionRecord;
use super::moves::{AttackLine, DefenceKind, MotionKind, MotionMove, SpellShape};
use crate::combat::BodyRest;
use crate::mask::BoneMask;
use crate::state_machine::{ActionBody, MotionAction};
use crate::synth::GaitCycle;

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
    /// The stretch of a dance that loops ([`MotionImportFit::loop_cut`](super::MotionImportFit::loop_cut)),
    /// kept where the figure stands and closed end to start: it plays round until let go
    /// ([`MotionMachine::release_hold`](crate::MotionMachine::release_hold)). A move with no such
    /// stretch plays [`MotionFit::WholeBody`].
    Loop,
}

/// A clip's forms that are eased onto a stance: the whole body's, and the overlay's where
/// the move has one.
pub(super) type StanceForms = (Arc<StandardClip>, Option<Arc<StandardClip>>);

/// A move for any weapon as a figure with a weapon class plays it: the clip as read
/// ([`read`](super::fit::read)) and, by weapon class in df-rig's order, its forms eased onto that
/// class's own guard, fitted when first asked for (`None`: it could not be fitted). What has been
/// fitted so far is no part of what an entry is: two of the same clip are equal.
#[derive(Debug, Clone)]
pub(super) struct ClassForms {
    pub(super) source: Arc<StandardClip>,
    pub(super) fitted: [OnceLock<Option<StanceForms>>; WEAPON_CLASS_COUNT],
}

impl PartialEq for ClassForms {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source
    }
}

/// One clip of a loaded database: its index entry and its fitted forms.
#[derive(Debug, Clone, PartialEq)]
pub struct MotionEntry {
    pub(super) record: MotionRecord,
    pub(super) whole_body: Arc<StandardClip>,
    pub(super) overlay: Option<Arc<StandardClip>>,
    /// For a one-shot move for any weapon that starts or ends on guard: its forms for each
    /// weapon class.
    pub(super) by_class: Option<ClassForms>,
    /// The stretch of a dance that loops.
    pub(super) looped: Option<Arc<StandardClip>>,
    /// The gait cycle of a walk or run.
    pub(super) cycle: Option<Arc<GaitCycle>>,
    /// Where the hips are when furthest from where the move starts, in hip heights.
    pub(super) travel: Vec3,
    /// When a defence's evasion peaks, in seconds of the clip.
    pub(super) evasion_peak_s: Option<f32>,
    /// The arm that carries the shield in a clip played with one.
    pub(super) shield_arm: Option<ArmSide>,
}

impl MotionEntry {
    pub fn record(&self) -> &MotionRecord {
        &self.record
    }

    /// Its clip in form `fit` (see [`MotionFit`]), shared: for a move for any weapon, the
    /// form eased onto the guard for no weapon class
    /// ([`MotionDatabase::answer`](super::MotionDatabase::answer) gives the one for the weapon
    /// class that asks).
    pub fn clip(&self, fit: MotionFit) -> &Arc<StandardClip> {
        match (fit, &self.overlay, &self.looped) {
            (MotionFit::Overlay, Some(overlay), _) => overlay,
            (MotionFit::Loop, _, Some(looped)) => looped,
            _ => &self.whole_body,
        }
    }

    /// The form of its clip that answers a call for `fit`: that form where it has it, else
    /// the whole body.
    pub(super) fn fit(&self, fit: MotionFit) -> MotionFit {
        match (fit, &self.overlay, &self.looped) {
            (MotionFit::Overlay, Some(_), _) => MotionFit::Overlay,
            (MotionFit::Loop, _, Some(_)) => MotionFit::Loop,
            _ => MotionFit::WholeBody,
        }
    }
}

/// Everything about one move, as [`MotionDatabase::answer`](super::MotionDatabase::answer) gives
/// it: what to play, how it takes the body, its key moments, its size, where it starts and ends,
/// and where it came from. It borrows the database; [`MotionAnswer::action`] is what a machine
/// plays.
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
    /// answered: the variation asked for, wrapped
    /// ([`MotionDatabase::answer`](super::MotionDatabase::answer)).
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
    /// [`MotionMachine::act`](crate::MotionMachine::act), or let
    /// [`MotionMachine::play`](crate::MotionMachine::play) do both. `None` for a stance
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

/// A defence that answers an attack ([`MotionDatabase::answers_to`](super::MotionDatabase::answers_to)).
#[derive(Debug, Clone, PartialEq)]
pub struct MotionDefence<'a> {
    pub kind: DefenceKind,
    /// The defence, for the defender's weapon class.
    pub answer: MotionAnswer<'a>,
    /// How long after the attack starts the defence must start for its evasion to peak as
    /// the blow lands, in seconds; negative when the defence must start first.
    pub lead_s: f32,
}

/// One record's clip file, as [`MotionDatabase::missing`](super::MotionDatabase::missing) names
/// it: what a caller fetches and hands to [`MotionDatabase::insert`](super::MotionDatabase::insert).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MotionFile<'a> {
    /// The record's id: what [`MotionDatabase::insert`](super::MotionDatabase::insert) takes.
    pub id: &'a str,
    /// The clip file, as the index names it.
    pub file: &'a str,
}

/// What became of a clip given to [`MotionDatabase::insert`](super::MotionDatabase::insert).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MotionArrival {
    /// It is fitted and plays from now.
    Ready,
    /// It is kept until the clips it is eased onto arrive (its class's guard, a lying hold:
    /// [`MotionDatabase::missing_for_move`](super::MotionDatabase::missing_for_move) names them),
    /// and is fitted when they do.
    Waiting,
    /// The database had it already; nothing changed.
    AlreadyIn,
}
