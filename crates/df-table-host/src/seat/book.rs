//! The players books of the dev host: the seat book (key hash to seat), the friends book (the
//! account holder's friend profiles; the dev host has no accounts, so this stands in for them),
//! the hero library and the requests waiting for the host's approval.
//!
//! The three books are files in the playground's `players` directory, each written whole or not at
//! all; the requests live in memory only, so a phone whose request a restart forgot asks again.
//! Every decision here is plain and synchronous over `Books`; reading and writing the files is
//! blocking work the caller runs off the async workers.

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use df_playground::look::wire::{HeroPack, LookDraft, PackItem, PackStatus};
use df_playground::seat::wire::{
    FriendCard, HeroCard, HeroCarryOver, HeroChronicleEntry, JoinStatus,
    MAX_HERO_CHRONICLE_ENTRIES, PlayerKind, SeatCard, hex_digits,
};

use super::key::KeyHash;
use super::passport::{self, HeroPassportV1};
use super::request::{PendingLine, PendingState, PlayersReport, SeatError, SeatLine};
use crate::engine::limits::DEV_SEAT_COUNT;
use crate::io_cause::IoCause;
use crate::limits::MAXIMUM_HEROES;
#[cfg(feature = "dev-surfaces")]
use crate::limits::{MAXIMUM_FRIEND_PROFILES, MAXIMUM_PENDING_APPROVALS};

/// Server-verified account identifier established either by the seat's already-authenticated
/// `account_id` or by verifying a signed `DFACCT1:` account grant token. Never constructed from
/// an arbitrary raw string supplied by a client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VerifiedAccountId(String);

impl VerifiedAccountId {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// Resolves a client-supplied `account_id` field (either a signed `DFACCT1:` grant token or an
    /// empty/matching confirmation of the seat's already-authenticated `seat_account_id`). Rejects
    /// any unauthenticated or mismatched raw account identifier.
    pub(crate) fn resolve(
        seat_account_id: Option<&str>,
        input: &str,
        secret: Option<&[u8]>,
        now_ms: u64,
    ) -> Result<Self, SeatError> {
        let trimmed = input.trim();
        let existing = seat_account_id.map(str::trim).filter(|id| !id.is_empty());
        if trimmed.starts_with(df_campaign::account_grant::GRANT_PREFIX) {
            let secret = secret.ok_or(SeatError::AccountsNotAvailable)?;
            let claims = df_campaign::account_grant::verify(secret, trimmed, now_ms)
                .map_err(|_| SeatError::NotApplied)?;
            if existing.is_some_and(|bound| bound != claims.account_id) {
                return Err(SeatError::NotApplied);
            }
            return Ok(Self(claims.account_id));
        }
        let Some(authenticated) = existing else {
            return Err(SeatError::NotApplied);
        };
        if trimmed.is_empty() || trimmed == authenticated {
            Ok(Self(authenticated.to_owned()))
        } else {
            Err(SeatError::NotApplied)
        }
    }
}

/// The directory of the players books, under the playground's directory.
pub(crate) const PLAYERS_DIRECTORY: &str = "players";
/// Maximum non-shared heroes any single seat/friend/account owner may hold.
pub(crate) const MAX_HEROES_PER_OWNER: usize = 32;
const SEAT_BOOK_FILE: &str = "seat-book.json";
const FRIENDS_FILE: &str = "friends.json";
const HEROES_FILE: &str = "heroes.json";
const ACCOUNTS_DIRECTORY: &str = "accounts";
const ACCOUNT_HEROES_DIRECTORY: &str = "heroes";
const ACCOUNT_MEDIA_DIRECTORY: &str = "media";
const PLAYGROUND_MEDIA_DIRECTORY: &str = "media";
const SESSIONS_DIRECTORY: &str = "sessions";

/// Who holds a seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Holder {
    Guest,
    Friend { profile: u64 },
}

impl Holder {
    fn kind(self) -> PlayerKind {
        match self {
            Self::Guest => PlayerKind::Guest,
            Self::Friend { .. } => PlayerKind::Friend,
        }
    }

    fn profile(self) -> Option<u64> {
        match self {
            Self::Guest => None,
            Self::Friend { profile } => Some(profile),
        }
    }
}

/// One seat the book gave a key. Times are milliseconds since the Unix epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SeatRecord {
    pub(crate) key: KeyHash,
    pub(crate) seat: u64,
    pub(crate) holder: Holder,
    pub(crate) name: String,
    pub(crate) joined_ms: u64,
    pub(crate) last_seen_ms: u64,
    /// The hero the player chose for this seat; none until they choose one.
    #[serde(default)]
    pub(crate) hero: Option<u64>,
    /// The persona the seat's hero plays (`danny`); only this seat speaks for it from a phone.
    #[serde(default)]
    pub(crate) persona: Option<String>,
    /// Optional DungeonFlux account identifier linked to this seat for cross-device hero access.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) account_id: Option<String>,
}

/// A friend profile of the account holder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FriendProfile {
    pub(crate) id: u64,
    pub(crate) name: String,
}

/// Whose a hero is: a guest's key, a friend profile, or a shared table starter hero any seated
/// player can pick (one seat at a time).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum HeroOwner {
    Key { key: KeyHash },
    Friend { profile: u64 },
    Shared,
}

