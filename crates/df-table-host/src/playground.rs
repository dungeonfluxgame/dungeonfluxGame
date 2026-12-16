//! The playground's routes: what it shows, the live scene, and the fixture commands.
//!
//! The playground (`crates/df-playground`) is a browser page that draws the shared screen and a
//! phone from fixture files. This module owns the routes that change what it shows and tells the
//! pages when anything changed. Its files are served by `files`, what it shows is kept by
//! `controls_state`, the pages that are open by `clients`, and the audit lines are written by
//! `audit`. It never reads the canvas except for the names on the stage, and never interprets a
//! file but a fixture it is about to show or write.
//!
//! A GET never changes anything. When a fixture file is written or removed, and at startup, the
//! host reconciles what is shown with the files, as a recorded change that wakes the pages.
//!
//! Every refusal a route makes of a change is one `PLAYGROUND reject cause=.. reason=..` line with
//! closed words only; a change of the controls also names who asked (`source=page|cli client=..`,
//! from the `X-Df-Client` header). A scene or fixture body larger than the request limit is
//! refused by the body reader before the route runs, so only its `HTTP served status=413` line
//! records it; the controls routes read their body themselves and write `reason=too_large`.

mod audit;
pub(crate) mod clients;
mod controls_state;
pub mod encoding;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod files;
#[cfg(not(feature = "dev-surfaces"))]
pub mod package;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod request;
#[cfg(test)]
mod request_tests;
mod settings;

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
#[cfg(feature = "dev-surfaces")]
use axum::extract::rejection::BytesRejection;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
#[cfg(feature = "dev-surfaces")]
use axum::routing::post;
use axum::{Json, Router};

use df_playground::controls::{ControlsChange, ControlsReply};
use df_playground::fixture::{ElementSource, Fixture, FixtureError};
use df_playground::scene::{ImageSlot, SceneChange};
use df_table::event::RejectionCause;
use df_types::saturating_millis;

pub use self::audit::ChangeSource;
pub(crate) use self::audit::{ChangeOrigin, playground_line};
use self::audit::{controls_pairs, file_reject_line, reject_line, scene_line};
pub use self::clients::{ClientNameError, ClientTimelineReply, ClientsError, check_client_name};
pub use self::controls_state::{
    ControlsChangeError, ControlsRefusal, PlaygroundState, SceneChangeError,
};
pub(crate) use self::files::spawn_files_watch;
use self::files::{FIXTURE_DIRECTORY, FIXTURE_EXTENSIONS, current_fixture_names};
pub use self::files::{
    FileError, PlaygroundFiles, ServedFileKind, content_type, fixture_names, is_plain_file_name,
    read_file, revision,
};
pub(crate) use self::request::{ChangeReply, PlaygroundChangeError};
use crate::blocking::run_blocking;
use crate::dev_http::{BodyError, parse_body, read_body, reply};
use crate::limits::MAXIMUM_FIXTURE_NAME_LENGTH;
use crate::media_library::{media_directory, media_entries, media_problem};
use crate::state::AppState;
use crate::wire::{Changed, ControlsBatch, FixtureRemove, FixtureWrite, path};

/// The answer to a change of the playground's files: the playground's revision after it, or why it
/// was refused.
pub(crate) fn answer_change(
    state: &AppState,
    result: Result<(), PlaygroundChangeError>,
) -> Response {
    reply(result.map(|()| Changed {
        revision: state.playground().revision(),
        notices: Vec::new(),
    }))
}

/// The refusal of a file a read route could not serve.
pub(crate) fn refuse_file(error: FileError) -> Response {
    reply::<(), _>(Err(PlaygroundChangeError::from(error)))
}

/// Why a fixture name is not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixtureNameError {
    name: String,
}

impl fmt::Display for FixtureNameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            concat!(
                "'{}' is not a fixture name: use letters, digits, '_', '-' and '.', ",
                "up to {} characters"
            ),
            self.name, MAXIMUM_FIXTURE_NAME_LENGTH
        )
    }
}

/// `tavern` and `tavern.json` both name the file `tavern.json`. Anything that could leave the
/// fixture directory, or is not a plain name, is refused.
pub fn fixture_file_name(name: &str) -> Result<String, FixtureNameError> {
    let file_name = if name.ends_with(".json") {
        name.to_owned()
    } else {
        format!("{name}.json")
    };
    let stem = file_name.trim_end_matches(".json");
    if stem.is_empty()
        || file_name.len() > MAXIMUM_FIXTURE_NAME_LENGTH
        || !is_plain_file_name(&file_name)
    {
        return Err(FixtureNameError {
            name: name.to_owned(),
        });
    }
    Ok(file_name)
}

