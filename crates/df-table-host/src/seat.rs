//! Seats for phones: who a phone is and which seat it holds, from the room to the table and back
//! (`planning/phone-and-creation.md` P1, "Who is playing" and "Getting heroes back").
//!
//! A phone keeps a random 256-bit seat key (REF-046) and sends it only in
//! `path::SEAT_KEY_HEADER`; the host keeps its SHA-256 hash (`key`) and never logs either. The
//! seat book (`book`) maps the hash to a seat of the table (1 to six, REF-062), the kind of player
//! and their name; it is a file in the playground's directory, so a phone comes back to its seat
//! after a refresh or a host restart. A guest names themselves; a friend picks a profile of the
//! friends book and waits for the host to approve it (`players approve`); signing in to one's own
//! account is refused `accounts_not_available` on the dev host. The phone never decides its seat
//! or kind: every seat comes from the key, never from a body. A new way in carries the room code
//! the TV lobby shows (`room`); a key that holds a seat comes back without it.
//!
//! Joining, readying and leaving go through the lobby machine as that seat, through the wire
//! intent's one path (`table`). The routes (`routes`) answer the phone on the player listener and
//! the loopback listener, and the dev routes and verbs (`players ...`, `cli`) manage friends,
//! approvals, seats and sample heroes. Every step is one `SEAT` line: `hello`, `join_requested`,
//! `approved`, `refused`, `seated`, `rejoined`, `left`.

pub(crate) mod adventure;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub(crate) mod book;
#[cfg(feature = "dev-surfaces")]
pub mod cli;
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) mod cli;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub(crate) mod key;
pub(crate) mod live_state;
pub(crate) mod lobby;
pub(crate) mod passport;
pub(crate) mod presence;
pub mod request;
pub(crate) mod room;
#[cfg(feature = "dev-surfaces")]
pub mod routes;
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) mod routes;
pub(crate) mod saves;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
#[cfg(feature = "dev-surfaces")]
pub mod scenario;
#[cfg(not(feature = "dev-surfaces"))]
#[allow(dead_code, unused_imports, reason = "developer-only code")]
pub(crate) mod scenario;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub(crate) mod story_scenario;
pub(crate) mod table;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub(crate) mod talk;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;

use df_table::ports::Clock;

use self::book::{Book, Books, write_book};
use self::lobby::LobbyShown;
use self::presence::Presence;
use self::request::SeatError;
use self::room::{Missed, RoomDoor};
use self::scenario::Scenario;
use self::talk::{CastNote, InboxEntry, SeatTalk};
use crate::blocking::run_blocking;
use crate::io_cause::IoCause;
use crate::observe::WallClock;

/// How long after a runner last asked an inbox its entries a cast still has a consumer: longer than
/// a runner's longest wait (a minute), so one waiting for the next line counts.
const CAST_CONSUMER_WINDOW_MS: u64 = 120_000;

pub(crate) use self::book::PLAYERS_DIRECTORY;
#[cfg(feature = "dev-surfaces")]
pub use self::cli::{PlayersCommand, parse};
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) use self::cli::{PlayersCommand, parse};

/// What a blocking file task that stopped without an answer is.
fn stopped() -> SeatError {
    SeatError::Storage {
        cause: IoCause::Other,
    }
}