/// One hero of the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HeroRecord {
    pub(crate) id: u64,
    pub(crate) owner: HeroOwner,
    pub(crate) name: String,
    pub(crate) species: String,
    pub(crate) class: String,
    pub(crate) portrait: Option<String>,
    /// The pictures made from the portrait at lock-in (`look`).
    #[serde(default)]
    pub(crate) pack: HeroPack,
    /// Whether the look is locked in. The one mark of a finished hero: set at lock-in whatever
    /// became of its pictures (REF-059), so a hero whose portrait failed still plays.
    #[serde(default)]
    pub(crate) locked: bool,
    /// The look the hero was locked in with, read by Jev and checked: a portrait that failed is
    /// made again from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) look: Option<LookDraft>,
    /// The hero's flavour-only quick-hit and detailed backstory.
    #[serde(default)]
    pub(crate) backstory: df_playground::pages::creation::HeroBackstory,
    /// Canonical base backstory snapshot for resetting or keeping campaign changes.
    #[serde(default)]
    pub(crate) base_backstory: df_playground::pages::creation::HeroBackstory,
    /// Canonical base level-1 build picks saved when the hero is first submitted.
    #[serde(default)]
    pub(crate) base_picks: std::collections::BTreeMap<String, String>,
    /// Saved hero revision number (increments whenever the base character is saved or promoted).
    #[serde(default)]
    pub(crate) revision: u64,
    /// Account identifier this saved hero is tied to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) account_id: Option<String>,
    /// Completed-adventure memories kept in this hero's permanent backstory chronicle.
    #[serde(default)]
    pub(crate) chronicle: Vec<HeroChronicleEntry>,
    /// Optional cross-campaign carried gold, XP, and items kept on this hero.
    #[serde(default)]
    pub(crate) carry_over: HeroCarryOver,
    /// Persistent fears, scars, and campaign marks carried by this hero.
    #[serde(default)]
    pub(crate) fears_and_scars: Vec<String>,
    /// A sheet recorded before the pack existed: read into `pack` when the library loads.
    #[serde(default, rename = "sheet", skip_serializing)]
    pub(crate) legacy_sheet: Option<String>,
    /// A ready picture recorded before the pack existed: read into `pack` when the library loads.
    #[serde(default, rename = "ready", skip_serializing)]
    pub(crate) legacy_ready: Option<String>,
    pub(crate) last_played_ms: Option<u64>,
}

impl HeroRecord {
    /// The record as the pack keeps it: an older record's sheet and ready picture are made pack
    /// items, and an item a stopped run left pending is not made yet.
    fn settled(mut self) -> Self {
        // A hero with a portrait from before the lock mark was locked in.
        self.locked |= self.portrait.is_some();
        if let Some(picture) = self.legacy_sheet.take() {
            self.pack.sheet = PackStatus::Ready { picture };
        }
        if let Some(picture) = self.legacy_ready.take() {
            self.pack.ready = PackStatus::Ready { picture };
        }
        for item in PackItem::ALL {
            if *self.pack.get(item) == PackStatus::Pending {
                self.pack.set(item, PackStatus::Missing);
            }
        }
        self
    }
}

/// A request for a seat as a friend, waiting for the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingApproval {
    pub(crate) request: u64,
    pub(crate) key: KeyHash,
    pub(crate) profile: u64,
    pub(crate) asked_ms: u64,
    pub(crate) state: PendingState,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SeatBookFile {
    seats: Vec<SeatRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    host_seat: Option<u64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct FriendsFile {
    friends: Vec<FriendProfile>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct HeroesFile {
    heroes: Vec<HeroRecord>,
}

/// Which book a change touched, so only that file is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Book {
    Seats,
    #[cfg_attr(
        not(feature = "dev-surfaces"),
        expect(
            dead_code,
            reason = "only the dev friends routes change the friends book"
        )
    )]
    Friends,
    Heroes,
}

/// The bytes of one book to write, made under the lock and written after.
#[derive(Debug)]
pub(crate) struct BookWrite {
    file_name: &'static str,
    bytes: Vec<u8>,
}

