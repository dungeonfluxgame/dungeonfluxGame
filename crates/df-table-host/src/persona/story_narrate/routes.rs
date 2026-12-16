//! HTTP handler, retry loop, hidden-leak judge, narration persistence, and dev CLI client.

use std::sync::Arc;
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::State;
use axum::response::Response;
use serde_json::{Value, json};

use super::authority::{AuthorityContext, authority_violated, validate_stand_verdict};
use super::facts::{
    approach_stage, carried, closing_facts, known_and_hidden, proof_complete, world_facts,
};
use super::prompts::{
    ALWAYS_NARRATED, AUTHORITY_REFUSAL, DANGER_INSTRUCTION, ENCOUNTER_INSTRUCTION,
    EPILOGUE_INSTRUCTION, HIDDEN_INSTRUCTION, HIDDEN_REFUSAL, NAMES_REFUSAL, STAND_INSTRUCTION,
    STORY_INSTRUCTION, SURPRISE_INSTRUCTION, WORLD_INSTRUCTION, spoken_schema,
};
use super::types::{Moment, NarrateReply, NarrateRequest, Narration, read_narration, read_told};
use crate::blocking::{run_blocking, run_owned};
use crate::dev::DevError;
use crate::dev_client::{post_json, reply_value};
use crate::dev_http::{parse_body, reply};
use crate::persona::judge_route::judge_route;
use crate::persona::story::{
    Question, StoryError, StoryNarration, StoryRouteError, StoryRoutes, ask_once, flag_of,
    malformed, names_in, read_story, refused, story_path, write_story,
};
use crate::persona::story_next::judge;
use crate::text::TextRoute;

/// The address of the route: POST a [`NarrateRequest`].
pub(in crate::persona) const PERSONA_STORY_NARRATE: &str = "/dev/persona/story/narrate";

/// Why a narrator's line was asked again: the key of the audit line. The narrator is told a fixed
/// reason for each, never what the hidden judge read in the line, so no hidden fact reaches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Retry {
    /// The line called someone by name.
    Names,
    /// The line told or hinted at what the party has not found.
    Hidden,
    /// The line breached server rules authority (uncommitted kill/spell/item/teleport or ignored
    /// failure/impossibility).
    Authority,
    /// The answer could not be read.
    Unreadable,
}

impl Retry {
    fn key(self) -> &'static str {
        match self {
            Self::Names => "names",
            Self::Hidden => "hidden",
            Self::Authority => "authority",
            Self::Unreadable => "unreadable",
        }
    }
}

/// Whether `line` tells or hints at `hidden` beyond `known`, as the hidden judge reads it: a yes
/// and no more, since what it would reveal must reach neither the narrator nor the log. A line
/// the judge gave no reading of counts as telling: it is not said, and the narrator is asked for
/// another ([`NARRATE_ATTEMPTS`]).
async fn reveals(
    route: &TextRoute,
    line: &str,
    (known, hidden): (&Value, &Value),
) -> Result<bool, StoryRouteError> {
    let question = Question {
        operation: "story_narrate_hidden",
        instruction: HIDDEN_INSTRUCTION,
        schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["reveals"],
            "properties": {"reveals": {"type": "boolean"}}
        }),
    };
    let facts = json!({"line": line, "known": known, "hidden": hidden});
    let reveals = judge(route, &question, facts, |answer: &Value| {
        flag_of(answer, "reveals")
    })
    .await?;
    Ok(reveals.unwrap_or(true))
}

/// How many times a narrator is asked for one word before the route gives up, like the other
/// judges' attempts.
const NARRATE_ATTEMPTS: usize = 4;

/// One narrator question as it is asked: the routes it records on, the place, the text route and
/// the question.
struct Asked<'a> {
    routes: &'a StoryRoutes,
    place: &'a str,
    route: &'a TextRoute,
    question: &'a Question,
}

