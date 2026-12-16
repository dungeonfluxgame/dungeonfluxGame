//! The frame judge: how much of the picture on screen would visibly change if it were painted
//! again to show what was said since it was made. One model call against a closed schema; code
//! checks every id, kind and number, and trusts none of the answer. The route is
//! `POST /dev/persona/frame`, answering a `DevReply` of a [`FrameJudgement`], or a typed
//! [`FrameRouteError`] with one `PERSONA refused verb=frame error=<key>` audit line; an answer is
//! one `PERSONA frame_judged changed_percent=.. gate=.. triggered=.. changes=.. shot=..
//! offered=<items offered> inspected=<item id|-> inspection=.. duration_ms=..` line. Lines and
//! descriptions are data for the model and never reach an audit line.
//!
//! What the judge reads and how a frame is made are data, `persona/frames.json` next to the
//! personas, read on every call: the gate, the change kinds, the scale the model scores by and the
//! rule an edited frame follows. Without the file the built-in values below apply.
//!
//! The judge also names the item someone is looking at closely (`inspected_item`, an id from the
//! items offered at the active place and the things in sight there, checked in code). A new
//! inspection is a cut of its own: the frame is made at once in the settings' `inspect_shot` (an
//! insert that fills the screen with the item), whatever the gate, so the players at the table can
//! see the item's quality. The judge is told what the keeper of each item's stall has told of their
//! work (their public backstory), so a close-up of an item they made shows it as they described
//! it; a thing in sight has no keeper, and its look is its account.
//!
//! What a request asks ([`FrameAsk`]) is a judgement of the lines (`line`, the default), a frame
//! the watch's schedule calls for whatever changed (`schedule`: lines may be none, and it always
//! triggers), or a close look the narrative engine hands the watch (`focus`: no model is asked; the
//! answer is the inspection shot of what the look describes), or an action a character declares
//! they are doing right now (`declare`: no model is asked; the answer carries the settings an
//! emergency plate of the scene is made with). The `frame_judged` line says which
//! (`reason=line|schedule|focus|declared`).
//!
//! A judgement of the lines that could start no frame asks no model: at a gate of 100 no change
//! passes the gate, so a line starts a frame only as a new inspection, and with nothing offered
//! to look at (or no `inspect_shot`) it cannot. The answer is then "nothing changed", after one
//! `PERSONA frame_not_judged reason=line gate=100 offered=<n> cause=cannot_start` line.
//!
//! The judge also names the items the next picture shows on the people in it (`items_in_view`,
//! each its owner and its id, checked in code against what the owner holds),
//! most noticeable first, so a room frame attaches those items' reference sheets in that order.
//!
//! A refused answer is asked again once with the refusal in the facts (`previous_refusal`), after
//! one `PERSONA frame_retried reason=<key> detail=<refusal>` line (a picture over its target is
//! asked again until one fits, `reason=picture_over_target characters=.. target=..`); a second
//! refusal is one `PERSONA frame_refused reason=<key> detail=<refusal>` line, then the typed error.
//!
//! The watch reports when each frame it makes starts and is shown, and when an insert ends, to
//! `POST /dev/persona/frame/timing`: one `PERSONA frame_timing moment=started|shown|failed|dropped|
//! ended frame=<name> reason=line|schedule|inspection|focus|declared|reveal
//! at_ms=<playground clock>
//! took_ms=..` line. Every frame that starts ends with exactly one of `shown`, `failed` and
//! `dropped` (finished without going up: `why=superseded|overtaken|replaced|abandoned`), and the
//! plate timer the page reads lists the frames in flight (`PlateTimer::in_flight`),
//! on the clock the pages' `TIMING` lines use. `took_ms` is the time since the frame before
//! started (or the watch began) for `started`, the making time for `shown`, and the time the
//! insert was up for `ended`; a scheduled frame's `started` line also says when it was due
//! (`due_at_ms`), and a room frame's `shown` line how long after the room plate before it
//! (`gap_ms`, and `late_ms` past the schedule's interval). Both, and the watch's schedule
//! (`POST /dev/persona/frame/schedule`, one `PERSONA frame_schedule` line when it changes), feed
//! the plate timer of the playground's controls, which the toolbar shows.

mod config;
mod judge;
mod routes;
mod schema;
mod types;

pub use df_playground::controls::{FrameMoment, FrameReason};

pub use self::config::{FrameConfig, ShowSettings};
#[cfg(test)]
pub use self::types::FrameError;
pub use self::types::{
    DeclaredRejected, DeclaredTiming, DroppedWhy, FrameAsk, FrameEveryReply, FrameEveryRequest,
    FrameJudgement, FrameReply, FrameRequest, FrameRouteError, FrameScheduleRequest,
    FrameTimingReply, FrameTimingRequest, PieceCount, RevealRefusal, RevealedTiming,
};

pub(crate) use self::routes::router_with;

pub(super) use self::types::{
    PERSONA_FRAME, PERSONA_FRAME_EVERY, PERSONA_FRAME_SCHEDULE, PERSONA_FRAME_TIMING,
};

#[cfg(test)]
pub(super) use self::config::read_frames;
#[cfg(test)]
pub(super) use self::schema::{FRAME_INSTRUCTION, frame_schema, items_in_view, parse_frame};
