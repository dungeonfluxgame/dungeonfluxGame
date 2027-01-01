//! Seat book loading/writing, seat allocation, host seat tracking, friend profiles, pending
//! approvals, persona binding, and players reporting on [`Books`].

use std::io::ErrorKind;
use std::path::Path;

use serde::de::DeserializeOwned;

use df_playground::seat::wire::{FriendCard, JoinStatus, SeatCard};

use crate::engine::limits::DEV_SEAT_COUNT;
use crate::io_cause::IoCause;
#[cfg(feature = "dev-surfaces")]
use crate::limits::{MAXIMUM_FRIEND_PROFILES, MAXIMUM_PENDING_APPROVALS};
use crate::seat::key::KeyHash;
use crate::seat::passport;
use crate::seat::request::{PendingLine, PendingState, PlayersReport, SeatError, SeatLine};

#[cfg(feature = "dev-surfaces")]
use super::types::PendingApproval;
use super::types::{
    FRIENDS_FILE, FriendProfile, FriendsFile, HEROES_FILE, HeroesFile, SEAT_BOOK_FILE, SeatBookFile,
};
use super::{Book, BookWrite, Books, HeroRecord, Holder, SeatRecord};

fn read_book<T: DeserializeOwned + Default>(directory: &Path, name: &str) -> Result<T, SeatError> {
    let bytes = match std::fs::read(directory.join(name)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(T::default()),
        Err(error) => {
            return Err(SeatError::Storage {
                cause: IoCause::from_kind(error.kind()),
            });
        }
    };
    serde_json::from_slice(&bytes).map_err(|_| SeatError::Storage {
        cause: IoCause::InvalidData,
    })
}

impl Books {
    /// Reads the three books from `directory`; a missing file is an empty book. Blocking.
    pub(crate) fn load(directory: &Path) -> Result<Self, SeatError> {
        let SeatBookFile {
            mut seats,
            host_seat,
        } = read_book(directory, SEAT_BOOK_FILE)?;
        let FriendsFile { friends } = read_book(directory, FRIENDS_FILE)?;
        let HeroesFile { heroes } = read_book(directory, HEROES_FILE)?;
        let heroes = heroes.into_iter().map(HeroRecord::settled).collect();
        seats.sort_by_key(|record| record.seat);
        let host_seat = host_seat.filter(|seat| seats.iter().any(|record| record.seat == *seat));
        Ok(Self {
            seats,
            host_seat,
            friends,
            heroes,
            pending: Vec::new(),
            next_request: 1,
            passport_key: passport::PassportKey::from_env_or_random(),
        })
    }

    /// The seat persisted as the table's host in `seat-book.json`, if still seated.
    pub(crate) fn host_seat(&self) -> Option<u64> {
        self.host_seat
            .filter(|seat| self.seats.iter().any(|record| record.seat == *seat))
    }

    /// Updates the persisted host seat stored in `seat-book.json`.
    pub(crate) fn set_host_seat(&mut self, seat: Option<u64>) {
        self.host_seat = seat;
    }

    /// The bytes of `book` as it stands.
    pub(crate) fn write_of(&self, book: Book) -> Result<BookWrite, SeatError> {
        let unwritable = |_| SeatError::Storage {
            cause: IoCause::InvalidData,
        };
        let (file_name, bytes) = match book {
            Book::Seats => (
                SEAT_BOOK_FILE,
                serde_json::to_vec_pretty(&SeatBookFile {
                    seats: self.seats.clone(),
                    host_seat: self.host_seat,
                }),
            ),
            Book::Friends => (
                FRIENDS_FILE,
                serde_json::to_vec_pretty(&FriendsFile {
                    friends: self.friends.clone(),
                }),
            ),
            Book::Heroes => (
                HEROES_FILE,
                serde_json::to_vec_pretty(&HeroesFile {
                    heroes: self.heroes.clone(),
                }),
            ),
        };
        Ok(BookWrite {
            file_name,
            bytes: bytes.map_err(unwritable)?,
        })
    }

    pub(crate) fn seat_of(&self, key: &KeyHash) -> Option<&SeatRecord> {
        self.seats.iter().find(|record| &record.key == key)
    }

