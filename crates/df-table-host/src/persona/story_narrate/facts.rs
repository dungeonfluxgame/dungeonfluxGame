//! Fact builders for story, closing, approach, and world narration moments.

use serde_json::{Value, json};

use super::types::{Moment, NarrateRequest};
use crate::persona::intent::IntentScene;
use crate::persona::story::{Story, StoryEvidence, StoryScene};
use crate::persona::story_way::{StoryWay, WayStage, current_stage};
use crate::persona::world_experience::prompt_cue_json;

/// What a moment that is always told at `scene` is told beyond what the party knows: the place's
/// danger (all there is as it comes upon the party; in the open once it has struck), at a stand
/// the deed made against it and how its roll came out, at an epilogue the people of the story by
/// their office, and, for the narrator alone at those two (`storyteller_only`), the story's truth
/// and what the place turns on, so it can tell what a deed does to the danger and what play
/// settled. The hidden judge still reads the line.
pub(in crate::persona) fn closing_facts(
    story: &Story,
    scene: &StoryScene,
    request: &NarrateRequest,
    here: &[String],
) -> Value {
    let turns_on: Vec<&str> = story
        .beats
        .iter()
        .filter(|beat| beat.scene == scene.id)
        .map(|beat| beat.turns_on.as_str())
        .collect();
    if request.moment == Moment::Danger {
        return json!({"danger": scene.danger});
    }
    if request.moment == Moment::Encounter {
        let encounter =
            df_narrative::pending_encounters_at(&story.encounters, &story.steering, &scene.id)
                .into_iter()
                .next()
                .or_else(|| {
                    story
                        .encounters
                        .iter()
                        .find(|entry| entry.where_id == scene.id)
                });
        return json!({
            "encounter": encounter.map(|entry| json!({
                "id": entry.id,
                "kind": entry.kind.key(),
                "setup": entry.setup,
                "stakes": entry.stakes,
                "trigger": entry.trigger,
                "participants": entry.participants.iter().filter_map(|id| {
                    story.characters.iter().find(|c| &c.id == id).map(|c| &c.role)
                }).collect::<Vec<_>>(),
            })),
        });
    }
    if request.moment == Moment::Surprise {
        let surprise =
            df_narrative::ready_surprises_at(&story.surprises, &story.steering, &scene.id)
                .into_iter()
                .next()
                .or_else(|| {
                    story
                        .surprises
                        .iter()
                        .find(|entry| entry.reveal_scene == scene.id)
                });
        return json!({
            "surprise": surprise.map(|entry| json!({
                "id": entry.id,
                "kind": entry.kind.key(),
                "foreshadowing": entry.foreshadowing,
                "truth_shift": entry.truth_shift,
                "affected": entry.affected_characters.iter().filter_map(|id| {
                    story.characters.iter().find(|c| &c.id == id).map(|c| &c.role)
                }).collect::<Vec<_>>(),
            })),
        });
    }
    if request.moment == Moment::Stand {
        return json!({
            "danger": scene.danger,
            "stand": {
                "deed": request.told.deed, "outcome": request.told.outcome,
                "impossible": request.told.impossible
            },
            "storyteller_only": {"truth": story.truth, "turns_on": turns_on},
        });
    }
    let office_of = |id: &str| {
        story
            .characters
            .iter()
            .find(|character| character.id == id)
            .map(|character| character.role.as_str())
    };
    let findings = &story.findings;
    let count = |held: &dyn Fn(&str) -> bool| {
        story
            .evidence
            .iter()
            .filter(|piece| held(&piece.id))
            .count()
    };
    let closing_questions: Vec<&str> = if story.closing_questions.is_empty() {
        story.genre.default_closing_questions().to_vec()
    } else {
        story.closing_questions.iter().map(String::as_str).collect()
    };
    let surprises_sprung: Vec<&str> = story
        .surprises
        .iter()
        .filter(|surprise| story.steering.is_surprise_sprung(&surprise.id))
        .map(|surprise| surprise.truth_shift.as_str())
        .collect();
    json!({
        "danger": scene.danger,
        "danger_struck": story.struck.contains(&scene.id),
        "people": story
            .characters
            .iter()
            .filter(|character| !character.is_player())
            .map(|character| {
                json!({
                    "who": character.role, "part": character.part,
                    "here": here.contains(&character.id)
                })
            })
            .collect::<Vec<Value>>(),
        // The question the story opened with, its genre, closing questions, and proof status.
        "closing": {
            "genre": story.genre.key(),
            "question": story.hook,
            "questions": closing_questions,
            "surprises_sprung": surprises_sprung,
            "proof": {
                "pieces": story.evidence.len(),
                "found": count(&|id| findings.is_seen(id)),
                "worked_out": count(&|id| findings.is_worked_out(id)),
                "complete": proof_complete(story),
            },
        },
        "storyteller_only": {
            "truth": story.truth, "turns_on": turns_on,
            "behind_it": {"who": office_of(&story.culprit), "why": story.motive}
        },
    })
}

