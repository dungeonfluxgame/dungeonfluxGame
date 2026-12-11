//! Atomic live-session checkpointing and restart recovery (`ALPHA-058`).
//!
//! Persists an active standalone session's live play snapshot to `<players_dir>/live-state.json`
//! so a container restart restores the host seat, seated players, TV scene plate (with its stored
//! SAM3 layout if present), Story tab transcript, active player prompt, and engine play stage
//! without dropping the table back to an empty lobby.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use df_playground::fixture::PlateKind;
use df_playground::home::change::HomeEdit;
use df_playground::lobby::change::ScreenEdit;
use df_playground::overlay::{Progress, StoryMark};
use df_playground::scene::{ImageSlot, SceneChange};
use df_playground::seat::wire::{AskKind, SuggestedLine};
use df_scene_layout::SceneLayout;
use df_table::lobby::LobbyAction;

use super::book::Book;
use super::talk::{Asking, SavedLine};
use crate::locate::{LAYOUT_DIRECTORY, check_picture_name, current_layout, read_layout};
use crate::media_library::media_directory;
use crate::state::AppState;

/// Checkpoint filename inside `<players_dir>/`.
pub(crate) const LIVE_STATE_FILE: &str = "live-state.json";

/// Default prompt re-posted on resume when the checkpoint did not record a specific prompt.
const DEFAULT_RESTORED_PROMPT: &str = "What do you do next?";

fn default_voice_age() -> String {
    "adult".to_owned()
}

/// Persisted NPC summary from the active scene, kept across container restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PersistedSceneNpc {
    pub(crate) name: String,
    pub(crate) look: String,
    pub(crate) voice_gender: String,
    #[serde(default = "default_voice_age")]
    pub(crate) voice_age: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) portrait_media: Option<String>,
}

impl Default for PersistedSceneNpc {
    fn default() -> Self {
        Self {
            name: String::new(),
            look: String::new(),
            voice_gender: String::new(),
            voice_age: default_voice_age(),
            portrait_media: None,
        }
    }
}

/// Persisted line of the table's heard Story transcript.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PersistedHeardLine {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) speaker: Option<String>,
    pub(crate) text: String,
}

/// Observable public speech or action recorded at a specific place id so NPC dialogue generation
/// stays strictly isolated to beats witnessed in the current room (`ALPHA-069`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct WitnessedBeat {
    pub(crate) place_id: String,
    pub(crate) turn: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) speaker: Option<String>,
    pub(crate) text: String,
}

/// Atomic JSON checkpoint of a live standalone play session (`<players_dir>/live-state.json`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct LiveSessionCheckpoint {
    pub(crate) in_play: bool,
    pub(crate) adventure_title: String,
    pub(crate) adventure_mode: String,
    pub(crate) current_location: String,
    pub(crate) turn_number: u64,
    pub(crate) turns_since_last_plate: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) active_plate_media: Option<String>,
    pub(crate) scene_npcs: Vec<PersistedSceneNpc>,
    pub(crate) recent_rolls: Vec<String>,
    pub(crate) heard: Vec<PersistedHeardLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) active_ask_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) active_ask_note: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) active_cards: Vec<SuggestedLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) world_atlas: Option<crate::world::atlas::WorldAtlas>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) witnessed_beats: Vec<WitnessedBeat>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) story_leads: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_camera_shot: Option<String>,
}

/// Path to `<players_dir>/live-state.json` for `state`.
pub(crate) fn checkpoint_path(state: &AppState) -> PathBuf {
    state.seats().directory().join(LIVE_STATE_FILE)
}