/// Replaces what is shown with the first fixture when the chosen one is gone (or none was chosen
/// and one exists), records the change as `PLAYGROUND reconcile fixture=.. revision=..` and
/// announces it.
pub(crate) fn reconcile_fixtures(state: &AppState) -> Result<Option<ControlsReply>, FileError> {
    let names = fixture_names(state.playground().files())?;
    // The line is written with the playground's lock held, so it is in revision order.
    let reconciled = state.playground().reconcile(&names, |reply| {
        state.record_line(playground_line(
            "reconcile",
            &[
                (
                    "fixture",
                    reply
                        .controls
                        .fixture
                        .clone()
                        .unwrap_or_else(|| "none".to_owned()),
                ),
                ("revision", reply.revision.to_string()),
            ],
        ));
    });
    if reconciled.is_some() {
        state.announce_change();
    }
    Ok(reconciled)
}

/// `reconcile_fixtures` off the async threads. A directory that cannot be read is refused with
/// its reason, so the write that came before it still shows the problem.
async fn reconcile_after_files_changed(state: &Arc<AppState>) -> Result<(), FileError> {
    state.playground().fixture_files_changed();
    let worker = Arc::clone(state);
    run_blocking(move || reconcile_fixtures(&worker), FileError::Stopped)
        .await
        .map(|_| ())
}

#[cfg(feature = "dev-surfaces")]
/// What the playground shows now: the same snapshot the frame carries. A read changes nothing.
async fn controls_json(State(state): State<Arc<AppState>>) -> Json<ControlsReply> {
    Json(state.party_with_sheets(state.playground().snapshot()).await)
}

/// Reads the fixture names in the changes as file names, so `tavern` means `tavern.json`.
fn with_fixture_files(
    changes: Vec<ControlsChange>,
) -> Result<Vec<ControlsChange>, FixtureNameError> {
    changes
        .into_iter()
        .map(|change| match change {
            ControlsChange::Fixture(name) => fixture_file_name(&name).map(ControlsChange::Fixture),
            other => Ok(other),
        })
        .collect()
}

/// Records the refusal of a body that is not the change a route reads.
pub(crate) fn reject_change_body(state: &AppState, error: BodyError) -> PlaygroundChangeError {
    state.record_line(reject_line(
        RejectionCause::MalformedRequest,
        &[("reason", error.cause.key().to_owned())],
    ));
    PlaygroundChangeError::InvalidBody(error)
}

/// Records why a change of the controls was refused, with who asked, and gives the route's error.
/// Every refusal of a change of the controls goes through here, so each writes one line.
fn refuse_controls(
    state: &AppState,
    origin: &ChangeOrigin,
    cause: RejectionCause,
    reason: &'static str,
    error: impl Into<PlaygroundChangeError>,
) -> PlaygroundChangeError {
    let mut pairs = vec![("reason", reason.to_owned())];
    pairs.extend(origin.pairs());
    state.record_line(reject_line(cause, &pairs));
    error.into()
}

#[cfg(feature = "dev-surfaces")]
/// The change of the controls in a body, or its refusal (recorded): a body too large or broken
/// off, or one that is not the JSON the route reads.
fn read_controls_body<T: serde::de::DeserializeOwned>(
    state: &AppState,
    origin: &ChangeOrigin,
    body: Result<Bytes, BytesRejection>,
) -> Result<T, PlaygroundChangeError> {
    read_body::<T>(body).map_err(|error| {
        let reason = error.cause.key();
        refuse_controls(
            state,
            origin,
            RejectionCause::MalformedRequest,
            reason,
            error,
        )
    })
}

/// Applies the changes together or not at all. A change that counts writes one `PLAYGROUND set`
/// line naming each part and who asked, with the playground's lock held so the log is in revision
/// order; one that alters nothing writes none; a refusal writes a reject line with its reason.
async fn apply_controls(
    state: &Arc<AppState>,
    origin: &ChangeOrigin,
    changes: Vec<ControlsChange>,
) -> Result<ControlsReply, PlaygroundChangeError> {
    let invalid = RejectionCause::InvalidValue;
    let changes = with_fixture_files(changes)
        .map_err(|error| refuse_controls(state, origin, invalid, "invalid_fixture_name", error))?;
    // The generation is read before the names: a fixture written or removed after this makes the
    // choice of a fixture refuse as changed instead of applying to a list that is out of date.
    let generation = state.playground().generation();
    let names = current_fixture_names(state.playground().files().clone())
        .await
        .map_err(|error| {
            state.record_line(file_reject_line(error.key(), &origin.pairs()));
            PlaygroundChangeError::from(error)
        })?;
    let before = state.playground().snapshot().controls;
    let reply = state
        .playground()
        .change_all(changes.clone(), &names, generation, |reply| {
            let mut pairs = controls_pairs(&changes);
            pairs.push(("revision", reply.revision.to_string()));
            pairs.extend(origin.pairs());
            state.record_line(playground_line("set", &pairs));
        })
        .map_err(|refusal| refuse_controls(state, origin, invalid, refusal.key(), refusal))?;
    // The pages follow the frames only: a change wakes them at once, even one made in the middle
    // of a long request (a check that sets the roll card, reads the result and clears it).
    state.announce_change();
    // The change is applied either way; a switch that could not be saved is said, not hidden.
    if settings::is_remembered_change(&before, &reply.controls) {
        settings::save(state).await?;
    }
    #[cfg(feature = "dev-surfaces")]
    if before.fixture != reply.controls.fixture
        && let Some(fixture_name) = reply.controls.fixture.clone()
    {
        spawn_fixture_battle_controller_sync(Arc::clone(state), fixture_name);
    }
    // The page takes this answer as its controls, as it takes a frame's: the party's heroes carry
    // the same numbers and pictures (a switch of the devices must not draw a bare card).
    Ok(state.party_with_sheets(reply).await)
}