/// The players books in memory.
#[derive(Debug, Default)]
pub(crate) struct Books {
    seats: Vec<SeatRecord>,
    host_seat: Option<u64>,
    friends: Vec<FriendProfile>,
    heroes: Vec<HeroRecord>,
    pending: Vec<PendingApproval>,
    #[cfg_attr(
        not(feature = "dev-surfaces"),
        expect(dead_code, reason = "only a dev friend request takes a number")
    )]
    next_request: u64,
    passport_key: passport::PassportKey,
}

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
    /// heroes owned by that account across devices are immediately accessible.
    pub(crate) fn seat_with_account(
        &mut self,
        key: &KeyHash,
        seat: u64,
        name: &str,
        account_id: String,
        now_ms: u64,
    ) -> SeatCard {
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

    /// The owner of the heroes of the player at `record`.
    fn hero_owner(record: &SeatRecord) -> HeroOwner {
        match record.holder {
            Holder::Guest => HeroOwner::Key {
                key: record.key.clone(),
            },
            Holder::Friend { profile } => HeroOwner::Friend { profile },
        }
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

    /// Whether `record` owns `hero` (directly by key/friend profile, or via matching account ID).
    fn seat_owns_hero(record: &SeatRecord, hero: &HeroRecord) -> bool {
        hero.owner == Self::hero_owner(record)
            || record.account_id.as_ref().is_some_and(|account| {
                hero.account_id.as_ref() == Some(account) && hero.owner != HeroOwner::Shared
            })
    }

    /// Number of non-shared heroes owned by `record` (by seat key, friend profile, or account).
    fn owned_hero_count(&self, record: &SeatRecord) -> usize {
        self.heroes
            .iter()
            .filter(|hero| Self::seat_owns_hero(record, hero))
            .count()
    }

    /// Makes `hero`, one of the player's own heroes (including cross-account synced heroes) or an
    /// unclaimed shared starter hero, the one they play at their seat.
    pub(crate) fn choose_hero(&mut self, key: &KeyHash, hero: u64) -> Result<SeatCard, SeatError> {
        let record = self.seat_of(key).ok_or(SeatError::UnknownKey)?;
        let seat_num = record.seat;
        let taken_by_other = self
            .seats
            .iter()
            .any(|other| other.seat != seat_num && other.hero == Some(hero));
        let allowed = self.heroes.iter().any(|known| {
            known.id == hero
                && (Self::seat_owns_hero(record, known)
                    || (known.owner == HeroOwner::Shared && !taken_by_other))
        });
        if !allowed {
            return Err(SeatError::UnknownHero { hero });
        }
        let record = self
            .seats
            .iter_mut()
            .find(|record| &record.key == key)
            .ok_or(SeatError::UnknownKey)?;
        record.hero = Some(hero);
        let record = record.clone();
        Ok(self.card_of(&record))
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

    pub(crate) fn hero(&self, hero: u64) -> Option<&HeroRecord> {
        self.heroes.iter().find(|known| known.id == hero)
    }

    fn hero_mut(&mut self, hero: u64) -> Result<&mut HeroRecord, SeatError> {
        self.heroes
            .iter_mut()
            .find(|known| known.id == hero)
            .ok_or(SeatError::UnknownHero { hero })
    }

    /// Points `hero` at its locked-in portrait (`look`).
    pub(crate) fn set_portrait(
        &mut self,
        hero: u64,
        portrait: Option<String>,
    ) -> Result<(), SeatError> {
        self.hero_mut(hero)?.portrait = portrait;
        Ok(())
    }

    /// Sets how item `item` of `hero`'s pack stands (`look`).
    pub(crate) fn set_pack(
        &mut self,
        hero: u64,
        item: PackItem,
        status: PackStatus,
    ) -> Result<(), SeatError> {
        self.hero_mut(hero)?.pack.set(item, status);
        Ok(())
    }

    /// Locks `hero` in with its portrait (none when it failed) and its look, every pack item
    /// pending, in one change, so nothing else starts the pack meanwhile.
    pub(crate) fn lock_hero(
        &mut self,
        hero: u64,
        portrait: Option<String>,
        look: Option<LookDraft>,
    ) -> Result<(), SeatError> {
        let record = self.hero_mut(hero)?;
        record.locked = true;
        record.portrait = portrait;
        record.look = look;
        for item in PackItem::ALL {
            record.pack.set(item, PackStatus::Pending);
        }
        Ok(())
    }

    /// Reopens a locked-in hero for look editing, keeping its portrait, look, and pack intact.
    pub(crate) fn unlock_hero(&mut self, hero: u64) -> Result<(), SeatError> {
        let record = self.hero_mut(hero)?;
        record.locked = false;
        Ok(())
    }

    /// Saves the hero's flavour-only quick-hit and detailed backstory. When no base snapshot
    /// exists yet, seeds `base_backstory` so future campaign edits can reset or promote cleanly.
    pub(crate) fn set_backstory(
        &mut self,
        hero: u64,
        backstory: df_playground::pages::creation::HeroBackstory,
    ) -> Result<(), SeatError> {
        let record = self.hero_mut(hero)?;
        if record.base_backstory.is_empty() && !backstory.is_empty() {
            record.base_backstory = backstory.clone();
            record.revision = record.revision.max(1);
        }
        record.backstory = backstory;
        Ok(())
    }

    /// Snapshots the hero's base picks and backstory when saved/submitted, bumping `revision`.
    pub(crate) fn snapshot_base(
        &mut self,
        hero: u64,
        picks: std::collections::BTreeMap<String, String>,
    ) -> Result<(), SeatError> {
        let record = self.hero_mut(hero)?;
        if record.base_picks.is_empty() && !picks.is_empty() {
            record.base_picks = picks;
        }
        if record.base_backstory.is_empty() && !record.backstory.is_empty() {
            record.base_backstory = record.backstory.clone();
        }
        record.revision = record.revision.saturating_add(1);
        Ok(())
    }

    /// Resets the hero's active backstory back to its saved base snapshot for a fresh campaign.
    pub(crate) fn reset_backstory_to_base(&mut self, hero: u64) -> Result<(), SeatError> {
        let record = self.hero_mut(hero)?;
        if !record.base_backstory.is_empty() {
            record.backstory = record.base_backstory.clone();
        }
        Ok(())
    }

    /// Promotes the hero's current campaign backstory changes into its permanent base snapshot.
    pub(crate) fn promote_backstory_to_base(&mut self, hero: u64) -> Result<(), SeatError> {
        let record = self.hero_mut(hero)?;
        record.base_backstory = record.backstory.clone();
        record.revision = record.revision.saturating_add(1);
        Ok(())
    }

    /// Ties an owned saved hero (and its seat, if not already bound) to a server-verified
    /// DungeonFlux account identifier.
    pub(crate) fn link_hero_account(
        &mut self,
        seat: u64,
        hero: u64,
        account: &VerifiedAccountId,
    ) -> Result<(), SeatError> {
        let caller = self
            .record_at(seat)
            .ok_or(SeatError::UnknownSeat { seat })?
            .clone();
        if caller
            .account_id
            .as_deref()
            .is_some_and(|existing| existing != account.as_str())
        {
            return Err(SeatError::NotApplied);
        }
        let record = self.hero_mut(hero)?;
        if !Self::seat_owns_hero(&caller, record) {
            return Err(SeatError::UnknownHero { hero });
        }
        record.account_id = Some(account.as_str().to_owned());
        record.revision = record.revision.saturating_add(1);
        if let Some(seat_record) = self.seats.iter_mut().find(|entry| entry.seat == seat) {
            seat_record.account_id = Some(account.as_str().to_owned());
        }
        Ok(())
    }

    /// Claims the pack items of `hero` to make, marking them pending in the same change: `item`
    /// unless it is being made, or every item `unmade` takes. The portrait goes first when the
    /// hero has none, as every other item is made from it.
    pub(crate) fn claim_pack(
        &mut self,
        hero: u64,
        item: Option<PackItem>,
        unmade: impl Fn(&PackStatus) -> bool,
    ) -> Result<Vec<PackItem>, SeatError> {
        let record = self.hero_mut(hero)?;
        // A hero not locked in has no pack to make yet.
        if !record.locked {
            return Ok(Vec::new());
        }
        let mut items: Vec<PackItem> = match item {
            Some(item) if *record.pack.get(item) != PackStatus::Pending => vec![item],
            Some(_) => Vec::new(),
            None => PackItem::ALL
                .into_iter()
                .filter(|item| unmade(record.pack.get(*item)))
                .collect(),
        };
        if record.portrait.is_none() {
            items.sort_by_key(|item| *item != PackItem::Portrait);
        }
        for item in &items {
            record.pack.set(*item, PackStatus::Pending);
        }
        Ok(items)
    }

    pub(crate) fn heroes_of(&self, key: &KeyHash) -> Result<Vec<HeroCard>, SeatError> {
        let record = self.seat_of(key).ok_or(SeatError::UnknownKey)?;
        let seat_num = record.seat;
        Ok(self
            .heroes
            .iter()
            .filter(|hero| {
                Self::seat_owns_hero(record, hero)
                    || (hero.owner == HeroOwner::Shared
                        && !self
                            .seats
                            .iter()
                            .any(|other| other.seat != seat_num && other.hero == Some(hero.id)))
            })
            .map(hero_card)
            .collect())
    }

    /// Appends a completed-adventure memory to an owned hero's permanent chronicle (capped at
    /// `MAX_HERO_CHRONICLE_ENTRIES`) and optionally merges cross-campaign carried gold/XP/items.
    pub(crate) fn append_chronicle(
        &mut self,
        key: &KeyHash,
        hero: u64,
        entry: HeroChronicleEntry,
        carry_over: Option<HeroCarryOver>,
    ) -> Result<HeroCard, SeatError> {
        let caller = self.seat_of(key).ok_or(SeatError::UnknownKey)?.clone();
        let record = self.hero_mut(hero)?;
        if !Self::seat_owns_hero(&caller, record) {
            return Err(SeatError::UnknownHero { hero });
        }
        passport::merge_fears(&mut record.fears_and_scars, &entry.fears_and_scars);
        record.chronicle.push(entry);
        if record.chronicle.len() > MAX_HERO_CHRONICLE_ENTRIES {
            let drop_count = record.chronicle.len() - MAX_HERO_CHRONICLE_ENTRIES;
            record.chronicle.drain(..drop_count);
        }
        if let Some(earned) = carry_over {
            passport::merge_carry_over(&mut record.carry_over, earned);
        }
        record.revision = record.revision.saturating_add(1);
        Ok(hero_card(record))
    }

    /// Renames an owned hero (refusing shared starter heroes or another player's hero).
    pub(crate) fn rename_hero(
        &mut self,
        key: &KeyHash,
        hero: u64,
        name: String,
    ) -> Result<HeroCard, SeatError> {
        let caller = self.seat_of(key).ok_or(SeatError::UnknownKey)?.clone();
        let record = self.hero_mut(hero)?;
        if !Self::seat_owns_hero(&caller, record) {
            return Err(SeatError::UnknownHero { hero });
        }
        record.name = name;
        record.revision = record.revision.saturating_add(1);
        Ok(hero_card(record))
    }

    /// Deletes an owned hero from the library and clears any seat selection pointing to it.
    /// Shared starter heroes and another player's heroes are refused.
    pub(crate) fn delete_hero(&mut self, key: &KeyHash, hero: u64) -> Result<(), SeatError> {
        let caller = self.seat_of(key).ok_or(SeatError::UnknownKey)?.clone();
        let index = self
            .heroes
            .iter()
            .position(|known| known.id == hero && Self::seat_owns_hero(&caller, known))
            .ok_or(SeatError::UnknownHero { hero })?;
        self.heroes.remove(index);
        for seat in &mut self.seats {
            if seat.hero == Some(hero) {
                seat.hero = None;
            }
        }
        Ok(())
    }

    /// Links an owned hero (and the caller's seat, if not already bound) to a server-verified
    /// DungeonFlux account ID so heroes tied to that account are visible across devices/seats.
    pub(crate) fn link_seat_hero_account(
        &mut self,
        key: &KeyHash,
        hero: u64,
        account: &VerifiedAccountId,
    ) -> Result<HeroCard, SeatError> {
        let caller = self.seat_of(key).ok_or(SeatError::UnknownKey)?.clone();
        if caller
            .account_id
            .as_deref()
            .is_some_and(|existing| existing != account.as_str())
        {
            return Err(SeatError::NotApplied);
        }
        let linked = Some(account.as_str().to_owned());
        let card = {
            let record = self.hero_mut(hero)?;
            if !Self::seat_owns_hero(&caller, record) {
                return Err(SeatError::UnknownHero { hero });
            }
            record.account_id = linked.clone();
            record.revision = record.revision.saturating_add(1);
            hero_card(record)
        };
        if let Some(seat) = self.seats.iter_mut().find(|seat| &seat.key == key) {
            seat.account_id = linked;
        }
        Ok(card)
    }

    /// Exports an owned hero as a server-signed `DFHERO1:<base64url>.<mac>` passport code.
    pub(crate) fn export_hero(&self, key: &KeyHash, hero: u64) -> Result<String, SeatError> {
        let caller = self.seat_of(key).ok_or(SeatError::UnknownKey)?;
        let record = self
            .heroes
            .iter()
            .find(|known| known.id == hero && Self::seat_owns_hero(caller, known))
            .ok_or(SeatError::UnknownHero { hero })?;
        let payload = HeroPassportV1 {
            version: 1,
            name: record.name.clone(),
            species: record.species.clone(),
            class: record.class.clone(),
            portrait: record.portrait.clone(),
            pack: record.pack.clone(),
            locked: record.locked,
            look: record.look.clone(),
            backstory: record.backstory.clone(),
            base_backstory: record.base_backstory.clone(),
            base_picks: record.base_picks.clone(),
            chronicle: record.chronicle.clone(),
            carry_over: record.carry_over.clone(),
            account_id: record.account_id.clone(),
            fears_and_scars: record.fears_and_scars.clone(),
        };
        passport::encode_signed(&payload, &self.passport_key).map_err(|_| SeatError::NotApplied)
    }

    /// Imports a portable `DFHERO1:<base64url>[.<mac>]` passport into the caller's hero library.
    ///
    /// Passports that do not carry a valid server HMAC-SHA256 tag for this host's signing key have
    /// `carry_over` stripped and `locked` reset to `false` so untrusted clients can never forge
    /// gold, XP, items, or lock state.
    pub(crate) fn import_hero(
        &mut self,
        key: &KeyHash,
        code: &str,
        now_ms: u64,
    ) -> Result<HeroCard, SeatError> {
        let caller = self.seat_of(key).ok_or(SeatError::UnknownKey)?.clone();
        if self.heroes.len() >= MAXIMUM_HEROES
            || self.owned_hero_count(&caller) >= MAX_HEROES_PER_OWNER
        {
            return Err(SeatError::HeroesFull);
        }
        let decoded = passport::decode_verified(code, &self.passport_key)
            .map_err(|_| SeatError::NotApplied)?;
        let authentic = decoded.authentic;
        let decoded = decoded.passport;
        let id = self
            .heroes
            .iter()
            .map(|hero| hero.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        // Bind strictly to the caller's authenticated account and strip media filenames so an
        // import can never forge signed media links. Only server-authenticated passports preserve
        // `locked` and `carry_over` (gold, XP, items).
        let account_id = caller.account_id.clone();
        let locked = authentic && decoded.locked;
        let carry_over = if authentic {
            decoded.carry_over
        } else {
            HeroCarryOver::default()
        };
        let hero = HeroRecord {
            id,
            owner: Self::hero_owner(&caller),
            name: decoded.name,
            species: decoded.species,
            class: decoded.class,
            portrait: None,
            pack: HeroPack::default(),
            locked,
            look: decoded.look,
            backstory: decoded.backstory,
            base_backstory: decoded.base_backstory,
            base_picks: decoded.base_picks,
            revision: 1,
            account_id,
            chronicle: decoded.chronicle,
            carry_over,
            fears_and_scars: decoded.fears_and_scars,
            legacy_sheet: None,
            legacy_ready: None,
            last_played_ms: Some(now_ms),
        };
        let card = hero_card(&hero);
        self.heroes.push(hero);
        Ok(card)
    }

    /// Adds a locked shared starter hero any seated player can pick (one seat at a time).
    /// Idempotent by `(name, species, class)` among existing shared heroes.
    #[cfg(feature = "dev-surfaces")]
    pub(crate) fn add_shared_starter(
        &mut self,
        name: &str,
        species: &str,
        class: &str,
        portrait: Option<String>,
        headshot: Option<String>,
        sheet_picture: Option<String>,
    ) -> Result<HeroCard, SeatError> {
        if let Some(existing) = self.heroes.iter().find(|hero| {
            hero.owner == HeroOwner::Shared
                && hero.name == name
                && hero.species == species
                && hero.class == class
        }) {
            return Ok(hero_card(existing));
        }
        if self.heroes.len() >= MAXIMUM_HEROES {
            return Err(SeatError::HeroesFull);
        }
        let id = self
            .heroes
            .iter()
            .map(|hero| hero.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let ready_status = |pic: Option<String>| match pic {
            Some(picture) => PackStatus::Ready { picture },
            None => PackStatus::default(),
        };
        let pack = HeroPack {
            sheet: ready_status(sheet_picture),
            headshot: ready_status(headshot),
            portrait: ready_status(portrait.clone()),
            ready: ready_status(portrait.clone()),
        };
        let hero = HeroRecord {
            id,
            owner: HeroOwner::Shared,
            name: name.to_owned(),
            species: species.to_owned(),
            class: class.to_owned(),
            portrait,
            pack,
            locked: true,
            look: None,
            backstory: Default::default(),
            base_backstory: Default::default(),
            base_picks: std::collections::BTreeMap::new(),
            revision: 1,
            account_id: None,
            chronicle: Vec::new(),
            carry_over: HeroCarryOver::default(),
            fears_and_scars: Vec::new(),
            legacy_sheet: None,
            legacy_ready: None,
            last_played_ms: None,
        };
        let card = hero_card(&hero);
        self.heroes.push(hero);
        Ok(card)
    }

    /// Adds a hero for the player at `seat`.
    pub(crate) fn add_hero(
        &mut self,
        seat: u64,
        name: &str,
        species: &str,
        class: &str,
    ) -> Result<HeroCard, SeatError> {
        let record = self
            .record_at(seat)
            .ok_or(SeatError::UnknownSeat { seat })?;
        if self.heroes.len() >= MAXIMUM_HEROES
            || self.owned_hero_count(record) >= MAX_HEROES_PER_OWNER
        {
            return Err(SeatError::HeroesFull);
        }
        let id = self
            .heroes
            .iter()
            .map(|hero| hero.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let hero = HeroRecord {
            id,
            owner: Self::hero_owner(record),
            name: name.to_owned(),
            species: species.to_owned(),
            class: class.to_owned(),
            portrait: None,
            pack: HeroPack::default(),
            locked: false,
            look: None,
            backstory: Default::default(),
            base_backstory: Default::default(),
            base_picks: std::collections::BTreeMap::new(),
            revision: 0,
            account_id: record.account_id.clone(),
            chronicle: Vec::new(),
            carry_over: HeroCarryOver::default(),
            fears_and_scars: Vec::new(),
            legacy_sheet: None,
            legacy_ready: None,
            last_played_ms: None,
        };
        let card = hero_card(&hero);
        self.heroes.push(hero);
        Ok(card)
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

    /// Snapshot of all non-shared heroes tied to a signed-in account, for cross-session mirroring.
    pub(crate) fn account_heroes_snapshot(&self) -> Vec<HeroRecord> {
        self.heroes
            .iter()
            .filter(|hero| {
                hero.owner != HeroOwner::Shared
                    && hero
                        .account_id
                        .as_deref()
                        .is_some_and(|id| !id.trim().is_empty())
            })
            .cloned()
            .collect()
    }

    /// Merges cross-session mirrored heroes owned by the caller's signed-in account into this
    /// session's hero library, preserving local hero ids and refreshing older revisions in place.
    /// Returns `true` when at least one hero was imported or updated.
    pub(crate) fn merge_account_mirrors(
        &mut self,
        key: &KeyHash,
        mirrors: Vec<AccountHeroMirror>,
    ) -> Result<bool, SeatError> {
        let caller = self.seat_of(key).ok_or(SeatError::UnknownKey)?.clone();
        let Some(account_id) = caller
            .account_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            return Ok(false);
        };
        let mut changed = false;
        for mirror in mirrors {
            if mirror.account_id.trim() != account_id {
                continue;
            }
            if let Some(existing) = self.heroes.iter_mut().find(|hero| {
                hero.owner != HeroOwner::Shared
                    && hero.account_id.as_deref() == Some(account_id)
                    && hero.name.eq_ignore_ascii_case(&mirror.name)
                    && hero.species.eq_ignore_ascii_case(&mirror.species)
                    && hero.class.eq_ignore_ascii_case(&mirror.class)
            }) {
                let newer = mirror.revision > existing.revision
                    || (!existing.locked && mirror.locked)
                    || (existing.portrait.is_none() && mirror.portrait.is_some());
                if newer {
                    let id = existing.id;
                    let owner = existing.owner.clone();
                    *existing = mirror.into_hero_record(id, owner);
                    changed = true;
                }
                continue;
            }
            if self.heroes.len() >= MAXIMUM_HEROES
                || self.owned_hero_count(&caller) >= MAX_HEROES_PER_OWNER
            {
                break;
            }
            let id = self
                .heroes
                .iter()
                .map(|hero| hero.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            let record = mirror.into_hero_record(id, Self::hero_owner(&caller));
            self.heroes.push(record);
            changed = true;
        }
        Ok(changed)
    }
}

/// Cross-session account hero mirror stored under
/// `<playground_root>/accounts/<sanitized_account_id>/heroes/<mirror_key>.json` (`ALPHA-051`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct AccountHeroMirror {
    pub(crate) account_id: String,
    pub(crate) name: String,
    pub(crate) species: String,
    pub(crate) class: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) portrait: Option<String>,
    #[serde(default)]
    pub(crate) pack: HeroPack,
    #[serde(default)]
    pub(crate) locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) look: Option<LookDraft>,
    #[serde(default)]
    pub(crate) backstory: df_playground::pages::creation::HeroBackstory,
    #[serde(default)]
    pub(crate) base_backstory: df_playground::pages::creation::HeroBackstory,
    #[serde(default)]
    pub(crate) base_picks: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) revision: u64,
    #[serde(default)]
    pub(crate) chronicle: Vec<HeroChronicleEntry>,
    #[serde(default)]
    pub(crate) carry_over: HeroCarryOver,
    #[serde(default)]
    pub(crate) fears_and_scars: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_played_ms: Option<u64>,
}

impl AccountHeroMirror {
    fn from_record(hero: &HeroRecord) -> Option<Self> {
        if hero.owner == HeroOwner::Shared {
            return None;
        }
        let account_id = hero
            .account_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())?
            .to_owned();
        Some(Self {
            account_id,
            name: hero.name.clone(),
            species: hero.species.clone(),
            class: hero.class.clone(),
            portrait: hero.portrait.clone(),
            pack: hero.pack.clone(),
            locked: hero.locked,
            look: hero.look.clone(),
            backstory: hero.backstory.clone(),
            base_backstory: hero.base_backstory.clone(),
            base_picks: hero.base_picks.clone(),
            revision: hero.revision,
            chronicle: hero.chronicle.clone(),
            carry_over: hero.carry_over.clone(),
            fears_and_scars: hero.fears_and_scars.clone(),
            last_played_ms: hero.last_played_ms,
        })
    }

    fn into_hero_record(self, id: u64, owner: HeroOwner) -> HeroRecord {
        HeroRecord {
            id,
            owner,
            name: self.name,
            species: self.species,
            class: self.class,
            portrait: self.portrait,
            pack: self.pack,
            locked: self.locked,
            look: self.look,
            backstory: self.backstory,
            base_backstory: self.base_backstory,
            base_picks: self.base_picks,
            revision: self.revision,
            account_id: Some(self.account_id),
            chronicle: self.chronicle,
            carry_over: self.carry_over,
            fears_and_scars: self.fears_and_scars,
            legacy_sheet: None,
            legacy_ready: None,
            last_played_ms: self.last_played_ms,
        }
        .settled()
    }
}

/// Resolves `<playground_root>` from either `<root>/sessions/<sid>/players` or `<root>/players`,
/// falling back to `players_dir` for standalone unit-test directories.
pub(crate) fn playground_root_from_players_dir(players_dir: &Path) -> PathBuf {
    if players_dir.file_name() == Some(OsStr::new(PLAYERS_DIRECTORY))
        && let Some(parent) = players_dir.parent()
    {
        if let Some(grandparent) = parent.parent()
            && grandparent.file_name() == Some(OsStr::new(SESSIONS_DIRECTORY))
            && let Some(root) = grandparent.parent()
        {
            return root.to_path_buf();
        }
        return parent.to_path_buf();
    }
    players_dir.to_path_buf()
}

/// Sanitizes an account identifier into a single path-safe directory name.
pub(crate) fn sanitize_account_id(account_id: &str) -> Option<String> {
    let trimmed = account_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean = trimmed.len() <= 64
        && trimmed != "."
        && trimmed != ".."
        && trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if clean {
        return Some(trimmed.to_owned());
    }
    let prefix: String = trimmed
        .chars()
        .take(32)
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let digest = hex_digits(&Sha256::digest(trimmed.as_bytes()));
    let short = &digest[..16];
    let prefix = prefix.trim_matches('_');
    if prefix.is_empty() {
        Some(format!("acct-{short}"))
    } else {
        Some(format!("{prefix}-{short}"))
    }
}

pub(crate) fn account_heroes_dir(playground_root: &Path, account_id: &str) -> Option<PathBuf> {
    let safe = sanitize_account_id(account_id)?;
    Some(
        playground_root
            .join(ACCOUNTS_DIRECTORY)
            .join(safe)
            .join(ACCOUNT_HEROES_DIRECTORY),
    )
}

pub(crate) fn account_media_dir(playground_root: &Path, account_id: &str) -> Option<PathBuf> {
    let safe = sanitize_account_id(account_id)?;
    Some(
        playground_root
            .join(ACCOUNTS_DIRECTORY)
            .join(safe)
            .join(ACCOUNT_MEDIA_DIRECTORY),
    )
}

fn hero_mirror_filename(name: &str, species: &str, class: &str) -> String {
    let key = format!(
        "{}|{}|{}",
        name.trim().to_ascii_lowercase(),
        species.trim().to_ascii_lowercase(),
        class.trim().to_ascii_lowercase()
    );
    let digest = hex_digits(&Sha256::digest(key.as_bytes()));
    format!("hero-{}.json", &digest[..24])
}

fn is_safe_media_filename(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains("..")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
}

fn hero_media_files(portrait: Option<&str>, pack: &HeroPack) -> Vec<String> {
    let mut files = Vec::new();
    let mut push = |candidate: Option<&str>| {
        if let Some(name) = candidate
            && is_safe_media_filename(name)
            && !files.iter().any(|seen| seen == name)
        {
            files.push(name.to_owned());
        }
    };
    push(portrait);
    for item in PackItem::ALL {
        push(pack.get(item).picture());
    }
    files
}

fn copy_media_if_needed(src_dir: &Path, dst_dir: &Path, file_name: &str) {
    if !is_safe_media_filename(file_name) {
        return;
    }
    let src = src_dir.join(file_name);
    let Ok(src_meta) = std::fs::metadata(&src) else {
        return;
    };
    if !src_meta.is_file() {
        return;
    }
    let dst = dst_dir.join(file_name);
    if let Ok(dst_meta) = std::fs::metadata(&dst)
        && dst_meta.is_file()
        && dst_meta.len() == src_meta.len()
    {
        return;
    }
    match std::fs::read(&src) {
        Ok(bytes) => {
            if let Err(error) = crate::atomic_file::write_atomically(dst_dir, file_name, &bytes) {
                df_observe::record_audit_line(
                    "SEAT",
                    format!(
                        "SEAT mirror_media_write_failed file={file_name} error_kind={:?}",
                        error.kind()
                    ),
                );
            }
        }
        Err(error) => {
            df_observe::record_audit_line(
                "SEAT",
                format!(
                    "SEAT mirror_media_read_failed file={file_name} error_kind={:?}",
                    error.kind()
                ),
            );
        }
    }
}

/// Best-effort atomic mirror of signed-in account heroes and their portrait/pack media into
/// `<playground_root>/accounts/<sanitized_account_id>/{heroes,media}/`. Blocking.
pub(crate) fn mirror_account_heroes(players_dir: &Path, heroes: &[HeroRecord]) {
    if heroes.is_empty() {
        return;
    }
    let root = playground_root_from_players_dir(players_dir);
    let session_media = root.join(PLAYGROUND_MEDIA_DIRECTORY);
    for hero in heroes {
        let Some(mirror) = AccountHeroMirror::from_record(hero) else {
            continue;
        };
        let Some(heroes_dir) = account_heroes_dir(&root, &mirror.account_id) else {
            continue;
        };
        let file_name = hero_mirror_filename(&mirror.name, &mirror.species, &mirror.class);
        match serde_json::to_vec_pretty(&mirror) {
            Ok(bytes) => {
                if let Err(error) =
                    crate::atomic_file::write_atomically(&heroes_dir, &file_name, &bytes)
                {
                    df_observe::record_audit_line(
                        "SEAT",
                        format!(
                            "SEAT mirror_hero_write_failed file={file_name} error_kind={:?}",
                            error.kind()
                        ),
                    );
                }
            }
            Err(error) => {
                df_observe::record_audit_line(
                    "SEAT",
                    format!("SEAT mirror_hero_encode_failed file={file_name} error={error}"),
                );
            }
        }
        if let Some(media_dir) = account_media_dir(&root, &mirror.account_id) {
            for media in hero_media_files(mirror.portrait.as_deref(), &mirror.pack) {
                copy_media_if_needed(&session_media, &media_dir, &media);
            }
        }
    }
}

/// Best-effort removal of a renamed or deleted hero's mirror file from the shared account folder.
/// Blocking.
pub(crate) fn remove_account_hero_mirror(
    players_dir: &Path,
    account_id: &str,
    name: &str,
    species: &str,
    class: &str,
) {
    let root = playground_root_from_players_dir(players_dir);
    let Some(heroes_dir) = account_heroes_dir(&root, account_id) else {
        return;
    };
    let file_name = hero_mirror_filename(name, species, class);
    let path = heroes_dir.join(&file_name);
    if let Err(error) = std::fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        df_observe::record_audit_line(
            "SEAT",
            format!(
                "SEAT mirror_hero_remove_failed file={file_name} error_kind={:?}",
                error.kind()
            ),
        );
    }
}