/// Captures a baseline [`LiveSessionCheckpoint`] from the current live `AppState` (heard
/// transcript, open player ask, TV backdrop media, and story title/location).
pub(crate) fn snapshot_from_state(state: &AppState, adventure_mode: &str) -> LiveSessionCheckpoint {
    let snapshot = state.playground().snapshot();
    let (adventure_title, current_location) = match snapshot.scene.story {
        df_playground::overlay::Edit::Set(mark) => (
            mark.title,
            mark.progress
                .and_then(|progress| progress.title)
                .unwrap_or_default(),
        ),
        df_playground::overlay::Edit::Keep | df_playground::overlay::Edit::Clear => {
            (String::new(), String::new())
        }
    };
    let active_plate_media = match state.playground().scene_backdrop() {
        df_playground::overlay::Edit::Set(image) if !image.media.trim().is_empty() => {
            Some(image.media)
        }
        _ => None,
    };
    let (heard, active_ask_prompt, active_ask_note, active_cards) = {
        let talk = state.seats().talk();
        let heard = talk
            .snapshot_heard()
            .into_iter()
            .map(|line| PersistedHeardLine {
                speaker: line.speaker,
                text: line.text,
            })
            .collect();
        let ask = (1..=crate::engine::limits::DEV_SEAT_COUNT).find_map(|seat| talk.ask_of(seat));
        let prompt = ask.map(|ask| ask.prompt.clone());
        let note = ask.and_then(|ask| ask.note.clone());
        let cards = ask.map(|ask| ask.cards.clone()).unwrap_or_default();
        (heard, prompt, note, cards)
    };
    LiveSessionCheckpoint {
        in_play: true,
        adventure_title,
        adventure_mode: adventure_mode.to_owned(),
        current_location,
        turn_number: 0,
        turns_since_last_plate: 0,
        active_plate_media,
        scene_npcs: Vec::new(),
        recent_rolls: Vec::new(),
        heard,
        active_ask_prompt,
        active_ask_note,
        active_cards,
        world_atlas: state.narrative().atlas_snapshot(),
        witnessed_beats: Vec::new(),
        story_leads: Vec::new(),
        last_camera_shot: None,
    }
}

/// Atomically saves `checkpoint` to `<players_dir>/live-state.json` (best-effort; never panics).
pub(crate) fn save_checkpoint(state: &AppState, checkpoint: &LiveSessionCheckpoint) {
    let dir = state.seats().directory();
    if let Err(reason) = save_checkpoint_to_dir(dir, checkpoint) {
        state.record_line(format!("SEAT live_state_save_failed reason={reason}"));
    }
}

fn save_checkpoint_to_dir(
    directory: &Path,
    checkpoint: &LiveSessionCheckpoint,
) -> Result<(), &'static str> {
    let bytes = serde_json::to_vec_pretty(checkpoint).map_err(|_| "serialize")?;
    crate::atomic_file::write_atomically(directory, LIVE_STATE_FILE, &bytes).map_err(|_| "io")
}

/// Loads `<players_dir>/live-state.json` when present and valid; returns `None` if absent or
/// unreadable.
pub(crate) fn load_checkpoint(state: &AppState) -> Option<LiveSessionCheckpoint> {
    load_checkpoint_from_dir(state.seats().directory())
}

fn load_checkpoint_from_dir(directory: &Path) -> Option<LiveSessionCheckpoint> {
    let path = directory.join(LIVE_STATE_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return None,
        Err(_) => return None,
    };
    serde_json::from_slice(&bytes).ok()
}

/// Deletes `<players_dir>/live-state.json` (called on `PauseSave` back to lobby or `EndSession`).
pub(crate) fn clear_checkpoint(state: &AppState) {
    let path = checkpoint_path(state);
    if let Err(error) = std::fs::remove_file(&path)
        && error.kind() != ErrorKind::NotFound
    {
        state.record_line(format!(
            "SEAT live_state_clear_failed cause={}",
            error.kind()
        ));
    }
}

/// Loads an existing SAM3 `<media>.layout.json` from `assets/layouts/` (digest-verified) or
/// `assets/media/` when available. Blocking.
pub(crate) fn load_plate_layout(
    media_dir: &Path,
    layouts_dir: &Path,
    media: &str,
) -> Option<SceneLayout> {
    if check_picture_name(media).is_err() {
        return None;
    }
    if let Ok(Some(layout)) = current_layout(media_dir, layouts_dir, media) {
        return Some(layout);
    }
    read_layout(media_dir, media).ok().flatten()
}

