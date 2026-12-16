//! Frames during `persona converse frames=NAME`: the picture follows the talk. After each line
//! the frame judge (`POST /dev/persona/frame`) reads what the picture shows and the lines said
//! since it was made; when the visible change passes the gate, a new frame is made in the
//! background (by default an edit of the scene's first picture, so faces and the room stay the
//! same) while the talk goes on, and put behind the scene when it is ready. Up to `parallel`
//! frames are made at once (one by default); they are shown in the order they were started, each
//! after the one before it, and the scene's spinner shows while any is being made. Lines said
//! while no frame may start wait for the next judgement. Every setting is a command option
//! over the defaults of `persona/frames.json`; the transcript says when each frame was judged,
//! started and shown. A new inspection (the judge names an item someone is looking at closely)
//! cuts to an insert of the item at once, inside the hold; the picture the next frame starts from
//! stays the room's, so the cut comes back to the scene. An insert is not scanned (nobody's face
//! is in it): it is shown with the room's layout, so the cast can go on speaking, and the room
//! comes back after the insert hold (`frames.json` `show`, or `insert_hold=`) unless a new frame
//! replaced it first. Which close look is new is the judge's to say (`new_look`), not code's.
//! Before an insert is made, the coverage judge is asked whether the keeper of the item's stall
//! already knows how it looks up close; only when not is the backfill engine asked for it. What
//! it adds stays in the keeper's backstory (which the frame judge reads) and goes into the
//! insert's picture. A thing in sight at the place has no keeper to ask: the judge's picture of
//! it, from its look, is the insert's.
//!
//! `persona watch` keeps the picture moving on a schedule too: every `every` (`every=`, else
//! `frames.json` `show.every_seconds`, 30 s), on slots counted from the watch's start so neither
//! the hold nor the time a frame takes moves them, it asks for a frame of the room as the talk has
//! left it whatever changed, on a timer beside the lines, so it fires while the talk is slow.
//! Frames are made `parallel` at once (all of `MAXIMUM_PARALLEL_FRAMES` by default in the watch)
//! and shown in the order they started; a slot that comes while all are busy is missed, and said
//! so. A watch that makes one room frame at a time (`parallel=1`) starts none ahead of its slot:
//! its scheduled frame is asked for only when no room frame is being judged or made and a whole
//! `every` has passed since the last frame started, and a slot that came before that is made up
//! as soon as both hold (`single_schedule`), so two scheduled frames are never made at once nor
//! started inside one slot. Without `max_frames=` the watch makes frames for as long as it runs.
//! A watch input
//! `@focus <text>` (what a close look at a found clue shows, from the narrative engine) cuts to an
//! insert of it at once, in the inspection shot, with `<text>` on the scene's caption bar (the
//! readable bar at the foot of the screen, which the page keeps every bubble clear of) for the
//! insert hold; the caption that was there is put back with the room. The watch records when
//! each frame starts and is shown and when an insert ends (`PERSONA frame_timing`, see `frame`).
//!
//! A watch input `@show <picture> | <caption> | <seconds>` cuts to a picture the library already
//! holds (a finished painting) as it is: no picture is made and no model is asked. It is an insert
//! with that picture and the room's layout (the cast and the bubbles stay), the caption on the
//! scene's caption bar, held for the seconds (10 by default), then the room returns. It is shown
//! at once like an emergency plate, but it is no new picture of the talk, so the plates waiting
//! for their slots are not dropped; an unknown picture is refused with a typed reason and logged
//! (`PERSONA frame_timing .. reason=reveal`, `PERSONA revealed`, `PERSONA refused verb=reveal`).
//!
//! A watch input `@declare <speaker id> | <json>` (printed by `persona declare`) is a character
//! declaring the physical action they are doing right now: it makes an emergency plate of it, a
//! picture of the scene showing the action in progress. No judge decides whether to cut, and no
//! slot is waited for: the plate is started at once whatever is being made (one emergency plate
//! at a time; a newer declaration replaces an older one still on its way), asks the image
//! backend for its own queue's front (`Priority::Emergency`), and goes up the moment it is made,
//! held for `declare_hold` (`show.declare_hold_seconds`, 20 s) like an insert. Every room plate
//! started before the declaration that is still waiting or being made is superseded: made, never
//! shown, since the talk it shows is older than the action declared (`plate::begin_declaration`).
//! Plates started after it follow the normal rules.

// TODO(DEV-12): tests on a fake host: frames made in parallel are shown in the order they were
// started (a later one that finishes first waits for the one before it), the spinner shows once
// and the title is put back when the last frame lands, the change since a frame only grows, and
// the hold and the most frames are kept; a frame stays up the least time before the next made
// alongside it; an insert cuts in inside the hold, keeps the room's cast, comes back to the
// newest room after the insert hold (whole, at the end too) and carries the keeper's backfill. A
// focus's caption goes up with its insert and the one before comes back with the room; a
// scheduled frame starts on the tick with no line said. A declaration through `declare` on a fake
// host (an image backend that records its request): the request's priority, the speaker's sheet
// first and then the sheets of what is in use, the prompt without a name, the `PERSONA declared`
// line and the `ended` moment after the hold (the screen's rules are tested in `declare_tests`).

mod actions;
mod cli;
mod client;
mod judge;
mod options;
mod state;

pub use self::options::FrameOptions;

pub(super) use self::cli::{judge_frame, show_picture, watch_lines};
pub(super) use self::client::ask_judge;
pub(super) use self::options::{
    DEFAULT_HOLD_SECONDS, DEFAULT_MAXIMUM_FRAMES, DEFAULT_REVEAL_HOLD_SECONDS,
    MAXIMUM_PARALLEL_FRAMES, painted_prompt,
};
pub(super) use self::state::FrameWatch;

#[cfg(test)]
pub(super) use self::options::{
    WatchInput, needs_lead, picture_target, room_prompt, single_schedule, slot_due, slots_due,
};
