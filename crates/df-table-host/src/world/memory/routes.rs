//! The memory routes under `/dev/world/memory`. Each runs its file work on the blocking pool and
//! answers a `MemoryReply`; a refusal is a typed [`MemoryError`] and one `WORLD refused
//! verb=memory_<verb> error=<key>` audit line. A put or capture is one `WORLD memory_put owner=..
//! id=.. kind=.. place=.. seq=.. pictures=.. created=..` line, a delete one `WORLD memory_deleted
//! owner=.. id=.. kind=..` line and a compose one `WORLD memory_composed owner=.. picture=..
//! members=.. columns=.. rows=..` line: ids and counts only, never a title or a description, which
//! are words. The history route reads those lines back.

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::response::Response;
use axum::routing::{get, post};
use serde::Serialize;

use super::operations::{
    Paths, capture, delete, get as get_memory, history, inspect, list, list_owners,
    prepare_compose, publish_sheet, put, references,
};
use super::request::{
    CaptureRequest, ComposeRequest, Composed, DeleteRequest, GetQuery, HistoryQuery, InspectQuery,
    ListQuery, MemoryError, ReferencesRequest,
};
use super::store::{memory_book, recorded};
use super::{MemoryDraft, Put};
use crate::blocking::run_blocking;
use crate::dev_http::{parse_body, read_query, reply};
use crate::media_library::{media_directory, store_bytes};
use crate::state::AppState;
use crate::world::document::OperationKey;

/// The addresses of the memory dev API.
pub mod path {
    /// Every owner that keeps memories (GET).
    pub const MEMORY: &str = "/dev/world/memory";
    /// A page of one owner's memories (GET with `?owner=&kind=&place=&tag=&limit=&after=`).
    pub const MEMORY_LIST: &str = "/dev/world/memory/list";
    /// One memory (GET with `?owner=&id=`).
    pub const MEMORY_GET: &str = "/dev/world/memory/get";
    /// Creates or replaces a memory (POST a `MemoryDraft`).
    pub const MEMORY_PUT: &str = "/dev/world/memory/put";
    /// Makes a memory of an existing picture (POST a `CaptureRequest`).
    pub const MEMORY_CAPTURE: &str = "/dev/world/memory/capture";
    /// Deletes a memory, not its pictures (POST a `DeleteRequest`).
    pub const MEMORY_DELETE: &str = "/dev/world/memory/delete";
    /// The pictures to attach to a plate for a selection (POST a `ReferencesRequest`).
    pub const MEMORY_REFERENCES: &str = "/dev/world/memory/references";
    /// Tiles a selection into one gallery sheet picture (POST a `ComposeRequest`).
    pub const MEMORY_COMPOSE: &str = "/dev/world/memory/compose";
    /// Whether a picture of the media library is near blank (GET with `?picture=`).
    pub const MEMORY_INSPECT: &str = "/dev/world/memory/inspect";
    /// The memory lines of the host's log (GET with `?owner=&limit=`).
    pub const MEMORY_HISTORY: &str = "/dev/world/memory/history";
}

/// Records a refusal of `verb` as `WORLD refused verb=memory_<verb> error=<key>`.
fn record_refused(app: &AppState, verb: &str, error: &MemoryError) {
    app.record_line(format!(
        "WORLD refused verb=memory_{verb} error={}",
        error.key()
    ));
}

fn answer<T: Serialize>(app: &AppState, verb: &str, result: Result<T, MemoryError>) -> Response {
    if let Err(error) = &result {
        record_refused(app, verb, error);
    }
    reply::<T, MemoryError>(result)
}

pub(super) fn paths(app: &AppState) -> Paths {
    Paths {
        memory: memory_book(app),
        media: media_directory(app.playground().files()),
    }
}

