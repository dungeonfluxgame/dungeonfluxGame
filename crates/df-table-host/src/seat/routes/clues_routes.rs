//! Clue board actions and management routes: showing/closing clues on the TV (`show_clue`,
//! `close_clue`), dismissing/restoring/combining clues (`PLAY_SEAT_CLUES_*`), and bounded
//! background visual-evidence illustration (`seat_clue_illustrate`, `auto_illustrate_clue`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use tokio::sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore};

use df_playground::clues::ClueNote;
use df_playground::limits::{
    MAXIMUM_CAPTION_CHARACTERS, MAXIMUM_CLUE_NOTES, MAXIMUM_CLUE_PICTURES, MAXIMUM_NAME_CHARACTERS,
};
use df_playground::scene::SceneChange;
use df_playground::seat::wire::{
    ClueCombineReply, ClueCombineRequest, ClueDeleteReply, ClueDeleteRequest, ClueIllustrateReply,
    ClueIllustrateRequest, ClueRestoreReply, ClueRestoreRequest,
};

use super::helpers::{
    authenticate_seat_or_cookie, json_error_response, now_ms, read_json_or_error,
    refresh_existing_checkpoint,
};
use crate::blocking::run_blocking;
use crate::dev_http::RouteError;
use crate::imagegen::{Aspect, ImageRequest, JobState, JobView, Purpose, Started};
use crate::seat::live_state::{
    PersistedCluesState, attach_media_to_note, load_clues_state, save_clues_state,
};
use crate::seat::request::SeatError;
use crate::state::AppState;

/// Maximum visual evidence images generated per clue via the player button (`ALPHA-125`).
const MAXIMUM_GENERATED_PICTURES_PER_CLUE: usize = 3;
/// Maximum visual evidence images generated across one session (`ALPHA-125`).
const MAXIMUM_CLUE_ILLUSTRATIONS_PER_SESSION: u32 = 12;
/// Maximum concurrent clue illustration waiter tasks tracked globally.
const MAXIMUM_CONCURRENT_CLUE_ILLUSTRATIONS: usize = 4;
/// Bounded wait for a metered clue evidence illustration before giving up on board attachment.
const CLUE_ILLUSTRATE_TIMEOUT: Duration = Duration::from_secs(120);

static CLUE_ILLUSTRATE_SEMAPHORE: OnceLock<Arc<Semaphore>> = OnceLock::new();
static CLUES_STATE_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<AsyncMutex<()>>>>> = OnceLock::new();
const MAX_CLUES_STATE_LOCK_DIRS: usize = 128;

fn clues_state_lock(state: &AppState) -> Arc<AsyncMutex<()>> {
    let dir = state.seats().directory().to_path_buf();
    let locks = CLUES_STATE_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = locks.lock().unwrap_or_else(PoisonError::into_inner);
    if guard.len() >= MAX_CLUES_STATE_LOCK_DIRS && !guard.contains_key(&dir) {
        guard.retain(|_, lock| Arc::strong_count(lock) > 1);
    }
    Arc::clone(
        guard
            .entry(dir)
            .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
    )
}

type ClueRouteErr = (StatusCode, String);

/// Origin of a clue illustration render, determining the structured telemetry log prefix.
#[derive(Clone, Copy)]
enum IllustrationOrigin {
    Seat(u64),
    Auto,
}

impl IllustrationOrigin {
    fn log_stored(self, state: &AppState, clue_id: &str, media_file: &str) {
        match self {
            Self::Seat(seat) => state.record_line(format!(
                "SEAT clue illustrated seat={seat} clue={clue_id} media={media_file}"
            )),
            Self::Auto => state.record_line(format!(
                "NARRATIVE clue_auto_illustrated clue={clue_id} media={media_file}"
            )),
        }
    }

