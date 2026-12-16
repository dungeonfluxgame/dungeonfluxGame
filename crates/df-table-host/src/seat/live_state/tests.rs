//! Unit and integration tests for live-session checkpointing, clue reconciliation, and restart
//! recovery.

use std::collections::BTreeMap;
use std::sync::Arc;

use df_playground::clues::ClueNote;
use df_playground::overlay::Edit;
use df_playground::scene::{StoryboardInset, VisualDisplayMode};
use df_playground::seat::wire::{AskKind, SuggestedLine, hex_digits};
use df_scene_layout::{PictureBinding, RegionGeometry, SceneLayout, SceneRegion};

use super::checkpoint::{
    LiveSessionCheckpointWire, checkpoint_path, load_checkpoint_wire_from_dir,
};
use super::restore::restore_live_session;
use super::{
    LiveSessionCheckpoint, MAXIMUM_CLUE_DETAIL_CHARS, PersistedCluesState, PersistedHeardLine,
    PersistedSceneNpc, WitnessedBeat, clear_checkpoint, load_checkpoint, save_checkpoint,
    save_clues_state, truncate_clue_text,
};
use crate::locate::LAYOUT_DIRECTORY;
use crate::observe::{HostEventSink, WallClock};
use crate::playground::PlaygroundFiles;
use crate::seat::book::{Book, Holder};
use crate::seat::key::KeyHash;
use crate::seat::talk::Asking;
use crate::state::AppState;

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
            present_npcs: vec!["Bram".to_owned()],
        }],
        story_leads: vec!["12 gp Carters' Guild bounty to trace the mud-crusted wagon".to_owned()],
        last_camera_shot: Some("two_shot".to_owned()),
        hero_visual_conditions: BTreeMap::from([(1, "rain-soaked cloak".to_owned())]),
        npc_voice_aliases: BTreeMap::from([(
            "nell_bracken".to_owned(),
            "woman_beneath_the_stall".to_owned(),
        )]),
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
                line: "I step toward the iron-banded cellar door and listen closely.".to_owned(),
                thing: None,
            },
        ],
        world_atlas: None,
        witnessed_beats: Vec::new(),
        story_leads: Vec::new(),
        last_camera_shot: None,
        hero_visual_conditions: BTreeMap::new(),
        npc_voice_aliases: BTreeMap::new(),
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

#[tokio::test]
async fn clues_sidecar_persists_images_prunes_dismissed_leads_and_restores_across_restarts() {
    let (dir, state) = test_state();
    let media_dir = dir.path().join("assets").join("media");
    std::fs::write(media_dir.join("clue-a-1.png"), b"\x89PNG\r\n\x1a\na").unwrap();
    std::fs::write(media_dir.join("clue-a-2.png"), b"\x89PNG\r\n\x1a\nb").unwrap();

    let mut clues = PersistedCluesState::default();
    clues.notes.push(ClueNote {
        id: "clue_a".to_owned(),
        name: "Wax Seal".to_owned(),
        detail: "Found in the cellar.".to_owned(),
        worked_out: false,
        picture: Some("clue-a-1.png".to_owned()),
        pictures: vec!["clue-a-2.png".to_owned(), "missing-file.png".to_owned()],
    });
    clues.record_dismissed(
        ClueNote {
            id: "clue_b".to_owned(),
            name: "Old Rumour".to_owned(),
            detail: "A stale tavern whisper.".to_owned(),
            worked_out: false,
            picture: None,
            pictures: Vec::new(),
        },
        1,
    );
    save_clues_state(&state, &clues);

    // Saving a checkpoint must prune story_leads matching dismissed_clues.
    let checkpoint = LiveSessionCheckpoint {
        in_play: true,
        adventure_title: "Lantern Crossroads".to_owned(),
        adventure_mode: "free_roam".to_owned(),
        current_location: "Wayfarer's Rest".to_owned(),
        turn_number: 2,
        turns_since_last_plate: 0,
        active_plate_media: None,
        scene_npcs: Vec::new(),
        recent_rolls: Vec::new(),
        heard: Vec::new(),
        active_ask_prompt: None,
        active_ask_note: None,
        active_cards: Vec::new(),
        world_atlas: None,
        witnessed_beats: Vec::new(),
        story_leads: vec![
            "Old Rumour: A stale tavern whisper.".to_owned(),
            "Fresh Lead: Muddy boots behind the mill.".to_owned(),
        ],
        last_camera_shot: None,
        hero_visual_conditions: BTreeMap::new(),
        npc_voice_aliases: BTreeMap::new(),
    };
    save_checkpoint(&state, &checkpoint);
    let saved_cp = load_checkpoint(&state).expect("checkpoint loads");
    assert_eq!(
        saved_cp.story_leads,
        vec!["Fresh Lead: Muddy boots behind the mill.".to_owned()],
        "dismissed clue must be pruned from story_leads on checkpoint"
    );

    // Restoring the session keeps existing media files, drops missing files, restores fresh
    // leads, and suppresses dismissed clues.
    assert!(restore_live_session(&state, &saved_cp).await);
    let Edit::Set(board) = state.playground().snapshot().scene.clues else {
        panic!("restored session must populate the clue board");
    };
    assert_eq!(board.notes.len(), 2);
    let restored_a = board.note("clue_a").expect("clue_a restored");
    assert_eq!(
        restored_a.all_pictures(),
        vec!["clue-a-1.png", "clue-a-2.png"],
        "valid multi-image evidence must survive restart and missing files must be pruned"
    );
    assert!(
        board.notes.iter().all(|note| note.name != "Old Rumour"),
        "dismissed clue must not reappear on restart"
    );
}