pub(crate) fn record_put(app: &AppState, put: &Put) {
    let memory = &put.memory;
    app.record_line(format!(
        "WORLD memory_put owner={} id={} kind={} place={} seq={} pictures={} created={}",
        memory.owner,
        memory.id,
        memory.kind,
        memory.place.as_deref().unwrap_or("-"),
        memory.seq,
        memory.pictures.len(),
        put.created
    ));
}

async fn owners(State(app): State<Arc<AppState>>) -> Response {
    let book = memory_book(&app);
    let result = run_blocking(move || list_owners(&book), MemoryError::Stopped).await;
    answer(&app, "list", result)
}

async fn listing(
    State(app): State<Arc<AppState>>,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Response {
    let result = async {
        let query = read_query(query).map_err(MemoryError::InvalidQuery)?;
        let book = memory_book(&app);
        run_blocking(move || list(&book, &query), MemoryError::Stopped).await
    }
    .await;
    answer(&app, "list", result)
}

async fn one(
    State(app): State<Arc<AppState>>,
    query: Result<Query<GetQuery>, QueryRejection>,
) -> Response {
    let result = async {
        let query = read_query(query).map_err(MemoryError::InvalidQuery)?;
        let book = memory_book(&app);
        run_blocking(move || get_memory(&book, &query), MemoryError::Stopped).await
    }
    .await;
    answer(&app, "get", result)
}

async fn keep(State(app): State<Arc<AppState>>, bytes: Bytes) -> Response {
    let result = async {
        let draft: MemoryDraft = parse_body(&bytes)?;
        let paths = paths(&app);
        run_blocking(move || put(&paths, draft), MemoryError::Stopped).await
    }
    .await;
    if let Ok(put) = &result {
        record_put(&app, put);
    }
    answer(&app, "put", result)
}

async fn snap(State(app): State<Arc<AppState>>, bytes: Bytes) -> Response {
    let result = async {
        let request: CaptureRequest = parse_body(&bytes)?;
        let identity = CaptureRequest {
            operation: None,
            ..request.clone()
        };
        let id = request
            .operation
            .as_deref()
            .ok_or(MemoryError::OperationRequired)?;
        let key = OperationKey::new(id, "capture", &"http", &identity)
            .map_err(|_| MemoryError::OperationRequired)?;
        let paths = paths(&app);
        // A repeat of a capture the world kept answers its first answer (the picture may be gone
        // since), and is recorded no more than once: the store says which it was, under its lock,
        // so two requests at once log one creation.
        run_blocking(move || capture(&paths, &key, request), MemoryError::Stopped).await
    }
    .await;
    if let Ok((put, false)) = &result {
        record_put(&app, put);
    }
    answer(&app, "capture", result.map(|(put, _)| put))
}

async fn remove(State(app): State<Arc<AppState>>, bytes: Bytes) -> Response {
    let result = async {
        let request: DeleteRequest = parse_body(&bytes)?;
        let book = memory_book(&app);
        run_blocking(
            move || delete(&book, &request.owner, &request.id),
            MemoryError::Stopped,
        )
        .await
    }
    .await;
    if let Ok(deleted) = &result {
        let memory = &deleted.memory;
        app.record_line(format!(
            "WORLD memory_deleted owner={} id={} kind={}",
            memory.owner, memory.id, memory.kind
        ));
    }
    answer(&app, "delete", result)
}

async fn attach(State(app): State<Arc<AppState>>, bytes: Bytes) -> Response {
    let result = async {
        let request: ReferencesRequest = parse_body(&bytes)?;
        let book = memory_book(&app);
        run_blocking(move || references(&book, &request), MemoryError::Stopped).await
    }
    .await;
    answer(&app, "references", result)
}

/// Held while a gallery sheet is made (`compose`).
static COMPOSING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn compose(State(app): State<Arc<AppState>>, bytes: Bytes) -> Response {
    // The sheet is made on a task of its own, so a request that goes away (its client closed, its
    // future dropped) cannot release the compose lock while the picture is still being kept.
    let worker = Arc::clone(&app);
    let made = tokio::spawn(async move {
        let app = worker;
        let request: ComposeRequest = parse_body(&bytes)?;
        let identity = ComposeRequest {
            operation: None,
            ..request.clone()
        };
        let id = request
            .operation
            .as_deref()
            .ok_or(MemoryError::OperationRequired)?;
        let key = OperationKey::new(id, "compose", &"http", &identity)
            .map_err(|_| MemoryError::OperationRequired)?;
        let paths = paths(&app);
        let (media, book) = (paths.media.clone(), paths.memory.clone());
        // One sheet is made at a time: the receipt is looked for, the sheet planned, its picture
        // stored and its sidecar committed under this one lock, so an identical request that
        // arrives meanwhile finds the winner's receipt and answers it, and a sheet that loses
        // never takes away a picture another is about to name.
        let _composing = COMPOSING.lock().await;
        // A repeat of a compose the world kept answers the same sheet, whatever the library or
        // the memories are now, and makes no other.
        let seen = book.clone();
        let asked = key.clone();
        if let Some(done) = run_blocking(
            move || recorded::<Composed>(&seen, &asked),
            MemoryError::Stopped,
        )
        .await?
        {
            return Ok((done, true));
        }
        let prepared = run_blocking(
            move || prepare_compose(&paths, &identity, Some(key)),
            MemoryError::Stopped,
        )
        .await?;
        // The picture is stored first, under the name its bytes give it, and the sheet's metadata
        // is committed after, pointing at a file that exists: a kill between the two leaves an
        // unnamed picture and no metadata, never metadata with no picture, and a compose that
        // loses never replaces the winner's picture.
        store_bytes(media.clone(), &prepared.picture, &prepared.sheet)
            .await
            .map_err(|failure| MemoryError::PictureNotStored {
                detail: failure.to_string(),
            })?;
        run_blocking(
            move || publish_sheet(&media, &book, prepared),
            MemoryError::Stopped,
        )
        .await
        .map(|prepared| (prepared.composed(), false))
    })
    .await
    .unwrap_or(Err(MemoryError::Stopped));
    if let Ok((composed, false)) = &made {
        app.record_line(format!(
            "WORLD memory_composed owner={} picture={} members={} columns={} rows={}",
            composed.owner,
            composed.picture,
            composed.members.len(),
            composed.columns,
            composed.rows
        ));
    }
    answer(&app, "compose", made.map(|(composed, _)| composed))
}

async fn looked_at(
    State(app): State<Arc<AppState>>,
    query: Result<Query<InspectQuery>, QueryRejection>,
) -> Response {
    let result = async {
        let query = read_query(query).map_err(MemoryError::InvalidQuery)?;
        let media = media_directory(app.playground().files());
        run_blocking(move || inspect(&media, &query), MemoryError::Stopped).await
    }
    .await;
    answer(&app, "inspect", result)
}

async fn changes(
    State(app): State<Arc<AppState>>,
    query: Result<Query<HistoryQuery>, QueryRejection>,
) -> Response {
    let result = read_query(query)
        .map_err(MemoryError::InvalidQuery)
        .and_then(|query| history(app.log(), &query));
    answer(&app, "history", result)
}

/// The memory routes.
pub fn router_with(app: Arc<AppState>) -> Router {
    Router::new()
        .route(path::MEMORY, get(owners))
        .route(path::MEMORY_LIST, get(listing))
        .route(path::MEMORY_GET, get(one))
        .route(path::MEMORY_PUT, post(keep))
        .route(path::MEMORY_CAPTURE, post(snap))
        .route(path::MEMORY_DELETE, post(remove))
        .route(path::MEMORY_REFERENCES, post(attach))
        .route(path::MEMORY_COMPOSE, post(compose))
        .route(path::MEMORY_INSPECT, get(looked_at))
        .route(path::MEMORY_HISTORY, get(changes))
        .with_state(app)
}
