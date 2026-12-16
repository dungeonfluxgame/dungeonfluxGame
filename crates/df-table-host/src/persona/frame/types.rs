//! Route addresses, request/reply envelopes, timing payloads, and typed errors for the frame
//! judge and plate-timer routes.

use serde::{Deserialize, Serialize};

use df_playground::controls::{FrameMoment, FrameReason};

use crate::dev_http::DevReply;
use crate::io_cause::IoCause;
use crate::persona::converse::Speaker;
use crate::persona::judge_route::JudgeRouteError;
use crate::world::{InventoryItem, PlaceItem};

use super::config::ShowSettings;

/// The address of the route (POST a [`FrameRequest`]). A dev tool; it asks the text service.
pub(in crate::persona) const PERSONA_FRAME: &str = "/dev/persona/frame";

/// The address of the timing route (POST a [`FrameTimingRequest`]): a moment of a frame the watch
/// makes, as one audit line.
pub(in crate::persona) const PERSONA_FRAME_TIMING: &str = "/dev/persona/frame/timing";

/// The address of the schedule route (POST a [`FrameScheduleRequest`]): the watch's schedule, for
/// the toolbar's plate timer.
pub(in crate::persona) const PERSONA_FRAME_SCHEDULE: &str = "/dev/persona/frame/schedule";

/// Runtime-adjustable scene-update timer route (`GET` reads [`FrameEveryState`], `POST` applies
/// [`FrameEveryRequest`]).
pub(in crate::persona) const PERSONA_FRAME_EVERY: &str = "/dev/persona/frame/every";

/// The body of `POST /dev/persona/frame`: what the picture shows now, the lines said since it was
/// made (oldest first, each as `Name: line`), the characters in it, a gate that replaces the
/// file's for this call, and the model to ask instead of the persona default.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameRequest {
    pub picture: String,
    pub lines: Vec<String>,
    pub speakers: Vec<Speaker>,
    #[serde(default)]
    pub gate_percent: Option<u8>,
    #[serde(default)]
    pub model: Option<String>,
    /// The shot of the picture on screen, so the next one can differ.
    #[serde(default)]
    pub last_shot: Option<String>,
    /// The most change any earlier judgement saw since the picture was made: the change since a
    /// picture only grows, so a quiet line never lowers it.
    #[serde(default)]
    pub peak_percent: u8,
    /// The item last looked at closely, told to the judge so it can say whether a close look is
    /// new (`new_look`) or goes on.
    #[serde(default)]
    pub last_inspected: Option<String>,
    /// The item the speaker chose to look at closely (a player's tapped card), by id: the judge
    /// may find the line looks at it or not, but never names another item.
    #[serde(default)]
    pub chosen_item: Option<String>,
    /// A count asked of a picture of the library, which is given to the judge to look at (the
    /// show plate's paintings): the answer's `pieces_shown`.
    #[serde(default)]
    pub count: Option<PieceCount>,
    /// What is asked: a judgement of the lines (the default), a scheduled frame or a focus.
    #[serde(default)]
    pub ask: FrameAsk,
    /// The length `next_picture` keeps to, in characters: the room the image backend's bound on
    /// its text leaves for the picture of the scene. None when the backend has no bound of its
    /// own.
    #[serde(default)]
    pub picture_target_characters: Option<usize>,
}

/// A count the frame judge makes of a picture: how many of `what` the picture `picture` shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PieceCount {
    pub picture: String,
    pub what: String,
}

/// What a frame request asks for. Every variant is a struct, so a field another reason takes is
/// refused, not ignored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case", deny_unknown_fields)]
pub enum FrameAsk {
    /// Whether the lines call for a new frame: past the gate, or a new close look.
    Line {},
    /// A new frame of the room as the lines have left it, whatever changed: the watch's schedule
    /// calls for it. The lines may be none.
    Schedule {},
    /// An insert of the thing a found clue shows up close (`look`, the narrative engine's words),
    /// in the inspection shot; no model is asked, and the watch captions it with `look`.
    Focus { look: String },
    /// An action a character declares they are doing right now: `scene` is the picture as it shows
    /// that action (the person by their look, what their hands do and hold). No model is asked;
    /// the watch makes an emergency plate of it from the settings the answer carries.
    Declare { scene: String },
}

