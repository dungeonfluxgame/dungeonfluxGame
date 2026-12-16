//! A seat's own roll (`PLAY_SEAT_ROLL`): the player taps a check of their hero's sheet on the
//! phone's Roll page, and the host runs it as any check. The check judge is asked at the
//! narrator's moment with the tapped test as the intent, so it sets the difficulty from the scene
//! (or finds the test does not fit it); the host's dice roll it against the seat's derived sheet
//! (`creation::sheet_file`) through the rules kit, the dungeon master calls and reads it on the
//! table, and the result line joins the story. The phone names the check, never a number. A seat's
//! roll waits for the table's turn like any check, and the judge is told the tests this hero
//! already rolled at this place, so a check is not rolled again until something changes.
//!
//! The route is on the player listener and the loopback listener alike (merged with the seat's
//! routes), keyed by the seat the request's key holds (`SeatCaller`); the `dev` command line calls
//! it as a seat (`x-df-dev-seat`). It reaches the check runner the persona routes started through
//! the host state (`AppState::check_rolls`).
//!
//! Audit lines: `SEAT rolled seat= check= total= dc= outcome=`, or `SEAT roll_skipped seat=
//! check= reason=` when the judge calls no roll; a refusal is `PERSONA refused verb=seat_roll
//! error=<key>`.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;

use df_playground::fixture::{DieRole, RollView};
use df_playground::path::PLAY_SEAT_ROLL;
use df_playground::seat::wire::{SeatCheck, SeatRoll, SeatRolled};
use df_rules::roll::Skill;

use super::flow::{Pacer, RunClock, hydrate_live_context, run_check, scene_creatures_here};
use super::numbers::{ability_word, skill_word};
use super::request::{
    CheckError, CheckJudgeRequest, CheckKind, CheckReason, CheckRouteError, CheckRunRequest,
    CheckSheet, CheckTest, DcBand, Initiator,
};
use super::routes::CheckRoutes;
use super::sheet::{ability_of, read_sheet, skill_of};
use crate::blocking::run_owned;
use crate::dev_http::{parse_body, reply};
use crate::seat::key::SeatCaller;
use crate::state::AppState;

fn refused(cause: CheckError) -> CheckRouteError {
    CheckRouteError::BadRequest { cause }
}

/// The test `check` names, checked against the rules' closed lists.
fn test_of(check: &SeatCheck) -> Result<CheckTest, CheckRouteError> {
    let unknown = |key: &str| {
        refused(CheckError::UnknownCheck {
            key: key.to_owned(),
        })
    };
    Ok(match check {
        SeatCheck::Ability { ability } => CheckTest {
            kind: CheckKind::AbilityCheck,
            ability: Some(ability_of(ability).map_err(|_| unknown(ability))?),
            skill: None,
        },
        SeatCheck::Skill { skill } => CheckTest {
            kind: CheckKind::AbilityCheck,
            ability: None,
            skill: Some(skill_of(skill).map_err(|_| unknown(skill))?),
        },
        SeatCheck::Save { ability } => CheckTest {
            kind: CheckKind::SavingThrow,
            ability: Some(ability_of(ability).map_err(|_| unknown(ability))?),
            skill: None,
        },
    })
}

/// Whether `test` is a self-contained observation, inspection, or knowledge skill check that a
/// player can sensibly make in the current scene without first stating a separate action in Act.
fn is_self_contained_scene_check(test: &CheckTest) -> bool {
    test.kind == CheckKind::AbilityCheck
        && matches!(
            test.skill,
            Some(
                Skill::Perception
                    | Skill::Investigation
                    | Skill::Insight
                    | Skill::Arcana
                    | Skill::History
                    | Skill::Nature
                    | Skill::Religion
                    | Skill::Medicine
                    | Skill::Survival
            )
        )
}

/// Evaluates the hot-reloadable turn policy's `roll_needs_intent_template` for `phrase`,
/// returning `None` when Lua is unavailable or the template is blank.
fn roll_needs_intent_guidance(app: &AppState, phrase: &str) -> Option<String> {
    app.narrative()
        .lua_runtime()
        .eval_turn_policy(Some(app), &df_roleplay_script::TurnPolicyInput::default())
        .map(|policy| policy.roll_needs_intent_template.trim().to_owned())
        .filter(|template| !template.is_empty())
        .map(|template| template.replace("{check}", phrase))
}