/// Whether play holds the whole proof of the story's truth: every piece of its evidence worked
/// out. Then who did it is established, and the epilogue tells it (a story with no evidence
/// proves nothing this way).
pub(in crate::persona) fn proof_complete(story: &Story) -> bool {
    !story.evidence.is_empty()
        && story
            .evidence
            .iter()
            .all(|piece| story.findings.is_worked_out(&piece.id))
}

/// The facts of a look or an act: the active place (its name, the things in sight with their
/// looks, who is there by what they do, never by name), what the picture shows, the deed, and
/// what the hero carries (`carries`, [`carried`]).
pub(in crate::persona) fn world_facts(
    request: &NarrateRequest,
    scene: &IntentScene,
    people: &[Value],
    carries: &Value,
) -> Value {
    json!({
        "moment": request.moment.key(),
        "world": {
            "place": scene.place,
            "in_sight": scene.things.iter().map(|thing| {
                json!({"name": thing.name, "look": thing.look})
            }).collect::<Vec<Value>>(),
            "people": people,
            "picture": request.told.scene,
            "seen": request.told.seen,
            "deed": request.told.deed,
            "outcome": request.told.outcome,
            "ways": request.told.ways,
            "reads": request.told.reads,
            "hero_look": request.told.hero_look,
            "looks_into": request.told.looks_into,
            "impossible": request.told.impossible,
            "stays": request.told.stays,
            "stance": request.told.stance,
            "unanswered": request.told.unanswered,
            "arrival": request.told.arrival,
            "carries": carries,
            // Only an act changes anything: a look or an answer tells what is, and nothing
            // happens in it.
            "nothing_happens": request.moment != Moment::Act,
        },
        "known": {"said_here": request.recent},
    })
}

/// What the hero carries as the narrator is told it, read only: each thing and how many, and the
/// coins (each kind and how many, and their worth in copper). Null when the hero has no
/// inventory.
pub(super) fn carried(bag: Option<&crate::world::inventory::BagView>) -> Value {
    let Some(bag) = bag else {
        return Value::Null;
    };
    json!({
        "things": bag.lines.iter().map(|line| json!({"name": line.name, "count": line.count}))
            .collect::<Vec<Value>>(),
        "coins": bag.coins.iter().map(|coin| json!({"name": coin.name, "count": coin.count}))
            .collect::<Vec<Value>>(),
        "coins_worth_cp": bag.coins_cp,
        // What it all weighs and what the hero can carry (Strength x 15 lb), in pounds.
        "weight_lb": pounds(bag.weight.milli_pounds()),
        "capacity_lb": bag.capacity.map(|capacity| pounds(capacity.milli_pounds())),
    })
}

/// `milli_pounds` in pounds, to the hundredth.
pub(in crate::persona) fn pounds(milli_pounds: u64) -> f64 {
    (milli_pounds / 10) as f64 / 100.0
}

/// At an approach, the way the party is on from `request.place` and the stage it is at (the
/// `at`th, from 0), as the story's phase keeps it.
pub(super) fn approach_stage<'a>(
    story: &'a Story,
    request: &NarrateRequest,
) -> Option<(&'a StoryWay, usize, &'a WayStage)> {
    if request.moment != Moment::Approach {
        return None;
    }
    current_stage(&story.ways, story.phase.as_ref()).filter(|(way, _, _)| way.from == request.place)
}

