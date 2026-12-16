//! Seated player actions, outcomes, rolls, casts, and clue board mutation wire types.

use serde::{Deserialize, Serialize};

use super::host::HostChoice;
use super::join::SeatCard;
use super::view::SeatStt;
use crate::clues::ClueNote;
use crate::fixture::{RollMode, RollOutcome, RollTarget};

/// A lobby action a seat sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LobbyStep {
    Ready,
    Unready,
    Leave,
    /// Start the game: the lobby takes it once every seat at the table is ready.
    Start,
}

impl LobbyStep {
    pub const ALL: [Self; 4] = [Self::Ready, Self::Unready, Self::Leave, Self::Start];

    /// The lobby's offer id for the action (`df_table::lobby::LobbyAction`'s key).
    pub fn key(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Unready => "unready",
            Self::Leave => "leave",
            Self::Start => "start",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.key() == key)
    }
}

/// What the table did with a seat's action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum SeatIntentReply {
    Applied,
    /// The table declined it, with the sentence the seat is shown.
    Declined {
        reason: String,
    },
    /// The seat left the table; the key no longer holds it. Once the game has started the seat
    /// stays reserved for the player, who has left the game and returns by rejoining.
    Left,
}

/// Everything a seated phone does at the table, as one typed action (`path::PLAY_SEAT_ACTION`).
/// Every action carries the phone's own id for it, `said`: made once per action and sent again
/// with a retry, so the same id and body is answered as before and done once, and the same id with
/// another body is refused `said_changed`. The seat comes from the key, never from the body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum SeatAction {
    /// The player's line answers what the table asks (`ask`, the ask the phone shows: an answer to
    /// an ask no longer open is refused `stale_ask`); a card's line names the thing it is about.
    Answer {
        said: u64,
        #[serde(default)]
        ask: Option<u64>,
        text: String,
        #[serde(default)]
        to: Option<String>,
        #[serde(default)]
        thing: Option<String>,
    },
    /// The player's line as a turn of its own, to someone here or the room.
    Talk {
        said: u64,
        text: String,
        #[serde(default)]
        to: Option<String>,
    },
    /// A step in the lobby: ready, not ready, start the day, leave the table.
    Lobby { said: u64, step: LobbyStep },
    /// The hero the player plays at their seat, one of their own.
    Hero { said: u64, hero: u64 },
    /// The seat's own switch for talking by voice.
    Voice { said: u64, on: bool },
    /// A choice from the host menu, which steers what the TV shows. Refused `not_host` from any
    /// seat but the host's.
    Host {
        said: u64,
        choice: HostChoice,
        /// The host's own words for a story (`HostChoice::Custom`); none for any other choice.
        #[serde(default)]
        text: Option<String>,
    },
    /// Keep something in the seat's notebook.
    Note {
        said: u64,
        note: crate::pages::wire::NoteAsk,
    },
    /// What the seat's hands do with a thing it carries.
    Bag {
        said: u64,
        bag: crate::pages::wire::BagAct,
    },
    /// Roll the dice the dungeon master called for (`SeatView::pending_roll`), by the call's id:
    /// the host rolls them; the phone never names a number.
    Roll { said: u64, call: String },
    /// Show the clue of the clue board `clue` (its id) to the whole table, full screen, in place
    /// of the one shown.
    ShowClue { said: u64, clue: String },
    /// Take the clue shown to the whole table away; any seat may.
    CloseClue { said: u64 },
    /// Buy `qty` of the item `item` (its catalog id) at the shop `shop` (its id).
    Buy {
        said: u64,
        shop: String,
        item: String,
        qty: u32,
    },
    /// Cast the spell `spell` (its catalog id) at `level`: 0 for a cantrip, the spell's own level
    /// as a Ritual (`as_ritual`), else the level of the slot to spend.
    Cast {
        said: u64,
        spell: String,
        level: u8,
        #[serde(default)]
        as_ritual: bool,
        /// The source of the grant cast (`class`, `feat`, `species`, `feature`): the grant the
        /// button shows, so another grant's ability or free use never answers for it.
        #[serde(default)]
        source: Option<String>,
    },
    /// Travel to a visible, reachable place on the Living Atlas map (`place_id`).
    Travel { said: u64, place_id: String },
}

