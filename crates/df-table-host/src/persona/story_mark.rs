//! The story's mark on the shared screen: its title in the chip at the top right and, under it,
//! the place the party has reached out of the story's places (`kit::title_chip`,
//! `kit::progress_line`). The host words it from what the table may see: the title, how many
//! places the story has, which one the party is at and that place's name; on the way between two
//! places it says so and names neither, and the places ahead stay unnamed. A scene's danger,
//! dressing and beats never reach it.
//!
//! The count of places is shown: a story's places are the ground its party walks, and the count
//! says nothing of what happened, who did it or which clue goes with which.
//!
//! When the story ends (`story_narrate`'s epilogue) the mark comes down, and with it the clue
//! board, the turn cue and the party's hero cards: [`close_story_screen`].
//!
//! After the closing word the ending goes up (`POST /dev/persona/story/ending`, `persona story
//! ending`): the chapter title card (`kit::title_card`, the card a region crossing shows) with
//! the story's title and what the party found in plain words, and the epilogue in the dungeon
//! master's box under it, held for their reading time and then taken down; the seats' Story
//! pages are told the same found list after the epilogue they heard.
//!
//! Audit lines: `PERSONA story_mark places=.. at=.. way=..` and, when the screen refuses it,
//! `PERSONA story_mark_refused status=..`; `PERSONA story_closed place=.. screen_cleared=..
//! turn_cue_cleared=.. party_cleared=..`; `PERSONA story_ending_up place=.. found=..
//! worked_out=.. epilogue_chars=.. hold_ms=.. shown=..` and, when it comes down, `PERSONA
//! story_ending shown_ms=.. place=.. cleared=..`; no story text reaches a log line.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use df_playground::kit::title_card::{CardScale, TitleCard};
use df_playground::lobby::change::{RoleplayEdit, ScreenEdit};
use df_playground::overlay::{Edit, Progress, StoryMark};
use df_playground::scene::SceneChange;

use super::story::{Story, StoryRouteError, StoryRoutes, malformed, refused, stored_story};
use super::story_way::PlayPhase;
use crate::blocking::run_owned;
use crate::dev::DevError;
use crate::dev_client::{post_json, reply_value};
use crate::dev_http::{DevReply, parse_body, reply};
use crate::state::AppState;

// TODO(DEV-12): a route test of the ending with a controlled clock: the card and the box put up,
// the hold, both taken down, the two audit lines and the line the seats hear.

/// The address of the ending route: POST an [`EndingRequest`].
pub(super) const PERSONA_STORY_ENDING: &str = "/dev/persona/story/ending";

/// The kicker over the story's title on the ending card.
const ENDING_KICKER: &str = "The End";

/// What the progress line says while the party is on the way between two places.
const ON_THE_WAY: &str = "On the way";

/// The mark of `story` at its phase: the title alone before play begins, then the place the party
/// is at (or left, while on the way) out of the story's places. A phase naming a place the story
/// does not have shows the title alone.
pub(super) fn story_mark(story: &Story) -> StoryMark {
    let progress = story.phase.as_ref().and_then(|phase| {
        let index = story
            .scenes
            .iter()
            .position(|scene| scene.id == phase.place())?;
        let name = match phase {
            PlayPhase::Place { .. } => story.scenes.get(index)?.place.clone(),
            PlayPhase::Way { .. } => ON_THE_WAY.to_owned(),
        };
        Some(Progress {
            index: u16::try_from(index + 1).ok()?,
            total: u16::try_from(story.scenes.len()).ok()?,
            title: Some(name),
        })
    });
    StoryMark {
        title: story.title.clone(),
        progress,
    }
}

