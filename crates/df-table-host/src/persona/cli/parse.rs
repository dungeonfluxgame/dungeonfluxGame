//! Top-level `persona` CLI grammar, shared parsing helpers, and CRUD/generation/backfill verbs.

use std::path::PathBuf;

use df_content::persona::backfill::{FILLABLE, Gap};
use df_content::persona::{MAXIMUM_ID_CHARS, PersonaEdit, PersonaField, PersonaId};

use super::command::{GenerateTarget, PersonaCommand};
use super::parse_dialogue::{
    parse_addressed, parse_converse, parse_frame, parse_frame_every, parse_narrate, parse_say,
    parse_show_picture, parse_watch,
};
use super::parse_story::{parse_quest, parse_riddle, parse_story};
use super::usage::{
    LIST_FIELDS, PERSONA_ADD_USAGE, PERSONA_ASK_USAGE, PERSONA_BACKFILL_USAGE,
    PERSONA_BACKFILLS_USAGE, PERSONA_COVERAGE_USAGE, PERSONA_DROP_USAGE, PERSONA_EDIT_USAGE,
    PERSONA_GENERATE_USAGE, PERSONA_REMOVE_USAGE, PERSONA_SET_USAGE, PERSONA_SHOW_USAGE,
    PERSONA_USAGE, PERSONA_WRITE_USAGE, TEXT_FIELDS,
};
use crate::command::{CommandError, bad_choice};
use crate::persona::edit_verbs::{
    parse_behavior, parse_emotion, parse_expertise, parse_secret, parse_state, parse_temperament,
    parse_trigger, parse_voice,
};
use crate::persona::options::{GUIDANCE_KEYS, asking_from, take_options};
use crate::persona::request::Audience;
use crate::persona::storage::{RESERVED_IDS, persona_id};

/// `word` as a persona id, or the refusal naming the rule.
pub(in crate::persona) fn id_word(word: &str) -> Result<PersonaId, CommandError> {
    persona_id(word).map_err(|_| {
        bad_choice(
            "id",
            word,
            format!(
                "1 to {MAXIMUM_ID_CHARS} letters, digits, '-' or '_', and none of: {}",
                RESERVED_IDS.join(", ")
            ),
        )
    })
}

/// `word` as one of `allowed`, or the refusal listing them.
fn field_word(word: &str, allowed: &[PersonaField]) -> Result<PersonaField, CommandError> {
    PersonaField::from_key(word)
        .filter(|field| allowed.contains(field))
        .ok_or_else(|| {
            let keys: Vec<&str> = allowed.iter().map(|field| field.key()).collect();
            bad_choice("field", word, keys.join(", "))
        })
}

/// A command that edits `id` with `edits`.
pub(in crate::persona) fn edit(
    id: &str,
    edits: Vec<PersonaEdit>,
) -> Result<PersonaCommand, CommandError> {
    Ok(PersonaCommand::Edit {
        id: id_word(id)?,
        edits,
    })
}

/// The text of `words` as one string, or `usage` when there is none.
pub(in crate::persona) fn free_text(
    words: &[String],
    usage: &'static str,
) -> Result<String, CommandError> {
    if words.is_empty() {
        Err(CommandError::Usage(usage))
    } else {
        Ok(words.join(" "))
    }
}

pub(in crate::persona) fn flag(key: &'static str, value: &str) -> Result<bool, CommandError> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(bad_choice(key, value, "true or false")),
    }
}

/// The `recent=` lines and the `from=` speaker among `given`: the talk a line is said in.
pub(super) fn talk_from(
    given: &[(&str, &str)],
) -> Result<(Vec<String>, Option<String>), CommandError> {
    let recent = given
        .iter()
        .filter(|(key, _)| *key == "recent")
        .map(|(_, value)| (*value).to_owned())
        .collect();
    let mut asked_by = None;
    for (_, value) in given.iter().filter(|(key, _)| *key == "from") {
        if asked_by.replace((*value).to_owned()).is_some() {
            return Err(CommandError::DuplicateKey("from".to_owned()));
        }
    }
    Ok((recent, asked_by))
}

/// The `keep_back=` options of a `persona say` or `persona ask`: the secrets an earlier line was
/// refused for letting out.
pub(super) fn kept_back(given: &[(&str, &str)]) -> Vec<String> {
    given
        .iter()
        .filter(|(key, _)| *key == "keep_back")
        .map(|(_, id)| (*id).to_owned())
        .collect()
}

/// Every value given for `key`, in order.
pub(super) fn values_of(given: &[(&str, &str)], key: &str) -> Vec<String> {
    given
        .iter()
        .filter(|(seen, _)| *seen == key)
        .map(|(_, value)| (*value).to_owned())
        .collect()
}