/// Loads all mirrored heroes for `account_id` from `<playground_root>/accounts/<id>/heroes/` and
/// copies any missing portrait/head/ref PNGs into `<playground_root>/media/` so signed media URLs
/// work immediately in the current session. Blocking.
pub(crate) fn load_account_hero_mirrors(
    players_dir: &Path,
    account_id: &str,
) -> Vec<AccountHeroMirror> {
    let root = playground_root_from_players_dir(players_dir);
    let Some(heroes_dir) = account_heroes_dir(&root, account_id) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&heroes_dir) else {
        return Vec::new();
    };
    let account_media = account_media_dir(&root, account_id);
    let session_media = root.join(PLAYGROUND_MEDIA_DIRECTORY);
    let mut loaded = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension() != Some(OsStr::new("json")) {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(mirror) = serde_json::from_slice::<AccountHeroMirror>(&bytes) else {
            continue;
        };
        if mirror.account_id.trim() != account_id.trim() {
            continue;
        }
        if let Some(media_dir) = &account_media {
            for media in hero_media_files(mirror.portrait.as_deref(), &mirror.pack) {
                copy_media_if_needed(media_dir, &session_media, &media);
            }
        }
        loaded.push(mirror);
    }
    loaded.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.species.cmp(&right.species))
            .then_with(|| left.class.cmp(&right.class))
    });
    loaded
}

