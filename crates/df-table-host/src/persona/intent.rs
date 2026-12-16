//! The intent judge of free roam (`planning/explore.md`, "The loop"): one line a player said for
//! their character is read into one intent from a closed set (move, look, talk, trade, act, done
//! or clarify) by Jev, one model call against a closed schema whose ids are the current scene's.
//! The scene is the host's own: the active place and its things (`world::place_items`), the
//! people of the shown plate's scan and the keepers of the place's stalls, by the names the
//! character knows them by (`seat_pages::listener_ids`, `seat_pages::people_of`), and which of
//! them sell (`world::inventory::shop_view`). The caller adds the scenario's ways (`@way` ids and
//! what each means), the distances its place design gave, the target of the approach under way,
//! the places the character has been (a move back to one names it, `revisit`) and what the player
//! picked on the phone. Code checks every id, enum and field of the answer
//! ([`validate::intent_of`]) and asks again with why (`line_judges::judge_until_valid`); a field
//! its kind does not use is left out, never a refusal, and a line no answer stood for is played as
//! an act (`INTENT fallback`), so no line is ever dropped. A line that does more than one thing
//! has up to two follow-on steps (`then`), each checked as an intent of its own. Nothing here
//! reads the words.
//!
//! Routes: `POST /dev/persona/intent` ([`IntentRequest`], answering an [`IntentReply`]) and
//! `POST /dev/persona/intent/scene` (the [`IntentScene`] alone, for the cards the caller offers).
//! Audit line: `INTENT judged speaker= kind= target= way= revisit= direction= distance=
//! distance_from= candidates= then= unused_field= ms=` and one `INTENT then speaker= step= kind=
//! ..` per follow-on (ids and keys only, never the line), or `INTENT fallback speaker= kind=act
//! ms=`.

mod cli;
mod prompt;
mod routes;
mod types;
mod validate;
mod validate_step;

#[cfg(test)]
pub(super) use self::cli::judge_lines;
pub use self::cli::{IntentCommand, PERSONA_INTENT_USAGE};
pub(super) use self::cli::{parse_intent, run};
#[cfg(test)]
pub(super) use self::prompt::scene_facts;
pub(crate) use self::routes::scene_of;
pub(super) use self::routes::{PERSONA_INTENT, PERSONA_INTENT_SCENE, post_intent, post_scene};
pub use self::types::{
    Approaching, DistanceSource, Intent, IntentKind, IntentReply, IntentRequest, IntentScene,
    IntentSceneRequest, IntentWay, MAXIMUM_FOLLOW_ONS, ScenePerson, SceneThing, ThingState,
    VisitedPlace,
};
#[cfg(test)]
pub(super) use self::validate::{IntentBounds, intent_of, read_intent};