/// Asks `asked` until its word stands, at most [`NARRATE_ATTEMPTS`] times: each answer is read
/// (`read`: none when the narrator keeps silent), and a line naming one of `names`, or telling
/// what `hidden` holds beyond what is known, is asked again with every reason so far
/// (`previous_refusal`). One `PERSONA story_narrate_retried place= why=` line per retry; the last
/// refusal is the error when no word stood.
async fn ask_narrator(
    asked: &Asked<'_>,
    mut facts: Value,
    read: fn(&Value) -> Result<Option<String>, StoryError>,
    (names, hidden, authority): (
        &[String],
        Option<(&Value, &Value)>,
        Option<&AuthorityContext>,
    ),
) -> Result<Option<String>, StoryRouteError> {
    let mut refusals: Vec<String> = Vec::new();
    for attempt in 1..=NARRATE_ATTEMPTS {
        let (retry, refused) =
            match ask_once(asked.route, asked.question, facts.clone(), read).await? {
                Ok(None) => return Ok(None),
                Ok(Some(line)) => {
                    let named = names_in(asked.route, std::slice::from_ref(&line), names).await?;
                    if !named.is_empty() {
                        (Retry::Names, NAMES_REFUSAL.to_owned())
                    } else if let Some(hidden) = hidden
                        && reveals(asked.route, &line, hidden).await?
                    {
                        (Retry::Hidden, HIDDEN_REFUSAL.to_owned())
                    } else if let Some(authority) = authority
                        && authority_violated(asked.route, &line, authority)
                            .await?
                            .violated
                    {
                        (Retry::Authority, AUTHORITY_REFUSAL.to_owned())
                    } else {
                        return Ok(Some(line));
                    }
                }
                Err(cause) => (Retry::Unreadable, cause.to_string()),
            };
        asked.routes.app.record_line(format!(
            "PERSONA story_narrate_retried place={} why={} attempt={attempt}",
            asked.place,
            retry.key()
        ));
        if !refusals.contains(&refused) {
            refusals.push(refused);
        }
        facts["previous_refusal"] = json!(refusals.join("; "));
    }
    Err(StoryRouteError::AnswerRefused {
        replayed: false,
        cause: malformed(refusals.join("; ")),
    })
}

/// The narrator's word at a look or an act, told from the world as it stands (no story is
/// needed); never silent, never naming anyone the hero or the place has.
async fn narrate_world(
    routes: &StoryRoutes,
    request: &NarrateRequest,
) -> Result<Narration, StoryRouteError> {
    let (Some(hero), Some(_)) = (request.told.hero.as_deref(), request.told.deed.as_deref()) else {
        return Err(StoryRouteError::BadRequest {
            cause: malformed("a look or an act needs hero= and deed="),
        });
    };
    let started = Instant::now();
    let route = judge_route(&routes.text, request.model.as_deref())?;
    let scene = crate::persona::intent::scene_of(&routes.app, hero).await;
    // Who is there as the hero knows them (`people_of`, never the hero): a name the hero has
    // learned is theirs to use, and only the names they have not stay unsaid.
    let ids: Vec<String> = scene
        .people
        .iter()
        .map(|person| person.id.clone())
        .collect();
    let summaries = crate::persona::summaries_of(&routes.app, ids).await;
    let mut people: Vec<Value> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for person in &scene.people {
        let Some(summary) = summaries.iter().find(|summary| summary.id == person.id) else {
            continue;
        };
        if person.name == summary.display_name {
            people.push(json!({"who": summary.job, "name": person.name, "sells": person.sells}));
        } else {
            people.push(json!({"who": summary.job, "sells": person.sells}));
            names.push(summary.display_name.clone());
        }
    }
    let question = Question {
        operation: "story_narrate",
        instruction: WORLD_INSTRUCTION,
        schema: spoken_schema(),
    };
    // The hero's own bag, read only: an answer about what they carry or their purse is the
    // game's, never a guess.
    let bag = match request.moment {
        Moment::Act | Moment::Answer => crate::world::inventory::bag_view(&routes.app, hero)
            .await
            .ok(),
        _ => None,
    };
    let mut facts = world_facts(request, &scene, &people, &carried(bag.as_ref()));
    if request.told.arrival {
        let path = story_path(&routes.app);
        if let Ok(story) = read_story(&path) {
            facts["story_hints"] = json!({
                "title": story.title,
                "hook": story.hook,
                "places": story.scenes.iter().map(|s| json!({
                    "place": s.place,
                    "dressing": s.dressing,
                })).collect::<Vec<Value>>(),
            });
        }
    }
    let asked = Asked {
        routes,
        place: &request.place,
        route: &route,
        question: &question,
    };
    let authority = AuthorityContext::from_request(request);
    let line = ask_narrator(&asked, facts, read_told, (&names, None, Some(&authority)))
        .await?
        .ok_or_else(|| StoryRouteError::BadRequest {
            cause: malformed(ALWAYS_NARRATED),
        })?;
    routes.app.record_line(format!(
        "PERSONA story_narrate place={} moment={} speak=true storyless=true duration_ms={}",
        request.place,
        request.moment.key(),
        started.elapsed().as_millis()
    ));
    Ok(Narration { line: Some(line) })
}