fn hero_card(hero: &HeroRecord) -> HeroCard {
    HeroCard {
        id: hero.id,
        name: hero.name.clone(),
        species: hero.species.clone(),
        class: hero.class.clone(),
        portrait: hero.portrait.clone(),
        pack: hero.pack.clone(),
        last_played_ms: hero.last_played_ms,
        chronicle: hero.chronicle.clone(),
        carry_over: hero.carry_over.clone(),
        account_id: hero.account_id.clone(),
        fears_and_scars: hero.fears_and_scars.clone(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use df_playground::seat::wire::hex_digits;

    #[test]
    fn host_seat_persists_and_stays_backward_compatible_with_legacy_seat_book() {
        let dir = tempfile::tempdir().unwrap();
        let key_hash = KeyHash::of(&hex_digits(&[0x42; 32]));

        // Legacy seat-book.json without `host_seat` loads cleanly with `host_seat == None`.
        let legacy_json = serde_json::json!({
            "seats": [{
                "key": key_hash,
                "seat": 1,
                "holder": { "kind": "guest" },
                "name": "Alice",
                "joined_ms": 100,
                "last_seen_ms": 100
            }]
        });
        std::fs::write(
            dir.path().join(SEAT_BOOK_FILE),
            serde_json::to_vec_pretty(&legacy_json).unwrap(),
        )
        .unwrap();
        let mut books = Books::load(dir.path()).expect("loads legacy seat-book.json");
        assert_eq!(books.host_seat(), None);

        // Persisting host_seat = Some(1) survives reload.
        books.set_host_seat(Some(1));
        let write = books.write_of(Book::Seats).unwrap();
        write_book(dir.path(), &write).unwrap();

        let reloaded = Books::load(dir.path()).expect("reloads seat-book.json with host_seat");
        assert_eq!(reloaded.host_seat(), Some(1));

        // If the host seat is removed from seats, reload ignores the stale host_seat.
        let mut cleared = reloaded;
        assert!(cleared.free(1).is_some());
        assert_eq!(cleared.host_seat(), None);
        let write = cleared.write_of(Book::Seats).unwrap();
        write_book(dir.path(), &write).unwrap();
        let after_free = Books::load(dir.path()).unwrap();
        assert_eq!(after_free.host_seat(), None);
    }

    #[test]
    fn cross_session_account_heroes_mirror_and_import_with_media() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("assets");
        let media_dir = root.join("media");
        let session_a = root.join("sessions").join("sess_a").join("players");
        let session_b = root.join("sessions").join("sess_b").join("players");
        std::fs::create_dir_all(&media_dir).unwrap();
        std::fs::create_dir_all(&session_a).unwrap();
        std::fs::create_dir_all(&session_b).unwrap();

        let png_bytes = b"\x89PNG\r\n\x1a\nfake-portrait";
        std::fs::write(media_dir.join("portrait-hero-1.png"), png_bytes).unwrap();
        std::fs::write(media_dir.join("head-hero-1.png"), b"head-bytes").unwrap();

        let alice_key = KeyHash::of(&hex_digits(&[0x11; 32]));
        let mut books_a = Books::load(&session_a).unwrap();
        books_a.seat_with_account(&alice_key, 1, "Alice", "acct_alice".to_owned(), 1_000);
        let hero = books_a
            .add_hero(1, "Lyra", "Elf", "Wizard")
            .expect("adds hero");
        books_a
            .lock_hero(hero.id, Some("portrait-hero-1.png".to_owned()), None)
            .unwrap();
        books_a
            .set_pack(
                hero.id,
                PackItem::Headshot,
                PackStatus::Ready {
                    picture: "head-hero-1.png".to_owned(),
                },
            )
            .unwrap();
        mirror_account_heroes(&session_a, &books_a.account_heroes_snapshot());

        // Remove original files from shared media dir to prove media mirror restores them too.
        std::fs::remove_file(media_dir.join("portrait-hero-1.png")).unwrap();
        std::fs::remove_file(media_dir.join("head-hero-1.png")).unwrap();

        // Session B imports Alice's hero cleanly and restores portrait/head media.
        let mut books_b = Books::load(&session_b).unwrap();
        let alice_key_b = KeyHash::of(&hex_digits(&[0x22; 32]));
        books_b.seat_with_account(&alice_key_b, 1, "Alice", "acct_alice".to_owned(), 2_000);
        let mirrors = load_account_hero_mirrors(&session_b, "acct_alice");
        assert_eq!(mirrors.len(), 1);
        assert!(
            books_b
                .merge_account_mirrors(&alice_key_b, mirrors)
                .unwrap()
        );

        let imported = books_b.heroes_of(&alice_key_b).unwrap();
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].name, "Lyra");
        assert_eq!(imported[0].portrait.as_deref(), Some("portrait-hero-1.png"));
        assert_eq!(
            std::fs::read(media_dir.join("portrait-hero-1.png")).unwrap(),
            png_bytes
        );
        assert_eq!(
            std::fs::read(media_dir.join("head-hero-1.png")).unwrap(),
            b"head-bytes"
        );

        // Second import is idempotent (no duplicate hero created).
        let mirrors_again = load_account_hero_mirrors(&session_b, "acct_alice");
        assert!(
            !books_b
                .merge_account_mirrors(&alice_key_b, mirrors_again)
                .unwrap()
        );
        assert_eq!(books_b.heroes_of(&alice_key_b).unwrap().len(), 1);
    }
}