/// What the party knows of `story` (found, by the story's findings, and said) and what is hidden
/// from it, at `place`, or at an approach on the stage of the way it is at: nothing is on show
/// there, the narrator's earlier lines are those of this way, and the danger ahead is hidden.
pub(in crate::persona) fn known_and_hidden(
    story: &Story,
    request: &NarrateRequest,
) -> (Value, Value) {
    let on_the_way = approach_stage(story, request);
    let told_at: Vec<&str> = on_the_way.map_or_else(
        || vec![request.place.as_str()],
        |(way, _, _)| way.stages.iter().map(|stage| stage.id.as_str()).collect(),
    );
    let danger_at = on_the_way.map_or(request.place.as_str(), |(way, _, _)| way.to.as_str());
    let findings = &story.findings;
    let name_of = |id: &str| -> Option<&str> {
        story
            .items
            .iter()
            .find(|item| item.evidence.as_deref() == Some(id))
            .map(|item| item.name.as_str())
            .or_else(|| {
                story
                    .evidence
                    .iter()
                    .find(|piece| piece.id == id)
                    .map(|piece| piece.what.as_str())
            })
    };
    let found_piece = |piece: &StoryEvidence| {
        let worked = findings.is_worked_out(&piece.id);
        json!({
            "name": name_of(&piece.id), "what_a_look_showed": piece.up_close,
            "what_it_means": worked.then_some(&piece.flaw)
        })
    };
    let found: Vec<Value> = story
        .evidence
        .iter()
        .filter(|piece| findings.is_seen(&piece.id))
        .map(found_piece)
        .collect();
    // What this very move found, which the line is about (live run 6: the purse was seen and
    // then worked out, and both lines told the clapper found two moves before).
    let just_now: Option<Vec<Value>> = (!request.clues.is_empty()).then(|| {
        story
            .evidence
            .iter()
            .filter(|piece| request.clues.contains(&piece.id) && findings.is_seen(&piece.id))
            .map(found_piece)
            .collect()
    });
    let unseen: Vec<&StoryEvidence> = if on_the_way.is_none() {
        let on_show: Vec<&str> = story
            .beats
            .iter()
            .filter(|beat| beat.scene == request.place)
            .flat_map(|beat| beat.exhibits.iter().map(String::as_str))
            .collect();
        story
            .evidence
            .iter()
            .filter(|piece| on_show.contains(&piece.id.as_str()) && !findings.is_seen(&piece.id))
            .collect()
    } else {
        Vec::new()
    };
    // The hook is told once: a story started from the seats opens with it read aloud (the Start
    // narration), and any other tells it at its first place. An arrival anywhere else, and at a
    // seated story's first place, sets the scene of that place only (live run 4: every arrival
    // said the hook again, the first nearly word for word).
    let first_place = story
        .scenes
        .first()
        .is_some_and(|scene| scene.id == request.place);
    let hook_told = request.moment == Moment::Arrival && (story.seated() || !first_place);
    // Once the danger has struck at the place it is in the open: the party has met it.
    let danger_struck = story
        .scenes
        .iter()
        .find(|scene| scene.id == danger_at && story.struck.contains(&scene.id))
        .filter(|_| on_the_way.is_none())
        .map(|scene| &scene.danger);
    let foreshadow_here: Vec<&str> = if on_the_way.is_none() {
        df_narrative::foreshadow_surprises_at(&story.surprises, &story.steering, &request.place)
            .into_iter()
            .map(|surprise| surprise.foreshadowing.as_str())
            .collect()
    } else {
        Vec::new()
    };
    let known = json!({
        "found": found,
        "just_now": just_now,
        "said_here": request.recent,
        "you_told": story
            .narration
            .iter()
            .filter(|said| told_at.contains(&said.place.as_str()))
            .map(|said| &said.line)
            .collect::<Vec<_>>(),
        "hook": story.hook,
        "hook_told": hook_told,
        "danger_struck": danger_struck,
        "foreshadow_here": foreshadow_here,
        "world_experience": prompt_cue_json(story),
        "on_the_way": on_the_way.map(|(_, _, stage)| {
            let stage_encounters: Vec<Value> = df_narrative::pending_encounters_at(
                &story.encounters,
                &story.steering,
                &stage.id,
            )
            .into_iter()
            .map(|enc| json!({"kind": enc.kind.key(), "setup": enc.setup, "stakes": enc.stakes}))
            .collect();
            let mut value = json!({
                "sight": stage.sight,
                "worth_a_look": stage.worth_a_look,
            });
            if !stage_encounters.is_empty() {
                value["encounters"] = json!(stage_encounters);
            }
            value
        })
    });
    let unrevealed_surprises: Vec<&str> = story
        .surprises
        .iter()
        .filter(|surprise| !story.steering.is_surprise_sprung(&surprise.id))
        .map(|surprise| surprise.truth_shift.as_str())
        .collect();
    let hidden = json!({
        "truth": story.truth,
        "behind_it": {"who": story.culprit, "why": story.motive},
        "planted_by": story
            .evidence
            .iter()
            .map(|piece| json!({"what": piece.what, "planted_by": piece.planted_by}))
            .collect::<Vec<_>>(),
        "secrets": story
            .characters
            .iter()
            .flat_map(|character| character.secrets.iter().map(|secret| &secret.text))
            .collect::<Vec<_>>(),
        "unrevealed_surprises": unrevealed_surprises,
        "danger": story
            .scenes
            .iter()
            .find(|scene| scene.id == danger_at)
            .map(|scene| &scene.danger),
        "not_yet_looked_at": unseen
            .iter()
            .map(|piece| json!({"up_close": piece.up_close, "flaw": piece.flaw}))
            .collect::<Vec<_>>(),
        "not_yet_worked_out": story
            .evidence
            .iter()
            .filter(|piece| findings.is_seen(&piece.id) && !findings.is_worked_out(&piece.id))
            .map(|piece| &piece.flaw)
            .collect::<Vec<_>>(),
        "links_not_worked_out": story
            .evidence
            .iter()
            .filter(|piece| !piece.needs.is_empty() && !findings.is_worked_out(&piece.id))
            .map(|piece| {
                let with: Vec<Option<&str>> = piece.needs.iter().map(|id| name_of(id)).collect();
                json!({"piece": name_of(&piece.id), "worked_out_with": with})
            })
            .collect::<Vec<_>>(),
    });
    let unseen_here: Vec<Option<&str>> = unseen.iter().map(|piece| name_of(&piece.id)).collect();
    let shown = json!({"known": known, "unseen_here": unseen_here});
    (shown, hidden)
}
