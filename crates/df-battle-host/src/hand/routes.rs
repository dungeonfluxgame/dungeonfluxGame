//! The battle hand's routes (`df_battle_hand::wire::path`): the phone page, the view and the
//! claim, release, act and roll requests. Each request is one `BATTLE hand` line with its outcome
//! and time; an act also gives how long the hero waited from its offer.
use std::sync::Arc;
use std::time::Instant;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use df_battle_hand::wire::{ActRequest, HandError, HandReply, HeroRequest, RollRequest};

use crate::arena::HandAnswer;
use crate::hand::HandInput;
use crate::routes::{BattleHost, CachePolicy, send_file_cached};

/// Maximum length of a sanitized `client_request_id` idempotency key.
const MAXIMUM_CLIENT_REQUEST_ID_BYTES: usize = 128;

/// The phone page's file in the package directory.
const PAGE_FILE: &str = "hand.html";

pub async fn page(State(host): State<Arc<BattleHost>>, headers: HeaderMap) -> Response {
    send_file_cached(
        host.package_directory().to_path_buf(),
        host.package_path(PAGE_FILE),
        PAGE_FILE,
        CachePolicy::Revalidate,
        &headers,
    )
    .await
}

/// The hero a view is for.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeroQuery {
    hero: Option<String>,
}