impl Default for FrameAsk {
    fn default() -> Self {
        Self::Line {}
    }
}

impl FrameAsk {
    /// Why the frame is asked for.
    pub fn reason(&self) -> FrameReason {
        match self {
            Self::Line {} => FrameReason::Line,
            Self::Schedule {} => FrameReason::Schedule,
            Self::Focus { .. } => FrameReason::Focus,
            Self::Declare { .. } => FrameReason::Declared,
        }
    }
}

/// What a declared plate adds to its `shown` moment: who declared, how many room plates it
/// superseded and how its time went, written as the `PERSONA declared` line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclaredTiming {
    pub who: String,
    pub superseded: u32,
    /// From the plate being made to its going up: the wait for the screen.
    pub queue_wait_ms: u64,
    /// How long making the attempt that was shown took (generated, scanned and named); for a plate
    /// that was refused, the last attempt.
    pub made_ms: u64,
    /// `edit` of the picture on screen, or `fresh` (painted anew), and why (`BasePlan`).
    pub base: String,
    pub reason: String,
    /// Which attempt (1 or 2) is the plate shown, or the last made when it was refused: a plate
    /// that showed more people than the cast is made once more, painted anew.
    pub attempt: u8,
    /// How long the first attempt took, when a second was made.
    #[serde(default)]
    pub first_made_ms: Option<u64>,
    /// Set when every attempt showed more people than the cast and nothing was shown
    /// (`extra_figures`): how many the last showed, and how many the cast has.
    #[serde(default)]
    pub rejected: Option<DeclaredRejected>,
}

/// Why a declared plate was not shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclaredRejected {
    pub people: u32,
    pub cast: u32,
}

/// Why a picture could not be shown as it is (`@show`, `persona show-picture`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevealRefusal {
    /// The name is not a picture file name.
    InvalidName,
    /// The media library holds no picture of that name.
    UnknownPicture,
}

impl RevealRefusal {
    pub fn key(self) -> &'static str {
        match self {
            Self::InvalidName => "invalid_name",
            Self::UnknownPicture => "unknown_picture",
        }
    }
}

/// What a revealed picture adds to its timing: which picture, how long it is held, and why it was
/// refused when it was (the `failed` moment).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevealedTiming {
    pub picture: String,
    pub hold_ms: u64,
    #[serde(default)]
    pub refused: Option<RevealRefusal>,
    /// How many revealed pictures were up or queued ahead of it when it was asked for: it waits
    /// for each to hold its whole time first.
    #[serde(default)]
    pub behind: u32,
}

/// Why a frame that was started finished without going up (the `dropped` moment).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DroppedWhy {
    /// A declaration made after it started took its place: the talk it shows is older.
    Superseded,
    /// A newer plate took its slot.
    Overtaken,
    /// A newer declaration replaced it while it was being made.
    Replaced,
    /// The talk moved on, or its task stopped, before it was made.
    Abandoned,
}

impl DroppedWhy {
    pub fn key(self) -> &'static str {
        match self {
            Self::Superseded => "superseded",
            Self::Overtaken => "overtaken",
            Self::Replaced => "replaced",
            Self::Abandoned => "abandoned",
        }
    }
}

/// The body of `POST /dev/persona/frame/timing`: a moment of the frame `frame` (its media name
/// without `.png`), why it was made, and `took_ms` (see the module header).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameTimingRequest {
    pub frame: String,
    pub moment: FrameMoment,
    pub reason: FrameReason,
    pub took_ms: u64,
    /// For the `shown` moment of a declared plate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared: Option<DeclaredTiming>,
    /// For the moments of a revealed picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revealed: Option<RevealedTiming>,
    /// For the `dropped` moment: why the frame finished without going up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped: Option<DroppedWhy>,
}

