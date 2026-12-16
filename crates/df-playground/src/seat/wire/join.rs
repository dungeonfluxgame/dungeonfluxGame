//! Seat identity keys, room status, hello handshake, and join request/status wire types.

use serde::{Deserialize, Serialize};

/// How many hexadecimal digits a seat key has: 256 random bits (REF-046).
pub const SEAT_KEY_DIGITS: usize = 64;
/// How far a phone shifts the time (milliseconds since the epoch) it makes an action's `said` at,
/// above the random bits that keep two actions of one millisecond apart: the host reads the time
/// back (`said >> SAID_TIME_SHIFT`) to tell an action older than anything it forgot.
pub const SAID_TIME_SHIFT: u32 = 22;

/// Whether `text` is a seat key as a phone makes one: `SEAT_KEY_DIGITS` lowercase hexadecimal
/// digits.
pub fn is_seat_key(text: &str) -> bool {
    text.len() == SEAT_KEY_DIGITS
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// `bytes` as lowercase hexadecimal digits, two to a byte: a seat key from 32 random bytes, and the
/// host's hash of one.
pub fn hex_digits(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Which kind of player holds a seat. The host decides it from the key or the approval; the phone
/// never does. The TV is never told it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayerKind {
    /// Anyone at the table, known by the key kept in this phone's browser.
    Guest,
    /// A friend on the host's account, approved by the host.
    Friend,
}

impl PlayerKind {
    pub const ALL: [Self; 2] = [Self::Guest, Self::Friend];

    pub fn key(self) -> &'static str {
        match self {
            Self::Guest => "guest",
            Self::Friend => "friend",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

/// Whether the room takes players.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoomState {
    /// The lobby gathers: a phone may take a seat.
    Gathering,
    /// The game has started: only a phone that holds a seat comes back.
    Playing,
    /// No table has been opened in the host's run. A table that ran and stopped is refused
    /// `SeatErrorKind::TableClosed` instead, and one the host cannot read is refused too: neither
    /// is ever answered `Closed`.
    Closed,
}

impl RoomState {
    pub const ALL: [Self; 3] = [Self::Gathering, Self::Playing, Self::Closed];

    pub fn key(self) -> &'static str {
        match self {
            Self::Gathering => "gathering",
            Self::Playing => "playing",
            Self::Closed => "closed",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.key() == key)
    }
}

/// `path::PLAY_ROOM`: the room as the phone shows it before anyone says who they are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomReply {
    /// Tonight's adventure's title, when the table shows one.
    pub adventure: Option<String>,
    /// The adventure's picture in the media library, when it has one.
    pub picture: Option<String>,
    /// The names of the players who hold a seat, by seat.
    pub players: Vec<String>,
    pub state: RoomState,
}

/// A friend profile the host keeps on the account, as "Who are you?" lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendCard {
    pub id: u64,
    pub name: String,
}

/// A seat the host gave this phone's key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatCard {
    pub seat: u64,
    pub name: String,
    pub kind: PlayerKind,
    /// The hero the player chose for this seat, or none until they choose one.
    pub hero: Option<u64>,
    /// Whether the chosen hero's look is locked in (its approved portrait made). Until it is, the
    /// player belongs in the look studio.
    #[serde(default)]
    pub hero_locked: bool,
    /// The character the seat's hero plays (`danny`), when the host bound one to it.
    #[serde(default)]
    pub plays: Option<String>,
}

/// `path::PLAY_HELLO`: what the host knows of this phone's key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum HelloReply {
    /// The key holds a seat the table has now: the phone goes straight to it.
    Seated { seat: SeatCard },
    /// The key holds a seat the table does not have now (the host restarted, say): "Continue as
    /// <name>" first, and the other ways in.
    Returning {
        seat: SeatCard,
        friends: Vec<FriendCard>,
    },
    /// The key is new here: "Who are you?".
    Unknown { friends: Vec<FriendCard> },
}

/// `path::PLAY_JOIN`: the way in the player chose. The seat always comes from the key. A new way
/// in carries the room code the table shows (`code`, as `lobby::model::room_code` writes it): a
/// code that is not the table's is refused `code_mismatch`. Coming back to the seat the key holds
/// needs none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum JoinRequest {
    /// Back to the seat the key holds.
    Returning,
    /// A guest with the name they typed (REF-061 name rule).
    Guest { name: String, code: String },
    /// A friend profile of the account; the host approves it.
    Friend { profile: u64, code: String },
    /// Signing in to one's own account with a portal-signed `DFACCT1:...` grant token.
    Account {
        code: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
    },
}

/// `path::PLAY_JOIN_CODE`'s body: the room code typed at Next, checked before the join choices
/// as a join checks it (`code_mismatch`, `too_many_guesses`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodeCheck {
    pub code: String,
}

/// `path::PLAY_JOIN_CODE`'s answer: the code is the table's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeTaken {}

/// `path::PLAY_JOIN` and `path::PLAY_JOIN_STATUS`: where this phone's request for a seat stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum JoinStatus {
    Seated {
        seat: SeatCard,
    },
    /// The host has not answered the request numbered `request` yet.
    AwaitingApproval {
        request: u64,
    },
    /// The host refused the request.
    Refused,
    /// The key has no seat and no request.
    NotAsked,
}
