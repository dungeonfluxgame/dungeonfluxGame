//! Persistence for `story.json` and `story_made.json`, session-scoped paths, hero seating,
//! and best-effort read helpers for authored character looks and off-picture companions.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use df_content::persona::Persona;

use crate::dev_http::BodyError;
use crate::io_cause::IoCause;
use crate::persona::emotions::EMOTIONS_DIRECTORY;
use crate::persona::story_present::beyond_the_picture;
use crate::state::AppState;

use super::types::{
    MAXIMUM_OFFERED_OTHERS, STORY_FILE, STORY_MADE_FILE, Story, StoryError, StoryRouteError, bad,
    malformed, replace_story_players, without_play,
};

pub(crate) fn story_path(app: &AppState) -> PathBuf {
    let assets = app.playground().files().assets();
    match app.session_id().filter(|sid| !sid.is_empty()) {
        Some(sid) => assets
            .join("sessions")
            .join(sid)
            .join(EMOTIONS_DIRECTORY)
            .join(STORY_FILE),
        None => assets.join(EMOTIONS_DIRECTORY).join(STORY_FILE),
    }
}

/// Where the record of story-made personas is kept: beside the stored plot.
pub(super) fn story_made_path(app: &AppState) -> PathBuf {
    story_path(app).with_file_name(STORY_MADE_FILE)
}

/// The personas made for a story's own new characters, each id with that story's title; none
/// while no record has been written.
pub(super) fn read_story_made(path: &Path) -> Result<BTreeMap<String, String>, StoryError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(BTreeMap::new());
        }
        Err(error) => {
            return Err(StoryError::Unreadable {
                cause: IoCause::from_kind(error.kind()),
            });
        }
    };
    serde_json::from_str(&text).map_err(|error| StoryError::MalformedAnswer {
        reason: BodyError::from_json(&error).to_string(),
    })
}

/// Notes in `made` every new character of `story` who is no player: their persona is written
/// for this story. How many of them were not noted for it before.
pub(in crate::persona) fn note_story_made(
    made: &mut BTreeMap<String, String>,
    story: &Story,
) -> usize {
    story
        .characters
        .iter()
        .filter(|character| character.new && !character.is_player())
        .filter(|character| {
            made.insert(character.id.clone(), story.title.clone())
                .as_ref()
                != Some(&story.title)
        })
        .count()
}

pub(super) fn write_story_file(path: &Path, text: &str) -> Result<(), StoryError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| StoryError::Unwritable {
            cause: IoCause::from_kind(error.kind()),
        })?;
    }
    // On Windows a concurrent reader or file watcher can briefly return PermissionDenied;
    // retry a few times before refusing the write.
    const ATTEMPTS: usize = 6;
    const BACKOFF_MS: u64 = 25;
    for attempt in 0..ATTEMPTS {
        match std::fs::write(path, text) {
            Ok(()) => return Ok(()),
            Err(error)
                if error.kind() == std::io::ErrorKind::PermissionDenied
                    && attempt + 1 < ATTEMPTS =>
            {
                std::thread::sleep(std::time::Duration::from_millis(
                    BACKOFF_MS * (attempt as u64 + 1),
                ));
            }
            Err(error) => {
                return Err(StoryError::Unwritable {
                    cause: IoCause::from_kind(error.kind()),
                });
            }
        }
    }
    unreachable!("loop returns on the final attempt")
}

/// Records the new characters of `story`, just kept, as made for it (`story_made.json`); how
/// many were newly recorded and how many the record holds.
pub(super) fn record_story_made(path: &Path, story: &Story) -> Result<(usize, usize), StoryError> {
    let mut made = read_story_made(path)?;
    let recorded = note_story_made(&mut made, story);
    if recorded > 0 {
        let text =
            serde_json::to_string_pretty(&made).map_err(|error| malformed(error.to_string()))?;
        write_story_file(path, &text)?;
    }
    Ok((recorded, made.len()))
}

