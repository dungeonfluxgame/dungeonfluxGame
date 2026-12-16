//! Request, response, and domain types plus shared bounds for the storyteller's next move.

use serde::{Deserialize, Serialize};

use crate::dev_http::DevReply;
use crate::persona::story::StoryRouteError;

/// The part of the players: they lead play.
pub(in crate::persona) const PLAYER: &str = "player";

/// The address of the route: POST a [`NextRequest`].
pub(in crate::persona) const PERSONA_STORY_NEXT: &str = "/dev/persona/story/next";

/// Why a `look` or `work_out` move of someone who is no player does not stand in a story played
/// from seats, as the audit line says it; the storyteller is told who and what to give instead.
pub(in crate::persona) const NOT_A_PLAYERS_LOOK: &str =
    "a look or work_out move by someone who is no player, at a table whose players are seated";

/// The answers refused in a row, for whatever reason, after which a move at a seated table is
/// handed to a player who is there (live run 3: 26 looks of townsfolk refused in a row over 8
/// minutes; live run 4: about 95 refused moves in a row, 1,160 s, before one stood).
pub(in crate::persona) const MAXIMUM_REFUSED_MOVES: usize = 3;

/// The goal of a seated player's own move: the game master sets none, since their player decides
/// at the table what their hero does (the runner asks the seat and never plays or shows a goal).
pub(in crate::persona) const PLAYERS_OWN_GOAL: &str = "Do or say what you choose.";

/// The lines each player has said at a place before the story's last before it is left whatever
/// the pace judge reads: about two turns each (run 110: the inn ran on with every clue found and
/// every player heard, the judge still waiting). The last place ends only with its truth.
pub(super) const LINES_EACH_TO_LEAVE: usize = 3;

/// How many times a judge is asked one question before the engine stops asking: an answer that
/// does not read is rare, and one asked again unchanged came back the same (live run 4: the
/// knowledge judge was asked one question a hundred times, 351 s of one move).
pub(in crate::persona) const JUDGE_ATTEMPTS: usize = 3;

/// What refuses a goal the knowledge judge gave no reading of (`judge`): unjudged, it is not
/// played, and the game master is asked for another move, which the judge is asked about afresh.
pub(in crate::persona) const KNOWLEDGE_UNREAD: &str =
    "the knowledge judge gave no reading of the goal";

/// The body of `POST /dev/persona/story/next`: where play is, who is there and what has been said.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NextRequest {
    /// The story's place play is at now (one of its scenes).
    pub place: String,
    /// Who is there: the ids in the shown picture.
    pub present: Vec<String>,
    /// The lines said so far, oldest first, each `<id>: <line>`.
    #[serde(default)]
    pub recent: Vec<String>,
    /// How many of `recent` were said before play came to this place.
    #[serde(default)]
    pub arrived: usize,
    /// Whether this is the first move at the place: someone already there sets the scene.
    #[serde(default)]
    pub opening: bool,
    /// Who made the last move (not an answer to one), when there was one: after someone who is
    /// not a player, a player moves, so townsfolk answer and nudge but never run the scene.
    #[serde(default)]
    pub after: Option<String>,
    /// The goal of the move before, when its speaker had no line for it (a line refused for
    /// letting a secret out early): the game master is asked for another move, told why.
    #[serde(default)]
    pub unplayed: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
}

/// What a move's goal has its speaker do, as the game master says it (`kind` of the answer,
/// closed in the schema and read in code).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveKind {
    /// They say something to someone: ask, answer, tell, press, confess.
    Talk,
    /// They do something that is no close look: react, go about their business, strike.
    Act,
    /// They look closely at a thing (examine, read, handle, test it) and say what it shows.
    Look,
    /// They put together aloud what was found.
    WorkOut,
    /// They go on to the next place.
    SetOff,
}

impl MoveKind {
    /// Every kind, in the order the schema lists them.
    pub(in crate::persona) const ALL: [Self; 5] = [
        Self::Talk,
        Self::Act,
        Self::Look,
        Self::WorkOut,
        Self::SetOff,
    ];