    fn log_failed(self, state: &AppState, clue_id: &str, reason: &str) {
        match self {
            Self::Seat(seat) => state.record_line(format!(
                "SEAT clue illustrate_failed seat={seat} clue={clue_id} reason={reason}"
            )),
            Self::Auto => state.record_line(format!(
                "NARRATIVE clue_auto_illustrate_failed clue={clue_id} reason={reason}"
            )),
        }
    }
}

/// The clue board and the clue shown to the table, as the shared screen draws them now.
async fn shown_clues(
    state: &AppState,
) -> Result<(Option<df_playground::clues::ClueBoard>, Option<String>), SeatError> {
    let (mut fixture, _) = crate::playground::shown_fixture(state)
        .await
        .map_err(|_| SeatError::NotApplied)?;
    state.playground().snapshot().scene.apply_to(&mut fixture);
    Ok((fixture.tv.clues, fixture.tv.shown_clue))
}

/// `SeatAction::ShowClue`: the clue `clue` of the board shown goes full screen on the TV, in place
/// of the one shown. One `SEAT clue shown seat= clue=` line.
pub(super) async fn show_clue(
    state: &AppState,
    seat: u64,
    clue: String,
) -> Result<String, SeatError> {
    let (board, _) = shown_clues(state).await?;
    let on_board = board.is_some_and(|board| board.notes.iter().any(|note| note.id == clue));
    if !on_board {
        return Err(SeatError::UnknownClue { clue });
    }
    let change = SceneChange::ShowClue { clue: clue.clone() };
    crate::playground::apply_scene_changes(state, vec![change])
        .await
        .map_err(|_| SeatError::NotApplied)?;
    state.record_line(format!("SEAT clue shown seat={seat} clue={clue}"));
    Ok(clue)
}

/// `SeatAction::CloseClue`: the clue shown to the table goes; any seat may close it. One `SEAT
/// clue closed seat= clue=` line.
pub(super) async fn close_clue(state: &AppState, seat: u64) -> Result<Option<String>, SeatError> {
    let (_, shown) = shown_clues(state).await?;
    let Some(clue) = shown else {
        return Err(SeatError::NoClueShown);
    };
    crate::playground::apply_scene_changes(state, vec![SceneChange::ClearShownClue {}])
        .await
        .map_err(|_| SeatError::NotApplied)?;
    state.record_line(format!("SEAT clue closed seat={seat} clue={clue}"));
    Ok(Some(clue))
}

/// Authenticates a seated caller for clue management endpoints.
async fn clue_route_seat(state: &Arc<AppState>, headers: &HeaderMap) -> Result<u64, ClueRouteErr> {
    authenticate_seat_or_cookie(state, headers)
        .await
        .map(|caller| caller.record.seat)
}

/// Loads the live clue notes (reconciled with persisted `clues-state.json`) and any currently
/// projected TV `shown_clue` id.
async fn load_live_clues_and_state(
    state: &Arc<AppState>,
) -> Result<(Vec<ClueNote>, Option<String>, PersistedCluesState), ClueRouteErr> {
    let (board, shown) = shown_clues(state)
        .await
        .map_err(|error| (error.status(), error.to_string()))?;
    let reader = Arc::clone(state);
    let saved = run_blocking(move || Ok::<_, ()>(load_clues_state(&reader)), ())
        .await
        .unwrap_or_default();
    let board_notes = board.map(|board| board.notes).unwrap_or_default();
    let (notes, _) = saved.reconcile_board_notes_with_policy(
        &board_notes,
        &df_roleplay_script::JournalPolicyOutput::default(),
    );
    Ok((notes, shown, saved))
}

