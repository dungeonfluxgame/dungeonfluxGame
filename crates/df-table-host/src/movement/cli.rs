//! The `move` verbs of the dev command line for a scene transition: `move say` runs the whole path
//! from a line to the brief, and `move interpret`, `move design` and `move brief` stop after one
//! stage. Every stage runs on its fake, so no provider is called, except the plate step:
//! `plate=NAME` makes the new backdrop through `deliver_plate`, and the designed place, with the
//! things in sight there, becomes the world's active place (`POST /dev/world/arrive`, its id the
//! plate's name), so a frame judge can name one of them for a close look. `move act` has a
//! character say a line through `persona say` and runs that line as a move: Jev is told the line
//! was said toward going somewhere (`declared: move`), and a first answer that finds no
//! destination in it is read once more with its own reason, as a `retry` record in the trace.
//! `walk=N` asks the design for up to N sights on the way, which are made with the place and shown
//! before it (`walk`), `town=` is the move's role in its town, `hold=` how long each sight is up
//! and `impulse=` the tempo impulse each posts.
//!
//! The party is the shown scene's characters that have a stored persona, read from the host's cast
//! route exactly as `persona converse` reads them. Each stage either advances the transition with
//! a record or fails it with its typed key, and the old scene stays up.

mod parse;
mod stage;
mod walk;

use std::fmt;

use super::routes::ExpectedResident;
use super::types::TransitionStage;
use super::walk::WalkOptions;
use crate::cast::request::{CastList, CastReply};
use crate::cast::routes::path as cast_path;
use crate::dev::{DevError, ReplyError};
use crate::dev_client::{self, get_json, post_json};
use crate::persona::request::{
    PersonaError, PersonaReply, PersonaSummary, SaidLine, SayRequest, Spoken,
};
use crate::persona::routes::path as persona_path;
use crate::persona::sheets_for_gains;
use crate::shown_scene::ShownSceneError;

pub use self::parse::{MOVEMENT_USAGE, parse};
pub(super) use self::stage::{
    Briefed, arrive, brief_design, design_text, painted_looks, plate_inputs, resident_persona,
    things_here,
};
pub(super) use self::walk::{Said, walk};

/// A `move` command of the dev CLI: the line, and the last stage to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveCommand {
    /// Run every stage, make the plate when one is named, and print each record.
    Say { line: String, options: MoveOptions },
    /// Have `character` say a line about `situation` through `persona say`, then run that line as
    /// a move with them as the speaker; the plate is made when one is named.
    Act {
        character: String,
        situation: String,
        options: MoveOptions,
    },
    /// One step of `character` toward something on screen (`approach`).
    Approach {
        character: String,
        options: super::approach::ApproachOptions,
    },
    /// Read the line, then stop.
    Interpret(String),
    /// Read the line and design the scene, then stop.
    Design(String),
    /// Read the line, design the scene and make the brief, then stop.
    Brief(String),
}

/// The options before a move's text: the plate to make (`plate=NAME`) and what the move asks of
/// its walk (`walk=`, `town=`, `hold=`, `impulse=`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MoveOptions {
    pub plate: Option<String>,
    pub walk: WalkOptions,
    /// `move act`'s line itself, spoken as written instead of worded from the situation.
    pub text: Option<String>,
    /// The party's heroes (`party=`, persona ids): they move with the speaker and are drawn in the
    /// move's plate whether or not the shown picture's scan named them, and a hero of them whom it
    /// did not name still makes the move (`unanchored`).
    pub party: Vec<String>,
    /// Who the destination has (`resident=<id>|<who>`, repeated): each is one of the design's
    /// residents with that id.
    pub residents: Vec<ExpectedResident>,
    /// The destination as the caller already read the line (`to=<words>`): the one reading of
    /// where the line goes, so the move does not read it again, and the caller said the line, so
    /// the move says nothing.
    pub to: Option<String>,
}

/// Why a movement could not be carried through. `report` is everything printed before the failure
/// and the transition's records, ending in the failed record; `message` is the failed record's
/// words (the typed cause of a refused answer, never the model's text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveError {
    Failed {
        report: String,
        key: String,
        message: String,
    },
}

impl fmt::Display for MoveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failed {
                report,
                key,
                message,
            } => {
                let message = message.lines().collect::<Vec<_>>().join(" ");
                write!(
                    formatter,
                    "{report}\nthe transition failed: {key}: {message}"
                )
            }
        }
    }
}

impl std::error::Error for MoveError {}

