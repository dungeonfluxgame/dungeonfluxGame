//! Who is at the table now: a seat is seen whenever its phone calls a seat route (`SeatCaller`),
//! and a seat not seen for `AWAY_AFTER_MS` is away.
//!
//! The book keeps when each seat was last seen, written at most once every `SEEN_EVERY_MS` so a
//! polling phone does not rewrite the file on every poll. While the lobby gathers, an away seat
//! leaves the lobby machine (`sweep`): it is not counted for the party's readiness, a Start leaves
//! it out of the day's party (`DF_RUN_PLAYERS`), and the other phones list it as away (`present`
//! false). It keeps its seat in the book, so its key comes back to it: the next seat route it calls
//! seats it again (`seen`), as a restart's rejoin does.
//!
//! Once the game has started, nobody leaves the table for being away for a short while, but a
//! player who taps Leave (`leave_play`) or stays away `LEAVE_AFTER` has left the game: the seat's
//! pending roll is withdrawn (`CHECK roll_withdrawn reason=seat_left`), its asks and unread lines
//! are dropped, and a `Left` entry waits in its inbox for the runner, who writes the hero out.
//! Nothing answers or rolls for the player, and the seat stays reserved: the player returns by
//! being seen again, or by rejoining after a tap (`returned`).
//!
//! Lines: `SEAT away seat=` once when a seat goes away, `SEAT back seat=` when it is seen again;
//! in play `SEAT left_play seat= reason=idle|tap` and `SEAT returned_play seat=`.

use std::collections::BTreeSet;

use df_table::lobby::LobbyAction;
use df_table::ports::Clock;

use super::book::{Book, Books};
use super::key::KeyHash;
use super::request::SeatError;
use super::table::{self, ActionResult};
use crate::limits::LEAVE_AFTER;
use crate::observe::WallClock;
use crate::state::AppState;

/// How long a seat may go unseen before it is away: two minutes.
pub(crate) const AWAY_AFTER_MS: u64 = 2 * 60 * 1_000;
/// What a phone shows a seat whose player left the game (a word from the table).
const LEFT_NOTICE: &str = "You left the game. Open it again to come back.";
/// What a phone shows a seat whose player came back.
const RETURNED_NOTICE: &str = "You are back at the table.";

/// The least time between two writes of when a seat was last seen.
pub(crate) const SEEN_EVERY_MS: u64 = 5_000;

/// Whether a seat last seen at `last_seen_ms` is away at `now_ms`.
pub(crate) fn is_away(last_seen_ms: u64, now_ms: u64) -> bool {
    now_ms.saturating_sub(last_seen_ms) >= AWAY_AFTER_MS
}

impl Books {
    /// Notes that the player at `key` was seen at `now_ms`, unless they were noted less than
    /// `SEEN_EVERY_MS` before: whether the book changed.
    pub(crate) fn seen(&mut self, key: &KeyHash, now_ms: u64) -> bool {
        let fresh = self
            .seat_of(key)
            .is_some_and(|record| now_ms.saturating_sub(record.last_seen_ms) < SEEN_EVERY_MS);
        !fresh && self.touch(key, now_ms)
    }
}

/// Why a seat's player left the game in play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeftBecause {
    /// Away for `LEAVE_AFTER`.
    Idle,
    /// Tapped Leave.
    Tap,
}

impl LeftBecause {
    fn key(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Tap => "tap",
        }
    }
}

/// The seats away now, and the change since the last look: each seat that went away, and each
/// that came back; and the seats whose players left the game.
#[derive(Debug, Default)]
pub(crate) struct Presence {
    away: BTreeSet<u64>,
    /// The seats away for `LEAVE_AFTER` or whose player tapped Leave.
    left: BTreeSet<u64>,
    /// The seats whose player tapped Leave: they stay left until the player rejoins.
    tapped: BTreeSet<u64>,
}

