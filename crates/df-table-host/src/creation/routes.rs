//! The creation routes. A seat's own (`df_playground::path::PLAY_CREATION*`) are on
//! the player listener and the loopback listener alike, keyed by the seat the request's key holds
//! (`SeatCaller`); the `dev` command line calls the same routes as a seat (`x-df-dev-seat`). The
//! dev routes (`path`, loopback only) list the offers, show the table, give a seat's sheet file
//! and start play.
//!
//! Each answers a `CreationReply` of its value or a typed `CreationRouteError`, with one
//! `CREATION refused route=<route> error=<key>` line for a refusal.
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use serde::Serialize;
use serde::de::DeserializeOwned;

use df_playground::pages::creation::{
    AccountLinkAsk, BackstoryGenerate, BackstorySave, BuildChoose, BuildStep,
};
use df_playground::path::{
    PLAY_CREATION, PLAY_CREATION_ACCOUNT, PLAY_CREATION_BACKSTORY,
    PLAY_CREATION_BACKSTORY_GENERATE, PLAY_CREATION_BACKSTORY_PROMOTE,
    PLAY_CREATION_BACKSTORY_RESET, PLAY_CREATION_CHOOSE, PLAY_CREATION_HERO_RESET,
    PLAY_CREATION_REOPEN, PLAY_CREATION_SUBMIT, PLAY_CREATION_SURPRISE,
};
use df_rules::hero::hero_offers;

use super::desk;
use super::request::{CreationRouteError, SeatAsk, TableAsk};
use crate::dev_http::{parse_body, read_query, reply};
use crate::seat::key::{KeyHash, SeatCaller};
use crate::seat::routes::still_holds;
use crate::state::AppState;

/// The addresses of the creation dev routes (loopback only).
pub mod path {
    /// Every core species, class and background with its status (GET).
    pub const OFFERS: &str = "/dev/creation/offers";
    /// Every seat as the TV sees it (GET).
    pub const TABLE: &str = "/dev/creation/table";
    /// A seat's derived sheet in the shape the check judge reads (GET `?seat=`).
    pub const SHEET: &str = "/dev/creation/sheet";
    /// POST a `TableAsk`: hand the table to play once every seat is ready.
    pub const START: &str = "/dev/creation/start";
}

type AppRoutes = State<Arc<AppState>>;

/// Writes the refusal line of a refused route, then answers.
fn answer<T: Serialize>(
    app: &AppState,
    route: &str,
    result: Result<T, CreationRouteError>,
) -> Response {
    if let Err(error) = &result {
        app.record_line(format!(
            "CREATION refused route={route} error={}",
            error.key()
        ));
    }
    reply(result)
}

fn body<T: DeserializeOwned>(bytes: &Bytes) -> Result<T, CreationRouteError> {
    parse_body(bytes).map_err(CreationRouteError::InvalidBody)
}

/// The seat the request's key holds, and that key.
async fn seat_of(
    app: &AppState,
    headers: &HeaderMap,
) -> Result<(u64, KeyHash), CreationRouteError> {
    let caller = SeatCaller::of(app, headers).await?;
    Ok((caller.seat(), caller.record.key))
}

/// The seat for a step: the request's key, still holding the seat when the step begins
/// (`seat::routes::still_holds`) and not held or revoked under the engine's custody fence
/// (`seat::table::withheld_gate`), so a held/revoked or superseded phone never triggers hero
/// mutations or paid AI backstory generation.
async fn acting_seat(
    app: &AppState,
    headers: &HeaderMap,
) -> Result<(u64, KeyHash), CreationRouteError> {
    let (seat, holder) = seat_of(app, headers).await?;
    still_holds(app, &holder, seat).await?;
    if let Ok(engine) = app.engine() {
        crate::seat::table::withheld_gate(engine, seat, false).await?;
    }
    Ok((seat, holder))
}