/// The players books behind one lock, read from their files on first use.
pub struct SeatDesk {
    directory: PathBuf,
    books: tokio::sync::Mutex<Option<Books>>,
    /// The asks, the inboxes and the lines heard. Held briefly, never across an `.await`.
    talk: Mutex<SeatTalk>,
    /// Woken when a seat says a line, so a runner waiting for it hears it at once.
    said: Notify,
    /// When a runner last asked each seat's inbox for what waits (`next_line`), in the host's
    /// milliseconds: the proof that something consumes that seat's casts right now. Held briefly.
    inbox_polled_ms: Mutex<BTreeMap<u64, u64>>,
    /// The scenario the table plays when a phone starts the game (`serve --scenario`).
    scenario: OnceLock<Scenario>,
    /// The room code a new phone carries, and the misses from each address. Held briefly.
    door: Mutex<RoomDoor>,
    /// The seat that is the host (`room::host_link`): it follows the seat, not the phone, and is
    /// none until a phone claims it (`PLAY_SEAT_HOST`). Held briefly, never across an `.await`.
    host: Mutex<Option<u64>>,
    /// What the host's New adventure chooser has picked (`adventure`). Held briefly, never across
    /// an `.await`.
    adventure: Mutex<adventure::Adventure>,
    /// The seats away now (`presence`). Held briefly, never across an `.await`.
    presence: Mutex<Presence>,
    /// The TV lobby as last put up (`lobby`). Held briefly, never across an `.await`.
    lobby: Mutex<LobbyShown>,
    /// The save id of the running story adventure (auto-saved after each turn and on Pause & Save).
    active_save_id: Mutex<Option<String>>,
    /// The latest runner flow state checkpointed by `development/market-thread.sh`.
    runner_state: Mutex<Option<saves::RunnerResumeState>>,
}

/// What a claim of the host seat came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostTake {
    /// The seat is the host now; there was none.
    Claimed,
    /// The seat already was the host.
    Already,
    /// Another seat is the host.
    Taken,
}

/// The books, locked, for one route's decision and the writes it makes.
pub(crate) struct OpenBooks<'desk> {
    guard: tokio::sync::MutexGuard<'desk, Option<Books>>,
    directory: &'desk Path,
}