fn parse_generate(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let usage = || CommandError::Usage(PERSONA_GENERATE_USAGE);
    let [target, rest @ ..] = words else {
        return Err(usage());
    };
    let target = if target == "all" {
        GenerateTarget::All
    } else {
        GenerateTarget::Character(id_word(target)?)
    };
    let keys = [&["overwrite", "unplaced", "model"][..], &GUIDANCE_KEYS].concat();
    let (given, rest) = take_options(rest, &keys);
    let mut overwrite = false;
    for (_, value) in given.iter().filter(|(key, _)| *key == "overwrite") {
        overwrite = flag("overwrite", value)?;
    }
    let mut unplaced = false;
    for (_, value) in given.iter().filter(|(key, _)| *key == "unplaced") {
        unplaced = flag("unplaced", value)?;
    }
    if unplaced && target == GenerateTarget::All {
        return Err(usage());
    }
    let hint = match rest {
        [] => None,
        [word, text @ ..] if word == "hint" && !text.is_empty() => Some(text.join(" ")),
        _ => return Err(usage()),
    };
    Ok(PersonaCommand::Generate {
        target,
        overwrite,
        unplaced,
        hint,
        asking: asking_from(&given)?,
    })
}

fn parse_ask(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let [character, rest @ ..] = words else {
        return Err(CommandError::Usage(PERSONA_ASK_USAGE));
    };
    let keys = [
        &[
            "model",
            "backfill",
            "coverage",
            "speak",
            "situation",
            "recent",
            "from",
            "keep_back",
        ][..],
        &GUIDANCE_KEYS,
    ]
    .concat();
    let (given, question) = take_options(rest, &keys);
    let (recent, asked_by) = talk_from(&given)?;
    let (mut backfill, mut backfill_sync, mut coverage, mut speak) = (true, false, false, false);
    let mut situation = None;
    for &(key, value) in &given {
        match key {
            "backfill" if value == "sync" => backfill_sync = true,
            "backfill" => backfill = flag("backfill", value)?,
            "coverage" => coverage = flag("coverage", value)?,
            "speak" => speak = flag("speak", value)?,
            "situation" => situation = Some(value.to_owned()),
            _ => {}
        }
    }
    Ok(PersonaCommand::Ask {
        character: id_word(character)?,
        question: free_text(question, PERSONA_ASK_USAGE)?,
        backfill,
        backfill_sync,
        coverage,
        speak,
        situation,
        recent,
        asked_by,
        keep_back: kept_back(&given),
        asking: asking_from(&given)?,
    })
}

fn parse_coverage(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let [character, rest @ ..] = words else {
        return Err(CommandError::Usage(PERSONA_COVERAGE_USAGE));
    };
    let keys = [&["model"][..], &GUIDANCE_KEYS].concat();
    let (given, question) = take_options(rest, &keys);
    Ok(PersonaCommand::Coverage {
        character: id_word(character)?,
        question: free_text(question, PERSONA_COVERAGE_USAGE)?,
        asking: asking_from(&given)?,
    })
}

/// `field:topic` as a gap, or the refusal listing the fields a backfill can fill.
fn gap_word(word: &str) -> Result<Gap, CommandError> {
    let fillable = || {
        let keys: Vec<&str> = FILLABLE.iter().map(|field| field.key()).collect();
        keys.join(", ")
    };
    let (field, topic) = word
        .split_once(':')
        .filter(|(_, topic)| !topic.trim().is_empty())
        .ok_or_else(|| bad_choice("gap", word, "<field>:<topic>"))?;
    let field = PersonaField::from_key(field)
        .filter(|field| FILLABLE.contains(field))
        .ok_or_else(|| bad_choice("gap field", field, fillable()))?;
    Ok(Gap {
        field,
        topic: topic.to_owned(),
        filled: None,
    })
}

fn parse_backfill(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let [character, rest @ ..] = words else {
        return Err(CommandError::Usage(PERSONA_BACKFILL_USAGE));
    };
    let keys = [&["gap", "model"][..], &GUIDANCE_KEYS].concat();
    let (given, rest) = take_options(rest, &keys);
    if !rest.is_empty() {
        return Err(CommandError::Usage(PERSONA_BACKFILL_USAGE));
    }
    let gaps = given
        .iter()
        .filter(|(key, _)| *key == "gap")
        .map(|(_, value)| gap_word(value))
        .collect::<Result<Vec<_>, _>>()?;
    if gaps.is_empty() {
        return Err(CommandError::Usage(PERSONA_BACKFILL_USAGE));
    }
    Ok(PersonaCommand::Backfill {
        character: id_word(character)?,
        gaps,
        asking: asking_from(&given)?,
    })
}

