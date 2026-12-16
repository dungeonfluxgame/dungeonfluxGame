//! Parsers for dialogue, framing, watching, and scene-picture `persona` CLI verbs.

use std::path::PathBuf;
use std::time::Duration;

use super::command::PersonaCommand;
use super::parse::{flag, free_text, id_word, kept_back, talk_from};
use super::usage::{
    PERSONA_ADDRESSED_USAGE, PERSONA_FRAME_EVERY_USAGE, PERSONA_FRAME_USAGE, PERSONA_NARRATE_USAGE,
    PERSONA_SAY_USAGE, PERSONA_SHOW_PICTURE_USAGE, PERSONA_WATCH_USAGE,
};
use crate::command::{CommandError, bad_choice};
use crate::imagegen::MAXIMUM_NAME_CHARS;
use crate::imagegen::model::plain_name;
use crate::persona::converse::{ConverseRequest, DEFAULT_TURNS, MAXIMUM_TURNS};
use crate::persona::frame::PieceCount;
use crate::persona::frame_watch::{
    DEFAULT_HOLD_SECONDS, DEFAULT_MAXIMUM_FRAMES, DEFAULT_REVEAL_HOLD_SECONDS, FrameOptions,
    MAXIMUM_PARALLEL_FRAMES,
};
use crate::persona::options::{asking_from, take_options};
use crate::persona::request::SayExpect;

pub(super) fn parse_say(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let [character, rest @ ..] = words else {
        return Err(CommandError::Usage(PERSONA_SAY_USAGE));
    };
    let (given, situation) = take_options(
        rest,
        &[
            "model",
            "speak",
            "recent",
            "from",
            "intent",
            "strike",
            "text",
            "expect",
            "keep_back",
        ],
    );
    let (recent, asked_by) = talk_from(&given)?;
    let text = given
        .iter()
        .find(|(key, _)| *key == "text")
        .map(|(_, value)| value.to_string());
    let (mut speak, mut strike) = (false, false);
    for (_, value) in given.iter().filter(|(key, _)| *key == "speak") {
        speak = flag("speak", value)?;
    }
    for (_, value) in given.iter().filter(|(key, _)| *key == "strike") {
        strike = flag("strike", value)?;
    }
    let mut expect = None;
    for (_, value) in given.iter().filter(|(key, _)| *key == "expect") {
        let expected = SayExpect::ALL
            .into_iter()
            .find(|expected| expected.key() == *value)
            .ok_or(CommandError::Usage(PERSONA_SAY_USAGE))?;
        if expect.replace(expected).is_some() {
            return Err(CommandError::DuplicateKey("expect".to_owned()));
        }
    }
    Ok(PersonaCommand::Say {
        character: id_word(character)?,
        situation: if text.is_some() {
            situation.join(" ")
        } else {
            free_text(situation, PERSONA_SAY_USAGE)?
        },
        model: asking_from(&given)?.model,
        speak,
        recent,
        asked_by,
        intent: given
            .iter()
            .find(|(key, _)| *key == "intent")
            .map(|(_, value)| value.to_string()),
        strike,
        text,
        expect,
        keep_back: kept_back(&given),
    })
}

pub(super) fn parse_narrate(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let (given, text) = take_options(words, &["speak"]);
    let mut speak = false;
    for (_, value) in &given {
        speak = flag("speak", value)?;
    }
    Ok(PersonaCommand::Narrate {
        text: free_text(text, PERSONA_NARRATE_USAGE)?,
        speak,
    })
}