/// Persists `clues_state` atomically, prunes `live-state.json` leads if present, pushes the live
/// clue board (and optional `shown_clue` update) to TV and phones, and wakes listeners.
async fn commit_clue_board(
    state: &Arc<AppState>,
    notes: Vec<ClueNote>,
    mut clues_state: PersistedCluesState,
    shown_update: Option<SceneChange>,
) -> Result<Vec<ClueNote>, ClueRouteErr> {
    clues_state.notes = notes.clone();
    let writer = Arc::clone(state);
    let persisted = clues_state.clone();
    let _ = run_blocking(
        move || {
            save_clues_state(&writer, &persisted);
            refresh_existing_checkpoint(&writer);
            Ok::<_, ()>(())
        },
        (),
    )
    .await;

    let mut changes = Vec::with_capacity(2);
    if notes.is_empty() {
        changes.push(SceneChange::ClearClues {});
    } else {
        changes.push(SceneChange::Clues {
            notes: notes.clone(),
        });
    }
    if let Some(update) = shown_update {
        changes.push(update);
    }
    crate::playground::apply_scene_changes(state, changes)
        .await
        .map_err(|_| {
            (
                StatusCode::CONFLICT,
                "Could not update clue board.".to_owned(),
            )
        })?;
    state.announce_change();
    Ok(notes)
}

fn clue_media_stem(clue_id: &str, ordinal: usize) -> String {
    let mut slug = String::with_capacity(24);
    for ch in clue_id.chars() {
        if slug.len() >= 24 {
            break;
        }
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if (ch == '-' || ch == '_' || ch == ' ') && !slug.ends_with('-') && !slug.is_empty()
        {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "item" } else { slug };
    let stamp = now_ms() % 1_000_000;
    format!("clue-{slug}-{ordinal}-{stamp}")
}

fn build_clue_evidence_prompt(note: &ClueNote) -> String {
    let title = crate::seat::live_state::truncate_clue_text(note.name.trim(), 120);
    let detail = crate::seat::live_state::truncate_clue_text(
        note.detail.trim(),
        crate::seat::live_state::MAXIMUM_CLUE_DETAIL_CHARS,
    );
    let subject = if detail.is_empty() {
        title
    } else {
        format!("{title} ({detail})")
    };
    format!(
        concat!(
            "Live-action 35mm forensic tabletop prop photograph of physical medieval-fantasy ",
            "evidence: {subject}. Overhead or close-up 50mm film insert shot resting on dark ",
            "weathered wood or rough linen under warm practical candlelight, natural shallow ",
            "depth of field, crisp tactile wear, wax seals, ink smudges, and period materials; ",
            "no modern objects, no hero proper names printed on signs or labels, strictly PG-13 ",
            "with no gore or explicit content. Unretouched real 35mm film photograph, NOT a ",
            "painting, illustration, concept art, digital art, anime, or 3D CGI render."
        ),
        subject = subject
    )
}

fn try_acquire_illustration_permit() -> Option<OwnedSemaphorePermit> {
    let semaphore = CLUE_ILLUSTRATE_SEMAPHORE
        .get_or_init(|| Arc::new(Semaphore::new(MAXIMUM_CONCURRENT_CLUE_ILLUSTRATIONS)));
    Arc::clone(semaphore).try_acquire_owned().ok()
}

fn spawn_illustration_watcher(
    state: &Arc<AppState>,
    clue_id: String,
    started: Started,
    origin: IllustrationOrigin,
    permit: OwnedSemaphorePermit,
) {
    let task_state = Arc::clone(state);
    tokio::spawn(async move {
        let _permit = permit;
        match tokio::time::timeout(CLUE_ILLUSTRATE_TIMEOUT, started.finished).await {
            Ok(Ok(Ok(JobView {
                state: JobState::Stored { provenance, .. },
                ..
            }))) => {
                let media_file = provenance.media_file;
                let clues_lock = clues_state_lock(&task_state);
                let _clues_guard = clues_lock.lock().await;
                let Ok((mut live_notes, _, mut saved_clues)) =
                    load_live_clues_and_state(&task_state).await
                else {
                    return;
                };
                saved_clues.images_generated = saved_clues.images_generated.saturating_add(1);
                if let Some(target) = live_notes.iter_mut().find(|note| note.id == clue_id) {
                    attach_media_to_note(target, &media_file);
                    let _ = commit_clue_board(&task_state, live_notes, saved_clues, None).await;
                    origin.log_stored(&task_state, &clue_id, &media_file);
                } else {
                    // Clue was deleted while rendering: attach to dismissed tombstone for $0 Undo
                    // without resurrecting it on the active board.
                    let _ = saved_clues.attach_media(&clue_id, &media_file);
                    let writer = Arc::clone(&task_state);
                    let _ = run_blocking(
                        move || {
                            save_clues_state(&writer, &saved_clues);
                            Ok::<_, ()>(())
                        },
                        (),
                    )
                    .await;
                }
            }
            Ok(Ok(Ok(_))) => origin.log_failed(&task_state, &clue_id, "not_stored"),
            Ok(Ok(Err(error))) => origin.log_failed(&task_state, &clue_id, error.key()),
            Ok(Err(_)) => origin.log_failed(&task_state, &clue_id, "cancelled"),
            Err(_) => origin.log_failed(&task_state, &clue_id, "timeout"),
        }
    });
}

/// `POST PLAY_SEAT_CLUES_DELETE`: removes a clue from the live TV & phone clue board, records its
/// normalized id/title + snapshot in `clues-state.json` (and prunes matching `story_leads` in
/// `live-state.json`), and broadcasts the updated board immediately (`ALPHA-126`).
pub(super) async fn seat_clue_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let seat = match clue_route_seat(&state, &headers).await {
        Ok(seat) => seat,
        Err((status, msg)) => return json_error_response(status, msg),
    };
    let req: ClueDeleteRequest = match read_json_or_error(&state, body) {
        Ok(parsed) => parsed,
        Err((status, msg)) => return json_error_response(status, msg),
    };
    let clue_id = req.clue_id.trim().to_owned();
    if clue_id.is_empty() {
        return json_error_response(StatusCode::BAD_REQUEST, "A clue id is required.");
    }
    let clues_lock = clues_state_lock(&state);
    let _clues_guard = clues_lock.lock().await;
    let (mut notes, shown, mut clues_state) = match load_live_clues_and_state(&state).await {
        Ok(loaded) => loaded,
        Err((status, msg)) => return json_error_response(status, msg),
    };
    let Some(pos) = notes.iter().position(|note| note.id == clue_id) else {
        let error = SeatError::UnknownClue { clue: clue_id };
        state.record_line(format!("SEAT refused reason={}", error.key()));
        return json_error_response(error.status(), error.to_string());
    };
    let removed = notes.remove(pos);
    clues_state.record_dismissed(removed, seat);
    let shown_update =
        (shown.as_deref() == Some(clue_id.as_str())).then_some(SceneChange::ClearShownClue {});
    let remaining = match commit_clue_board(&state, notes, clues_state, shown_update).await {
        Ok(updated) => updated.len(),
        Err((status, msg)) => return json_error_response(status, msg),
    };
    state.record_line(format!("SEAT clue deleted seat={seat} clue={clue_id}"));
    (
        StatusCode::OK,
        axum::Json(ClueDeleteReply { clue_id, remaining }),
    )
        .into_response()
}