/// Asks the narrator for its word at `request`'s moment, until one stands.
async fn narrate(
    routes: &StoryRoutes,
    request: &NarrateRequest,
) -> Result<Narration, StoryRouteError> {
    if request.moment.of_the_world() {
        return narrate_world(routes, request).await;
    }
    let bad = |cause| StoryRouteError::BadRequest { cause };
    let path = story_path(&routes.app);
    let story = run_blocking(
        move || read_story(&path).map_err(bad),
        StoryRouteError::Stopped,
    )
    .await?;
    let Some(scene) = story.scenes.iter().find(|scene| scene.id == request.place) else {
        return Err(bad(malformed(format!(
            "'{}' is not one of the story's places",
            request.place
        ))));
    };
    let on_the_way = approach_stage(&story, request);
    if request.moment == Moment::Approach && on_the_way.is_none() {
        return Err(bad(malformed(format!(
            "the party is not on the way from '{}'",
            request.place
        ))));
    }
    // TODO(DEV-12): a route test of a danger, a stand and an epilogue with scripted answers: the
    // instruction and facts sent, the hidden judge asked with done_now (and, with the whole
    // proof worked out, with worked_out_truth), the line kept, and the screen cleared with the
    // turn cue and the party's cards (`PERSONA story_closed`) at an epilogue.
    let always_told = request.moment.always_told();
    if request.moment == Moment::Stand {
        validate_stand_verdict(&request.told).map_err(bad)?;
    }
    if let Some(id) = request.clues.iter().find(|id| !story.findings.is_seen(id)) {
        return Err(bad(malformed(format!(
            "'{id}' is not a piece of evidence the party has found"
        ))));
    }
    // The story is over: its mark, the clue board and the turn cue come down, whatever becomes
    // of the closing word.
    if request.moment == Moment::Epilogue {
        crate::persona::story_mark::close_story_screen(&routes.app, &request.place).await;
    }
    let started = Instant::now();
    let route = judge_route(&routes.text, request.model.as_deref())?;
    let (mut shown, hidden) = known_and_hidden(&story, request);
    let question = Question {
        operation: "story_narrate",
        instruction: match request.moment {
            Moment::Danger => DANGER_INSTRUCTION,
            Moment::Encounter => ENCOUNTER_INSTRUCTION,
            Moment::Surprise => SURPRISE_INSTRUCTION,
            Moment::Stand => STAND_INSTRUCTION,
            Moment::Epilogue => EPILOGUE_INSTRUCTION,
            _ => STORY_INSTRUCTION,
        },
        schema: if always_told {
            spoken_schema()
        } else {
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["speak", "line"],
                "properties": {"speak": {"type": "boolean"}, "line": {"type": ["string", "null"]}}
            })
        },
    };
    let mut known = shown
        .as_object_mut()
        .and_then(|map| map.remove("known"))
        .unwrap_or(Value::Null);
    let unseen_here = shown
        .as_object_mut()
        .and_then(|map| map.remove("unseen_here"))
        .unwrap_or(Value::Null);
    let mut facts = json!({
        "moment": request.moment.key(),
        "place": {"place": scene.place, "in_sight": scene.dressing},
        "known": known.clone(),
        "unseen_here": unseen_here,
    });
    // What the hidden judge weighs the line against: at a stand the danger is in the open and
    // the deed just done against it is known, whatever the pace judge has kept of the strike.
    if always_told {
        // Who is at the place the story ends at: the shown picture's people and whoever is with
        // the party beyond it, so a judge who is there rules in the closing.
        let mut here = crate::persona::story_present::beyond_the_picture(&story);
        if let Ok(shown) = crate::shown_scene::shown_cast(&routes.app).await {
            here.extend(shown.layout.names().into_iter().map(str::to_owned));
        }
        let closing = closing_facts(&story, scene, request, &here);
        // The danger coming upon the party is in the open as it is told.
        if matches!(request.moment, Moment::Danger | Moment::Stand) {
            known["danger_struck"] = closing["danger"].clone();
        }
        if request.moment == Moment::Encounter {
            known["encounter_now"] = closing["encounter"].clone();
        }
        if request.moment == Moment::Surprise {
            known["surprise_now"] = closing["surprise"].clone();
        }
        if request.moment == Moment::Stand {
            known["done_now"] = closing["stand"].clone();
        }
        // With the whole proof worked out the truth is the party's own: the hidden judge weighs
        // the closing against it as known, so telling who did it is no leak.
        if request.moment == Moment::Epilogue && proof_complete(&story) {
            known["worked_out_truth"] = closing["storyteller_only"].clone();
        }
        if let (Value::Object(closing), Some(fields)) = (closing, facts.as_object_mut()) {
            fields.extend(closing);
        }
    }
    // At an approach the narrator speaks of the stretch of the way, not of the place left.
    if let (Some((way, at, stage)), Some(fields)) = (on_the_way, facts.as_object_mut()) {
        let place_of = |id: &str| {
            story
                .scenes
                .iter()
                .find(|scene| scene.id == id)
                .map(|scene| scene.place.as_str())
        };
        fields.remove("place");
        fields.insert(
            "way".to_owned(),
            json!({
                "from": place_of(&way.from), "toward": place_of(&way.to), "stage": at + 1,
                "stages": way.stages.len(), "sight": stage.sight,
                "worth_a_look": stage.worth_a_look
            }),
        );
    }
    let names: Vec<String> = story
        .characters
        .iter()
        .map(|character| character.name.clone())
        .collect();
    let asked = Asked {
        routes,
        place: &request.place,
        route: &route,
        question: &question,
    };
    let read = if always_told {
        read_told
    } else {
        read_narration
    };
    let authority = AuthorityContext::from_request(request);
    let line = ask_narrator(
        &asked,
        facts,
        read,
        (&names, Some((&known, &hidden)), Some(&authority)),
    )
    .await?;
    if let Some(line) = &line {
        let _writing = routes.story_write.lock().await;
        let location =
            on_the_way.map_or_else(|| request.place.clone(), |(_, _, stage)| stage.id.clone());
        let moment = request.moment;
        let wx_toggles =
            crate::persona::world_experience::WorldExperienceToggles::from_state(&routes.app);
        let (path, said) = (
            story_path(&routes.app),
            StoryNarration {
                // A line on the way is kept under its stage, so the next place's lines stay its
                // own.
                place: location.clone(),
                line: line.clone(),
            },
        );
        run_blocking(
            move || {
                let mut story = read_story(&path).map_err(bad)?;
                story.narration.push(said);
                match moment {
                    Moment::Arrival => {
                        let ids: Vec<String> = df_narrative::foreshadow_surprises_at(
                            &story.surprises,
                            &story.steering,
                            &location,
                        )
                        .into_iter()
                        .map(|surprise| surprise.id.clone())
                        .collect();
                        for id in ids {
                            story.steering.mark_surprise_foreshadowed(&id);
                        }
                    }
                    Moment::Encounter => {
                        let next_id = df_narrative::pending_encounters_at(
                            &story.encounters,
                            &story.steering,
                            &location,
                        )
                        .into_iter()
                        .next()
                        .map(|enc| enc.id.clone());
                        if let Some(id) = next_id {
                            story.steering.mark_encounter_triggered(&id);
                            story.steering.bump_tension(15);
                        }
                    }
                    Moment::Surprise => {
                        let next_id = df_narrative::ready_surprises_at(
                            &story.surprises,
                            &story.steering,
                            &location,
                        )
                        .into_iter()
                        .next()
                        .map(|surprise| surprise.id.clone());
                        if let Some(id) = next_id {
                            story.steering.mark_surprise_sprung(&id);
                            story.steering.bump_tension(25);
                        }
                    }
                    _ => {}
                }
                let _ = crate::persona::world_experience::advance_world_experience_with_toggles(
                    &mut story,
                    crate::persona::world_experience::BEAT_DURATION_TICKS,
                    wx_toggles,
                );
                write_story(&path, &story).map_err(bad)
            },
            StoryRouteError::Stopped,
        )
        .await?;
    }
    let duration_ms = started.elapsed().as_millis();
    routes.app.record_line(format!(
        "PERSONA story_narrate place={} moment={} speak={} duration_ms={duration_ms}",
        request.place,
        request.moment.key(),
        line.is_some(),
    ));
    routes.app.emit_structured_log(
        "info",
        "NARRATION",
        "story_turn",
        std::collections::BTreeMap::from([
            ("place".to_owned(), request.place.clone()),
            ("moment".to_owned(), request.moment.key().to_owned()),
            ("speak".to_owned(), line.is_some().to_string()),
            ("duration_ms".to_owned(), duration_ms.to_string()),
        ]),
    );
    Ok(Narration { line })
}

pub(in crate::persona) async fn post_narrate(
    State(routes): State<Arc<StoryRoutes>>,
    bytes: Bytes,
) -> Response {
    let result = match parse_body::<NarrateRequest>(&bytes) {
        Ok(request) => {
            let owned = Arc::clone(&routes);
            run_owned(
                async move { narrate(&owned, &request).await },
                StoryRouteError::Stopped,
            )
            .await
        }
        Err(error) => Err(StoryRouteError::InvalidBody(error)),
    };
    refused(&routes.app, &result);
    reply(result)
}

/// `persona story narrate <place> <moment>`: the narrator's line, or nothing when it keeps silent.
pub(in crate::persona) async fn story_narration(
    port: u16,
    request: NarrateRequest,
) -> Result<String, DevError> {
    let reply: NarrateReply = post_json(port, PERSONA_STORY_NARRATE, &request).await?;
    Ok(reply_value(reply)?.line.unwrap_or_default())
}
