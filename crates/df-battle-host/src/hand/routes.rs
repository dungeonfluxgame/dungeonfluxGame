//! The battle hand's routes (`df_battle_hand::wire::path`): the phone page, the view and the
//! claim, release, act and roll requests. Each request is one `BATTLE hand` line with its outcome
//! and time; an act also gives how long the hero waited from its offer.
use std::sync::Arc;
use std::time::Instant;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use df_battle_hand::wire::{ActRequest, HandError, HandReply, HeroRequest, RollRequest};
use serde::Deserialize;

use crate::arena::HandAnswer;
use crate::hand::HandInput;
use crate::routes::{BattleHost, send_file};

/// The phone page's file in the package directory.
const PAGE_FILE: &str = "hand.html";

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

pub async fn page(State(host): State<Arc<BattleHost>>) -> Response {
    send_file(host.package_path(PAGE_FILE), PAGE_FILE, true).await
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
    if let Some(hero) = &query.hero
        && let Err(error) = host.seats().check(&headers, &level, hero).await
    {
        return rejected(&level, hero, None, error);
    }
    let Some(arena) = host.hand_arena(&level).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match arena.hand(query.hero, None).await {
        Ok(answer) => Json(answer.view).into_response(),
        Err(error) => {
            record(format!(
                "BATTLE hand refused level={level} request=view error={:?}",
                error.to_string()
            ));
            (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

pub async fn claim(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
    Json(request): Json<HeroRequest>,
) -> Response {
    answer(&host, &headers, &level, request.hero, HandInput::Claim).await
}

pub async fn release(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
    Json(request): Json<HeroRequest>,
) -> Response {
    answer(&host, &headers, &level, request.hero, HandInput::Release).await
}

pub async fn act(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
    Json(request): Json<ActRequest>,
) -> Response {
    let input = HandInput::Act(request.option);
    answer(&host, &headers, &level, request.hero, input).await
}

pub async fn roll(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
    Json(request): Json<RollRequest>,
) -> Response {
    let input = HandInput::Roll(request.stamp);
    answer(&host, &headers, &level, request.hero, input).await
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
/// battle after it, or why it was turned down.
async fn answer(
    host: &BattleHost,
    headers: &HeaderMap,
    level: &str,
    hero: String,
    input: HandInput,
) -> Response {
    let started = Instant::now();
    if let Err(error) = host.seats().check(headers, level, &hero).await {
        return rejected(level, &hero, Some(input), error);
    }
    let Some(arena) = host.hand_arena(level).await else {
        return rejected(level, &hero, Some(input), HandError::BattleFailed);
    };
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
            view,
        }) => {
            record(format!(
                "BATTLE hand {} level={level} hero={hero} option={option} waited_ms={waited_ms} \
ms={}",
                input.key(),
                started.elapsed().as_millis()
            ));
            Json(HandReply::Done {
                view: Box::new(view),
            })
            .into_response()
        }
        Ok(HandAnswer {
            outcome: Err(error),
            ..
        }) => rejected(level, &hero, Some(input), error),
        Err(error) => {
            record(format!(
                "BATTLE hand refused level={level} hero={hero} request={} error=battle_failed \
cause={:?}",
                input.key(),
                error.to_string()
            ));
            reply_rejected(HandError::BattleFailed)
        }
    }
}

/// Logs and answers a turned-down request: `input` is `None` for a view.
fn rejected(level: &str, hero: &str, input: Option<HandInput>, error: HandError) -> Response {
    let option = input.map_or_else(|| "none".to_owned(), named_option);
    record(format!(
        "BATTLE hand refused level={level} hero={hero} request={} option={option} error={}",
        input.map_or("view", HandInput::key),
        error.key()
    ));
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