/// `POST PLAY_SEAT_CLUES_RESTORE`: restores a previously dismissed clue from `clues-state.json`
/// with all already-generated evidence pictures intact at zero credit cost (`ALPHA-126`).
pub(super) async fn seat_clue_restore(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let seat = match clue_route_seat(&state, &headers).await {
        Ok(seat) => seat,
        Err((status, msg)) => return json_error_response(status, msg),
    };
    let req: ClueRestoreRequest = match read_json_or_error(&state, body) {
        Ok(parsed) => parsed,
        Err((status, msg)) => return json_error_response(status, msg),
    };
    let clue_id = req.clue_id.trim().to_owned();
    let clues_lock = clues_state_lock(&state);
    let _clues_guard = clues_lock.lock().await;
    let (mut notes, _, mut clues_state) = match load_live_clues_and_state(&state).await {
        Ok(loaded) => loaded,
        Err((status, msg)) => return json_error_response(status, msg),
    };
    let Some(record) = clues_state.take_dismissed(&clue_id) else {
        let error = SeatError::UnknownClue { clue: clue_id };
        state.record_line(format!("SEAT refused reason={}", error.key()));
        return json_error_response(error.status(), error.to_string());
    };
    let Some(restored) = record.snapshot else {
        let error = SeatError::UnknownClue { clue: clue_id };
        return json_error_response(error.status(), error.to_string());
    };
    if !notes.iter().any(|existing| existing.id == restored.id) && notes.len() < MAXIMUM_CLUE_NOTES
    {
        notes.push(restored.clone());
    }
    let total = match commit_clue_board(&state, notes, clues_state, None).await {
        Ok(updated) => updated.len(),
        Err((status, msg)) => return json_error_response(status, msg),
    };
    state.record_line(format!("SEAT clue restored seat={seat} clue={clue_id}"));
    (
        StatusCode::OK,
        axum::Json(ClueRestoreReply {
            clue: restored,
            total,
        }),
    )
        .into_response()
}