impl Presence {
    /// Marks the seats of `last_seen` (seat, last seen) away or present at `now_ms`; the seats
    /// that went away and those that came back since the last call.
    pub(crate) fn update(&mut self, last_seen: &[(u64, u64)], now_ms: u64) -> (Vec<u64>, Vec<u64>) {
        let (mut gone, mut back) = (Vec::new(), Vec::new());
        for (seat, seen_ms) in last_seen {
            if is_away(*seen_ms, now_ms) {
                if self.away.insert(*seat) {
                    gone.push(*seat);
                }
            } else if self.away.remove(seat) {
                back.push(*seat);
            }
        }
        // A seat the book no longer holds is forgotten.
        self.away
            .retain(|seat| last_seen.iter().any(|(held, _)| held == seat));
        (gone, back)
    }

    /// Marks the seats of `last_seen` away for `LEAVE_AFTER` as left; the seats that left and
    /// those seen again since the last call (a seat that tapped Leave stays left).
    pub(crate) fn update_left(
        &mut self,
        last_seen: &[(u64, u64)],
        now_ms: u64,
    ) -> (Vec<u64>, Vec<u64>) {
        let leave_after_ms = u64::try_from(LEAVE_AFTER.as_millis()).unwrap_or(u64::MAX);
        let (mut left, mut returned) = (Vec::new(), Vec::new());
        for (seat, seen_ms) in last_seen {
            if now_ms.saturating_sub(*seen_ms) >= leave_after_ms {
                if self.left.insert(*seat) {
                    left.push(*seat);
                }
            } else if !self.tapped.contains(seat) && self.left.remove(seat) {
                returned.push(*seat);
            }
        }
        self.left
            .retain(|seat| last_seen.iter().any(|(held, _)| held == seat));
        self.tapped.retain(|seat| self.left.contains(seat));
        (left, returned)
    }

    /// Whether the player of `seat` has left the game and not come back.
    pub(crate) fn has_left(&self, seat: u64) -> bool {
        self.left.contains(&seat)
    }

    /// The player of `seat` tapped Leave in play: whether the seat was not left before.
    fn tap_leave(&mut self, seat: u64) -> bool {
        self.tapped.insert(seat);
        self.left.insert(seat)
    }

    /// `change` of `seat` was taken but not done (it failed, or the sweep or tap doing it was
    /// stopped at an `.await`): it is given back, so the next look finds it again (or, for a tap,
    /// the next tap is a new one).
    fn give_back(&mut self, change: Change, seat: u64) {
        match change {
            Change::Gone => {
                self.away.remove(&seat);
            }
            Change::Back => {
                self.away.insert(seat);
            }
            Change::Left => {
                self.left.remove(&seat);
            }
            Change::Returned => {
                self.left.insert(seat);
            }
            Change::Tap => {
                self.tapped.remove(&seat);
                self.left.remove(&seat);
            }
        }
    }

    /// The table gathers again: nobody stays left for a tap of an earlier day.
    fn settle_lobby(&mut self) {
        self.tapped.clear();
    }

    /// The player of `seat` rejoined: whether the seat was left.
    fn rejoin(&mut self, seat: u64) -> bool {
        self.tapped.remove(&seat);
        self.left.remove(&seat)
    }

    /// Whether `seat` has left the active game (tapped Leave or away past `LEAVE_AFTER`).
    pub(crate) fn is_left(&self, seat: u64) -> bool {
        self.left.contains(&seat) || self.tapped.contains(&seat)
    }
}

/// A change of one seat's presence, taken from the presence book by a look or a tap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// It went away while the lobby gathers.
    Gone,
    /// It came back.
    Back,
    /// Its player left the game (away for `LEAVE_AFTER`).
    Left,
    /// Its player returned to the game.
    Returned,
    /// Its player tapped Leave in play.
    Tap,
}

impl Change {
    /// The closed key of the change, for the `SEAT presence_retry` line.
    fn key(self) -> &'static str {
        match self {
            Self::Gone => "away",
            Self::Back => "back",
            Self::Left => "left",
            Self::Returned => "returned",
            Self::Tap => "tap",
        }
    }
}

