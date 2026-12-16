//! Seat view snapshot, session pool summary, live story/ask state, and background poll policy.

use serde::{Deserialize, Serialize};

use super::actions::PendingRoll;
use super::hero::{PendingChronicleOffer, SeatHeroProfile, TableHero};
use super::host::{
    HostStep, SavedAdventureSummary, StoryDraft, StoryOffers, StoryState, TvScreen,
};
use crate::scene::VisualDisplayMode;

/// Where the seat's table stands, as the host reads it from the seat's view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableStage {
    /// The lobby gathers the players.
    Gathering,
    /// The table has left the lobby: the game is on.
    Playing,
}

/// A player who holds a seat, as the seat's view lists them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TablePlayer {
    /// Seat number at the table (1..=6; 0 when omitted by older fixtures).
    #[serde(default)]
    pub seat: u64,
    pub name: String,
    /// At the table now; a player who holds the seat but has not come back is away.
    pub present: bool,
    pub ready: bool,
    /// This phone's own seat.
    pub you: bool,
    /// The hero the player plays, once they chose one.
    #[serde(default)]
    pub hero: Option<TableHero>,
}

/// `path::PLAY_SEAT_VIEW`: the seat's view of the table, as typed data the phone words itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatView {
    pub revision: u64,
    pub stage: TableStage,
    /// Whether this seat said it is ready.
    pub ready: bool,
    /// Whether the lobby offers this seat to say it is ready, or not ready.
    pub can_toggle_ready: bool,
    /// Whether the lobby offers this seat to start the game.
    #[serde(default)]
    pub can_start: bool,
    /// Everyone who holds a seat, by seat.
    pub players: Vec<TablePlayer>,
    /// What the table asks this seat now, when it asks something.
    pub ask: Option<SeatAsk>,
    /// The hero name of the seat currently being asked when it is another single player's turn.
    #[serde(default)]
    pub active_hero: Option<String>,
    /// Whether this seat's own submitted action is currently resolving on the server (`UI-01`).
    #[serde(default)]
    pub resolving_action: bool,
    /// The story as this seat's hero lives it, when the seat plays a character (boxed: the view
    /// travels in the seat machine's events).
    pub story: Option<Box<SeatStory>>,
    /// How the table's day for this seat ended, once it ended.
    #[serde(default)]
    pub day_end: Option<DayEnd>,
    /// Why the game did not start, in the player's words ("The game couldn't start: ..."), when a
    /// Start failed; the lobby is gathering again with nobody ready.
    #[serde(default)]
    pub start_problem: Option<String>,
    /// The Talk lines this seat sent that the table has not taken yet: queued, not said. A day
    /// that ends drops them, and this is none again.
    #[serde(default)]
    pub talk_waiting: u32,
    /// Whether this seat talks by voice now, and whether the table can write speech down at all.
    #[serde(default)]
    pub stt: SeatStt,
    /// A word from the table for this seat (the day's runner), shown until its next ask.
    #[serde(default)]
    pub notice: Option<String>,
    /// The roll the dungeon master called for this seat's hero and waits on: the phone shows the
    /// call as the shared screen does, and its Roll button answers it (`SeatAction::Roll`).
    #[serde(default)]
    pub pending_roll: Option<Box<PendingRoll>>,
    /// The last roll of this seat's hero as the shared screen showed it: the same card, drawn by
    /// the same renderer (`kit::roll_card`).
    #[serde(default)]
    pub last_roll: Option<Box<crate::fixture::RollView>>,
    /// The party's ask this seat was asked too, answered from another seat: who answered it. Shown
    /// until the seat's next ask.
    #[serde(default)]
    pub answered_by: Option<AnsweredBy>,
    /// Whether the room is private (streaming mode): the TV lobby hides both the join code and QR.
    #[serde(default)]
    pub room_private: bool,
    /// Whether this seat is the host: the phone that came in with the host link. Only the host
    /// starts the game and changes the room's privacy (`not_host` otherwise).
    #[serde(default)]
    pub is_host: bool,
    /// The host's name, when a host is seated; none until a phone claims the host seat.
    #[serde(default)]
    pub host_name: Option<String>,
    /// Which screen the TV shows: the home screen until the host picks what to play, then the
    /// lobby, then play. The host's phone draws its menu from it.
    #[serde(default)]
    pub tv_screen: TvScreen,
    /// Which screen of the host menu the host's phone draws (always `Menu` for another seat).
    #[serde(default)]
    pub host_step: HostStep,
    /// What the Story step offers; only to the host, and only while it is up.
    #[serde(default)]
    pub story_offers: Option<Box<StoryOffers>>,
    /// How the table's story stands.
    #[serde(default)]
    pub story_state: StoryState,
    /// Preview of the generated custom story while the host reviews it before accepting.
    #[serde(default)]
    pub story_draft: Option<Box<StoryDraft>>,
    /// Saved adventures the host can continue from the Continue screen, newest first.
    #[serde(default)]
    pub saved_adventures: Vec<SavedAdventureSummary>,
    /// Active 3D tactical battle for this seat's phone handset, when a combat encounter is live.
    #[serde(default)]
    pub active_battle: Option<crate::overlay::ActiveBattle>,
    /// End-of-run backstory/loot carry-over offer waiting for this player's decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_chronicle: Option<Box<PendingChronicleOffer>>,
    /// Shared session pool balance and spend summary visible to every seated player.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_pool: Option<SessionPoolSummary>,
    /// Audience-safe public hero profiles for seated heroes while waiting in the lobby.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub party_profiles: Vec<SeatHeroProfile>,
    /// Active TV visual display mode (default `full_frame`; host-toggleable to collage modes).
    #[serde(default)]
    pub visual_mode: VisualDisplayMode,
}

