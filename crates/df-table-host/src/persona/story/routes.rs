//! HTTP routes, shared story-write state (`StoryRoutes`), setup entry points, and play-state reset.

use std::future::Future;
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::response::Response;
use axum::routing::post;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::blocking::run_owned;
use crate::dev_http::{parse_body, reply};
use crate::persona::story_clues::Stretch;
use crate::state::AppState;
use crate::text::TextRuntime;

use super::judge::{author, plot, plot_moves};
use super::storage::{read_story, story_path, write_story};
use super::types::{
    AuthorRequest, MovesRequest, PERSONA_STORY, PERSONA_STORY_AUTHOR, PERSONA_STORY_MOVES,
    PERSONA_STORY_RESET, Story, StoryRequest, StoryRouteError, bad, without_play,
};

/// What the route works with: the host and the text surface the question goes to.
pub(in crate::persona) struct StoryRoutes {
    pub(in crate::persona) app: Arc<AppState>,
    pub(in crate::persona) text: Arc<TextRuntime>,
    /// Held by every writer of the stored story while it reads and writes it back, so no write
    /// is lost, and by `GET` of the story, so it never reads half a write; a reference sheet is
    /// found and designed under it too, so a new thing is designed once.
    pub(in crate::persona) story_write: tokio::sync::Mutex<()>,
    /// The stretch of play since the last clue progress, kept by the clue route (never held
    /// across an await).
    pub(in crate::persona) stretch: std::sync::Mutex<Stretch>,
}

impl StoryRoutes {
    fn new(app: Arc<AppState>, text: Arc<TextRuntime>) -> Self {
        Self {
            app,
            text,
            story_write: tokio::sync::Mutex::new(()),
            stretch: std::sync::Mutex::default(),
        }
    }
}

/// Plots `request` directly from Session Setup using the host's shared `TextRuntime` and stores
/// the resulting plot at `persona/story.json`.
pub(crate) async fn plot_from_setup(
    app: Arc<AppState>,
    text: Arc<TextRuntime>,
    request: StoryRequest,
) -> Result<Story, String> {
    let routes = StoryRoutes::new(app, text);
    plot(&routes, &request)
        .await
        .map_err(|error| error.to_string())
}

/// Keeps `story`, an authored story in the answer's shape (`AuthorRequest::story`, no players), as
/// the table's story: checked by `parse_story` and replacing the stored one, with no model call.
/// Held under a story lock of its own, like `plot_from_setup`'s.
pub(crate) async fn install_story(
    app: Arc<AppState>,
    text: Arc<TextRuntime>,
    story: Value,
) -> Result<Story, String> {
    let routes = StoryRoutes::new(app, text);
    let request = AuthorRequest {
        story,
        players: Vec::new(),
    };
    author(&routes, &request)
        .await
        .map_err(|error| error.to_string())
}

/// Clears the stored story's play state and the stuck-party count, for a run to start clean.
async fn reset_play(routes: &StoryRoutes) -> Result<Story, StoryRouteError> {
    let writing = routes.story_write.lock().await;
    let path = story_path(&routes.app);
    let story = crate::blocking::run_blocking(
        move || {
            let story = without_play(read_story(&path).map_err(bad)?);
            write_story(&path, &story).map_err(bad)?;
            Ok(story)
        },
        StoryRouteError::Stopped,
    )
    .await?;
    drop(writing);
    *routes
        .stretch
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Stretch::default();
    routes
        .app
        .record_line(format!("PERSONA story_reset items={}", story.items.len()));
    crate::persona::story_mark::show_story_mark(&routes.app, &story).await;
    Ok(story)
}

/// The stored story, read once no writer holds it: a story file is written in place, so a reader
/// that came while a clue, a sheet or a narrator's line was kept (`persona story apply` at an
/// arrival) waits for the whole of it instead of failing on half. A reader that goes away drops
/// the lock with its request.
pub(in crate::persona) async fn stored_story(
    routes: &StoryRoutes,
) -> Result<Story, StoryRouteError> {
    let _writing = routes.story_write.lock().await;
    let path = story_path(&routes.app);
    crate::blocking::run_blocking(
        move || read_story(&path).map_err(bad),
        StoryRouteError::Stopped,
    )
    .await
}

pub(in crate::persona) fn refused<T>(app: &AppState, result: &Result<T, StoryRouteError>) {
    if let Err(error) = result {
        app.record_line(format!("PERSONA refused verb=story error={}", error.key()));
    }
}

