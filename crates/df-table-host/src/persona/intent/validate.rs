//! Plan-level validation of a model's intent answer and its follow-on steps.

use serde::Deserialize;
use serde_json::Value;

use super::types::{
    Approaching, Intent, IntentKind, IntentScene, IntentWay, MAXIMUM_FOLLOW_ONS, ThingState,
    VisitedPlace,
};
use super::validate_step::step_of;
use crate::movement::types::{Direction, Distance, Pace, TargetDistance};
use crate::persona::line_judges::JudgeMiss;
use crate::persona::request::LineError;

/// A model's answer, as the schema has it; [`intent_of`] checks it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::persona) struct IntentAnswer {
    pub(super) intent: IntentKind,
    pub(super) target: Option<String>,
    pub(super) way: Option<String>,
    /// A place of `context.visited` a move goes back to.
    #[serde(default)]
    pub(super) revisit: Option<String>,
    /// How a move goes.
    #[serde(default)]
    pub(super) pace: Option<Pace>,
    /// A move away from its target or toward.
    #[serde(default)]
    pub(super) away: bool,
    /// The person an act concerns (done to them, to their things, or before them).
    #[serde(default)]
    pub(super) affects: Option<String>,
    /// The thing a move goes into.
    #[serde(default)]
    pub(super) enter: Option<String>,
    /// A step of then that depends on the one before it succeeding.
    #[serde(default)]
    pub(super) depends: bool,
    /// A look that reads writing.
    #[serde(default)]
    pub(super) reads: bool,
    /// A look into or through something.
    #[serde(default)]
    pub(super) into: bool,
    /// The step's own part of the line.
    #[serde(default)]
    pub(super) words: Option<String>,
    /// The state an act leaves its thing in.
    #[serde(default)]
    pub(super) sets: Option<ThingState>,
    /// The thing's name in that state.
    #[serde(default)]
    pub(super) renamed: Option<String>,
    /// The hero's stance after an act.
    #[serde(default)]
    pub(super) pose: Option<String>,
    /// The words said aloud in the line.
    #[serde(default)]
    pub(super) spoken: Option<String>,
    pub(super) direction: Option<Direction>,
    pub(super) toward: Option<String>,
    pub(super) distance: Option<Distance>,
    pub(super) candidates: Vec<String>,
    /// Everyone the line is said to, in the order they answer.
    #[serde(default)]
    pub(super) addressees: Vec<String>,
    pub(super) question: Option<String>,
    pub(super) because: String,
    /// The move goes on with the approach under way.
    #[serde(default, rename = "continue")]
    pub(super) keep_on: bool,
    /// What the line names as what it goes to, looks at, talks to or acts on, in its own words.
    #[serde(default)]
    pub(super) named: Option<String>,
    /// That the target id IS the thing named (Jev's assertion; code checks it is given).
    #[serde(default)]
    pub(super) target_is_named: bool,
    /// The thing named as a short plain noun phrase a picture search looks for, and the id it
    /// takes if it is added to the scene; only with `named`.
    #[serde(default)]
    pub(super) noun: Option<String>,
    #[serde(default)]
    pub(super) named_id: Option<String>,
    /// Whether the line has a meaning that can be read at all: a line that has none is only ever
    /// a clarify.
    #[serde(default = "meant")]
    pub(super) meaningful: bool,
    /// Whether the line commits the character to doing it now: a negation, a plan for later, a
    /// hypothetical or a joke does not, and is only ever answered or asked about.
    #[serde(default = "meant")]
    pub(super) committed: bool,
    /// Whether the line dictates a mechanical result instead of declaring an attempt.
    #[serde(default)]
    pub(super) asserts_outcome: bool,
    /// What the line does after this, in order (none on a follow-on itself).
    #[serde(default)]
    pub(super) then: Vec<IntentAnswer>,
}

/// An answer that does not say is taken as meant (a follow-on step shares its line's word).
fn meant() -> bool {
    true
}

pub(in crate::persona) fn read_intent(answer: &Value) -> Result<IntentAnswer, LineError> {
    IntentAnswer::deserialize(answer).map_err(|error| LineError::Malformed {
        detail: error.to_string(),
    })
}