/// `POST PLAY_SEAT_CLUES_COMBINE`: merges 2+ active clues into one consolidated `ClueNote`
/// preserving all attached evidence pictures deduplicated and updating TV & phones (`ALPHA-135`).
pub(super) async fn seat_clue_combine(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let seat = match clue_route_seat(&state, &headers).await {
        Ok(seat) => seat,
        Err((status, msg)) => return json_error_response(status, msg),
    };
    let req: ClueCombineRequest = match read_json_or_error(&state, body) {
        Ok(parsed) => parsed,
        Err((status, msg)) => return json_error_response(status, msg),
    };
    let mut unique_ids: Vec<String> = Vec::new();
    for id in req.clue_ids {
        let trimmed = id.trim();
        if !trimmed.is_empty() && !unique_ids.iter().any(|existing| existing == trimmed) {
            unique_ids.push(trimmed.to_owned());
        }
    }
    if unique_ids.len() < 2 {
        return json_error_response(
            StatusCode::BAD_REQUEST,
            "Select at least two clues to combine.",
        );
    }
    let clues_lock = clues_state_lock(&state);
    let _clues_guard = clues_lock.lock().await;
    let (notes, shown, mut clues_state) = match load_live_clues_and_state(&state).await {
        Ok(loaded) => loaded,
        Err((status, msg)) => return json_error_response(status, msg),
    };
    let mut selected: Vec<&ClueNote> = Vec::with_capacity(unique_ids.len());
    for id in &unique_ids {
        let Some(note) = notes.iter().find(|note| &note.id == id) else {
            let error = SeatError::UnknownClue { clue: id.clone() };
            state.record_line(format!("SEAT refused reason={}", error.key()));
            return json_error_response(error.status(), error.to_string());
        };
        selected.push(note);
    }

    let primary = selected[0];
    let merged_id = primary.id.clone();
    let custom_name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let merged_name = match custom_name {
        Some(name) => crate::seat::live_state::truncate_clue_text(name, MAXIMUM_NAME_CHARACTERS),
        None => {
            let mut names: Vec<&str> = Vec::new();
            for note in &selected {
                let candidate = note.name.trim();
                if !candidate.is_empty()
                    && !names
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(candidate))
                {
                    names.push(candidate);
                }
            }
            let joined = if names.is_empty() {
                "Combined clue".to_owned()
            } else {
                names.join(" + ")
            };
            crate::seat::live_state::truncate_clue_text(&joined, MAXIMUM_NAME_CHARACTERS)
        }
    };

    let custom_detail = req
        .detail
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let merged_detail = match custom_detail {
        Some(detail) => {
            crate::seat::live_state::truncate_clue_text(detail, MAXIMUM_CAPTION_CHARACTERS)
        }
        None => {
            let combine_policy = df_roleplay_script::JournalPolicyOutput {
                max_clue_chars: MAXIMUM_CAPTION_CHARACTERS,
                ..df_roleplay_script::JournalPolicyOutput::default()
            };
            let mut merged = String::new();
            for note in &selected {
                merged = crate::seat::live_state::merge_clue_detail_with_policy(
                    &merged,
                    &note.detail,
                    &combine_policy,
                );
            }
            merged
        }
    };

    let worked_out = selected.iter().all(|note| note.worked_out);
    let mut combined_pictures: Vec<String> = Vec::new();
    for note in &selected {
        for pic in note.all_pictures() {
            if !combined_pictures.iter().any(|existing| existing == pic)
                && combined_pictures.len() <= MAXIMUM_CLUE_PICTURES
            {
                combined_pictures.push(pic.to_owned());
            }
        }
    }
    let picture = combined_pictures.first().cloned();
    let pictures: Vec<String> = combined_pictures
        .into_iter()
        .skip(1)
        .take(MAXIMUM_CLUE_PICTURES)
        .collect();

    let merged_note = ClueNote {
        id: merged_id.clone(),
        name: merged_name,
        detail: merged_detail,
        worked_out,
        picture,
        pictures,
    };

    let absorbed: Vec<String> = unique_ids
        .iter()
        .filter(|id| *id != &merged_id)
        .cloned()
        .collect();
    clues_state.record_absorbed(absorbed);

    let mut updated_notes: Vec<ClueNote> = notes
        .into_iter()
        .filter(|note| !unique_ids.iter().any(|id| id == &note.id))
        .collect();
    // Place the consolidated clue at the newest end of the board so it is immediately visible.
    updated_notes.push(merged_note.clone());

    let shown_was_merged = shown
        .as_deref()
        .is_some_and(|shown_id| unique_ids.iter().any(|id| id == shown_id));
    let shown_update = shown_was_merged.then(|| SceneChange::ShowClue {
        clue: merged_id.clone(),
    });
    let merged_count = unique_ids.len();
    let total = match commit_clue_board(&state, updated_notes, clues_state, shown_update).await {
        Ok(updated) => updated.len(),
        Err((status, msg)) => return json_error_response(status, msg),
    };
    state.record_line(format!(
        "SEAT clue combined seat={seat} clue={merged_id} count={merged_count}"
    ));
    (
        StatusCode::OK,
        axum::Json(ClueCombineReply {
            clue: merged_note,
            merged_count,
            total,
        }),
    )
        .into_response()
}

