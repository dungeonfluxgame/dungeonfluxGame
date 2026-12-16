//! The dungeon master's voice: a narrator who guides the players through the story the way a good
//! game master does at the table. At a moment of play (the party arriving somewhere or on its way
//! there (`approach`, kept under the way's stage), a clue just
//! seen, one just worked out, talk going round) the storyteller says whether a word from the
//! narrator would help and, when it would, words it: the scene's sights and sounds, what the
//! party has found recalled, and their eyes turned toward one thing still to look at, never what
//! is hidden and never which found pieces belong together (working that out is the players'
//! part). `POST /dev/persona/story/narrate` asks against a closed schema; the names judge refuses
//! a line that calls anyone by name, and the hidden judge (a model call against a closed schema)
//! one that tells or hints at what the players have not found (the truth, a secret, who is behind
//! the danger, what a look at a thing not yet looked at would show, which pieces work one another
//! out); a refused line is asked again with every reason so far. Each line said is kept in the
//! story per place, and the narrator is told its earlier ones there, so each adds to them.
//! `persona narrate` voices and shows the line.
//!
//! Two moments close a story and always speak. A `stand` is a hero's deed against the danger that
//! has struck where play is: its outcome is told by the deed, the roll made on it and what the
//! party holds and has done. An `epilogue` is the story's closing: what became of what the story
//! was about, from what happened in play and what was found, and what the party did not settle
//! left open. For both the narrator alone is given the story's truth (to judge a deed and to tell
//! the settled from the unsettled), and the hidden judge reads the line as it does every other.
//! An epilogue also takes the story's mark, the clue board and the turn cue off the shared screen
//! (`story_mark::close_story_screen`).
//!
//! A `danger` is the danger of a seated table's middle place coming upon the party
//! (`story_next`'s `NextMove::danger`, once a place): always spoken, told from the scene's
//! `danger` alone, and followed by the ask of what a player does about it (a deed then is a
//! `stand`).
//!
//! Audit lines: `PERSONA story_narrate place=.. moment=.. speak=.. duration_ms=..` and
//! `PERSONA story_narrate_retried place=.. why=names|hidden|authority|unreadable` (no story text).

mod authority;
mod facts;
mod prompts;
mod routes;
mod types;

#[cfg(test)]
pub use self::types::NarrateReply;
pub use self::types::{Moment, NarrateRequest, Told};

pub(super) use self::routes::{PERSONA_STORY_NARRATE, post_narrate, story_narration};

#[cfg(test)]
pub(super) use self::authority::{
    AuthorityVerdict, AuthorityViolationKind, StandVerdict, authority_schema,
    read_authority_verdict, validate_stand_verdict,
};
#[cfg(test)]
pub(super) use self::facts::{
    closing_facts, known_and_hidden, pounds, proof_complete, world_facts,
};
#[cfg(test)]
pub(super) use self::types::{read_narration, read_told};