/// Who of `others` (the ids of the stored personas outside the cast) a plot writer is offered
/// to cast for `premise`: nobody a seat plays and nobody made for another story (`made`), and at
/// most [`MAXIMUM_OFFERED_OTHERS`], taken from a place in the list that differs from premise to
/// premise so the same few are not in every story.
pub(in crate::persona) fn offered_others(
    others: &[String],
    made: &BTreeMap<String, String>,
    premise: &str,
) -> Vec<String> {
    let world: Vec<&String> = others
        .iter()
        .filter(|id| crate::seat::scenario::hero_of_persona(id).is_none())
        .filter(|id| !made.contains_key(*id))
        .collect();
    let start = premise.chars().count() % world.len().max(1);
    world
        .iter()
        .cycle()
        .skip(start)
        .take(world.len().min(MAXIMUM_OFFERED_OTHERS))
        .map(|id| (*id).clone())
        .collect()
}

pub(crate) fn write_story(path: &Path, story: &Story) -> Result<(), StoryError> {
    let text = serde_json::to_string_pretty(story).map_err(|error| malformed(error.to_string()))?;
    write_story_file(path, &text)
}

pub(crate) fn read_story(path: &Path) -> Result<Story, StoryError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(StoryError::NoStory);
        }
        Err(error) => {
            return Err(StoryError::Unreadable {
                cause: IoCause::from_kind(error.kind()),
            });
        }
    };
    serde_json::from_str(&text).map_err(|error| StoryError::MalformedAnswer {
        reason: BodyError::from_json(&error).to_string(),
    })
}

/// Lists all stored personas from disk for plot/author validation.
pub(super) async fn list_stored_personas(app: &AppState) -> Result<Vec<Persona>, StoryRouteError> {
    let directory = crate::persona::storage::persona_directory(app);
    crate::blocking::run_blocking(
        move || crate::persona::storage::list_personas(&directory),
        crate::persona::request::PersonaError::Stopped,
    )
    .await
    .map_err(|error| {
        bad(StoryError::PersonasUnreadable {
            reason: error.to_string(),
        })
    })
}

/// Replaces every player of the stored story with `heroes` (`(id, name)`) and clears play state,
/// so a fresh run starts with the seated party. Blocking.
pub(crate) fn seat_heroes(
    path: &Path,
    heroes: &[(String, String)],
    seated: impl Fn(&str) -> bool,
) -> Result<(Story, Vec<String>), StoryError> {
    let mut story = without_play(read_story(path)?);
    let removed = replace_story_players(&mut story, heroes, seated)?;
    for stage in story.ways.iter_mut().flat_map(|way| &mut way.stages) {
        stage.plate = None;
    }
    write_story(path, &story)?;
    Ok((story, removed))
}

async fn read_story_best_effort(app: &AppState) -> Option<Story> {
    let path = story_path(app);
    let read = move || read_story(&path).map_err(|_| ());
    crate::blocking::run_blocking(read, ()).await.ok()
}

/// The looks the stored story's author gave its characters ([`StoryCharacter::look`]), by id:
/// what a picture describes them by, ahead of their persona's job. None when no story is stored
/// or it cannot be read.
pub(crate) async fn authored_looks(app: &AppState) -> BTreeMap<String, String> {
    let Some(story) = read_story_best_effort(app).await else {
        return BTreeMap::new();
    };
    story
        .characters
        .into_iter()
        .filter(|character| !character.look.is_empty())
        .map(|character| (character.id, character.look))
        .collect()
}

/// Who is present where the stored story's play is though the shown picture may not hold them
/// (`story_present::beyond_the_picture`: the party's companions, and everyone at a place played
/// on a stand-in picture), by id. Nobody when no story is stored or it cannot be read.
pub(crate) async fn present_beyond_picture(app: &AppState) -> Vec<String> {
    read_story_best_effort(app)
        .await
        .map(|story| beyond_the_picture(&story))
        .unwrap_or_default()
}