#[test]
fn duplicate_clue_insertion_and_reconciliation_are_clean_noops() {
    let policy = df_roleplay_script::JournalPolicyOutput::default();
    let mut clues = PersistedCluesState::default();
    let primary = ClueNote {
        id: "road_declared_closed".to_owned(),
        name: "A Road Declared Closed".to_owned(),
        detail: "The charter seals the northern road until further notice.".to_owned(),
        worked_out: false,
        picture: Some("clue-road-1.png".to_owned()),
        pictures: Vec::new(),
    };
    assert!(clues.upsert_note_with_policy(primary.clone(), &policy));

    // Re-inserting with different casing, extra whitespace, and a different fallback id
    // must be a clean no-op without duplicating the clue.
    let duplicate_by_title = ClueNote {
        id: "lead-deadbeef".to_owned(),
        name: "  a road declared closed  ".to_owned(),
        detail: "Duplicate copy from flat story_leads.".to_owned(),
        worked_out: false,
        picture: None,
        pictures: Vec::new(),
    };
    assert!(!clues.upsert_note_with_policy(duplicate_by_title.clone(), &policy));
    assert_eq!(clues.notes.len(), 1);
    assert_eq!(clues.notes[0].id, "road_declared_closed");

    // Reconciling board_notes that carry both a lead-hashed copy and an identical title
    // copy must collapse into a single canonical clue preserving its evidence picture.
    let board_notes = vec![
        duplicate_by_title,
        ClueNote {
            id: "lead-cafebabe".to_owned(),
            name: "A Road Declared Closed!".to_owned(),
            detail: "Second duplicate copy.".to_owned(),
            worked_out: false,
            picture: None,
            pictures: Vec::new(),
        },
    ];
    let (reconciled, changed) = clues.reconcile_board_notes_with_policy(&board_notes, &policy);
    assert!(changed);
    assert_eq!(reconciled.len(), 1);
    assert_eq!(reconciled[0].id, "road_declared_closed");
    assert_eq!(reconciled[0].all_pictures(), vec!["clue-road-1.png"]);
}

#[test]
fn truncate_clue_text_never_cuts_mid_word_and_prefers_sentence_boundaries() {
    let short = "The ledger bears a cracked-tower wax stamp.";
    assert_eq!(truncate_clue_text(short, MAXIMUM_CLUE_DETAIL_CHARS), short);

    let mid_word_case = "Saw a woman wearing a red wrist cord coming out of the cellar";
    let cut = truncate_clue_text(mid_word_case, 40);
    assert_eq!(cut, "Saw a woman wearing a red wrist cord…");
    assert!(cut.chars().count() <= 40);
    assert!(!cut.ends_with("co…"));

    let two_sentences =
        "The courier carried a cracked-tower wax stamp. A blue-coated man handed over a sack.";
    let sentence_cut = truncate_clue_text(two_sentences, 65);
    assert_eq!(
        sentence_cut,
        "The courier carried a cracked-tower wax stamp. …"
    );
    assert!(sentence_cut.chars().count() <= 65);
}

