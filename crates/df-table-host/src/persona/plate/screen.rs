//! Shared screen scheduling, hold arbitration, declaration superseding, and reveal ticket queue.

use std::ops::ControlFlow;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::imagegen::{Priority, SheetPick};
use crate::persona::frame::DroppedWhy;

/// When a frame of the room may go on screen: once the room frame started before it has been
/// shown (`previous`; a sender that went away, its frame failed, lets it go on), and once the
/// screen allows it (`screen`); and the picture whose cast it keeps when its own scan finds fewer
/// of the characters than were asked for (`cast_from`).
pub(in crate::persona) struct RoomTurn {
    /// The frame's number in its watch: a room frame shows only when no newer one is up or ready.
    pub number: u32,
    pub screen: SharedScreen,
    pub cast_from: Option<String>,
    /// Whether a line cued it (a change in the talk), not the schedule: once it is up, no older
    /// room frame follows it.
    pub cued: bool,
    /// The hold of an emergency plate (a declared action): it is made first in the backend's own
    /// line, goes up as soon as it is ready, without a slot, and holds the screen for this long.
    pub emergency: Option<Duration>,
}

impl RoomTurn {
    /// How urgent the plate's picture is for the image backend.
    pub(super) fn priority(&self) -> Priority {
        if self.emergency.is_some() {
            Priority::Emergency
        } else {
            Priority::Normal
        }
    }

    /// The view of the people's sheets its picture is shown: a declared action painted anew shows
    /// its person whole and small, so the full-length view; any other leaves it to the request.
    pub(super) fn sheet(&self, base: Option<&str>) -> Option<SheetPick> {
        (self.emergency.is_some() && base.is_none()).then_some(SheetPick::FullLength)
    }
}

/// A frame put on screen: what was done, whether it shows with its own scan (every character
/// asked for named in it) rather than with the cast of the picture it replaced, and, for an insert
/// shown with a caption, the caption it replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::persona) struct Shown {
    pub summary: String,
    pub own_cast: bool,
    pub captioned: Option<Captioned>,
    /// Whether it went up: a room frame a newer one overtook is made and never shown.
    pub on_screen: bool,
    /// Why a frame that was made did not go up, when it is made and neither up nor failed.
    pub dropped: Option<DroppedWhy>,
    /// How long a room frame painted now took to make (generated, scanned and named), before it
    /// waited for its slot; none for an insert or a kept plate.
    pub making: Option<Duration>,
}

/// An insert's caption on the scene's caption bar: the caption that was there before it (none
/// when there was no bar), put back when the room comes back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::persona) struct Captioned {
    pub before: Option<String>,
}

/// The screen, as the frames of one conversation share it: when the last picture went up, until
/// when an insert holds it, and the least time a picture stays up before another replaces it
/// (one that flashed by would be a flicker nobody at the table could follow; `frames.json`
/// `show.minimum_shown_seconds`, set by the watch from each judgement).
#[derive(Debug, Default)]
pub(in crate::persona) struct Screen {
    last_shown: Option<Instant>,
    held_until: Option<Instant>,
    pub minimum_shown: Duration,
    /// How long a room plate stays up before the next one goes up (`every=`), so plates come at a
    /// steady pace however long each took to make; zero puts each up as soon as it is ready.
    pub room_every: Duration,
    /// The room plate up last: its frame number and when it went up.
    last_room: Option<(u32, Instant)>,
    /// The room frames made and waiting for their slot.
    room_ready: Vec<u32>,
    /// The newest room frame cued by a line that has gone up: an older one would step the screen
    /// back past the change it shows.
    cued_up: Option<u32>,
    /// The newest declaration (an emergency plate): its frame number and its name. Every room
    /// plate started before it, still waiting or being made, is superseded: the talk it shows is
    /// older than the action declared.
    declared: Option<(u32, String)>,
    /// The revealed pictures (`@show`) form a sequence: the next ticket to give, the one served
    /// next, the tickets given up without being served, when the picture up now (a reveal) has
    /// held its whole requested time, and when the last reveal went up.
    reveal_next: u64,
    reveal_serving: u64,
    reveal_abandoned: Vec<u64>,
    reveal_until: Option<Instant>,
    reveal_shown: Option<Instant>,
}

impl Screen {
    /// When the picture up last has been up long enough for another to replace it: the screen's
    /// least time for a generated picture, and for a revealed one the time it was asked to hold
    /// (an explicit short hold is the caller's own request and is not stretched).
    fn shown_by(&self) -> Option<Instant> {
        self.last_shown.map(|shown| {
            if self.reveal_shown == Some(shown) {
                shown
            } else {
                shown + self.minimum_shown
            }
        })
    }

