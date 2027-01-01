//! Typed refusal tags and player-facing error copy for seat, action, roll, and spell routes.

use serde::{Deserialize, Serialize};

use crate::dev_reply::{ErrorTag, HostReply};

/// Why the rules refused a cast; nothing was spent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CastErrorKind {
    NotACaster,
    UnknownSpell,
    NotKnown,
    NotPrepared,
    NotARitual,
    InvalidLevel,
    NoSlot,
    /// The hero's vitals refused the slot for another reason.
    InvalidVitals,
    /// No consumer in this build applies a cast, so nothing was spent.
    NotAvailable,
}

impl CastErrorKind {
    pub const ALL: [Self; 9] = [
        Self::NotACaster,
        Self::UnknownSpell,
        Self::NotKnown,
        Self::NotPrepared,
        Self::NotARitual,
        Self::InvalidLevel,
        Self::NoSlot,
        Self::InvalidVitals,
        Self::NotAvailable,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::NotACaster => "not_a_caster",
            Self::UnknownSpell => "unknown_spell",
            Self::NotKnown => "not_known",
            Self::NotPrepared => "not_prepared",
            Self::NotARitual => "not_a_ritual",
            Self::InvalidLevel => "invalid_level",
            Self::NoSlot => "no_slot",
            Self::InvalidVitals => "invalid_vitals",
            Self::NotAvailable => "not_available",
        }
    }

    /// What the phone tells the player.
    pub fn player_words(self) -> &'static str {
        match self {
            Self::NotACaster => "Your hero casts no spells.",
            Self::UnknownSpell => "There is no such spell.",
            Self::NotKnown => "You don't know that spell.",
            Self::NotPrepared => "That spell isn't prepared.",
            Self::NotARitual => "That spell can't be cast as a ritual.",
            Self::InvalidLevel => "That spell can't be cast at that level.",
            Self::NoSlot => "No spell slot of that level is left.",
            Self::InvalidVitals => SEAT_TROUBLE_WORDS,
            Self::NotAvailable => "Casting is not available at this table yet; nothing was spent.",
        }
    }
}

/// Why a tap on Roll did not answer a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RollTapErrorKind {
    /// No roll waits for the seat.
    NoPendingRoll,
    /// The roll tapped is not the one waiting (it was rolled, or the wait ran out).
    StaleRoll,
}

impl RollTapErrorKind {
    pub const ALL: [Self; 2] = [Self::NoPendingRoll, Self::StaleRoll];

    pub fn key(self) -> &'static str {
        match self {
            Self::NoPendingRoll => "no_pending_roll",
            Self::StaleRoll => "stale_roll",
        }
    }

    /// What the phone tells the player.
    pub fn player_words(self) -> &'static str {
        match self {
            Self::NoPendingRoll => "No roll is waiting on you right now.",
            Self::StaleRoll => "That roll was already made.",
        }
    }
}

/// Every refusal of `path::PLAY_SEAT_ACTION`, by the tag of the host's typed error: one family
/// shared with the host (`SeatActionError`), so the phone's list cannot drift from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeatActionErrorKind {
    /// The seat, its key, its hero, its line or the lobby refused.
    Seat(SeatErrorKind),
    /// A notebook or bag action refused.
    Pages(crate::pages::wire::PagesErrorKind),
    /// A tap on Roll refused.
    Roll(RollTapErrorKind),
    /// A cast the rules refused.
    Cast(CastErrorKind),
}

