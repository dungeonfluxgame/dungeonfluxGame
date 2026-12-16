//! Parsers for `persona story`, `persona quest`, and `persona riddle` CLI verbs.

use std::path::PathBuf;

use super::command::PersonaCommand;
use super::parse::{flag, id_word, values_of};
use super::usage::{PERSONA_QUEST_USAGE, PERSONA_RIDDLE_USAGE, PERSONA_STORY_USAGE};
use crate::command::{CommandError, bad_choice};
use crate::persona::options::take_options;
use crate::persona::story_narrate::{Moment, Told};
use crate::persona::story_quest::{QuestPickRequest, Riddle, RiddleRequest};

/// `persona quest pick [recent=<line>]... [model=<name>] <speaker> <line...>`.
pub(super) fn parse_quest(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let usage = || CommandError::Usage(PERSONA_QUEST_USAGE);
    let Some((verb, rest)) = words.split_first() else {
        return Err(usage());
    };
    let (given, rest) = take_options(rest, &["recent", "model"]);
    match (verb.as_str(), rest) {
        ("pick", [speaker, line @ ..]) if !line.is_empty() => {
            Ok(PersonaCommand::QuestPick(QuestPickRequest {
                speaker: id_word(speaker)?.to_string(),
                line: line.join(" "),
                recent: values_of(&given, "recent"),
                model: values_of(&given, "model").pop(),
            }))
        }
        _ => Err(usage()),
    }
}

/// A riddle written as one word: `<id>|<the door's words>|<answer id>|<the answer>|<clue,ids>`.
fn riddle_word(word: &str) -> Result<Riddle, CommandError> {
    let fields: Vec<&str> = word.split('|').map(str::trim).collect();
    let [id, door, answer_id, answer, clues] = fields[..] else {
        return Err(CommandError::Usage(PERSONA_RIDDLE_USAGE));
    };
    Ok(Riddle {
        id: id.to_owned(),
        door: door.to_owned(),
        answer_id: answer_id.to_owned(),
        answer: answer.to_owned(),
        clues: clues
            .split(',')
            .map(str::trim)
            .filter(|clue| !clue.is_empty())
            .map(str::to_owned)
            .collect(),
    })
}

/// `persona riddle ask <riddle>` and `persona riddle judge [recent=..].. [model=..] <riddle>
/// <speaker> <line...>`.
pub(super) fn parse_riddle(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let usage = || CommandError::Usage(PERSONA_RIDDLE_USAGE);
    let Some((verb, rest)) = words.split_first() else {
        return Err(usage());
    };
    let (given, rest) = take_options(rest, &["recent", "model"]);
    match (verb.as_str(), rest) {
        ("ask", [riddle]) if given.is_empty() => Ok(PersonaCommand::Riddle {
            request: RiddleRequest {
                riddle: riddle_word(riddle)?,
                speaker: None,
                line: None,
                recent: Vec::new(),
                model: None,
            },
            judging: false,
        }),
        ("judge", [riddle, speaker, line @ ..]) if !line.is_empty() => Ok(PersonaCommand::Riddle {
            request: RiddleRequest {
                riddle: riddle_word(riddle)?,
                speaker: Some(id_word(speaker)?.to_string()),
                line: Some(line.join(" ")),
                recent: values_of(&given, "recent"),
                model: values_of(&given, "model").pop(),
            },
            judging: true,
        }),
        _ => Err(usage()),
    }
}