    /// Whether a revealed picture is queued and not yet up: pictures that are not reveals wait
    /// for it, so a sequence of reveals is never broken into.
    fn reveals_pending(&mut self) -> bool {
        // Tickets given up without being served are skipped.
        while self.reveal_abandoned.contains(&self.reveal_serving) {
            self.reveal_serving += 1;
        }
        self.reveal_serving < self.reveal_next
    }
}

pub(in crate::persona) type SharedScreen = Arc<Mutex<Screen>>;

/// Looks at the screen under its lock with `look` until it answers, sleeping between looks for
/// the wait it names, with the lock let go: the one loop every claim on the screen waits in.
async fn wait_on_screen<T>(
    screen: &SharedScreen,
    mut look: impl FnMut(&mut Screen, Instant) -> ControlFlow<T, Duration>,
) -> T {
    loop {
        let wait = {
            let mut state = screen.lock().unwrap_or_else(PoisonError::into_inner);
            match look(&mut state, Instant::now()) {
                ControlFlow::Break(answer) => return answer,
                ControlFlow::Continue(wait) => wait,
            }
        };
        tokio::time::sleep(wait).await;
    }
}

/// The wait until `free_at` while it is still ahead of `now`; none once the screen is free.
fn wait_until(free_at: Option<Instant>, now: Instant) -> Option<Duration> {
    free_at.filter(|free| *free > now).map(|free| free - now)
}

/// Waits until a new picture may go up and claims the screen for it: the screen's least time after
/// the last picture and, when `respect_hold`, not while an insert holds it. The claim marks the
/// picture as up now and holds the screen for `hold` (an insert) or releases it, under one lock,
/// so two frames never pass together.
pub(in crate::persona) async fn claim_screen(
    screen: &SharedScreen,
    respect_hold: bool,
    hold: Option<Duration>,
) {
    wait_on_screen(screen, |state, now| {
        if state.reveals_pending() {
            return ControlFlow::Continue(ROOM_QUEUE_LOOK);
        }
        let shown_by = state.shown_by();
        let free_at = if respect_hold {
            shown_by.max(state.held_until)
        } else {
            shown_by
        };
        if let Some(wait) = wait_until(free_at, now) {
            return ControlFlow::Continue(wait);
        }
        state.last_shown = Some(now);
        state.held_until = hold.map(|held| now + held);
        ControlFlow::Break(())
    })
    .await;
}

/// Claims the screen for the room coming back after the insert that went up at `insert_shown`, as
/// `claim_screen` does without the hold, unless another picture went up after the insert (a room
/// frame that waited out the hold): then the screen stays that picture's, and `false` is answered,
/// so the room is never put back over a newer frame.
pub(in crate::persona) async fn claim_after_insert(
    screen: &SharedScreen,
    insert_shown: Instant,
) -> bool {
    wait_on_screen(screen, |state, now| {
        if state.last_shown.is_some_and(|shown| shown > insert_shown) {
            return ControlFlow::Break(false);
        }
        let shown_by = state.shown_by();
        if let Some(wait) = wait_until(shown_by, now) {
            return ControlFlow::Continue(wait);
        }
        state.last_shown = Some(now);
        state.held_until = None;
        ControlFlow::Break(true)
    })
    .await
}

/// A room plate waiting for its slot: however its claim ends, even with its frame aborted
/// mid-wait, it leaves the waiting plates, so it never holds back a newer one.
struct Waiting<'a> {
    screen: &'a SharedScreen,
    number: u32,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.screen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .room_ready
            .retain(|ready| *ready != self.number);
    }
}

/// How many finished room plates may wait for slots at once: the oldest of more gives way, so the
/// screen never runs far behind the talk.
const ROOM_QUEUE: usize = 2;
/// How soon a plate waiting behind an older one looks again, once a slot is free.
const ROOM_QUEUE_LOOK: Duration = Duration::from_millis(100);

