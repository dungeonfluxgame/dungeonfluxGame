//! Frame watch options, constants, watch stdin grammar, slot-scheduling math, and prompt sizing.

use std::time::{Duration, Instant};

use crate::movement::brief::BriefStyle;
use crate::persona::declare::DECLARE_PREFIX;

/// How long a frame stays at least before the next one starts, by default.
pub(in crate::persona) const DEFAULT_HOLD_SECONDS: u64 = 30;
/// How many frames one conversation makes at most, by default.
pub(in crate::persona) const DEFAULT_MAXIMUM_FRAMES: u32 = 6;
/// How many frames may be made at once, at most, and how many `persona watch` makes at once by
/// default: a frame takes about a minute or more to make (50 to 200 s in run frames-t1, 130 to
/// 160 s in dungeon run 3), so a new plate every 30 s needs several being made at once (four
/// showed one every 68 s in dungeon run 3). A scheduled frame's judge counts as one on its way,
/// so twelve keep up with a judge's minute and frames of up to 240 s (dungeon run 9: eight missed
/// slots with 60 s judges and 150 to 220 s frames).
pub(in crate::persona) const MAXIMUM_PARALLEL_FRAMES: usize = 12;
/// How many schedule judges may be out at once: two answers within a slot keep the cadence, and
/// every judge out slows every other model call (dungeon run 15: with up to a dozen out, the
/// story's calls went from 7 s to 50 s).
pub(super) const MAXIMUM_SCHEDULE_JUDGES: usize = 2;
/// How often `persona watch` looks, between lines, for frames that finished, an insert whose hold
/// is over and a scheduled frame that is due: well inside what a person notices.
pub(super) const WATCH_TICK: Duration = Duration::from_millis(250);
/// How often `persona watch` checks the host for runtime changes to the scene-update interval.
pub(super) const RUNTIME_EVERY_POLL: Duration = Duration::from_secs(2);
/// How a close-up is framed: the item alone, over the whole picture. Never a plain strip left for
/// the words shown over it: the painter draws that strip as a flat band across the picture file
/// (roam run 2: a beige band over the bottom quarter of every insert).
pub(super) const INSERT_FRAMING: &str = concat!(
    "The item alone fills the whole picture edge to edge, sharp from top to bottom, with no ",
    "person, border, bar or plain empty strip in view."
);
/// What an insert must not show beyond the house list: the strip and the people the framing rules
/// out, so the negative prompt says what the text asks.
pub(super) const INSERT_AVOID: [&str; 2] = ["a plain empty band along an edge", "a person's face"];

/// How long a revealed picture is held when `@show` gives no seconds.
pub(in crate::persona) const DEFAULT_REVEAL_HOLD_SECONDS: u64 = 10;

/// The watch input that shows a found clue up close: `@focus <what the close look shows>`.
const FOCUS_PREFIX: &str = "@focus ";
/// The watch input of a line whose speaker chose the item looked at closely:
/// `@look <item id> | <speaker id> | <line>`.
const LOOK_PREFIX: &str = "@look ";
/// The watch input that shows a picture the library already holds.
const SHOW_PREFIX: &str = "@show ";

/// How much shorter than the room a room plate leaves it the frame judge's picture of the scene is
/// asked to be: a frame settings file's own words can be longer than the built-in ones the room is
/// measured with, and the judge counts characters as Rust does, Forge as JavaScript does.
const PICTURE_TARGET_MARGIN: usize = 200;
/// The shortest picture of the scene the judge is asked for: fewer words would leave people out,
/// and a plate whose other text leaves less is refused by the backend, which says so.
const PICTURE_TARGET_FLOOR: usize = 400;

/// The schedule the toolbar's plate timer is told: the watch stopped, or runs with its next
/// scheduled frame due at `due` (none while one may not start).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Schedule {
    Stopped,
    Running { due: Option<Instant> },
}

/// The frame options of one `persona converse`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameOptions {
    /// Frames are stored as `<name>-1`, `<name>-2`, ...; a name already in the library is kept,
    /// not made again, so a new run takes a new name.
    pub name: String,
    /// The visible change, in percent, above which a frame is made; the file's when not given.
    pub gate_percent: Option<u8>,
    /// What the picture shows as the talk begins.
    pub scene: Option<String>,
    /// Edit the picture (true) or paint each frame anew (false).
    pub edit: bool,
    /// Edit the newest frame instead of the scene's first picture.
    pub from_last: bool,
    /// The least time between the start of one frame and the next.
    pub hold: Duration,
    pub maximum_frames: u32,
    /// How many frames may be made at once, 1 to `MAXIMUM_PARALLEL_FRAMES`.
    pub parallel: usize,
    /// How long an insert of an item stays on screen before the room comes back, instead of the
    /// settings' `show.insert_hold_seconds`.
    pub insert_hold: Option<Duration>,
    /// The model the judge asks instead of the conversation's.
    pub judge_model: Option<String>,
    /// How long after the last frame started `persona watch` starts one on its schedule, instead
    /// of the settings' `show.every_seconds`; zero makes none.
    pub every: Option<Duration>,
    /// How long an emergency plate (a declared action) stays up before the room's plates go on,
    /// instead of the settings' `show.declare_hold_seconds`.
    pub declare_hold: Option<Duration>,
    /// The soft cap on the pictures a plate request the host builds itself carries, set on the
    /// host when the watch starts (`refs_max=`, as `media backend refs=` does).
    pub refs_max: Option<usize>,
    /// The story's place the talk is at, so every room frame draws the things in sight there as
    /// their reference sheets have them (`persona story item`), the same in every picture.
    pub place: Option<String>,
}