/// The body of `POST /dev/persona/frame/schedule`: whether the watch runs, its schedule's
/// interval (zero for none) and how long until its next scheduled frame is due, when one may start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameScheduleRequest {
    pub running: bool,
    pub every_ms: u64,
    pub due_in_ms: Option<u64>,
    /// How many slots came while no room frame could start.
    pub missed: u32,
}

/// The timing and schedule routes' answer: when it was recorded, on the playground's clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameTimed {
    pub at_ms: u64,
}

/// The answer of the timing route.
pub type FrameTimingReply = DevReply<FrameTimed, FrameRouteError>;

/// Runtime adjustment for the scheduled scene-update timer (`POST /dev/persona/frame/every`).
/// `Some(0)` pauses scheduled updates; `Some(n)` sets the interval to `n` seconds; `None` clears
/// the override back to the scenario/settings default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameEveryRequest {
    pub every_seconds: Option<u64>,
}

/// Live state of the scheduled scene-update timer (`GET/POST /dev/persona/frame/every`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameEveryState {
    pub running: bool,
    pub effective_every_ms: u64,
    pub override_every_ms: Option<u64>,
    pub default_every_seconds: u64,
}

/// The answer of the runtime scene-update timer route.
pub type FrameEveryReply = DevReply<FrameEveryState, FrameRouteError>;

/// One visible change: who it is about (none for the room), its kind and how it looks now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameChange {
    pub character: Option<String>,
    pub kind: String,
    pub now: String,
}

/// The judge's answer, checked: how much changed, what, the picture as it should look now, the
/// gate it was held to, whether that calls for a new frame, and the rule an edited frame follows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameJudgement {
    /// The change this judgement saw.
    pub changed_percent: u8,
    /// The change since the picture was made: this one or the request's peak, the larger.
    pub since_percent: u8,
    pub changes: Vec<FrameChange>,
    pub next_picture: String,
    /// The camera shot the next frame takes, and how it looks.
    pub shot: String,
    pub shot_look: String,
    /// The gate this judgement was held to: the request's, or the settings'.
    pub gate_percent: u8,
    /// Whether a new frame is made: the change since the picture passes the gate, or a new
    /// inspection.
    pub triggered: bool,
    /// The item someone is looking at closely now, if anyone is.
    pub inspecting: Option<PlaceItem>,
    /// Whether the judge said that close look begins now (a new inspection), which cuts to the
    /// inspection shot at once.
    pub inspection: bool,
    /// The rule an edited frame follows, from the settings read for this judgement.
    pub edit_rule: String,
    /// How the watch shows frames, from the settings read for this judgement.
    pub show: ShowSettings,
    /// What the request asked, as it asked it.
    pub ask: FrameAsk,
    /// The items the next picture shows, most noticeable first.
    #[serde(default)]
    pub items_in_view: Vec<ItemInView>,
    /// How many of a count's `what` the counted picture shows, when one was asked.
    #[serde(default)]
    pub pieces_shown: Option<u64>,
}

/// An item a picture shows: whose it is, and the item as they hold it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemInView {
    pub owner: String,
    pub item: InventoryItem,
}

/// The answer of the frame route.
pub type FrameReply = DevReply<FrameJudgement, FrameRouteError>;

/// Why a request cannot be read, the settings cannot be used, or a model's answer is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameError {
    EmptyPicture,
    NoLines,
    /// A gate above 100.
    InvalidGate {
        gate_percent: u8,
    },
    SettingsUnreadable {
        cause: IoCause,
    },
    InvalidSettings {
        reason: String,
    },
    /// The answer names a character who is not listed.
    UnknownCharacter {
        id: String,
    },
    /// The answer names a kind that is not in the settings.
    UnknownKind {
        kind: String,
    },
    /// The answer names a shot that is not in the settings.
    UnknownShot {
        shot: String,
    },
    /// The answer names an item that is not offered at the place.
    UnknownItem {
        id: String,
    },
    /// The answer shows an item its owner does not hold, or one twice.
    ItemNotHeld {
        owner: String,
        item: String,
    },
    MalformedAnswer {
        reason: String,
    },
    /// The answer's `next_picture` is longer than the request's target.
    PictureOverTarget {
        characters: usize,
        target_characters: usize,
    },
    /// A focus with no look.
    EmptyFocus,
    /// A focus, but the settings have no `inspect_shot`.
    NoInspectShot,
    /// A declaration with no scene.
    EmptyDeclare,
    /// A timing whose frame is not a plain media name.
    InvalidFrameName {
        name: String,
    },
}