/// Waits for the slot of room frame `number` and claims the screen for it, or answers `false`
/// when it is overtaken. Plates finished together go up one slot apart, the oldest first (dungeon
/// run 12: when only the newest of three ready ones went up, the other two were thrown away and
/// the next slot had nothing, an 89 s gap), and one with `ROOM_QUEUE` newer ones waiting gives
/// way. A plate finished after a newer one went up still takes a slot: making times spread from
/// 90 to 220 s, and dropping every older one a fast plate passed left the screen unchanged for
/// 171 s (dungeon run 10). A slot comes `room_every` after the last room plate went up, never
/// while an insert holds the screen and never before the last picture has been up the screen's
/// least time. A plate older than a line-cued one already up never goes up: it shows the talk
/// before the change.
pub(in crate::persona) async fn claim_room(screen: &SharedScreen, number: u32, cued: bool) -> bool {
    screen
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .room_ready
        .push(number);
    let _waiting = Waiting { screen, number };
    wait_on_screen(screen, |state, now| {
        let newer_waiting = state
            .room_ready
            .iter()
            .filter(|ready| **ready > number)
            .count();
        let overtaken = newer_waiting >= ROOM_QUEUE
            || state.cued_up.is_some_and(|up| up > number)
            || state.declared.as_ref().is_some_and(|(at, _)| *at > number);
        if overtaken {
            state.room_ready.retain(|ready| *ready != number);
            return ControlFlow::Break(false);
        }
        if state.reveals_pending() {
            return ControlFlow::Continue(ROOM_QUEUE_LOOK);
        }
        let free_at = [
            state.shown_by(),
            state.held_until,
            state.last_room.map(|(_, up)| up + state.room_every),
        ]
        .into_iter()
        .flatten()
        .max();
        if let Some(wait) = wait_until(free_at, now) {
            return ControlFlow::Continue(wait);
        }
        // An older plate waiting takes this slot; this one a later one.
        if state.room_ready.iter().any(|ready| *ready < number) {
            return ControlFlow::Continue(ROOM_QUEUE_LOOK);
        }
        state.last_shown = Some(now);
        state.held_until = None;
        state.last_room = Some((number, now));
        if cued {
            state.cued_up = state.cued_up.max(Some(number));
        }
        state.room_ready.retain(|ready| *ready != number);
        ControlFlow::Break(true)
    })
    .await
}

/// Records that frame `number`, `name`, is a declaration (an emergency plate). Every room plate
/// started before it that waits for its slot gives up its place at once, so it holds back no newer
/// one; one still being made is dropped when it is made. Answers how many waiting plates gave up.
pub(in crate::persona) fn begin_declaration(
    screen: &SharedScreen,
    number: u32,
    name: &str,
) -> usize {
    let mut state = screen.lock().unwrap_or_else(PoisonError::into_inner);
    state.declared = Some((number, name.to_owned()));
    let before = state.room_ready.len();
    state.room_ready.retain(|ready| *ready > number);
    before - state.room_ready.len()
}

/// The name of the declared plate that supersedes room frame `number`, when one does: a
/// declaration made after the frame started.
pub(in crate::persona) fn superseded_by(screen: &SharedScreen, number: u32) -> Option<String> {
    screen
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .declared
        .as_ref()
        .filter(|(at, _)| *at > number)
        .map(|(_, name)| name.clone())
}

/// Claims the screen for the emergency plate `number`, or answers `false` when a newer declaration
/// took its place. It waits for no slot and for no insert's hold, nor for the plates ahead of it:
/// only the least time the picture before it stays up (so nothing flickers faster than it can be
/// followed). Once up it holds the screen for `hold`, and the next room plate's slot counts from
/// it.
pub(in crate::persona) async fn claim_declared(
    screen: &SharedScreen,
    number: u32,
    hold: Duration,
) -> bool {
    wait_on_screen(screen, |state, now| {
        if state.declared.as_ref().is_some_and(|(at, _)| *at > number) {
            return ControlFlow::Break(false);
        }
        // A revealed picture, and the ones queued behind it, are shown their whole requested time
        // first: the emergency plate takes its turn after them.
        if state.reveals_pending() {
            return ControlFlow::Continue(ROOM_QUEUE_LOOK);
        }
        let shown_by = state.shown_by().max(state.reveal_until);
        if let Some(wait) = wait_until(shown_by, now) {
            return ControlFlow::Continue(wait);
        }
        state.last_shown = Some(now);
        state.held_until = Some(now + hold);
        state.last_room = Some((number, now));
        ControlFlow::Break(true)
    })
    .await
}

/// A place in the sequence of revealed pictures. A ticket given up without being served (its
/// frame aborted) is skipped, so it never holds back the ones behind it.
pub(in crate::persona) struct RevealTicket {
    screen: SharedScreen,
    number: u64,
    served: bool,
    /// How many revealed pictures were up or queued ahead of this one when it was given.
    pub behind: usize,
}

impl Drop for RevealTicket {
    fn drop(&mut self) {
        if !self.served {
            let mut state = self.screen.lock().unwrap_or_else(PoisonError::into_inner);
            state.reveal_abandoned.push(self.number);
        }
    }
}

