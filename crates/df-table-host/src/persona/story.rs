//! The story a scene plays out, plotted by the narrative engine's storyteller before anyone
//! speaks (`planning/narrative-engine.md`, authoring: an arc with its phases and beats, the facts
//! it rests on and a hook for each character). One model call against a closed schema; code
//! checks every id and kind, and trusts none of the answer; it refuses no answer for its length
//! or its number of entries (a dev tool, no limits).
//!
//! The plot holds the public charge, the truth behind it, who is behind it and why, the evidence
//! and what gives each piece away, the beats of each scene and, for every character, the
//! `NarrativeGuidance` the persona engine already takes: what that character must know, claim
//! and hide. The truth as a whole is kept for tooling only and never put in a character's prompt:
//! each character gets only its own guidance (`persona story apply`), through the same generation
//! and backfill as any other guided persona, so what a character knows is what its hook says.
//!
//! `POST /dev/persona/story` plots and stores `persona/story.json`; `GET` shows it. `POST
//! /dev/persona/story/reset` clears a run's play state (what was found, the narrator's lines,
//! where the danger struck and what it made revealable, where play is, the stuck-party count)
//! and keeps the plot and its
//! reference sheets,
//! so a replay starts clean (`PERSONA story_reset items=..`). Audit lines:
//! `PERSONA story_plotted characters=.. beats=.. evidence=.. duration_ms=..`, `PERSONA
//! story_moves scene=.. moves=.. duration_ms=..`, `PERSONA story_moves_retried scene=..`, `PERSONA
//! story_names scene=.. texts=.. named=..` and `PERSONA refused verb=story error=<key>`; no story
//! text reaches a log line.
//!
//! A persona written for a story's own new character belongs to that story: when a story is
//! kept (plotted or authored), the ids of its new characters are recorded beside it
//! (`story_made.json`: id and the story's title, `record_story_made`), and the plot writer of
//! another story is offered only the stored personas that are in no such record, at most
//! `MAXIMUM_OFFERED_OTHERS` of them (`offered_others`). `PERSONA story_made recorded=..
//! total=..` and `PERSONA story_offered others=.. story_made=..`.

mod cli;
mod judge;
mod parse;
mod prompts;
mod routes;
mod storage;
mod types;

#[cfg(test)]
mod tests;

pub use self::types::{
    AuthorRequest, HeldSecret, Revealable, Story, StoryBeat, StoryCharacter, StoryError,
    StoryEvidence, StoryItem, StoryNarration, StoryReply, StoryRequest, StoryRouteError,
    StoryScene,
};
#[cfg(test)]
pub use self::types::StoryMove;

pub(crate) use self::parse::check_story_coherence;
pub(crate) use self::routes::{install_story, plot_from_setup, router_with};
pub(crate) use self::storage::{
    authored_looks, present_beyond_picture, read_story, seat_heroes, story_path, write_story,
};
pub(crate) use self::types::replace_story_players;

pub(super) use self::cli::{
    apply_story, author_story, picture_cast, plot_scene_moves, plot_story, reset_story,
    scene_beats, show_story,
};
pub(super) use self::judge::{AuthorView, Question, ask_once, author_view, names_in};
pub(super) use self::parse::{flag_of, plain_id, text_of};
pub(super) use self::prompts::WAYS_INSTRUCTION;
pub(super) use self::routes::{StoryRoutes, refused, stored_story};
pub(super) use self::types::{PERSONA_STORY, ROOM, malformed, with_ids};

#[cfg(test)]
pub(super) use self::cli::guidance_with_backstory;
#[cfg(test)]
pub(super) use self::parse::{parse_moves, parse_story, read_names, with_scene_moves};
#[cfg(test)]
pub(super) use self::prompts::story_schema;
#[cfg(test)]
pub(super) use self::storage::{note_story_made, offered_others};
#[cfg(test)]
pub(super) use self::types::{MAXIMUM_OFFERED_OTHERS, PERSONA_STORY_RESET, without_play};

#[cfg(test)]
pub(crate) const SHIPPED_SAMPLER: &str =
    include_str!("../../../../assets/playground/stories/the-bell-before-dusk.json");

/// Load the sampler the same way the chooser does for a table with no existing personas.
#[cfg(test)]
pub(crate) fn shipped_sampler() -> Story {
    let authored = serde_json::from_str(SHIPPED_SAMPLER).expect("the sampler is JSON");
    self::parse::parse_authored(authored, &[])
        .expect("the shipped adventure passes story validation")
}