impl FrameError {
    /// The error's key for the audit line: its serde tag.
    pub(super) fn key(&self) -> &'static str {
        match self {
            Self::EmptyPicture => "empty_picture",
            Self::NoLines => "no_lines",
            Self::InvalidGate { .. } => "invalid_gate",
            Self::SettingsUnreadable { .. } => "settings_unreadable",
            Self::InvalidSettings { .. } => "invalid_settings",
            Self::UnknownCharacter { .. } => "unknown_character",
            Self::UnknownKind { .. } => "unknown_kind",
            Self::UnknownShot { .. } => "unknown_shot",
            Self::UnknownItem { .. } => "unknown_item",
            Self::ItemNotHeld { .. } => "item_not_held",
            Self::MalformedAnswer { .. } => "malformed_answer",
            Self::PictureOverTarget { .. } => "picture_over_target",
            Self::EmptyFocus => "empty_focus",
            Self::NoInspectShot => "no_inspect_shot",
            Self::EmptyDeclare => "empty_declare",
            Self::InvalidFrameName { .. } => "invalid_frame_name",
        }
    }
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyPicture => formatter.write_str("the picture description is empty"),
            Self::NoLines => formatter.write_str("no lines were said since the picture"),
            Self::InvalidGate { gate_percent } => {
                write!(formatter, "the gate {gate_percent} is above 100")
            }
            Self::SettingsUnreadable { cause } => {
                write!(formatter, "the frame settings could not be read: {cause}")
            }
            Self::InvalidSettings { reason } => {
                write!(formatter, "the frame settings are not usable: {reason}")
            }
            Self::UnknownCharacter { id } => write!(formatter, "'{id}' is not in the picture"),
            Self::UnknownKind { kind } => write!(formatter, "'{kind}' is not a change kind"),
            Self::UnknownShot { shot } => write!(formatter, "'{shot}' is not a camera shot"),
            Self::UnknownItem { id } => write!(formatter, "'{id}' is not an item offered here"),
            Self::ItemNotHeld { owner, item } => {
                write!(
                    formatter,
                    "'{item}' is not held by '{owner}', or is shown twice"
                )
            }
            Self::MalformedAnswer { reason } => write!(formatter, "malformed answer: {reason}"),
            Self::PictureOverTarget {
                characters,
                target_characters,
            } => write!(
                formatter,
                concat!(
                    "next_picture is {} characters, over its target of {}; say the same in ",
                    "fewer words"
                ),
                characters, target_characters
            ),
            Self::EmptyFocus => formatter.write_str("the focus has no look"),
            Self::EmptyDeclare => formatter.write_str("the declaration has no scene"),
            Self::NoInspectShot => {
                formatter.write_str("a focus needs inspect_shot in the frame settings")
            }
            Self::InvalidFrameName { name } => {
                write!(formatter, "'{name}' is not a plain frame name")
            }
        }
    }
}

impl std::error::Error for FrameError {}

pub(super) fn malformed(reason: impl Into<String>) -> FrameError {
    FrameError::MalformedAnswer {
        reason: reason.into(),
    }
}

/// Why a request was refused: a judge route's refusal with this judgement's cause.
pub type FrameRouteError = JudgeRouteError<FrameError>;

pub(super) fn bad(cause: FrameError) -> FrameRouteError {
    FrameRouteError::BadRequest { cause }
}