/// Takes the next place in the sequence of revealed pictures. Every one asked for is taken, however
/// many are up or queued already: a place is a number and one waiting task, and the sequence shows
/// each in order for its whole hold, so the queue is bounded by what the runner sends.
pub(in crate::persona) fn queue_reveal(screen: &SharedScreen) -> RevealTicket {
    let mut state = screen.lock().unwrap_or_else(PoisonError::into_inner);
    state.reveals_pending();
    let queued = usize::try_from(state.reveal_next - state.reveal_serving).unwrap_or(usize::MAX);
    let up = usize::from(
        state
            .reveal_until
            .is_some_and(|until| until > Instant::now()),
    );
    let behind = queued + up;
    let number = state.reveal_next;
    state.reveal_next += 1;
    RevealTicket {
        screen: Arc::clone(screen),
        number,
        served: false,
        behind,
    }
}

/// Claims the screen for a revealed picture in its turn, then shows it at once: it waits for the
/// revealed pictures before it to hold their whole requested time (a sequence, never one
/// displacing another), for no slot, no insert's hold and no plate ahead of it, and, when the
/// picture before it is a generated one, for the least time that stays up (nothing changes faster
/// than a person can follow); a revealed picture's own hold is its requested time, however short.
/// It holds the screen for `hold`. It is no new picture of the talk, so it touches neither the
/// room plates' slots nor the plates waiting: they wait out the sequence and are shown after it.
pub(in crate::persona) async fn claim_reveal(
    screen: &SharedScreen,
    ticket: &mut RevealTicket,
    hold: Duration,
) {
    let number = ticket.number;
    wait_on_screen(screen, |state, now| {
        state.reveals_pending();
        if state.reveal_serving != number {
            return ControlFlow::Continue(ROOM_QUEUE_LOOK);
        }
        let free_at = state.shown_by().max(state.reveal_until);
        if let Some(wait) = wait_until(free_at, now) {
            return ControlFlow::Continue(wait);
        }
        state.last_shown = Some(now);
        state.reveal_shown = Some(now);
        state.reveal_until = Some(now + hold);
        state.held_until = Some(now + hold);
        state.reveal_serving += 1;
        ControlFlow::Break(())
    })
    .await;
    ticket.served = true;
}

/// Claims the screen for the room coming back after the revealed picture that went up at
/// `reveal_shown`, as `claim_after_insert` does, but without the least time a generated picture
/// stays up: the picture was up its whole requested hold, which is what was asked. A newer picture
/// that went up meanwhile (the next of the sequence) keeps the screen, and `false` is answered.
pub(in crate::persona) async fn claim_after_reveal(
    screen: &SharedScreen,
    reveal_shown: Instant,
) -> bool {
    wait_on_screen(screen, |state, now| {
        if state.last_shown.is_some_and(|shown| shown > reveal_shown) || state.reveals_pending() {
            return ControlFlow::Break(false);
        }
        if let Some(wait) = wait_until(state.reveal_until, now) {
            return ControlFlow::Continue(wait);
        }
        state.last_shown = Some(now);
        state.held_until = None;
        ControlFlow::Break(true)
    })
    .await
}

/// Waits for the screen as `turn` asks: an emergency plate takes it at once, a room plate waits
/// for its slot. `false`: it was overtaken or superseded.
pub(super) async fn claim(turn: &RoomTurn) -> bool {
    match turn.emergency {
        Some(hold) => claim_declared(&turn.screen, turn.number, hold).await,
        None => claim_room(&turn.screen, turn.number, turn.cued).await,
    }
}

/// The room frame `name` made but not shown: a declaration made after it started superseded it,
/// else a newer plate took its slot.
pub(in crate::persona) fn not_shown(
    turn: &RoomTurn,
    name: &str,
    own_cast: bool,
    making: Option<Duration>,
) -> Shown {
    match superseded_by(&turn.screen, turn.number) {
        Some(by) => Shown {
            summary: format!("plate {name}: made, not shown, superseded by {by}"),
            own_cast,
            captioned: None,
            on_screen: false,
            dropped: Some(DroppedWhy::Superseded),
            making,
        },
        None => overtaken(name, own_cast, making),
    }
}

/// The frame `name` made but not shown, as a newer one took its slot.
fn overtaken(name: &str, own_cast: bool, making: Option<Duration>) -> Shown {
    Shown {
        summary: format!("plate {name}: made, not shown, as a newer plate took its slot"),
        own_cast,
        captioned: None,
        on_screen: false,
        dropped: Some(DroppedWhy::Overtaken),
        making,
    }
}