/// What an answer is checked against beyond the scene (whose people never include the speaker:
/// `people_of`): the line, the scenario's way ids and the distances the design gave.
pub(in crate::persona) struct IntentBounds<'a> {
    /// The line itself, against which what is said aloud is checked.
    pub(in crate::persona) line: &'a str,
    /// The person the Talk page put the line to (a person of the scene: the route refuses one
    /// who is not): a talk or a trade is with them.
    pub(in crate::persona) addressee: Option<&'a str>,
    pub(in crate::persona) ways: &'a [IntentWay],
    pub(in crate::persona) distances: &'a [TargetDistance],
    pub(in crate::persona) approaching: Option<&'a Approaching>,
    pub(in crate::persona) visited: &'a [VisitedPlace],
}

pub(super) fn miss(reason: &str, note: String) -> JudgeMiss {
    JudgeMiss {
        note,
        reason: reason.to_owned(),
    }
}

/// `text` trimmed, none when blank.
pub(super) fn words(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

/// Checks `answer` and its follow-ons against the scene ([`step_of`] each): at most
/// [`MAXIMUM_FOLLOW_ONS`] follow-ons, none of them a clarify or with follow-ons of its own, and
/// none after a clarify or a done. Refused, never repaired.
pub(in crate::persona) fn intent_of(
    mut answer: IntentAnswer,
    scene: &IntentScene,
    bounds: &IntentBounds<'_>,
) -> Result<Intent, JudgeMiss> {
    // A line with no meaning never moves, talks, trades, acts or ends the roam: it is asked about.
    if !answer.meaningful
        && !matches!(
            answer.intent,
            IntentKind::Clarify | IntentKind::MetaOrInjection
        )
    {
        return Err(miss(
            "not_meaningful",
            "a line with no meaning is a clarify, with candidates from what the player could mean \
             here"
                .to_owned(),
        ));
    }
    // A line that commits to nothing (I don't go to the market, maybe later I'll climb it, what if
    // I jumped, a joke) never moves, talks, trades, acts or ends the roam: the game master answers
    // it, or asks.
    if !answer.committed
        && !speaks(answer.intent)
        && (!matches!(
            answer.intent,
            IntentKind::Ask | IntentKind::Clarify | IntentKind::MetaOrInjection
        ) || !answer.then.is_empty())
    {
        return Err(miss(
            "not_committed",
            "a line that commits to nothing now (a negation, a plan, a what-if, a joke) is an ask \
             the game master answers, or a clarify, with no then"
                .to_owned(),
        ));
    }
    let follow_ons = std::mem::take(&mut answer.then);
    let mut intent = step_of(answer, scene, bounds)?;
    // The first intent depends on no step before it.
    if std::mem::take(&mut intent.depends) {
        intent.dropped.push("depends".to_owned());
    }
    if follow_ons.is_empty() {
        speech_apart_from_deeds(&intent)?;
        return Ok(intent);
    }
    if matches!(
        intent.kind,
        IntentKind::Clarify | IntentKind::Done | IntentKind::MetaOrInjection
    ) {
        return Err(miss(
            "unclear_plan",
            format!("nothing follows a {}: then is empty", intent.kind.key()),
        ));
    }
    if follow_ons.len() > MAXIMUM_FOLLOW_ONS {
        return Err(miss(
            "unclear_plan",
            format!("then holds at most {MAXIMUM_FOLLOW_ONS} steps"),
        ));
    }
    for step in follow_ons {
        if !step.then.is_empty()
            || matches!(
                step.intent,
                IntentKind::Clarify | IntentKind::MetaOrInjection
            )
        {
            return Err(miss(
                "unclear_plan",
                "a step of then is never a clarify or meta_or_injection and has no then of its own"
                    .to_owned(),
            ));
        }
        // A step the line does not commit to now (and maybe later I'll climb down) is never
        // carried out: it is left out of the plan.
        if !step.committed && !matches!(step.intent, IntentKind::Ask) && !speaks(step.intent) {
            return Err(miss(
                "not_committed",
                "a step of then the line does not commit to now (a plan for later, a what-if) is \
                 left out of then"
                    .to_owned(),
            ));
        }
        let mut step = step_of(step, scene, bounds)?;
        // Words an earlier step already says are said once (live run 7: a deed with the whole
        // speech, then a talk for each of its sentences, said the speech three times): a talk or
        // a trade of them is that earlier speech and is left out, and another step keeps its
        // deed without them.
        if step.spoken.as_deref().is_some_and(|said| {
            std::iter::once(&intent)
                .chain(&intent.then)
                .filter_map(|earlier| earlier.spoken.as_deref())
                .any(|earlier| earlier.contains(said))
        }) {
            if speaks(step.kind) {
                intent.dropped.push("spoken".to_owned());
                continue;
            }
            step.spoken = None;
            step.dropped.push("spoken".to_owned());
        }
        // A step that does again what the step before it does, to the same one (thank her, wave
        // goodbye: two talks to the seller), is that step: one line said, one answer. A talk and a
        // trade to the same person are one turn with them too, a trade when either is one, so the
        // deal judge reads the line once.
        let before = match intent.then.len().checked_sub(1) {
            Some(last) => &mut intent.then[last],
            None => &mut intent,
        };
        if same_step(before, &step) {
            continue;
        }
        if same_person(before, &step) {
            if step.kind == IntentKind::Trade {
                before.kind = IntentKind::Trade;
            }
            continue;
        }
        intent.then.push(step);
    }
    speech_apart_from_deeds(&intent)?;
    Ok(intent)
}

/// Refuses speech that holds the words of a deed of the plan (a move, a look or an act): the
/// words a step does are never said aloud, whatever the judge labelled them.
fn speech_apart_from_deeds(intent: &Intent) -> Result<(), JudgeMiss> {
    let steps = || std::iter::once(intent).chain(&intent.then);
    let deeds: Vec<&str> = steps()
        .filter(|step| {
            matches!(
                step.kind,
                IntentKind::Move
                    | IntentKind::Look
                    | IntentKind::Act
                    | IntentKind::Cast
                    | IntentKind::Attack
                    | IntentKind::Rest
            )
        })
        .filter_map(|step| step.words.as_deref())
        .collect();
    for said in steps().filter_map(|step| step.spoken.as_deref()) {
        if deeds.iter().any(|deed| said.contains(deed)) {
            return Err(miss(
                "spoken_is_deed",
                "spoken is only what the hero says aloud: the words of a deed (a move, a look or \
                 an act) are never spoken"
                    .to_owned(),
            ));
        }
    }
    Ok(())
}

/// Refuses words said aloud that the line does not have, whatever the step's kind: only what the
/// line speaks is ever voiced.
pub(super) fn check_spoken(
    spoken: Option<&str>,
    bounds: &IntentBounds<'_>,
) -> Result<(), JudgeMiss> {
    match words(spoken.map(str::to_owned)) {
        Some(said) if !bounds.line.contains(said.as_str()) => Err(miss(
            "unspoken_words",
            "spoken is the words said aloud exactly as the line has them, or null".to_owned(),
        )),
        _ => Ok(()),
    }
}

/// Whether `kind` is speech to someone there (a talk or a trade): said whatever it says, a refusal
/// or a no included, so whether it commits to a deed never holds it back.
pub(super) fn speaks(kind: IntentKind) -> bool {
    matches!(kind, IntentKind::Talk | IntentKind::Trade)
}

/// Whether `step` has no words of its own to say beyond `before`'s: a step with a distinct spoken
/// part is never merged into the one before it, or those words would be lost.
fn adds_no_speech(before: &Intent, step: &Intent) -> bool {
    step.spoken.is_none() || step.spoken == before.spoken
}

/// Whether `before` and `step` are each a talk or a trade, both with the same person.
fn same_person(before: &Intent, step: &Intent) -> bool {
    adds_no_speech(before, step)
        && speaks(before.kind)
        && speaks(step.kind)
        && before.target.is_some()
        && before.target == step.target
}

/// Whether `step` does what `before` does, to the same one, the same way.
fn same_step(before: &Intent, step: &Intent) -> bool {
    adds_no_speech(before, step)
        && before.kind == step.kind
        && before.target == step.target
        && before.way == step.way
        && before.direction == step.direction
        && before.toward == step.toward
}