/// `answer` for `seat` as the seat is given it, after every await that made it: while the seat is
/// held or revoked the phone is told the withheld answer (`seat::table::withheld_gate`), never the
/// ordinary success, `AppliedWithheld` when `applied` and the step was done (the phone must not
/// do it again); a key that no longer holds the seat is `unknown_key` and is told nothing of it.
/// A host with no engine has no fence to check.
async fn delivered<T>(
    app: &AppState,
    (seat, holder): (u64, KeyHash),
    applied: bool,
    answer: Result<T, CreationRouteError>,
) -> Result<T, CreationRouteError> {
    if let Ok(engine) = app.engine() {
        crate::seat::table::withheld_gate(engine, seat, applied && answer.is_ok()).await?;
    }
    still_holds(app, &holder, seat).await?;
    answer
}

async fn build(State(app): AppRoutes, headers: HeaderMap) -> Response {
    let result = async {
        let caller = seat_of(&app, &headers).await?;
        let view = desk::view(&app, caller.0).await;
        // A read did nothing: a held seat is told it waits, as nothing happened.
        delivered(&app, caller, false, view).await
    }
    .await;
    answer(&app, "build", result)
}

async fn choose(State(app): AppRoutes, headers: HeaderMap, bytes: Bytes) -> Response {
    let result = async {
        let choose: BuildChoose = body(&bytes)?;
        let caller = acting_seat(&app, &headers).await?;
        let chosen = desk::choose(&app, caller.0, choose).await;
        delivered(&app, caller, true, chosen).await
    }
    .await;
    answer(&app, "choose", result)
}

async fn surprise(State(app): AppRoutes, headers: HeaderMap, bytes: Bytes) -> Response {
    let result = async {
        let BuildStep {} = body(&bytes)?;
        let caller = acting_seat(&app, &headers).await?;
        let surprised = desk::surprise(&app, caller.0).await;
        delivered(&app, caller, true, surprised).await
    }
    .await;
    answer(&app, "surprise", result)
}

async fn submit(State(app): AppRoutes, headers: HeaderMap, bytes: Bytes) -> Response {
    let result = async {
        let BuildStep {} = body(&bytes)?;
        let caller = acting_seat(&app, &headers).await?;
        // The holder is checked again where the lobby's Ready is written (`desk::submit`), and the
        // lobby's Ready may have been committed while a hold landed: the phone is told so
        // (`AppliedWithheld`), never that it is ready.
        let submitted = desk::submit(&app, caller.0, &caller.1).await;
        delivered(&app, caller, true, submitted).await
    }
    .await;
    answer(&app, "submit", result)
}

async fn reopen(State(app): AppRoutes, headers: HeaderMap, bytes: Bytes) -> Response {
    let result = async {
        let BuildStep {} = body(&bytes)?;
        let caller = acting_seat(&app, &headers).await?;
        let reopened = desk::reopen(&app, caller.0).await;
        delivered(&app, caller, true, reopened).await
    }
    .await;
    answer(&app, "reopen", result)
}

async fn save_backstory(State(app): AppRoutes, headers: HeaderMap, bytes: Bytes) -> Response {
    let result = async {
        let ask: BackstorySave = body(&bytes)?;
        let caller = acting_seat(&app, &headers).await?;
        let saved = desk::save_backstory(&app, caller.0, ask).await;
        delivered(&app, caller, true, saved).await
    }
    .await;
    answer(&app, "backstory", result)
}

const BACKSTORY_GENERATE_RATE_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
const MAX_BACKSTORY_GENERATES_PER_WINDOW: usize = 10;

fn allow_backstory_generate(app_id: usize, seat: u64) -> Result<(), u64> {
    type BucketMap =
        std::collections::HashMap<(usize, u64), std::collections::VecDeque<std::time::Instant>>;
    static BUCKETS: std::sync::LazyLock<std::sync::Mutex<BucketMap>> =
        std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

    crate::seat::routes::check_sliding_window(
        &BUCKETS,
        (app_id, seat),
        BACKSTORY_GENERATE_RATE_WINDOW,
        MAX_BACKSTORY_GENERATES_PER_WINDOW,
    )
}