/// Shared POST handler plumbing: parses `Req`, runs `handler` as an owned task, logs refusals,
/// and encodes the [`DevReply`].
async fn handle_post<Req, Fut>(
    routes: Arc<StoryRoutes>,
    bytes: Bytes,
    handler: impl FnOnce(Arc<StoryRoutes>, Req) -> Fut,
) -> Response
where
    Req: DeserializeOwned,
    Fut: Future<Output = Result<Story, StoryRouteError>> + Send + 'static,
{
    let result = match parse_body::<Req>(&bytes) {
        Ok(request) => {
            run_owned(
                handler(Arc::clone(&routes), request),
                StoryRouteError::Stopped,
            )
            .await
        }
        Err(error) => Err(StoryRouteError::InvalidBody(error)),
    };
    refused(&routes.app, &result);
    reply(result)
}

async fn post_story(State(routes): State<Arc<StoryRoutes>>, bytes: Bytes) -> Response {
    handle_post(routes, bytes, |owned, request: StoryRequest| async move {
        plot(&owned, &request).await
    })
    .await
}

async fn post_author(State(routes): State<Arc<StoryRoutes>>, bytes: Bytes) -> Response {
    handle_post(routes, bytes, |owned, request: AuthorRequest| async move {
        author(&owned, &request).await
    })
    .await
}

async fn post_moves(State(routes): State<Arc<StoryRoutes>>, bytes: Bytes) -> Response {
    handle_post(routes, bytes, |owned, request: MovesRequest| async move {
        plot_moves(&owned, &request).await
    })
    .await
}

async fn post_reset(State(routes): State<Arc<StoryRoutes>>) -> Response {
    let owned = Arc::clone(&routes);
    let result = run_owned(
        async move { reset_play(&owned).await },
        StoryRouteError::Stopped,
    )
    .await;
    refused(&routes.app, &result);
    reply(result)
}

async fn get_story(State(routes): State<Arc<StoryRoutes>>) -> Response {
    let result = stored_story(&routes).await;
    refused(&routes.app, &result);
    reply(result)
}

/// The story route, asking the text service of `text`.
pub(crate) fn router_with(app: Arc<AppState>, text: Arc<TextRuntime>) -> Router {
    Router::new()
        .route(PERSONA_STORY, post(post_story).get(get_story))
        .route(PERSONA_STORY_MOVES, post(post_moves))
        .route(PERSONA_STORY_RESET, post(post_reset))
        .route(PERSONA_STORY_AUTHOR, post(post_author))
        .route(
            crate::persona::story_quest::PERSONA_QUEST_PICK,
            post(crate::persona::story_quest::post_quest_pick),
        )
        .route(
            crate::persona::story_quest::PERSONA_RIDDLE_ASK,
            post(crate::persona::story_quest::post_riddle_ask),
        )
        .route(
            crate::persona::story_quest::PERSONA_RIDDLE_JUDGE,
            post(crate::persona::story_quest::post_riddle_judge),
        )
        .route(
            crate::persona::story_next::PERSONA_STORY_NEXT,
            post(crate::persona::story_next::post_next),
        )
        .route(
            crate::persona::story_clues::PERSONA_STORY_CLUES,
            post(crate::persona::story_clues::post_clues),
        )
        .route(
            crate::persona::story_items::PERSONA_STORY_ITEM,
            post(crate::persona::story_items::post_item),
        )
        .route(
            crate::persona::story_narrate::PERSONA_STORY_NARRATE,
            post(crate::persona::story_narrate::post_narrate),
        )
        .route(
            crate::persona::story_items::PERSONA_STORY_ITEM_PICTURE,
            post(crate::persona::story_items::post_picture),
        )
        .route(
            crate::persona::story_way::PERSONA_STORY_WAYS,
            post(crate::persona::story_way::post_ways),
        )
        .route(
            crate::persona::story_way::PERSONA_STORY_PHASE,
            post(crate::persona::story_way::post_phase),
        )
        .route(
            crate::persona::story_way::PERSONA_STORY_WAY_PLATE,
            post(crate::persona::story_way::post_way_plate),
        )
        .route(
            crate::persona::story_present::PERSONA_STORY_PRESENT,
            post(crate::persona::story_present::post_present),
        )
        .route(
            crate::persona::story_present::PERSONA_STORY_STAND_IN,
            post(crate::persona::story_present::post_stand_in),
        )
        .route(
            crate::persona::story_mark::PERSONA_STORY_ENDING,
            post(crate::persona::story_mark::post_ending),
        )
        .with_state(Arc::new(StoryRoutes::new(app, text)))
}