pub(super) fn parse_story(words: &[String]) -> Result<PersonaCommand, CommandError> {
    let Some((verb, rest)) = words.split_first() else {
        return Err(CommandError::Usage(PERSONA_STORY_USAGE));
    };
    let (given, rest) = take_options(
        rest,
        &[
            "cast",
            "scenes",
            "recent",
            "after",
            "arrived",
            "opening",
            "set_off",
            "unplayed",
            "model",
            "party",
            "players",
            "spell",
            "look",
            "thing",
            "hero",
            "deed",
            "outcome",
            "scene",
            "sees",
            "way",
            "reads",
            "hero_look",
            "looks_into",
            "impossible",
            "stays",
            "stance",
            "unanswered",
            "clue",
            "cause",
            "present",
        ],
    );
    // A verb takes only its own options: one it does not take is refused, never ignored.
    let only = |allowed: &[&str]| given.iter().all(|(key, _)| allowed.contains(key));
    let plain = |word: &str| id_word(word).map(|id| id.to_string());
    let value = |key: &str| {
        given
            .iter()
            .find(|(seen, _)| *seen == key)
            .map(|(_, value)| (*value).to_owned())
    };
    // Every value of a repeated option (`recent=`), as given.
    let all = |key: &str| {
        given
            .iter()
            .filter(|(seen, _)| *seen == key)
            .map(|(_, value)| (*value).to_owned())
            .collect::<Vec<_>>()
    };
    // A comma list of plain ids (`cast=`, `scenes=`, `party=`).
    let ids = |key: &str| {
        value(key)
            .map(|ids| {
                ids.split(',')
                    .map(|id| id_word(id.trim()).map(|id| id.to_string()))
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()
            .map(Option::unwrap_or_default)
    };
    match (verb.as_str(), rest.is_empty()) {
        ("plot", false) if only(&["cast", "scenes", "model"]) => Ok(PersonaCommand::StoryPlot {
            premise: rest.join(" "),
            cast: ids("cast")?,
            scenes: ids("scenes")?,
            model: value("model"),
        }),
        ("show", true) if given.is_empty() => Ok(PersonaCommand::StoryShow),
        ("reset", true) if given.is_empty() => Ok(PersonaCommand::StoryReset),
        ("apply", true) if only(&["model"]) => Ok(PersonaCommand::StoryApply {
            model: value("model"),
        }),
        ("beats", false) if given.is_empty() && rest.len() == 1 => Ok(PersonaCommand::StoryBeats {
            scene: plain(&rest[0])?,
        }),
        ("moves", false) if rest.len() == 1 && only(&["model"]) => Ok(PersonaCommand::StoryMoves {
            scene: plain(&rest[0])?,
            model: value("model"),
        }),
        ("next", false)
            if rest.len() == 1
                && only(&["recent", "after", "arrived", "opening", "unplayed", "model"]) =>
        {
            Ok(PersonaCommand::StoryNext {
                place: plain(&rest[0])?,
                recent: all("recent"),
                opening: value("opening")
                    .map(|text| flag("opening", &text))
                    .transpose()?
                    .unwrap_or(false),
                after: value("after").map(|id| plain(&id)).transpose()?,
                unplayed: value("unplayed"),
                arrived: value("arrived")
                    .map(|text| {
                        text.parse::<usize>()
                            .map_err(|_| bad_choice("arrived", &text, "a whole number"))
                    })
                    .transpose()?
                    .unwrap_or(0),
                model: value("model"),
            })
        }
        ("author", false) if rest.len() == 1 && only(&["players"]) => {
            Ok(PersonaCommand::StoryAuthor {
                file: PathBuf::from(&rest[0]),
                players: ids("players")?,
            })
        }
        ("clues", false) if rest.len() >= 2 && only(&["model", "spell", "look", "thing"]) => {
            Ok(PersonaCommand::StoryClues {
                place: plain(&rest[0])?,
                line: rest[1..].join(" "),
                spell: value("spell"),
                look: value("look")
                    .map(|text| flag("look", &text))
                    .transpose()?
                    .unwrap_or(false),
                thing: value("thing"),
                model: value("model"),
            })
        }
        ("item", false) if rest.len() >= 2 && only(&["model"]) => Ok(PersonaCommand::StoryItem {
            place: plain(&rest[0])?,
            subject: rest[1..].join(" "),
            model: value("model"),
        }),
        ("item_picture", false) if rest.len() == 2 && given.is_empty() => {
            Ok(PersonaCommand::StoryItemPicture {
                item: plain(&rest[0])?,
                picture: rest[1].clone(),
            })
        }
        ("ways", true) if only(&["model"]) => Ok(PersonaCommand::StoryWays {
            model: value("model"),
        }),
        ("present", true) if only(&["model"]) => Ok(PersonaCommand::StoryPresent {
            model: value("model"),
        }),
        ("stand-in", false)
            if rest.len() == 1 && only(&["cause", "present"]) && value("cause").is_some() =>
        {
            Ok(PersonaCommand::StoryStandIn {
                place: plain(&rest[0])?,
                cause: value("cause").unwrap_or_default(),
                present: ids("present")?,
            })
        }
        ("company", true) if given.is_empty() => Ok(PersonaCommand::StoryCompany),
        ("ending", false) if given.is_empty() => Ok(PersonaCommand::StoryEnding {
            place: plain(&rest[0])?,
            epilogue: (rest.len() > 1).then(|| rest[1..].join(" ")),
        }),
        ("way-plates", false) if only(&["party"]) && value("party").is_some() => {
            Ok(PersonaCommand::StoryWayPlates {
                party: ids("party")?,
                looks: rest.join(" "),
            })
        }
        ("phase", true) if only(&["recent", "arrived", "set_off", "model"]) => {
            Ok(PersonaCommand::StoryPhase {
                recent: all("recent"),
                set_off: value("set_off")
                    .map(|text| flag("set_off", &text))
                    .transpose()?
                    .unwrap_or(false),
                arrived: value("arrived")
                    .map(|text| {
                        text.parse::<usize>()
                            .map_err(|_| bad_choice("arrived", &text, "a whole number"))
                    })
                    .transpose()?
                    .unwrap_or(0),
                model: value("model"),
            })
        }
        ("narrate", false)
            if rest.len() == 2
                && only(&[
                    "recent",
                    "clue",
                    "model",
                    "hero",
                    "deed",
                    "outcome",
                    "scene",
                    "sees",
                    "way",
                    "reads",
                    "hero_look",
                    "looks_into",
                    "impossible",
                    "stays",
                    "stance",
                    "unanswered",
                    "arrival",
                ]) =>
        {
            Ok(PersonaCommand::StoryNarrate {
                place: plain(&rest[0])?,
                moment: Moment::from_key(&rest[1]).ok_or_else(|| {
                    bad_choice(
                        "moment",
                        &rest[1],
                        "arrival, found, worked_out, stalled, approach, look, act, answer, danger, \
                         stand or epilogue",
                    )
                })?,
                recent: all("recent"),
                clues: all("clue")
                    .iter()
                    .map(|id| plain(id))
                    .collect::<Result<_, _>>()?,
                told: Told {
                    hero: value("hero").map(|hero| plain(&hero)).transpose()?,
                    deed: value("deed"),
                    outcome: value("outcome"),
                    scene: value("scene"),
                    seen: all("sees"),
                    ways: all("way"),
                    reads: value("reads").as_deref() == Some("true"),
                    hero_look: value("hero_look"),
                    looks_into: value("looks_into"),
                    impossible: value("impossible").as_deref() == Some("true"),
                    stays: value("stays").as_deref() == Some("true"),
                    stance: value("stance"),
                    unanswered: value("unanswered").as_deref() == Some("true"),
                    arrival: value("arrival").as_deref() == Some("true"),
                },
                model: value("model"),
            })
        }
        _ => Err(CommandError::Usage(PERSONA_STORY_USAGE)),
    }
}
