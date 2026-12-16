//! Scene assembly, intent judge invocation, audit logging, and Axum route handlers.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::response::Response;
use serde_json::json;
use tokio::time::Instant;

use super::prompt::{INSTRUCTION, OUTPUT_NAME, intent_schema, scene_facts};
use super::types::{
    DistanceSource, Intent, IntentKind, IntentReply, IntentRequest, IntentScene,
    IntentSceneRequest, ScenePerson, SceneThing,
};
use super::validate::{IntentBounds, intent_of, read_intent};
use crate::blocking::{run_blocking, run_owned};
use crate::dev_http::{parse_body, reply};
use crate::movement::types::{Direction, Distance};
use crate::persona::generate::{load_persona, persona_route};
use crate::persona::line::millis;
use crate::persona::line_judges::{JudgeCall, judge_until_valid};
use crate::persona::request::PersonaError;
use crate::persona::routes::PersonaRoutes;
use crate::state::AppState;
use crate::text::TextRoute;

/// Reads a line into an intent: POST an [`IntentRequest`].
pub(in crate::persona) const PERSONA_INTENT: &str = "/dev/persona/intent";
/// The scene an intent is judged against: POST an [`IntentSceneRequest`].
pub(in crate::persona) const PERSONA_INTENT_SCENE: &str = "/dev/persona/intent/scene";

/// Reads `request`'s line against `scene` (one call, asked again with why); none when no answer
/// stood.
async fn judge_intent(
    app: &AppState,
    route: &TextRoute,
    request: &IntentRequest,
    scene: &IntentScene,
) -> Result<Option<Intent>, PersonaError> {
    let call = JudgeCall {
        judge: "intent",
        retry: format!("verb=intent_judged speaker={}", request.speaker),
        speaker: &request.speaker,
        operation: "intent",
        instruction: INSTRUCTION,
        output: OUTPUT_NAME,
        schema: intent_schema(scene, &request.ways, &request.visited),
        context: scene_facts(scene, request),
        now: json!({
            "line": request.line,
            "recent": request.recent,
            "picked": request.picked,
            "addressee": request.addressee,
        }),
    };
    let bounds = IntentBounds {
        line: &request.line,
        addressee: request.addressee.as_deref(),
        ways: &request.ways,
        distances: &request.distances,
        approaching: request.approaching.as_ref(),
        visited: &request.visited,
    };
    judge_until_valid(app, route, call, read_intent, |answer| {
        intent_of(answer, scene, &bounds)
    })
    .await
}

/// The scene of `speaker` now: the active place and its things, and everyone who may be spoken to
/// there by the name `speaker` knows them by, and whether they sell.
pub(crate) async fn scene_of(app: &Arc<AppState>, speaker: &str) -> IntentScene {
    let reader = Arc::clone(app);
    let owner = speaker.to_owned();
    let (place, items, carried) = run_blocking(
        move || {
            Ok::<_, ()>((
                crate::world::active_place_name(&reader),
                crate::world::place_items(&reader),
                crate::world::inventory_of(&reader, &owner),
            ))
        },
        (),
    )
    .await
    .unwrap_or_default();
    let ids = crate::seat_pages::listener_ids(app).await;
    // What each is (their persona's job) and how the story's author said they look: the judge
    // is told both whether or not the speaker knows their name (live run 6: "Mender, you have my
    // word" was read as said to the ferryman last spoken to).
    let mut jobs: std::collections::BTreeMap<String, String> =
        crate::persona::storage::summaries_of(app, ids.clone())
            .await
            .into_iter()
            .map(|summary| (summary.id, summary.job))
            .collect();
    let mut looks = crate::persona::story::authored_looks(app).await;
    let mut people = Vec::with_capacity(ids.len());
    for person in crate::seat_pages::people_of(app, speaker, ids).await {
        let sells = crate::world::inventory::shop_view(app, &person.id)
            .await
            .is_ok_and(|shop| !shop.lines.is_empty());
        people.push(ScenePerson {
            what: jobs.remove(&person.id).filter(|job| !job.is_empty()),
            look: looks.remove(&person.id),
            id: person.id,
            name: person.name,
            sells,
        });
    }
    IntentScene {
        place,
        things: items
            .into_iter()
            .map(|item| SceneThing {
                id: item.id,
                name: item.name,
                look: item.look,
            })
            .collect(),
        people,
        carries: carried
            .into_iter()
            .filter(|item| item.count > 0)
            .map(|item| SceneThing {
                id: item.id,
                name: item.name,
                look: Some(item.look).filter(|look| !look.is_empty()),
            })
            .collect(),
    }
}