/// Restores a standalone session into active play from `checkpoint`:
/// 1. Loads `seat-book.json` (restoring persisted `host_seat`) and ensures every seated player has
///    a bound persona.
/// 2. Transitions the standalone engine from `lobby` into active play with all seated players
///    joined and ready.
/// 3. Restores the Story transcript (`SeatTalk::restore_heard`) and re-posts the active `Ask` for
///    all seated players.
/// 4. Restores the TV scene backdrop (`active_plate_media`, attaching its stored SAM3
///    `<media>.layout.json` when present) and story progress badge.
///
/// Returns `true` when the checkpoint was `in_play` and restored.
pub(crate) async fn restore_live_session(
    state: &Arc<AppState>,
    checkpoint: &LiveSessionCheckpoint,
) -> bool {
    if !checkpoint.in_play {
        return false;
    }
    let _ = super::lobby::engine_started(state).await;

    // 1. Open seat book (restoring persisted host_seat) and ensure seated personas are bound.
    let (seat_ids, hero_ids) = match state.seats().open().await {
        Ok(mut open) => {
            let mut records = open.books().records().to_vec();
            records.sort_by_key(|record| record.seat);
            let mut changed = false;
            let mut seat_ids = Vec::with_capacity(records.len());
            let mut hero_ids = Vec::new();
            for record in &records {
                seat_ids.push(record.seat);
                if let Some(hero_id) = record.hero {
                    hero_ids.push(hero_id);
                }
                if record.persona.is_none() {
                    let persona = record.hero.map_or_else(
                        || format!("seat-{}", record.seat),
                        |hero_id| format!("hero-{hero_id}"),
                    );
                    if open
                        .books()
                        .bind_persona(record.seat, Some(&persona))
                        .is_ok()
                    {
                        changed = true;
                    }
                }
            }
            if changed {
                let _ = open.save(Book::Seats).await;
            }
            (seat_ids, hero_ids)
        }
        Err(_) => (Vec::new(), Vec::new()),
    };

    // 2. Seat and ready every player in the standalone engine, then transition lobby -> play.
    if let Ok(engine) = state.engine()
        && !seat_ids.is_empty()
    {
        for &seat in &seat_ids {
            let _ = super::table::sit_down(engine, seat).await;
            let _ = super::table::act(engine, seat, LobbyAction::Ready).await;
        }
        let starter = state
            .seats()
            .host_seat()
            .filter(|host| seat_ids.contains(host))
            .or_else(|| seat_ids.first().copied());
        if let Some(seat) = starter {
            let _ = super::table::act(engine, seat, LobbyAction::Start).await;
        }
    }

    // 2b. Self-heal any seated hero whose inventory is missing from `WorldBook` (`ALPHA-108`).
    for hero_id in hero_ids {
        let owner = crate::creation::rules::sheet_id(hero_id);
        if !state
            .world_book()
            .snapshot()
            .inventories
            .contains_key(&owner)
        {
            let _ = crate::creation::hydrate_missing_hero_inventory(state, &owner).await;
        }
    }

    // 3. Restore transcript lines, voice toggle, and active prompt for all seated players.
    let saved_lines: Vec<SavedLine> = checkpoint
        .heard
        .iter()
        .map(|line| SavedLine {
            speaker: line.speaker.clone(),
            text: line.text.clone(),
        })
        .collect();
    let stt_on = state.playground().snapshot().controls.stt_on;
    {
        let mut talk = state.seats().talk();
        talk.restore_heard(&seat_ids, &saved_lines);
        if stt_on {
            for &seat in &seat_ids {
                talk.set_stt(seat, true);
            }
        }
        if !seat_ids.is_empty() {
            let prompt = checkpoint
                .active_ask_prompt
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .unwrap_or(DEFAULT_RESTORED_PROMPT)
                .to_owned();
            let note = checkpoint
                .active_ask_note
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned);
            talk.ask(
                &seat_ids,
                Asking {
                    kind: AskKind::Line,
                    prompt,
                    cards: checkpoint.active_cards.clone(),
                    note,
                },
            );
        }
    }

    // 4. Restore the TV scene fixture, backdrop plate (+ stored SAM3 layout), and story badge.
    state.seats().lobby().forget();
    let _ = crate::playground::go_fixture(state, &state.playground().files().lobby_fixture()).await;

    let files = state.playground().files();
    let media_dir = media_directory(files);
    let layouts_dir = files.assets().join(LAYOUT_DIRECTORY);
    let plate_candidate = checkpoint
        .active_plate_media
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty() && check_picture_name(name).is_ok())
        .map(str::to_owned);

    let (backdrop_media, backdrop_layout, plate_kind) = match plate_candidate {
        Some(media) if media_dir.join(&media).is_file() => {
            let media_for_task = media.clone();
            let layout = tokio::task::spawn_blocking(move || {
                load_plate_layout(&media_dir, &layouts_dir, &media_for_task)
            })
            .await
            .ok()
            .flatten();
            (media, layout, PlateKind::Room)
        }
        _ => (
            crate::narrative::OPENING_BACKDROP.to_owned(),
            None,
            PlateKind::default(),
        ),
    };
    let has_layout = backdrop_layout.is_some();

    let mut changes = vec![
        SceneChange::Home {
            edit: HomeEdit::Clear {},
        },
        SceneChange::Screen {
            edit: ScreenEdit::LobbyClear {},
        },
        SceneChange::Screen {
            edit: ScreenEdit::LoadingClear {},
        },
        SceneChange::Image {
            slot: ImageSlot::TvBackdrop,
            media: backdrop_media.clone(),
            caption: None,
            rotation_degrees: 0,
            slide: None,
            layout: backdrop_layout,
            plate: plate_kind,
        },
    ];
    let title = checkpoint.adventure_title.trim();
    let location = checkpoint.current_location.trim();
    if !title.is_empty() || !location.is_empty() {
        changes.push(SceneChange::Story {
            mark: StoryMark {
                title: if title.is_empty() {
                    "Adventure".to_owned()
                } else {
                    title.to_owned()
                },
                progress: Some(Progress {
                    index: 1,
                    total: 1,
                    title: (!location.is_empty()).then(|| location.to_owned()),
                }),
            },
        });
    }
    let _ = crate::playground::apply_scene_changes(state, changes).await;
    state.announce_change();
    state.record_line_and_echo(format!(
        "SEAT live_session_restored turn={} location={:?} plate={} layout={} heard={} seats={}",
        checkpoint.turn_number,
        checkpoint.current_location,
        backdrop_media,
        has_layout,
        saved_lines.len(),
        seat_ids.len()
    ));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observe::{HostEventSink, WallClock};
    use crate::playground::PlaygroundFiles;
    use crate::seat::book::Holder;
    use crate::seat::key::KeyHash;
    use df_playground::overlay::Edit;
    use df_playground::seat::wire::hex_digits;
    use df_scene_layout::{PictureBinding, RegionGeometry, SceneRegion};

    fn test_state() -> (tempfile::TempDir, Arc<AppState>) {
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        let fixtures = assets.join("fixtures");
        let media = assets.join("media");
        let layouts = assets.join(LAYOUT_DIRECTORY);
        let pkg = dir.path().join("pkg");
        std::fs::create_dir_all(&fixtures).unwrap();
        std::fs::create_dir_all(&media).unwrap();
        std::fs::create_dir_all(&layouts).unwrap();
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            fixtures.join("painters_day.json"),
            r#"{
                "name": "Lobby",
                "description": "Test fixture",
                "tv": {
                    "place": "",
                    "status": {"kind": "ok"},
                    "caption": null,
                    "backdrop": null,
                    "card": null,
                    "pills": {"logo": "inline"},
                    "party": [],
                    "seats": null,
                    "roleplay": {"title": null, "bubbles": [], "caption": null},
                    "elements": []
                },
                "phone": {
                    "hero": "The painter",
                    "goal": null,
                    "status": {"kind": "ok"},
                    "narration": [],
                    "suggested": [],
                    "groups": [],
                    "unavailable": [],
                    "note": null,
                    "image": null
                }
            }"#,
        )
        .unwrap();
        let files = PlaygroundFiles::new(assets, pkg);
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            HostEventSink::new(log, Arc::new(WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        crate::engine::routes::start_standalone_engine(&state).expect("starts standalone engine");
        (dir, state)
    }

    #[test]
    fn live_state_checkpoint_saves_loads_and_clears_atomically() {
        let (_dir, state) = test_state();
        assert_eq!(load_checkpoint(&state), None);

        let checkpoint = LiveSessionCheckpoint {
            in_play: true,
            adventure_title: "Lantern Crossroads".to_owned(),
            adventure_mode: "free_roam".to_owned(),
            current_location: "Wayfarer's Rest".to_owned(),
            turn_number: 4,
            turns_since_last_plate: 1,
            active_plate_media: Some("scene-4.png".to_owned()),
            scene_npcs: vec![PersistedSceneNpc {
                name: "Bram".to_owned(),
                look: "weathered innkeeper".to_owned(),
                voice_gender: "male".to_owned(),
                voice_age: "adult".to_owned(),
                portrait_media: Some("npc-portrait-demo-bram.png".to_owned()),
            }],
            recent_rolls: vec!["Perception 16 vs DC 12 (success)".to_owned()],
            heard: vec![
                PersistedHeardLine {
                    speaker: None,
                    text: "The hearth crackles warmly.".to_owned(),
                },
                PersistedHeardLine {
                    speaker: Some("hero-1".to_owned()),
                    text: "I ask Bram about the missing bell.".to_owned(),
                },
            ],
            active_ask_prompt: Some("Bram leans across the counter. What do you say?".to_owned()),
            active_ask_note: Some("He glances toward the cellar door.".to_owned()),
            active_cards: vec![SuggestedLine {
                label: "Ask about the cellar".to_owned(),
                line: "I ask Bram why he keeps eyeing the cellar door.".to_owned(),
                thing: None,
            }],
            world_atlas: Some(crate::world::atlas::WorldAtlas::seed_free_roam()),
            witnessed_beats: vec![WitnessedBeat {
                place_id: "wayfarers_rest".to_owned(),
                turn: 4,
                speaker: Some("hero-1".to_owned()),
                text: "I ask Bram about the missing bell.".to_owned(),
            }],
            story_leads: vec![
                "12 gp Carters' Guild bounty to trace the mud-crusted wagon".to_owned(),
            ],
            last_camera_shot: Some("two_shot".to_owned()),
        };

        save_checkpoint(&state, &checkpoint);
        let loaded = load_checkpoint(&state).expect("loads saved checkpoint");
        assert_eq!(loaded, checkpoint);

        clear_checkpoint(&state);
        assert_eq!(load_checkpoint(&state), None);

        // Legacy live-state.json entries without `voice_age` or `portrait_media` deserialize.
        let legacy: PersistedSceneNpc = serde_json::from_str(
            r#"{"name":"Bram","look":"weathered innkeeper","voice_gender":"male"}"#,
        )
        .expect("legacy PersistedSceneNpc deserializes");
        assert_eq!(legacy.voice_age, "adult");
        assert_eq!(legacy.portrait_media, None);
    }

    #[tokio::test]
    async fn live_state_restore_transitions_engine_and_restores_transcript_ask_and_plate_layout() {
        let (dir, state) = test_state();
        let plate_bytes = b"\x89PNG\r\n\x1a\nrestored-plate";
        let media_dir = dir.path().join("assets").join("media");
        let layouts_dir = dir.path().join("assets").join(LAYOUT_DIRECTORY);
        std::fs::write(media_dir.join("scene-4.png"), plate_bytes).unwrap();
        let digest = df_imagery::oneshot_segment::picture_sha256(plate_bytes);
        let region = SceneRegion::new(
            df_scene_layout::region_id(b"bram"),
            RegionGeometry {
                left_permille: 100,
                top_permille: 150,
                right_permille: 300,
                bottom_permille: 900,
                head_x_permille: 200,
                head_y_permille: 200,
            },
            950,
        )
        .unwrap()
        .with_label(Some("bram".to_owned()));
        let layout = SceneLayout::new(
            PictureBinding {
                name: "scene-4.png".to_owned(),
                sha256: digest,
                width_px: 1536,
                height_px: 1024,
            },
            "sam-3.1",
            "person",
            vec![region],
        );
        crate::locate::write_layout(&layouts_dir, "scene-4.png", &layout).unwrap();

        let key_hash = KeyHash::of(&hex_digits(&[0x77; 32]));
        {
            let mut open = state.seats().open().await.unwrap();
            open.books().seat(&key_hash, 1, Holder::Guest, "Alice", 10);
            let hero = open.books().add_hero(1, "Lyra", "Elf", "Wizard").unwrap();
            open.books().choose_hero(&key_hash, hero.id).unwrap();
            open.books().set_host_seat(Some(1));
            open.save(Book::Seats).await.unwrap();
            open.save(Book::Heroes).await.unwrap();
        }

        // Simulate a fresh restart by constructing a new AppState over the same directory.
        let files = PlaygroundFiles::new(dir.path().join("assets"), dir.path().join("pkg"));
        let log = Arc::new(crate::event_log::EventLog::default());
        let restarted = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            HostEventSink::new(log, Arc::new(WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        crate::engine::routes::start_standalone_engine(&restarted).unwrap();

        let checkpoint = LiveSessionCheckpoint {
            in_play: true,
            adventure_title: "Lantern Crossroads".to_owned(),
            adventure_mode: "free_roam".to_owned(),
            current_location: "Wayfarer's Rest".to_owned(),
            turn_number: 3,
            turns_since_last_plate: 0,
            active_plate_media: Some("scene-4.png".to_owned()),
            scene_npcs: Vec::new(),
            recent_rolls: Vec::new(),
            heard: vec![PersistedHeardLine {
                speaker: None,
                text: "Lanternlight glows over the tavern counter.".to_owned(),
            }],
            active_ask_prompt: Some("What do you do next?".to_owned()),
            active_ask_note: Some("Bram awaits your reply.".to_owned()),
            active_cards: vec![
                SuggestedLine {
                    label: "Question Bram".to_owned(),
                    line: "I lean over the oak bar and ask Bram about the missing bell.".to_owned(),
                    thing: None,
                },
                SuggestedLine {
                    label: "Check the cellar door".to_owned(),
                    line: "I step toward the iron-banded cellar door and listen closely."
                        .to_owned(),
                    thing: None,
                },
            ],
            world_atlas: None,
            witnessed_beats: Vec::new(),
            story_leads: Vec::new(),
            last_camera_shot: None,
        };

        assert!(restore_live_session(&restarted, &checkpoint).await);
        assert_eq!(restarted.seats().host_seat(), Some(1));
        assert!(!crate::seat::lobby::gathering(&restarted).await);

        let ask = restarted
            .seats()
            .talk()
            .ask_of(1)
            .cloned()
            .expect("active ask restored for seat 1");
        assert_eq!(ask.prompt, "What do you do next?");
        assert_eq!(ask.note.as_deref(), Some("Bram awaits your reply."));
        assert_eq!(
            ask.cards.len(),
            2,
            "restored Ask must preserve active_cards"
        );
        assert_eq!(ask.cards[0].label, "Question Bram");
        assert_eq!(ask.cards[1].label, "Check the cellar door");

        let lines = restarted.seats().talk().story_lines("hero-1");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Lanternlight glows over the tavern counter.");

        let Edit::Set(backdrop) = restarted.playground().scene_backdrop() else {
            panic!("restored TV scene backdrop must be set");
        };
        assert_eq!(backdrop.media, "scene-4.png");
        assert!(
            backdrop.layout.is_some(),
            "restored backdrop must attach stored SAM3 layout"
        );
    }
}