/// Records a `PERSONA refused verb=seat_roll ...` audit line for any refusal on `PLAY_SEAT_ROLL`.
fn record_seat_roll_refused(app: &AppState, seat: Option<u64>, error_key: &str, detail: &str) {
    let seat_label = seat.map_or_else(|| "-".to_owned(), |seat| seat.to_string());
    app.record_line(format!(
        "PERSONA refused verb=seat_roll seat={seat_label} error={error_key} detail={detail:?}"
    ));
}

/// Drops timestamps older than `SEAT_ROLL_RATE_WINDOW` from the front of a rate-limit bucket.
fn prune_expired_hits(hits: &mut VecDeque<Instant>, now: Instant) {
    while let Some(&oldest) = hits.front() {
        if now.saturating_duration_since(oldest) >= SEAT_ROLL_RATE_WINDOW {
            hits.pop_front();
        } else {
            break;
        }
    }
}

/// Plain-English label for `test` used in player-facing refusal guidance.
fn check_phrase(test: &CheckTest) -> String {
    match (test.kind, test.skill, test.ability) {
        (CheckKind::AbilityCheck, Some(skill), _) => format!("{} check", skill_word(skill)),
        (CheckKind::AbilityCheck, None, Some(ability)) => {
            format!("{} check", ability_word(ability))
        }
        (CheckKind::SavingThrow, _, Some(ability)) => {
            format!("{} saving throw", ability_word(ability))
        }
        _ => "check".to_owned(),
    }
}

/// The check as the log names it: `skill:athletics`, `ability:str`, `save:con`.
fn logged_check(check: &SeatCheck) -> String {
    let (kind, key) = match check {
        SeatCheck::Ability { ability } => ("ability", ability),
        SeatCheck::Skill { skill } => ("skill", skill),
        SeatCheck::Save { ability } => ("save", ability),
    };
    format!("{kind}:{}", crate::world::logged_id(key))
}

/// The numbers of a rolled `view` as the phone shows them: the test die kept, what is added to it,
/// the total, the difficulty and the verdict.
fn rolled_of(view: &RollView) -> SeatRolled {
    SeatRolled::Rolled {
        roll: view
            .dice
            .iter()
            .find(|die| die.kept && die.role == DieRole::Test)
            .map_or(0, |die| i32::from(die.face)),
        modifier: view.modifiers.iter().map(|modifier| modifier.value).sum(),
        total: view.total,
        dc: view.target.as_ref().map(|target| target.value),
        outcome: view.outcome,
    }
}

/// Rolls `ask` for the seat `seat`, whose hero has the derived `sheet`: the check judge sets the
/// difficulty from the active place and what is offered there (the thing `about` names first), and
/// the whole check runs on the table (`run_check`).
pub(super) async fn roll_for_seat<P: Pacer>(
    routes: &CheckRoutes,
    pacer: &P,
    (seat, sheet): (u64, CheckSheet),
    ask: &SeatRoll,
) -> Result<SeatRolled, CheckRouteError> {
    let app = &routes.persona.app;
    let test = test_of(&ask.check)?;
    let mut offered = crate::world::place_items(app);
    if let Some(about) = &ask.about {
        let at = offered
            .iter()
            .position(|thing| &thing.id == about)
            .ok_or_else(|| refused(CheckError::UnknownThing { id: about.clone() }))?;
        // The thing the roll is about is the first thing in sight.
        let thing = offered.remove(at);
        offered.insert(0, thing);
    }
    // One check at a time on the table; what this hero already rolled here is read in its turn.
    let _turn = routes.table_turn().await;
    let place = crate::world::active_place_name(app);
    // The hero's character id is its sheet's (`hero-<id>`).
    let character = sheet.id.clone();
    let (live_context, _) = hydrate_live_context(app, &character).await;
    let scene_creatures = scene_creatures_here(app, &character).await;
    let phrase = check_phrase(&test);
    let fallback_dc = if ask.about.is_some() || is_self_contained_scene_check(&test) {
        Some(DcBand::Medium)
    } else {
        None
    };
    let judge = CheckJudgeRequest {
        character: character.clone(),
        sheet,
        moment: Initiator::Narrator,
        action: None,
        station: None,
        place: place.clone(),
        in_sight: offered.into_iter().map(|thing| thing.name).collect(),
        checked: routes.seat_checked(&character, place.as_deref()),
        intent: Some(test),
        scene_creatures,
        live_context,
        model: None,
    };
    let request = CheckRunRequest {
        judge,
        speak: true,
        inspiration: None,
        told: None,
        dc: fallback_dc,
        tool: None,
    };
    let run = run_check(routes, pacer, &request).await?;
    let check = logged_check(&ask.check);
    let Some(rolled) = &run.rolled else {
        let reason = run.judged.verdict.reason;
        let reason_key = reason.key();
        app.record_line(format!(
            "SEAT roll_skipped seat={seat} check={check} reason={reason_key}"
        ));
        if reason == CheckReason::IntentUnsuitable {
            let guidance = roll_needs_intent_guidance(app.as_ref(), &phrase);
            return Err(refused(CheckError::SeatRollNeedsIntent {
                check: phrase,
                guidance,
            }));
        }
        return Ok(SeatRolled::NotCalled {
            reason: reason_key.to_owned(),
        });
    };
    // The test as called (a skill with its ability), as the judge compares what was rolled here.
    if let Some(call) = &run.judged.verdict.call {
        let called = CheckTest {
            kind: call.kind,
            ability: call.ability,
            skill: call.skill,
        };
        routes.keep_seat_checked(&character, place.as_deref(), called);
    }
    let view = &rolled.view;
    let answer = rolled_of(view);
    app.record_line(format!(
        "SEAT rolled seat={seat} check={check} total={} dc={} outcome={}",
        view.total,
        view.target
            .as_ref()
            .map_or_else(|| "-".to_owned(), |target| target.value.to_string()),
        view.outcome.map_or("-", |outcome| outcome.key())
    ));
    Ok(answer)
}