impl SeatDesk {
    /// A desk over the books in `directory` (read when first asked for).
    pub fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            books: tokio::sync::Mutex::new(None),
            talk: Mutex::new(SeatTalk::seeded(WallClock.now_ms())),
            said: Notify::new(),
            inbox_polled_ms: Mutex::new(BTreeMap::new()),
            scenario: OnceLock::new(),
            door: Mutex::new(RoomDoor::new()),
            host: Mutex::new(None),
            adventure: Mutex::new(adventure::Adventure::default()),
            presence: Mutex::new(Presence::default()),
            lobby: Mutex::new(LobbyShown::default()),
            active_save_id: Mutex::new(None),
            runner_state: Mutex::new(None),
        }
    }

    /// Directory holding the seat books (beside `saves/`).
    pub(crate) fn directory(&self) -> &Path {
        &self.directory
    }

    /// Active save id for the story currently running, if any.
    pub(crate) fn active_save_id(&self) -> Option<String> {
        self.active_save_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Sets or clears the active save id for the story currently running.
    pub(crate) fn set_active_save_id(&self, id: Option<String>) {
        *self
            .active_save_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = id;
    }

    /// Latest runner resume checkpoint, if any.
    pub(crate) fn runner_state(&self) -> Option<saves::RunnerResumeState> {
        self.runner_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Replaces or clears the cached runner resume checkpoint.
    pub(crate) fn set_runner_state(&self, state: Option<saves::RunnerResumeState>) {
        *self
            .runner_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = state;
    }

    /// The TV lobby as last put up, locked briefly.
    pub(crate) fn lobby(&self) -> MutexGuard<'_, LobbyShown> {
        self.lobby.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The host's chooser state, locked briefly.
    pub(crate) fn adventure(&self) -> MutexGuard<'_, adventure::Adventure> {
        self.adventure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The seats away now, locked briefly.
    pub(crate) fn presence(&self) -> MutexGuard<'_, Presence> {
        self.presence.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn door(&self) -> MutexGuard<'_, RoomDoor> {
        self.door.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The room code a new phone carries now.
    pub(crate) fn room_code(&self) -> String {
        self.door().code().to_owned()
    }

    /// Whether the room is private (hiding join code and QR on the TV lobby for streaming).
    pub(crate) fn room_private(&self) -> bool {
        self.door().is_private()
    }

    /// Sets whether the room is private (hiding join code and QR on the TV lobby for streaming).
    pub(crate) fn set_room_private(&self, private: bool) -> bool {
        self.door().set_private(private)
    }

    /// The host key of the host link. Never shown on the TV, never logged.
    #[cfg(feature = "dev-surfaces")]
    pub(crate) fn host_key(&self) -> String {
        self.door().host_key().to_owned()
    }

    /// Whether `typed` is the host key, from `address`, counted and slowed as a room code is.
    pub(crate) fn check_host_key(&self, address: &str, typed: &str) -> Result<(), Missed> {
        self.door().check_host(address, typed, WallClock.now_ms())
    }

    fn host_slot(&self) -> MutexGuard<'_, Option<u64>> {
        self.host.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The seat that is the host, when a phone has claimed it.
    pub(crate) fn host_seat(&self) -> Option<u64> {
        *self.host_slot()
    }

    /// Makes `seat` the host when none is; one claim at a time.
    pub(crate) fn take_host(&self, seat: u64) -> HostTake {
        let mut host = self.host_slot();
        match *host {
            None => {
                *host = Some(seat);
                HostTake::Claimed
            }
            Some(held) if held == seat => HostTake::Already,
            Some(_) => HostTake::Taken,
        }
    }

    /// The host seat leaves the table: there is no host until a phone claims it again.
    pub(crate) fn release_host(&self, seat: u64) {
        let mut host = self.host_slot();
        if *host == Some(seat) {
            *host = None;
        }
    }

    /// Ensures a valid seated host exists when at least one seat remains: if no host is held (or
    /// the held host seat is no longer in `books`), promotes the earliest-joined (FIFO) remaining
    /// seat and updates `books.set_host_seat`. Returns the newly promoted seat, if any.
    pub(crate) fn promote_fifo_host(&self, books: &mut Books) -> Option<u64> {
        let mut host = self.host_slot();
        if let Some(current) = *host
            && books.record_at(current).is_some()
        {
            return None;
        }
        let next = books
            .records()
            .iter()
            .min_by_key(|record| (record.joined_ms, record.seat))
            .map(|record| record.seat);
        *host = next;
        books.set_host_seat(next);
        next
    }

    /// Claims `seat` as the host when none is, persisting the claim atomically to `seat-book.json`
    /// (`ALPHA-049`) so a host restart keeps the Host claim intact.
    pub(crate) async fn claim_host(&self, seat: u64) -> Result<HostTake, SeatError> {
        let mut open = self.open().await?;
        let outcome = self.take_host(seat);
        if outcome == HostTake::Claimed {
            open.books().set_host_seat(Some(seat));
            if let Err(error) = open.save(Book::Seats).await {
                self.release_host(seat);
                open.books().set_host_seat(None);
                return Err(error);
            }
        }
        Ok(outcome)
    }

    /// Promotes `seat` to host (replacing any existing host) and persists the change atomically to
    /// `seat-book.json`. Returns the previous host seat, if any.
    #[cfg(feature = "dev-surfaces")]
    pub(crate) async fn force_claim_host(&self, seat: u64) -> Result<Option<u64>, SeatError> {
        let mut open = self.open().await?;
        if open.books().record_at(seat).is_none() {
            return Err(SeatError::UnknownSeat { seat });
        }
        let previous = {
            let mut host = self.host_slot();
            host.replace(seat)
        };
        if previous != Some(seat) || open.books().host_seat() != Some(seat) {
            open.books().set_host_seat(Some(seat));
            if let Err(error) = open.save(Book::Seats).await {
                *self.host_slot() = previous;
                open.books().set_host_seat(previous);
                return Err(error);
            }
        }
        Ok(previous)
    }

    /// Imports any cross-session heroes mirrored under the caller's signed-in account directory
    /// into this session's hero library (`ALPHA-051`), saving `heroes.json` when anything changed.
    pub(crate) async fn import_account_heroes(
        &self,
        key: &key::KeyHash,
    ) -> Result<bool, SeatError> {
        let account_id = {
            let mut open = self.open().await?;
            open.books()
                .seat_of(key)
                .and_then(|record| record.account_id.clone())
        };
        let Some(account_id) = account_id.filter(|id| !id.trim().is_empty()) else {
            return Ok(false);
        };
        let directory = self.directory.clone();
        let mirrors = run_blocking(
            move || Ok::<_, SeatError>(book::load_account_hero_mirrors(&directory, &account_id)),
            stopped(),
        )
        .await?;
        if mirrors.is_empty() {
            return Ok(false);
        }
        let mut open = self.open().await?;
        let changed = open.books().merge_account_mirrors(key, mirrors)?;
        if changed {
            open.save(Book::Heroes).await?;
        }
        Ok(changed)
    }

    /// A new room code: the table's lobby opens again.
    pub(crate) fn renew_code(&self) {
        self.door().renew();
    }

    /// Whether `typed` is the room code, from `address`; a miss says how long its answer waits.
    pub(crate) fn check_code(&self, address: &str, typed: &str) -> Result<(), Missed> {
        self.door().check(address, typed, WallClock.now_ms())
    }

    /// Names the scenario the table plays when a phone starts the game. A second call keeps the
    /// first: the host has one table.
    pub fn set_scenario(&self, scenario: Scenario) {
        // The first call wins; serving starts once.
        let _ = self.scenario.set(scenario);
    }

    pub(crate) fn scenario(&self) -> Option<&Scenario> {
        self.scenario.get()
    }

    /// The asks, the inboxes and the lines heard, locked briefly.
    pub(crate) fn talk(&self) -> MutexGuard<'_, SeatTalk> {
        self.talk.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes a line the table heard: a character's spoken line (`speaker` is its id) or the
    /// narrator's (`None`).
    pub(crate) fn hear(&self, speaker: Option<&str>, text: &str) {
        self.talk().hear(speaker, text);
    }

    /// Takes `text` as `seat`'s answer to what it is asked, and wakes a runner waiting for it.
    pub(crate) fn say(&self, seat: u64, line: talk::Line) -> Result<Option<u64>, SeatError> {
        let ask = self.talk().say(seat, line, WallClock.now_ms())?;
        self.said.notify_waiters();
        Ok(ask)
    }

    /// Takes a map-travel line for `seat`, keeping `place_id` out-of-band so player-facing Talk
    /// lines and TV speech bubbles never expose `[place_id=...]` (`V-UI04`).
    pub(crate) fn say_travel(
        &self,
        seat: u64,
        line: talk::Line,
        place_id: String,
    ) -> Result<Option<u64>, SeatError> {
        let ask =
            self.talk()
                .say_with_travel_place(seat, line, Some(place_id), WallClock.now_ms())?;
        self.said.notify_waiters();
        Ok(ask)
    }

    /// Wakes any runner waiting on a seat's inbox.
    pub(crate) fn notify_said(&self) {
        self.said.notify_waiters();
    }

    /// The player of `seat` left the game: drops what the seat was asked and its unread lines,
    /// puts a `Left` entry in its inbox and wakes a runner waiting for it.
    pub(crate) fn withdraw(&self, seat: u64, notice: &str) {
        self.talk().leave(seat, notice, WallClock.now_ms());
        self.said.notify_waiters();
    }

    /// Notes that a runner asked the inboxes of `seats` just now.
    fn note_inbox_polled(&self, seats: &[u64]) {
        let now = WallClock.now_ms();
        let mut polled = self
            .inbox_polled_ms
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for seat in seats {
            polled.insert(*seat, now);
        }
    }

    /// Whether something consumes a cast of `seat` now: a runner asked an inbox for its entries
    /// within `CAST_CONSUMER_WINDOW_MS` (a runner's longest wait is a minute), and the seat's inbox
    /// has room, so nothing queued is forgotten. Read at the moment of the cast, never compiled in.
    pub(crate) fn cast_consumer_ready(&self, seat: u64) -> bool {
        let polled = self
            .inbox_polled_ms
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&seat)
            .copied()
            .unwrap_or(0);
        polled != 0
            && WallClock.now_ms().saturating_sub(polled) <= CAST_CONSUMER_WINDOW_MS
            && self.talk().inbox_has_room(seat)
    }

    /// Puts the spell `note` `seat`'s hero cast in its inbox, and wakes a runner waiting for it.
    pub(crate) fn cast(&self, seat: u64, note: CastNote) {
        self.talk().cast(seat, note, WallClock.now_ms());
        self.said.notify_waiters();
    }

    /// The next entry of one of `seats` (the oldest waiting), with its seat, waiting up to
    /// `patience` for one; `None` when none came.
    pub(crate) async fn next_line(
        &self,
        seats: &[u64],
        patience: Duration,
    ) -> Option<(u64, InboxEntry)> {
        let deadline = tokio::time::Instant::now() + patience;
        loop {
            self.note_inbox_polled(seats);
            // Made before looking, so a line said between the look and the wait still wakes it.
            let said = self.said.notified();
            if let Some(line) = self.talk().take_line(seats) {
                return Some(line);
            }
            if tokio::time::timeout_at(deadline, said).await.is_err() {
                return None;
            }
        }
    }

    /// Locks the books, reading them from their files the first time. A file that cannot be read
    /// is refused `Storage` and nothing is cached, so the next call reads again.
    ///
    /// The lock is held across the work of a route (the engine's join and the file write), so two
    /// phones never take one seat. If a request is dropped mid-way, what it already did stays:
    /// a seat the engine took with no book entry is passed over by the next allocation
    /// (`table::take_free_seat`), and a book changed in memory is written by the next change.
    pub(crate) async fn open(&self) -> Result<OpenBooks<'_>, SeatError> {
        let mut guard = self.books.lock().await;
        if guard.is_none() {
            let directory = self.directory.clone();
            let mut loaded = run_blocking(move || Books::load(&directory), stopped()).await?;
            let mut host = self.host_slot();
            if let Some(in_memory) = *host {
                if loaded.record_at(in_memory).is_some() {
                    loaded.set_host_seat(Some(in_memory));
                } else {
                    let next = loaded
                        .records()
                        .iter()
                        .min_by_key(|record| (record.joined_ms, record.seat))
                        .map(|record| record.seat);
                    *host = next;
                    loaded.set_host_seat(next);
                }
            } else if let Some(persisted) = loaded.host_seat() {
                *host = Some(persisted);
            } else if !loaded.records().is_empty() {
                let next = loaded
                    .records()
                    .iter()
                    .min_by_key(|record| (record.joined_ms, record.seat))
                    .map(|record| record.seat);
                *host = next;
                loaded.set_host_seat(next);
            }
            *guard = Some(loaded);
        }
        Ok(OpenBooks {
            guard,
            directory: &self.directory,
        })
    }
}

impl OpenBooks<'_> {
    pub(crate) fn books(&mut self) -> &mut Books {
        // `open` filled the slot before handing out the guard.
        self.guard.get_or_insert_with(Books::default)
    }

    /// Writes `book` to its file, off the async workers, mirroring signed-in account heroes to the
    /// shared cross-session account folder whenever `Book::Heroes` is saved (`ALPHA-051`).
    pub(crate) async fn save(&mut self, book: Book) -> Result<(), SeatError> {
        let write = self.books().write_of(book)?;
        let account_heroes = if book == Book::Heroes {
            self.books().account_heroes_snapshot()
        } else {
            Vec::new()
        };
        let directory = self.directory.to_path_buf();
        run_blocking(
            move || {
                write_book(&directory, &write)?;
                if !account_heroes.is_empty() {
                    book::mirror_account_heroes(&directory, &account_heroes);
                }
                Ok(())
            },
            stopped(),
        )
        .await
    }
}
