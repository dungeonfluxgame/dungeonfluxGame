use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use crate::atomic_file::write_atomically;
use crate::io_cause::IoCause;
use crate::persona::story::{Story, story_path};
use crate::seat::live_state::{CLUES_STATE_FILE, LIVE_STATE_FILE};
use crate::seat::request::SeatError;
use crate::seat::talk::SavedLine;
use crate::state::AppState;
use crate::world::document::SavedWorld;

use super::storage::read_save_with_limit;
use super::types::{STORY_MEMORY_FILE, STORY_SPINE_FILE};
use super::*;

#[test]
fn valid_save_ids_reject_traversal_and_punctuation() {
    assert!(is_valid_save_id("save-1796694080509"));
    assert!(is_valid_save_id("bell_before_dusk_1"));
    assert!(!is_valid_save_id(""));
    assert!(!is_valid_save_id("../escape"));
    assert!(!is_valid_save_id("save.json"));
    assert!(!is_valid_save_id("Save-Upper"));
}

#[test]
fn write_list_read_and_delete_round_trip_with_full_history() {
    let dir = tempfile::tempdir().expect("tempdir");
    let story: Story = serde_json::from_str(
        r#"{
          "title": "The Bell Before Dusk",
          "hook": "The moon-bell is gone from its tower.",
          "truth": "The reeve took it.",
          "culprit": "reeve1",
          "motive": "Debt",
          "scenes": [
            {
              "id": "opening", "place": "The market square",
              "dressing": [], "danger": "Watch", "music": "Calm"
            },
            {
              "id": "tower", "place": "The bell tower",
              "dressing": [], "danger": "Heights", "music": "Tense"
            }
          ],
          "characters": [],
          "evidence": [],
          "beats": []
        }"#,
    )
    .expect("minimal story");
    let save = SavedAdventure {
        schema: SAVED_ADVENTURE_SCHEMA,
        id: "save-1000".to_owned(),
        saved_at_ms: 1000,
        title: story.title.clone(),
        hook: story.hook.clone(),
        scene_index: 2,
        scene_count: story.scenes.len(),
        place_id: "tower".to_owned(),
        place_label: "The bell tower".to_owned(),
        clues_found: 2,
        party: vec![SavedHero {
            hero_id: 6,
            persona: "hero-6".to_owned(),
            name: "Maren".to_owned(),
            species: "Tiefling".to_owned(),
            class: "Cleric".to_owned(),
            look_key: "abcd1234".to_owned(),
            portrait: Some("portrait-6.png".to_owned()),
            reference_sheet: Some("ref-6.png".to_owned()),
            vitals: None,
            backstory: df_playground::pages::creation::HeroBackstory {
                quick: "Sworn to the lantern temple.".to_owned(),
                details: "Keeps a silver heron charm.".to_owned(),
            },
            base_backstory: Default::default(),
            base_picks: BTreeMap::from([("class".to_owned(), "cleric".to_owned())]),
            hero_revision: 2,
        }],
        story,
        transcript: vec![
            SavedLine {
                speaker: None,
                text: "The moon-bell is gone.".to_owned(),
            },
            SavedLine {
                speaker: Some("hero-6".to_owned()),
                text: "I examine the charge.".to_owned(),
            },
        ],
        runner: RunnerResumeState {
            history: vec!["hero-6: I examine the charge.".to_owned()],
            arrived: 0,
            step: 4,
            opening: false,
            after: Some("hero-6".to_owned()),
            story_struck: None,
            place_presence: BTreeMap::from([(
                "tower".to_owned(),
                vec!["elf".to_owned(), "wizard".to_owned()],
            )]),
            stage: None,
            stage_number: None,
            stage_look: None,
        },
        world: SavedWorld::default(),
        artifacts: SavedArtifacts {
            scene_plates: vec!["story-0834a2a8-opening.png".to_owned()],
            item_closeups: vec![SavedArtifactRef {
                id: "folded_charge".to_owned(),
                name: "Folded sealed charge".to_owned(),
                place: "opening".to_owned(),
                picture: Some("item-folded_charge.png".to_owned()),
                evidence: Some("evidence_sealed_charge".to_owned()),
            }],
            gallery_sheets: Vec::new(),
            hero_sheets: BTreeMap::from([("hero-6".to_owned(), "ref-6.png".to_owned())]),
        },
        stats: SessionStats {
            started_at_ms: 500,
            elapsed_ms: 500,
            pause_count: 1,
            turns_played: 4,
            lines_heard: 2,
            clues_seen: 2,
            clues_worked_out: 1,
            places_visited: 2,
            dangers_faced: 1,
            items_examined: 1,
            companions_gained: 1,
        },
        story_spine: None,
        live_checkpoint: None,
        clues_state: None,
        story_memory: None,
        story_runtime_v2: None,
        free_roam: false,
    };

    write_save(dir.path(), &save).expect("write");
    let list = list_summaries(dir.path());
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "save-1000");
    assert_eq!(list[0].scene_index, 2);
    assert_eq!(list[0].clues_found, 2);
    assert_eq!(list[0].party_names, vec!["Maren"]);

    let loaded = read_save(dir.path(), "save-1000").expect("read");
    assert_eq!(loaded.transcript.len(), 2);
    assert_eq!(loaded.runner.step, 4);
    assert_eq!(loaded.runner.history, vec!["hero-6: I examine the charge."]);
    assert_eq!(loaded.place_id, "tower");
    assert_eq!(
        loaded.party[0].backstory.quick,
        "Sworn to the lantern temple."
    );
    assert_eq!(loaded.artifacts.item_closeups.len(), 1);
    assert_eq!(loaded.stats.pause_count, 1);
    assert_eq!(loaded.stats.clues_worked_out, 1);

    assert!(delete_save(dir.path(), "save-1000").expect("delete"));
    assert!(list_summaries(dir.path()).is_empty());
}