impl FrameOptions {
    pub(in crate::persona) fn with_every(self, every: Duration) -> Self {
        Self {
            every: Some(every),
            ..self
        }
    }

    pub(in crate::persona) fn with_refs_max(self, maximum: usize) -> Self {
        Self {
            refs_max: Some(maximum),
            ..self
        }
    }

    pub(in crate::persona) fn with_declare_hold(self, hold: Duration) -> Self {
        Self {
            declare_hold: Some(hold),
            ..self
        }
    }
}

/// One line of `persona watch`'s standard input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::persona) enum WatchInput<'a> {
    /// `<speaker id> | <line>`: a line said; `@look <item id> | <speaker id> | <line>` when the
    /// speaker chose the item to look at closely (a player's tapped card).
    Line {
        speaker: &'a str,
        line: &'a str,
        chosen: Option<&'a str>,
    },
    /// `@focus [<item> | ]<text>`: what a close look at a found clue shows, and the id of the
    /// story's reference sheet of it (`persona story item`) when it has one.
    Focus {
        item: Option<&'a str>,
        text: &'a str,
    },
    /// `@declare <speaker id> | <json>`: a character declaring what they are doing right now (the
    /// JSON is a [`WatchDeclared`]).
    Declare { speaker: &'a str, body: &'a str },
    /// `@show <picture> | <caption> | <seconds>`: a picture the library already holds, shown as it
    /// is for `hold` seconds (none given: `DEFAULT_REVEAL_HOLD_SECONDS`).
    Show {
        picture: &'a str,
        caption: &'a str,
        hold: Option<u64>,
    },
    /// None of these, or a focus with no text.
    Unreadable,
}

impl<'a> WatchInput<'a> {
    pub(in crate::persona) fn parse(entry: &'a str) -> Self {
        if let Some(shown) = entry.strip_prefix(SHOW_PREFIX) {
            // `<picture> | <caption> | <seconds>`: the seconds are the last field when it is a
            // whole number, and a caption may hold ` | ` itself.
            let Some((picture, rest)) = shown.split_once(" | ") else {
                return Self::Unreadable;
            };
            let (caption, hold) = match rest.rsplit_once(" | ") {
                Some((caption, seconds)) => match seconds.trim().parse() {
                    Ok(seconds) => (caption, Some(seconds)),
                    Err(_) => (rest, None),
                },
                None => (rest, None),
            };
            return match picture.trim() {
                "" => Self::Unreadable,
                picture => Self::Show {
                    picture,
                    caption: caption.trim(),
                    hold,
                },
            };
        }
        if let Some(declared) = entry.strip_prefix(DECLARE_PREFIX) {
            return match declared.split_once(" | ") {
                Some((speaker, body)) if !speaker.trim().is_empty() && !body.trim().is_empty() => {
                    Self::Declare {
                        speaker: speaker.trim(),
                        body: body.trim(),
                    }
                }
                _ => Self::Unreadable,
            };
        }
        if let Some(look) = entry.strip_prefix(LOOK_PREFIX) {
            return match look.split_once(" | ").and_then(|(item, rest)| {
                rest.split_once(" | ")
                    .map(|(speaker, line)| (item.trim(), speaker.trim(), line.trim()))
            }) {
                Some((item, speaker, line))
                    if !item.is_empty() && !speaker.is_empty() && !line.is_empty() =>
                {
                    Self::Line {
                        speaker,
                        line,
                        chosen: Some(item),
                    }
                }
                _ => Self::Unreadable,
            };
        }
        if let Some(look) = entry.strip_prefix(FOCUS_PREFIX) {
            let (item, text) = match look.split_once(" | ") {
                Some((item, text)) => (Some(item.trim()), text.trim()),
                None => (None, look.trim()),
            };
            return match (item, text) {
                (_, "") | (Some(""), _) => Self::Unreadable,
                (item, text) => Self::Focus { item, text },
            };
        }
        match entry.split_once(" | ") {
            Some((speaker, line)) => Self::Line {
                speaker: speaker.trim(),
                line: line.trim(),
                chosen: None,
            },
            None => Self::Unreadable,
        }
    }
}