impl SeatAction {
    /// Whether the action spends or gives up something (a purchase, using or dropping a thing):
    /// the phone must be able to keep its `said` before it sends one, or a lost answer and a
    /// reload could do it twice.
    pub fn spends(&self) -> bool {
        use crate::pages::wire::BagAct;
        matches!(
            self,
            Self::Buy { .. }
                | Self::Bag {
                    bag: BagAct::Use { .. } | BagAct::Drop { .. },
                    ..
                }
        )
    }

    /// The phone's id for the action.
    pub fn said(&self) -> u64 {
        match self {
            Self::Answer { said, .. }
            | Self::Talk { said, .. }
            | Self::Lobby { said, .. }
            | Self::Hero { said, .. }
            | Self::Voice { said, .. }
            | Self::Host { said, .. }
            | Self::Note { said, .. }
            | Self::Bag { said, .. }
            | Self::Roll { said, .. }
            | Self::ShowClue { said, .. }
            | Self::CloseClue { said }
            | Self::Buy { said, .. }
            | Self::Cast { said, .. }
            | Self::Travel { said, .. } => *said,
        }
    }

    /// The action with the id `said` in place of its own: two actions are the same when they are
    /// equal but for their ids.
    pub fn with_said(&self, id: u64) -> Self {
        let mut action = self.clone();
        match &mut action {
            Self::Answer { said, .. }
            | Self::Talk { said, .. }
            | Self::Lobby { said, .. }
            | Self::Hero { said, .. }
            | Self::Voice { said, .. }
            | Self::Host { said, .. }
            | Self::Note { said, .. }
            | Self::Bag { said, .. }
            | Self::Roll { said, .. }
            | Self::ShowClue { said, .. }
            | Self::CloseClue { said }
            | Self::Buy { said, .. }
            | Self::Cast { said, .. }
            | Self::Travel { said, .. } => *said = id,
        }
        action
    }

    /// The action's closed key, its `"action"` tag.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Answer { .. } => "answer",
            Self::Talk { .. } => "talk",
            Self::Lobby { .. } => "lobby",
            Self::Hero { .. } => "hero",
            Self::Voice { .. } => "voice",
            Self::Host { .. } => "host",
            Self::Note { .. } => "note",
            Self::Bag { .. } => "bag",
            Self::Roll { .. } => "roll",
            Self::ShowClue { .. } => "show_clue",
            Self::CloseClue { .. } => "close_clue",
            Self::Buy { .. } => "buy",
            Self::Cast { .. } => "cast",
            Self::Travel { .. } => "travel",
        }
    }
}

/// What an action came to (`path::PLAY_SEAT_ACTION`'s answer), one variant per kind of action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "done", rename_all = "snake_case")]
pub enum SeatOutcome {
    /// An answer or talk was taken: the ask it answered, none for talk.
    Said { ask: Option<u64> },
    /// What the lobby did with the step.
    Lobby { lobby: SeatIntentReply },
    /// The seat plays the hero now.
    Hero { seat: SeatCard },
    /// The seat's switch for talking by voice, as it is now.
    Voice { stt: SeatStt },
    /// The host's choice was done: the TV shows what it asked for (`SeatView::tv_screen`).
    Hosted { choice: HostChoice },
    /// The note kept.
    Noted { note: crate::pages::wire::NoteKept },
    /// What the bag holds of the item now, and whether terms wait for an answer.
    Bag { bag: crate::pages::wire::BagDone },
    /// The called roll was answered: the host rolls it, and the seat's view shows the card.
    Rolled { call: String },
    /// The clue shows to the whole table now.
    ClueShown { clue: String },
    /// The clue shown to the whole table, when one was, is taken away.
    ClueClosed { clue: Option<String> },
    /// The spell was cast: the slot is spent and the dungeon master narrates it.
    Cast { cast: CastDone },
    /// The purchase was made: coins and goods moved together.
    Bought { buy: crate::pages::wire::BuyDone },
    /// A map travel request was submitted to the turn loop for `place_id`.
    Traveled { place_id: String },
}

/// A spell the seat's hero cast, as the phone shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CastDone {
    /// The spell's catalog id.
    pub spell: String,
    pub name: String,
    /// The level it was cast at: 0 for a cantrip.
    pub level: u8,
    pub ritual: bool,
    /// The level of the slot spent; none for a cantrip or a Ritual.
    pub slot_spent: Option<u8>,
    /// The spell slots of every level left.
    pub slots_left: u8,
    /// What the spell does.
    pub summary: String,
}