    /// The kind as the answer and the audit line write it: its serde name.
    pub fn key(self) -> &'static str {
        match self {
            Self::Talk => "talk",
            Self::Act => "act",
            Self::Look => "look",
            Self::WorkOut => "work_out",
            Self::SetOff => "set_off",
        }
    }

    pub(super) fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }

    /// Whether the move examines the story's evidence: a close look, or working it out.
    pub(in crate::persona) fn examines(self) -> bool {
        matches!(self, Self::Look | Self::WorkOut)
    }

    /// The kinds a move is asked among: every kind, or, for a move only someone who is no player
    /// may make at a seated table (`others_only`), talk and act: they neither examine the
    /// evidence nor lead the party off.
    pub(in crate::persona) fn offered(others_only: bool) -> Vec<Self> {
        if others_only {
            vec![Self::Talk, Self::Act]
        } else {
            Self::ALL.to_vec()
        }
    }
}

/// Why a move went to a seated player with no goal judged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Handed {
    /// Only seated players may move: the game master is not asked.
    PlayersTurn,
    /// The game master chose a seated player to move.
    Chosen,
    /// The game master's answers were refused [`MAXIMUM_REFUSED_MOVES`] times in a row.
    RefusedMoves,
    /// The danger of a middle place comes upon the party: the player is asked what they do.
    Danger,
}

impl Handed {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::PlayersTurn => "players_turn",
            Self::Chosen => "chosen",
            Self::RefusedMoves => "refused_moves",
            Self::Danger => "danger",
        }
    }
}

/// The game master's next move.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextMove {
    /// Who acts: a character there.
    pub speaker: String,
    /// Whom it is put to: another character there, or `ROOM`.
    pub to: String,
    /// What the goal has the speaker do, as the game master said it; none for a seated player's
    /// own move, which their player decides.
    pub kind: Option<MoveKind>,
    /// What the speaker sets out to do, said to them, naming nobody.
    pub goal: String,
    /// Whether the place has already given what its beat turns on (run 87: play lingered after).
    pub served: bool,
    /// The place the players set off for with this move, when they do.
    pub move_to: Option<String>,
    /// Whether the story's end is reached with this move.
    pub end: bool,
    /// Whether this move is the danger's strike (`strike_now`, made by one it holds): the line
    /// is the moment its speaker's purpose shows (run 24: the culprit's guidance kept him
    /// concealed, so his strike was hedged and never judged struck).
    #[serde(default)]
    pub strike: bool,
    /// Whether the danger of the place comes upon the party with this move: at a seated table's
    /// middle place whose scene has a `danger`, once, as the place first gives what it has. The
    /// move is a player's own: the dungeon master tells the danger first (`story narrate ...
    /// danger`) and that player is asked what they do about it. The way on stays open.
    #[serde(default)]
    pub danger: bool,
    /// Optional id of a pending structured encounter at this location that can be narrated now.
    #[serde(default)]
    pub encounter: Option<String>,
    /// Optional 3D tactical battle preset id declared by `encounter` (e.g. `bell_before_dusk_gate`).
    #[serde(default)]
    pub battle_preset: Option<String>,
    /// Optional id of a foreshadowed surprise ready to spring at this location now.
    #[serde(default)]
    pub surprise: Option<String>,
    /// Why the answers before this one were refused, oldest first, in the storyteller's handles:
    /// the play log shows what kept a move from standing (dungeon run 18: the strike was asked
    /// for again and again and the log said only "could not know yet").
    #[serde(default)]
    pub refused: Vec<String>,
}

/// The answer of the route.
pub type NextReply = DevReply<NextMove, StoryRouteError>;

/// The pace judge's answer at a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::persona) struct Pace {
    /// The place has given what it offers (at the last place: the story's end is reached).
    pub(in crate::persona) served: bool,
    /// The danger has struck there, not only shown its signs.
    pub(in crate::persona) struck: bool,
}

/// Where a move's speaker is going, as the knowledge judge weighs a goal against it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::persona) enum Departure<'a> {
    /// The place has not given what it offers: the players stay and take part there.
    Staying,
    /// The place has given what it offers: the players set off now for the place named.
    Leaving { to: &'a str },
    /// The players are on the way between two places: going on is neither asked nor refused.
    Travelling,
}

impl<'a> Departure<'a> {
    pub(super) fn going_to(self) -> Option<&'a str> {
        match self {
            Self::Leaving { to } => Some(to),
            Self::Staying | Self::Travelling => None,
        }
    }
}