#[cfg(feature = "dev-surfaces")]
async fn sync_fixture_battle_controller(state: &Arc<AppState>, fixture_name: String) {
    let Ok(fixture) = read_fixture(state.playground().files(), fixture_name).await else {
        return;
    };
    if let Some(battle) = fixture.tv.active_battle {
        let _ = crate::battle_session::view_control::activate_battle_view_session(
            state, &battle, true, false,
        )
        .await;
    } else if state.battle_session().status().active {
        crate::battle_session::view_control::deactivate_battle_view_session(state).await;
    }
}

#[cfg(feature = "dev-surfaces")]
fn spawn_fixture_battle_controller_sync(state: Arc<AppState>, fixture_name: String) {
    tokio::spawn(async move {
        sync_fixture_battle_controller(&state, fixture_name).await;
    });
}

/// Applies a batch of playground control changes on behalf of internal host services (such as
/// Lua battle-view transitions).
pub(crate) async fn apply_controls_internal(
    state: &Arc<AppState>,
    changes: Vec<ControlsChange>,
) -> Result<ControlsReply, PlaygroundChangeError> {
    apply_controls(state, &ChangeOrigin::default(), changes).await
}

/// Shows the fixture `name` for the host itself (the TV lobby's clean screen) through the one
/// change path of the controls. The fixture is not one of the remembered switches
/// (`settings::StoredSettings`), so the owner's saved choices stay as they are. One `PLAYGROUND
/// fixture shown name= by=host persisted=no` line, beside the change's own.
pub(crate) async fn go_fixture(
    state: &Arc<AppState>,
    name: &str,
) -> Result<ControlsReply, PlaygroundChangeError> {
    let change = ControlsChange::Fixture(name.to_owned());
    let reply = apply_controls(state, &ChangeOrigin::default(), vec![change]).await?;
    state.record_line(format!(
        "PLAYGROUND fixture shown name={name} by=host persisted=no"
    ));
    Ok(reply)
}

#[cfg(feature = "dev-surfaces")]
async fn change_controls(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let origin = ChangeOrigin::from_headers(&headers);
    let result = match read_controls_body::<ControlsChange>(&state, &origin, body) {
        Ok(change) => apply_controls(&state, &origin, vec![change]).await,
        Err(error) => Err(error),
    };
    reply(result)
}

#[cfg(feature = "dev-surfaces")]
/// Several changes of the controls as one: all are applied, or none is.
async fn change_controls_batch(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let origin = ChangeOrigin::from_headers(&headers);
    let result = match read_controls_body::<ControlsBatch>(&state, &origin, body) {
        Ok(batch) => apply_controls(&state, &origin, batch.changes).await,
        Err(error) => Err(error),
    };
    reply(result)
}

/// The sentence for a fixture file whose text does not read as a fixture.
fn fixture_text_problem(file_name: &str, error: &FixtureError) -> String {
    format!(
        "{file_name}, line {}, column {}: {}",
        error.line, error.column, error.message
    )
}

/// Reads and checks the fixture `name`, on the blocking pool. The production host reads the
/// verified package's copy, the one the phone is served; a development host reads the file.
async fn read_fixture(files: &PlaygroundFiles, name: String) -> Result<Fixture, SceneApplyError> {
    #[cfg(feature = "dev-surfaces")]
    let bytes = {
        let directory = files.assets().join(FIXTURE_DIRECTORY);
        let read_name = name.clone();
        run_blocking(
            move || read_file(&directory, &read_name, &FIXTURE_EXTENSIONS),
            FileError::Stopped,
        )
        .await?
    };
    #[cfg(not(feature = "dev-surfaces"))]
    let bytes = files.verified_fixture(&name).ok_or(FileError::NotFound)?;
    Fixture::parse(&String::from_utf8_lossy(&bytes)).map_err(|error| SceneApplyError {
        status: StatusCode::BAD_REQUEST,
        message: fixture_text_problem(&name, &error),
    })
}

/// The ids of the elements on the stage a scene change would be drawn on, and the camera targets
/// of the named characters of the layout of the backdrop the page shows (`region:<label>[:<shot>]`,
/// `locate::shown_backdrop`).
async fn stage_ids(state: &AppState, base: &Fixture) -> Vec<String> {
    let mut ids: Vec<String> = match &base.tv.elements {
        ElementSource::Inline(items) => items.iter().map(|item| item.id.clone()).collect(),
        ElementSource::Live(_) => state
            .canvas()
            .elements()
            .map(|element| element.id.to_string())
            .collect(),
    };
    // A stored layout that does not read or is stale is not drawn by the page either
    // (`attach_layout` leaves it off), so it has no targets; `media locate show` says why.
    let shown = crate::locate::shown_backdrop(state, base).await;
    if let Ok(Some(crate::locate::ShownBackdrop {
        layout: Some(layout),
        ..
    })) = shown
    {
        ids.extend(
            df_scene_layout::region_targets(&layout)
                .into_iter()
                .map(|(id, _)| id),
        );
    }
    ids
}