async fn generate_backstory(State(app): AppRoutes, headers: HeaderMap, bytes: Bytes) -> Response {
    let caller = match acting_seat(&app, &headers).await {
        Ok(caller) => caller,
        Err(error) => return answer::<()>(&app, "backstory_generate", Err(error)),
    };
    if let Err(retry_after_s) = allow_backstory_generate(Arc::as_ptr(&app) as usize, caller.0) {
        app.record_line(format!(
            "CREATION refused route=backstory_generate seat={} error=rate_limited \
             retry_after_s={retry_after_s}",
            caller.0
        ));
        return crate::seat::routes::rate_limited_response(retry_after_s);
    }
    let result = async {
        let ask: BackstoryGenerate = body(&bytes)?;
        let generated = desk::generate_backstory(&app, caller.0, ask).await;
        delivered(&app, caller, true, generated).await
    }
    .await;
    answer(&app, "backstory_generate", result)
}

async fn reset_backstory(State(app): AppRoutes, headers: HeaderMap, bytes: Bytes) -> Response {
    let result = async {
        let BuildStep {} = body(&bytes)?;
        let caller = acting_seat(&app, &headers).await?;
        let reset = desk::reset_backstory(&app, caller.0).await;
        delivered(&app, caller, true, reset).await
    }
    .await;
    answer(&app, "backstory_reset", result)
}

async fn promote_backstory(State(app): AppRoutes, headers: HeaderMap, bytes: Bytes) -> Response {
    let result = async {
        let BuildStep {} = body(&bytes)?;
        let caller = acting_seat(&app, &headers).await?;
        let promoted = desk::promote_backstory(&app, caller.0).await;
        delivered(&app, caller, true, promoted).await
    }
    .await;
    answer(&app, "backstory_promote", result)
}

async fn reset_hero(State(app): AppRoutes, headers: HeaderMap, bytes: Bytes) -> Response {
    let result = async {
        let BuildStep {} = body(&bytes)?;
        let caller = acting_seat(&app, &headers).await?;
        let reset = desk::reset_hero_to_base(&app, caller.0).await;
        delivered(&app, caller, true, reset).await
    }
    .await;
    answer(&app, "hero_reset", result)
}

async fn link_account(State(app): AppRoutes, headers: HeaderMap, bytes: Bytes) -> Response {
    let result = async {
        let ask: AccountLinkAsk = body(&bytes)?;
        let caller = acting_seat(&app, &headers).await?;
        let linked = desk::link_account(&app, caller.0, ask).await;
        delivered(&app, caller, true, linked).await
    }
    .await;
    let forbidden = matches!(
        result,
        Err(CreationRouteError::Seat(
            crate::seat::request::SeatError::NotApplied
        ))
    );
    let mut response = answer(&app, "account", result);
    if forbidden {
        *response.status_mut() = StatusCode::FORBIDDEN;
    }
    response
}

async fn offers() -> Response {
    reply::<_, CreationRouteError>(Ok(hero_offers()))
}

async fn table(State(app): AppRoutes) -> Response {
    let result = desk::table(&app).await;
    answer(&app, "table", result)
}

async fn sheet(State(app): AppRoutes, query: Result<Query<SeatAsk>, QueryRejection>) -> Response {
    let result = async {
        let ask = read_query(query).map_err(CreationRouteError::InvalidQuery)?;
        desk::sheet_file(&app, ask.seat).await
    }
    .await;
    answer(&app, "sheet", result)
}

async fn start(State(app): AppRoutes, bytes: Bytes) -> Response {
    let result = async {
        let TableAsk {} = body(&bytes)?;
        desk::start(&app).await
    }
    .await;
    answer(&app, "start", result)
}