/// Puts the mark of `story` on the shared screen. A screen that refuses it loses nothing the
/// story keeps: the next phase shows it again.
pub(crate) async fn show_story_mark(app: &AppState, story: &Story) {
    let mark = story_mark(story);
    let at = mark.progress.as_ref().map_or(0, |progress| progress.index);
    let line = format!(
        "PERSONA story_mark places={} at={at} way={}",
        story.scenes.len(),
        matches!(story.phase, Some(PlayPhase::Way { .. }))
    );
    let changes = vec![SceneChange::Story { mark }];
    match crate::playground::apply_scene_changes(app, changes).await {
        Ok(_) => app.record_line(line),
        Err(error) => app.record_line(format!(
            "PERSONA story_mark_refused status={}",
            error.status.as_u16()
        )),
    }
}

/// The story has ended at `place`: its mark, the clue board, the turn cue and the party's hero
/// cards come down from the shared screen, so nothing there says a story is under way or that
/// anyone is asked. The turn cue comes down whatever stands over it: a scene update's spinner
/// goes with it, and the frame watch puts no title back over a title changed meanwhile
/// (`plate::put_title_back`; live run 6: the cue was under the spinner, was not cleared, and came
/// back after the ending). Each is its own change, so one the screen refuses takes none of the
/// others with it.
pub(super) async fn close_story_screen(app: &AppState, place: &str) {
    let apply = async |changes: Vec<SceneChange>| {
        crate::playground::apply_scene_changes(app, changes)
            .await
            .is_ok()
    };
    let cleared = apply(vec![SceneChange::ClearStory {}, SceneChange::ClearClues {}]).await;
    let turn_cue = SceneChange::Screen {
        edit: ScreenEdit::RoleplaySet {
            roleplay: RoleplayEdit {
                title_remove: true,
                ..RoleplayEdit::default()
            },
        },
    };
    let turn_cue_cleared = apply(vec![turn_cue]).await;
    let party_cleared = apply(vec![SceneChange::PartyClear {}]).await;
    app.record_line(format!(
        "PERSONA story_closed place={place} screen_cleared={cleared} \
         turn_cue_cleared={turn_cue_cleared} party_cleared={party_cleared}"
    ));
}

/// `names` as a spoken list: "a", "a and b", "a, b and c".
fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// What the party found, in plain words: each piece of evidence it saw by the name its reference
/// sheet gives it (else the plot's words for it), and how many of them it worked out. It names
/// what was found and counts what was worked out: it never says what a piece means or which
/// pieces go together.
pub(super) fn found_words(story: &Story) -> String {
    let findings = &story.findings;
    let seen: Vec<&super::story::StoryEvidence> = story
        .evidence
        .iter()
        .filter(|piece| findings.is_seen(&piece.id))
        .collect();
    if seen.is_empty() {
        return "You found none of the story's proof.".to_owned();
    }
    let names: Vec<String> = seen
        .iter()
        .map(|piece| {
            story
                .items
                .iter()
                .find(|item| item.evidence.as_deref() == Some(piece.id.as_str()))
                .map_or_else(|| piece.what.clone(), |item| item.name.clone())
        })
        .collect();
    let worked_out = seen
        .iter()
        .filter(|piece| findings.is_worked_out(&piece.id))
        .count();
    let worked = match (worked_out, seen.len()) {
        (0, _) => "You did not work out what they mean.".to_owned(),
        (all, pieces) if all == pieces => "You worked out all of it.".to_owned(),
        (some, pieces) => format!("You worked out {some} of {pieces}."),
    };
    format!("You found {}. {worked}", listed(&names))
}

/// The ending card of `story`: its title under the kicker, and what the party found.
pub(super) fn ending_card(story: &Story) -> TitleCard {
    TitleCard {
        kicker: Some(ENDING_KICKER.to_owned()),
        title: Some(story.title.trim().to_owned()),
        text: Some(found_words(story)),
        scale: CardScale::Chapter,
        ..TitleCard::default()
    }
}

/// The body of `POST /dev/persona/story/ending`: the place the story ended at and its closing
/// word, when the narrator gave one.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndingRequest {
    pub place: String,
    #[serde(default)]
    pub epilogue: Option<String>,
}

/// How long the ending was up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndingShown {
    pub shown_ms: u64,
    /// Whether the shared screen took the ending.
    pub shown: bool,
}