#[test]
fn clue_updates_preserve_prior_evidence_and_deduplicate_sentences() {
    let policy = df_roleplay_script::JournalPolicyOutput::default();
    let mut clues = PersistedCluesState::default();
    let initial = ClueNote {
        id: "courier_ledger".to_owned(),
        name: "Courier Ledger".to_owned(),
        detail: "The ledger bears a cracked-tower wax stamp.".to_owned(),
        worked_out: false,
        picture: None,
        pictures: Vec::new(),
    };
    assert!(clues.upsert_note_with_policy(initial, &policy));

    let updated = ClueNote {
        id: "courier_ledger".to_owned(),
        name: "Courier Ledger".to_owned(),
        detail: "A woman wearing a red wrist cord met the courier behind the tavern.".to_owned(),
        worked_out: false,
        picture: None,
        pictures: Vec::new(),
    };
    assert!(!clues.upsert_note_with_policy(updated, &policy));
    assert_eq!(
        clues.notes[0].detail,
        "The ledger bears a cracked-tower wax stamp. A woman wearing a red wrist cord met the courier behind the tavern."
    );

    // Re-applying an identical sentence with different casing/punctuation does not duplicate.
    let duplicate = ClueNote {
        id: "courier_ledger".to_owned(),
        name: "Courier Ledger".to_owned(),
        detail: "the ledger bears a cracked tower wax stamp!".to_owned(),
        worked_out: false,
        picture: None,
        pictures: Vec::new(),
    };
    assert!(!clues.upsert_note_with_policy(duplicate, &policy));
    assert_eq!(
        clues.notes[0].detail,
        "The ledger bears a cracked-tower wax stamp. A woman wearing a red wrist cord met the courier behind the tavern."
    );

    // Reconciling a board note with a newer fact preserves all prior saved evidence too.
    let (reconciled, _) = clues.reconcile_board_notes_with_policy(
        &[ClueNote {
            id: "courier_ledger".to_owned(),
            name: "Courier Ledger".to_owned(),
            detail: "The dockmaster signed page four.".to_owned(),
            worked_out: false,
            picture: None,
            pictures: Vec::new(),
        }],
        &policy,
    );
    assert_eq!(reconciled.len(), 1);
    assert!(
        reconciled[0]
            .detail
            .contains("The ledger bears a cracked-tower wax stamp.")
    );
    assert!(
        reconciled[0]
            .detail
            .contains("A woman wearing a red wrist cord met the courier behind the tavern.")
    );
    assert!(
        reconciled[0]
            .detail
            .contains("The dockmaster signed page four.")
    );
}

#[test]
fn distinct_physical_documents_stay_separate_selectable_clue_rows() {
    let policy = df_roleplay_script::JournalPolicyOutput::default();
    let mut clues = PersistedCluesState::default();
    let warrant = ClueNote {
        id: "road_warrant".to_owned(),
        name: "Road Closure Warrant".to_owned(),
        detail: "Signed by Magistrate Vane sealing the east road.".to_owned(),
        worked_out: false,
        picture: None,
        pictures: Vec::new(),
    };
    assert!(clues.upsert_note_with_policy(warrant, &policy));

    // A separate physical certificate reusing the same lead_key but carrying a distinct title
    // must remain its own selectable clue row with a unique id instead of collapsing into the
    // warrant row (`V73–74`).
    let certificate = ClueNote {
        id: "road_warrant".to_owned(),
        name: "Signed Burial Certificate".to_owned(),
        detail: "Issued by the sexton for an unnamed courier.".to_owned(),
        worked_out: false,
        picture: None,
        pictures: Vec::new(),
    };
    assert!(clues.upsert_note_with_policy(certificate, &policy));

    // A receipt with its own distinct lead_key also stays separate.
    let receipt = ClueNote {
        id: "foundry_assay_receipt".to_owned(),
        name: "Foundry Assay Receipt".to_owned(),
        detail: "Stamped for four ingots of bell bronze.".to_owned(),
        worked_out: false,
        picture: None,
        pictures: Vec::new(),
    };
    assert!(clues.upsert_note_with_policy(receipt, &policy));

    assert_eq!(clues.notes.len(), 3);
    assert_ne!(clues.notes[0].id, clues.notes[1].id);
    assert_ne!(clues.notes[1].id, clues.notes[2].id);
    assert_eq!(clues.notes[0].name, "Road Closure Warrant");
    assert_eq!(clues.notes[1].name, "Signed Burial Certificate");
    assert_eq!(clues.notes[2].name, "Foundry Assay Receipt");
}

