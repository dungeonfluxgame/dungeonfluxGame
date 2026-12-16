//! The dev CLI's side: `persona intent` and `persona intent scene`.

use super::routes::{PERSONA_INTENT, PERSONA_INTENT_SCENE};
use super::types::{
    Approaching, ApproachingRecord, DistanceSource, Intent, IntentReply, IntentRequest,
    IntentScene, IntentSceneRequest, IntentWay, IntentWayRecord, ThingState, VisitedPlace,
    VisitedPlaceRecord,
};
use crate::command::{CommandError, bad_choice};
use crate::dev::DevError;
use crate::dev_client::{post_json, reply_value};
use crate::movement::types::{Direction, Distance, Pace, TargetDistance};
use crate::persona::options::take_options;
use crate::persona::request::PersonaReply;

/// `persona intent` of the dev CLI.
pub const PERSONA_INTENT_USAGE: &str = concat!(
    "persona intent scene <speaker> | persona intent [recent=<line>]... [way=<id>|<meaning>]... ",
    "[distance=<id>:<band>]... [approaching=<id>|<name>|<steps>] [visited=<id>|<name>]... ",
    "[picked=<id>] [to=<person id>] ",
    "[model=<name>] <speaker> <line...>"
);

/// A `persona intent` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntentCommand {
    Judge(Box<IntentRequest>),
    Scene(IntentSceneRequest),
}

const INTENT_KEYS: [&str; 8] = [
    "recent",
    "way",
    "distance",
    "approaching",
    "visited",
    "picked",
    "to",
    "model",
];

/// Reads the words after `persona intent`.
pub(in crate::persona) fn parse_intent(words: &[String]) -> Result<IntentCommand, CommandError> {
    let usage = || CommandError::Usage(PERSONA_INTENT_USAGE);
    if let [verb, speaker] = words
        && verb == "scene"
    {
        return Ok(IntentCommand::Scene(IntentSceneRequest {
            speaker: speaker.clone(),
        }));
    }
    let (given, rest) = take_options(words, &INTENT_KEYS);
    let [speaker, line @ ..] = rest else {
        return Err(usage());
    };
    if line.is_empty() {
        return Err(usage());
    }
    let mut request = IntentRequest {
        speaker: speaker.clone(),
        line: line.join(" "),
        recent: Vec::new(),
        ways: Vec::new(),
        distances: Vec::new(),
        approaching: None,
        visited: Vec::new(),
        picked: None,
        addressee: None,
        model: None,
    };
    for &(key, value) in &given {
        match key {
            "recent" => request.recent.push(value.to_owned()),
            "way" => {
                let expected = || bad_choice(key, value, "<way id>|<what it means>");
                let (id, meaning) = value.split_once('|').ok_or_else(expected)?;
                request.ways.push(
                    IntentWay::try_from(IntentWayRecord {
                        id: id.trim().to_owned(),
                        meaning: meaning.trim().to_owned(),
                    })
                    .map_err(|_| expected())?,
                );
            }
            "distance" => {
                let (id, band) = value
                    .split_once(':')
                    .and_then(|(id, band)| Some((id, Distance::from_key(band)?)))
                    .ok_or_else(|| bad_choice(key, value, "<id>:<within_reach|..>"))?;
                request.distances.push(TargetDistance {
                    id: id.to_owned(),
                    distance: band,
                });
            }
            "approaching" => {
                let expected = || bad_choice(key, value, "<id>|<what it goes toward>|<steps>");
                let [id, name, steps] = value.splitn(3, '|').collect::<Vec<_>>()[..] else {
                    return Err(expected());
                };
                let steps = steps.trim().parse().map_err(|_| expected())?;
                request.approaching = Some(
                    Approaching::try_from(ApproachingRecord {
                        id: id.trim().to_owned(),
                        name: name.trim().to_owned(),
                        steps,
                    })
                    .map_err(|_| expected())?,
                );
            }
            "visited" => {
                let expected = || bad_choice(key, value, "<place id>|<its name>");
                let (id, name) = value.split_once('|').ok_or_else(expected)?;
                request.visited.push(
                    VisitedPlace::try_from(VisitedPlaceRecord {
                        id: id.trim().to_owned(),
                        name: name.trim().to_owned(),
                    })
                    .map_err(|_| expected())?,
                );
            }
            "picked" => request.picked = Some(value.to_owned()),
            "to" => request.addressee = Some(value.to_owned()),
            _ => request.model = Some(value.to_owned()),
        }
    }
    Ok(IntentCommand::Judge(Box::new(request)))
}

fn scene_lines(scene: &IntentScene) -> Vec<String> {
    let mut lines = vec![format!("place={}", scene.place.as_deref().unwrap_or("-"))];
    lines.extend(
        scene
            .things
            .iter()
            .map(|thing| format!("thing {} ({})", thing.id, thing.name)),
    );
    // Each thing's look as the host keeps it now (its notes told after it), on a line of its own.
    lines.extend(scene.things.iter().filter_map(|thing| {
        let look = thing.look.as_deref()?.replace(['\n', '\r'], " ");
        Some(format!("look {} {look}", thing.id))
    }));
    lines.extend(scene.people.iter().map(|person| {
        format!(
            "person {} ({}) sells={}",
            person.id, person.name, person.sells
        )
    }));
    lines
}