/// The seat's sheet as the check reads it: the seat's derived sheet from creation.
async fn seat_sheet(app: &AppState, seat: u64) -> Result<CheckSheet, CheckRouteError> {
    let file = crate::creation::sheet_file(app, seat)
        .await
        .map_err(|error| refused(CheckError::SeatSheet(Box::new(error))))?;
    read_sheet(&file.to_string()).map_err(|detail| refused(CheckError::SheetUnreadable { detail }))
}

const SEAT_ROLL_RATE_WINDOW: Duration = Duration::from_secs(60);
const MAX_SEAT_ROLLS_PER_WINDOW: usize = 20;
const SEAT_ROLL_BUCKET_PRUNE_THRESHOLD: usize = 64;

fn allow_seat_roll(app_id: usize, seat: u64) -> Result<(), u64> {
    type BucketMap = HashMap<(usize, u64), VecDeque<Instant>>;
    static BUCKETS: LazyLock<Mutex<BucketMap>> = LazyLock::new(|| Mutex::new(HashMap::new()));

    let now = Instant::now();
    let mut guard = BUCKETS.lock().unwrap_or_else(|poison| poison.into_inner());
    if guard.len() > SEAT_ROLL_BUCKET_PRUNE_THRESHOLD {
        guard.retain(|_, hits| {
            prune_expired_hits(hits, now);
            !hits.is_empty()
        });
    }
    let hits = guard.entry((app_id, seat)).or_default();
    prune_expired_hits(hits, now);
    if hits.len() >= MAX_SEAT_ROLLS_PER_WINDOW {
        let retry_after = hits
            .front()
            .map(|&oldest| {
                SEAT_ROLL_RATE_WINDOW
                    .saturating_sub(now.saturating_duration_since(oldest))
                    .as_secs()
                    .max(1)
            })
            .unwrap_or(1);
        return Err(retry_after);
    }
    hits.push_back(now);
    Ok(())
}