impl SeatActionErrorKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::Seat(kind) => kind.key(),
            Self::Pages(kind) => kind.key(),
            Self::Roll(kind) => kind.key(),
            Self::Cast(kind) => kind.key(),
        }
    }

    /// The refusal as a pages route words it (a seat refusal is the pages routes' seat kind).
    pub fn pages(self) -> crate::pages::wire::PagesErrorKind {
        match self {
            Self::Seat(kind) => crate::pages::wire::PagesErrorKind::Seat(kind),
            Self::Pages(kind) => kind,
            Self::Roll(_) | Self::Cast(_) => {
                crate::pages::wire::PagesErrorKind::Seat(SeatErrorKind::NothingAsked)
            }
        }
    }

    /// The seat kind of the refusal, when it is one (a lost key, a stale ask).
    pub fn seat(self) -> Option<SeatErrorKind> {
        match self {
            Self::Seat(kind) | Self::Pages(crate::pages::wire::PagesErrorKind::Seat(kind)) => {
                Some(kind)
            }
            Self::Pages(_) | Self::Roll(_) | Self::Cast(_) => None,
        }
    }
}

impl ErrorTag for SeatActionErrorKind {
    fn from_tag(tag: &str) -> Option<Self> {
        SeatErrorKind::from_key(tag)
            .map(Self::Seat)
            .or_else(|| {
                crate::pages::wire::PagesErrorKind::ALL
                    .into_iter()
                    .find(|kind| kind.key() == tag)
                    .map(Self::Pages)
            })
            .or_else(|| {
                RollTapErrorKind::ALL
                    .into_iter()
                    .find(|kind| kind.key() == tag)
                    .map(Self::Roll)
            })
            .or_else(|| {
                CastErrorKind::ALL
                    .into_iter()
                    .find(|kind| kind.key() == tag)
                    .map(Self::Cast)
            })
    }
}

/// Every refusal of the seat routes, by the tag of the host's typed error: the host names each of
/// its `SeatError`s by one of these (`SeatError::kind`), so the phone's list cannot drift from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeatErrorKind {
    MissingKey,
    InvalidKey,
    /// The key holds no seat.
    UnknownKey,
    /// The hero is not one this player may play.
    UnknownHero,
    /// The seat plays no character, so it has nothing to say.
    NoPersona,
    /// The table is not asking this seat anything now.
    NothingAsked,
    /// The line has no words.
    EmptyLine,
    /// The character is played from another seat.
    PersonaTaken,
    /// No stored persona has the id.
    UnknownPersona,
    /// The table's day starts once the seat's hero is chosen and locked in.
    NoHeroToPlay,
    /// The answer is to an ask the table no longer asks: a newer one replaced it.
    StaleAsk,
    /// The answer names a thing none of the open ask's cards is about.
    UnknownThing,
    /// A line was sent before with this draft's id and other words.
    SaidChanged,
    /// The line is said to someone who is not here.
    UnknownListener,
    InvalidName,
    UnknownFriend,
    /// Signing in to one's own account comes later on this table.
    AccountsNotAvailable,
    TableFull,
    /// The game has started; a new player cannot take a seat now.
    GameStarted,
    /// The host has too many requests waiting.
    PendingFull,
    /// The table is not running.
    TableClosed,
    /// The table answered without applying or declining the action.
    NotApplied,
    UnknownRequest,
    UnknownSeat,
    FriendsFull,
    HeroesFull,
    /// The host could not read the request's body.
    InvalidBody,
    /// A players file could not be read or written.
    Storage,
    /// The table's engine refused.
    Engine,
    /// The room code is not this table's.
    CodeMismatch,
    /// The table cannot do this kind of action yet.
    NotReady,
    /// The clue is not on the clue board shown.
    UnknownClue,
    /// No clue is shown to the table.
    NoClueShown,
    /// No seat plays the day, so the party has nobody to ask.
    NoParty,
    /// Another seat at the table has no hero locked in.
    PartyNotReady,
    /// The shop is not one of the shops where the party is.
    NotHere,
    /// The same action (its `said` id) is still being done; its answer comes to a retry.
    InFlight,
    /// The address tried a room code again inside its wait after a wrong one.
    TooManyGuesses,
    /// A runner that is not the table's current run (one an earlier host left behind).
    NotThisRun,
    /// A host control (start, room privacy) from a seat that is not the host.
    NotHost,
    /// The host key is not this table's.
    HostKeyMismatch,
    /// Another seat is the host already.
    HostTaken,
    /// The host chose Continue, and the table has no saved adventure.
    NothingToContinue,
    /// The story is still being written, so the game cannot start (or another story be picked).
    OpeningNotReady,
    /// The signed account grant token has expired; open a fresh link from the dashboard.
    AccountGrantExpired,
    /// The signed account grant token could not be verified for this table.
    AccountGrantInvalid,
}