/// The lines of one step of a reading (`0` the first intent, then each follow-on in order): one
/// `step=<n> <field>=<value>` line per field, `-` for none, a value's line breaks as spaces, so
/// every step is printed and read back the same way (`intent_load` in the runner).
fn step_lines(at: usize, step: &Intent) -> Vec<String> {
    let text = |value: Option<&str>| value.map_or_else(|| "-".to_owned(), one_line);
    let list = |values: &[String]| {
        if values.is_empty() {
            "-".to_owned()
        } else {
            values.join(",")
        }
    };
    [
        ("kind", step.kind.key().to_owned()),
        ("target", text(step.target.as_deref())),
        ("way", text(step.way.as_deref())),
        ("revisit", text(step.revisit.as_deref())),
        ("pace", step.pace.map_or("-", Pace::key).to_owned()),
        ("away", step.away.to_string()),
        ("affects", text(step.affects.as_deref())),
        ("enter", text(step.enter.as_deref())),
        ("depends", step.depends.to_string()),
        ("reads", step.reads.to_string()),
        ("into", step.into.to_string()),
        ("words", text(step.words.as_deref())),
        ("sets", step.sets.map_or("-", ThingState::key).to_owned()),
        ("renamed", text(step.renamed.as_deref())),
        ("pose", text(step.pose.as_deref())),
        ("spoken", text(step.spoken.as_deref())),
        (
            "direction",
            step.direction.map_or("-", Direction::key).to_owned(),
        ),
        ("toward", text(step.toward.as_deref())),
        (
            "distance",
            step.distance.map_or("-", Distance::key).to_owned(),
        ),
        (
            "distance_from",
            step.distance_from
                .map_or("-", DistanceSource::key)
                .to_owned(),
        ),
        ("continue", step.continues.to_string()),
        ("named", text(step.named.as_deref())),
        ("noun", text(step.noun.as_deref())),
        ("named_id", text(step.named_id.as_deref())),
        ("addressees", list(&step.addressees)),
        ("asserts_outcome", step.asserts_outcome.to_string()),
    ]
    .into_iter()
    .map(|(field, value)| format!("step={at} {field}={value}"))
    .collect()
}

/// One line of text: every line break and control character a space, so a value (the judge's
/// own words included) is never read back as a line of its own.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|letter| if letter.is_control() { ' ' } else { letter })
        .collect()
}

/// The lines `persona intent` prints for a reply: the validated steps (`step=<n> <field>=<value>`,
/// the first intent as step 0), then `addressee_gone=` when the addressee left, the first
/// intent's `candidates=`, `question=`, `fallback=`, `unused_field=` and `because=`, then the
/// scene's lines. Each is one line whatever the model's words hold, so the runner reads the
/// steps from the lines that begin `step=` and no other.
pub(in crate::persona) fn judge_lines(answered: &IntentReply) -> Vec<String> {
    let intent = &answered.intent;
    let mut lines: Vec<String> = std::iter::once(intent)
        .chain(&intent.then)
        .enumerate()
        .flat_map(|(at, step)| step_lines(at, step))
        .collect();
    if let Some(gone) = &answered.gone {
        lines.push(format!("addressee_gone={}", one_line(gone)));
    }
    lines.extend([
        format!("candidates={}", one_line(&intent.candidates.join(","))),
        format!(
            "question={}",
            one_line(intent.question.as_deref().unwrap_or("-"))
        ),
        format!("fallback={}", intent.fallback),
        format!("unused_field={}", one_line(&intent.dropped.join(","))),
        format!("because={}", one_line(&intent.because)),
    ]);
    lines.extend(
        scene_lines(&answered.scene)
            .iter()
            .map(|line| one_line(line)),
    );
    lines
}

/// Runs a `persona intent` command: the reading's steps ([`step_lines`], the first intent as step
/// 0), then the first intent's `candidates=`, `question=`, `fallback=`, `unused_field=` and
/// `because=`, then the scene's lines; or the scene's lines alone.
pub(in crate::persona) async fn run(port: u16, command: IntentCommand) -> Result<String, DevError> {
    match command {
        IntentCommand::Scene(request) => {
            let reply: PersonaReply<IntentScene> =
                post_json(port, PERSONA_INTENT_SCENE, &request).await?;
            Ok(scene_lines(&reply_value(reply)?).join("\n"))
        }
        IntentCommand::Judge(request) => {
            let reply: PersonaReply<IntentReply> =
                post_json(port, PERSONA_INTENT, &request).await?;
            Ok(judge_lines(&reply_value(reply)?).join("\n"))
        }
    }
}