/// The changes taken from the presence book whose effects are not done yet, in order. A change is
/// consumed only together with its effect (`done`); one that failed is given back at once
/// (`failed`), and whatever is left when the holder stops early (the request doing it was cut off
/// at its deadline, so its future was dropped at an `.await`) is given back as it drops, so the
/// next look finds it again and no seat is stranded.
struct Taken<'state> {
    state: &'state AppState,
    changes: std::collections::VecDeque<(Change, u64)>,
}

impl<'state> Taken<'state> {
    fn new(state: &'state AppState, changes: impl IntoIterator<Item = (Change, u64)>) -> Self {
        Self {
            state,
            changes: changes.into_iter().collect(),
        }
    }

    /// The next change to do; it stays taken (given back if the holder stops) until `done` or
    /// `failed`.
    fn next(&self) -> Option<(Change, u64)> {
        self.changes.front().copied()
    }

    /// The next change's effect was done: it is consumed.
    fn done(&mut self) {
        self.changes.pop_front();
    }

    /// The next change's effect could not be done: it is given back now, with one `SEAT
    /// presence_retry` line.
    fn failed(&mut self, error: &SeatError) {
        if let Some((change, seat)) = self.changes.pop_front() {
            self.state.seats().presence().give_back(change, seat);
            self.state.record_line(format!(
                "SEAT presence_retry seat={seat} change={} error={}",
                change.key(),
                error.key()
            ));
        }
    }
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        if self.changes.is_empty() {
            return;
        }
        let mut presence = self.state.seats().presence();
        for (change, seat) in self.changes.drain(..) {
            presence.give_back(change, seat);
        }
    }
}

/// Notes that the phone at `key` was seen at `now_ms` (written to the book at most every
/// `SEEN_EVERY_MS`), and seats it at the table again when it had gone away while the lobby
/// gathered. One `SEAT back seat=` line when it comes back.
pub(crate) async fn seen(state: &AppState, key: &KeyHash, now_ms: u64) -> Result<(), SeatError> {
    let mut open = state.seats().open().await?;
    if !open.books().seen(key, now_ms) {
        return Ok(());
    }
    open.save(Book::Seats).await?;
    drop(open);
    sweep(state, now_ms).await?;
    // A phone at work elsewhere (the look studio) keeps the TV lobby up to date too.
    super::lobby::show(state).await;
    Ok(())
}

/// The player of `seat` taps Leave in play: they have left the game. The seat stays in the book.
pub(crate) async fn leave_play(state: &AppState, seat: u64, now_ms: u64) -> Result<(), SeatError> {
    if !state.seats().presence().tap_leave(seat) {
        return Ok(());
    }
    // Not done (refused, or stopped at an `.await`): the tap is given back, so the phone's next
    // tap is the one that leaves.
    let mut taken = Taken::new(state, [(Change::Tap, seat)]);
    match left_play(state, seat, LeftBecause::Tap, now_ms).await {
        Ok(()) => {
            taken.done();
            Ok(())
        }
        Err(error) => {
            taken.failed(&error);
            Err(error)
        }
    }
}

/// The player of `seat` rejoined (its key came back): when they had left the game, they are back.
pub(crate) fn returned(state: &AppState, seat: u64) {
    if state.seats().presence().rejoin(seat) {
        back_in_play(state, seat);
    }
}

fn back_in_play(state: &AppState, seat: u64) {
    state.record_line(format!("SEAT returned_play seat={seat}"));
    state.seats().talk().note(seat, RETURNED_NOTICE);
}

/// The player of `seat` left the game: when the game is on, its pending roll is withdrawn, its
/// asks and unread lines are dropped, and the runner is told through the seat's inbox.
async fn left_play(
    state: &AppState,
    seat: u64,
    because: LeftBecause,
    now_ms: u64,
) -> Result<(), SeatError> {
    let view = table::authoritative(state.engine()?, seat).await?;
    if table::is_gathering(&view) {
        return Ok(());
    }
    state.record_line(format!(
        "SEAT left_play seat={seat} reason={} at_ms={now_ms}",
        because.key()
    ));
    crate::persona::check::withdraw_pending_roll(state, seat);
    state.seats().withdraw(seat, LEFT_NOTICE);
    Ok(())
}