#[test]
fn dev_rewind_restores_earlier_step_and_trims_newer_snapshots() {
    let dir = tempfile::tempdir().expect("tempdir");
    let story: Story = serde_json::from_str(
        r#"{
          "title": "The Bell Before Dusk",
          "hook": "The moon-bell is gone.",
          "truth": "The reeve took it.",
          "culprit": "reeve1",
          "motive": "Debt",
          "scenes": [
            {
              "id": "opening", "place": "Market Square",
              "dressing": [], "danger": "Watch", "music": "Calm"
            }
          ],
          "characters": [],
          "evidence": [],
          "beats": []
        }"#,
    )
    .expect("story");
    for step in [1_u64, 2, 3] {
        let save = SavedAdventure {
            schema: SAVED_ADVENTURE_SCHEMA,
            id: "save-rewind".to_owned(),
            saved_at_ms: 1000 + step,
            title: story.title.clone(),
            hook: story.hook.clone(),
            scene_index: 1,
            scene_count: 1,
            place_id: "opening".to_owned(),
            place_label: "Market Square".to_owned(),
            clues_found: usize::try_from(step).unwrap_or(0),
            party: Vec::new(),
            story: story.clone(),
            transcript: vec![SavedLine {
                speaker: None,
                text: format!("Step {step}"),
            }],
            runner: RunnerResumeState {
                step,
                history: vec![format!("turn {step}")],
                ..Default::default()
            },
            world: SavedWorld::default(),
            artifacts: SavedArtifacts::default(),
            stats: SessionStats::default(),
            story_spine: None,
            live_checkpoint: None,
            clues_state: None,
            story_memory: None,
            story_runtime_v2: None,
            free_roam: false,
        };
        write_save(dir.path(), &save).expect("write step");
    }
    let points = list_rewind_points(dir.path(), "save-rewind").expect("points");
    assert_eq!(points.len(), 3);

    let rewound = rewind_save(dir.path(), "save-rewind", RewindTarget::StepsBack(1))
        .expect("rewind 1 step back");
    assert_eq!(rewound.runner.step, 2);
    assert_eq!(rewound.clues_found, 2);
    assert_eq!(
        read_save(dir.path(), "save-rewind")
            .expect("read")
            .runner
            .step,
        2
    );

    let remaining = list_rewind_points(dir.path(), "save-rewind").expect("points after");
    assert_eq!(remaining.len(), 2);
    assert_eq!(remaining.last().map(|p| p.step), Some(2));
}

