//! Live Story Mode and Free Roam session capture (`capture_live`) and restoration
//! (`restore_live`), coordinating sidecars, `WorldBook`, hero vitals/backstories, and TV cues.

use std::collections::BTreeMap;
use std::sync::Arc;

use df_table::ports::Clock;

use crate::blocking::run_blocking;
use crate::io_cause::IoCause;
use crate::observe::WallClock;
use crate::persona::story::{Story, read_story, story_path, write_story};
use crate::persona::story_way::PlayPhase;
use crate::seat::book::Book;
use crate::seat::live_state::{CLUES_STATE_FILE, LIVE_STATE_FILE, PersistedCluesState};
use crate::seat::request::SeatError;
use crate::seat::story_scenario;
use crate::state::AppState;
use crate::world::document::WorldDelta;

use super::storage::{read_optional_json_sidecar, write_optional_json_sidecar};
use super::types::{STORY_MEMORY_FILE, STORY_RUNTIME_V2_FILE, STORY_SPINE_FILE, empty_story};
use super::{
    RunnerResumeState, SAVED_ADVENTURE_SCHEMA, SavedAdventure, SavedArtifactRef, SavedArtifacts,
    SavedHero, SessionStats, read_save, saves_directory, write_save,
};

/// Derives the current scene index (1-based), total scenes, place id and place label from `story`.
fn current_place_info(story: &Story) -> (usize, usize, String, String) {
    let scene_count = story.scenes.len();
    let place_id = match story.phase.as_ref() {
        Some(PlayPhase::Place { place }) => place.clone(),
        Some(PlayPhase::Way { from, .. }) => from.clone(),
        None => story
            .scenes
            .first()
            .map(|scene| scene.id.clone())
            .unwrap_or_default(),
    };
    let index = story
        .scenes
        .iter()
        .position(|scene| scene.id == place_id)
        .unwrap_or(0);
    let place_label = story
        .scenes
        .get(index)
        .map(|scene| scene.place.clone())
        .unwrap_or_default();
    (index + 1, scene_count, place_id, place_label)
}

fn non_empty_str_field<'a>(value: Option<&'a serde_json::Value>, key: &str) -> Option<&'a str> {
    value?
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

struct FreeRoamMetadata {
    title: String,
    hook: String,
    scene_index: usize,
    scene_count: usize,
    place_id: String,
    place_label: String,
    clues_found: usize,
    turns_played: u64,
    places_visited: usize,
    active_plate: Option<String>,
}