#[tokio::test]
async fn live_state_persists_and_restores_per_seat_asks_with_legacy_compatibility() {
    let (_dir, state) = test_state();
    let key_one = KeyHash::of(&hex_digits(&[0x11; 32]));
    let key_two = KeyHash::of(&hex_digits(&[0x22; 32]));
    {
        let mut open = state.seats().open().await.unwrap();
        open.books().seat(&key_one, 1, Holder::Guest, "Alice", 10);
        let h1 = open
            .books()
            .add_hero(1, "Kaelen", "Human", "Fighter")
            .unwrap();
        open.books().choose_hero(&key_one, h1.id).unwrap();
        open.books().seat(&key_two, 2, Holder::Guest, "Bob", 11);
        let h2 = open.books().add_hero(2, "Lyra", "Elf", "Wizard").unwrap();
        open.books().choose_hero(&key_two, h2.id).unwrap();
        open.books().set_host_seat(Some(1));
        open.save(Book::Seats).await.unwrap();
        open.save(Book::Heroes).await.unwrap();
    }

    // Legacy JSON lacking `active_seat_asks` still deserializes cleanly.
    let legacy: LiveSessionCheckpointWire = serde_json::from_str(concat!(
        r#"{"in_play":true,"adventure_title":"Legacy","adventure_mode":"free_roam","#,
        r#""current_location":"Crossroads","turn_number":2,"turns_since_last_plate":0,"#,
        r#""scene_npcs":[],"recent_rolls":[],"heard":[],"active_ask_prompt":"What next?"}"#,
    ))
    .expect("legacy live-state.json deserializes");
    assert!(legacy.active_seat_asks.is_empty());

    // Post distinct per-seat asks on the live table, then save live-state.json.
    {
        let mut talk = state.seats().talk();
        talk.ask(
            &[1],
            Asking {
                kind: AskKind::Line,
                prompt: "Kaelen holds the doorway. How do you brace?".to_owned(),
                note: None,
                cards: vec![SuggestedLine {
                    label: "Bar the door".to_owned(),
                    line: "I wedge my shield across the oak door.".to_owned(),
                    thing: None,
                }],
            },
        );
        talk.ask(
            &[2],
            Asking {
                kind: AskKind::Line,
                prompt: "Lyra senses arcane static behind the ledger.".to_owned(),
                note: Some("Arcane resonance".to_owned()),
                cards: vec![SuggestedLine {
                    label: "Detect Magic".to_owned(),
                    line: "I weave Detect Magic over the ledger seal.".to_owned(),
                    thing: None,
                }],
            },
        );
    }
    let checkpoint = LiveSessionCheckpoint {
        in_play: true,
        adventure_title: "Lantern Crossroads".to_owned(),
        adventure_mode: "free_roam".to_owned(),
        current_location: "Wayfarer's Rest".to_owned(),
        turn_number: 5,
        active_ask_prompt: Some("What does the party do?".to_owned()),
        ..LiveSessionCheckpoint::default()
    };
    save_checkpoint(&state, &checkpoint);
    let raw_json = std::fs::read_to_string(checkpoint_path(&state)).expect("reads live-state.json");
    assert!(
        raw_json.contains("\"active_seat_asks\""),
        "live-state.json must persist per-seat active_seat_asks"
    );
    let loaded_wire = load_checkpoint_wire_from_dir(state.seats().directory()).expect("loads wire");
    assert_eq!(loaded_wire.active_seat_asks.len(), 2);

    // Clear live asks before restoring to prove restore rebuilds them from live-state.json.
    {
        let mut talk = state.seats().talk();
        talk.clear_ask(1);
        talk.clear_ask(2);
    }
    let loaded = load_checkpoint(&state).expect("loads per-seat checkpoint");
    assert!(restore_live_session(&state, &loaded).await);
    let talk = state.seats().talk();
    let ask1 = talk.ask_of(1).expect("seat 1 restored");
    let ask2 = talk.ask_of(2).expect("seat 2 restored");
    assert_eq!(ask1.prompt, "Kaelen holds the doorway. How do you brace?");
    assert_eq!(ask1.cards[0].label, "Bar the door");
    assert_eq!(ask2.prompt, "Lyra senses arcane static behind the ledger.");
    assert_eq!(ask2.cards[0].label, "Detect Magic");
    assert_eq!(ask2.note.as_deref(), Some("Arcane resonance"));
}