/// Reads the words after `persona`.
pub fn parse(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let Some((verb, rest)) = words.split_first() else {
        return Ok(PersonaCommand::List);
    };
    match (verb.as_str(), rest) {
        ("list", []) => Ok(PersonaCommand::List),
        ("show", [id]) => Ok(PersonaCommand::Show {
            id: id_word(id)?,
            audience: Audience::Public,
        }),
        ("show", [id, owner]) if owner == "owner" => Ok(PersonaCommand::Show {
            id: id_word(id)?,
            audience: Audience::Owner,
        }),
        ("show", _) => Err(CommandError::Usage(PERSONA_SHOW_USAGE)),
        ("write", [id, file]) => Ok(PersonaCommand::Write {
            id: id_word(id)?,
            path: PathBuf::from(file),
        }),
        ("write", _) => Err(CommandError::Usage(PERSONA_WRITE_USAGE)),
        ("set", [id, field, text @ ..]) if !text.is_empty() => edit(
            id,
            vec![PersonaEdit::SetText {
                field: field_word(field, &TEXT_FIELDS)?,
                text: text.join(" "),
            }],
        ),
        ("set", _) => Err(CommandError::Usage(PERSONA_SET_USAGE)),
        ("add", [id, field, text @ ..]) if !text.is_empty() => edit(
            id,
            vec![PersonaEdit::AddEntry {
                field: field_word(field, &LIST_FIELDS)?,
                text: text.join(" "),
            }],
        ),
        ("add", _) => Err(CommandError::Usage(PERSONA_ADD_USAGE)),
        ("drop", [id, field, index]) => edit(
            id,
            vec![PersonaEdit::RemoveEntry {
                field: field_word(field, &LIST_FIELDS)?,
                index: index
                    .parse()
                    .map_err(|_| bad_choice("index", index, "a whole number from 0"))?,
            }],
        ),
        ("drop", _) => Err(CommandError::Usage(PERSONA_DROP_USAGE)),
        ("secret", rest) => parse_secret(rest),
        ("behavior", rest) => parse_behavior(rest),
        ("trigger", rest) => parse_trigger(rest),
        ("voice", rest) => parse_voice(rest),
        ("expertise", rest) => parse_expertise(rest),
        ("temperament", rest) => parse_temperament(rest),
        ("emotion", rest) => parse_emotion(rest),
        ("state", rest) => parse_state(rest),
        ("edit", [id, file]) => Ok(PersonaCommand::EditFile {
            id: id_word(id)?,
            path: PathBuf::from(file),
        }),
        ("edit", _) => Err(CommandError::Usage(PERSONA_EDIT_USAGE)),
        ("generate", rest) => parse_generate(rest),
        ("say", rest) => parse_say(rest),
        ("narrate", rest) => parse_narrate(rest),
        ("ask", rest) => parse_ask(rest),
        ("coverage", rest) => parse_coverage(rest),
        ("backfill", rest) => parse_backfill(rest),
        ("backfills", [id]) => Ok(PersonaCommand::Backfills { id: id_word(id)? }),
        ("backfills", _) => Err(CommandError::Usage(PERSONA_BACKFILLS_USAGE)),
        ("converse", words) => parse_converse(words),
        ("frame", words) => parse_frame(words),
        ("frame-every", words) => parse_frame_every(words),
        ("watch", words) => parse_watch(words),
        ("story", words) => parse_story(words),
        ("quest", words) => parse_quest(words),
        ("riddle", words) => parse_riddle(words),
        ("addressed", words) => parse_addressed(words),
        ("intent", words) => {
            crate::persona::intent::parse_intent(words).map(PersonaCommand::Intent)
        }
        ("perceive", words) => {
            crate::persona::perceive::cli::parse_perceive(words).map(PersonaCommand::Perceive)
        }
        ("thoughts", words) => {
            crate::persona::perceive::cli::parse_thoughts(words).map(PersonaCommand::Perceive)
        }
        ("declare", words) => {
            crate::persona::declare::parse_declare(words).map(PersonaCommand::Declare)
        }
        ("check", words) => {
            crate::persona::check::cli::parse_check(words).map(PersonaCommand::Check)
        }
        ("show-picture", words) => parse_show_picture(words),
        ("remove", [id]) => Ok(PersonaCommand::Remove { id: id_word(id)? }),
        ("remove", _) => Err(CommandError::Usage(PERSONA_REMOVE_USAGE)),
        _ => Err(CommandError::Usage(PERSONA_USAGE)),
    }
}
