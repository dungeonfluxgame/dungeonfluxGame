//! Per-step intent validation against scene entities, ways, distances, and active approaches.

use df_content::world_bible::is_valid_id;

use super::types::{DistanceSource, Intent, IntentKind, IntentScene};
use super::validate::{IntentAnswer, IntentBounds, check_spoken, miss, speaks, words};
use crate::movement::types::{Direction, Distance, distance_of};
use crate::persona::line_judges::JudgeMiss;

/// Leaves out the fields `answer`'s kind does not use, and names them: a field too many is no
/// reason to lose the line.
fn drop_unused(answer: &mut IntentAnswer) -> Vec<String> {
    let kind = answer.intent;
    let moves = kind == IntentKind::Move;
    let faces = matches!(kind, IntentKind::Move | IntentKind::Look);
    let clarifies = kind == IntentKind::Clarify;
    let mut dropped: Vec<String> = Vec::new();
    if !moves && std::mem::take(&mut answer.keep_on) {
        dropped.push("continue".to_owned());
    }
    let mut drop = |cleared: bool, field: &str| {
        if cleared {
            dropped.push(field.to_owned());
        }
    };
    drop(!moves && answer.way.take().is_some(), "way");
    drop(!moves && answer.revisit.take().is_some(), "revisit");
    drop(!faces && answer.enter.take().is_some(), "enter");
    drop(
        kind != IntentKind::Act && answer.sets.take().is_some(),
        "sets",
    );
    drop(
        kind != IntentKind::Act && answer.pose.take().is_some(),
        "pose",
    );
    drop(
        (kind != IntentKind::Act || answer.sets.is_none()) && answer.renamed.take().is_some(),
        "renamed",
    );
    drop(
        kind != IntentKind::Look && std::mem::take(&mut answer.reads),
        "reads",
    );
    drop(
        kind != IntentKind::Look && std::mem::take(&mut answer.into),
        "into",
    );
    drop(!moves && answer.pace.take().is_some(), "pace");
    drop(!moves && std::mem::take(&mut answer.away), "away");
    drop(
        !matches!(
            kind,
            IntentKind::Act | IntentKind::Attack | IntentKind::Cast
        ) && answer.affects.take().is_some(),
        "affects",
    );
    drop(!faces && answer.direction.take().is_some(), "direction");
    drop(!faces && answer.toward.take().is_some(), "toward");
    drop(!moves && answer.distance.take().is_some(), "distance");
    drop(!clarifies && answer.question.take().is_some(), "question");
    drop(
        !clarifies && !std::mem::take(&mut answer.candidates).is_empty(),
        "candidates",
    );
    drop(
        !matches!(kind, IntentKind::Talk | IntentKind::Trade)
            && !std::mem::take(&mut answer.addressees).is_empty(),
        "addressees",
    );
    drop(
        matches!(
            kind,
            IntentKind::Done | IntentKind::Clarify | IntentKind::Rest | IntentKind::MetaOrInjection
        ) && answer.target.take().is_some(),
        "target",
    );
    dropped
}

