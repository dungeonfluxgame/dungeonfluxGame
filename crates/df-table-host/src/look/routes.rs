//! The look studio's routes: the phone's (`df_playground::path::PLAY_LOOK*`, on the player
//! listener and the loopback listener) and the dev routes (`path`, loopback only).
//!
//! A phone route takes the seat from the key in its header, never from the body; on the loopback
//! listener the `dev` command line names the seat instead (`seat::key::SeatCaller`). Both call the
//! one studio the services started (`AppState::look`). The work runs on a task of its own, so a
//! caller that leaves does not cancel a reading or a picture already paid for. A refusal writes
//! one `LOOK refused` line.

use std::future::Future;
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use df_playground::look::wire::{
    LookAgainAsk, LookDetailsAsk, LookLockAsk, LookPackAsk, LookRefineAsk, LookReopenAsk,
    LookRollAsk, LookStartAsk, LookVersionAsk,
};
use df_playground::path::{
    EXPRESSIONS, MODEL_3D_GLB, MODEL_3D_RETRY, PLAY_LOOK, PLAY_LOOK_AGAIN, PLAY_LOOK_CONTROLS,
    PLAY_LOOK_DETAILS, PLAY_LOOK_DISCARD, PLAY_LOOK_KEEP, PLAY_LOOK_LOCK, PLAY_LOOK_PACK,
    PLAY_LOOK_REFINE, PLAY_LOOK_REOPEN, PLAY_LOOK_ROLL, PLAY_LOOK_START,
};

use super::LookStudio;
use super::request::{
    CharacterSheet, HeroBind, HeroQuery, LookError, PoseCandidatesAsk, PoseChoose, ReferenceQuery,
};
use crate::blocking::run_tracked;
use crate::creation::expressions::{ExpressionManifest, HeroExpressionPipeline, hero_actor_key};
use crate::creation::model_3d::{HeroModelPipeline, HeroModelStatusRecord, hero_glb_path};
use crate::dev_http::{parse_body, read_query, reply};
use crate::imagegen::ImageGenerator;
#[cfg(feature = "dev-surfaces")]
use crate::seat::key::dev_wait;
use crate::seat::{
    key::{KeyHash, SeatCaller},
    routes::still_holds,
};
use crate::state::AppState;
use crate::text::TextRuntime;

