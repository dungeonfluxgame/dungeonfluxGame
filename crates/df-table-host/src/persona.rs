//! The personas of characters: who each is, what they do and how they talk, stored one file per
//! character for the dev API, a dialogue system and `scene cast`.
//!
//! A persona (`df_content::persona::Persona`) is stored in the playground's `personas` folder as
//! `<id>.persona.json`, whole or not at all, and links to a character of the shown scene by equal
//! text: its id has the grammar of a SAM layout label. A missing file is "no persona", never an
//! error; a file that does not read is a typed error naming the id. The ids in `RESERVED_IDS`
//! (`remove`, `generate`, `all`, ...) are words of the routes and the command line and cannot be
//! persona ids.
//!
//! Routes (each answers a `PersonaReply`, the shared dev envelope with a typed `PersonaError`):
//!
//! - `GET /dev/persona`: a `PersonaSummary` (id, display name, job) of each stored persona.
//! - `GET /dev/persona/{id}?audience=public|owner`: the persona. `public` (the default) is
//!   `Persona::public_view`; `owner` is everything, the character's drives and private backstory
//!   included. The dev API has no password and is for the operator only, so `owner` is not an
//!   access control: a client of the game never reads it.
//! - `POST /dev/persona`: a persona's JSON, checked and stored; it replaces a stored persona of
//!   the same id and answers its summary and whether it replaced or created.
//! - `POST /dev/persona/edit`: typed edits to a stored persona, all together or not at all.
//! - `POST /dev/persona/remove`: `{"id": ...}`, deletes the persona file. Its
//!   `<id>.backfills.json` stays: the record of what was invented is history, and a persona
//!   written later with the same id continues the sequence (owner decision 2026-11-06).
//! - `POST /dev/persona/generate` and `generate-cast`: the text service writes the persona of a
//!   named character of the shown scene, or of all of them at once.
//! - `POST /dev/persona/say`: the text service words a line from a character, cued on the scene.
//!   The character shows the wordless thinking indicator while it works; `speak: true` also
//!   voices the line and starts its clip with its bubble (`speech`).
//! - `POST /dev/persona/ask`, `coverage` and `backfill`, `GET /dev/persona/backfills?id=`: a
//!   question to a character, the judgement of whether the persona answers it, the filling of what
//!   it lacks by adding detail only, and the record of what was added. `coverage: false` skips
//!   the coverage question and the backfill (one model call); `speak: true` voices the line.
//! - `POST /dev/persona/perceive`, `perceive/scene` and `GET /dev/persona/thoughts`: what a
//!   character, or each of several, sees on the screen and is thinking about, and the thoughts
//!   kept (see `perceive`).
//!
//! The dev CLI's `persona` verbs are these routes. `scene cast` also lists the summary of each
//! cast member that has a stored persona; a persona file that does not read is left out of that
//! list (and recorded) and never stops the cast.
//!
//! Every model call is a deliberately fresh operation: a creative request, not an idempotent
//! command, so a retry pays again (owner decision 2026-11-06; see `generate`). Every persona
//! call goes to the persona model (`DF_TEXT_PERSONA_MODEL`, else the default) unless its request
//! names a `model` (see `text`).

#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub(crate) mod address;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod backfill;
pub(crate) mod check;
#[cfg(feature = "dev-surfaces")]
pub mod cli;
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) mod cli;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod converse;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod declare;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod edit_verbs;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod emotion_routes;
mod emotions;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod format;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub(crate) mod frame;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod frame_watch;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub(crate) mod generate;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod handles;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub(crate) mod hero_look;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub mod intent;
pub(crate) mod judge_route;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod line;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod line_judges;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub(crate) mod options;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod people_check;
pub(crate) mod perceive;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod plate;
pub mod request;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod reveal;
#[cfg(feature = "dev-surfaces")]
pub mod routes;
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) mod routes;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod state;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod state_view;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod storage;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub(crate) mod story;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub(crate) mod story_clues;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod story_items;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub(crate) mod story_mark;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub(crate) mod story_narrate;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod story_next;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod story_present;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod story_quest;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub(crate) mod story_way;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod walk_plates;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
pub(crate) mod world_experience;

#[cfg(feature = "dev-surfaces")]
pub use self::cli::{PersonaCommand, parse};
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) use self::cli::{PersonaCommand, parse};
pub use self::converse::ConverseError;
pub use self::emotions::EmotionError;
pub(crate) use self::handles::known_names;
pub(crate) use self::hero_look::hero_looks_from;
pub use self::plate::PlateStep;
pub(crate) use self::plate::reference_sheet_name;
pub(crate) use self::plate::{
    Painting, deliver_plate, image_limits, inventory_sheets, items_that_fit, sheets_for_gains,
};
pub use self::request::{PersonaError, PersonaSummary};
#[cfg(feature = "dev-surfaces")]
pub use self::routes::router_with;
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) use self::routes::router_with;
pub(crate) use self::state::load_state;
pub(crate) use self::storage::campaign_names;
#[cfg(all(test, feature = "dev-surfaces"))]
pub(crate) use self::storage::write_persona;
pub(crate) use self::storage::{stored_ids, summaries_of};
pub(crate) use self::walk_plates::{
    MadePlate, Spinner, WalkMoment, make_walk_plate, mark_walk, show_walk_plate, spinner_off,
    spinner_on,
};

#[cfg(test)]
mod ask_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod backfill_tests;
#[cfg(test)]
mod converse_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod declare_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod emotion_state_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
pub(crate) mod fixtures;
#[cfg(all(test, feature = "dev-surfaces"))]
mod frame_closing_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod frame_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod generate_tests;
#[cfg(test)]
mod handles_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod hero_look_tests;
#[cfg(test)]
mod intent_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod line_facts_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod line_tests;
#[cfg(test)]
mod people_check_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod perceive_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod persona_tests;
#[cfg(test)]
mod plate_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod reveal_picture_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod reveal_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod story_clues_tests;
#[cfg(test)]
mod story_items_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod story_narrate_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod story_next_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod story_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod story_way_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod voice_tests;