impl SeatErrorKind {
    pub const ALL: [Self; 46] = [
        Self::MissingKey,
        Self::InvalidKey,
        Self::UnknownKey,
        Self::UnknownHero,
        Self::NoPersona,
        Self::NothingAsked,
        Self::EmptyLine,
        Self::PersonaTaken,
        Self::UnknownPersona,
        Self::NoHeroToPlay,
        Self::StaleAsk,
        Self::UnknownThing,
        Self::SaidChanged,
        Self::UnknownListener,
        Self::InvalidName,
        Self::UnknownFriend,
        Self::AccountsNotAvailable,
        Self::TableFull,
        Self::GameStarted,
        Self::PendingFull,
        Self::TableClosed,
        Self::NotApplied,
        Self::UnknownRequest,
        Self::UnknownSeat,
        Self::FriendsFull,
        Self::HeroesFull,
        Self::InvalidBody,
        Self::Storage,
        Self::Engine,
        Self::CodeMismatch,
        Self::NotReady,
        Self::UnknownClue,
        Self::NoClueShown,
        Self::NoParty,
        Self::PartyNotReady,
        Self::NotHere,
        Self::InFlight,
        Self::TooManyGuesses,
        Self::NotThisRun,
        Self::NotHost,
        Self::HostKeyMismatch,
        Self::HostTaken,
        Self::NothingToContinue,
        Self::OpeningNotReady,
        Self::AccountGrantExpired,
        Self::AccountGrantInvalid,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::MissingKey => "missing_key",
            Self::InvalidKey => "invalid_key",
            Self::UnknownKey => "unknown_key",
            Self::UnknownHero => "unknown_hero",
            Self::NoPersona => "no_persona",
            Self::NothingAsked => "nothing_asked",
            Self::EmptyLine => "empty_line",
            Self::PersonaTaken => "persona_taken",
            Self::UnknownPersona => "unknown_persona",
            Self::NoHeroToPlay => "no_hero_to_play",
            Self::StaleAsk => "stale_ask",
            Self::UnknownThing => "unknown_thing",
            Self::SaidChanged => "said_changed",
            Self::UnknownListener => "unknown_listener",
            Self::InvalidName => "invalid_name",
            Self::UnknownFriend => "unknown_friend",
            Self::AccountsNotAvailable => "accounts_not_available",
            Self::TableFull => "table_full",
            Self::GameStarted => "game_started",
            Self::PendingFull => "pending_full",
            Self::TableClosed => "table_closed",
            Self::NotApplied => "not_applied",
            Self::UnknownRequest => "unknown_request",
            Self::UnknownSeat => "unknown_seat",
            Self::FriendsFull => "friends_full",
            Self::HeroesFull => "heroes_full",
            Self::InvalidBody => "invalid_body",
            Self::Storage => "storage",
            Self::Engine => "engine",
            Self::CodeMismatch => "code_mismatch",
            Self::NotReady => "not_ready",
            Self::UnknownClue => "unknown_clue",
            Self::NoClueShown => "no_clue_shown",
            Self::NoParty => "no_party",
            Self::PartyNotReady => "party_not_ready",
            Self::NotHere => "not_here",
            Self::InFlight => "in_flight",
            Self::TooManyGuesses => "too_many_guesses",
            Self::NotThisRun => "not_this_run",
            Self::NotHost => "not_host",
            Self::HostKeyMismatch => "host_key_mismatch",
            Self::HostTaken => "host_taken",
            Self::NothingToContinue => "nothing_to_continue",
            Self::OpeningNotReady => "opening_not_ready",
            Self::AccountGrantExpired => "account_grant_expired",
            Self::AccountGrantInvalid => "account_grant_invalid",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }

