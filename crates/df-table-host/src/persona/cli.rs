//! The `persona` verbs of the dev command line: their grammar, the request each sends, and the
//! text of each answer.
//!
//! Every verb that changes a stored persona (`set`, `add`, `drop`, `secret`, `behavior`,
//! `trigger`, `voice`, `expertise`, `edit`) builds `PersonaEdit` values and sends them to the one
//! edit route; the host
//! applies them all together or not at all. `write`, `generate`, `say`, `ask`, `coverage`,
//! `backfill` and `backfills` have routes of their own, and so has `voice <id> generate`. The
//! questions to the model share the
//! options of `options` (`model=`, the guidance keys). A mistake in a file given to `write` or
//! `edit` is found here before anything is sent, as the same typed `PersonaError` a route
//! answers, in a `DevError::Rejected`.

mod client;
mod command;
mod parse;
mod parse_dialogue;
mod parse_story;
mod run;
mod usage;

pub(super) use self::client::{reply_value, send_edits};
pub use self::command::{GenerateTarget, PersonaCommand};
pub use self::parse::parse;
pub(super) use self::parse::{edit, flag, free_text, id_word};
pub use self::run::run;
pub use self::usage::{
    GUIDANCE_OPTIONS, LIST_FIELDS, PERSONA_ADD_USAGE, PERSONA_ADDRESSED_USAGE, PERSONA_ASK_USAGE,
    PERSONA_BACKFILL_USAGE, PERSONA_BACKFILLS_USAGE, PERSONA_BEHAVIOR_USAGE,
    PERSONA_CONVERSE_USAGE, PERSONA_COVERAGE_USAGE, PERSONA_DROP_USAGE, PERSONA_EDIT_USAGE,
    PERSONA_EMOTION_USAGE, PERSONA_EXPERTISE_USAGE, PERSONA_FRAME_EVERY_USAGE, PERSONA_FRAME_USAGE,
    PERSONA_GENERATE_USAGE, PERSONA_NARRATE_USAGE, PERSONA_QUEST_USAGE, PERSONA_REMOVE_USAGE,
    PERSONA_RIDDLE_USAGE, PERSONA_SAY_USAGE, PERSONA_SECRET_USAGE, PERSONA_SET_USAGE,
    PERSONA_SHOW_PICTURE_USAGE, PERSONA_SHOW_USAGE, PERSONA_STATE_USAGE, PERSONA_STORY_USAGE,
    PERSONA_TEMPERAMENT_USAGE, PERSONA_TRIGGER_USAGE, PERSONA_USAGE, PERSONA_VOICE_USAGE,
    PERSONA_WATCH_USAGE, PERSONA_WRITE_USAGE, TEXT_FIELDS,
};