fn free_roam_metadata(
    live_checkpoint: Option<&serde_json::Value>,
    story_spine: Option<&serde_json::Value>,
    clues_state: Option<&serde_json::Value>,
    runner_step: u64,
) -> FreeRoamMetadata {
    let title = non_empty_str_field(live_checkpoint, "adventure_title")
        .or_else(|| non_empty_str_field(story_spine, "arc_title"))
        .unwrap_or("Free Roam Adventure")
        .to_owned();
    let hook = non_empty_str_field(story_spine, "active_goal")
        .or_else(|| non_empty_str_field(story_spine, "arc_premise"))
        .unwrap_or_default()
        .to_owned();

    let atlas = live_checkpoint.and_then(|cp| cp.get("world_atlas"));
    let party_location = atlas
        .and_then(|a| a.get("party_location"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let active_region = atlas.and_then(|a| {
        let region_id = a.get("active_region_id")?.as_str()?;
        a.get("regions")?.get(region_id)
    });
    let place_id = party_location
        .or_else(|| non_empty_str_field(live_checkpoint, "current_location"))
        .unwrap_or("free_roam")
        .to_owned();
    let atlas_place_name = active_region
        .and_then(|region| region.get("nodes"))
        .and_then(|nodes| nodes.get(&place_id))
        .and_then(|node| node.get("name"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let place_label = non_empty_str_field(live_checkpoint, "current_location")
        .or(atlas_place_name)
        .unwrap_or(place_id.as_str())
        .to_owned();

    let (visited_places, total_places) = active_region
        .and_then(|region| region.get("nodes"))
        .and_then(serde_json::Value::as_object)
        .map(|nodes| {
            let visited = nodes
                .values()
                .filter(|node| {
                    matches!(
                        node.get("visibility").and_then(serde_json::Value::as_str),
                        Some("visited" | "cleared")
                    )
                })
                .count();
            (visited.max(1), nodes.len().max(1))
        })
        .unwrap_or((1, 1));

    let turn_number = live_checkpoint
        .and_then(|cp| cp.get("turn_number"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let turns_played = turn_number.max(runner_step);

    let clues_found = clues_state
        .and_then(|clues| clues.get("notes"))
        .and_then(serde_json::Value::as_array)
        .map(Vec::len)
        .filter(|count| *count > 0)
        .or_else(|| {
            live_checkpoint
                .and_then(|cp| cp.get("story_leads"))
                .and_then(serde_json::Value::as_array)
                .map(Vec::len)
        })
        .unwrap_or(0);

    let active_plate =
        non_empty_str_field(live_checkpoint, "active_plate_media").map(str::to_owned);

    FreeRoamMetadata {
        title,
        hook,
        scene_index: visited_places,
        scene_count: total_places.max(visited_places),
        place_id,
        place_label,
        clues_found,
        turns_played,
        places_visited: visited_places,
        active_plate,
    }
}

/// Captures the live story or Free Roam session sidecars (`story-spine.json`, `live-state.json`,
/// `clues-state.json`, `story-memory.json`), transcript, runner state, party (with live vitals,
/// backstory enhancements and media artifacts), world snapshot, historical artifacts and session
/// statistics into `saves/<id>.json`.
pub(crate) async fn capture_live(
    app: &Arc<AppState>,
    id: String,
    mut party: Vec<SavedHero>,
    runner: RunnerResumeState,
    is_pause: bool,
) -> Result<SavedAdventure, SeatError> {
    let story_file = story_path(app);
    let players_dir = app.seats().directory().to_path_buf();
    let saves_dir = saves_directory(app);
    let transcript = app.seats().talk().snapshot_heard();
    let world = app.world_book().snapshot().to_saved();
    let saved_at_ms = WallClock.now_ms();

    // Enrich each party hero with live vitals (HP, spell slots, hit dice, feature uses) and live
    // HeroRecord data (backstory enhancements, base backstory, build picks, portrait/sheet).
    if let Ok(mut open) = app.seats().open().await {
        let books = open.books();
        for hero in &mut party {
            if let Some(record) = books.hero(hero.hero_id) {
                hero.portrait = record.portrait.clone();
                hero.backstory = record.backstory.clone();
                hero.base_backstory = record.base_backstory.clone();
                hero.base_picks = record.base_picks.clone();
                hero.hero_revision = record.revision;
            }
        }
    }
    for hero in &mut party {
        if let Ok(vitals) = crate::creation::hero_vitals(app, hero.hero_id).await {
            hero.vitals = vitals;
        }
    }

    let save = run_blocking(
        move || {
            let story_spine = read_optional_json_sidecar(&players_dir, STORY_SPINE_FILE)?;
            let live_checkpoint = read_optional_json_sidecar(&players_dir, LIVE_STATE_FILE)?;
            let clues_state = read_optional_json_sidecar(&players_dir, CLUES_STATE_FILE)?;
            let story_memory = read_optional_json_sidecar(&players_dir, STORY_MEMORY_FILE)?;
            let story_runtime_v2 = read_optional_json_sidecar(&players_dir, STORY_RUNTIME_V2_FILE)?;
            let maybe_story = read_story(&story_file).ok();

            let has_sidecar = story_spine.is_some()
                || live_checkpoint.is_some()
                || clues_state.is_some()
                || story_memory.is_some()
                || story_runtime_v2.is_some();
            if maybe_story.is_none() && !has_sidecar {
                return Err(SeatError::NothingToContinue);
            }

            let checkpoint_is_free_roam =
                non_empty_str_field(live_checkpoint.as_ref(), "adventure_mode")
                    == Some("free_roam");
            let free_roam = maybe_story.is_none() || checkpoint_is_free_roam;

            let previous = read_save(&saves_dir, &id).ok();
            let gallery_sheets: Vec<String> = world
                .galleries
                .values()
                .map(|sidecar| sidecar.picture.clone())
                .collect();
            let mut hero_sheets = BTreeMap::new();
            for hero in &party {
                if let Some(sheet) = hero.reference_sheet.as_ref().or(hero.portrait.as_ref()) {
                    hero_sheets.insert(hero.persona.clone(), sheet.clone());
                }
            }

            let prev_stats = previous.as_ref().map(|prev| &prev.stats);
            let started_at_ms = prev_stats
                .map(|stats| stats.started_at_ms)
                .filter(|ms| *ms > 0)
                .unwrap_or(saved_at_ms);
            let prev_saved_at = previous
                .as_ref()
                .map_or(started_at_ms, |prev| prev.saved_at_ms);
            let prev_elapsed = prev_stats.map_or(0, |stats| stats.elapsed_ms);
            let elapsed_ms = prev_elapsed.saturating_add(saved_at_ms.saturating_sub(prev_saved_at));
            let pause_count = prev_stats
                .map_or(0, |stats| stats.pause_count)
                .saturating_add(u32::from(is_pause));

            let save = if free_roam {
                let meta = free_roam_metadata(
                    live_checkpoint.as_ref(),
                    story_spine.as_ref(),
                    clues_state.as_ref(),
                    runner.step,
                );
                let scene_plates = meta.active_plate.into_iter().collect();
                let artifacts = SavedArtifacts {
                    scene_plates,
                    item_closeups: Vec::new(),
                    gallery_sheets,
                    hero_sheets,
                };
                let stats = SessionStats {
                    started_at_ms,
                    elapsed_ms,
                    pause_count,
                    turns_played: meta.turns_played,
                    lines_heard: transcript.len(),
                    clues_seen: meta.clues_found,
                    clues_worked_out: 0,
                    places_visited: meta.places_visited,
                    dangers_faced: 0,
                    items_examined: 0,
                    companions_gained: 0,
                };
                SavedAdventure {
                    schema: SAVED_ADVENTURE_SCHEMA,
                    id,
                    saved_at_ms,
                    title: meta.title,
                    hook: meta.hook,
                    scene_index: meta.scene_index,
                    scene_count: meta.scene_count,
                    place_id: meta.place_id,
                    place_label: meta.place_label,
                    clues_found: meta.clues_found,
                    party,
                    story: empty_story(),
                    transcript,
                    runner,
                    world,
                    artifacts,
                    stats,
                    story_spine,
                    live_checkpoint,
                    clues_state,
                    story_memory,
                    story_runtime_v2,
                    free_roam: true,
                }
            } else {
                let story = maybe_story.ok_or(SeatError::NothingToContinue)?;
                let (scene_index, scene_count, place_id, place_label) = current_place_info(&story);
                let clues_found = story.findings.seen.len();

                let story_heroes: Vec<story_scenario::StoryHero> = party
                    .iter()
                    .map(|hero| story_scenario::StoryHero {
                        persona: hero.persona.clone(),
                        name: hero.name.clone(),
                        look_key: hero.look_key.clone(),
                    })
                    .collect();
                let plates_prefix = story_scenario::plates_key(&story, &story_heroes);
                let mut scene_plates: Vec<String> = story
                    .scenes
                    .iter()
                    .map(|scene| format!("{plates_prefix}-{}.png", scene.id))
                    .collect();
                for way in &story.ways {
                    scene_plates.push(format!("{plates_prefix}-{}-way.png", way.from));
                }
                let item_closeups: Vec<SavedArtifactRef> = story
                    .items
                    .iter()
                    .map(|item| SavedArtifactRef {
                        id: item.id.clone(),
                        name: item.name.clone(),
                        place: item.place.clone(),
                        picture: item.picture.clone(),
                        evidence: item.evidence.clone(),
                    })
                    .collect();
                let artifacts = SavedArtifacts {
                    scene_plates,
                    item_closeups,
                    gallery_sheets,
                    hero_sheets,
                };
                let places_visited = story.served.len().max(scene_index);
                let stats = SessionStats {
                    started_at_ms,
                    elapsed_ms,
                    pause_count,
                    turns_played: runner.step,
                    lines_heard: transcript.len(),
                    clues_seen: story.findings.seen.len(),
                    clues_worked_out: story.findings.worked_out.len(),
                    places_visited,
                    dangers_faced: story.struck.len(),
                    items_examined: story
                        .items
                        .iter()
                        .filter(|item| item.picture.is_some())
                        .count(),
                    companions_gained: story.company.companions.len(),
                };
                SavedAdventure {
                    schema: SAVED_ADVENTURE_SCHEMA,
                    id,
                    saved_at_ms,
                    title: story.title.clone(),
                    hook: story.hook.clone(),
                    scene_index,
                    scene_count,
                    place_id,
                    place_label,
                    clues_found,
                    party,
                    story,
                    transcript,
                    runner,
                    world,
                    artifacts,
                    stats,
                    story_spine,
                    live_checkpoint,
                    clues_state,
                    story_memory,
                    story_runtime_v2,
                    free_roam: false,
                }
            };
            write_save(&saves_dir, &save)?;
            Ok(save)
        },
        SeatError::Storage {
            cause: IoCause::Other,
        },
    )
    .await?;
    app.record_line(format!(
        "SEAT adventure_saved id={} scene={}/{} place={} clues={}/{} lines={} history={} \
         items={} pauses={}",
        save.id,
        save.scene_index,
        save.scene_count,
        save.place_id,
        save.stats.clues_seen,
        save.stats.clues_worked_out,
        save.transcript.len(),
        save.runner.history.len(),
        save.stats.items_examined,
        save.stats.pause_count
    ));
    Ok(save)
}

/// Restores `save` into `story.json` (for Story Mode) and any captured live sidecars
/// (`story-spine.json`, `live-state.json`, `clues-state.json`, `story-memory.json`), the
/// campaign's `WorldBook`, hero vitals, hero backstory enhancements, `SeatTalk::heard` for
/// `seats`, and the TV's clues tray.
pub(crate) async fn restore_live(
    app: &Arc<AppState>,
    save: &SavedAdventure,
    seats: &[u64],
) -> Result<(), SeatError> {
    let story_file = story_path(app);
    let players_dir = app.seats().directory().to_path_buf();
    let story = save.story.clone();
    let free_roam = save.free_roam;
    let story_spine = save.story_spine.clone();
    let live_checkpoint = save.live_checkpoint.clone();
    let clues_state = save.clues_state.clone();
    let story_memory = save.story_memory.clone();
    let story_runtime_v2 = save.story_runtime_v2.clone();
    run_blocking(
        move || {
            if !free_roam {
                write_story(&story_file, &story).map_err(|_| SeatError::Storage {
                    cause: IoCause::Other,
                })?;
            }
            write_optional_json_sidecar(&players_dir, STORY_SPINE_FILE, story_spine.as_ref())?;
            write_optional_json_sidecar(&players_dir, LIVE_STATE_FILE, live_checkpoint.as_ref())?;
            write_optional_json_sidecar(&players_dir, CLUES_STATE_FILE, clues_state.as_ref())?;
            write_optional_json_sidecar(&players_dir, STORY_MEMORY_FILE, story_memory.as_ref())?;
            write_optional_json_sidecar(
                &players_dir,
                STORY_RUNTIME_V2_FILE,
                story_runtime_v2.as_ref(),
            )?;
            Ok(())
        },
        SeatError::Storage {
            cause: IoCause::Other,
        },
    )
    .await?;
    let world = save.world.clone();
    let book = app.world_book().clone();
    let commit = run_blocking(
        move || book.commit(WorldDelta::restore_world(world)),
        crate::world::book::WorldCommitError::Unavailable,
    )
    .await;
    if let Err(error) = commit {
        app.record_line(format!(
            "SEAT adventure_resume_world_failed id={} error={}",
            save.id,
            error.key()
        ));
    }
    // Restore each party hero's live vitals and backstory enhancements.
    for hero in &save.party {
        if let Some(vitals) = hero.vitals.clone() {
            let _ = crate::creation::restore_vitals(app, hero.hero_id, vitals).await;
        }
    }
    if let Ok(mut open) = app.seats().open().await {
        let mut changed_heroes = false;
        for hero in &save.party {
            if !hero.backstory.is_empty()
                && open
                    .books()
                    .set_backstory(hero.hero_id, hero.backstory.clone())
                    .is_ok()
            {
                changed_heroes = true;
            }
        }
        if changed_heroes {
            let _ = open.save(Book::Heroes).await;
        }
    }
    let lines = app.seats().talk().restore_heard(seats, &save.transcript);
    if !save.free_roam {
        let empty_found = crate::persona::story_clues::CluesFound {
            seen: Vec::new(),
            worked_out: Vec::new(),
            workable: Vec::new(),
            stalled: false,
        };
        let notes = crate::persona::story_clues::board(&save.story, &empty_found);
        if !notes.is_empty() {
            let _ = crate::playground::apply_scene_changes(
                app,
                vec![df_playground::scene::SceneChange::Clues { notes }],
            )
            .await;
        }
        crate::persona::story_mark::show_story_mark(app, &save.story).await;
    } else if let Some(raw_clues) = save.clues_state.as_ref()
        && let Ok(parsed) = serde_json::from_value::<PersistedCluesState>(raw_clues.clone())
        && !parsed.notes.is_empty()
    {
        let _ = crate::playground::apply_scene_changes(
            app,
            vec![df_playground::scene::SceneChange::Clues {
                notes: parsed.notes,
            }],
        )
        .await;
    }
    app.record_line(format!(
        "SEAT adventure_resumed id={} scene={}/{} place={} clues={}/{} lines={} history={} \
         items={} pauses={}",
        save.id,
        save.scene_index,
        save.scene_count,
        save.place_id,
        save.stats.clues_seen,
        save.stats.clues_worked_out,
        lines,
        save.runner.history.len(),
        save.stats.items_examined,
        save.stats.pause_count
    ));
    Ok(())
}