async fn intent(
    routes: &PersonaRoutes,
    request: &IntentRequest,
) -> Result<IntentReply, PersonaError> {
    if request.line.trim().is_empty() {
        return Err(PersonaError::EmptyLine);
    }
    load_persona(&routes.app, &request.speaker).await?;
    let route = persona_route(&routes.text, request.model.as_deref())?;
    let scene = scene_of(&routes.app, &request.speaker).await;
    if let Some(gone) = request
        .addressee
        .as_ref()
        .filter(|id| scene.people.iter().all(|person| &person.id != *id))
    {
        routes.app.record_line(format!(
            "INTENT addressee_gone speaker={} addressee={gone}",
            request.speaker
        ));
        return Ok(IntentReply {
            intent: Intent::empty(IntentKind::Clarify, "the addressee is gone".to_owned()),
            scene,
            gone: Some(gone.clone()),
        });
    }
    let started = Instant::now();
    let judged = judge_intent(&routes.app, &route, request, &scene).await?;
    let ms = millis(started);
    let intent = match judged {
        Some(intent) => {
            record_judged(&routes.app, &request.speaker, &intent, ms);
            intent
        }
        None => {
            routes.app.record_line(format!(
                "INTENT fallback speaker={} kind=clarify ms={ms}",
                request.speaker
            ));
            Intent::fallback()
        }
    };
    Ok(IntentReply {
        intent,
        scene,
        gone: None,
    })
}

/// The `INTENT judged` line of `intent` (ids and keys only, never the line), and one `INTENT then`
/// line per follow-on step.
fn record_judged(app: &AppState, speaker: &str, intent: &Intent, ms: u64) {
    let list = |items: &[String]| {
        if items.is_empty() {
            "-".to_owned()
        } else {
            items.join(",")
        }
    };
    app.record_line(format!(
        "INTENT judged speaker={speaker} kind={} target={} way={} revisit={} direction={} \
         distance={} distance_from={} candidates={} continue={} then={} unused_field={} ms={ms}",
        intent.kind.key(),
        intent.target.as_deref().unwrap_or("-"),
        intent.way.as_deref().unwrap_or("-"),
        intent.revisit.as_deref().unwrap_or("-"),
        intent.direction.map_or("-", Direction::key),
        intent.distance.map_or("-", Distance::key),
        intent.distance_from.map_or("-", DistanceSource::key),
        list(&intent.candidates),
        intent.continues,
        intent.then.len(),
        list(&intent.dropped),
    ));
    for (at, step) in intent.then.iter().enumerate() {
        app.record_line(format!(
            "INTENT then speaker={speaker} step={} kind={} target={} way={} revisit={} \
             direction={} distance={} unused_field={}",
            at + 2,
            step.kind.key(),
            step.target.as_deref().unwrap_or("-"),
            step.way.as_deref().unwrap_or("-"),
            step.revisit.as_deref().unwrap_or("-"),
            step.direction.map_or("-", Direction::key),
            step.distance.map_or("-", Distance::key),
            list(&step.dropped),
        ));
    }
}

fn refused<T>(app: &AppState, result: &Result<T, PersonaError>) {
    if let Err(error) = result {
        app.record_line(format!("PERSONA refused verb=intent error={}", error.key()));
    }
}

pub(in crate::persona) async fn post_intent(
    State(routes): State<Arc<PersonaRoutes>>,
    bytes: Bytes,
) -> Response {
    let result = match parse_body::<IntentRequest>(&bytes) {
        Ok(request) => {
            let owned = Arc::clone(&routes);
            run_owned(
                async move { intent(&owned, &request).await },
                PersonaError::Stopped,
            )
            .await
        }
        Err(error) => Err(PersonaError::InvalidBody(error)),
    };
    refused(&routes.app, &result);
    reply(result)
}

pub(in crate::persona) async fn post_scene(
    State(routes): State<Arc<PersonaRoutes>>,
    bytes: Bytes,
) -> Response {
    let result = match parse_body::<IntentSceneRequest>(&bytes) {
        Ok(request) => Ok(scene_of(&routes.app, &request.speaker).await),
        Err(error) => Err(PersonaError::InvalidBody(error)),
    };
    refused(&routes.app, &result);
    reply(result)
}