pub async fn view(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    Query(query): Query<HeroQuery>,
    headers: HeaderMap,
) -> Response {
    let auth = match query.hero.as_deref() {
        Some(hero) => host.seats().check(&headers, &level, hero).await,
        None => {
            host.seats()
                .check_telemetry_for_level(&headers, &level)
                .await
        }
    };
    if let Err(error) = auth {
        return rejected(
            &host,
            &level,
            query.hero.as_deref().unwrap_or(""),
            None,
            error,
        );
    }
    let Some(arena) = host.hand_arena(&level).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match arena.hand(query.hero, None).await {
        Ok(mut answer) => {
            answer.view.next_wave = host.next_wave_offer(&level, &answer.view).await;
            host.apply_hand_visuals(&level, &arena, &mut answer.view);
            Json(answer.view).into_response()
        }
        Err(error) => {
            let mut fields = serde_json::Map::new();
            fields.insert("level".to_owned(), serde_json::json!(level));
            fields.insert("request".to_owned(), serde_json::json!("view"));
            fields.insert("error".to_owned(), serde_json::json!(error.to_string()));
            host.log_structured(
                "hand",
                "warn",
                "hand_refused",
                format!("hand view refused on {level}"),
                fields,
            );
            (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

fn sanitize_client_request_id(raw: Option<&str>) -> Option<&str> {
    let trimmed = raw?.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAXIMUM_CLIENT_REQUEST_ID_BYTES
        || !trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':' | b'.'))
    {
        return None;
    }
    Some(trimmed)
}

pub async fn claim(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
    Json(request): Json<HeroRequest>,
) -> Response {
    answer(
        &host,
        &headers,
        &level,
        request.hero,
        HandInput::Claim,
        request.client_request_id.as_deref(),
    )
    .await
}

pub async fn release(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
    Json(request): Json<HeroRequest>,
) -> Response {
    answer(
        &host,
        &headers,
        &level,
        request.hero,
        HandInput::Release,
        request.client_request_id.as_deref(),
    )
    .await
}

pub async fn act(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
    Json(request): Json<ActRequest>,
) -> Response {
    let input = HandInput::Act(request.option);
    answer(
        &host,
        &headers,
        &level,
        request.hero,
        input,
        request.client_request_id.as_deref(),
    )
    .await
}

pub async fn roll(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
    Json(request): Json<RollRequest>,
) -> Response {
    let input = HandInput::Roll(request.stamp);
    answer(
        &host,
        &headers,
        &level,
        request.hero,
        input,
        request.client_request_id.as_deref(),
    )
    .await
}

/// What a request names besides its hero, for its log line.
fn named_option(input: HandInput) -> String {
    match input {
        HandInput::Act(option) => option.to_string(),
        HandInput::Roll(stamp) => format!("roll:{stamp}"),
        HandInput::Claim | HandInput::Release => "none".to_owned(),
    }
}

/// Plays `input` for `hero`, when the host's seats let the phone play it, and answers with the
/// battle after it, or why it was turned down. Replayed `client_request_id` keys return the exact
/// cached [`HandReply`] without re-executing the turn.
async fn answer(
    host: &BattleHost,
    headers: &HeaderMap,
    level: &str,
    hero: String,
    input: HandInput,
    client_request_id: Option<&str>,
) -> Response {
    let started = Instant::now();
    if let Err(error) = host.seats().check(headers, level, &hero).await {
        return rejected(host, level, &hero, Some(input), error);
    }
    let Some(arena) = host.hand_arena(level).await else {
        return rejected(host, level, &hero, Some(input), HandError::BattleFailed);
    };
    let request_id = sanitize_client_request_id(client_request_id);
    let arena_id = arena.id();
    if let Some(req_id) = request_id
        && let Some(cached) = host.hand_idempotent_lookup(level, arena_id, &hero, req_id)
    {
        let mut fields = serde_json::Map::new();
        fields.insert("level".to_owned(), serde_json::json!(level));
        fields.insert("hero".to_owned(), serde_json::json!(hero));
        fields.insert("request".to_owned(), serde_json::json!(input.key()));
        host.log_structured(
            "hand",
            "info",
            "hand_idempotent_replay",
            format!(
                "hand {} replayed cached reply on {level} hero={hero}",
                input.key()
            ),
            fields,
        );
        return match cached {
            reply @ HandReply::Done { .. } => Json(reply).into_response(),
            HandReply::Rejected { error, message } => {
                (status(error), Json(HandReply::Rejected { error, message })).into_response()
            }
        };
    }
    let waited_ms = match input {
        HandInput::Act(option) => arena
            .hand_waited_ms(&hero, option.stamp)
            .map_or_else(|| "unknown".to_owned(), |ms| ms.to_string()),
        HandInput::Claim | HandInput::Release | HandInput::Roll(_) => "none".to_owned(),
    };
    let option = named_option(input);
    match arena.hand(Some(hero.clone()), Some(input)).await {
        Ok(HandAnswer {
            outcome: Ok(()),
            mut view,
        }) => {
            host.apply_hand_visuals(level, &arena, &mut view);
            let elapsed_ms = started.elapsed().as_millis();
            let event = format!("hand_{}", input.key());
            let mut fields = serde_json::Map::new();
            fields.insert("level".to_owned(), serde_json::json!(level));
            fields.insert("hero".to_owned(), serde_json::json!(hero));
            fields.insert("option".to_owned(), serde_json::json!(option));
            fields.insert("waited_ms".to_owned(), serde_json::json!(waited_ms));
            fields.insert("ms".to_owned(), serde_json::json!(elapsed_ms));
            host.log_structured(
                "hand",
                "info",
                &event,
                format!("hand {} on {level} hero={hero}", input.key()),
                fields,
            );
            let reply = HandReply::Done {
                view: Box::new(view),
            };
            if let Some(req_id) = request_id {
                host.hand_idempotent_store(level, arena_id, &hero, req_id, reply.clone());
            }
            Json(reply).into_response()
        }
        Ok(HandAnswer {
            outcome: Err(error),
            ..
        }) => {
            if let Some(req_id) = request_id
                && error != HandError::BattleFailed
            {
                let reply = HandReply::Rejected {
                    error,
                    message: error.words().to_owned(),
                };
                host.hand_idempotent_store(level, arena_id, &hero, req_id, reply);
            }
            rejected(host, level, &hero, Some(input), error)
        }
        Err(error) => {
            let mut fields = serde_json::Map::new();
            fields.insert("level".to_owned(), serde_json::json!(level));
            fields.insert("hero".to_owned(), serde_json::json!(hero));
            fields.insert("request".to_owned(), serde_json::json!(input.key()));
            fields.insert("error".to_owned(), serde_json::json!("battle_failed"));
            fields.insert("cause".to_owned(), serde_json::json!(error.to_string()));
            host.log_structured(
                "hand",
                "warn",
                "hand_refused",
                format!("hand {} failed on {level} hero={hero}", input.key()),
                fields,
            );
            reply_rejected(HandError::BattleFailed)
        }
    }
}

/// Logs and answers a turned-down request: `input` is `None` for a view.
fn rejected(
    host: &BattleHost,
    level: &str,
    hero: &str,
    input: Option<HandInput>,
    error: HandError,
) -> Response {
    let option = input.map_or_else(|| "none".to_owned(), named_option);
    let request = input.map_or("view", HandInput::key);
    let mut fields = serde_json::Map::new();
    fields.insert("level".to_owned(), serde_json::json!(level));
    fields.insert("hero".to_owned(), serde_json::json!(hero));
    fields.insert("request".to_owned(), serde_json::json!(request));
    fields.insert("option".to_owned(), serde_json::json!(option));
    fields.insert("error".to_owned(), serde_json::json!(error.key()));
    host.log_structured(
        "hand",
        "warn",
        "hand_refused",
        format!(
            "hand {request} refused on {level} hero={hero} error={}",
            error.key()
        ),
        fields,
    );
    reply_rejected(error)
}

/// The HTTP status of a turned-down request.
fn status(error: HandError) -> StatusCode {
    match error {
        HandError::UnknownHero => StatusCode::NOT_FOUND,
        HandError::NotClaimed
        | HandError::NotWaiting
        | HandError::Stale
        | HandError::UnknownOption
        | HandError::Changed
        | HandError::RulesRefused
        | HandError::Reviewing
        | HandError::Opening
        | HandError::RollFirst
        | HandError::NothingToRoll
        | HandError::BattleOver => StatusCode::CONFLICT,
        HandError::BattleFailed => StatusCode::INTERNAL_SERVER_ERROR,
        HandError::NotYourHero => StatusCode::FORBIDDEN,
    }
}

fn reply_rejected(error: HandError) -> Response {
    (
        status(error),
        Json(HandReply::Rejected {
            error,
            message: error.words().to_owned(),
        }),
    )
        .into_response()
}