    pub(crate) fn seat_of_account(&self, account_id: &str) -> Option<&SeatRecord> {
        self.seats
            .iter()
            .find(|record| record.account_id.as_deref() == Some(account_id))
    }

    pub(crate) fn record_at(&self, seat: u64) -> Option<&SeatRecord> {
        self.seats.iter().find(|record| record.seat == seat)
    }

    #[cfg(feature = "dev-surfaces")]
    /// The seat friend `profile` holds, from whichever phone.
    pub(crate) fn profile_seat(&self, profile: u64) -> Option<u64> {
        self.seats
            .iter()
            .find(|record| record.holder == Holder::Friend { profile })
            .map(|record| record.seat)
    }

    /// The seats of the table (1 to `DEV_SEAT_COUNT`, REF-062) no key holds, lowest first.
    pub(crate) fn free_seats(&self) -> Vec<u64> {
        (1..=DEV_SEAT_COUNT)
            .filter(|seat| self.record_at(*seat).is_none())
            .collect()
    }

    /// The seats the book holds, by seat.
    pub(crate) fn records(&self) -> &[SeatRecord] {
        &self.seats
    }

    pub(crate) fn friend(&self, profile: u64) -> Option<&FriendProfile> {
        self.friends.iter().find(|friend| friend.id == profile)
    }

    pub(crate) fn friend_cards(&self) -> Vec<FriendCard> {
        self.friends
            .iter()
            .map(|friend| FriendCard {
                id: friend.id,
                name: friend.name.clone(),
            })
            .collect()
    }

    /// Gives `seat` to `key` (or moves `key` there), as `holder` named `name`. A record that held
    /// the seat under another key is replaced: the seat is handed over.
    pub(crate) fn seat(
        &mut self,
        key: &KeyHash,
        seat: u64,
        holder: Holder,
        name: &str,
        now_ms: u64,
    ) -> SeatCard {
        let kept = self.seat_of(key).filter(|record| record.seat == seat);
        let joined_ms = kept.map_or(now_ms, |record| record.joined_ms);
        let hero = kept.and_then(|record| record.hero);
        let persona = kept.and_then(|record| record.persona.clone());
        let account_id = kept.and_then(|record| record.account_id.clone());
        self.seats
            .retain(|record| &record.key != key && record.seat != seat);
        let record = SeatRecord {
            key: key.clone(),
            seat,
            holder,
            name: name.to_owned(),
            joined_ms,
            last_seen_ms: now_ms,
            hero,
            persona,
            account_id,
        };
        let card = self.card_of(&record);
        self.seats.push(record);
        self.seats.sort_by_key(|record| record.seat);
        card
    }

    /// Seats a signed-in account caller and binds `account_id` to their seat record so all
    /// heroes owned by that account across devices are immediately accessible. When the same
    /// account already holds `seat` under another browser's phone key, rebinds that seat to `key`
    /// while preserving `joined_ms`, `hero`, and `persona` (`BL-10`).
    pub(crate) fn seat_with_account(
        &mut self,
        key: &KeyHash,
        seat: u64,
        name: &str,
        account_id: String,
        now_ms: u64,
    ) -> SeatCard {
        if let Some(existing) = self
            .seats
            .iter()
            .find(|record| {
                record.seat == seat && record.account_id.as_deref() == Some(account_id.as_str())
            })
            .cloned()
        {
            self.seats
                .retain(|record| &record.key != key && record.seat != seat);
            let record = SeatRecord {
                key: key.clone(),
                seat,
                holder: Holder::Guest,
                name: name.to_owned(),
                joined_ms: existing.joined_ms,
                last_seen_ms: now_ms,
                hero: existing.hero,
                persona: existing.persona,
                account_id: Some(account_id),
            };
            let card = self.card_of(&record);
            self.seats.push(record);
            self.seats.sort_by_key(|record| record.seat);
            return card;
        }
        let _ = self.seat(key, seat, Holder::Guest, name, now_ms);
        if let Some(record) = self.seats.iter_mut().find(|record| &record.key == key) {
            record.account_id = Some(account_id);
            let snapshot = record.clone();
            return self.card_of(&snapshot);
        }
        self.seat(key, seat, Holder::Guest, name, now_ms)
    }