/// `path::PLAY_SEAT_ROLL`'s body: the check of the seat's hero sheet the player taps on the Roll
/// page, and the thing in sight it is about, when it is about one (`about`, a thing id of the
/// place). The host's check judge sets the difficulty from the scene and the host rolls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeatRoll {
    pub check: SeatCheck,
    #[serde(default)]
    pub about: Option<String>,
}

/// A check of the hero sheet: an ability check or a saving throw by the sheet's short ability key
/// (`str`, as `SheetAbility::key`), or a skill check by the rules' skill key (`athletics`,
/// `animal_handling`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SeatCheck {
    Ability { ability: String },
    Skill { skill: String },
    Save { ability: String },
}

/// `path::PLAY_SEAT_ROLL`'s answer: the roll as the host made it, or why the dungeon master called
/// none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
pub enum SeatRolled {
    /// The d20 kept, what the sheet adds to it, the total, the difficulty it is set against and
    /// the verdict.
    Rolled {
        roll: i32,
        modifier: i32,
        total: i32,
        dc: Option<i32>,
        outcome: Option<RollOutcome>,
    },
    /// The check judge found the check does not fit the scene now; `reason` is its reason key.
    NotCalled { reason: String },
}

/// A roll the dungeon master called for the seat's hero, waiting for the player to roll it: the
/// table is paused on it until the seat answers, and the host rolls the dice when it does. There
/// is no deadline and nobody rolls for the player: a player who leaves the game withdraws the roll
/// (the card goes from the seat's view), and the table goes on without them. The phone names
/// nothing but `roll_id` back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingRoll {
    pub roll_id: String,
    /// The test in the dungeon master's words ("Athletics, Strength").
    pub title: String,
    /// The roll's kind by its rules key (`ability_check`, `saving_throw`, `attack_roll`,
    /// `initiative`, `death_save`, `damage`, ...).
    pub kind: String,
    /// The ability by its rules key (`strength`), when the roll names one.
    #[serde(default)]
    pub ability: Option<String>,
    /// The skill by its rules key (`athletics`), when the roll names one.
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default)]
    pub mode: RollMode,
    /// The difficulty or Armor Class the total is set against, when the roll has one.
    #[serde(default)]
    pub target: Option<RollTarget>,
}

/// Seat route path to dismiss/delete a clue from the live clue board (`ALPHA-126`).
pub const PLAY_SEAT_CLUES_DELETE: &str = "/play/seat/clues/delete";
/// Seat route path to undo/restore a previously dismissed clue (`ALPHA-126`).
pub const PLAY_SEAT_CLUES_RESTORE: &str = "/play/seat/clues/restore";
/// Seat route path to combine 2+ clues into one consolidated clue (`ALPHA-135`).
pub const PLAY_SEAT_CLUES_COMBINE: &str = "/play/seat/clues/combine";
/// Seat route path to queue a metered visual evidence illustration for a clue (`ALPHA-125`).
pub const PLAY_SEAT_CLUES_ILLUSTRATE: &str = "/play/seat/clues/illustrate";

/// Request body for `POST PLAY_SEAT_CLUES_DELETE`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClueDeleteRequest {
    pub clue_id: String,
}

/// Reply for `POST PLAY_SEAT_CLUES_DELETE`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClueDeleteReply {
    pub clue_id: String,
    pub remaining: usize,
}

/// Request body for `POST PLAY_SEAT_CLUES_RESTORE`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClueRestoreRequest {
    pub clue_id: String,
}

/// Reply for `POST PLAY_SEAT_CLUES_RESTORE`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClueRestoreReply {
    pub clue: ClueNote,
    pub total: usize,
}

/// Request body for `POST PLAY_SEAT_CLUES_COMBINE`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClueCombineRequest {
    pub clue_ids: Vec<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
}

/// Reply for `POST PLAY_SEAT_CLUES_COMBINE`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClueCombineReply {
    pub clue: ClueNote,
    pub merged_count: usize,
    pub total: usize,
}

/// Request body for `POST PLAY_SEAT_CLUES_ILLUSTRATE`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClueIllustrateRequest {
    pub clue_id: String,
}

/// Reply for `POST PLAY_SEAT_CLUES_ILLUSTRATE`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClueIllustrateReply {
    pub clue_id: String,
    pub media: String,
    pub status: String,
}