/// Why a scene change was not applied: the status a route answers with, and the words.
///
/// Transitional: the Director builds and reads its two fields, so it stays a struct until the
/// Director moves onto a typed error; inside this module it is built only from typed sources.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SceneApplyError {
    pub(crate) status: StatusCode,
    pub(crate) message: String,
}

impl From<FileError> for SceneApplyError {
    fn from(error: FileError) -> Self {
        Self {
            status: error.status(),
            message: error.to_string(),
        }
    }
}

/// Records the refusal of a scene change that is the caller's mistake.
fn refuse_scene_change(state: &AppState, reason: &'static str, message: String) -> SceneApplyError {
    state.record_line(reject_line(
        RejectionCause::InvalidValue,
        &[("reason", reason.to_owned())],
    ));
    SceneApplyError {
        status: StatusCode::BAD_REQUEST,
        message,
    }
}

/// Why the fixture the live scene is drawn on could not be had.
enum ShownFixtureError {
    /// No fixture is shown.
    NoneShown,
    /// The fixture `name` is shown, and its file does not read as a fixture.
    Unreadable {
        name: String,
        error: SceneApplyError,
    },
}

impl From<ShownFixtureError> for SceneApplyError {
    fn from(error: ShownFixtureError) -> Self {
        match error {
            ShownFixtureError::NoneShown => Self {
                status: StatusCode::BAD_REQUEST,
                message: "no fixture is shown; write one with `fixture write` first".to_owned(),
            },
            ShownFixtureError::Unreadable { error, .. } => error,
        }
    }
}

/// Reads the fixture the live scene is drawn on, with the generation it was read at and its name.
async fn read_shown_fixture(state: &AppState) -> Result<(Fixture, u64, String), ShownFixtureError> {
    let Some((name, generation)) = state.playground().scene_target() else {
        return Err(ShownFixtureError::NoneShown);
    };
    match read_fixture(state.playground().files(), name.clone()).await {
        Ok(base) => Ok((base, generation, name)),
        Err(error) => Err(ShownFixtureError::Unreadable { name, error }),
    }
}

/// Reads the fixture the live scene is drawn on, with the generation it was read at.
pub(crate) async fn shown_fixture(state: &AppState) -> Result<(Fixture, u64), SceneApplyError> {
    let (base, generation, _) = read_shown_fixture(state).await?;
    Ok((base, generation))
}

/// Records why a scene change found no fixture to draw on.
fn record_shown_fixture_refusal(state: &AppState, error: &ShownFixtureError) {
    state.record_line(match error {
        ShownFixtureError::NoneShown => reject_line(
            RejectionCause::InvalidValue,
            &[("reason", "no_fixture_shown".to_owned())],
        ),
        ShownFixtureError::Unreadable { name, .. } => {
            file_reject_line("fixture_unreadable", &[("fixture", name.clone())])
        }
    });
}

/// The ids of the elements on the stage the live scene is drawn on now.
pub(crate) async fn current_stage_ids(state: &AppState) -> Result<Vec<String>, SceneApplyError> {
    let (base, _) = shown_fixture(state).await?;
    Ok(stage_ids(state, &base).await)
}

/// Applies one change to the live scene, checked against the media library and the stage, and
/// records it. This is the one path of `POST /dev/playground/scene` and of the Director, so a
/// dev verb and the engine make a camera move with the same checks and the same audit line, and
/// every refusal of it, here, writes one reject line.
pub(crate) async fn apply_scene_change(
    state: &AppState,
    change: SceneChange,
) -> Result<ControlsReply, SceneApplyError> {
    apply_scene_changes(state, vec![change]).await
}

/// Whether `change` references any media library file checked by [`media_problem`].
fn needs_media_check(change: &SceneChange) -> bool {
    match change {
        SceneChange::Image { .. } | SceneChange::Music { .. } | SceneChange::Sound { .. } => true,
        SceneChange::Clues { notes } => notes.iter().any(|note| note.picture.is_some()),
        SceneChange::SeatSet { portrait, .. } => portrait.set_value().is_some(),
        SceneChange::Screen { edit } => !edit.media_names().is_empty(),
        SceneChange::Home { edit } => !edit.media_names().is_empty(),
        _ => false,
    }
}

/// Whether `change` targets a stage element checked by [`camera_problem`].
fn needs_stage_check(change: &SceneChange) -> bool {
    matches!(
        change,
        SceneChange::Camera {
            target: Some(_),
            ..
        }
    )
}