#[tokio::test]
async fn live_state_persists_and_restores_visual_mode_and_surviving_storyboard_insets() {
    let (dir, state) = test_state();
    let media_dir = dir.path().join("assets").join("media");
    std::fs::write(media_dir.join("room-anchor.png"), b"\x89PNG\r\n\x1a\nroom").unwrap();
    std::fs::write(media_dir.join("inset-keep.png"), b"\x89PNG\r\n\x1a\nkeep").unwrap();

    // Legacy live-state.json without visual_mode defaults cleanly to FullFrame.
    let legacy: LiveSessionCheckpointWire = serde_json::from_str(
        r#"{"in_play":true,"adventure_title":"Old","adventure_mode":"free_roam"}"#,
    )
    .expect("legacy live-state.json deserializes");
    assert_eq!(legacy.visual_mode, VisualDisplayMode::FullFrame);
    assert!(legacy.storyboard_insets.is_empty());

    let key_hash = KeyHash::of(&hex_digits(&[0x55; 32]));
    {
        let mut open = state.seats().open().await.unwrap();
        open.books().seat(&key_hash, 1, Holder::Guest, "Host", 10);
        let hero = open.books().add_hero(1, "Lyra", "Elf", "Wizard").unwrap();
        open.books().choose_hero(&key_hash, hero.id).unwrap();
        open.books().set_host_seat(Some(1));
        open.save(Book::Seats).await.unwrap();
        open.save(Book::Heroes).await.unwrap();
    }

    state
        .narrative()
        .set_visual_mode(VisualDisplayMode::CollagePip);
    state.narrative().push_storyboard_inset(StoryboardInset {
        id: 1,
        media: "inset-keep.png".to_owned(),
        caption: Some("A glint on the latch".to_owned()),
        speaker: Some("Bram".to_owned()),
        shot: Some("detail_insert".to_owned()),
    });
    state.narrative().push_storyboard_inset(StoryboardInset {
        id: 2,
        media: "inset-missing.png".to_owned(),
        caption: Some("Gone on disk".to_owned()),
        speaker: None,
        shot: Some("tight_dramatic".to_owned()),
    });

    let checkpoint = LiveSessionCheckpoint {
        in_play: true,
        adventure_title: "Lantern Crossroads".to_owned(),
        adventure_mode: "free_roam".to_owned(),
        current_location: "Wayfarer's Rest".to_owned(),
        turn_number: 4,
        active_plate_media: Some("room-anchor.png".to_owned()),
        ..LiveSessionCheckpoint::default()
    };
    save_checkpoint(&state, &checkpoint);

    // Fresh AppState over same directory restores visual_mode and prunes missing inset files.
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

    let loaded = load_checkpoint(&restarted).expect("loads checkpoint");
    assert!(restore_live_session(&restarted, &loaded).await);
    assert_eq!(
        restarted.narrative().visual_mode(),
        VisualDisplayMode::CollagePip
    );
    let Edit::Set(board) = restarted.playground().snapshot().scene.storyboard else {
        panic!("restored TV scene must carry storyboard board in collage mode");
    };
    assert_eq!(board.mode, VisualDisplayMode::CollagePip);
    assert_eq!(board.insets.len(), 1);
    assert_eq!(board.insets[0].media, "inset-keep.png");
}