/// The addresses of the look studio's dev routes (loopback only).
pub mod path {
    /// The frames' chosen poses (GET).
    pub const POSES: &str = "/dev/look/poses";
    /// POST a `PoseCandidatesAsk`: candidates of a frame's base pose or sheet.
    pub const POSE_CANDIDATES: &str = "/dev/look/pose/candidates";
    /// POST a `PoseChoose`: a candidate becomes a frame's base pose or sheet.
    pub const POSE_CHOOSE: &str = "/dev/look/pose/choose";
    /// POST a `HeroBind`: the hero a seat plays; or GET `?seat=` the kept look of the hero it
    /// plays (a `HeroLook`).
    pub const HERO: &str = "/dev/look/hero";
    /// POST a `LookPackAsk` as the seat `seat::key::DEV_SEAT_HEADER` names: make a pack item of
    /// its hero again, or every item not made. A seat's studio itself is the phone's routes
    /// (`path::PLAY_LOOK*`), which the dev command line calls as the seat.
    pub const PACK: &str = "/dev/look/pack";
    /// The reference sheet of a character of a picture (GET `?character=`): the one lookup every
    /// scene picture uses, for a persona and a seated player's hero alike.
    pub const REFERENCE: &str = "/dev/look/reference";
    /// The persisted async 3D hero model pipeline status (GET `?hero=`).
    pub const MODEL_3D: &str = "/dev/look/model3d";
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model3dQuery {
    hero: u64,
}

#[derive(Serialize)]
struct Model3dStatusReply {
    hero_id: u64,
    record: Option<HeroModelStatusRecord>,
}

#[derive(Serialize)]
struct Model3dRetryReply {
    hero_id: u64,
    outcome: &'static str,
}

/// The studio the services started, or `StudioClosed`.
fn studio(state: &AppState) -> Result<Arc<LookStudio>, LookError> {
    state.look().cloned().ok_or(LookError::StudioClosed)
}

/// Where the studio file went wrong, for the audit line of a refusal over it: the owner's own
/// data file, so its reader's sentence names the bad field.
fn studio_detail(error: &LookError) -> String {
    match error {
        LookError::StudioInvalid { cause } => format!(
            " line={} column={} detail={:?}",
            cause.line, cause.column, cause.detail
        ),
        LookError::StudioRejected { cause } => format!(" detail={:?}", cause.to_string()),
        _ => String::new(),
    }
}

/// Writes `LOOK refused route=<route> error=<key>` for a refusal, then answers.
fn answer<T: Serialize>(state: &AppState, route: &str, result: Result<T, LookError>) -> Response {
    if let Err(error) = &result {
        state.record_line(format!(
            "LOOK refused route={route} error={}{}",
            error.audit_key(),
            studio_detail(error)
        ));
    }
    reply(result)
}

/// The seat the phone's key holds, and that key.
async fn seat_of(state: &AppState, headers: &HeaderMap) -> Result<(u64, KeyHash), LookError> {
    let caller = SeatCaller::of(state, headers).await?;
    Ok((caller.seat(), caller.record.key))
}

/// `answer` for `seat` as the seat is given it, after every await that made it: while the seat is
/// held or revoked the phone is told the withheld answer (`seat::table::withheld_gate`), never the
/// ordinary success; `applied` says the request did something (it is then `AppliedWithheld`, and
/// the phone must not do it again); a key that no longer holds the seat is `unknown_key` and is
/// told nothing of it. A host with no engine has no fence to check.
async fn delivered<T>(
    state: &AppState,
    (seat, holder): (u64, KeyHash),
    applied: bool,
    answer: Result<T, LookError>,
) -> Result<T, LookError> {
    if let Ok(engine) = state.engine() {
        crate::seat::table::withheld_gate(engine, seat, applied && answer.is_ok()).await?;
    }
    still_holds(state, &holder, seat).await?;
    answer
}

/// Runs `work` for `seat` with `ask` on a task of its own.
async fn run<T, R, Work, Done>(
    state: Arc<AppState>,
    seat: u64,
    ask: T,
    wait: bool,
    work: Work,
) -> Result<R, LookError>
where
    T: Send + 'static,
    R: Send + 'static,
    Work: FnOnce(Arc<LookStudio>, Arc<AppState>, u64, T, bool) -> Done + Send + 'static,
    Done: Future<Output = Result<R, LookError>> + Send + 'static,
{
    let studio = studio(&state)?;
    let owned = Arc::clone(&state);
    run_tracked(
        owned.owned_work(),
        work(studio, state, seat, ask, wait),
        LookError::Stopped,
    )
    .await
}

const LOOK_RATE_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
const MAX_LOOK_GENERATIONS_PER_WINDOW: usize = 10;

fn allow_look_generation(app_id: usize, seat: u64) -> Result<(), u64> {
    use std::collections::{HashMap, VecDeque};
    use std::sync::{LazyLock, Mutex};
    use std::time::Instant;

    type BucketMap = HashMap<(usize, u64), VecDeque<Instant>>;
    static BUCKETS: LazyLock<Mutex<BucketMap>> = LazyLock::new(|| Mutex::new(HashMap::new()));

    let now = Instant::now();
    let mut guard = BUCKETS.lock().unwrap_or_else(|poison| poison.into_inner());
    if guard.len() > 64 {
        guard.retain(|_, hits| {
            while let Some(&oldest) = hits.front() {
                if now.saturating_duration_since(oldest) >= LOOK_RATE_WINDOW {
                    hits.pop_front();
                } else {
                    break;
                }
            }
            !hits.is_empty()
        });
    }
    let hits = guard.entry((app_id, seat)).or_default();
    while let Some(&oldest) = hits.front() {
        if now.saturating_duration_since(oldest) >= LOOK_RATE_WINDOW {
            hits.pop_front();
        } else {
            break;
        }
    }
    if hits.len() >= MAX_LOOK_GENERATIONS_PER_WINDOW {
        let retry_after = hits
            .front()
            .map(|&oldest| {
                LOOK_RATE_WINDOW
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

/// A phone's POST: the seat from its key, the body as `T`.
async fn phone<T, R, Work, Done>(
    state: Arc<AppState>,
    route: &'static str,
    headers: HeaderMap,
    bytes: Bytes,
    work: Work,
) -> Response
where
    T: DeserializeOwned + Send + 'static,
    R: Serialize + Send + 'static,
    Work: FnOnce(Arc<LookStudio>, Arc<AppState>, u64, T, bool) -> Done + Send + 'static,
    Done: Future<Output = Result<R, LookError>> + Send + 'static,
{
    let mut rate_limited: Option<u64> = None;
    let result = async {
        // The key still holds the seat when the work begins (`seat::routes::still_holds`): a
        // request let in before the seat changed hands never acts on its next holder's hero.
        let caller = seat_of(&state, &headers).await?;
        still_holds(&state, &caller.1, caller.0).await?;
        let seat = caller.0;
        if let Ok(engine) = state.engine() {
            crate::seat::table::withheld_gate(engine, seat, false).await?;
        }
        let ask: T = parse_body(&bytes)?;
        if matches!(route, "refine" | "details" | "pack" | "lock")
            && let Err(retry_after_s) = allow_look_generation(Arc::as_ptr(&state) as usize, seat)
        {
            state.record_line(format!(
                "LOOK rate_limited route={route} seat={seat} retry_after_s={retry_after_s}"
            ));
            rate_limited = Some(retry_after_s);
            return Err(LookError::Stopped);
        }
        // Only the developer's command line waits for a picture (`DEV_WAIT_HEADER`, refused on
        // the player listener and compiled out of production builds); a phone never does.
        #[cfg(feature = "dev-surfaces")]
        let wait = dev_wait(&headers);
        #[cfg(not(feature = "dev-surfaces"))]
        let wait = false;
        let done = run(Arc::clone(&state), seat, ask, wait, work).await;
        delivered(&state, caller, true, done).await
    }
    .await;
    if let Some(retry_after_s) = rate_limited {
        let mut response = axum::response::IntoResponse::into_response((
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            axum::Json(serde_json::json!({
                "error": "rate_limited",
                "retry_after_s": retry_after_s,
            })),
        ));
        if let Ok(value) = axum::http::HeaderValue::from_str(&retry_after_s.to_string()) {
            response
                .headers_mut()
                .insert(axum::http::header::RETRY_AFTER, value);
        }
        return response;
    }
    answer(&state, route, result)
}

async fn details(
    studio: Arc<LookStudio>,
    state: Arc<AppState>,
    seat: u64,
    ask: LookDetailsAsk,
    _: bool,
) -> Result<df_playground::look::wire::LookDetails, LookError> {
    studio.details(&state, seat, &ask.words).await
}

async fn refine(
    studio: Arc<LookStudio>,
    state: Arc<AppState>,
    seat: u64,
    ask: LookRefineAsk,
    wait: bool,
) -> Result<df_playground::look::wire::LookVersion, LookError> {
    studio.refine(&state, seat, ask, wait).await
}

async fn keep(
    studio: Arc<LookStudio>,
    state: Arc<AppState>,
    seat: u64,
    ask: LookVersionAsk,
    _: bool,
) -> Result<df_playground::look::wire::LookStudioView, LookError> {
    studio.keep_version(&state, seat, ask.version).await
}

async fn discard(
    studio: Arc<LookStudio>,
    state: Arc<AppState>,
    seat: u64,
    ask: LookVersionAsk,
    _: bool,
) -> Result<df_playground::look::wire::LookStudioView, LookError> {
    studio.discard_version(&state, seat, ask.version).await
}

async fn again(
    studio: Arc<LookStudio>,
    state: Arc<AppState>,
    seat: u64,
    LookAgainAsk {}: LookAgainAsk,
    _: bool,
) -> Result<df_playground::look::wire::LookStudioView, LookError> {
    studio.start_again(&state, seat).await
}

async fn roll(
    studio: Arc<LookStudio>,
    state: Arc<AppState>,
    seat: u64,
    LookRollAsk {}: LookRollAsk,
    _: bool,
) -> Result<df_playground::look::wire::LookDraft, LookError> {
    studio.roll(&state, seat).await
}

async fn pack(
    studio: Arc<LookStudio>,
    state: Arc<AppState>,
    seat: u64,
    ask: LookPackAsk,
    _: bool,
) -> Result<df_playground::look::wire::HeroPack, LookError> {
    studio.remake_pack(&state, seat, ask).await
}

async fn reference(
    State(state): State<Arc<AppState>>,
    query: Result<Query<ReferenceQuery>, QueryRejection>,
) -> Response {
    let result = async {
        let query = read_query(query).map_err(LookError::InvalidQuery)?;
        let sheet = LookStudio::reference_of(&state, &query.character).await?;
        Ok(CharacterSheet { sheet })
    }
    .await;
    answer(&state, "reference", result)
}

async fn model_3d_status(
    State(state): State<Arc<AppState>>,
    query: Result<Query<Model3dQuery>, QueryRejection>,
) -> Response {
    let result = async {
        let Model3dQuery { hero } = read_query(query).map_err(LookError::InvalidQuery)?;
        let record = studio(&state)?.model_3d_status(&state, hero).await?;
        Ok(Model3dStatusReply {
            hero_id: hero,
            record,
        })
    }
    .await;
    answer(&state, "model_3d_status", result)
}

async fn locked_seat_hero(state: &AppState, seat: u64) -> Result<u64, LookError> {
    let mut open = state.seats().open().await?;
    let books = open.books();
    let record = books
        .record_at(seat)
        .ok_or(crate::seat::request::SeatError::UnknownSeat { seat })?;
    let hero = record.hero.ok_or(LookError::NoHero { seat })?;
    let found = books
        .hero(hero)
        .ok_or(crate::seat::request::SeatError::UnknownHero { hero })?;
    if !found.locked {
        return Err(LookError::NoHero { seat });
    }
    Ok(hero)
}

async fn model_3d_glb(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let hero_result = async {
        let caller = seat_of(&state, &headers).await?;
        still_holds(&state, &caller.1, caller.0).await?;
        let hero = locked_seat_hero(&state, caller.0).await?;
        delivered(&state, caller, false, Ok(hero)).await
    }
    .await;
    let hero = match hero_result {
        Ok(hero) => hero,
        Err(error) => return answer::<()>(state.as_ref(), "model_3d_glb", Err(error)),
    };
    let path = hero_glb_path(state.players_dir(), hero);
    let bytes = match tokio::task::spawn_blocking(move || std::fs::read(&path)).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return StatusCode::NOT_FOUND.into_response();
        }
        Ok(Err(_)) | Err(_) => {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let mut response = (StatusCode::OK, bytes).into_response();
    let response_headers = response.headers_mut();
    response_headers.insert(CONTENT_TYPE, HeaderValue::from_static("model/gltf-binary"));
    response_headers.insert(CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    response
}

async fn model_3d_retry(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let result = async {
        let caller = seat_of(&state, &headers).await?;
        still_holds(&state, &caller.1, caller.0).await?;
        let seat = caller.0;
        if let Ok(engine) = state.engine() {
            crate::seat::table::withheld_gate(engine, seat, false).await?;
        }
        let hero = locked_seat_hero(&state, seat).await?;
        let outcome = studio(&state)?.retry_model_3d(&state, seat, hero).await;
        delivered(
            &state,
            caller,
            true,
            Ok(Model3dRetryReply {
                hero_id: hero,
                outcome: outcome.key(),
            }),
        )
        .await
    }
    .await;
    answer(&state, "model_3d_retry", result)
}

async fn expressions_manifest(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let result = async {
        let caller = seat_of(&state, &headers).await?;
        still_holds(&state, &caller.1, caller.0).await?;
        let hero = locked_seat_hero(&state, caller.0).await?;
        let manifest = studio(&state)?
            .expressions_manifest(&state, hero)
            .await
            .unwrap_or_else(|| ExpressionManifest::pending(hero_actor_key(hero), ""));
        delivered(&state, caller, false, Ok(manifest)).await
    }
    .await;
    answer(&state, "expressions", result)
}

async fn start(
    studio: Arc<LookStudio>,
    state: Arc<AppState>,
    seat: u64,
    ask: LookStartAsk,
    _: bool,
) -> Result<df_playground::look::wire::LookStudioView, LookError> {
    studio.start_hero(&state, seat, ask).await
}

async fn start_options(State(state): State<Arc<AppState>>) -> Response {
    let result = async { studio(&state)?.start_options(&state).await }.await;
    answer(&state, "start_options", result)
}

async fn lock(
    studio: Arc<LookStudio>,
    state: Arc<AppState>,
    seat: u64,
    ask: LookLockAsk,
    wait: bool,
) -> Result<df_playground::look::wire::LookStudioView, LookError> {
    studio.lock(&state, seat, ask, wait).await
}

async fn reopen(
    studio: Arc<LookStudio>,
    state: Arc<AppState>,
    seat: u64,
    _: LookReopenAsk,
    _: bool,
) -> Result<df_playground::look::wire::LookStudioView, LookError> {
    studio.reopen(&state, seat).await
}

async fn phone_view(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let result = async {
        let caller = seat_of(&state, &headers).await?;
        let view = studio(&state)?.view(&state, caller.0).await;
        delivered(&state, caller, false, view).await
    }
    .await;
    answer(&state, "view", result)
}

async fn phone_controls(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let result = async {
        let caller = seat_of(&state, &headers).await?;
        let controls = studio(&state)?.controls(&state, caller.0).await;
        delivered(&state, caller, false, controls).await
    }
    .await;
    answer(&state, "controls", result)
}

async fn poses(State(state): State<Arc<AppState>>) -> Response {
    let result = async { studio(&state)?.poses(&state).await }.await;
    answer(&state, "poses", result)
}

async fn pose_candidates(State(state): State<Arc<AppState>>, bytes: Bytes) -> Response {
    let result = async {
        let ask: PoseCandidatesAsk = parse_body(&bytes)?;
        let studio = studio(&state)?;
        let owner = Arc::clone(&state);
        run_tracked(
            state.owned_work(),
            async move { studio.pose_candidates(&owner, ask).await },
            LookError::Stopped,
        )
        .await
    }
    .await;
    answer(&state, "pose_candidates", result)
}

async fn pose_choose(State(state): State<Arc<AppState>>, bytes: Bytes) -> Response {
    let result = async {
        let ask: PoseChoose = parse_body(&bytes)?;
        studio(&state)?.choose_pose(&state, ask).await
    }
    .await;
    answer(&state, "pose_choose", result)
}

async fn hero_look(
    State(state): State<Arc<AppState>>,
    query: Result<Query<HeroQuery>, QueryRejection>,
) -> Response {
    let result = async {
        let HeroQuery { seat } = read_query(query).map_err(LookError::InvalidQuery)?;
        LookStudio::hero_look(&state, seat).await
    }
    .await;
    answer(&state, "hero_look", result)
}

async fn hero(State(state): State<Arc<AppState>>, bytes: Bytes) -> Response {
    let result = async {
        let bind: HeroBind = parse_body(&bytes)?;
        LookStudio::bind_hero(&state, bind).await
    }
    .await;
    answer(&state, "hero", result)
}

/// The phone's look routes, for the player listener and the loopback listener.
pub(crate) fn player_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route(PLAY_LOOK, get(phone_view))
        .route(PLAY_LOOK_CONTROLS, get(phone_controls))
        .route(
            PLAY_LOOK_DETAILS,
            post(
                |State(state): State<Arc<AppState>>, headers: HeaderMap, bytes: Bytes| {
                    phone(state, "details", headers, bytes, details)
                },
            ),
        )
        .route(
            PLAY_LOOK_REFINE,
            post(
                |State(state): State<Arc<AppState>>, headers: HeaderMap, bytes: Bytes| {
                    phone(state, "refine", headers, bytes, refine)
                },
            ),
        )
        .route(
            PLAY_LOOK_KEEP,
            post(
                |State(state): State<Arc<AppState>>, headers: HeaderMap, bytes: Bytes| {
                    phone(state, "keep", headers, bytes, keep)
                },
            ),
        )
        .route(
            PLAY_LOOK_DISCARD,
            post(
                |State(state): State<Arc<AppState>>, headers: HeaderMap, bytes: Bytes| {
                    phone(state, "discard", headers, bytes, discard)
                },
            ),
        )
        .route(
            PLAY_LOOK_AGAIN,
            post(
                |State(state): State<Arc<AppState>>, headers: HeaderMap, bytes: Bytes| {
                    phone(state, "again", headers, bytes, again)
                },
            ),
        )
        .route(
            PLAY_LOOK_LOCK,
            post(
                |State(state): State<Arc<AppState>>, headers: HeaderMap, bytes: Bytes| {
                    phone(state, "lock", headers, bytes, lock)
                },
            ),
        )
        .route(
            PLAY_LOOK_REOPEN,
            post(
                |State(state): State<Arc<AppState>>, headers: HeaderMap, bytes: Bytes| {
                    phone(state, "reopen", headers, bytes, reopen)
                },
            ),
        )
        .route(
            PLAY_LOOK_PACK,
            post(
                |State(state): State<Arc<AppState>>, headers: HeaderMap, bytes: Bytes| {
                    phone(state, "pack", headers, bytes, pack)
                },
            ),
        )
        .route(MODEL_3D_GLB, get(model_3d_glb))
        .route(MODEL_3D_RETRY, post(model_3d_retry))
        .route(EXPRESSIONS, get(expressions_manifest))
        .route(
            PLAY_LOOK_ROLL,
            post(
                |State(state): State<Arc<AppState>>, headers: HeaderMap, bytes: Bytes| {
                    phone(state, "roll", headers, bytes, roll)
                },
            ),
        )
        .route(
            PLAY_LOOK_START,
            get(start_options).post(
                |State(state): State<Arc<AppState>>, headers: HeaderMap, bytes: Bytes| {
                    phone(state, "start", headers, bytes, start)
                },
            ),
        )
        .with_state(state)
}

/// Starts the host's core media/AI services (text runtime, look studio, speech TTS/STT, check
/// roll runner, and tempo music director) from this process's environment and keeps them on `app`
/// for the player listener: used by the production host and by each isolated `/s/<session_id>/...`
/// session.
pub(crate) fn start_studio(app: &Arc<AppState>) {
    let text = crate::locate::text_runtime(app);
    app.set_text(Arc::clone(&text));
    let generator = Arc::new(ImageGenerator::from_environment(app));
    let model_3d = Arc::new(
        HeroModelPipeline::from_environment(Arc::clone(&generator)).with_rig_advisor(
            crate::creation::rig_fit::rig_fit_advisor_from_environment(Arc::clone(&text)),
        ),
    );
    let expressions = Arc::new(HeroExpressionPipeline::from_environment(Arc::clone(
        &generator,
    )));
    app.set_look(Arc::new(
        LookStudio::new(generator, Arc::clone(&text))
            .with_model_3d(model_3d)
            .with_expressions(expressions),
    ));
    let speech =
        crate::speech::Speech::from_environment(Arc::clone(app)).with_text(Arc::clone(&text));
    app.set_speech(speech.clone());
    crate::persona::check::init_check_rolls(app, text, Some(Arc::new(speech)));
    let music = crate::music::MusicService::from_environment();
    let tempo = crate::tempo::TempoDirector::new(Arc::clone(app), music);
    app.set_tempo(tempo);
}

/// The look studio's dev routes, and the phone's on the loopback listener, over one studio made
/// from `generator` and `text` and kept on `app` for the player listener.
pub fn router_with(
    app: Arc<AppState>,
    text: Arc<TextRuntime>,
    generator: Arc<ImageGenerator>,
) -> Router {
    let model_3d = Arc::new(
        HeroModelPipeline::from_environment(Arc::clone(&generator)).with_rig_advisor(
            crate::creation::rig_fit::rig_fit_advisor_from_environment(Arc::clone(&text)),
        ),
    );
    let expressions = Arc::new(HeroExpressionPipeline::from_environment(Arc::clone(
        &generator,
    )));
    app.set_look(Arc::new(
        LookStudio::new(generator, text)
            .with_model_3d(model_3d)
            .with_expressions(expressions),
    ));
    Router::new()
        .route(path::POSES, get(poses))
        .route(path::POSE_CANDIDATES, post(pose_candidates))
        .route(path::POSE_CHOOSE, post(pose_choose))
        .route(path::HERO, get(hero_look).post(hero))
        .route(
            path::PACK,
            post(
                |State(state): State<Arc<AppState>>, headers: HeaderMap, bytes: Bytes| {
                    phone(state, "pack", headers, bytes, pack)
                },
            ),
        )
        .route(path::REFERENCE, get(reference))
        .route(path::MODEL_3D, get(model_3d_status))
        .with_state(Arc::clone(&app))
        .merge(player_router(app))
}

#[cfg(test)]
mod tests {
    use df_playground::path::{
        PLAY_JOIN, PLAY_LOOK_DETAILS, PLAY_LOOK_LOCK, PLAY_LOOK_PACK, PLAY_LOOK_REFINE,
        PLAY_LOOK_START, SEAT_KEY_HEADER,
    };
    use df_playground::seat::wire::hex_digits;
    use df_table::identity::SeatId;

    use crate::engine::fence::{FenceUpdate, HoldKey};
    use crate::test_support::{STARTER_FILES, raw_exchange, start};

    async fn post_as(
        port: u16,
        path: &str,
        phone: &str,
        body: &str,
    ) -> (String, serde_json::Value) {
        let req = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{SEAT_KEY_HEADER}: {phone}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n\
             {body}",
            body.len()
        );
        let answer = raw_exchange(port, &req).await;
        let status = answer.split(' ').nth(1).unwrap_or("").to_owned();
        let json = answer
            .split_once("\r\n\r\n")
            .and_then(|(_, payload)| serde_json::from_str(payload).ok())
            .unwrap_or(serde_json::Value::Null);
        (status, json)
    }

    #[tokio::test]
    async fn held_seat_is_blocked_before_paid_look_ai_routes() {
        let running = start(&STARTER_FILES).await;
        let phone = hex_digits(&[212_u8; 32]);
        let join = serde_json::json!({
            "kind": "guest",
            "name": "Ann",
            "code": running.state.seats().room_code(),
        })
        .to_string();
        let (status, joined) = post_as(running.port, PLAY_JOIN, &phone, &join).await;
        assert_eq!(status, "200", "{joined}");
        let start_body =
            serde_json::json!({ "name": "Thorin", "species": "dwarf", "class": "fighter" })
                .to_string();
        let (status, started) = post_as(running.port, PLAY_LOOK_START, &phone, &start_body).await;
        assert_eq!(status, "200", "{started}");

        let engine = running.state.engine().expect("dev engine runs");
        let hold = HoldKey::SeatHeld {
            seat: SeatId::new(1),
        };
        engine
            .fence(FenceUpdate::Hold { hold })
            .await
            .expect("holds seat");

        for (path, body) in [
            (PLAY_LOOK_DETAILS, r#"{"words":"scarred cheek"}"#),
            (PLAY_LOOK_REFINE, r#"{"draft":{}}"#),
            (PLAY_LOOK_PACK, r#"{}"#),
            (PLAY_LOOK_LOCK, r#"{"draft":{}}"#),
        ] {
            let (status, payload) = post_as(running.port, path, &phone, body).await;
            assert_eq!(status, "503", "path={path} payload={payload}");
            assert_eq!(
                payload["error"]["cause"]["error"], "withheld",
                "paid look route {path} must fail before execution: {payload}"
            );
        }
    }

    #[tokio::test]
    async fn lock_is_blocked_fail_closed_when_imagegen_is_required_and_off() {
        let running = start(&STARTER_FILES).await;
        running.state.set_require_imagegen(true);
        let phone = hex_digits(&[213_u8; 32]);
        let join = serde_json::json!({
            "kind": "guest",
            "name": "Bram",
            "code": running.state.seats().room_code(),
        })
        .to_string();
        let (status, joined) = post_as(running.port, PLAY_JOIN, &phone, &join).await;
        assert_eq!(status, "200", "{joined}");
        let start_body =
            serde_json::json!({ "name": "Bram", "species": "human", "class": "fighter" })
                .to_string();
        let (status, started) = post_as(running.port, PLAY_LOOK_START, &phone, &start_body).await;
        assert_eq!(status, "200", "{started}");

        let (status, payload) =
            post_as(running.port, PLAY_LOOK_LOCK, &phone, r#"{"draft":{}}"#).await;
        assert_eq!(status, "503", "{payload}");
        assert_eq!(
            payload["message"],
            crate::imagegen::IMAGEGEN_UNAVAILABLE_MESSAGE,
            "{payload}"
        );
    }

    #[test]
    fn start_studio_initializes_check_rolls_runner() {
        let dir = tempfile::tempdir().expect("temp dir");
        let assets = dir.path().join("assets");
        let pkg = dir.path().join("pkg");
        std::fs::create_dir_all(&assets).expect("assets dir");
        std::fs::create_dir_all(&pkg).expect("pkg dir");
        let log = std::sync::Arc::new(crate::event_log::EventLog::default());
        let app = std::sync::Arc::new(crate::state::AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, std::sync::Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            crate::playground::PlaygroundFiles::new(assets, pkg),
        ));
        assert!(app.check_rolls().is_none(), "unset before start_studio");
        super::start_studio(&app);
        assert!(
            app.check_rolls().is_some(),
            "start_studio must install check_rolls for production roll support"
        );
    }

    #[tokio::test]
    async fn image_refused_route_answer_returns_422_actionable_copy_and_logs_refusal() {
        use axum::body::to_bytes;
        use axum::http::StatusCode;

        use crate::look::request::{LOOK_IMAGE_REFUSED_MESSAGE, LookError};

        let running = start(&STARTER_FILES).await;
        let response = super::answer::<serde_json::Value>(
            &running.state,
            "refine",
            Err(LookError::ImageRefused),
        );
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let body = to_bytes(response.into_body(), 16 * 1024)
            .await
            .expect("reads response body");
        let payload: serde_json::Value =
            serde_json::from_slice(&body).expect("parses JSON response");
        assert_eq!(payload["outcome"], "rejected");
        assert_eq!(payload["error"]["error"], "image_refused");
        assert_eq!(payload["message"], LOOK_IMAGE_REFUSED_MESSAGE);
        let lines: Vec<String> = running
            .state
            .log()
            .newest(64)
            .iter()
            .map(|event| event.text.clone())
            .collect();
        assert!(
            lines
                .iter()
                .any(|line| line == "LOOK refused route=refine error=image_refused"),
            "expected refusal audit line in {lines:?}"
        );
    }
}