/// `POST PLAY_SEAT_CLUES_ILLUSTRATE`: starts a metered, pool-gated visual evidence render for
/// `clue_id` via `AppState::image_generator().start(...)` and attaches the stored media filename
/// asynchronously without blocking the seat response (`ALPHA-125`).
pub(super) async fn seat_clue_illustrate(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let seat = match clue_route_seat(&state, &headers).await {
        Ok(seat) => seat,
        Err((status, msg)) => return json_error_response(status, msg),
    };
    let req: ClueIllustrateRequest = match read_json_or_error(&state, body) {
        Ok(parsed) => parsed,
        Err((status, msg)) => return json_error_response(status, msg),
    };
    let clue_id = req.clue_id.trim().to_owned();
    let (notes, _, clues_state) = match load_live_clues_and_state(&state).await {
        Ok(loaded) => loaded,
        Err((status, msg)) => return json_error_response(status, msg),
    };
    let Some(note) = notes.iter().find(|note| note.id == clue_id) else {
        let error = SeatError::UnknownClue { clue: clue_id };
        state.record_line(format!("SEAT refused reason={}", error.key()));
        return json_error_response(error.status(), error.to_string());
    };
    let existing_count = note.all_pictures().len();
    if existing_count >= MAXIMUM_GENERATED_PICTURES_PER_CLUE
        || existing_count >= MAXIMUM_CLUE_PICTURES
    {
        return json_error_response(
            StatusCode::CONFLICT,
            "This clue already has the maximum visual evidence images.",
        );
    }
    if clues_state.images_generated >= MAXIMUM_CLUE_ILLUSTRATIONS_PER_SESSION {
        return json_error_response(
            StatusCode::CONFLICT,
            "Session visual evidence limit reached for this adventure.",
        );
    }
    let generator = state.image_generator();
    if !generator.generates() {
        return json_error_response(
            StatusCode::CONFLICT,
            "Visual evidence image generation is not enabled on this table.",
        );
    }
    let Some(permit) = try_acquire_illustration_permit() else {
        return json_error_response(
            StatusCode::TOO_MANY_REQUESTS,
            "Another visual evidence image is still developing. Try again shortly.",
        );
    };

    let media_stem = clue_media_stem(&clue_id, existing_count + 1);
    let media_name = format!("{media_stem}.png");
    let prompt = build_clue_evidence_prompt(note);
    let square = Aspect::new(1, 1).ok();
    let request = match ImageRequest::new(&prompt, &media_stem, Some(Purpose::Plate), square) {
        Ok(request) => request,
        Err(error) => {
            return json_error_response(StatusCode::BAD_REQUEST, error.to_string());
        }
    };
    let started = match generator.start(&state, request).await {
        Ok(started) => started,
        Err(error) => {
            state.record_line(format!(
                "SEAT clue illustrate_refused seat={seat} clue={clue_id} reason={}",
                error.key()
            ));
            return json_error_response(error.status(), error.to_string());
        }
    };

    state.record_line(format!(
        "SEAT clue illustrate_started seat={seat} clue={clue_id} media={media_name}"
    ));
    spawn_illustration_watcher(
        &state,
        clue_id.clone(),
        started,
        IllustrationOrigin::Seat(seat),
        permit,
    );

    (
        StatusCode::OK,
        axum::Json(ClueIllustrateReply {
            clue_id,
            media: media_name,
            status: "generating".to_owned(),
        }),
    )
        .into_response()
}