/// A seat's creation routes, for the player listener and the loopback listener alike.
pub(crate) fn player_router(app: Arc<AppState>) -> Router {
    Router::new()
        .route(PLAY_CREATION, get(build))
        .route(PLAY_CREATION_CHOOSE, post(choose))
        .route(PLAY_CREATION_SURPRISE, post(surprise))
        .route(PLAY_CREATION_SUBMIT, post(submit))
        .route(PLAY_CREATION_REOPEN, post(reopen))
        .route(PLAY_CREATION_BACKSTORY, post(save_backstory))
        .route(PLAY_CREATION_BACKSTORY_GENERATE, post(generate_backstory))
        .route(PLAY_CREATION_BACKSTORY_RESET, post(reset_backstory))
        .route(PLAY_CREATION_BACKSTORY_PROMOTE, post(promote_backstory))
        .route(PLAY_CREATION_HERO_RESET, post(reset_hero))
        .route(PLAY_CREATION_ACCOUNT, post(link_account))
        .with_state(app)
}

/// The creation dev routes (loopback only).
pub fn router_with(app: Arc<AppState>) -> Router {
    Router::new()
        .route(path::OFFERS, get(offers))
        .route(path::TABLE, get(table))
        .route(path::SHEET, get(sheet))
        .route(path::START, post(start))
        .with_state(app)
}

#[cfg(test)]
mod tests {
    use df_playground::path::{PLAY_CREATION_BACKSTORY_GENERATE, SEAT_KEY_HEADER};
    use df_playground::seat::wire::hex_digits;
    use df_table::identity::SeatId;

    use crate::engine::fence::{FenceUpdate, HoldKey};
    use crate::seat::book::{Book, Holder};
    use crate::seat::key::KeyHash;
    use crate::test_support::{STARTER_FILES, raw_exchange, start};

    #[tokio::test]
    async fn held_seat_is_blocked_before_creation_backstory_generation_or_rate_limit() {
        let running = start(&STARTER_FILES).await;
        let app = &running.state;
        let phone = hex_digits(&[211_u8; 32]);
        let key = KeyHash::of(&phone);
        {
            let mut open = app.seats().open().await.expect("opens book");
            open.books().seat(&key, 1, Holder::Guest, "Kael", 10);
            let hero_id = open
                .books()
                .add_hero(1, "Kael", "human", "fighter")
                .expect("adds hero")
                .id;
            open.books()
                .lock_hero(hero_id, None, None)
                .expect("locks hero");
            open.books()
                .choose_hero(&key, hero_id)
                .expect("chooses hero");
            open.save(Book::Seats).await.expect("saves seats");
            open.save(Book::Heroes).await.expect("saves heroes");
        }

        let engine = app.engine().expect("dev engine runs");
        let hold = HoldKey::SeatHeld {
            seat: SeatId::new(1),
        };
        engine
            .fence(FenceUpdate::Hold { hold })
            .await
            .expect("holds seat");

        let body = r#"{"prompt":"short"}"#;
        let req = format!(
            "POST {PLAY_CREATION_BACKSTORY_GENERATE} HTTP/1.1\r\nHost: 127.0.0.1\r\n\
             {SEAT_KEY_HEADER}: {phone}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        // Even repeated attempts while held return 503 withheld (never applied_withheld, never
        // consuming the rate-limit bucket or invoking backstory generation).
        for _ in 0..12 {
            let answer = raw_exchange(running.port, &req).await;
            let status = answer.split(' ').nth(1).unwrap_or("");
            assert_eq!(status, "503", "{answer}");
            let json: serde_json::Value = answer
                .split_once("\r\n\r\n")
                .and_then(|(_, payload)| serde_json::from_str(payload).ok())
                .unwrap_or(serde_json::Value::Null);
            assert_eq!(json["error"]["cause"]["error"], "withheld", "{json}");
        }
    }
}