#[test]
fn save_id_rejects_windows_reserved_dos_device_names_and_read_rejects_oversize_and_symlinks() {
    for reserved in ["con", "prn", "aux", "nul", "com1", "com9", "lpt1", "lpt9"] {
        assert!(
            !is_valid_save_id(reserved),
            "reserved DOS device name {reserved} must be rejected"
        );
        assert!(matches!(
            read_save(Path::new("."), reserved),
            Err(SeatError::NothingToContinue)
        ));
    }
    assert!(is_valid_save_id("console-1"));
    assert!(is_valid_save_id("save-12345"));

    let dir = tempfile::tempdir().expect("tempdir");
    let big = dir.path().join("oversized.json");
    std::fs::write(&big, vec![b'x'; 512]).expect("write oversized");
    assert!(matches!(
        read_save_with_limit(dir.path(), "oversized", 128),
        Err(SeatError::Storage {
            cause: IoCause::InvalidData
        })
    ));

    let outside = dir.path().join("outside-target.txt");
    std::fs::write(&outside, b"{}").expect("write outside");
    let link = dir.path().join("linked.json");
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&outside, &link).is_ok();
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&outside, &link).is_ok();
    if linked {
        assert!(matches!(
            read_save(dir.path(), "linked"),
            Err(SeatError::Storage {
                cause: IoCause::InvalidData
            })
        ));
    }
}

fn test_app_state(dir: &Path) -> Arc<AppState> {
    let assets = dir.join("assets");
    let pkg = dir.join("pkg");
    std::fs::create_dir_all(&assets).expect("assets dir");
    std::fs::create_dir_all(&pkg).expect("pkg dir");
    let log = Arc::new(crate::event_log::EventLog::default());
    Arc::new(AppState::new(
        df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
        crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
        None,
        dir.to_path_buf(),
        crate::playground::PlaygroundFiles::new(assets, pkg),
    ))
}

#[tokio::test]
async fn free_roam_capture_clear_and_restore_roundtrips_sidecars_without_data_loss() {
    let dir = tempfile::tempdir().expect("tempdir");
    let app = test_app_state(dir.path());
    let players_dir = app.seats().directory().to_path_buf();
    std::fs::create_dir_all(&players_dir).expect("players dir");

    let spine_json = serde_json::json!({
        "schema": 1,
        "arc_title": "The Salt Lantern Pier",
        "arc_premise": "Fishermen vanish when the tide bells ring.",
        "active_goal": "Inspect the harbor watchhouse ledger.",
        "npc_canon": [{ "name": "Orrin Pike", "role": "Harbor watchman" }]
    });
    let checkpoint_json = serde_json::json!({
        "in_play": true,
        "adventure_title": "The Salt Lantern Pier",
        "adventure_mode": "free_roam",
        "current_location": "Salt Lantern Pier",
        "turn_number": 7,
        "turns_since_last_plate": 1,
        "active_plate_media": "plate-pier-01.png",
        "scene_npcs": [],
        "recent_rolls": [],
        "heard": [{ "speaker": null, "text": "The harbor bell tolls twice." }],
        "story_leads": ["Tide ledger: missing entries after midnight"],
        "world_atlas": {
            "active_region_id": "salt_coast",
            "party_location": "salt_lantern_pier",
            "regions": {
                "salt_coast": {
                    "id": "salt_coast",
                    "title": "Salt Coast",
                    "look": "Fog-draped granite quays.",
                    "nodes": {
                        "salt_lantern_pier": {
                            "id": "salt_lantern_pier",
                            "name": "Salt Lantern Pier",
                            "scale": "site",
                            "kind": "landmark",
                            "visibility": "visited",
                            "pos": [50, 56]
                        }
                    },
                    "edges": []
                }
            }
        }
    });
    let clues_json = serde_json::json!({
        "notes": [{
            "id": "lead-tide-ledger",
            "name": "Tide Ledger",
            "detail": "Missing entries after midnight.",
            "worked_out": false
        }],
        "dismissed_clues": [],
        "absorbed_ids": [],
        "images_generated": 0
    });
    let memory_json = serde_json::json!({
        "schema": 1,
        "facts": [{ "id": "fact_1", "text": "Ferryman charges 3 silver." }]
    });

    write_atomically(
        &players_dir,
        STORY_SPINE_FILE,
        &serde_json::to_vec_pretty(&spine_json).unwrap(),
    )
    .expect("write spine");
    write_atomically(
        &players_dir,
        LIVE_STATE_FILE,
        &serde_json::to_vec_pretty(&checkpoint_json).unwrap(),
    )
    .expect("write live-state");
    write_atomically(
        &players_dir,
        CLUES_STATE_FILE,
        &serde_json::to_vec_pretty(&clues_json).unwrap(),
    )
    .expect("write clues-state");
    write_atomically(
        &players_dir,
        STORY_MEMORY_FILE,
        &serde_json::to_vec_pretty(&memory_json).unwrap(),
    )
    .expect("write story-memory");
    assert!(
        !story_path(&app).exists(),
        "Free Roam session must have no story.json"
    );

    let saved = capture_live(
        &app,
        "save-freeroam-1".to_owned(),
        Vec::new(),
        RunnerResumeState::default(),
        true,
    )
    .await
    .expect("Free Roam capture_live succeeds without story.json");
    assert!(saved.free_roam);
    assert_eq!(saved.title, "The Salt Lantern Pier");
    assert_eq!(saved.place_id, "salt_lantern_pier");
    assert_eq!(saved.place_label, "Salt Lantern Pier");
    assert_eq!(saved.clues_found, 1);
    assert_eq!(saved.story_spine, Some(spine_json.clone()));
    assert_eq!(saved.live_checkpoint, Some(checkpoint_json.clone()));
    assert_eq!(saved.clues_state, Some(clues_json.clone()));
    assert_eq!(saved.story_memory, Some(memory_json.clone()));

    super::super::live_state::clear_checkpoint(&app);
    let _ = std::fs::remove_file(players_dir.join(STORY_MEMORY_FILE));
    assert!(!players_dir.join(STORY_SPINE_FILE).exists());
    assert!(!players_dir.join(LIVE_STATE_FILE).exists());
    assert!(!players_dir.join(CLUES_STATE_FILE).exists());
    assert!(!players_dir.join(STORY_MEMORY_FILE).exists());

    let reloaded = read_save(&saves_directory(&app), "save-freeroam-1").expect("read save");
    restore_live(&app, &reloaded, &[1])
        .await
        .expect("Free Roam restore_live succeeds");

    assert!(
        !story_path(&app).exists(),
        "Free Roam restore_live must not create a bogus story.json"
    );
    let restored_spine: serde_json::Value =
        serde_json::from_slice(&std::fs::read(players_dir.join(STORY_SPINE_FILE)).unwrap())
            .unwrap();
    let restored_checkpoint: serde_json::Value =
        serde_json::from_slice(&std::fs::read(players_dir.join(LIVE_STATE_FILE)).unwrap()).unwrap();
    let restored_clues: serde_json::Value =
        serde_json::from_slice(&std::fs::read(players_dir.join(CLUES_STATE_FILE)).unwrap())
            .unwrap();
    let restored_memory: serde_json::Value =
        serde_json::from_slice(&std::fs::read(players_dir.join(STORY_MEMORY_FILE)).unwrap())
            .unwrap();
    assert_eq!(restored_spine, spine_json);
    assert_eq!(restored_checkpoint, checkpoint_json);
    assert_eq!(restored_clues, clues_json);
    assert_eq!(restored_memory, memory_json);
}

