//! Data model, schema wrappers, and account verification types for the players books.

use serde::{Deserialize, Serialize};

use df_playground::look::wire::{HeroPack, LookDraft, PackItem, PackStatus};
use df_playground::seat::wire::{HeroCarryOver, HeroChronicleEntry, PlayerKind};

use crate::seat::key::KeyHash;
use crate::seat::passport;
use crate::seat::request::{PendingState, SeatError};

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
pub(super) const SEAT_BOOK_FILE: &str = "seat-book.json";
pub(super) const FRIENDS_FILE: &str = "friends.json";
pub(super) const HEROES_FILE: &str = "heroes.json";

/// Who holds a seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Holder {
    Guest,
    Friend { profile: u64 },
}

impl Holder {
    pub(super) fn kind(self) -> PlayerKind {
        match self {
            Self::Guest => PlayerKind::Guest,
            Self::Friend { .. } => PlayerKind::Friend,
        }
    }

    pub(super) fn profile(self) -> Option<u64> {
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
    pub(super) fn settled(mut self) -> Self {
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
pub(super) struct SeatBookFile {
    pub(super) seats: Vec<SeatRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) host_seat: Option<u64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct FriendsFile {
    pub(super) friends: Vec<FriendProfile>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct HeroesFile {
    pub(super) heroes: Vec<HeroRecord>,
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
    pub(super) file_name: &'static str,
    pub(super) bytes: Vec<u8>,
}

/// The players books in memory.
#[derive(Debug, Default)]
pub(crate) struct Books {
    pub(super) seats: Vec<SeatRecord>,
    pub(super) host_seat: Option<u64>,
    pub(super) friends: Vec<FriendProfile>,
    pub(super) heroes: Vec<HeroRecord>,
    pub(super) pending: Vec<PendingApproval>,
    #[cfg_attr(
        not(feature = "dev-surfaces"),
        expect(dead_code, reason = "only a dev friend request takes a number")
    )]
    pub(super) next_request: u64,
    pub(super) passport_key: passport::PassportKey,
}