/// O(1) readability probe for the media directory when a scene change names no media files:
/// avoids enumerating and stating every file in `media/` while preserving `media_unreadable`
/// errors when the directory is corrupted or inaccessible.
fn verify_media_directory(directory: &std::path::Path) -> Result<(), FileError> {
    match std::fs::read_dir(directory) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Applies `changes` to the live scene as one numbered change, each checked as
/// `apply_scene_change` checks it: a line's speaking cue and its sound start in the same
/// revision. If any is refused none is applied. Each applied change writes its audit line.
pub(crate) async fn apply_scene_changes(
    state: &AppState,
    changes: Vec<SceneChange>,
) -> Result<ControlsReply, SceneApplyError> {
    let (base, generation, fixture) = match read_shown_fixture(state).await {
        Ok(shown) => shown,
        Err(error) => {
            record_shown_fixture_refusal(state, &error);
            return Err(error.into());
        }
    };
    let mut changes_with_layout = Vec::with_capacity(changes.len());
    for change in changes {
        changes_with_layout.push(with_backdrop_layout(state, change).await);
    }
    let changes = changes_with_layout;
    let check_media = changes.iter().any(needs_media_check);
    let check_stage = changes.iter().any(needs_stage_check);
    let media_directory = media_directory(state.playground().files());
    let library = if check_media {
        run_blocking(move || media_entries(&media_directory), FileError::Stopped)
            .await
            .map_err(|error| {
                state.record_line(file_reject_line(
                    "media_unreadable",
                    &[("fixture", fixture.clone())],
                ));
                SceneApplyError::from(error)
            })?
    } else {
        run_blocking(
            move || verify_media_directory(&media_directory),
            FileError::Stopped,
        )
        .await
        .map_err(|error| {
            state.record_line(file_reject_line(
                "media_unreadable",
                &[("fixture", fixture.clone())],
            ));
            SceneApplyError::from(error)
        })?;
        Vec::new()
    };
    let stage = if check_stage {
        stage_ids(state, &base).await
    } else {
        Vec::new()
    };
    if check_media || check_stage {
        for change in &changes {
            if check_media && let Some(message) = media_problem(change, &library) {
                return Err(refuse_scene_change(state, "no_such_media", message));
            }
            if check_stage && let Some(message) = camera_problem(change, &stage) {
                return Err(refuse_scene_change(state, "no_such_element", message));
            }
        }
    }
    #[cfg(feature = "dev-surfaces")]
    let shown_backdrops: Vec<String> = changes
        .iter()
        .filter_map(|change| match change {
            SceneChange::Image {
                slot: ImageSlot::TvBackdrop,
                media,
                ..
            } => Some(media.clone()),
            _ => None,
        })
        .collect();
    // The changes are applied only if the fixture is still the one they were checked against.
    let (reply, changed) = state
        .playground()
        .change_scenes_tracking(changes, &base, generation, |reply, applied| {
            for change in applied {
                state.record_line(scene_line(change, &reply.scene, reply.revision));
            }
        })
        .map_err(|refusal| {
            state.record_line(reject_line(
                RejectionCause::InvalidValue,
                &[("reason", refusal.key().to_owned())],
            ));
            SceneApplyError {
                status: refusal.status(),
                message: refusal.to_string(),
            }
        })?;
    if changed {
        // The pages follow the frames only: a change wakes them at once, even one made in the
        // middle of a long request (a check sets the roll card, reads the result and clears it).
        state.announce_change();
    }
    #[cfg(feature = "dev-surfaces")]
    for place in shown_backdrops {
        crate::fixture_host::note(crate::fixture_host::barrier::Barrier::PositionShown { place });
    }
    Ok(reply)
}

#[cfg(feature = "dev-surfaces")]
async fn change_scene(State(state): State<Arc<AppState>>, body: Bytes) -> Response {
    let result = match parse_body::<SceneChange>(&body) {
        Ok(change) => {
            let character_spoke = matches!(change, SceneChange::Caption { .. });
            let applied = apply_scene_change(&state, change)
                .await
                .map_err(PlaygroundChangeError::from);
            if applied.is_ok() && character_spoke {
                state.on_character_speaking();
            }
            applied
        }
        Err(error) => Err(reject_change_body(&state, error)),
    };
    reply(result)
}

/// Why a camera move cannot be made with the elements on the stage, or `None` when it can: the
/// camera looks at an element that is there, and the message names the ones that are.
pub fn camera_problem(change: &SceneChange, stage_ids: &[String]) -> Option<String> {
    let SceneChange::Camera {
        target: Some(target),
        ..
    } = change
    else {
        return None;
    };
    if stage_ids.contains(target) {
        return None;
    }
    Some(if stage_ids.is_empty() {
        format!("there is no element '{target}' on the stage: the stage is empty")
    } else {
        format!(
            "there is no element '{target}' on the stage; the elements are: {}",
            stage_ids.join(", ")
        )
    })
}

#[cfg(feature = "dev-surfaces")]
/// Pulls the camera back to the whole stage if it looks at one of the elements in `gone`
/// (despawned or cleared), as a recorded change: `PLAYGROUND camera_wide reason=target_gone
/// element=.. over=0 serial=.. revision=..`, and announces it.
pub(crate) fn release_camera_from(state: &AppState, gone: &[String]) {
    let released = state
        .playground()
        .release_camera_from(gone, |reply, element| {
            let serial = reply.scene.camera_count;
            state.record_line(playground_line(
                "camera_wide",
                &[
                    ("reason", "target_gone".to_owned()),
                    ("element", element.to_owned()),
                    ("over", "0".to_owned()),
                    ("serial", serial.to_string()),
                    ("revision", reply.revision.to_string()),
                ],
            ));
        });
    if released.is_some() {
        state.announce_change();
    }
}

/// Writes `text` to `directory/file_name` whole, through a temporary file of its own.
fn write_fixture_file(directory: &Path, file_name: &str, text: &str) -> Result<(), FileError> {
    crate::atomic_file::write_atomically(directory, file_name, text.as_bytes())
        .map_err(FileError::from)
}

/// Records a fixture name that is not one (the name itself is not written) and gives its refusal.
fn refuse_fixture_name(state: &AppState, error: FixtureNameError) -> PlaygroundChangeError {
    state.record_line(reject_line(
        RejectionCause::InvalidValue,
        &[
            ("reason", "invalid_fixture_name".to_owned()),
            ("fixture", "-".to_owned()),
        ],
    ));
    error.into()
}

/// Records a fixture file that could not be written, removed or listed and gives its refusal.
fn refuse_fixture_file(
    state: &AppState,
    file_name: &str,
    error: FileError,
) -> PlaygroundChangeError {
    state.record_line(file_reject_line(
        error.key(),
        &[("fixture", file_name.to_owned())],
    ));
    error.into()
}

async fn write_fixture(State(state): State<Arc<AppState>>, body: Bytes) -> Response {
    let result = write_fixture_body(&state, &body).await;
    answer_change(&state, result)
}

/// Checks and writes the fixture a body names, then reconciles the playground with its files.
async fn write_fixture_body(
    state: &Arc<AppState>,
    body: &[u8],
) -> Result<(), PlaygroundChangeError> {
    let started = tokio::time::Instant::now();
    let request: FixtureWrite =
        parse_body(body).map_err(|error| reject_change_body(state, error))?;
    let file_name =
        fixture_file_name(&request.name).map_err(|error| refuse_fixture_name(state, error))?;
    if let Err(error) = Fixture::parse(&request.text) {
        state.record_line(reject_line(
            RejectionCause::InvalidValue,
            &[
                ("reason", "invalid_fixture_text".to_owned()),
                ("fixture", file_name.clone()),
            ],
        ));
        return Err(PlaygroundChangeError::InvalidChange {
            detail: fixture_text_problem(&file_name, &error),
        });
    }
    let directory = state.playground().files().assets().join(FIXTURE_DIRECTORY);
    let bytes = request.text.len();
    let name = file_name.clone();
    run_blocking(
        move || write_fixture_file(&directory, &name, &request.text),
        FileError::Stopped,
    )
    .await
    .map_err(|error| refuse_fixture_file(state, &file_name, error))?;
    let duration_ms = saturating_millis(started.elapsed());
    state.record_line(playground_line(
        "fixture_write",
        &[
            ("name", file_name.clone()),
            ("bytes", bytes.to_string()),
            ("duration_ms", duration_ms.to_string()),
        ],
    ));
    reconcile_after_files_changed(state)
        .await
        .map_err(|error| refuse_fixture_file(state, &file_name, error))
}

#[cfg(feature = "dev-surfaces")]
async fn remove_fixture(State(state): State<Arc<AppState>>, body: Bytes) -> Response {
    let result = remove_fixture_body(&state, &body).await;
    answer_change(&state, result)
}

#[cfg(feature = "dev-surfaces")]
/// Removes the fixture a body names, then reconciles the playground with its files.
async fn remove_fixture_body(
    state: &Arc<AppState>,
    body: &[u8],
) -> Result<(), PlaygroundChangeError> {
    let request: FixtureRemove =
        parse_body(body).map_err(|error| reject_change_body(state, error))?;
    let file_name =
        fixture_file_name(&request.name).map_err(|error| refuse_fixture_name(state, error))?;
    let fixture_path = state
        .playground()
        .files()
        .assets()
        .join(FIXTURE_DIRECTORY)
        .join(&file_name);
    let removed = run_blocking(
        move || std::fs::remove_file(fixture_path).map_err(FileError::from),
        FileError::Stopped,
    )
    .await;
    match removed {
        Ok(()) => {}
        Err(FileError::NotFound) => {
            state.record_line(reject_line(
                RejectionCause::InvalidValue,
                &[
                    ("reason", "no_such_fixture".to_owned()),
                    ("fixture", file_name.clone()),
                ],
            ));
            return Err(PlaygroundChangeError::InvalidChange {
                detail: format!("there is no fixture '{file_name}'"),
            });
        }
        Err(error) => return Err(refuse_fixture_file(state, &file_name, error)),
    }
    state.record_line(playground_line(
        "fixture_remove",
        &[("name", file_name.clone())],
    ));
    reconcile_after_files_changed(state)
        .await
        .map_err(|error| refuse_fixture_file(state, &file_name, error))
}

#[cfg(feature = "dev-surfaces")]
/// The playground's routes: its files, what it is showing, and the fixture commands. The page
/// reads the canvas from the host's own `/canvas.json`. The TV and phone pages are served here
/// too; the `/playground` dev studio page is mounted only when `dev_playground` is true.
pub fn router(state: Arc<AppState>) -> Router {
    router_with_playground(state, true)
}

#[cfg(feature = "dev-surfaces")]
/// Serves `GET /playground` after applying any recognized Playground Studio control query
/// parameters (`?fixture=...&device=...&aspect=16:9&res=1080p&...`). Malformed or unknown
/// parameter values never block loading the page.
async fn playground_page(State(state): State<Arc<AppState>>, uri: axum::http::Uri) -> Response {
    if let Some(query) = uri.query()
        && !query.is_empty()
    {
        let changes = df_playground::controls::parse_controls_query(query);
        if !changes.is_empty() {
            let origin = ChangeOrigin::default();
            if apply_controls(&state, &origin, changes.clone())
                .await
                .is_err()
            {
                // Apply each valid parameter individually so one invalid fixture name cannot block
                // other valid query parameters on the same URL.
                for change in changes {
                    let _ = apply_controls(&state, &origin, vec![change]).await;
                }
            }
        }
    }
    if let Some(fixture_name) = state.playground().snapshot().controls.fixture {
        sync_fixture_battle_controller(&state, fixture_name).await;
    }
    let display_cookie = format!(
        "{}={}; Path=/; HttpOnly; SameSite=Strict",
        crate::state::DISPLAY_TOKEN_COOKIE,
        state.display_token()
    );
    let mut response = files::page(State(state)).await;
    if let Ok(value) = axum::http::HeaderValue::from_str(&display_cookie) {
        response
            .headers_mut()
            .append(axum::http::header::SET_COOKIE, value);
    }
    response
}

#[cfg(feature = "dev-surfaces")]
async fn dev_tv_page(State(state): State<Arc<AppState>>) -> Response {
    let display_cookie = format!(
        "{}={}; Path=/; HttpOnly; SameSite=Strict",
        crate::state::DISPLAY_TOKEN_COOKIE,
        state.display_token()
    );
    let mut response = files::page(State(state)).await;
    if let Ok(value) = axum::http::HeaderValue::from_str(&display_cookie) {
        response
            .headers_mut()
            .append(axum::http::header::SET_COOKIE, value);
    }
    response
}

#[cfg(feature = "dev-surfaces")]
/// Like [`router`], with the `/playground` dev studio page toggled by `dev_playground`.
pub fn router_with_playground(state: Arc<AppState>, dev_playground: bool) -> Router {
    let routes = Router::new()
        .route(df_playground::path::TV, get(dev_tv_page))
        .route(df_playground::path::PLAY, get(files::page))
        .route(path::PLAYGROUND_THEME, get(files::theme))
        .route(path::PLAYGROUND_BOOT, get(files::boot))
        .route(path::PLAYGROUND_REVISION, get(files::revision_text))
        .route(path::PLAYGROUND_FIXTURE_LIST, get(files::fixture_list))
        .route(path::PLAYGROUND_FIXTURE, get(files::fixture))
        .route(path::PLAYGROUND_DICE_FILE, get(files::dice))
        .route(path::PLAYGROUND_PACKAGE_FILE, get(files::package_file))
        .route(path::PLAYGROUND_CONTROLS, get(controls_json))
        .route(path::DEV_PLAYGROUND_CONTROLS, post(change_controls))
        .route(
            path::DEV_PLAYGROUND_CONTROLS_BATCH,
            post(change_controls_batch),
        )
        .route(path::DEV_PLAYGROUND_SCENE, post(change_scene))
        .route(path::PLAYGROUND_CAPABILITIES, get(capabilities))
        .route(path::PLAYGROUND_CLIENTS, get(clients::clients_json))
        .route(path::DEV_CLIENT_REPORT, post(clients::receive_report))
        .route(
            df_playground::path::CLIENT_TIMELINE,
            get(clients::timeline_json),
        )
        .route(path::DEV_FIXTURE_WRITE, post(write_fixture))
        .route(path::DEV_FIXTURE_REMOVE, post(remove_fixture));
    let routes = if dev_playground {
        routes
            .route(path::PLAYGROUND, get(playground_page))
            .route(path::PLAYGROUND_SLASH, get(playground_page))
    } else {
        routes
    };
    routes.with_state(state)
}

/// Writes the `CLIENT gone` lines of the pages forgotten and the quiet lines of the phones gone
/// quiet since the open pages were last looked at (the player listener's watch).
pub(crate) fn sweep_clients(state: &AppState) {
    let playground = state.playground();
    for line in playground.client_table().sweep(playground.clock_ms()) {
        state.record_line(line);
    }
}

/// What this host offers a page (`path::PLAYGROUND_CAPABILITIES`), decided when the host is built.
#[cfg(feature = "dev-surfaces")]
async fn capabilities() -> Json<df_playground::media::HostCapabilities> {
    Json(df_playground::media::HostCapabilities {
        dev_surfaces: cfg!(feature = "dev-surfaces"),
        dev_speech: cfg!(feature = "dev-surfaces"),
    })
}

/// What the player listener offers a page: the page's report on a development host, never the
/// speech status or the personas, which that listener does not serve.
async fn player_capabilities() -> Json<df_playground::media::HostCapabilities> {
    Json(df_playground::media::HostCapabilities {
        dev_surfaces: cfg!(feature = "dev-surfaces"),
        dev_speech: false,
    })
}

/// Serves the static playground `index.html` page (shared by `/play`, `/s/<session_id>/play`, and
/// `/s/<session_id>/tv`).
pub(crate) async fn serve_page(state: Arc<AppState>, headers: HeaderMap) -> Response {
    #[cfg(feature = "dev-surfaces")]
    {
        let _ = headers;
        files::page(State(state)).await
    }
    #[cfg(not(feature = "dev-surfaces"))]
    {
        files::page(State(state), headers).await
    }
}

/// Serves `GET /tv` on the player listener: refuses bare `/tv` in production/multi-session mode
/// so `/tv` can never act as a shared global screen across all users.
async fn player_tv_page(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if state.session_id().is_none() && state.refuses_bare_tv() {
        state.record_line("HOST bare_tv_refused reason=session_required".to_owned());
        return crate::server::refuse_bare_tv_page();
    }
    serve_page(state, headers).await
}

/// The playground routes the player listener serves (`player::router`): the phone page at
/// `df_playground::path::PLAY`, the files it reads and the page's own report. What the playground
/// shows reaches a phone only in its frame (`server::player_frame_json`), as a phone draws it:
/// never the whole controls, nothing that changes what the playground shows, and no other `/dev/`
/// route.
pub(crate) fn player_router(state: Arc<AppState>) -> Router {
    let routes = Router::new()
        .route(df_playground::path::TV, get(player_tv_page))
        .route(df_playground::path::PLAY, get(files::page))
        .route(path::PLAYGROUND_THEME, get(files::theme))
        .route(path::PLAYGROUND_BOOT, get(files::boot))
        .route(path::PLAYGROUND_FIXTURE_LIST, get(files::fixture_list))
        .route(path::PLAYGROUND_FIXTURE, get(files::fixture))
        .route(path::PLAYGROUND_DICE_FILE, get(files::dice))
        .route(path::PLAYGROUND_PACKAGE_FILE, get(files::package_file))
        .route(path::PLAYGROUND_CAPABILITIES, get(player_capabilities));
    // Only a development host takes a page's report: the production host has no such route, and
    // its client sends none (it asks `path::CAPABILITIES` first).
    #[cfg(feature = "dev-surfaces")]
    let routes = routes.route(path::DEV_CLIENT_REPORT, post(clients::receive_report));
    routes.with_state(state)
}

/// A live change of the backdrop picture carries that picture's current layout (`media locate`),
/// so the characters stay anchored, the SAM layer stays drawn and camera targets stay reachable
/// after the change. Any other change, or a picture with no current layout, is passed as it came.
async fn with_backdrop_layout(state: &AppState, change: SceneChange) -> SceneChange {
    let SceneChange::Image {
        slot: ImageSlot::TvBackdrop,
        media,
        caption,
        rotation_degrees,
        slide,
        layout: None,
        plate,
    } = change
    else {
        return change;
    };
    let files = state.playground().files();
    let (media_folder, layouts) = (
        media_directory(files),
        files.assets().join(crate::locate::LAYOUT_DIRECTORY),
    );
    let picture = media.clone();
    // A stale or unreadable layout is not attached: the picture then shows like one never scanned,
    // and `media locate show` says why. A stopped task is treated the same way.
    let layout = tokio::task::spawn_blocking(move || {
        crate::locate::current_layout(&media_folder, &layouts, &picture)
    })
    .await
    .ok()
    .and_then(Result::ok)
    .flatten();
    // Preserve an active synthetic storybook SAM layout when a newly rendered composition plate
    // arrives without a disk SAM3 scan, so SAM outlines, camera zoom, and anchored bubbles stay
    // live across backdrop fades.
    let (layout, plate) = if layout.is_some() {
        (layout, plate)
    } else if let Some(existing) = state
        .playground()
        .scene_backdrop()
        .set_value()
        .and_then(|img| img.layout.clone())
        .filter(|l| l.model() == crate::narrative::storybook_stage::STORYBOOK_SAM_MODEL)
    {
        let mut pic = existing.picture().clone();
        pic.name.clone_from(&media);
        let preserved = df_scene_layout::SceneLayout::new(
            pic,
            existing.model(),
            existing.prompt(),
            existing.regions().to_vec(),
        );
        (Some(preserved), df_playground::fixture::PlateKind::Room)
    } else {
        (None, plate)
    };
    SceneChange::Image {
        slot: ImageSlot::TvBackdrop,
        media,
        caption,
        rotation_degrees,
        slide,
        layout,
        plate,
    }
}