impl SeatView {
    /// Returns the public lobby hero profile matching `seat` (when non-zero), falling back to
    /// `hero_id`.
    pub fn hero_profile(&self, seat: u64, hero_id: Option<u64>) -> Option<&SeatHeroProfile> {
        self.party_profiles
            .iter()
            .find(|profile| seat != 0 && profile.seat == seat)
            .or_else(|| {
                hero_id.and_then(|id| {
                    self.party_profiles
                        .iter()
                        .find(|profile| profile.hero_id == id)
                })
            })
    }
}

/// Compact summary of the shared session pool carried on [`SeatView`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPoolSummary {
    pub balance_micro_usd: u64,
    pub total_contributed_micro_usd: u64,
    pub total_billed_micro_usd: u64,
    pub profit_margin_bps: u32,
    pub enforced: bool,
}

/// One player's cumulative contribution to the shared session pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolContributor {
    pub seat: String,
    pub contributed_micro_usd: u64,
}

/// `path::PLAY_SEAT_POOL` and `path::PLAY_SEAT_POOL_CONTRIBUTE` reply: full session pool status
/// for a seated player (host or non-host).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPoolView {
    pub balance_micro_usd: u64,
    pub total_contributed_micro_usd: u64,
    pub total_billed_micro_usd: u64,
    pub profit_margin_bps: u32,
    pub enforced: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub your_account_balance_micro_usd: Option<u64>,
    pub your_contributed_micro_usd: u64,
    #[serde(default)]
    pub contributors: Vec<PoolContributor>,
}

/// `path::PLAY_SEAT_POOL_CONTRIBUTE` request body: amount in whole US cents to add to the pool,
/// with an optional client-generated idempotency key (`operation_id`) to prevent double-debits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolContributeRequest {
    pub amount_cents: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
}

/// A party ask answered from another seat: the ask, the seat that answered first, its hero's name
/// and the words it answered with (a card's line, or its own words), as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnsweredBy {
    pub ask: u64,
    pub seat: u64,
    pub hero: String,
    pub said: String,
}

/// A seat's talking by voice: its own switch (off until the player turns it on; off again when
/// the host restarts or the seat changes hands), and whether the table has speech to text set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SeatStt {
    pub on: bool,
    pub available: bool,
}

/// How the day the table played for a seat ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DayEnd {
    /// The day could not start.
    NotStarted,
    /// The day stopped before its end.
    Failed,
    /// The day played to its end.
    Finished,
    /// The host paused and saved the adventure to continue later.
    Paused,
}

impl DayEnd {
    /// What the phone tells the player: what happened, and what to do now.
    pub fn player_words(self) -> (&'static str, &'static str) {
        match self {
            Self::NotStarted => (
                "The day could not start.",
                "You are back at the table: get ready to try again, or ask the host to look.",
            ),
            Self::Failed => (
                "The day stopped early.",
                "You are back at the table: get ready to try again, or ask the host to look.",
            ),
            Self::Finished => (
                "The day is over.",
                "You are back at the table: change your hero, get ready and start a new day.",
            ),
            Self::Paused => (
                "Adventure paused and saved.",
                "You are back at the table: continue it from the home menu whenever you're ready.",
            ),
        }
    }
}