/// The answer of the ending route.
pub type EndingReply = DevReply<EndingShown, StoryRouteError>;

/// Shows the ending of the stored story on the shared screen and holds it: the title card with
/// the story's title and what the party found, and the epilogue in the dungeon master's box,
/// for the reading time of all three (`routes::rest_of_narration`: a base and a time per
/// character, as every narrated line); then both come down. The seats hear the found list, so
/// their Story pages show it after the epilogue. It answers once the ending is down.
async fn show_ending(
    routes: &StoryRoutes,
    request: EndingRequest,
) -> Result<EndingShown, StoryRouteError> {
    let story = stored_story(routes).await?;
    if !story.scenes.iter().any(|scene| scene.id == request.place) {
        return Err(StoryRouteError::BadRequest {
            cause: malformed(format!(
                "'{}' is not one of the story's places",
                request.place
            )),
        });
    }
    let app = &routes.app;
    let apply = async |changes: Vec<SceneChange>| {
        crate::playground::apply_scene_changes(app, changes)
            .await
            .is_ok()
    };
    let card = ending_card(&story);
    let found = found_words(&story);
    let epilogue = request
        .epilogue
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let read = format!("{} {} {found}", story.title, epilogue.unwrap_or_default());
    let hold = super::routes::rest_of_narration(&read);
    // The closing stays for the whole hold: the clearing its telling scheduled is called off.
    app.narration_rest().cancel();
    let mut changes = vec![SceneChange::TitleCard { card }];
    if let Some(text) = epilogue {
        changes.push(SceneChange::Narration {
            text: Some(text.to_owned()),
            speaker: Edit::Keep,
            badge: Edit::Keep,
            continue_label: Edit::Keep,
            voice: None,
            placement: None,
            progress: Edit::Keep,
        });
    }
    let shown = apply(changes).await;
    app.seats().hear(
        None,
        &format!("{ENDING_KICKER}: {}. {found}", story.title.trim()),
    );
    let findings = &story.findings;
    app.record_line(format!(
        "PERSONA story_ending_up place={} found={} worked_out={} epilogue_chars={} hold_ms={} \
         shown={shown}",
        request.place,
        findings.seen_ids().len(),
        findings.worked_out_ids().len(),
        epilogue.map_or(0, |text| text.chars().count()),
        hold.as_millis()
    ));
    let up = Instant::now();
    tokio::time::sleep(hold).await;
    // Each its own change: a box already gone takes the card's clearing with it otherwise.
    let card_down = apply(vec![SceneChange::ClearTitleCard {}]).await;
    let box_down = apply(vec![SceneChange::ClearNarration {}]).await;
    let shown_ms = u64::try_from(up.elapsed().as_millis()).unwrap_or(u64::MAX);
    app.record_line(format!(
        "PERSONA story_ending shown_ms={shown_ms} place={} cleared={}",
        request.place,
        card_down && (box_down || epilogue.is_none())
    ));
    Ok(EndingShown { shown_ms, shown })
}

pub(super) async fn post_ending(State(routes): State<Arc<StoryRoutes>>, bytes: Bytes) -> Response {
    let result = match parse_body::<EndingRequest>(&bytes) {
        Ok(request) => {
            let owned = Arc::clone(&routes);
            run_owned(
                async move { show_ending(&owned, request).await },
                StoryRouteError::Stopped,
            )
            .await
        }
        Err(error) => Err(StoryRouteError::InvalidBody(error)),
    };
    refused(&routes.app, &result);
    reply(result)
}

/// `persona story ending <place> [<the closing word...>]`: shows the ending and answers once it
/// is down, as `shown_ms=<n>` and `shown=true|false` lines the market runner reads.
pub(super) async fn story_ending(port: u16, request: EndingRequest) -> Result<String, DevError> {
    let reply: EndingReply = post_json(port, PERSONA_STORY_ENDING, &request).await?;
    let ending = reply_value(reply)?;
    Ok(format!(
        "shown_ms={}\nshown={}",
        ending.shown_ms, ending.shown
    ))
}