async fn post_seat_roll(
    State(app): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let mut rate_limited: Option<u64> = None;
    let mut withheld_refusal: Option<crate::seat::request::SeatError> = None;
    let mut resolved_seat: Option<u64> = None;
    let result = async {
        let routes = app
            .check_rolls()
            .map(Arc::clone)
            .ok_or_else(|| refused(CheckError::ChecksNotStarted))?;
        let seat = SeatCaller::of(&app, &headers)
            .await
            .map_err(|error| refused(CheckError::Seat(error)))?
            .seat();
        resolved_seat = Some(seat);
        if let Ok(engine) = app.engine()
            && let Err(error) = crate::seat::table::withheld_gate(engine, seat, false).await
        {
            withheld_refusal = Some(error);
            return Err(CheckRouteError::Stopped);
        }
        if let Err(retry_after_s) = allow_seat_roll(Arc::as_ptr(&app) as usize, seat) {
            app.record_line(format!(
                "SEAT rate_limited route=seat_roll seat={seat} retry_after_s={retry_after_s}"
            ));
            rate_limited = Some(retry_after_s);
            return Err(CheckRouteError::Stopped);
        }
        let ask: SeatRoll = parse_body(&bytes).map_err(CheckRouteError::InvalidBody)?;
        let sheet = seat_sheet(&app, seat).await?;
        run_owned(
            async move { roll_for_seat(&routes, &RunClock::start(), (seat, sheet), &ask).await },
            CheckRouteError::Stopped,
        )
        .await
    }
    .await;
    if let Some(error) = withheld_refusal {
        record_seat_roll_refused(&app, resolved_seat, error.key(), &error.to_string());
        return reply::<SeatRolled, crate::seat::request::SeatError>(Err(error));
    }
    if let Some(retry_after_s) = rate_limited {
        let mut response = (
            StatusCode::TOO_MANY_REQUESTS,
            axum::Json(serde_json::json!({
                "error": "rate_limited",
                "retry_after_s": retry_after_s,
            })),
        )
            .into_response();
        if let Ok(value) = HeaderValue::from_str(&retry_after_s.to_string()) {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        return response;
    }
    if let Err(error) = &result {
        record_seat_roll_refused(&app, resolved_seat, error.key(), &error.to_string());
    }
    reply(result)
}

/// The seat's roll route, for the player listener and the loopback listener alike.
pub(crate) fn seat_router(app: Arc<AppState>) -> Router {
    Router::new()
        .route(PLAY_SEAT_ROLL, post(post_seat_roll))
        .with_state(app)
}

#[cfg(test)]
mod rate_limit_tests {
    use super::*;

    #[test]
    fn seat_roll_rate_limiter_enforces_per_seat_window() {
        let app_id = 0x5EA7_0001_usize;
        for _ in 0..MAX_SEAT_ROLLS_PER_WINDOW {
            assert!(allow_seat_roll(app_id, 1).is_ok());
        }
        let retry_after = allow_seat_roll(app_id, 1).unwrap_err();
        assert!(retry_after >= 1);
        // Another seat on the same app has its own independent bucket.
        assert!(allow_seat_roll(app_id, 2).is_ok());
    }

    #[cfg(feature = "dev-surfaces")]
    #[tokio::test]
    async fn withheld_seat_is_rejected_on_seat_roll() {
        use serde_json::Value;

        use df_playground::path::SEAT_KEY_HEADER;
        use df_playground::seat::wire::hex_digits;
        use df_table::identity::SeatId;

        use crate::engine::fence::{FenceUpdate, HoldKey};
        use crate::seat::book::{Book, Holder};
        use crate::seat::key::KeyHash;
        use crate::test_support::{STARTER_FILES, start};

        let running = start(&STARTER_FILES).await;
        let state = &running.state;
        let phone = hex_digits(&[42; 32]);
        let key_hash = KeyHash::of(&phone);
        {
            let mut open = state.seats().open().await.expect("opens books");
            open.books().seat(&key_hash, 1, Holder::Guest, "Bram", 1);
            open.save(Book::Seats).await.expect("saves seats");
        }
        let mut headers = HeaderMap::new();
        headers.insert(
            SEAT_KEY_HEADER,
            HeaderValue::from_str(&phone).expect("header"),
        );

        let engine = {
            let mut found = None;
            for _ in 0..1_000 {
                if let Ok(engine) = state.engine()
                    && state.check_rolls().is_some()
                {
                    found = Some(engine);
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
            found.expect("dev engine and check_rolls run")
        };
        let hold = HoldKey::SeatHeld {
            seat: SeatId::new(1),
        };
        engine
            .fence(FenceUpdate::Hold { hold })
            .await
            .expect("holds seat 1");

        let body = Bytes::from_static(br#"{"check":{"kind":"skill","skill":"athletics"}}"#);
        let response = post_seat_roll(State(Arc::clone(state)), headers, body).await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("reads body");
        let json: Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(json["error"]["cause"]["error"], "withheld", "{json}");
    }
}