/// A suggested answer to an ask: what its card says, and the line it sends, as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuggestedLine {
    pub label: String,
    pub line: String,
    /// The thing of the place the card is about (a look's), by its id.
    #[serde(default)]
    pub thing: Option<String>,
}

/// What kind of answer an ask wants, so the phone never reads the prompt to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskKind {
    /// A line in the character's own words.
    #[default]
    Line,
    /// Where the character goes next.
    Move,
    /// What the character steps up to and looks at closely.
    Look,
}

impl AskKind {
    pub const ALL: [Self; 3] = [Self::Line, Self::Move, Self::Look];

    pub fn key(self) -> &'static str {
        match self {
            Self::Line => "line",
            Self::Move => "move",
            Self::Look => "look",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

/// What the table asks a seat now: a short prompt, suggested answers, and a note (why the last
/// answer could not be taken, say).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatAsk {
    pub id: u64,
    #[serde(default)]
    pub kind: AskKind,
    pub prompt: String,
    pub cards: Vec<SuggestedLine>,
    pub note: Option<String>,
}

/// A line the table heard: a character's (by its id) or the narrator's (no speaker).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryLine {
    /// The line's own number, the same for as long as the host keeps it (a kept line names it).
    pub id: u64,
    pub speaker: Option<String>,
    /// Said by this seat's own character.
    pub you: bool,
    pub text: String,
}

/// The story as a seat's character lives it: where they are, the picture on the shared screen,
/// the lines heard so far (oldest first) and their own latest thought.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatStory {
    /// The character's name.
    pub hero: String,
    pub place: Option<String>,
    /// The picture the shared screen shows, in the media library.
    pub plate: Option<String>,
    pub lines: Vec<StoryLine>,
    /// What they last thought on seeing the screen: private to this seat. A thought the model
    /// reported as the character's private side is never here.
    pub thought: Option<SeatThought>,
}

/// A character's thought on seeing the screen, as its parts: the thought, what they saw (others,
/// never themself) and what they want.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatThought {
    pub thought: String,
    pub saw: Vec<String>,
    pub wanted: Vec<String>,
}

/// What a seat's line is: the answer to what the table asks now (a card, the Act page's
/// composer), or talk (the Talk page): a turn of its own that never answers the ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SayKind {
    #[default]
    Answer,
    Talk,
}

/// Whether the phone's background seat poll loop should issue a REST poll on this iteration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeatPollDecision {
    /// Suppress background REST polling (gRPC `WatchSeat` is live and healthy, or no poll needed).
    Skip,
    /// Issue a REST poll now (fallback when gRPC is down, pre-seat lobby polling, or visibility
    /// wake resync).
    Poll,
}

/// Decides whether the phone's background seat loop should issue a REST poll.
///
/// - Suppresses redundant 2s `/play/seat/view` & `/play/seat/pages` polling whenever
///   `watch_seat_grpc()` is live and healthy (`polling_seat_view && grpc_healthy`), except for an
///   immediate resync when the tab wakes back to visible (`woken && !document_hidden`).
/// - Automatically re-enables REST polling whenever `grpc_healthy == false`.
#[must_use]
pub const fn seat_background_poll_decision(
    has_poll: bool,
    polling_seat_view: bool,
    grpc_healthy: bool,
    document_hidden: bool,
    woken: bool,
) -> SeatPollDecision {
    if !has_poll {
        return SeatPollDecision::Skip;
    }
    if woken && !document_hidden {
        return SeatPollDecision::Poll;
    }
    if polling_seat_view && grpc_healthy {
        return SeatPollDecision::Skip;
    }
    SeatPollDecision::Poll
}

/// Computes the next wait duration (in milliseconds) for the phone's background seat poll loop:
/// - `HIDDEN_SEAT_POLL_MS` when `document_hidden` is true or when `watch_seat_grpc()` is healthy
///   (woken immediately on `visibilitychange` -> visible or gRPC stream disconnect).
/// - `SEAT_POLL_MS.max(retry_delay_ms)` during active foreground REST polling / fallback.
#[must_use]
pub fn seat_poll_wait_ms(
    polling_seat_view: bool,
    grpc_healthy: bool,
    document_hidden: bool,
    retry_delay_ms: u64,
) -> u64 {
    if document_hidden || (polling_seat_view && grpc_healthy) {
        crate::limits::HIDDEN_SEAT_POLL_MS.max(retry_delay_ms)
    } else {
        crate::limits::SEAT_POLL_MS.max(retry_delay_ms)
    }
}