/// The noun and the id a search for what the line names goes by, when the line names something
/// the scene has no id for (a move or a look with no target): a short noun phrase, and a place id
/// no thing or person of the scene has. Left out otherwise.
fn searched_for(
    answer: &mut IntentAnswer,
    named: Option<&str>,
    scene: &IntentScene,
) -> Result<(Option<String>, Option<String>), JudgeMiss> {
    let noun = words(answer.noun.take());
    let named_id = words(answer.named_id.take());
    // A move or a look toward something the scene has no id for always searches the picture; an
    // act or an ask does when the judge gives the noun of a thing at the place (never something
    // carried, a spell or an idea).
    let searched = named.is_some()
        && answer.target.is_none()
        && answer.way.is_none()
        && answer.revisit.is_none()
        && answer.enter.is_none()
        && answer.direction.is_none()
        && (matches!(answer.intent, IntentKind::Move | IntentKind::Look)
            || (matches!(answer.intent, IntentKind::Act | IntentKind::Ask) && noun.is_some()));
    if !searched {
        return Ok((None, None));
    }
    // The search goes by the judge's noun, else the line's own words for the thing (host 45: three
    // refusals for a missing noun lost "I jump over the wall into the garden").
    let Some(noun) = noun
        .or_else(|| named.map(str::to_owned))
        .filter(|noun| noun.chars().count() <= 64)
    else {
        return Err(miss(
            "missing_noun",
            "something named that the scene has no id for needs noun, a short noun phrase of it"
                .to_owned(),
        ));
    };
    let taken = |id: &str| {
        scene.things.iter().any(|thing| thing.id == id)
            || scene.people.iter().any(|person| person.id == id)
    };
    // The new id is the judge's, else one made from the noun, numbered past any the scene has.
    if let Some(id) = named_id.filter(|id| is_valid_id(id) && !taken(id)) {
        return Ok((Some(noun), Some(id)));
    }
    let stem = noun
        .to_lowercase()
        .split(|letter: char| !letter.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    let stem = if stem.starts_with(|letter: char| letter.is_ascii_lowercase()) {
        stem
    } else {
        format!("thing_{stem}")
    };
    let made = (1..100)
        .map(|number| {
            if number == 1 {
                stem.clone()
            } else {
                format!("{stem}_{number}")
            }
        })
        .find(|id| is_valid_id(id) && !taken(id));
    match made {
        Some(id) => Ok((Some(noun), Some(id))),
        None => Err(miss(
            "invalid_named_id",
            "named_id is a new lowercase id (letters, digits, '_' or '-') no thing or person of \
             the scene has"
                .to_owned(),
        )),
    }
}

/// A move that goes on with the approach under way: its target is that approach's, and a target,
/// way, direction or toward that says the same are left out; a different target is a new move,
/// not a continuation, and is refused as one. Refused when no approach is under way.
fn continued(
    answer: IntentAnswer,
    mut dropped: Vec<String>,
    bounds: &IntentBounds<'_>,
) -> Result<Intent, JudgeMiss> {
    let Some(approaching) = bounds.approaching else {
        return Err(miss(
            "no_approach",
            "continue is true only while context.approaching names an approach".to_owned(),
        ));
    };
    if answer
        .target
        .as_deref()
        .is_some_and(|target| target != approaching.id)
        || answer.way.is_some()
        || answer.revisit.is_some()
    {
        return Err(miss(
            "continue_conflict",
            format!(
                "continue goes on toward '{}': a different target, a way or a place gone back to \
                 is a new move, with continue false",
                approaching.id
            ),
        ));
    }
    for (given, field) in [
        (answer.target.is_some(), "target"),
        (answer.direction.is_some(), "direction"),
        (answer.toward.is_some(), "toward"),
        (answer.distance.is_some(), "distance"),
    ] {
        if given {
            dropped.push(field.to_owned());
        }
    }
    check_spoken(answer.spoken.as_deref(), bounds)?;
    Ok(Intent {
        target: Some(approaching.id.clone()),
        pace: answer.pace,
        depends: answer.depends,
        words: words(answer.words),
        spoken: words(answer.spoken),
        dropped,
        continues: true,
        named: words(answer.named),
        asserts_outcome: answer.asserts_outcome,
        ..Intent::empty(IntentKind::Move, answer.because)
    })
}

/// Checks one step against the scene: each id is the scene's (a person is never the speaker), a
/// way is one of the scenario's, a move names exactly one of a way, a target or what it goes
/// toward, a move toward something knows how far it is (the design's distance wins over the
/// judge's), a trade is with someone who sells and a clarify weighs its candidates and asks its
/// question. The fields its kind does not use are left out and named ([`drop_unused`]).
pub(super) fn step_of(
    mut answer: IntentAnswer,
    scene: &IntentScene,
    bounds: &IntentBounds<'_>,
) -> Result<Intent, JudgeMiss> {
    let mut dropped = drop_unused(&mut answer);
    // With no approach under way, a move that says where it goes is a new move: continue is left
    // out, never a reason to lose the line (live run 4: "I wade through the arch and go on to
    // the ferry storehouse" was read as going on, refused three times, and played as a bare act).
    let goes_somewhere = answer.way.is_some()
        || answer.revisit.is_some()
        || answer.enter.is_some()
        || answer.target.is_some()
        || answer.toward.is_some();
    if answer.keep_on && bounds.approaching.is_none() && goes_somewhere {
        answer.keep_on = false;
        dropped.push("continue".to_owned());
    }
    if answer.keep_on {
        return continued(answer, dropped, bounds);
    }
    let named = words(answer.named.take());
    // The target of a look or a move for a line that names something is that very thing, as Jev
    // asserts; when Jev does not assert it (a sign that is only part of a gate's description),
    // the target is left out and the words go on (`toward`), so the plate is searched by its noun,
    // never a refusal (host 46 gave up three times on it). A talk's or a trade's target is the
    // person addressed: what it names (a ware, a topic) is its subject, never the target.
    if matches!(answer.intent, IntentKind::Move | IntentKind::Look)
        && answer.target.is_some()
        && named.is_some()
        && !answer.target_is_named
    {
        answer.target = None;
        dropped.push("target".to_owned());
    }
    // So with a move into something: the thing gone into must be the very thing named (the
    // nearest house is no fruit stall: host 49), else the words go to the search. A look into
    // something may name the thing that holds it (the market's shopfronts for the nearest shop).
    if answer.intent == IntentKind::Move
        && answer.enter.is_some()
        && named.is_some()
        && !answer.target_is_named
    {
        answer.enter = None;
        dropped.push("enter".to_owned());
    }
    let (noun, named_id) = searched_for(&mut answer, named.as_deref(), scene)?;
    if matches!(answer.intent, IntentKind::Move | IntentKind::Look)
        && answer.target.is_none()
        && answer.way.is_none()
        && answer.revisit.is_none()
        && answer.enter.is_none()
        && answer.direction.is_none()
        && answer.toward.is_none()
    {
        answer.toward.clone_from(&named);
    }
    let kind = answer.intent;
    let is_thing = |id: &str| scene.things.iter().any(|thing| thing.id == id);
    let person = |id: &str| scene.people.iter().find(|person| person.id == id);
    if let Some(target) = &answer.target
        && !is_thing(target)
        && person(target).is_none()
    {
        return Err(miss(
            "unknown_target",
            format!("'{target}' is no id of context.things or context.people"),
        ));
    }
    // A talk or a trade put to the person the Talk page chose is put to them, whoever
    // else the judge read: the seller and person checks below hold for that person.
    if speaks(kind)
        && let Some(addressee) = bounds.addressee.filter(|id| person(id).is_some())
    {
        answer.target = Some(addressee.to_owned());
        answer.addressees.clear();
    }
    // A trade is with someone who sells. Read with someone who sells nothing (a thing held out,
    // shown or handed to them), it is the deed done to them, with the words said with it: no
    // deal is there to judge, and refusing it lost the line (live run 4: "I hold out your survey
    // sheet to you ... Who else knew?" was read as a trade three times, each refused, and the
    // line fell back to an act with its words never said).
    let sells_nothing = answer
        .target
        .as_deref()
        .and_then(person)
        .is_some_and(|other| !other.sells);
    let kind = if kind == IntentKind::Trade && sells_nothing {
        IntentKind::Act
    } else {
        kind
    };
    let addressees = addressees_of(&mut answer, |id| person(id).is_some())?;
    if let Some(way) = &answer.way
        && !bounds.ways.iter().any(|known| &known.id == way)
    {
        return Err(miss(
            "unknown_way",
            format!("'{way}' is no id of context.ways"),
        ));
    }
    check_spoken(answer.spoken.as_deref(), bounds)?;
    // A way on (a thing whose id is a direction's key: the road ahead) has no state of its own.
    if answer.sets.is_some()
        && answer
            .target
            .as_deref()
            .is_none_or(|id| !is_thing(id) || Direction::from_key(id).is_some())
    {
        return Err(miss(
            "no_thing_to_set",
            "sets is the state the act leaves its target in, a thing of context.things, no way on"
                .to_owned(),
        ));
    }
    if let Some(id) = &answer.enter
        && !is_thing(id)
    {
        return Err(miss(
            "unknown_target",
            format!("enter '{id}' is no id of context.things"),
        ));
    }
    if let Some(id) = &answer.affects
        && person(id).is_none()
    {
        return Err(miss(
            "not_a_person",
            format!("affects '{id}' is no one in context.people"),
        ));
    }
    if let Some(place) = &answer.revisit
        && !bounds.visited.iter().any(|visited| &visited.id == place)
    {
        return Err(miss(
            "unknown_place",
            format!("'{place}' is no id of context.visited"),
        ));
    }
    let toward = words(answer.toward);
    let question = words(answer.question);
    let mut intent = Intent {
        kind,
        target: answer.target,
        way: answer.way,
        revisit: answer.revisit,
        pace: answer.pace,
        away: answer.away,
        affects: answer.affects,
        enter: answer.enter,
        depends: answer.depends,
        reads: answer.reads,
        into: answer.into,
        words: words(answer.words),
        sets: answer.sets,
        pose: words(answer.pose),
        renamed: words(answer.renamed),
        addressees,
        spoken: words(answer.spoken),
        direction: answer.direction,
        toward,
        distance: None,
        distance_from: None,
        candidates: Vec::new(),
        question,
        because: answer.because,
        then: Vec::new(),
        dropped: std::mem::take(&mut dropped),
        continues: false,
        named,
        noun,
        named_id,
        asserts_outcome: answer.asserts_outcome,
        fallback: false,
    };
    match kind {
        IntentKind::Move => settle_move(&mut intent, answer.distance, bounds)?,
        IntentKind::Look => {
            if intent.enter.is_some()
                && (intent.target.is_some()
                    || intent.direction.is_some()
                    || intent.toward.is_some())
            {
                return Err(miss(
                    "look_unclear",
                    "a look into something names only enter".to_owned(),
                ));
            }
            if intent.direction.is_some() && intent.target.is_some() {
                return Err(miss(
                    "look_unclear",
                    "a look names a target or a direction, not both".to_owned(),
                ));
            }
            if intent.target.is_some() && intent.toward.is_some() {
                return Err(miss(
                    "look_unclear",
                    "a look names a target or toward, not both".to_owned(),
                ));
            }
            if intent.direction.is_some() && intent.toward.is_none() {
                return Err(miss(
                    "look_unclear",
                    "a direction is given with toward, what lies that way".to_owned(),
                ));
            }
        }
        IntentKind::Clarify => {
            intent.candidates = clarify_candidates(answer.candidates, scene, bounds)?;
            if intent.question.is_none() {
                return Err(miss(
                    "missing_question",
                    "clarify needs its one short question, naming each candidate".to_owned(),
                ));
            }
        }
        // A talk said to whoever is there names no one: the addressee judge reads whom it is put
        // to. A trade is always with someone.
        IntentKind::Talk if intent.target.is_none() => {}
        IntentKind::Talk | IntentKind::Trade => {
            let Some(target) = intent.target.as_deref() else {
                return Err(miss(
                    "missing_target",
                    format!("{} needs the id of someone in context.people", kind.key()),
                ));
            };
            let Some(person) = person(target) else {
                return Err(miss(
                    "not_a_person",
                    format!("'{target}' is no one in context.people"),
                ));
            };
            if kind == IntentKind::Trade && !person.sells {
                return Err(miss(
                    "not_a_seller",
                    format!("'{target}' sells nothing: trade is with someone whose sells is true"),
                ));
            }
        }
        IntentKind::Act
        | IntentKind::Cast
        | IntentKind::Attack
        | IntentKind::Rest
        | IntentKind::MetaOrInjection
        | IntentKind::Ask
        | IntentKind::Done => {}
    }
    Ok(intent)
}

/// Everyone a talk or a trade is said to, in the order they answer, each someone of the scene
/// once: the target is the first of them when none is given, and must be one of them when it is.
/// A line to one person is that person's alone (the target), and the list is empty.
fn addressees_of(
    answer: &mut IntentAnswer,
    present: impl Fn(&str) -> bool,
) -> Result<Vec<String>, JudgeMiss> {
    let mut addressees: Vec<String> = Vec::new();
    for id in std::mem::take(&mut answer.addressees) {
        if !present(&id) {
            return Err(miss(
                "unknown_addressee",
                format!("'{id}' is no one of context.people the line can be said to"),
            ));
        }
        if !addressees.contains(&id) {
            addressees.push(id);
        }
    }
    if let Some(target) = &answer.target
        && !addressees.is_empty()
        && !addressees.contains(target)
    {
        return Err(miss(
            "target_not_addressed",
            "target is one of addressees when both are given".to_owned(),
        ));
    }
    if answer.target.is_none() {
        answer.target = addressees.first().cloned();
    }
    if addressees.len() < 2 {
        addressees.clear();
    }
    Ok(addressees)
}

/// The readings a clarify weighs: at least two, each once, each an id of the scene (not the
/// speaker), a way id or a direction's key. Fewer is no real conflict: the judge is to pick the
/// most plausible reading instead.
fn clarify_candidates(
    given: Vec<String>,
    scene: &IntentScene,
    bounds: &IntentBounds<'_>,
) -> Result<Vec<String>, JudgeMiss> {
    let known = |id: &str| {
        scene.things.iter().any(|thing| thing.id == id)
            || scene.people.iter().any(|person| person.id == id)
            || bounds.ways.iter().any(|way| way.id == id)
            || Direction::from_key(id).is_some()
    };
    let mut candidates: Vec<String> = Vec::new();
    for id in given {
        if !known(&id) {
            return Err(miss(
                "unknown_candidate",
                format!("candidate '{id}' is no id of the scene, way or direction"),
            ));
        }
        if !candidates.contains(&id) {
            candidates.push(id);
        }
    }
    if candidates.len() < 2 {
        return Err(miss(
            "no_conflict",
            "clarify needs at least two conflicting readings in candidates; with fewer, answer \
             the most plausible reading instead"
                .to_owned(),
        ));
    }
    Ok(candidates)
}

/// A move names exactly one of a way, a place gone back to, a target or a direction with its
/// words; a move toward something takes the design's distance for it, else the judge's, and has
/// one.
fn settle_move(
    intent: &mut Intent,
    judged: Option<Distance>,
    bounds: &IntentBounds<'_>,
) -> Result<(), JudgeMiss> {
    // toward alone is something in sight the scene has no id for yet: the caller looks for it on
    // the picture and reads the line again.
    let named = [
        intent.way.is_some(),
        intent.revisit.is_some(),
        intent.enter.is_some(),
        intent.target.is_some(),
        intent.toward.is_some(),
    ];
    if named.iter().filter(|given| **given).count() != 1 {
        return Err(miss(
            "move_unclear",
            "a move names exactly one of way, revisit, enter, target, or toward (with or without \
             a direction)"
                .to_owned(),
        ));
    }
    if intent.direction.is_some() && intent.toward.is_none() {
        return Err(miss(
            "move_unclear",
            "a direction is given with toward, what lies that way".to_owned(),
        ));
    }
    if intent.way.is_some() || intent.revisit.is_some() || intent.enter.is_some() {
        // A move by a way is designed afresh, and one back to a place shows it as it was left: a
        // distance given with either is left out.
        if judged.is_some() {
            intent.dropped.push("distance".to_owned());
        }
        return Ok(());
    }
    let designed = intent
        .target
        .as_deref()
        .and_then(|target| distance_of(bounds.distances, target));
    // A move toward something nobody gave a distance for (a place out of sight: "I go on down
    // the stair toward the river landing") is as far as a move can be: the line stands and the
    // hero sets off toward it (live run 4: refused three times as `missing_distance`, five
    // lines were played as bare acts).
    let (distance, source) = match (designed, judged) {
        (Some(distance), _) => (distance, DistanceSource::Design),
        (None, Some(distance)) => (distance, DistanceSource::Judge),
        (None, None) => (Distance::OnTheHorizon, DistanceSource::Assumed),
    };
    intent.distance = Some(distance);
    intent.distance_from = Some(source);
    Ok(())
}