    /// Says the player at `key` was seen now. `false` when the key holds no seat.
    pub(crate) fn touch(&mut self, key: &KeyHash, now_ms: u64) -> bool {
        let Some(record) = self.seats.iter_mut().find(|record| &record.key == key) else {
            return false;
        };
        record.last_seen_ms = now_ms;
        true
    }

    /// Frees `seat`; the record it held, if any.
    pub(crate) fn free(&mut self, seat: u64) -> Option<SeatRecord> {
        let index = self.seats.iter().position(|record| record.seat == seat)?;
        if self.host_seat == Some(seat) {
            self.host_seat = None;
        }
        Some(self.seats.remove(index))
    }

    /// Rotates `seat`'s stored key hash to a fresh unguessable CSPRNG value so the kicked player's
    /// bearer key is immediately invalid in [`Self::seat_of`] across all HTTP and WebSocket routes
    /// while preserving the seat's slot and hero record in the active story.
    pub(crate) fn revoke_seat_key(&mut self, seat: u64) -> Result<(), SeatError> {
        let fresh = KeyHash::random()?;
        let record = self
            .seats
            .iter_mut()
            .find(|record| record.seat == seat)
            .ok_or(SeatError::UnknownSeat { seat })?;
        record.key = fresh;
        Ok(())
    }

    #[cfg(feature = "dev-surfaces")]
    /// A request for a seat as friend `profile`. A key that already waits keeps its request, now
    /// for `profile`; a full list first forgets the oldest refusal no phone read, then refuses.
    pub(crate) fn ask_as_friend(
        &mut self,
        key: &KeyHash,
        profile: u64,
        now_ms: u64,
    ) -> Result<u64, SeatError> {
        if self.friend(profile).is_none() {
            return Err(SeatError::UnknownFriend { profile });
        }
        self.pending
            .retain(|pending| &pending.key != key || pending.state == PendingState::Waiting);
        if let Some(waiting) = self.pending.iter_mut().find(|pending| &pending.key == key) {
            waiting.profile = profile;
            waiting.asked_ms = now_ms;
            return Ok(waiting.request);
        }
        if self.pending.len() >= MAXIMUM_PENDING_APPROVALS {
            let refused = self
                .pending
                .iter()
                .position(|pending| pending.state == PendingState::Refused)
                .ok_or(SeatError::PendingFull)?;
            self.pending.remove(refused);
        }
        let request = self.next_request;
        self.next_request = self.next_request.saturating_add(1);
        self.pending.push(PendingApproval {
            request,
            key: key.clone(),
            profile,
            asked_ms: now_ms,
            state: PendingState::Waiting,
        });
        Ok(request)
    }

    #[cfg(feature = "dev-surfaces")]
    /// The waiting request numbered `request`.
    pub(crate) fn waiting(&self, request: u64) -> Result<&PendingApproval, SeatError> {
        self.pending
            .iter()
            .find(|pending| pending.request == request && pending.state == PendingState::Waiting)
            .ok_or(SeatError::UnknownRequest { request })
    }

    #[cfg(feature = "dev-surfaces")]
    /// Takes the waiting request numbered `request` off the list: it was approved.
    pub(crate) fn take_waiting(&mut self, request: u64) -> Result<PendingApproval, SeatError> {
        self.waiting(request)?;
        let index = self
            .pending
            .iter()
            .position(|pending| pending.request == request)
            .ok_or(SeatError::UnknownRequest { request })?;
        Ok(self.pending.remove(index))
    }

    #[cfg(feature = "dev-surfaces")]
    /// Marks the waiting request numbered `request` refused, until its phone reads that.
    pub(crate) fn refuse(&mut self, request: u64) -> Result<u64, SeatError> {
        self.waiting(request)?;
        let pending = self
            .pending
            .iter_mut()
            .find(|pending| pending.request == request)
            .ok_or(SeatError::UnknownRequest { request })?;
        pending.state = PendingState::Refused;
        Ok(pending.profile)
    }

