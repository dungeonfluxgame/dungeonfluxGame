//! The storyteller at the table: one move at a time, from what has actually been said. The plot
//! (`story.rs`) is prepared ahead like a game master's notes (the truth, the characters and their
//! secrets, the clues, the places and what each offers); play is never scripted. `POST
//! /dev/persona/story/next` asks the game master, against a closed schema, who acts next, whom
//! it is put to and what they set out to do, and whether the story's end has been reached. Before
//! it is asked, the pace judge says whether the place has already given what it offers (runs 91
//! and 92: left to the game master, play lingered long after); when it has, the move is the one
//! with which the players set off for the story's next place, and code sets it. Code checks every
//! id against who is there, and the names judge refuses a goal that calls someone by name; a
//! refused answer is asked again with why until a move stands, and so is one whose goal holds
//! what its speaker could not know yet (the knowledge judge: their guidance and secrets, what was
//! said, what is in sight).
//! A move says its kind (`kind`, one of `MoveKind`, closed in the schema and read in code).
//!
//! In a story played from seats (`Story::seated`) a seated player's move is their own: when only
//! seated players may move, or the game master chooses one, no goal is asked for or judged, and
//! the move comes back with no kind for the runner to ask the seat. When only people who are no
//! players may move, the game master is asked with `OTHERS_MOVE` in place of `PLAYERS_LEAD`,
//! without the facts only a close look serves (`unseen_here`, `seen`, `worked_out`) and with
//! `kind` closed to `talk` and `act` (live run 3: asked for the move that opens a place with the
//! players' looks in front of it, it answered a look for a townsperson 26 times running, and no
//! phone was asked). The backstop stays: a `look` or `work_out` move by someone who is no player
//! is refused and asked again with why. At a seated table no move is asked for without end:
//! after `MAXIMUM_REFUSED_MOVES` answers refused in a row, for whatever reason, the move is
//! handed to a seated player who is there, so a phone never waits on the game master.
//! The game master sees everyone under a `person-N` handle, with no name in the characters or
//! the cast, as the moves question does (`story::AuthorView`), and only who is there: someone of
//! the story elsewhere keeps their part for the plot, marked not here, with no handle.
//!
//! On the way between two places (`story_way`) the move is asked with the way's stage instead: the
//! players talk as they go, look at the thing worth a look or react; it never sets off or ends.
//!
//! Audit lines: `PERSONA story_next place=.. stage=.. served=.. speaker=.. to=.. move_to=.. end=..
//! strike=.. danger=.. kind=.. duration_ms=..`,
//! `PERSONA story_next_retried place=.. why=".."`, `PERSONA story_next_handed place=.. to=..
//! after_refusals=.. why=players_turn|chosen|refused_moves|danger`, `PERSONA story_danger place=..
//! to=.. way_on=open` (a seated table's middle place: its danger comes upon the party, once),
//! `PERSONA story_revealable place=.. secrets=.. revealable=.. duration_ms=..`,
//! `PERSONA judge_gave_up operation=.. after=..` (a judge of the story whose answer did not
//! read in [`JUDGE_ATTEMPTS`] asks: [`judge`]) and
//! `PERSONA refused verb=story error=<key>`; no story text reaches a log line.
//!
//! Once the danger has struck at the last place, the revealable judge says which secrets of those
//! there play has made revealable (their reveal conditions hold, by what the party found and what
//! was said), kept in the stored story until the findings change; the game master steers a player
//! to confront their holder with the proof, and the line route lets the holder confess them.

mod judges;
mod place;
mod prompts;
mod rules;
mod turn;
mod types;

pub use self::types::NextRequest;
#[cfg(test)]
pub use self::types::{MoveKind, NextMove, NextReply};

pub(super) use self::judges::judge;
pub(super) use self::rules::{gave_up_line, next_place, the_look};
pub(super) use self::turn::{next_story_move, post_next};
pub(super) use self::types::{JUDGE_ATTEMPTS, PERSONA_STORY_NEXT, PLAYER};

#[cfg(test)]
pub(super) use self::rules::{
    every_player_said, every_player_spoke, fewest_spoken, own_part, parse_move, parse_next,
    party_found, read_knowledge, read_revealable, read_served, revealable_fact, still_judged,
    strikes, tell_only_who_is_here, told_aloud, turn_speakers,
};
#[cfg(test)]
pub(super) use self::types::{
    Departure, KNOWLEDGE_UNREAD, MAXIMUM_REFUSED_MOVES, NOT_A_PLAYERS_LOOK, PLAYERS_OWN_GOAL, Pace,
};