/// Runs one `move` command against the host on `port` and gives its report.
pub async fn run(port: u16, command: MoveCommand) -> Result<String, DevError> {
    let cast_reply: CastReply<CastList> = get_json(port, cast_path::CAST).await?;
    let cast: CastList = dev_client::reply_value(cast_reply)?;
    let mut present = present_personas(&cast);
    let party = match &command {
        MoveCommand::Say { options, .. } | MoveCommand::Act { options, .. } => {
            options.party.clone()
        }
        _ => Vec::new(),
    };
    if !party.is_empty() {
        present = party_of(port, &present, &party).await?;
    }
    let outcome = match command {
        MoveCommand::Say { line, options } => {
            walk(port, &line, None, &present, None, &options).await
        }
        MoveCommand::Act {
            character,
            situation,
            options,
        } => {
            // A move the caller read and said goes where it read, with nothing said here.
            let (line, inventory) = if let Some(to) = &options.to {
                (
                    options.text.clone().unwrap_or_else(|| to.clone()),
                    Vec::new(),
                )
            } else {
                match speak(port, &character, situation.clone(), options.text.clone()).await {
                    Ok(said) => {
                        // What the line used up or gained of what the speaker holds, as the host
                        // took it.
                        let inventory: Vec<String> = said
                            .inventory
                            .iter()
                            .map(|change| {
                                format!(
                                    "inventory: {} {} -> {} ({})",
                                    change.item, change.before, change.after, change.why
                                )
                            })
                            .chain(sheets_for_gains(port, &character, &said.inventory).await)
                            .collect();
                        (said.line, inventory)
                    }
                    Err(error) => match unanchored(&error, &character, &options) {
                        Some((line, report)) => (line, vec![report]),
                        None => return Err(error),
                    },
                }
            };
            let spoken = Said {
                speaker: &character,
                situation: &situation,
            };
            walk(port, &line, None, &present, Some(spoken), &options)
                .await
                .map(|report| {
                    [report]
                        .into_iter()
                        .chain(inventory)
                        .collect::<Vec<_>>()
                        .join("\n")
                })
        }
        MoveCommand::Approach { character, options } => {
            super::approach::run(port, &character, &options, &cast).await
        }
        MoveCommand::Interpret(line) => {
            walk(
                port,
                &line,
                Some(TransitionStage::Interpreting),
                &present,
                None,
                &MoveOptions::default(),
            )
            .await
        }
        MoveCommand::Design(line) => {
            walk(
                port,
                &line,
                Some(TransitionStage::Designing),
                &present,
                None,
                &MoveOptions::default(),
            )
            .await
        }
        MoveCommand::Brief(line) => {
            walk(
                port,
                &line,
                Some(TransitionStage::Briefing),
                &present,
                None,
                &MoveOptions::default(),
            )
            .await
        }
    };
    outcome.map_err(DevError::Move)
}

/// The line `character` says about `situation`, worded by `persona say` and not voiced.
/// `character`'s line toward going somewhere: worded from `situation`, or `text` as written.
async fn speak(
    port: u16,
    character: &str,
    situation: String,
    text: Option<String>,
) -> Result<SaidLine, DevError> {
    let request = SayRequest {
        character: character.to_owned(),
        situation,
        model: None,
        speak: false,
        recent: Vec::new(),
        asked_by: None,
        intent: None,
        strike: false,
        text,
        expect: None,
        keep_back: Vec::new(),
    };
    let reply: PersonaReply<Spoken> = post_json(port, persona_path::PERSONA_SAY, &request).await?;
    let spoken = dev_client::reply_value(reply)?;
    Ok(spoken.said)
}

/// The characters a move with a `party=` carries: exactly the party's heroes, in its order, each
/// as the shown scene has them (`present`) or else by their stored persona (`stored`, the persona
/// list), so a hero the shown picture's scan did not name still moves and is drawn. Whoever else
/// the scene shows (the last place's keeper) stays behind: they are not drawn at the destination,
/// not one to talk to there and not a trader there. A party id with no stored persona fails the
/// move (`unknown_party_member`).
/// `party` as `present` (the shown scene's personas) has them, each one it lacks read from the
/// stored personas ([`with_party`]); the stored ones are read only when one is lacking.
pub(super) async fn party_of(
    port: u16,
    present: &[PersonaSummary],
    party: &[String],
) -> Result<Vec<PersonaSummary>, DevError> {
    let stored = if party
        .iter()
        .any(|id| !present.iter().any(|summary| &summary.id == id))
    {
        let listed: PersonaReply<Vec<PersonaSummary>> =
            get_json(port, persona_path::PERSONA).await?;
        dev_client::reply_value(listed)?
    } else {
        Vec::new()
    };
    with_party(present, party, &stored).map_err(DevError::Move)
}

pub(super) fn with_party(
    present: &[PersonaSummary],
    party: &[String],
    stored: &[PersonaSummary],
) -> Result<Vec<PersonaSummary>, MoveError> {
    party
        .iter()
        .map(|id| {
            present
                .iter()
                .chain(stored)
                .find(|summary| &summary.id == id)
                .cloned()
                .ok_or_else(|| MoveError::Failed {
                    report: String::new(),
                    key: "unknown_party_member".to_owned(),
                    message: format!("the party's {id} has no stored persona"),
                })
        })
        .collect()
}

/// The line of a party hero whose words the shown picture cannot anchor: `persona say` refused
/// because the picture's scan named no region for them (`unknown_character` for this speaker), the
/// speaker is of the move's `party=` and the line was given as written (`text=`). The move goes
/// on with that line, unanchored: no bubble on the plate, and the report's `unanchored:` line
/// tells the runner to show it as a caption. Any other refusal is the move's failure.
pub(super) fn unanchored(
    error: &DevError,
    speaker: &str,
    options: &MoveOptions,
) -> Option<(String, String)> {
    let DevError::Rejected {
        error:
            ReplyError::Persona(PersonaError::Shown {
                cause:
                    ShownSceneError::UnknownCharacter {
                        character, picture, ..
                    },
            }),
        ..
    } = error
    else {
        return None;
    };
    let text = options.text.as_ref()?;
    if character != speaker || !options.party.iter().any(|id| id == speaker) {
        return None;
    }
    Some((
        text.clone(),
        format!(
            "unanchored: {speaker} is in the party but not named in {picture}; the line goes on \
             as written"
        ),
    ))
}

/// The shown scene's characters that have a stored persona, in the scene's order.
pub(super) fn present_personas(cast: &CastList) -> Vec<PersonaSummary> {
    cast.members
        .iter()
        .filter_map(|member| {
            cast.personas
                .iter()
                .find(|summary| summary.id == member.name)
                .cloned()
        })
        .collect()
}