/// As [`sweep`], at the host's clock now.
pub(crate) async fn sweep_now(state: &AppState) -> Result<(), SeatError> {
    sweep(state, WallClock.now_ms()).await
}

/// Looks at who is away at `now_ms`: each seat that went away leaves the lobby machine while the
/// table gathers (it keeps its seat in the book), and each that came back is seated again. One
/// `SEAT away seat=` or `SEAT back seat=` line for each change.
pub(crate) async fn sweep(state: &AppState, now_ms: u64) -> Result<(), SeatError> {
    let last_seen: Vec<(u64, u64)> = state
        .seats()
        .open()
        .await?
        .books()
        .records()
        .iter()
        .map(|record| (record.seat, record.last_seen_ms))
        .collect();
    if last_seen.is_empty() {
        state.seats().presence().update(&last_seen, now_ms);
        state.seats().presence().update_left(&last_seen, now_ms);
        return Ok(());
    }
    let engine = state.engine()?;
    // Each seat's change is done on its own, and a change that could not be done (the seat is
    // held or revoked right now, or the table is busy) is given back to the presence book, so the
    // next look finds it again: a transition is consumed only together with the effect that did
    // it (`Taken`), also when this sweep is stopped part way, and one seat's refusal never stops
    // the others'.
    let mut taken = {
        let mut presence = state.seats().presence();
        let (gone, back) = presence.update(&last_seen, now_ms);
        let (left, returned) = presence.update_left(&last_seen, now_ms);
        let changes = (left.into_iter().map(|seat| (Change::Left, seat)))
            .chain(returned.into_iter().map(|seat| (Change::Returned, seat)))
            .chain(gone.into_iter().map(|seat| (Change::Gone, seat)))
            .chain(back.into_iter().map(|seat| (Change::Back, seat)))
            .collect::<Vec<_>>();
        drop(presence);
        Taken::new(state, changes)
    };
    while let Some((change, seat)) = taken.next() {
        let done = match change {
            Change::Left => left_play(state, seat, LeftBecause::Idle, now_ms).await,
            Change::Returned => table::authoritative(engine, seat).await.map(|view| {
                if !table::is_gathering(&view) {
                    back_in_play(state, seat);
                }
            }),
            Change::Gone => {
                state.record_line(format!("SEAT away seat={seat}"));
                away(state, seat).await
            }
            Change::Back => {
                state.record_line(format!("SEAT back seat={seat}"));
                back_at_table(state, seat).await
            }
            // A look takes no tap: taps are `leave_play`'s.
            Change::Tap => Ok(()),
        };
        match done {
            Ok(()) => taken.done(),
            Err(error) => taken.failed(&error),
        }
    }
    // A table gathering again (the day ended) forgets who tapped Leave in the day.
    if let Some((seat, _)) = last_seen.first()
        && let Ok(view) = table::authoritative(engine, *seat).await
        && table::is_gathering(&view)
    {
        state.seats().presence().settle_lobby();
    }
    Ok(())
}

/// A seat that went away leaves the lobby machine while the table gathers. A Leave the table did
/// not apply is not done (`not_applied`): the change is given back, and the next look reads the
/// seat again.
async fn away(state: &AppState, seat: u64) -> Result<(), SeatError> {
    let engine = state.engine()?;
    let view = table::authoritative(engine, seat).await?;
    if table::is_gathering(&view)
        && table::is_seated(&view)
        && table::act(engine, seat, LobbyAction::Leave).await? != ActionResult::Applied
    {
        return Err(SeatError::NotApplied);
    }
    Ok(())
}

/// A seat that came back is seated again while the table gathers.
async fn back_at_table(state: &AppState, seat: u64) -> Result<(), SeatError> {
    let engine = state.engine()?;
    let view = table::authoritative(engine, seat).await?;
    if table::is_gathering(&view) {
        table::sit_down_held(engine, seat).await?;
    }
    Ok(())
}

#[cfg(test)]
mod presence_tests;