#[test]
fn v1_saved_adventure_json_deserializes_with_backward_compatible_defaults() {
    let v1_json = r#"{
        "schema": 1,
        "id": "save-legacy-v1",
        "saved_at_ms": 1700000000000,
        "title": "The Bell Before Dusk",
        "hook": "The moon-bell is gone from its tower.",
        "scene_index": 1,
        "scene_count": 1,
        "place_id": "opening",
        "place_label": "Market Square",
        "clues_found": 0,
        "party": [],
        "story": {
            "title": "The Bell Before Dusk",
            "hook": "The moon-bell is gone from its tower.",
            "truth": "The reeve took it.",
            "culprit": "reeve1",
            "motive": "Debt",
            "scenes": [{
                "id": "opening",
                "place": "Market Square",
                "dressing": [],
                "danger": "Watch",
                "music": "Calm"
            }],
            "characters": [],
            "evidence": [],
            "beats": []
        },
        "transcript": [],
        "runner": {},
        "world": {},
        "artifacts": {},
        "stats": {}
    }"#;
    let loaded: SavedAdventure =
        serde_json::from_str(v1_json).expect("v1 SavedAdventure JSON must deserialize cleanly");
    assert_eq!(loaded.id, "save-legacy-v1");
    assert_eq!(loaded.story.title, "The Bell Before Dusk");
    assert!(!loaded.free_roam);
    assert!(loaded.story_spine.is_none());
    assert!(loaded.live_checkpoint.is_none());
    assert!(loaded.clues_state.is_none());
    assert!(loaded.story_memory.is_none());
}