/// Automatically spawns a bounded, non-blocking background visual evidence render for a newly
/// discovered clue (`#26`, `#30`) using the configured `ImageGenerator` backend (`codex-cli`),
/// sharing the same concurrency and session limits as `POST PLAY_SEAT_CLUES_ILLUSTRATE`.
/// Silently skips when image generation is disabled, the clue already has a picture, the session
/// illustration cap is reached, or concurrency is full.
pub(crate) async fn auto_illustrate_clue(state: &Arc<AppState>, note: ClueNote) {
    if !note.all_pictures().is_empty() {
        return;
    }
    let generator = state.image_generator();
    if !generator.generates() {
        return;
    }
    let reader = Arc::clone(state);
    let clues_state = run_blocking(move || Ok::<_, ()>(load_clues_state(&reader)), ())
        .await
        .unwrap_or_default();
    if clues_state.images_generated >= MAXIMUM_CLUE_ILLUSTRATIONS_PER_SESSION {
        return;
    }
    let Some(permit) = try_acquire_illustration_permit() else {
        return;
    };

    let clue_id = note.id.trim().to_owned();
    if clue_id.is_empty() {
        return;
    }
    let media_stem = clue_media_stem(&clue_id, 1);
    let media_name = format!("{media_stem}.png");
    let prompt = build_clue_evidence_prompt(&note);
    let square = Aspect::new(1, 1).ok();
    let Ok(request) = ImageRequest::new(&prompt, &media_stem, Some(Purpose::Plate), square) else {
        return;
    };
    let started = match generator.start(state, request).await {
        Ok(started) => started,
        Err(error) => {
            state.record_line(format!(
                "NARRATIVE clue_auto_illustrate_skipped clue={clue_id} reason={}",
                error.key()
            ));
            return;
        }
    };

    state.record_line(format!(
        "NARRATIVE clue_auto_illustrate_started clue={clue_id} media={media_name}"
    ));
    spawn_illustration_watcher(state, clue_id, started, IllustrationOrigin::Auto, permit);
}