    /// What the phone tells the player; the host's own sentence stays in the logs.
    pub fn player_words(self) -> &'static str {
        match self {
            Self::MissingKey | Self::InvalidKey | Self::UnknownKey => {
                "This phone is not at the table. Join again."
            }
            Self::UnknownHero => "That hero is not one you can play.",
            Self::NoPersona => "Your hero is not in the story yet.",
            Self::NothingAsked => "The table is not waiting on you right now.",
            Self::EmptyLine => "Say something first.",
            Self::PersonaTaken => "Someone else at the table plays that character.",
            Self::UnknownPersona => "The table does not know that character.",
            Self::NoHeroToPlay => "Choose your hero and lock in their look first.",
            Self::StaleAsk => "The table has moved on to a new question. Look again.",
            Self::UnknownThing => "That is not something you can step up to now.",
            Self::SaidChanged => "That line was already sent. Send your new words again.",
            Self::UnknownListener => "They are not here to hear you. Pick someone who is.",
            Self::InvalidName => "That name will not do. Try another.",
            Self::UnknownFriend => "The host does not know that friend.",
            Self::AccountsNotAvailable => "Signing in comes later. Join as a guest for now.",
            Self::TableFull => "The table is full.",
            Self::GameStarted => "The game has already started.",
            Self::PendingFull => "The host has too many requests. Try again soon.",
            Self::TableClosed => "The table has closed.",
            Self::NotApplied => "The table did not take that yet. Try again.",
            Self::UnknownRequest => "That request is no longer waiting.",
            Self::UnknownSeat => "Nobody holds that seat.",
            Self::FriendsFull => "The host's friends book is full.",
            Self::HeroesFull => "The host's hero library is full.",
            Self::CodeMismatch => "That is not this table's code. Check the code on the screen.",
            Self::NotReady => "The table cannot do that yet.",
            Self::UnknownClue => "That clue is not on the board.",
            Self::NoClueShown => "No clue is on the screen.",
            Self::NoParty => "Nobody is playing the day yet.",
            Self::PartyNotReady => "Everyone at the table needs a hero locked in first.",
            Self::NotHere => "That shop isn't here.",
            Self::InFlight => "That is still going through. Try again in a moment.",
            Self::TooManyGuesses => "Too many wrong codes. Wait a moment, then try again.",
            Self::NotThisRun => "That is not the table's current game.",
            Self::NotHost => "Only the host can do that.",
            Self::HostKeyMismatch => "That is not this table's host link.",
            Self::HostTaken => "This table already has a host.",
            Self::NothingToContinue => "There is no saved adventure to continue yet.",
            Self::OpeningNotReady => "The story is still being written.",
            Self::AccountGrantExpired => {
                "That sign-in link has expired. Open a fresh link from your dashboard."
            }
            Self::AccountGrantInvalid => {
                "That sign-in link isn't valid for this table. Join with the room code or open a fresh link."
            }
            Self::InvalidBody | Self::Storage | Self::Engine => SEAT_TROUBLE_WORDS,
        }
    }
}

impl ErrorTag for SeatErrorKind {
    fn from_tag(tag: &str) -> Option<Self> {
        Self::from_key(tag)
    }
}

/// A player route's answer as the phone reads it: a refusal reads as the `SeatErrorKind` it
/// names, or none for another tag (a body the host could not read, a guard refusal).
pub type SeatReply<T> = HostReply<T, SeatErrorKind>;

/// What the phone tells the player when the host refused for a reason it does not word.
pub const SEAT_TROUBLE_WORDS: &str = "That didn't reach the table; try again.";