    /// Where the key's request for a seat stands. A refusal is told once, then forgotten.
    pub(crate) fn status(&mut self, key: &KeyHash) -> JoinStatus {
        if let Some(record) = self.seat_of(key) {
            return JoinStatus::Seated {
                seat: self.card_of(record),
            };
        }
        let Some(index) = self.pending.iter().position(|pending| &pending.key == key) else {
            return JoinStatus::NotAsked;
        };
        match self.pending[index].state {
            PendingState::Waiting => JoinStatus::AwaitingApproval {
                request: self.pending[index].request,
            },
            PendingState::Refused => {
                self.pending.remove(index);
                JoinStatus::Refused
            }
        }
    }

    #[cfg(feature = "dev-surfaces")]
    pub(crate) fn add_friend(&mut self, name: &str) -> Result<FriendCard, SeatError> {
        if self.friends.len() >= MAXIMUM_FRIEND_PROFILES {
            return Err(SeatError::FriendsFull);
        }
        let id = self
            .friends
            .iter()
            .map(|friend| friend.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        self.friends.push(FriendProfile {
            id,
            name: name.to_owned(),
        });
        Ok(FriendCard {
            id,
            name: name.to_owned(),
        })
    }

    #[cfg(feature = "dev-surfaces")]
    /// Removes a friend profile and its waiting requests. A seat it holds stays until it leaves.
    pub(crate) fn remove_friend(&mut self, profile: u64) -> Result<(), SeatError> {
        let before = self.friends.len();
        self.friends.retain(|friend| friend.id != profile);
        if self.friends.len() == before {
            return Err(SeatError::UnknownFriend { profile });
        }
        self.pending.retain(|pending| pending.profile != profile);
        Ok(())
    }

    /// The heroes the player at `key` may see: a guest's under their key, a friend's under their
    /// profile. Nobody sees another player's heroes.
    /// Makes the hero at `seat` play `persona`, or no persona. A persona plays at one seat only.
    pub(crate) fn bind_persona(
        &mut self,
        seat: u64,
        persona: Option<&str>,
    ) -> Result<(), SeatError> {
        if let Some(other) = self
            .seats
            .iter()
            .find(|record| record.seat != seat && record.persona.as_deref() == persona)
            .filter(|_| persona.is_some())
        {
            return Err(SeatError::PersonaTaken { seat: other.seat });
        }
        let record = self
            .seats
            .iter_mut()
            .find(|record| record.seat == seat)
            .ok_or(SeatError::UnknownSeat { seat })?;
        record.persona = persona.map(str::to_owned);
        Ok(())
    }

    /// The seat `record` as its phone is told it: whether the chosen hero's look is locked in comes
    /// from the hero library (a locked look has its approved portrait).
    pub(crate) fn card_of(&self, record: &SeatRecord) -> SeatCard {
        SeatCard {
            seat: record.seat,
            name: record.name.clone(),
            kind: record.holder.kind(),
            hero: record.hero,
            hero_locked: record
                .hero
                .and_then(|hero| self.hero(hero))
                .is_some_and(|hero| hero.locked),
            plays: record.persona.clone(),
        }
    }

    /// The books as `players` lists them.
    pub(crate) fn report(&self, room_code: String, host_link: String) -> PlayersReport {
        PlayersReport {
            room_code,
            host_link,
            seats: self
                .seats
                .iter()
                .map(|record| SeatLine {
                    seat: record.seat,
                    name: record.name.clone(),
                    kind: record.holder.kind(),
                    profile: record.holder.profile(),
                    joined_ms: record.joined_ms,
                    last_seen_ms: record.last_seen_ms,
                    persona: record.persona.clone(),
                })
                .collect(),
            friends: self.friend_cards(),
            pending: self
                .pending
                .iter()
                .map(|pending| PendingLine {
                    request: pending.request,
                    profile: pending.profile,
                    name: self
                        .friend(pending.profile)
                        .map_or_else(String::new, |friend| friend.name.clone()),
                    asked_ms: pending.asked_ms,
                    state: pending.state,
                })
                .collect(),
            heroes: self.heroes.len(),
        }
    }
}

/// Writes one book's bytes into `directory`, whole or not at all. Blocking.
pub(crate) fn write_book(directory: &Path, write: &BookWrite) -> Result<(), SeatError> {
    crate::atomic_file::write_atomically(directory, write.file_name, &write.bytes).map_err(
        |error| SeatError::Storage {
            cause: IoCause::from_kind(error.kind()),
        },
    )
}