pub(super) fn parse_converse(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let (given, rest) = take_options(
        words,
        &[
            "turns",
            "opener",
            "speak",
            "pace",
            "plate",
            "model",
            "frames",
            "gate",
            "scene",
            "edit",
            "edit_from",
            "hold",
            "insert_hold",
            "max_frames",
            "judge_model",
            "with",
            "events",
            "parallel",
        ],
    );
    let mut turns = DEFAULT_TURNS;
    let (mut opener, mut plate, mut speak, mut pace) = (None, None, false, true);
    let frames = frame_options(&given)?;
    for (key, value) in &given {
        match *key {
            "turns" => {
                turns = value
                    .parse()
                    .ok()
                    .filter(|n| (1..=MAXIMUM_TURNS).contains(n))
                    .ok_or_else(|| {
                        bad_choice(
                            key,
                            value,
                            format!("a whole number from 1 to {MAXIMUM_TURNS}"),
                        )
                    })?;
            }
            "opener" => opener = Some(id_word(value)?.to_string()),
            "speak" => speak = flag("speak", value)?,
            "pace" => pace = flag("pace", value)?,
            "plate" => {
                if !plain_name(value) {
                    return Err(bad_choice(
                        key,
                        value,
                        format!(
                            "1 to {MAXIMUM_NAME_CHARS} letters, digits, '-' or '_', with no \
                             extension"
                        ),
                    ));
                }
                plate = Some((*value).to_owned());
            }
            _ => {}
        }
    }
    Ok(PersonaCommand::Converse(ConverseRequest {
        turns,
        opener,
        topic: (!rest.is_empty()).then(|| rest.join(" ")),
        model: asking_from(&given)?.model,
        speak,
        pace,
        plate,
        frames,
        with: given
            .iter()
            .find(|(key, _)| *key == "with")
            .map(|(_, ids)| {
                ids.split(',')
                    .map(|id| id_word(id.trim()).map(|id| id.to_string()))
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?
            .unwrap_or_default(),
        events: given
            .iter()
            .find(|(key, _)| *key == "events")
            .map(|(_, path)| PathBuf::from(path)),
    }))
}

/// The frame options of `persona converse`: none without `frames=`, and a frame option without it
/// is refused, so a typo never runs a talk without the frames it asked for.
fn frame_options(given: &[(&str, &str)]) -> Result<Option<FrameOptions>, CommandError> {
    let value = |key: &str| {
        given
            .iter()
            .find(|(seen, _)| *seen == key)
            .map(|(_, value)| *value)
    };
    let Some(name) = value("frames") else {
        if let Some((key, _)) = given.iter().find(|(key, _)| {
            matches!(
                *key,
                "gate"
                    | "scene"
                    | "edit"
                    | "edit_from"
                    | "hold"
                    | "insert_hold"
                    | "max_frames"
                    | "parallel"
                    | "judge_model"
            )
        }) {
            return Err(bad_choice(
                key,
                "without frames=",
                "frames=<name> with it".to_owned(),
            ));
        }
        return Ok(None);
    };
    if !plain_name(name) {
        return Err(bad_choice(
            "frames",
            name,
            format!("1 to {MAXIMUM_NAME_CHARS} letters, digits, '-' or '_'"),
        ));
    }
    let number = |key: &'static str, text: &str, most: u64| {
        text.parse::<u64>()
            .ok()
            .filter(|number| *number <= most)
            .ok_or_else(|| bad_choice(key, text, format!("a whole number from 0 to {most}")))
    };
    let gate_percent = value("gate")
        .map(|text| number("gate", text, 100))
        .transpose()?
        .map(|gate| u8::try_from(gate).unwrap_or(100));
    let hold = value("hold")
        .map(|text| number("hold", text, 3_600))
        .transpose()?
        .unwrap_or(DEFAULT_HOLD_SECONDS);
    let insert_hold = value("insert_hold")
        .map(|text| number("insert_hold", text, 3_600))
        .transpose()?;
    let maximum_frames = value("max_frames")
        .map(|text| number("max_frames", text, 100))
        .transpose()?
        .map_or(DEFAULT_MAXIMUM_FRAMES, |most| {
            u32::try_from(most).unwrap_or(DEFAULT_MAXIMUM_FRAMES)
        });
    let parallel = match value("parallel") {
        None => 1,
        Some(text) => text
            .parse::<usize>()
            .ok()
            .filter(|parallel| (1..=MAXIMUM_PARALLEL_FRAMES).contains(parallel))
            .ok_or_else(|| {
                bad_choice(
                    "parallel",
                    text,
                    format!("a whole number from 1 to {MAXIMUM_PARALLEL_FRAMES}"),
                )
            })?,
    };
    let from_last = match value("edit_from") {
        None | Some("first") => false,
        Some("last") => true,
        Some(other) => return Err(bad_choice("edit_from", other, "first or last".to_owned())),
    };
    Ok(Some(FrameOptions {
        name: name.to_owned(),
        gate_percent,
        scene: value("scene").map(str::to_owned),
        edit: value("edit")
            .map(|text| flag("edit", text))
            .transpose()?
            .unwrap_or(true),
        from_last,
        hold: Duration::from_secs(hold),
        insert_hold: insert_hold.map(Duration::from_secs),
        maximum_frames,
        parallel,
        judge_model: value("judge_model").map(str::to_owned),
        every: None,
        declare_hold: None,
        refs_max: None,
        place: None,
    }))
}

pub(super) fn parse_frame(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let mut lines = Vec::new();
    let (mut gate_percent, mut model, mut rest) = (None, None, words);
    let (mut what, mut counted) = (None, None);
    while let Some((word, after)) = rest.split_first() {
        match word.split_once('=') {
            Some(("line", line)) => lines.push(line.to_owned()),
            Some(("count", text)) => what = Some(text.to_owned()),
            Some(("count_picture", picture)) => counted = Some(picture.to_owned()),
            Some(("model", name)) => model = Some(name.to_owned()),
            Some(("gate", text)) => {
                gate_percent = Some(
                    text.parse::<u8>()
                        .ok()
                        .filter(|gate| *gate <= 100)
                        .ok_or_else(|| {
                            bad_choice("gate", text, "a whole number from 0 to 100".to_owned())
                        })?,
                );
            }
            _ => break,
        }
        rest = after;
    }
    let count = match (what, counted) {
        (Some(what), Some(picture)) => Some(PieceCount { picture, what }),
        (None, None) => None,
        _ => return Err(CommandError::Usage(PERSONA_FRAME_USAGE)),
    };
    if rest.is_empty() || lines.is_empty() {
        return Err(CommandError::Usage(PERSONA_FRAME_USAGE));
    }
    Ok(PersonaCommand::Frame {
        picture: rest.join(" "),
        lines,
        gate_percent,
        model,
        count,
    })
}

pub(super) fn parse_addressed(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let [speaker, rest @ ..] = words else {
        return Err(CommandError::Usage(PERSONA_ADDRESSED_USAGE));
    };
    let (given, line) = take_options(rest, &["recent", "intent", "reply", "model"]);
    if line.is_empty() {
        return Err(CommandError::Usage(PERSONA_ADDRESSED_USAGE));
    }
    Ok(PersonaCommand::Addressed {
        speaker: id_word(speaker)?,
        line: line.join(" "),
        recent: given
            .iter()
            .filter(|(key, _)| *key == "recent")
            .map(|(_, value)| (*value).to_owned())
            .collect(),
        intent: given
            .iter()
            .find(|(key, _)| *key == "intent")
            .map(|(_, value)| (*value).to_owned()),
        reply: given
            .iter()
            .find(|(key, _)| *key == "reply")
            .map(|(_, value)| flag("reply", value))
            .transpose()?
            .unwrap_or(false),
        model: given
            .iter()
            .find(|(key, _)| *key == "model")
            .map(|(_, value)| (*value).to_owned()),
    })
}

/// `persona frame-every [<seconds>|off|reset]`.
pub(super) fn parse_frame_every(words: &[String]) -> Result<PersonaCommand, CommandError> {
    match words {
        [] => Ok(PersonaCommand::FrameEvery(None)),
        [value] if value == "off" => Ok(PersonaCommand::FrameEvery(Some(Some(0)))),
        [value] if value == "reset" || value == "default" => {
            Ok(PersonaCommand::FrameEvery(Some(None)))
        }
        [value] => {
            let seconds = value.parse::<u64>().map_err(|_| {
                bad_choice("every", value, "a whole number of seconds, off, or reset")
            })?;
            Ok(PersonaCommand::FrameEvery(Some(Some(seconds))))
        }
        _ => Err(CommandError::Usage(PERSONA_FRAME_EVERY_USAGE)),
    }
}

/// `persona show-picture <picture> room=<the picture the room goes back to> [caption=<text>]
/// [hold=<seconds>]`.
pub(super) fn parse_show_picture(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let usage = || CommandError::Usage(PERSONA_SHOW_PICTURE_USAGE);
    let [picture, rest @ ..] = words else {
        return Err(usage());
    };
    let (given, left) = take_options(rest, &["room", "caption", "hold"]);
    let value = |key: &str| {
        given
            .iter()
            .find(|(seen, _)| *seen == key)
            .map(|(_, value)| (*value).to_owned())
    };
    let hold = value("hold")
        .map(|text| {
            text.parse::<u64>()
                .ok()
                .filter(|seconds| *seconds <= 3_600)
                .ok_or_else(|| {
                    bad_choice("hold", &text, "a whole number from 0 to 3600".to_owned())
                })
        })
        .transpose()?
        .unwrap_or(DEFAULT_REVEAL_HOLD_SECONDS);
    match (value("room"), left.is_empty()) {
        (Some(room), true) => Ok(PersonaCommand::ShowPicture {
            picture: picture.clone(),
            room,
            caption: value("caption"),
            hold,
        }),
        _ => Err(usage()),
    }
}

pub(super) fn parse_watch(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let (given, rest) = take_options(
        words,
        &[
            "frames",
            "gate",
            "scene",
            "edit",
            "edit_from",
            "hold",
            "insert_hold",
            "max_frames",
            "judge_model",
            "parallel",
            "every",
            "declare_hold",
            "refs_max",
            "place",
        ],
    );
    let (Some(mut options), true) = (frame_options(&given)?, rest.is_empty()) else {
        return Err(CommandError::Usage(PERSONA_WATCH_USAGE));
    };
    if let Some((_, place)) = given.iter().find(|(key, _)| *key == "place") {
        options.place = Some(id_word(place)?.to_string());
    }
    if let Some((_, text)) = given.iter().find(|(key, _)| *key == "every") {
        let every = text
            .parse::<u64>()
            .ok()
            .filter(|seconds| *seconds <= 3_600)
            .ok_or_else(|| bad_choice("every", text, "a whole number from 0 to 3600".to_owned()))?;
        options = options.with_every(Duration::from_secs(every));
    }
    if let Some((_, text)) = given.iter().find(|(key, _)| *key == "refs_max") {
        let maximum = text
            .parse::<usize>()
            .ok()
            .filter(|maximum| (1..=64).contains(maximum))
            .ok_or_else(|| {
                bad_choice("refs_max", text, "a whole number from 1 to 64".to_owned())
            })?;
        options = options.with_refs_max(maximum);
    }
    if let Some((_, text)) = given.iter().find(|(key, _)| *key == "declare_hold") {
        let hold = text
            .parse::<u64>()
            .ok()
            .filter(|seconds| *seconds <= 3_600)
            .ok_or_else(|| {
                bad_choice(
                    "declare_hold",
                    text,
                    "a whole number from 0 to 3600".to_owned(),
                )
            })?;
        options = options.with_declare_hold(Duration::from_secs(hold));
    }
    // The watch makes frames for as long as it runs, unless `max_frames=` caps them, and as many
    // at once as a plate every `every` needs, unless `parallel=` says fewer.
    if !given.iter().any(|(key, _)| *key == "max_frames") {
        options.maximum_frames = u32::MAX;
    }
    if !given.iter().any(|(key, _)| *key == "parallel") {
        options.parallel = MAXIMUM_PARALLEL_FRAMES;
    }
    Ok(PersonaCommand::Watch(options))
}