/// The schedule's slots: slot `n` is due `n` times `every` after the watch `began` (slot 0 at
/// once), whatever was said or made since, so the time a frame takes to make never makes the
/// cadence drift and the hold never puts a slot off. How many slots from `next` on are due at
/// `now`; none when `every` is zero.
pub(in crate::persona) fn slots_due(
    began: Instant,
    every: Duration,
    next: u32,
    now: Instant,
) -> u32 {
    if every.is_zero() {
        return 0;
    }
    let last_due = now.saturating_duration_since(began).as_millis() / every.as_millis();
    u32::try_from(last_due)
        .unwrap_or(u32::MAX)
        .saturating_add(1)
        .saturating_sub(next)
}

/// When slot `slot` of the schedule is due.
pub(in crate::persona) fn slot_due(began: Instant, every: Duration, slot: u32) -> Instant {
    began + every.saturating_mul(slot)
}

/// Whether a room frame should start now, ahead of its slot, so one is ready at each showing slot
/// however long they take to make (dungeon run 5: one start a slot left 53 s gaps when frames took
/// 85 to 150 s): fewer are being made than making one spans slots, plus two, and the last start
/// was half a slot ago or more. Never without a schedule or before one has been made.
pub(in crate::persona) fn needs_lead(
    in_flight: usize,
    making: Option<Duration>,
    every: Duration,
    since_start: Duration,
) -> bool {
    let Some(making) = making else {
        return false;
    };
    if every.is_zero() {
        return false;
    }
    let spans = making.as_millis().div_ceil(every.as_millis());
    // Two more than making spans, for the spread of making times (dungeon run 6: 70 to 130 s
    // left an 81 s gap with one more).
    let wanted = usize::try_from(spans)
        .unwrap_or(usize::MAX)
        .saturating_add(2);
    in_flight < wanted && since_start >= every / 2
}

/// What a tick decides for a watch that makes one room frame at a time (`parallel=1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::persona) struct SingleSchedule {
    /// Its scheduled frame is asked for now.
    pub start: bool,
    /// A slot is still to be made up after this tick.
    pub owed: bool,
    /// How many of the slots due at this tick get no frame.
    pub missed: u32,
}

/// The schedule of a watch that makes one room frame at a time (`parallel=1`), at a tick where
/// `due` slots have come and one may still be `owed`. Its frame is asked for when a slot is due
/// or owed, the watch is `free` (no room frame is being judged or made, and the most are not
/// made) and a whole `every` has passed since the last frame started (`since_start`, from the
/// watch's start before the first). The first slot that cannot start is owed, not missed, and is
/// made up at the first tick that can; the slots that come while one is owed are missed.
///
/// A story played from the phones runs this way (live run 1 of a lobby story: frames started ahead
/// of their slots kept four to six plates in the making at once, and every model call slowed).
pub(in crate::persona) fn single_schedule(
    (due, owed): (u32, bool),
    free: bool,
    every: Duration,
    since_start: Duration,
) -> SingleSchedule {
    let wanted = due > 0 || owed;
    let start = wanted && free && !every.is_zero() && since_start >= every;
    let newly_owed = !start && !owed && due > 0;
    SingleSchedule {
        start,
        owed: wanted && !start,
        missed: due.saturating_sub(u32::from(start || newly_owed)),
    }
}

/// The prompt of a room frame painted anew: the house look, the judge's picture of the scene, its
/// shot and how writing shows.
pub(in crate::persona) fn painted_prompt(
    style: &BriefStyle,
    next_picture: &str,
    shot_look: &str,
) -> String {
    format!(
        "{} {next_picture} Frame it as {shot_look}. {}",
        style.direction, style.writing
    )
}

/// The prompt of a room frame: an edit of the picture before it, by `edit_rule` (the frame
/// settings' rule an edited frame follows), when one is given; otherwise painted anew.
pub(in crate::persona) fn room_prompt(
    style: &BriefStyle,
    edit_rule: Option<&str>,
    shot_look: &str,
    next_picture: &str,
) -> String {
    match edit_rule {
        Some(edit_rule) => format!(
            "{edit_rule} The look stays {} this scene. Frame it as {shot_look}. The scene now: \
             {next_picture} {}",
            style.direction.to_lowercase(),
            style.writing
        ),
        None => painted_prompt(style, next_picture, shot_look),
    }
}

/// The length the frame judge's picture of the scene keeps to, when the image backend takes at
/// most `maximum_characters` of text and everything else a room plate sends is
/// `fixed_characters`: what is left, less `PICTURE_TARGET_MARGIN`, and never under
/// `PICTURE_TARGET_FLOOR`.
pub(in crate::persona) fn picture_target(
    maximum_characters: usize,
    fixed_characters: usize,
) -> usize {
    maximum_characters
        .saturating_sub(fixed_characters)
        .saturating_sub(PICTURE_TARGET_MARGIN)
        .max(PICTURE_TARGET_FLOOR)
}
