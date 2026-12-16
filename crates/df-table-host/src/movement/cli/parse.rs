//! Dev CLI grammar and option parsers for `move` commands.

use std::time::Duration;

use super::{MoveCommand, MoveOptions};
use crate::command::{CommandError, bad_choice};
use crate::imagegen::MAXIMUM_NAME_CHARS;
use crate::imagegen::model::plain_name;
use crate::movement::approach;
use crate::movement::routes::ExpectedResident;
use crate::movement::types::TownRole;
use crate::movement::walk::{Impulse, MINIMUM_HOLD};
use crate::persona::options::take_options;

/// Every `move` stage verb, for the unknown-verb refusal and the help.
pub const MOVEMENT_USAGE: &str = concat!(
    "move say [options] <line...> | move act <character> [options] <situation...> | ",
    "move interpret <line...> | move design <line...> | move brief <line...>; options: ",
    "plate=NAME walk=<sights> town=<seeds|within|leaves> hold=<seconds> impulse=<kind>:<strength>",
    "; move act also takes text=<the line, spoken as written> (a player's own words) and ",
    "party=<id>,<id> (the heroes who move with the speaker, named in the picture or not) and ",
    "resident=<id>|<who> (someone the destination has, met there with that id), repeated, and ",
    "to=<destination words> (the caller read the line and said it: the move goes there, the line ",
    "neither read again nor said) | ",
    "move approach <character> target=<id> toward=<words> distance=<band> step=<n> ",
    "from=<plate> plate=NAME [ahead=true] [pace=walk|run|sneak] (one step toward something on ",
    "screen; a run covers one band more; ahead=true ",
    "makes it and shows it only on @take from stdin)",
);

// TODO(DEV-12): parse grammar (each verb, empty line usage, unknown verb), walk on fakes for say,
// interpret, design and brief, a not-a-move reading, and a failed stage's report.
/// Reads the words after `move` when they are a stage verb. The caller sends the other `move`
/// forms (an element's id and position) to the canvas.
pub fn parse(words: &[String]) -> Result<MoveCommand, CommandError> {
    let Some((verb, rest)) = words.split_first() else {
        return Err(CommandError::Usage(MOVEMENT_USAGE));
    };
    if rest.is_empty() {
        return Err(CommandError::Usage(MOVEMENT_USAGE));
    }
    let line = rest.join(" ");
    match verb.as_str() {
        "say" => {
            let (options, line) = options_and_text(rest)?;
            if line.is_empty() {
                return Err(CommandError::Usage(MOVEMENT_USAGE));
            }
            Ok(MoveCommand::Say { line, options })
        }
        "act" => {
            let [character, rest @ ..] = rest else {
                return Err(CommandError::Usage(MOVEMENT_USAGE));
            };
            let (options, situation) = options_and_text(rest)?;
            Ok(MoveCommand::Act {
                character: character.clone(),
                situation,
                options,
            })
        }
        "approach" => {
            let [character, rest @ ..] = rest else {
                return Err(CommandError::Usage(MOVEMENT_USAGE));
            };
            Ok(MoveCommand::Approach {
                character: character.clone(),
                options: approach::parse_options(rest)?,
            })
        }
        "interpret" => Ok(MoveCommand::Interpret(line)),
        "design" => Ok(MoveCommand::Design(line)),
        "brief" => Ok(MoveCommand::Brief(line)),
        _ => Err(CommandError::Usage(MOVEMENT_USAGE)),
    }
}

/// The options before a move's text, and the text. The `plate=NAME` is checked as `persona
/// converse plate=` checks it. `walk=<N>` asks for at most N sights on the way, `town=<seeds|
/// within|leaves>` is the move's role in its town, `hold=<seconds>` (at least [`MINIMUM_HOLD`])
/// how long each sight stays up, and `impulse=<kind>:<permille>` the tempo impulse each posts; the
/// last of a key given twice counts.
fn options_and_text(words: &[String]) -> Result<(MoveOptions, String), CommandError> {
    let (given, text) = take_options(
        words,
        &[
            "plate", "walk", "town", "hold", "impulse", "text", "party", "resident", "to",
        ],
    );
    let mut options = MoveOptions::default();
    for &(key, value) in &given {
        match key {
            "text" => options.text = Some(value.to_owned()),
            "to" if !value.trim().is_empty() => options.to = Some(value.trim().to_owned()),
            "to" => return Err(bad_choice(key, value, "the destination in words")),
            "resident" => {
                let expected = || bad_choice(key, value, "<persona id>|<who they are>");
                let (id, who) = value.split_once('|').ok_or_else(expected)?;
                let id = id.trim();
                if !df_content::world_bible::is_valid_id(id) || who.trim().is_empty() {
                    return Err(expected());
                }
                options.residents.push(ExpectedResident {
                    id: id.to_owned(),
                    who: who.trim().to_owned(),
                });
            }
            "party" => {
                options.party = value
                    .split(',')
                    .map(str::trim)
                    .map(|id| {
                        if df_content::world_bible::is_valid_id(id) {
                            Ok(id.to_owned())
                        } else {
                            Err(bad_choice(key, value, "persona ids, comma-separated"))
                        }
                    })
                    .collect::<Result<_, _>>()?;
            }
            "plate" if plain_name(value) => options.plate = Some(value.to_owned()),
            "plate" => {
                return Err(bad_choice(
                    key,
                    value,
                    format!(
                        "1 to {MAXIMUM_NAME_CHARS} letters, digits, '-' or '_', with no extension"
                    ),
                ));
            }
            "walk" => {
                options.walk.stages = value
                    .parse()
                    .map_err(|_| bad_choice(key, value, "a whole number of sights".to_owned()))?;
            }
            "town" => {
                options.walk.town =
                    Some(TownRole::from_key(value).ok_or_else(|| {
                        bad_choice(key, value, "seeds, within or leaves".to_owned())
                    })?);
            }
            "hold" => options.walk.hold = Some(hold_of(key, value)?),
            _ => options.walk.impulse = Some(impulse_of(key, value)?),
        }
    }
    if text.is_empty() && options.text.is_none() {
        return Err(CommandError::Usage(MOVEMENT_USAGE));
    }
    Ok((options, text.join(" ")))
}

/// `hold=`: a number of seconds, at least the least a sight stays up.
fn hold_of(key: &str, value: &str) -> Result<Duration, CommandError> {
    let seconds: f64 = value
        .parse()
        .map_err(|_| bad_choice(key, value, "a number of seconds".to_owned()))?;
    let minimum = MINIMUM_HOLD.as_secs_f64();
    if !seconds.is_finite() || seconds < minimum {
        return Err(bad_choice(
            key,
            value,
            format!("at least {minimum} seconds, so a sight can be taken in"),
        ));
    }
    Ok(Duration::from_secs_f64(seconds))
}

/// `impulse=<kind>:<permille>`: a tempo kind and a strength from 0 to 1000.
fn impulse_of(key: &str, value: &str) -> Result<Impulse, CommandError> {
    let expected = || bad_choice(key, value, "<kind>:<strength 0 to 1000>".to_owned());
    let (kind, permille) = value.split_once(':').ok_or_else(expected)?;
    let permille: u16 = permille.parse().map_err(|_| expected())?;
    if kind.is_empty() || permille > 1000 {
        return Err(expected());
    }
    Ok(Impulse {
        kind: kind.to_owned(),
        permille,
    })
}
