use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::future::BoxFuture;
use serde_json::json;

use df_ai::text::{TextOutcome, TextReceipt};
use df_ai::text_fixture::ScriptedBackend;
use df_playground::controls::ControlsChange;
use df_playground::overlay::Edit;
use df_playground::seat::wire::{SayKind, hex_digits};
use df_table::canvas::Canvas;
use df_table::kind::KindRegistry;

use super::turn_loop::{
    ArrivalMode, DamageState, DmLoopState, INSUFFICIENT_POOL_NOTICE, IncomingAction,
    MAXIMUM_NPC_EXCHANGE_BEATS, NPC_DIALOGUE_INSTRUCTION, NpcEpistemicContext, NpcSpeech,
    POST_ROLL_SETTLE_DELAY, PartyHeroSnapshot, STORYTELLER_TURN_INSTRUCTION, SceneNpc, StageLayer,
    TurnFactsContext, TurnFailure, VoiceAge, VoiceDelivery, VoiceGender, ask_storyteller_turn,
    asking_from_turn, build_npc_epistemic_facts, build_post_roll_action_text, build_turn_facts,
    collect_party_snapshot, enforce_arrival_staging, hero_presentation_and_pronouns,
    npc_dialogue_schema, parse_npc_dialogue_reply, parse_turn_response, present_npc_speech,
    present_player_speech, record_story_lead, resolve_exchange_target, resolve_thinking_region,
    sanitize_post_roll_turn, should_defer_arrival_npc, storyteller_turn_schema,
};
use super::*;
use crate::event_log::EventLog;
use crate::imagegen::{BackendError, BackendRequest, GeneratedImage, ImageBackend, ImageGenerator};
use crate::observe::{HostEventSink, WallClock};
use crate::playground::PlaygroundFiles;
use crate::seat::adventure::AdventureMode;
use crate::seat::book::{Book, Holder};
use crate::seat::key::KeyHash;
use crate::seat::talk::Line;
use crate::speech::Speech;
use crate::speech::provider::{
    ClipFormat, PortFuture, PortStatus, STT_MODEL, SpeechPort, Synthesis, SynthesisCall, TTS_MODEL,
    Transcription, TranscriptionCall, VoiceListing,
};
use crate::speech::request::SpeechError;
use crate::text::{BackendChoice, TextRuntime};

struct CountingTtsPort {
    calls: AtomicUsize,
    voices_called: Mutex<Vec<String>>,
    audio_bytes: Vec<u8>,
}

impl CountingTtsPort {
    fn new(audio_bytes: Vec<u8>) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            voices_called: Mutex::new(Vec::new()),
            audio_bytes,
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn voices_called(&self) -> Vec<String> {
        self.voices_called
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl SpeechPort for CountingTtsPort {
    fn status(&self) -> PortStatus {
        PortStatus {
            configured: true,
            missing: None,
            tts_model: TTS_MODEL,
            stt_model: STT_MODEL,
        }
    }

    fn synthesize(&self, call: SynthesisCall) -> PortFuture<'_, Result<Synthesis, SpeechError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.voices_called
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call.voice);
        let audio = self.audio_bytes.clone();
        Box::pin(async move {
            Ok(Synthesis {
                audio,
                format: ClipFormat::Mp3,
            })
        })
    }

    fn transcribe(
        &self,
        _call: TranscriptionCall,
    ) -> PortFuture<'_, Result<Transcription, SpeechError>> {
        Box::pin(async move {
            Ok(Transcription {
                text: "test".to_owned(),
                language: "eng".to_owned(),
                words: 1,
            })
        })
    }

    fn voices(&self) -> PortFuture<'_, Result<VoiceListing, SpeechError>> {
        Box::pin(async move { Ok(VoiceListing::Unlisted) })
    }
}

struct RecordedImageCall {
    text: String,
    width_px: u32,
    height_px: u32,
    has_base: bool,
    reference_count: usize,
}

struct RecordingImageBackend {
    calls: Mutex<Vec<RecordedImageCall>>,
    png: Vec<u8>,
    delay: Duration,
}

impl RecordingImageBackend {
    fn new() -> Arc<Self> {
        Self::with_delay(Duration::ZERO)
    }

    fn with_delay(delay: Duration) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            png: valid_3x2_png(),
            delay,
        })
    }

    fn prompts(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|call| call.text.clone())
            .collect()
    }

    fn calls(&self) -> Vec<RecordedImageCall> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|call| RecordedImageCall {
                text: call.text.clone(),
                width_px: call.width_px,
                height_px: call.height_px,
                has_base: call.has_base,
                reference_count: call.reference_count,
            })
            .collect()
    }
}

impl ImageBackend for RecordingImageBackend {
    fn name(&self) -> &'static str {
        "fake"
    }

    fn check(&self) -> Result<(), BackendError> {
        Ok(())
    }

    fn generate<'a>(
        &'a self,
        request: &'a BackendRequest,
        _deadline: Duration,
    ) -> BoxFuture<'a, Result<GeneratedImage, BackendError>> {
        let png = self.png.clone();
        let delay = self.delay;
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(RecordedImageCall {
                text: request.text.clone(),
                width_px: request.width_px,
                height_px: request.height_px,
                has_base: request.base.is_some(),
                reference_count: request.references.len(),
            });
        Box::pin(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            Ok(GeneratedImage {
                bytes: png,
                mime: "image/png".to_owned(),
                width_px: 15,
                height_px: 10,
                sha256_hex: "00".repeat(32),
                duration: Duration::from_millis(5),
                input_tokens: None,
                output_tokens: None,
                cleanup: None,
            })
        })
    }
}

fn valid_3x2_png() -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 15, 10);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    writer
        .write_image_data(&vec![120_u8; 15 * 10 * 3])
        .expect("png data");
    drop(writer);
    bytes
}

fn build_test_app() -> (tempfile::TempDir, Arc<AppState>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let assets = dir.path().join("assets");
    let fixtures = assets.join("fixtures");
    let media = assets.join("media");
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(&fixtures).unwrap();
    std::fs::create_dir_all(&media).unwrap();
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(assets.join("index.html"), "<!doctype html><html>ok</html>").unwrap();
    std::fs::write(media.join("tv-lobby-hall.png"), valid_3x2_png()).unwrap();
    std::fs::write(
        assets.join("voices.json"),
        r#"{
            "default": "SAz9YHcvj6GT2YYXdXww",
            "voices": {
                "narrator": "onwK4e9ZLuTAKqWW03F9",
                "innkeeper": "JBFqnCBsd6RMkjVDRZzb",
                "apothecary": "EXAVITQu4vr4xnSDxMaL"
            }
        }"#,
    )
    .unwrap();
    let fixture_src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/playground/fixtures/painters_day.json");
    std::fs::copy(&fixture_src, fixtures.join("painters_day.json"))
        .expect("copy painters_day.json");
    let files = PlaygroundFiles::new(assets, pkg);
    let app = Arc::new(AppState::new(
        Canvas::new(KindRegistry::default()),
        HostEventSink::new(Arc::new(EventLog::default()), Arc::new(WallClock)),
        None,
        dir.path().join("kinds"),
        files,
    ));
    crate::playground::reconcile_fixtures(&app).expect("reconcile fixtures");
    (dir, app)
}

async fn seat_test_hero(app: &AppState, seat: u64, name: &str) {
    let key = KeyHash::of(&hex_digits(&[u8::try_from(seat).unwrap_or(1); 32]));
    let mut open = app.seats().open().await.expect("open books");
    open.books().seat(&key, seat, Holder::Guest, name, 1);
    let hero = open
        .books()
        .add_hero(seat, name, "elf", "ranger")
        .expect("add hero");
    let _ = open.books().choose_hero(&key, hero.id);
    open.save(Book::Seats).await.expect("save seats");
    open.save(Book::Heroes).await.expect("save heroes");
}

#[tokio::test]
async fn free_roam_opening_emits_single_beat_and_never_loads_story_json() {
    let (dir, app) = build_test_app();
    seat_test_hero(&app, 1, "Aria").await;

    // Plant a legacy story.json that must NEVER bleed into Free Roam.
    let persona_dir = dir.path().join("assets").join("persona");
    std::fs::create_dir_all(&persona_dir).unwrap();
    std::fs::write(
        persona_dir.join("story.json"),
        r#"{
            "title": "A Wager Beneath Summer Lanterns",
            "hook": "Someone tampered with the lanterns at The Hearth & Hound Tavern.",
            "scenes": [{ "place": "The Hearth & Hound Tavern", "dressing": [], "danger": "smoke" }],
            "characters": [],
            "beats": []
        }"#,
    )
    .unwrap();

    // Enable TTS on controls and attach counting fake speech port.
    let port = CountingTtsPort::new(b"ID3-fake-mp3-audio-payload".to_vec());
    let speech = Speech::new(Arc::clone(&app), Arc::clone(&port) as Arc<dyn SpeechPort>);
    app.playground()
        .change_all(vec![ControlsChange::Tts(true)], &[], 0, |_| {})
        .expect("enable tts");
    app.set_speech(speech);

    app.narrative()
        .open_opening_scene(&app, AdventureMode::FreeRoam)
        .await;

    assert_eq!(
        port.calls(),
        1,
        "Free Roam opening must synthesize exactly 1 TTS beat"
    );

    let heard = app.seats().talk().snapshot_heard();
    assert_eq!(
        heard.len(),
        1,
        "Free Roam opening must record exactly 1 Story line"
    );
    assert!(
        !heard[0].text.contains("Summer Lanterns") && !heard[0].text.contains("Hearth & Hound"),
        "Free Roam must never leak story.json: {}",
        heard[0].text
    );

    let snapshot = app.playground().snapshot();
    match &snapshot.scene.story {
        Edit::Set(mark) => {
            assert_eq!(mark.title, "Free Roam");
            assert_ne!(mark.title, "A Wager Beneath Summer Lanterns");
        }
        other => panic!("expected StoryMark set on TV, got {other:?}"),
    }
    assert!(
        app.seats().talk().ask_of(1).is_some(),
        "seated player must receive opening Ask"
    );

    app.narrative().stop_dm_session();
}

#[tokio::test]
async fn narration_dwell_accounts_for_voice_clip_bytes_and_cancels_prior_timer() {
    assert_eq!(
        AppState::estimated_audio_duration(40_000),
        Duration::from_secs(10)
    );
    assert_eq!(
        AppState::narration_dwell_for_clip(Duration::from_secs(12), Some(80_000)),
        Duration::from_secs(25)
    );
    assert_eq!(
        AppState::narration_dwell_for_clip(Duration::from_secs(18), Some(4_000)),
        Duration::from_secs(18)
    );

    let (_dir, app) = build_test_app();
    let _ = crate::playground::apply_scene_changes(
        &app,
        vec![SceneChange::Narration {
            text: Some("First narration".to_owned()),
            speaker: Edit::Set("Storyteller".to_owned()),
            badge: Edit::Set(Glyph::Star),
            continue_label: Edit::Keep,
            voice: None,
            placement: None,
            progress: Edit::Keep,
        }],
    )
    .await;

    // Schedule a very short timer, then immediately replace it with a longer voiced dwell.
    app.schedule_dm_narration_clear_with_bytes(None, None, Duration::from_millis(30));
    app.schedule_dm_narration_clear_with_bytes(
        Some("voice-2.mp3".to_owned()),
        Some(40_000),
        Duration::from_secs(5),
    );

    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(
        matches!(app.playground().snapshot().scene.narration, Edit::Set(_)),
        "cancelling prior short timer must keep the newer narration box onscreen"
    );
}

#[tokio::test]
async fn autonomous_dm_loop_handles_multiple_turns_and_renders_scene_plates() {
    let (_dir, app) = build_test_app();
    seat_test_hero(&app, 1, "Aria").await;

    let image_backend = RecordingImageBackend::new();
    app.set_image_generator(Arc::new(ImageGenerator::new(
        Arc::clone(&image_backend) as Arc<dyn ImageBackend>
    )));

    let calls = Arc::new(AtomicUsize::new(0));
    let script = Arc::new(ScriptedBackend::new(
        vec![
            TextReceipt::from(TextOutcome::Answered(json!({
                "narration": "A hooded courier slips a wax-sealed parchment beneath the \
                              lantern post before vanishing into the alley.",
                "speaker": "Storyteller",
                "speaker_kind": "storyteller",
                "npc_speech": null,
                "scene_npcs": [],
                "location": "Old Lantern Alley",
                "prompt_for_party": "Do you break the seal or chase the courier down the alley?",
                "music_mood": "mystery",
                "camera_shot": "establishing_wide",
                "render_scene_plate": true,
                "scene_visual_prompt": "Rain-slicked cobblestone alley lit by iron wall \
                                        lanterns, a wax-sealed letter lying on a stone step, \
                                        shadowy figure turning a corner",
                "roll_request": {
                    "seat": 1,
                    "kind": "skill_check",
                    "ability": "wisdom",
                    "skill": "perception",
                    "dc_or_ac": 12,
                    "label": "Spot where the courier fled",
                    "target_name": null,
                    "weapon_name": null,
                    "damage_dice": null
                },
                "spatial_update": {
                    "action": "discover_and_move",
                    "id": "old_lantern_alley",
                    "name": "Old Lantern Alley",
                    "kind": "street",
                    "scale": "site",
                    "parent_id": null,
                    "edge_label": "Narrow cobbled side alley",
                    "edge_kind": "alley",
                    "compass": "e",
                    "summary": "A rain-slicked cobblestone alley lit by iron wall lanterns."
                },
                "discoveries": [],
                "place_mutations": [],
                "arrival_mode": "voluntary",
                "room_blueprint": {
                    "architecture": "Narrow cobblestone alley between damp brick tenements.",
                    "lighting": "Dim amber iron wall lanterns reflecting off wet stone.",
                    "palette": "Wet charcoal stone, mossy brick, and warm lantern amber.",
                    "entry_threshold": "Mouth of the alley off Lantern Crossroads.",
                    "zones": [
                        {
                            "id": "stone_step",
                            "name": "Lantern Step",
                            "screen_position": "foreground",
                            "description": "Worn stone step beneath a flickering wall lamp."
                        }
                    ]
                },
                "room_state_delta": {
                    "party_staging": {
                        "kind": "threshold",
                        "entrance": "Mouth of the alley off Lantern Crossroads."
                    },
                    "occupant_updates": [],
                    "state_changes_added": [],
                    "plate_dirty": false
                }
            }))),
            // Automatic post-roll resolution pass for Turn 1's Perception check (`ALPHA-115`).
            TextReceipt::from(TextOutcome::Answered(json!({
                "narration": "Your gaze catches the courier's wet bootprints ducking east toward \
                              the canal arches.",
                "speaker": "Storyteller",
                "speaker_kind": "storyteller",
                "npc_speech": null,
                "scene_npcs": [],
                "location": "Old Lantern Alley",
                "prompt_for_party": "Do you break the seal or chase the courier down the alley?",
                "music_mood": "mystery",
                "camera_shot": "detail_insert",
                "render_scene_plate": false,
                "scene_visual_prompt": "",
                "roll_request": null,
                "spatial_update": { "action": "stay" },
                "discoveries": [],
                "place_mutations": [],
                "arrival_mode": "none",
                "room_blueprint": null,
                "room_state_delta": null
            }))),
            TextReceipt::from(TextOutcome::Answered(json!({
                "narration": "You crack the red wax and read a crisp map leading toward \
                              the river lockhouse.",
                "speaker": "Storyteller",
                "speaker_kind": "storyteller",
                "npc_speech": null,
                "scene_npcs": [],
                "location": "Old Lantern Alley",
                "prompt_for_party": "Will you head for the river lockhouse right away?",
                "music_mood": "exploration",
                "camera_shot": "detail_insert",
                "render_scene_plate": false,
                "scene_visual_prompt": "",
                "roll_request": null,
                "spatial_update": { "action": "stay" },
                "discoveries": [],
                "place_mutations": [],
                "arrival_mode": "none",
                "room_blueprint": null,
                "room_state_delta": null
            }))),
        ],
        Arc::clone(&calls),
    ));
    let text = Arc::new(TextRuntime::new(
        BackendChoice::Scripted(script, None),
        Arc::new(|_| {}),
    ));
    app.set_text(text);

    app.narrative()
        .open_opening_scene(&app, AdventureMode::FreeRoam)
        .await;

    // Wait for the opening live 16:9 scene plate to render and swap TvBackdrop.
    let opening_plate = wait_for_backdrop(&app, "plate-opening-").await;
    assert!(
        opening_plate.starts_with("plate-opening-"),
        "expected opening plate backdrop, got {opening_plate}"
    );
    assert_eq!(image_backend.prompts().len(), 1);

    // Simulate Seat 1 submitting turn 1 with the acting spinner visible on TV.
    let ask_1 = app.seats().talk().ask_of(1).expect("opening ask").id;
    crate::seat::routes::show_player_action_indicator(
        &app,
        Some(("Aria is acting...".to_owned(), Glyph::Spinner)),
    )
    .await;
    app.seats()
        .say(
            1,
            Line {
                text: "I step toward the lantern post and scan the shadows.".to_owned(),
                to: None,
                kind: SayKind::Answer,
                thing: None,
                ask: Some(ask_1),
            },
        )
        .expect("submit turn 1");

    // Wait for turn 1 narration + new Ask + turn scene plate.
    wait_until(Duration::from_secs(5), || {
        app.seats()
            .talk()
            .ask_of(1)
            .is_some_and(|ask| ask.id != ask_1)
    })
    .await;

    let ask_2 = app.seats().talk().ask_of(1).expect("turn 1 ask").clone();
    assert_eq!(
        ask_2.prompt,
        "Do you break the seal or chase the courier down the alley?"
    );
    assert!(
        ask_2
            .note
            .as_deref()
            .is_some_and(|note| note.contains("Perception")
                && note.contains("DC 12")
                && note.contains("rolled d20(")),
        "resolved mechanical roll must surface clearly on the Ask note: {:?}",
        ask_2.note
    );
    assert!(
        app.playground().snapshot().scene.roll.set_value().is_some(),
        "mechanical skill check must display RollView dice card on TV"
    );

    let roleplay = app.playground().snapshot().scene.roleplay;
    assert!(
        !matches!(
            roleplay,
            Edit::Set(ref card)
                if card
                    .title
                    .as_ref()
                    .is_some_and(|title| title.text == "Aria is acting...")
        ),
        "turn completion must clear '<Hero> is acting...' spinner"
    );

    let turn_plate = wait_for_backdrop(&app, "plate-turn-").await;
    assert!(
        turn_plate.starts_with("plate-turn-"),
        "turn render_scene_plate=true must push a new TvBackdrop, got {turn_plate}"
    );
    assert_eq!(image_backend.prompts().len(), 2);

    // Submit turn 2 and verify multi-turn progression.
    app.seats()
        .say(
            1,
            Line {
                text: "I pick up the parchment and break the wax seal.".to_owned(),
                to: None,
                kind: SayKind::Answer,
                thing: None,
                ask: Some(ask_2.id),
            },
        )
        .expect("submit turn 2");

    wait_until(Duration::from_secs(5), || {
        app.seats()
            .talk()
            .ask_of(1)
            .is_some_and(|ask| ask.id != ask_2.id)
    })
    .await;

    let ask_3 = app.seats().talk().ask_of(1).expect("turn 2 ask").clone();
    assert_eq!(
        ask_3.prompt,
        "Will you head for the river lockhouse right away?"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 3);

    let transcript = app.seats().talk().snapshot_heard();
    assert!(
        transcript
            .iter()
            .any(|line| line.text.contains("river lockhouse")),
        "Story transcript must record turn 2 narration"
    );

    app.narrative().stop_dm_session();
}

#[tokio::test]
async fn empty_pool_error_clears_acting_spinner_and_recovers_with_active_ask() {
    let (_dir, app) = build_test_app();
    seat_test_hero(&app, 1, "Aria").await;

    // Enforce session pool with $0.00 balance so TextRuntime refuses with InsufficientPool.
    app.spend().set_enforced(true);
    let script = Arc::new(ScriptedBackend::new(
        Vec::<TextReceipt>::new(),
        Arc::new(AtomicUsize::new(0)),
    ));
    let text = Arc::new(
        TextRuntime::new(BackendChoice::Scripted(script, None), Arc::new(|_| {}))
            .with_spend(Arc::clone(app.spend())),
    );
    app.set_text(text);

    app.narrative()
        .open_opening_scene(&app, AdventureMode::FreeRoam)
        .await;

    let ask_1 = app.seats().talk().ask_of(1).expect("opening ask").id;
    crate::seat::routes::show_player_action_indicator(
        &app,
        Some(("Aria is acting...".to_owned(), Glyph::Spinner)),
    )
    .await;
    app.seats()
        .say(
            1,
            Line {
                text: "I knock on the tavern door.".to_owned(),
                to: None,
                kind: SayKind::Answer,
                thing: None,
                ask: Some(ask_1),
            },
        )
        .expect("submit answer");

    wait_until(Duration::from_secs(5), || {
        app.seats()
            .talk()
            .ask_of(1)
            .is_some_and(|ask| ask.id != ask_1)
    })
    .await;

    let notice = app.seats().talk().notice_of(1);
    assert_eq!(notice.as_deref(), Some(INSUFFICIENT_POOL_NOTICE));
    assert!(
        app.seats().talk().ask_of(1).is_some(),
        "empty pool failure must re-post an active Ask so the table never wedges"
    );
    let roleplay = app.playground().snapshot().scene.roleplay;
    assert!(
        !matches!(
            roleplay,
            Edit::Set(ref card)
                if card
                    .title
                    .as_ref()
                    .is_some_and(|title| title.text == "Aria is acting...")
        ),
        "empty pool failure must clear '<Hero> is acting...'"
    );

    app.narrative().stop_dm_session();
}

#[test]
fn turn_schema_and_validator_enforce_closed_bounds() {
    let schema = storyteller_turn_schema();
    assert_eq!(schema["additionalProperties"], json!(false));

    let valid = json!({
        "narration": "Rain drums against the timber shutters.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "location": "Wayfarer's Rest",
        "prompt_for_party": "What do you do next?",
        "music_mood": "calm",
        "camera_shot": "medium_ensemble",
        "render_scene_plate": false,
        "scene_visual_prompt": "ignored when false",
        "roll_request": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let parsed = parse_turn_response(&valid, &[1]).expect("valid turn");
    assert!(parsed.scene_visual_prompt.is_empty());

    let clamped_high_dc = json!({
        "narration": "You leap toward the ledge.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "location": "Quarry Rim",
        "prompt_for_party": "Hold tight!",
        "music_mood": "tension",
        "camera_shot": "low_angle_heroic",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": {
            "seat": 1,
            "kind": "skill_check",
            "ability": "strength",
            "skill": "athletics",
            "dc_or_ac": 99,
            "label": "Grab the ledge",
            "target_name": null,
            "weapon_name": null,
            "damage_dice": null
        },
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let clamped_high = parse_turn_response(&clamped_high_dc, &[1]).expect("high dc clamps");
    assert_eq!(clamped_high.roll_request.expect("roll").dc_or_ac, 30);

    let clamped_low_dc = json!({
        "narration": "You step across the shallow ditch.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "location": "Quarry Rim",
        "prompt_for_party": "Keep moving?",
        "music_mood": "exploration",
        "camera_shot": "medium_ensemble",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": {
            "seat": 1,
            "kind": "skill_check",
            "ability": "strength",
            "skill": "athletics",
            "dc_or_ac": 3,
            "label": "Hop the ditch",
            "target_name": null,
            "weapon_name": null,
            "damage_dice": null
        },
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let clamped_low = parse_turn_response(&clamped_low_dc, &[1]).expect("low dc clamps");
    assert_eq!(clamped_low.roll_request.expect("roll").dc_or_ac, 5);

    let bad_seat = json!({
        "narration": "You leap toward the ledge.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "location": "Quarry Rim",
        "prompt_for_party": "Hold tight!",
        "music_mood": "tension",
        "camera_shot": "low_angle_heroic",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": {
            "seat": 4,
            "kind": "skill_check",
            "ability": "strength",
            "skill": "athletics",
            "dc_or_ac": 15,
            "label": "Grab the ledge",
            "target_name": null,
            "weapon_name": null,
            "damage_dice": null
        },
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    assert!(parse_turn_response(&bad_seat, &[1]).is_err());

    let missing_skill = json!({
        "narration": "You listen at the door.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "location": "Cellar Stair",
        "prompt_for_party": "What do you hear?",
        "music_mood": "mystery",
        "camera_shot": "tight_dramatic",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": {
            "seat": 1,
            "kind": "skill_check",
            "ability": "wisdom",
            "skill": null,
            "dc_or_ac": 15,
            "label": "Listen closely",
            "target_name": null,
            "weapon_name": null,
            "damage_dice": null
        },
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    assert!(parse_turn_response(&missing_skill, &[1]).is_err());

    let valid_attack = json!({
        "narration": "You lunge at the brigand with steel drawn.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "location": "Bridge Tollhouse",
        "prompt_for_party": "Press the advantage?",
        "music_mood": "combat_start",
        "camera_shot": "low_angle_heroic",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": {
            "seat": 1,
            "kind": "attack_roll",
            "ability": "dexterity",
            "skill": null,
            "dc_or_ac": 12,
            "label": "Slash the brigand",
            "target_name": "Bridge Brigand",
            "weapon_name": "Shortsword",
            "damage_dice": "1d6"
        },
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    assert!(parse_turn_response(&valid_attack, &[1]).is_ok());
}

#[tokio::test]
async fn adventure_music_table_parses_loads_and_accepts_every_narrative_signal() {
    let raw = include_str!("../../../../assets/playground/adventure.music.json");
    let table =
        crate::tempo::table::MusicTable::from_json(raw.as_bytes()).expect("valid adventure table");
    assert_eq!(table.base, "tavern_calm");
    for profile in ["tavern_calm", "exploration", "mystery", "tension", "action"] {
        assert!(
            table.profile(profile).is_some(),
            "missing profile {profile}"
        );
    }
    for impulse in [
        "scene_change",
        "calm",
        "exploration",
        "mystery",
        "tension",
        "danger",
        "combat_start",
        "victory",
    ] {
        assert!(
            table.impulse(impulse).is_some(),
            "missing impulse {impulse}"
        );
    }

    let (_dir, app) = build_test_app();
    let music = crate::music::MusicService::from_environment();
    let tempo = crate::tempo::TempoDirector::new(Arc::clone(&app), music);
    app.set_tempo(Arc::clone(&tempo));

    load_adventure_music_table(&app, &tempo).await;
    emit_tempo_signal(&app, NarrativeSignal::OpeningScene).await;
    for mood in MusicMood::ALL {
        emit_tempo_signal(&app, NarrativeSignal::Mood(mood)).await;
    }

    let warnings: Vec<String> = app
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .map(|entry| entry.text)
        .filter(|line| line.contains("tempo_warning"))
        .collect();
    assert!(
        warnings.is_empty(),
        "valid adventure signals must not emit tempo warnings: {warnings:?}"
    );
}

#[tokio::test]
async fn scene_plate_attaches_hero_refs_house_style_native_aspect_and_cancels_stale() {
    assert!(!scene_plate::should_render_turn_plate(false, true, 1));
    assert!(scene_plate::should_render_turn_plate(true, false, 1));
    assert!(scene_plate::should_render_turn_plate(false, true, 2));
    assert!(!scene_plate::should_render_turn_plate(false, false, 2));
    assert!(scene_plate::should_render_turn_plate(false, false, 3));
    let custom_policy = scene_plate::ScenePlatePolicy {
        cooldown_turns: 0,
        cadence_turns: 5,
        interval_secs: 60,
        idle_cutoff_secs: 300,
        sam3_enabled: false,
    };
    assert!(scene_plate::should_render_turn_plate_with(
        custom_policy,
        false,
        true,
        1
    ));
    assert!(!scene_plate::should_render_turn_plate_with(
        custom_policy,
        false,
        false,
        4
    ));
    assert!(scene_plate::should_render_turn_plate_with(
        custom_policy,
        false,
        false,
        5
    ));
    assert!(scene_plate::parse_bool_env(Some("true"), false));
    assert!(!scene_plate::parse_bool_env(Some("false"), true));
    assert!(scene_plate::parse_bool_env(None, true));

    let (dir, app) = build_test_app();
    let media_dir = dir.path().join("assets").join("media");
    std::fs::write(media_dir.join("ref-hero-1.png"), valid_3x2_png()).unwrap();

    // Seat hero with an existing ref-*.png turnaround sheet.
    let key = KeyHash::of(&hex_digits(&[1_u8; 32]));
    {
        let mut open = app.seats().open().await.expect("open books");
        open.books().seat(&key, 1, Holder::Guest, "Aria", 1);
        let hero = open
            .books()
            .add_hero(1, "Aria", "elf", "ranger")
            .expect("add hero");
        let _ = open.books().choose_hero(&key, hero.id);
        open.books()
            .set_pack(
                hero.id,
                df_playground::look::wire::PackItem::Sheet,
                df_playground::look::wire::PackStatus::Ready {
                    picture: "ref-hero-1.png".to_owned(),
                },
            )
            .expect("set sheet ref");
        open.save(Book::Seats).await.expect("save seats");
        open.save(Book::Heroes).await.expect("save heroes");
    }

    let backend = RecordingImageBackend::with_delay(Duration::from_millis(80));
    app.set_image_generator(Arc::new(ImageGenerator::new(
        Arc::clone(&backend) as Arc<dyn ImageBackend>
    )));

    let slot = scene_plate::PlateSlot::new();
    let heroes = scene_plate::collect_seated_hero_visuals(&app).await;
    assert_eq!(heroes.len(), 1);
    assert_eq!(
        heroes[0].reference_picture.as_deref(),
        Some("ref-hero-1.png")
    );

    let prompt_1 =
        scene_plate::build_opening_plate_prompt("Lantern Crossroads", "Dawn mist.", &heroes);
    assert!(
        prompt_1.contains("Unretouched photo, live-action medieval TV drama set"),
        "scene plate must use DungeonFlux house style: {prompt_1}"
    );
    assert!(!prompt_1.contains("Aria"), "proper names must stay out");

    // Fire render 1, then immediately supersede with render 2 to verify cancellation.
    scene_plate::spawn_scene_plate_render(
        Arc::clone(&app),
        Arc::clone(&slot),
        scene_plate::PlateRenderSpec {
            kind: "opening",
            title_indicator: scene_plate::PAINTING_SCENE_TITLE,
            place_id: "lantern_crossroads".to_owned(),
            turn_number: 0,
            location: "Lantern Crossroads".to_owned(),
            prompt: prompt_1,
            heroes: heroes.clone(),
            scene_npcs: Vec::new(),
            continuity_base: None,
        },
    );
    tokio::time::sleep(Duration::from_millis(10)).await;
    let prompt_2 = scene_plate::build_turn_plate_prompt(
        "Old Lantern Alley",
        "Wet stones beneath iron lamps.",
        &heroes,
        false,
        scene_plate::CameraShot::MediumEnsemble,
    );
    scene_plate::spawn_scene_plate_render(
        Arc::clone(&app),
        Arc::clone(&slot),
        scene_plate::PlateRenderSpec {
            kind: "turn",
            title_indicator: scene_plate::UPDATING_SCENE_TITLE,
            place_id: "old_lantern_alley".to_owned(),
            turn_number: 1,
            location: "Old Lantern Alley".to_owned(),
            prompt: prompt_2,
            heroes: heroes.clone(),
            scene_npcs: Vec::new(),
            continuity_base: None,
        },
    );

    let final_plate = wait_for_backdrop(&app, "plate-turn-").await;
    assert!(final_plate.starts_with("plate-turn-"));
    let calls = backend.calls();
    assert!(!calls.is_empty());
    let latest = calls.last().expect("recorded image call");
    assert_eq!(latest.reference_count, 1, "hero ref sheet must be attached");
    assert_eq!(
        (latest.width_px, latest.height_px),
        scene_plate::native_plate_aspect().requested_size()
    );
    let logs: Vec<String> = app
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .map(|entry| entry.text)
        .collect();
    assert!(
        logs.iter()
            .any(|line| line.contains("NARRATIVE plate_cancelled")),
        "superseding an in-flight render must cancel it: {logs:?}"
    );
    assert!(
        logs.iter().any(|line| line.contains("count=1")),
        "scene plate request log must include reference count="
    );
}

#[tokio::test]
async fn npc_speech_uses_distinct_non_narrator_voice_and_logs_voice_id() {
    let (_dir, app) = build_test_app();
    seat_test_hero(&app, 1, "Aria").await;

    let port = CountingTtsPort::new(b"ID3-fake-mp3-audio-payload".to_vec());
    let speech = Speech::new(Arc::clone(&app), Arc::clone(&port) as Arc<dyn SpeechPort>);
    app.playground()
        .change_all(vec![ControlsChange::Tts(true)], &[], 0, |_| {})
        .expect("enable tts");
    app.set_speech(speech);

    let calls = Arc::new(AtomicUsize::new(0));
    let script = Arc::new(ScriptedBackend::new(
        vec![TextReceipt::from(TextOutcome::Answered(json!({
            "narration": concat!(
                "Behind the oak counter, Old Garrick sets down his tankard ",
                "and leans forward."
            ),
            "speaker": "Old Garrick",
            "speaker_kind": "npc",
            "npc_speech": {
                "speaker": "Old Garrick",
                "line": concat!(
                    "Keep your voice down, friend — the watch has been asking ",
                    "about that seal all morning."
                ),
                "voice_gender": "male"
            },
            "scene_npcs": [
                {
                    "name": "Old Garrick",
                    "look": "grizzled tavern keeper with rolled sleeves behind an oak bar",
                    "voice_gender": "male"
                }
            ],
            "location": "Wayfarer's Rest",
            "prompt_for_party": "How do you answer Old Garrick?",
            "music_mood": "mystery",
            "camera_shot": "two_shot",
            "render_scene_plate": false,
            "scene_visual_prompt": "",
            "roll_request": null,
            "spatial_update": { "action": "stay" },
            "discoveries": [],
            "place_mutations": [],
            "arrival_mode": "none",
            "room_blueprint": null,
            "room_state_delta": null
        })))],
        Arc::clone(&calls),
    ));
    let text = Arc::new(TextRuntime::new(
        BackendChoice::Scripted(script, None),
        Arc::new(|_| {}),
    ));
    app.set_text(text);

    app.narrative()
        .open_opening_scene(&app, AdventureMode::FreeRoam)
        .await;

    let ask_1 = app.seats().talk().ask_of(1).expect("opening ask").id;
    app.seats()
        .say(
            1,
            Line {
                text: "I approach the tavern counter and greet the barkeep.".to_owned(),
                to: None,
                kind: SayKind::Answer,
                thing: None,
                ask: Some(ask_1),
            },
        )
        .expect("submit turn 1");

    wait_until(Duration::from_secs(5), || {
        app.seats()
            .talk()
            .ask_of(1)
            .is_some_and(|ask| ask.id != ask_1)
    })
    .await;

    let voices = port.voices_called();
    // Opening (narrator) + concurrent Turn 1 narration (narrator) & NPC speech (distinct voice).
    assert_eq!(voices.len(), 3, "expected 3 TTS calls, got {voices:?}");
    assert_eq!(voices[0], "onwK4e9ZLuTAKqWW03F9");
    assert!(
        voices[1..]
            .iter()
            .any(|voice| voice == "onwK4e9ZLuTAKqWW03F9"),
        "turn narration must use narrator voice: {voices:?}"
    );
    assert!(
        voices[1..]
            .iter()
            .any(|voice| voice != "onwK4e9ZLuTAKqWW03F9"),
        "NPC must speak in a distinct non-narrator voice: {voices:?}"
    );

    let synth_lines: Vec<String> = app
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .map(|entry| entry.text)
        .filter(|line| line.starts_with("SPEECH synthesized"))
        .collect();
    assert_eq!(synth_lines.len(), 3);
    assert!(
        synth_lines.iter().all(|line| line.contains("voice_id=")),
        "SPEECH synthesized must include voice_id= tag: {synth_lines:?}"
    );
    assert_ne!(
        synth_lines[1], synth_lines[2],
        "Storyteller and NPC synthesized lines must distinguish voices"
    );

    app.narrative().stop_dm_session();
}

#[tokio::test]
async fn attack_roll_resolves_mechanically_through_df_rules_and_shows_tv_card() {
    let (_dir, app) = build_test_app();
    seat_test_hero(&app, 1, "Aria").await;

    let (view, damage, _crit, summary) =
        crate::persona::check::CheckRoutes::resolve_narrative_roll(
            &app,
            1,
            "attack_roll",
            df_rules::roll::Ability::Dexterity,
            None,
            5, // Low AC so hit/damage path exercises cleanly across almost all d20 faces.
            "Strike the ambush goblin",
            Some("Goblin Scout"),
            Some("Shortsword"),
            Some("1d6".parse().expect("valid damage dice")),
        )
        .await
        .expect("attack roll resolves");

    assert!(view.dice.iter().any(|die| die.sides == 20 && die.kept));
    assert!(summary.contains("Goblin Scout"));
    assert!(summary.contains("Shortsword"));
    assert!(
        app.playground().snapshot().scene.roll.set_value().is_some(),
        "attack roll must display RollView on TV"
    );
    if matches!(
        view.outcome,
        Some(
            df_playground::fixture::RollOutcome::Hit
                | df_playground::fixture::RollOutcome::CriticalHit
        )
    ) {
        let dmg = damage.expect("hitting attack must roll weapon damage");
        assert!(dmg.total >= 1);
        assert!(summary.contains("Damage dealt:"));
    }
}

async fn wait_for_backdrop(app: &AppState, prefix: &str) -> String {
    wait_until(Duration::from_secs(5), || {
        matches!(
            app.playground().snapshot().scene.backdrop,
            Edit::Set(ref image) if image.media.starts_with(prefix)
        )
    })
    .await;
    match app.playground().snapshot().scene.backdrop {
        Edit::Set(image) => image.media,
        _ => String::new(),
    }
}

async fn wait_until(timeout: Duration, mut predicate: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if predicate() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for expected state"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn sample_layout(media: &str, entries: &[(&str, &str, &str)]) -> df_scene_layout::SceneLayout {
    use df_scene_layout::{PictureBinding, RegionGeometry, RegionId, SceneLayout, SceneRegion};
    let regions = entries
        .iter()
        .enumerate()
        .map(|(idx, (id, label, display))| {
            let left = u16::try_from(idx * 250 + 20).unwrap_or(20);
            let right = left + 200;
            SceneRegion::new(
                RegionId::new(id).expect("valid region id"),
                RegionGeometry {
                    left_permille: left,
                    top_permille: 100,
                    right_permille: right,
                    bottom_permille: 900,
                    head_x_permille: left + 100,
                    head_y_permille: 180,
                },
                950,
            )
            .expect("valid region")
            .with_label(Some((*label).to_owned()))
            .with_display_name(Some((*display).to_owned()))
        })
        .collect();
    SceneLayout::new(
        PictureBinding {
            name: media.to_owned(),
            sha256: "00".repeat(32),
            width_px: 1536,
            height_px: 1024,
        },
        "sam-3.1",
        "person",
        regions,
    )
}

#[tokio::test]
async fn free_roam_scene_npcs_populate_identify_candidates_and_match_speaker_region() {
    let (_dir, app) = build_test_app();
    let heroes = vec![scene_plate::SeatedHeroVisual {
        seat: Some(1),
        persona_id: "hero-1".to_owned(),
        display_name: "Aria".to_owned(),
        species: "elf".to_owned(),
        class: "ranger".to_owned(),
        description: "slender elf ranger in mossy leather cloak".to_owned(),
        reference_picture: None,
        visual_condition: None,
    }];
    let scene_npcs = vec![
        SceneNpc {
            name: "Nella Vance".to_owned(),
            look: "warm tavern keeper in a linen apron with braided dark hair".to_owned(),
            voice_gender: VoiceGender::Female,
            voice_age: VoiceAge::Adult,
            stage_layer: StageLayer::Foreground,
            damage_state: DamageState::None,
        },
        SceneNpc {
            name: "Old Garrick".to_owned(),
            look: "grizzled smith nursing a mug".to_owned(),
            voice_gender: VoiceGender::Male,
            voice_age: VoiceAge::Adult,
            stage_layer: StageLayer::Foreground,
            damage_state: DamageState::None,
        },
    ];

    let candidates = scene_plate::build_identify_candidates(&app, &heroes, &scene_npcs);
    assert_eq!(candidates.len(), 3);
    assert_eq!(candidates[0].name, "hero-1");
    assert_eq!(candidates[1].name, "nella_vance");
    assert_eq!(candidates[1].display_name.as_deref(), Some("Nella Vance"));
    assert_eq!(
        candidates[1].description.as_deref(),
        Some("woman, warm tavern keeper in a linen apron with braided dark hair")
    );
    assert_eq!(candidates[2].name, "old_garrick");

    let slot = scene_plate::PlateSlot::new();
    let generation = slot.current_generation();
    assert!(slot.record_ready(
        generation,
        "Wayfarer's Rest".to_owned(),
        "plate-turn-tavern.png".to_owned(),
    ));
    let layout = sample_layout(
        "plate-turn-tavern.png",
        &[
            ("r00000001", "hero-1", "Aria"),
            ("r00000002", "nella_vance", "Nella Vance"),
            ("r00000003", "old_garrick", "Old Garrick"),
        ],
    );
    assert!(slot.set_layout(generation, layout));

    // Exact slug, exact display_name (case-insensitive), and unambiguous first-name match.
    let (label, others, media) = slot
        .find_speaker_region("nella_vance")
        .expect("exact slug match");
    assert_eq!(label, "nella_vance");
    assert_eq!(media, "plate-turn-tavern.png");
    assert!(others.contains(&"old_garrick".to_owned()));

    let (label_disp, _, _) = slot
        .find_speaker_region("NELLA VANCE")
        .expect("case-insensitive display_name match");
    assert_eq!(label_disp, "nella_vance");

    let (label_first, _, _) = slot
        .find_speaker_region("Nella")
        .expect("unambiguous first-name match");
    assert_eq!(label_first, "nella_vance");

    // Ambiguous first name must NOT guess randomly.
    let ambiguous = sample_layout(
        "plate-turn-tavern.png",
        &[
            ("r00000001", "nella_vance", "Nella Vance"),
            ("r00000002", "nella_reed", "Nella Reed"),
        ],
    );
    assert!(slot.set_layout(generation, ambiguous));
    assert!(slot.find_speaker_region("Nella").is_none());
    assert!(slot.find_speaker_region("Nella Reed").is_some());
}

#[test]
fn turn_schema_parses_scene_npcs_and_voice_gender() {
    let schema = storyteller_turn_schema();
    let required = schema["required"].as_array().expect("required array");
    assert!(required.iter().any(|field| field == "scene_npcs"));
    let npc_obj = &schema["properties"]["npc_speech"]["anyOf"][1];
    let npc_required = npc_obj["required"].as_array().expect("npc required");
    assert!(npc_required.iter().any(|field| field == "voice_gender"));

    let valid = json!({
        "narration": "Nella wipes an oak table and glances toward the hearth.",
        "speaker": "Nella",
        "speaker_kind": "npc",
        "npc_speech": {
            "speaker": "Nella",
            "line": "Pull up a stool before the stew cools.",
            "voice_gender": "female"
        },
        "scene_npcs": [
            {
                "name": "Nella",
                "look": "warm tavern keeper in a linen apron with braided dark hair",
                "voice_gender": "female"
            }
        ],
        "location": "Wayfarer's Rest",
        "prompt_for_party": "Do you join Nella at the counter?",
        "music_mood": "calm",
        "camera_shot": "two_shot",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let parsed = parse_turn_response(&valid, &[1]).expect("valid turn with scene_npcs");
    assert_eq!(parsed.scene_npcs.len(), 1);
    assert_eq!(parsed.scene_npcs[0].name, "Nella");
    assert_eq!(parsed.scene_npcs[0].voice_gender, VoiceGender::Female);
    let speech = parsed.npc_speech.expect("npc speech");
    assert_eq!(speech.voice_gender, VoiceGender::Female);

    let invalid_gender = json!({
        "narration": "Nella nods.",
        "speaker": "Nella",
        "speaker_kind": "npc",
        "npc_speech": {
            "speaker": "Nella",
            "line": "Evening.",
            "voice_gender": "soprano"
        },
        "scene_npcs": [],
        "location": "Wayfarer's Rest",
        "prompt_for_party": "What next?",
        "music_mood": "calm",
        "camera_shot": "two_shot",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    assert!(parse_turn_response(&invalid_gender, &[1]).is_err());

    let empty_npc_name = json!({
        "narration": "A figure stands in the corner.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [
            {
                "name": "   ",
                "look": "hooded stranger",
                "voice_gender": "neutral"
            }
        ],
        "location": "Wayfarer's Rest",
        "prompt_for_party": "What next?",
        "music_mood": "mystery",
        "camera_shot": "medium_ensemble",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    assert!(parse_turn_response(&empty_npc_name, &[1]).is_err());
}

#[tokio::test]
async fn anchored_npc_speech_uses_sam3_bubble_and_clears_narration_box() {
    let (_dir, app) = build_test_app();
    let _ = crate::playground::go_fixture(&app, "painters_day.json").await;

    let slot = scene_plate::PlateSlot::new();
    let generation = slot.current_generation();
    assert!(slot.record_ready(
        generation,
        "Wayfarer's Rest".to_owned(),
        "tv-lobby-hall.png".to_owned(),
    ));
    let layout = sample_layout(
        "tv-lobby-hall.png",
        &[
            ("r00000001", "hero-1", "Aria"),
            ("r00000002", "nella", "Nella"),
        ],
    );
    assert!(slot.set_layout(generation, layout.clone()));

    // Attach backdrop + layout and put a Storyteller narration box up on TV.
    crate::playground::apply_scene_changes(
        &app,
        vec![
            SceneChange::Image {
                slot: ImageSlot::TvBackdrop,
                media: "tv-lobby-hall.png".to_owned(),
                caption: None,
                rotation_degrees: 0,
                slide: None,
                layout: Some(layout),
                plate: PlateKind::Room,
            },
            SceneChange::Narration {
                text: Some("Nella leans across the counter.".to_owned()),
                speaker: Edit::Set("Storyteller".to_owned()),
                badge: Edit::Set(Glyph::Star),
                continue_label: Edit::Keep,
                voice: None,
                placement: None,
                progress: Edit::Keep,
            },
        ],
    )
    .await
    .expect("seed backdrop and narration");

    // Thinking target resolves ONLY from explicit structured action.target — never speculatively
    // from `last_npc_speaker` when the player isn't addressing that NPC (`ALPHA-083`).
    assert_eq!(
        resolve_thinking_region(&slot, Some("Nella"), None, "Wayfarer's Rest").as_deref(),
        Some("nella")
    );
    assert_eq!(
        resolve_thinking_region(&slot, None, Some("Nella"), "Wayfarer's Rest"),
        None
    );
    assert_eq!(
        resolve_thinking_region(&slot, None, Some("Nella"), "Different Room"),
        None
    );

    let npc = NpcSpeech {
        speaker: "Nella".to_owned(),
        line: "Warm cider is on the hearth, traveler.".to_owned(),
        voice_gender: VoiceGender::Female,
        voice_age: VoiceAge::Adult,
        delivery: VoiceDelivery::Neutral,
        spoken_performance: None,
        emotion_shift: None,
        npc_knows: Vec::new(),
        addressed_npc: None,
        private_to_acting_hero: false,
    };
    let region_match = slot.find_speaker_region(&npc.speaker);
    assert!(region_match.is_some());

    present_npc_speech(&app, &npc, None, None, region_match).await;

    let snapshot = app.playground().snapshot();
    assert!(
        !matches!(snapshot.scene.narration, Edit::Set(_)),
        "anchored SAM3 NPC bubble must clear DM narration box instead of dumping NPC speech into it"
    );
    let Edit::Set(roleplay) = snapshot.scene.roleplay else {
        panic!("expected roleplay overlay set with anchored SAM3 bubble");
    };
    assert!(
        roleplay.bubbles.iter().any(|bubble| {
            bubble.line == "Warm cider is on the hearth, traveler." && bubble.anchor.is_some()
        }),
        "anchored NPC must receive a SAM3-anchored bubble: {:?}",
        roleplay.bubbles
    );
}

#[test]
fn arrival_beat_instructions_and_unrequested_arrival_npc_deferral() {
    assert!(
        STORYTELLER_TURN_INSTRUCTION.contains("NEVER puppeteer any player's character"),
        "instructions must forbid player puppeteering"
    );
    assert!(
        STORYTELLER_TURN_INSTRUCTION.contains("Distinct location-arrival beat")
            && STORYTELLER_TURN_INSTRUCTION.contains("scene_npcs")
            && STORYTELLER_TURN_INSTRUCTION.contains("npc_speech to null"),
        "instructions must require distinct arrival beats with scene_npcs and null npc_speech"
    );

    let slot = scene_plate::PlateSlot::new();
    let npc = NpcSpeech {
        speaker: "Nella".to_owned(),
        line: "Welcome to the Wayfarer's Rest!".to_owned(),
        voice_gender: VoiceGender::Female,
        voice_age: VoiceAge::Adult,
        delivery: VoiceDelivery::Neutral,
        spoken_performance: None,
        emotion_shift: None,
        npc_knows: Vec::new(),
        addressed_npc: None,
        private_to_acting_hero: false,
    };

    // Unrequested NPC speech on voluntary location transition while new plate renders -> deferred.
    assert!(should_defer_arrival_npc(
        true,
        ArrivalMode::Voluntary,
        true,
        None,
        Some(&npc),
        &slot
    ));
    // Forced arrival (ambush / interception / teleport) -> NEVER deferred.
    assert!(!should_defer_arrival_npc(
        true,
        ArrivalMode::Forced,
        true,
        None,
        Some(&npc),
        &slot
    ));
    // Explicit target -> NOT deferred.
    assert!(!should_defer_arrival_npc(
        true,
        ArrivalMode::Voluntary,
        true,
        Some("Nella"),
        Some(&npc),
        &slot
    ));
    // Same location -> NOT deferred.
    assert!(!should_defer_arrival_npc(
        false,
        ArrivalMode::None,
        true,
        None,
        Some(&npc),
        &slot
    ));
    // No plate rendering (e.g. imagegen disabled) -> NOT deferred.
    assert!(!should_defer_arrival_npc(
        true,
        ArrivalMode::Voluntary,
        false,
        None,
        Some(&npc),
        &slot
    ));
}

#[test]
fn scene_plate_interval_triggers_at_60s_and_never_overlaps_in_flight() {
    let default_policy = scene_plate::ScenePlatePolicy::default();
    assert_eq!(default_policy.interval_secs, 60);

    // 59s elapsed during cooldown -> does NOT trigger yet.
    assert!(!scene_plate::should_render_plate_with_elapsed(
        default_policy,
        false,
        false,
        1,
        Some(Duration::from_secs(59)),
        false,
    ));
    // 60s elapsed -> triggers even during cooldown when no render is in flight.
    assert!(scene_plate::should_render_plate_with_elapsed(
        default_policy,
        false,
        false,
        1,
        Some(Duration::from_secs(60)),
        false,
    ));
    // Render already in flight -> NEVER overlaps for a same-location periodic/interval refresh.
    assert!(!scene_plate::should_render_plate_with_elapsed(
        default_policy,
        false,
        true,
        10,
        Some(Duration::from_secs(120)),
        true,
    ));
    // Location change -> ALWAYS supersedes even when a prior render is in flight.
    assert!(scene_plate::should_render_plate_with_elapsed(
        default_policy,
        true,
        false,
        0,
        Some(Duration::from_secs(5)),
        true,
    ));
    // interval_secs = 0 disables time-based periodic refresh.
    let disabled_interval = scene_plate::ScenePlatePolicy {
        interval_secs: 0,
        ..default_policy
    };
    assert!(!scene_plate::should_render_plate_with_elapsed(
        disabled_interval,
        false,
        false,
        1,
        Some(Duration::from_secs(300)),
        false,
    ));
}

#[tokio::test]
async fn adventure_music_prepare_flag_defaults_true_and_hydrates_cached_tracks() {
    assert!(parse_adventure_music_prepare(None));
    assert!(parse_adventure_music_prepare(Some("true")));
    assert!(parse_adventure_music_prepare(Some("1")));
    assert!(!parse_adventure_music_prepare(Some("false")));
    assert!(!parse_adventure_music_prepare(Some("0")));

    // Seed one cached profile track so load_adventure_music_table triggers background prepare
    // without requiring live ElevenLabs credentials.
    let (_dir, app) = build_test_app();
    let table = crate::tempo::table::MusicTable::from_json(
        include_str!("../../../../assets/playground/adventure.music.json").as_bytes(),
    )
    .expect("adventure music table");
    let base_profile = table
        .profile(&table.base)
        .expect("base profile exists in table");
    let cache_dir = crate::music::cache::cache_directory(&app);
    crate::music::cache::store_in_dir(
        &cache_dir,
        &base_profile.prompt,
        base_profile.length_seconds,
        b"ID3-cached-tavern-calm-mp3",
    )
    .expect("seed cached music track");

    let music = crate::music::MusicService::from_environment();
    let tempo = crate::tempo::TempoDirector::new(Arc::clone(&app), music);
    app.set_tempo(Arc::clone(&tempo));

    load_adventure_music_table(&app, &tempo).await;

    wait_until(Duration::from_secs(5), || {
        app.log()
            .after_sequence(0, usize::MAX)
            .iter()
            .any(|entry| entry.text.contains("NARRATIVE tempo_prepared"))
    })
    .await;

    let prepared_line = app
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .map(|entry| entry.text)
        .find(|line| line.contains("NARRATIVE tempo_prepared"))
        .expect("tempo_prepared log line");
    assert!(
        prepared_line.contains("reused=1"),
        "expected cached base track to be reused: {prepared_line}"
    );
    assert!(
        prepared_line.contains("paused=") && prepared_line.contains("reason="),
        "tempo_prepared log must explicitly expose paused= and reason=: {prepared_line}"
    );
    const {
        assert!(
            !crate::tempo::limits::PAUSE_MUSIC_CREATION_DEFAULT,
            "ALPHA-065: adventure music creation must default unpaused"
        );
    }
}

#[test]
fn enforce_arrival_staging_clamps_voluntary_and_preserves_forced_events() {
    use crate::world::atlas::PartyStaging;

    // Voluntary move that tried to pre-seat heroes at a table is clamped to Threshold.
    let clamped = enforce_arrival_staging(
        true,
        ArrivalMode::Voluntary,
        Some(PartyStaging::InZone {
            zone_id: "corner_table".to_owned(),
            posture: "seated with mugs of ale".to_owned(),
        }),
        "Heavy oak tavern door",
    );
    assert_eq!(
        clamped,
        Some(PartyStaging::Threshold {
            entrance: "Heavy oak tavern door".to_owned(),
        })
    );

    // Forced world event preserves ForcedEvent 100% verbatim.
    let forced = enforce_arrival_staging(
        true,
        ArrivalMode::Forced,
        Some(PartyStaging::ForcedEvent {
            description: "Ambushers kick open the cellar trapdoor and surround the party."
                .to_owned(),
        }),
        "Cellar stairs",
    );
    assert_eq!(
        forced,
        Some(PartyStaging::ForcedEvent {
            description: "Ambushers kick open the cellar trapdoor and surround the party."
                .to_owned(),
        })
    );

    // In-room voluntary move to a zone is preserved when !moved.
    let in_room = enforce_arrival_staging(
        false,
        ArrivalMode::None,
        Some(PartyStaging::InZone {
            zone_id: "oak_bar".to_owned(),
            posture: "leaning against the counter".to_owned(),
        }),
        "Front door",
    );
    assert_eq!(
        in_room,
        Some(PartyStaging::InZone {
            zone_id: "oak_bar".to_owned(),
            posture: "leaning against the counter".to_owned(),
        })
    );
}

#[test]
fn build_room_plate_prompt_is_deterministic_and_preserves_house_closing() {
    use crate::world::atlas::{
        PartyStaging, RoomBlueprint, RoomOccupant, RoomState, RoomZone, ScreenPosition,
    };

    let blueprint = RoomBlueprint {
        architecture: "Timber-framed common room with low oak beams and stone floor.".to_owned(),
        lighting: "Amber hearth glow and tallow candles.".to_owned(),
        palette: "Smoked oak, warm brass, charcoal slate.".to_owned(),
        entry_threshold: "Heavy plank doorway facing the square.".to_owned(),
        zones: vec![RoomZone {
            id: "oak_bar".to_owned(),
            name: "Oak Counter".to_owned(),
            screen_position: ScreenPosition::Right,
            description: "Long polished bar stocked with casks and pewter mugs.".to_owned(),
        }],
        discovered_features: Vec::new(),
    };
    let state = RoomState {
        party_staging: PartyStaging::Threshold {
            entrance: "Heavy plank doorway facing the square.".to_owned(),
        },
        occupants: vec![RoomOccupant {
            name: "Nella".to_owned(),
            look: "warm tavern keeper in a linen apron".to_owned(),
            voice_gender: Some("female".to_owned()),
            voice_age: None,
            portrait_media: None,
            zone_id: "oak_bar".to_owned(),
            activity: "wiping pewter tankards".to_owned(),
        }],
        state_changes: vec!["Chalk notice tacked beside the bar".to_owned()],
    };
    let heroes = vec![scene_plate::SeatedHeroVisual {
        seat: Some(1),
        persona_id: "hero-1".to_owned(),
        display_name: "Aria".to_owned(),
        species: "elf".to_owned(),
        class: "ranger".to_owned(),
        description: "slender elf ranger in a mossy green cloak".to_owned(),
        reference_picture: None,
        visual_condition: None,
    }];

    let first = scene_plate::build_room_plate_prompt(
        "The Wayfarer's Rest",
        &blueprint,
        &state,
        "Steam curls from the kettle behind the counter.",
        &heroes,
        false,
        scene_plate::CameraShot::EstablishingWide,
    );
    let second = scene_plate::build_room_plate_prompt(
        "The Wayfarer's Rest",
        &blueprint,
        &state,
        "Steam curls from the kettle behind the counter.",
        &heroes,
        false,
        scene_plate::CameraShot::EstablishingWide,
    );
    assert_eq!(first, second, "room plate prompt must be deterministic");
    assert!(first.contains("Architecture: Timber-framed common room"));
    assert!(first.contains("Materials and tones: Smoked oak"));
    assert!(!first.contains("Palette:"), "painting cue must be removed");
    assert!(
        !first.contains("fantasy adventure"),
        "fantasy adventure cue must be removed"
    );
    assert!(first.contains("Oak Counter (right)"));
    assert!(first.contains("entrance threshold"));
    assert!(first.contains("Chalk notice tacked beside the bar"));
    assert!(!first.contains("Aria"), "hero proper names must stay out");
    assert!(
        first.contains("real 35mm film") && first.contains("Strictly NOT a painting"),
        "photorealism house closing must always be present: {first}"
    );

    // Even with a huge visual beat and long blueprint text, heroes and photorealism closing are
    // never truncated away.
    let huge_beat = "A".repeat(4_000);
    let edited = scene_plate::build_room_plate_prompt(
        "The Wayfarer's Rest",
        &blueprint,
        &state,
        &huge_beat,
        &heroes,
        true,
        scene_plate::CameraShot::TwoShot,
    );
    assert!(
        edited.starts_with(
            "Re-frame this exact same room, lighting, architecture, and people from a fresh \
             camera angle using: 50mm lens at f/2.8"
        ),
        "edit prompt must request a fresh camera angle: {edited}"
    );
    assert!(
        edited.contains("slender elf ranger in a mossy green cloak"),
        "hero visuals must be preserved before truncation: {edited}"
    );
    assert!(
        edited.ends_with("Strictly PG-13 with no explicit content."),
        "house closing must be preserved before truncation: {edited}"
    );
}

#[tokio::test]
async fn clean_backtrack_restores_cached_plate_without_imagegen_and_dirty_revisit_edits_base() {
    let (dir, app) = build_test_app();
    seat_test_hero(&app, 1, "Aria").await;

    let media_dir = dir.path().join("assets").join("media");
    let layouts_dir = dir
        .path()
        .join("assets")
        .join(crate::locate::LAYOUT_DIRECTORY);
    std::fs::create_dir_all(&layouts_dir).unwrap();
    let png = valid_3x2_png();
    std::fs::write(media_dir.join("cached-crossroads.png"), &png).unwrap();
    let digest = df_imagery::oneshot_segment::picture_sha256(&png);
    let layout = df_scene_layout::SceneLayout::new(
        df_scene_layout::PictureBinding {
            name: "cached-crossroads.png".to_owned(),
            sha256: digest,
            width_px: 15,
            height_px: 10,
        },
        "sam-3.1",
        "person",
        Vec::new(),
    );
    crate::locate::write_layout(&layouts_dir, "cached-crossroads.png", &layout).unwrap();

    let mut atlas = crate::world::atlas::WorldAtlas::seed_free_roam();
    atlas
        .record_plate("lantern_crossroads", "cached-crossroads.png", false, 1)
        .unwrap();
    app.narrative().set_atlas(atlas);

    let backend = RecordingImageBackend::new();
    app.set_image_generator(Arc::new(ImageGenerator::new(
        Arc::clone(&backend) as Arc<dyn ImageBackend>
    )));

    let slot = scene_plate::PlateSlot::new();
    let restored = scene_plate::restore_cached_plate(
        &app,
        &slot,
        "lantern_crossroads",
        "Lantern Crossroads",
        "cached-crossroads.png",
    )
    .await;
    assert!(restored);
    assert_eq!(
        backend.calls().len(),
        0,
        "clean backtrack must cost $0 (zero imagegen calls)"
    );
    assert_eq!(
        slot.active_media().as_deref(),
        Some("cached-crossroads.png")
    );
    let Edit::Set(backdrop) = app.playground().scene_backdrop() else {
        panic!("restored backdrop must be set on TV");
    };
    assert_eq!(backdrop.media, "cached-crossroads.png");
    assert!(
        backdrop.layout.is_some(),
        "restored backdrop must attach stored SAM3 layout"
    );
    assert!(
        app.narrative()
            .atlas_snapshot()
            .unwrap()
            .node("lantern_crossroads")
            .unwrap()
            .cached_plate
            .as_ref()
            .unwrap()
            .has_layout
    );

    // Dirty revisit edits from the cached plate as continuity base.
    app.narrative()
        .with_atlas_mut(|atlas| atlas.mark_plate_dirty("lantern_crossroads").unwrap());
    let dirty_base = app
        .narrative()
        .atlas_snapshot()
        .unwrap()
        .node("lantern_crossroads")
        .unwrap()
        .cached_plate
        .as_ref()
        .filter(|plate| plate.dirty)
        .map(|plate| plate.media.clone());
    assert_eq!(dirty_base.as_deref(), Some("cached-crossroads.png"));

    scene_plate::spawn_scene_plate_render(
        Arc::clone(&app),
        Arc::clone(&slot),
        scene_plate::PlateRenderSpec {
            kind: "turn",
            title_indicator: scene_plate::UPDATING_SCENE_TITLE,
            place_id: "lantern_crossroads".to_owned(),
            turn_number: 5,
            location: "Lantern Crossroads".to_owned(),
            prompt: "Edit the crossroads with overturned market carts.".to_owned(),
            heroes: Vec::new(),
            scene_npcs: Vec::new(),
            continuity_base: dirty_base,
        },
    );
    let _ = wait_for_backdrop(&app, "plate-turn-").await;
    let calls = backend.calls();
    assert_eq!(calls.len(), 1);
    assert!(
        calls[0].has_base,
        "dirty revisit must edit from cached plate base"
    );
}

#[tokio::test]
async fn plate_slot_active_indicator_tracks_painting_vs_updating_and_clears_on_finish_or_stop() {
    let (_dir, app) = build_test_app();
    let backend = RecordingImageBackend::with_delay(Duration::from_millis(120));
    app.set_image_generator(Arc::new(ImageGenerator::new(
        Arc::clone(&backend) as Arc<dyn ImageBackend>
    )));

    let slot = scene_plate::PlateSlot::new();
    assert_eq!(slot.active_indicator(), None);

    scene_plate::spawn_scene_plate_render(
        Arc::clone(&app),
        Arc::clone(&slot),
        scene_plate::PlateRenderSpec {
            kind: "opening",
            title_indicator: scene_plate::PAINTING_SCENE_TITLE,
            place_id: "lantern_crossroads".to_owned(),
            turn_number: 0,
            location: "Lantern Crossroads".to_owned(),
            prompt: "Opening square.".to_owned(),
            heroes: Vec::new(),
            scene_npcs: Vec::new(),
            continuity_base: None,
        },
    );
    assert_eq!(
        slot.active_indicator(),
        Some(scene_plate::PAINTING_SCENE_TITLE)
    );

    // Supersede with a turn render -> indicator switches to UPDATING_SCENE_TITLE.
    scene_plate::spawn_scene_plate_render(
        Arc::clone(&app),
        Arc::clone(&slot),
        scene_plate::PlateRenderSpec {
            kind: "turn",
            title_indicator: scene_plate::UPDATING_SCENE_TITLE,
            place_id: "lantern_crossroads".to_owned(),
            turn_number: 1,
            location: "Lantern Crossroads".to_owned(),
            prompt: "Updated square.".to_owned(),
            heroes: Vec::new(),
            scene_npcs: Vec::new(),
            continuity_base: None,
        },
    );
    assert_eq!(
        slot.active_indicator(),
        Some(scene_plate::UPDATING_SCENE_TITLE)
    );

    // Wait for completion -> indicator clears automatically.
    let _ = wait_for_backdrop(&app, "plate-turn-").await;
    wait_until(Duration::from_secs(2), || slot.active_indicator().is_none()).await;
    assert_eq!(slot.active_indicator(), None);

    // Stop mid-flight -> indicator clears immediately.
    scene_plate::spawn_scene_plate_render(
        Arc::clone(&app),
        Arc::clone(&slot),
        scene_plate::PlateRenderSpec {
            kind: "clock",
            title_indicator: scene_plate::UPDATING_SCENE_TITLE,
            place_id: "lantern_crossroads".to_owned(),
            turn_number: 1,
            location: "Lantern Crossroads".to_owned(),
            prompt: "Clock refresh.".to_owned(),
            heroes: Vec::new(),
            scene_npcs: Vec::new(),
            continuity_base: None,
        },
    );
    assert_eq!(
        slot.active_indicator(),
        Some(scene_plate::UPDATING_SCENE_TITLE)
    );
    slot.stop();
    assert_eq!(slot.active_indicator(), None);
}

#[test]
fn clock_plate_refresh_respects_interval_in_flight_idle_cutoff_and_seated_players() {
    let policy = scene_plate::ScenePlatePolicy::default();
    assert_eq!(policy.interval_secs, 60);
    assert_eq!(policy.idle_cutoff_secs, 300);

    // Before 60s -> false.
    assert!(!scene_plate::should_render_clock_plate(
        policy,
        Some(Duration::from_secs(59)),
        Duration::from_secs(30),
        false,
        true,
    ));
    // At 60s with active table and nothing in flight -> true.
    assert!(scene_plate::should_render_clock_plate(
        policy,
        Some(Duration::from_secs(60)),
        Duration::from_secs(60),
        false,
        true,
    ));
    // Render in flight -> false.
    assert!(!scene_plate::should_render_clock_plate(
        policy,
        Some(Duration::from_secs(90)),
        Duration::from_secs(60),
        true,
        true,
    ));
    // Past idle cutoff (300s) -> false so abandoned tables never burn credits.
    assert!(!scene_plate::should_render_clock_plate(
        policy,
        Some(Duration::from_secs(90)),
        Duration::from_secs(300),
        false,
        true,
    ));
    // No seated players -> false.
    assert!(!scene_plate::should_render_clock_plate(
        policy,
        Some(Duration::from_secs(90)),
        Duration::from_secs(10),
        false,
        false,
    ));
    // No completed plate yet -> false.
    assert!(!scene_plate::should_render_clock_plate(
        policy,
        None,
        Duration::from_secs(10),
        false,
        true,
    ));
    // idle_cutoff_secs = 0 disables idle cutoff.
    let no_cutoff = scene_plate::ScenePlatePolicy {
        idle_cutoff_secs: 0,
        ..policy
    };
    assert!(scene_plate::should_render_clock_plate(
        no_cutoff,
        Some(Duration::from_secs(60)),
        Duration::from_secs(10_000),
        false,
        true,
    ));
    // interval_secs = 0 disables clock refresh.
    let no_interval = scene_plate::ScenePlatePolicy {
        interval_secs: 0,
        ..policy
    };
    assert!(!scene_plate::should_render_clock_plate(
        no_interval,
        Some(Duration::from_secs(600)),
        Duration::from_secs(10),
        false,
        true,
    ));
}

#[test]
fn npc_epistemic_facts_strictly_exclude_other_places_and_private_hero_details() {
    use crate::seat::live_state::WitnessedBeat;
    use crate::world::atlas::{
        PartyStaging, RoomBlueprint, RoomOccupant, RoomState, RoomZone, ScreenPosition,
    };

    assert!(NPC_DIALOGUE_INSTRUCTION.contains("ONLY know what you have directly seen or heard"));
    assert_eq!(npc_dialogue_schema()["additionalProperties"], json!(false));

    let blueprint = RoomBlueprint {
        architecture: "Low timber tavern hall with hearth and shuttered windows.".to_owned(),
        lighting: "Warm hearth glow and tallow candles.".to_owned(),
        palette: "Dark oak, iron, worn wool.".to_owned(),
        entry_threshold: "Heavy oak tavern door.".to_owned(),
        zones: vec![RoomZone {
            id: "oak_bar".to_owned(),
            name: "Oak Counter".to_owned(),
            screen_position: ScreenPosition::Right,
            description: "Long counter lined with pewter mugs and casks.".to_owned(),
        }],
        discovered_features: Vec::new(),
    };
    let room_state = RoomState {
        party_staging: PartyStaging::Threshold {
            entrance: "Heavy oak tavern door.".to_owned(),
        },
        occupants: vec![RoomOccupant {
            name: "Mara Fenwick".to_owned(),
            look: "steady-eyed innkeeper in a patched wool apron".to_owned(),
            voice_gender: Some("female".to_owned()),
            voice_age: None,
            portrait_media: None,
            zone_id: "oak_bar".to_owned(),
            activity: "polishing pewter mugs behind the counter".to_owned(),
        }],
        state_changes: vec!["Wet boot prints beside the threshold".to_owned()],
    };
    let party = vec![PartyHeroSnapshot {
        seat: 1,
        name: "Kaelen".to_owned(),
        species: "Human".to_owned(),
        class: "Rogue".to_owned(),
        level: 1,
        hp: Some(10),
        max_hp: Some(10),
        armor_class: Some(14),
        backstory: "Secretly an exiled royal spy carrying a stolen cipher in a hidden boot."
            .to_owned(),
        presentation: Some("man".to_owned()),
        pronouns: "he/him".to_owned(),
        magic: None,
        ..PartyHeroSnapshot::default()
    }];
    let mut witnessed_beats = vec![
        WitnessedBeat {
            place_id: "lantern_crossroads".to_owned(),
            turn: 1,
            speaker: Some("Kaelen".to_owned()),
            text: "I pull the black-wax notice off the charter board and slip it into my pocket."
                .to_owned(),
            present_npcs: Vec::new(),
        },
        WitnessedBeat {
            place_id: "lantern_crossroads".to_owned(),
            turn: 1,
            speaker: None,
            text: "Kaelen tucks the black-wax notice out of sight beneath his cloak.".to_owned(),
            present_npcs: Vec::new(),
        },
    ];
    // Add 10 beats inside wayfarers_rest to verify both inclusion and 8-beat cap.
    for turn in 2..=11 {
        witnessed_beats.push(WitnessedBeat {
            place_id: "wayfarers_rest".to_owned(),
            turn,
            speaker: Some("Kaelen".to_owned()),
            text: format!("Tavern beat {turn} at the hearth."),
            present_npcs: Vec::new(),
        });
    }
    let npc = NpcSpeech {
        speaker: "Mara Fenwick".to_owned(),
        line: "Draft line that must be replaced.".to_owned(),
        voice_gender: VoiceGender::Female,
        voice_age: VoiceAge::Adult,
        delivery: VoiceDelivery::Neutral,
        spoken_performance: None,
        emotion_shift: None,
        npc_knows: Vec::new(),
        addressed_npc: None,
        private_to_acting_hero: false,
    };

    let (facts, witnessed_count) = build_npc_epistemic_facts(&NpcEpistemicContext {
        npc: &npc,
        current_place_id: "wayfarers_rest",
        place_name: "Wayfarer's Rest",
        room_blueprint: Some(&blueprint),
        room_state: Some(&room_state),
        scene_npcs: &[],
        party: &party,
        witnessed_beats: &witnessed_beats,
        current_action_actor: "Kaelen",
        current_action_kind: "answer",
        current_action_text: "Good morning. What news is going around town?",
        current_action_target: Some("Mara Fenwick"),
    });

    assert_eq!(witnessed_count, 8, "same-room beats must cap at 8");
    let serialized = serde_json::to_string(&facts).expect("serialize npc facts");
    assert!(
        !serialized.contains("black-wax notice")
            && !serialized.contains("charter board")
            && !serialized.contains("lantern_crossroads"),
        "other-location actions must NEVER appear in NPC epistemic facts: {serialized}"
    );
    assert!(
        !serialized.contains("exiled royal spy")
            && !serialized.contains("stolen cipher")
            && !serialized.contains("backstory"),
        "private hero backstory must NEVER appear in NPC epistemic facts: {serialized}"
    );
    assert_eq!(facts["npc"]["name"], json!("Mara Fenwick"));
    assert_eq!(facts["npc"]["zone"], json!("Oak Counter"));
    assert_eq!(
        facts["npc"]["activity"],
        json!("polishing pewter mugs behind the counter")
    );
    assert_eq!(facts["room"]["place_name"], json!("Wayfarer's Rest"));
    assert!(serialized.contains("Wet boot prints beside the threshold"));
    assert!(serialized.contains("Tavern beat 11 at the hearth."));
    assert!(!serialized.contains("Tavern beat 2 at the hearth."));
    assert!(serialized.contains("What news is going around town?"));
}

#[tokio::test]
async fn npc_epistemic_pass_replaces_storyteller_npc_line_with_isolated_reply() {
    let (_dir, app) = build_test_app();
    seat_test_hero(&app, 1, "Kaelen").await;

    let calls = Arc::new(AtomicUsize::new(0));
    let script = Arc::new(ScriptedBackend::new(
        vec![
            TextReceipt::from(TextOutcome::Answered(json!({
                "narration": "Mara Fenwick looks up from the pewter mugs behind the oak bar.",
                "speaker": "Mara Fenwick",
                "speaker_kind": "npc",
                "npc_speech": {
                    "speaker": "Mara Fenwick",
                    "line": "That black-wax notice in your pocket looks dangerous!",
                    "voice_gender": "female"
                },
                "scene_npcs": [
                    {
                        "name": "Mara Fenwick",
                        "look": "steady-eyed innkeeper in a patched wool apron",
                        "voice_gender": "female"
                    }
                ],
                "location": "Wayfarer's Rest",
                "prompt_for_party": "How do you reply to Mara?",
                "music_mood": "calm",
                "camera_shot": "two_shot",
                "render_scene_plate": false,
                "scene_visual_prompt": "",
                "roll_request": null,
                "spatial_update": { "action": "stay" },
                "discoveries": [],
                "place_mutations": [],
                "arrival_mode": "none",
                "room_blueprint": null,
                "room_state_delta": null
            }))),
            TextReceipt::from(TextOutcome::Answered(json!({
                "line": "Morning, traveler. Step near the hearth if the road mist chilled you."
            }))),
        ],
        Arc::clone(&calls),
    ));
    let text = Arc::new(TextRuntime::new(
        BackendChoice::Scripted(script, None),
        Arc::new(|_| {}),
    ));
    app.set_text(text);

    app.narrative()
        .open_opening_scene(&app, AdventureMode::FreeRoam)
        .await;

    let ask_1 = app.seats().talk().ask_of(1).expect("opening ask").id;
    app.seats()
        .say(
            1,
            Line {
                text: "I step up to the bar and wish the innkeeper good morning.".to_owned(),
                to: Some("Mara Fenwick".to_owned()),
                kind: SayKind::Answer,
                thing: None,
                ask: Some(ask_1),
            },
        )
        .expect("submit turn");

    wait_until(Duration::from_secs(5), || {
        app.seats()
            .talk()
            .ask_of(1)
            .is_some_and(|ask| ask.id != ask_1)
    })
    .await;

    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "Storyteller turn + bounded epistemic NPC reply must run as two isolated calls"
    );
    let heard = app.seats().talk().snapshot_heard();
    assert!(
        heard.iter().any(|line| {
            line.speaker.as_deref() == Some("Mara Fenwick")
                && line.text.contains("Step near the hearth")
        }),
        "clean epistemic NPC reply must be recorded in Story transcript: {heard:?}"
    );
    assert!(
        !heard
            .iter()
            .any(|line| line.text.contains("black-wax notice")),
        "Storyteller leaked draft line must never reach Story transcript: {heard:?}"
    );
    let logs: Vec<String> = app
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .map(|entry| entry.text)
        .collect();
    assert!(
        logs.iter()
            .any(|line| line.contains("NARRATIVE npc_epistemic_reply")),
        "epistemic NPC pass must emit structured audit log: {logs:?}"
    );

    app.narrative().stop_dm_session();
}

#[test]
fn room_plate_prompt_enforces_photorealism_and_preserves_heroes_on_verbose_blueprint() {
    use crate::world::atlas::{
        PartyStaging, RoomBlueprint, RoomOccupant, RoomState, RoomZone, ScreenPosition,
    };

    let zones: Vec<RoomZone> = (1..=8)
        .map(|index| RoomZone {
            id: format!("zone_{index}"),
            name: format!("Carved Timber Alcove {index}"),
            screen_position: ScreenPosition::ALL[(index - 1) % ScreenPosition::ALL.len()],
            description: format!(
                "Weathered oak beams, iron lantern brackets, stacked wool cloaks, stone bench, \
                 scuffed flagstones, and brass hooks marking alcove number {index} along the hall"
            ),
        })
        .collect();
    let blueprint = RoomBlueprint {
        architecture: "Expansive medieval timber-and-stone coaching inn common room with smoke-\
            darkened oak rafters, uneven flagstones, shuttered casements, and iron chandeliers."
            .to_owned(),
        lighting: "Soft overcast daylight filtering through leaded glass mixed with warm hearth \
            firelight and tallow candles on rough oak tables."
            .to_owned(),
        palette: "Smoked oak, muted slate grey, dull iron, worn linen, dry peat brown.".to_owned(),
        entry_threshold: "Heavy plank double doorway opening off the misty cobbled crossroads."
            .to_owned(),
        zones,
        discovered_features: Vec::new(),
    };
    let room_state = RoomState {
        party_staging: PartyStaging::InZone {
            zone_id: "zone_1".to_owned(),
            posture: "standing alertly beside the hearth bench".to_owned(),
        },
        occupants: vec![RoomOccupant {
            name: "Mara Fenwick".to_owned(),
            look: "weathered middle-aged innkeeper with braided hair and patched wool apron"
                .to_owned(),
            voice_gender: Some("female".to_owned()),
            voice_age: None,
            portrait_media: None,
            zone_id: "zone_2".to_owned(),
            activity: "pouring spiced cider from a stoneware pitcher".to_owned(),
        }],
        state_changes: vec![
            "Muddy boot tracks drying near the threshold".to_owned(),
            "Iron poker resting across the hearth stones".to_owned(),
        ],
    };
    let heroes = vec![
        scene_plate::SeatedHeroVisual {
            seat: Some(1),
            persona_id: "hero-1".to_owned(),
            display_name: "Kaelen".to_owned(),
            species: "Human".to_owned(),
            class: "Rogue".to_owned(),
            description: "lean human scout in weathered charcoal wool cloak and scuffed leather"
                .to_owned(),
            reference_picture: None,
            visual_condition: None,
        },
        scene_plate::SeatedHeroVisual {
            seat: Some(2),
            persona_id: "hero-2".to_owned(),
            display_name: "Bram".to_owned(),
            species: "Dwarf".to_owned(),
            class: "Cleric".to_owned(),
            description: "stocky bearded dwarf in dull mail hauberk and soot-stained surcoat"
                .to_owned(),
            reference_picture: None,
            visual_condition: None,
        },
    ];

    let prompt = scene_plate::build_room_plate_prompt(
        "The Wayfarer's Rest",
        &blueprint,
        &room_state,
        &"A quiet breeze stirs the hearth ash and candle flames across the hall. ".repeat(10),
        &heroes,
        false,
        scene_plate::CameraShot::EstablishingWide,
    );

    assert!(
        prompt.chars().count() <= 3_400,
        "prompt must remain bounded below backend limit: {}",
        prompt.chars().count()
    );
    assert!(
        !prompt.contains("fantasy adventure") && !prompt.contains("Palette:"),
        "painting/fantasy cues must never appear: {prompt}"
    );
    assert!(
        prompt.contains("Materials and tones:"),
        "renamed materials cue must appear: {prompt}"
    );
    assert!(
        prompt.contains("lean human scout in weathered charcoal wool cloak")
            && prompt.contains("stocky bearded dwarf in dull mail hauberk"),
        "both seated heroes must be preserved even with verbose 8-zone blueprints: {prompt}"
    );
    assert!(
        prompt.contains("real 35mm film")
            && prompt.contains("Strictly NOT a painting, illustration, concept art")
            && prompt.ends_with("Strictly PG-13 with no explicit content."),
        "35mm photorealism closing must never be clipped: {prompt}"
    );
}

#[test]
fn choose_continuity_base_prefers_clean_anchor_plate_to_prevent_compounding() {
    let (dir, app) = build_test_app();
    let media_dir = dir.path().join("assets").join("media");
    std::fs::write(media_dir.join("plate-anchor.png"), valid_3x2_png()).unwrap();
    std::fs::write(media_dir.join("plate-edit-3.png"), valid_3x2_png()).unwrap();

    let mut atlas = crate::world::atlas::WorldAtlas::seed_free_roam();
    atlas
        .record_plate("lantern_crossroads", "plate-anchor.png", true, 0)
        .unwrap();
    atlas
        .record_plate("lantern_crossroads", "plate-edit-3.png", true, 3)
        .unwrap();
    let cached = atlas
        .node("lantern_crossroads")
        .unwrap()
        .cached_plate
        .clone()
        .unwrap();
    assert_eq!(cached.anchor_media.as_deref(), Some("plate-anchor.png"));
    assert_eq!(cached.media, "plate-edit-3.png");

    let slot = scene_plate::PlateSlot::new();
    slot.seed_restored(
        "Lantern Crossroads".to_owned(),
        "plate-edit-3.png".to_owned(),
        None,
    );

    assert_eq!(
        scene_plate::choose_continuity_base(
            &app,
            &slot,
            "lantern_crossroads",
            "Lantern Crossroads",
            Some(&cached),
            false,
            scene_plate::ContinuityMode::PreferAnchor,
        )
        .as_deref(),
        Some("plate-anchor.png"),
        "normal/clock same-location refreshes must anchor to the clean first plate"
    );
    assert_eq!(
        scene_plate::choose_continuity_base(
            &app,
            &slot,
            "lantern_crossroads",
            "Lantern Crossroads",
            Some(&cached),
            false,
            scene_plate::ContinuityMode::PreferLatest,
        )
        .as_deref(),
        Some("plate-edit-3.png"),
        "dramatic physical state changes may edit from the latest plate"
    );
    assert_eq!(
        scene_plate::choose_continuity_base(
            &app,
            &slot,
            "lantern_crossroads",
            "Lantern Crossroads",
            Some(&cached),
            false,
            scene_plate::ContinuityMode::FreshAction,
        ),
        None,
        "combat/action break must render fresh with no static base lock"
    );
    assert_eq!(
        scene_plate::choose_continuity_base(
            &app,
            &slot,
            "brand_new_room",
            "Brand New Room",
            None,
            true,
            scene_plate::ContinuityMode::PreferAnchor,
        ),
        None,
        "first arrival in a new place must render fresh with no continuity base"
    );

    // ALPHA-128: legacy colliding anchor plates and foreign-room plates must be rejected.
    let legacy = "plate-41e7f720-turn-13.png";
    let foreign = "plate-41e7f720-turn-carters_guild_office-1797025000-4.png";
    let own = "plate-41e7f720-turn-lantern_crossroads-1797025000-5.png";
    std::fs::write(media_dir.join(legacy), valid_3x2_png()).unwrap();
    std::fs::write(media_dir.join(foreign), valid_3x2_png()).unwrap();
    std::fs::write(media_dir.join(own), valid_3x2_png()).unwrap();

    atlas
        .record_plate("lantern_crossroads", legacy, true, 10)
        .unwrap();
    let legacy_cached = atlas
        .node("lantern_crossroads")
        .and_then(|node| node.cached_plate.as_ref())
        .cloned()
        .unwrap();
    let bad_cached = crate::world::atlas::CachedPlate {
        media: legacy.to_owned(),
        anchor_media: Some(legacy.to_owned()),
        ..legacy_cached
    };
    assert_eq!(
        scene_plate::choose_continuity_base(
            &app,
            &slot,
            "lantern_crossroads",
            "Lantern Crossroads",
            Some(&bad_cached),
            true,
            scene_plate::ContinuityMode::PreferAnchor,
        ),
        None,
        "legacy restart-colliding plate names must never be reused as continuity base"
    );
    let foreign_cached = crate::world::atlas::CachedPlate {
        media: foreign.to_owned(),
        anchor_media: Some(foreign.to_owned()),
        has_layout: true,
        captured_turn: 11,
        dirty: false,
    };
    assert_eq!(
        scene_plate::choose_continuity_base(
            &app,
            &slot,
            "lantern_crossroads",
            "Lantern Crossroads",
            Some(&foreign_cached),
            true,
            scene_plate::ContinuityMode::PreferAnchor,
        ),
        None,
        "a plate belonging to a different room must be rejected as continuity base"
    );
    let own_cached = crate::world::atlas::CachedPlate {
        media: own.to_owned(),
        anchor_media: Some(own.to_owned()),
        has_layout: true,
        captured_turn: 12,
        dirty: false,
    };
    assert_eq!(
        scene_plate::choose_continuity_base(
            &app,
            &slot,
            "lantern_crossroads",
            "Lantern Crossroads",
            Some(&own_cached),
            true,
            scene_plate::ContinuityMode::PreferAnchor,
        )
        .as_deref(),
        Some(own),
        "a matching room-scoped timestamped plate must be accepted as continuity anchor"
    );
    // Recording a new clean room-scoped plate must purge a legacy colliding anchor permanently.
    atlas.node_mut("lantern_crossroads").unwrap().cached_plate = Some(bad_cached);
    atlas
        .record_plate("lantern_crossroads", own, true, 13)
        .unwrap();
    assert_eq!(
        atlas
            .node("lantern_crossroads")
            .unwrap()
            .cached_plate
            .as_ref()
            .unwrap()
            .anchor_media
            .as_deref(),
        Some(own),
        "record_plate must replace legacy colliding anchor_media with the clean room-scoped plate"
    );
    let generated = scene_plate::next_plate_media_name(&app, "market_lane", "turn");
    assert!(
        generated.starts_with("plate-turn-market_lane-"),
        "generated plate name must embed kind and room slug: {generated}"
    );
    assert!(crate::world::atlas::plate_media_matches_place(
        &format!("{generated}.png"),
        "market_lane"
    ));
    assert!(!crate::world::atlas::plate_media_matches_place(
        &format!("{generated}.png"),
        "carters_guild_office"
    ));
}

#[test]
fn camera_shot_schema_clock_rotation_and_focal_length_injection() {
    use crate::world::atlas::{PartyStaging, RoomBlueprint, RoomState};

    let schema = storyteller_turn_schema();
    let required = schema["required"].as_array().expect("required array");
    assert!(required.iter().any(|field| field == "camera_shot"));
    let enum_values: Vec<&str> = schema["properties"]["camera_shot"]["enum"]
        .as_array()
        .expect("camera_shot enum")
        .iter()
        .filter_map(|value| value.as_str())
        .collect();
    assert_eq!(
        enum_values,
        vec![
            "establishing_wide",
            "medium_ensemble",
            "two_shot",
            "tight_dramatic",
            "low_angle_heroic",
            "detail_insert",
        ]
    );

    for shot in scene_plate::CameraShot::ALL {
        let candidate = json!({
            "narration": "Rain spatters against the shutters.",
            "speaker": "Storyteller",
            "speaker_kind": "storyteller",
            "npc_speech": null,
            "scene_npcs": [],
            "location": "Wayfarer's Rest",
            "prompt_for_party": "What do you do?",
            "music_mood": "calm",
            "camera_shot": shot.key(),
            "render_scene_plate": false,
            "scene_visual_prompt": "",
            "roll_request": null,
            "spatial_update": { "action": "stay" },
            "discoveries": [],
            "place_mutations": [],
            "arrival_mode": "none",
            "room_blueprint": null,
            "room_state_delta": null
        });
        let parsed = parse_turn_response(&candidate, &[1]).expect("valid camera_shot");
        assert_eq!(parsed.camera_shot, shot);
    }

    let invalid = json!({
        "narration": "Rain spatters against the shutters.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "location": "Wayfarer's Rest",
        "prompt_for_party": "What do you do?",
        "music_mood": "calm",
        "camera_shot": "drone_orbit",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    assert!(parse_turn_response(&invalid, &[1]).is_err());

    // Clock rotation must ALWAYS differ from last_camera_shot.
    for shot in scene_plate::CameraShot::ALL {
        assert_ne!(
            scene_plate::next_clock_camera_shot(Some(shot), true),
            shot,
            "clock shot with NPCs must never repeat {shot:?}"
        );
        assert_ne!(
            scene_plate::next_clock_camera_shot(Some(shot), false),
            shot,
            "clock shot without NPCs must never repeat {shot:?}"
        );
    }
    assert_eq!(
        scene_plate::next_clock_camera_shot(Some(scene_plate::CameraShot::MediumEnsemble), true),
        scene_plate::CameraShot::TwoShot
    );
    assert_eq!(
        scene_plate::next_clock_camera_shot(Some(scene_plate::CameraShot::MediumEnsemble), false),
        scene_plate::CameraShot::EstablishingWide
    );

    let blueprint = RoomBlueprint {
        architecture: "Timber tavern hall.".to_owned(),
        lighting: "Candlelight.".to_owned(),
        palette: "Dark oak.".to_owned(),
        entry_threshold: "Front door.".to_owned(),
        zones: Vec::new(),
        discovered_features: Vec::new(),
    };
    let room_state = RoomState {
        party_staging: PartyStaging::Threshold {
            entrance: "Front door.".to_owned(),
        },
        occupants: Vec::new(),
        state_changes: Vec::new(),
    };
    let expected_lenses = [
        (scene_plate::CameraShot::EstablishingWide, "24mm"),
        (scene_plate::CameraShot::MediumEnsemble, "35mm"),
        (scene_plate::CameraShot::TwoShot, "50mm"),
        (scene_plate::CameraShot::TightDramatic, "85mm"),
        (scene_plate::CameraShot::LowAngleHeroic, "28mm"),
        (scene_plate::CameraShot::DetailInsert, "50mm"),
    ];
    for (shot, focal) in expected_lenses {
        let fresh = scene_plate::build_room_plate_prompt(
            "Wayfarer's Rest",
            &blueprint,
            &room_state,
            "Quiet evening.",
            &[],
            false,
            shot,
        );
        assert!(
            fresh.starts_with(&format!("Camera & framing: {focal}")),
            "fresh prompt for {shot:?} must lead with {focal}: {fresh}"
        );
        let edited = scene_plate::build_room_plate_prompt(
            "Wayfarer's Rest",
            &blueprint,
            &room_state,
            "Quiet evening.",
            &[],
            true,
            shot,
        );
        assert!(
            edited.starts_with(&format!(
                "Re-frame this exact same room, lighting, architecture, and people from a fresh \
                 camera angle using: {focal}"
            )),
            "edit prompt for {shot:?} must explicitly re-frame with {focal}: {edited}"
        );
    }
}

#[tokio::test]
async fn present_player_speech_highlights_anchored_hero_and_falls_back_to_caption() {
    let (_dir, app) = build_test_app();
    let slot = scene_plate::PlateSlot::new();

    // Without an anchored SAM3 layout yet, accessibility caption must still show who spoke.
    let region = present_player_speech(
        &app,
        &slot,
        1,
        "Kaelen",
        "Hold the lantern higher by the door.",
        None,
    )
    .await;
    assert_eq!(region, None);
    let snap = app.playground().snapshot();
    let Edit::Set(narration) = snap.scene.narration else {
        panic!("expected fallback accessibility narration caption");
    };
    assert_eq!(narration.speaker.as_deref(), Some("Kaelen"));
    assert_eq!(narration.text, "Hold the lantern higher by the door.");

    // With an anchored SAM3 hero region, the speaking hero highlights with Speaking bubble.
    let layout = sample_layout(
        "tv-lobby-hall.png",
        &[
            ("r00000001", "hero-1", "Kaelen"),
            ("r00000002", "sela_rook", "Sela Rook"),
        ],
    );
    slot.seed_restored(
        "Wayfarer's Rest".to_owned(),
        "tv-lobby-hall.png".to_owned(),
        Some(layout.clone()),
    );
    crate::playground::apply_scene_change(
        &app,
        SceneChange::Image {
            slot: ImageSlot::TvBackdrop,
            media: "tv-lobby-hall.png".to_owned(),
            caption: None,
            rotation_degrees: 0,
            slide: None,
            layout: Some(layout),
            plate: PlateKind::Room,
        },
    )
    .await
    .expect("seed backdrop with layout");

    let anchored = present_player_speech(
        &app,
        &slot,
        1,
        "Kaelen",
        "We saw the lantern flicker down Market Lane.",
        None,
    )
    .await;
    assert_eq!(anchored.as_deref(), Some("hero-1"));
    let snap2 = app.playground().snapshot();
    assert!(
        !matches!(snap2.scene.narration, Edit::Set(_)),
        "DM narration must clear before showing the anchored player speech bubble"
    );
    let Edit::Set(roleplay) = snap2.scene.roleplay else {
        panic!("expected roleplay overlay set with anchored player SAM3 bubble");
    };
    assert!(
        roleplay.bubbles.iter().any(|bubble| {
            bubble.line == "We saw the lantern flicker down Market Lane." && bubble.anchor.is_some()
        }),
        "speaking player hero must receive a SAM3-anchored speaking bubble: {:?}",
        roleplay.bubbles
    );
}

#[test]
fn room_plate_and_sam_candidates_enforce_npc_gender_presentation_matching_voice_gender() {
    use crate::world::atlas::{
        PartyStaging, RoomBlueprint, RoomOccupant, RoomState, RoomZone, ScreenPosition,
    };

    let (_dir, app) = build_test_app();
    let blueprint = RoomBlueprint {
        architecture: "Timber tavern hall.".to_owned(),
        lighting: "Warm candlelight.".to_owned(),
        palette: "Dark oak.".to_owned(),
        entry_threshold: "Front doorway.".to_owned(),
        zones: vec![RoomZone {
            id: "bar".to_owned(),
            name: "Oak Bar".to_owned(),
            screen_position: ScreenPosition::Right,
            description: "Long oak bar.".to_owned(),
        }],
        discovered_features: Vec::new(),
    };
    let room_state = RoomState {
        party_staging: PartyStaging::Threshold {
            entrance: "Front doorway.".to_owned(),
        },
        occupants: vec![
            RoomOccupant {
                name: "Sela Rook".to_owned(),
                look: "weathered dock-watch courier in wool cloak".to_owned(),
                voice_gender: Some("female".to_owned()),
                voice_age: None,
                portrait_media: None,
                zone_id: "bar".to_owned(),
                activity: "checking a manifest".to_owned(),
            },
            RoomOccupant {
                name: "Bram Hale".to_owned(),
                look: "tall lantern-keeper in oiled coat".to_owned(),
                voice_gender: Some("male".to_owned()),
                voice_age: None,
                portrait_media: None,
                zone_id: "bar".to_owned(),
                activity: "trimming a wick".to_owned(),
            },
        ],
        state_changes: Vec::new(),
    };

    let prompt = scene_plate::build_room_plate_prompt(
        "Wayfarer's Rest",
        &blueprint,
        &room_state,
        "Quiet conversation.",
        &[],
        false,
        scene_plate::CameraShot::TwoShot,
    );
    assert!(
        prompt.contains("woman, weathered dock-watch courier in wool cloak"),
        "female voice_gender occupant must explicitly prompt woman presentation: {prompt}"
    );
    assert!(
        prompt.contains("man, tall lantern-keeper in oiled coat"),
        "male voice_gender occupant must explicitly prompt man presentation: {prompt}"
    );

    let candidates = scene_plate::build_identify_candidates(
        &app,
        &[],
        &[SceneNpc {
            name: "Sela Rook".to_owned(),
            look: "weathered dock-watch courier in wool cloak".to_owned(),
            voice_gender: VoiceGender::Female,
            voice_age: VoiceAge::Adult,
            stage_layer: StageLayer::Foreground,
            damage_state: DamageState::None,
        }],
    );
    let sela = candidates
        .iter()
        .find(|candidate| candidate.name == "sela_rook")
        .expect("sela_rook SAM candidate");
    assert_eq!(
        sela.description.as_deref(),
        Some("woman, weathered dock-watch courier in wool cloak")
    );
}

#[tokio::test]
async fn quiet_storyteller_direct_npc_turn_skips_dm_tts_and_delivers_immediately() {
    let direct_npc = json!({
        "narration": "",
        "speaker": "Sela Rook",
        "speaker_kind": "npc",
        "npc_speech": {
            "speaker": "Sela Rook",
            "line": "The night watch sealed the south pier before dawn.",
            "voice_gender": "female",
            "npc_knows": ["South pier was sealed before dawn by the watch."]
        },
        "scene_npcs": [
            {
                "name": "Sela Rook",
                "look": "weathered dock-watch courier in wool cloak",
                "voice_gender": "female"
            }
        ],
        "location": "Wayfarer's Rest",
        "prompt_for_party": "What do you ask Sela next?",
        "suggested_actions": [
            {
                "label": "Ask who sealed it",
                "line": "I ask Sela who gave the order to seal the south pier."
            },
            {
                "label": "Head to the pier",
                "line": "I thank Sela and make straight for the south pier."
            },
            {
                "label": "Offer a silver coin",
                "line": "I slide a silver coin across the bar for any name she heard."
            }
        ],
        "story_lead_update": "Night watch sealed the south pier before dawn.",
        "music_mood": "mystery",
        "camera_shot": "two_shot",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let parsed = parse_turn_response(&direct_npc, &[1]).expect("empty narration valid for NPC");
    assert!(parsed.narration.is_empty());

    // Empty narration MUST still be rejected when speaker_kind is storyteller.
    let mut invalid_storyteller = direct_npc.clone();
    invalid_storyteller["speaker_kind"] = json!("storyteller");
    invalid_storyteller["npc_speech"] = json!(null);
    assert!(parse_turn_response(&invalid_storyteller, &[1]).is_err());

    let (_dir, app) = build_test_app();
    seat_test_hero(&app, 1, "Aria").await;

    let port = CountingTtsPort::new(b"ID3-fake-mp3-audio-payload".to_vec());
    let speech = Speech::new(Arc::clone(&app), Arc::clone(&port) as Arc<dyn SpeechPort>);
    app.playground()
        .change_all(vec![ControlsChange::Tts(true)], &[], 0, |_| {})
        .expect("enable tts");
    app.set_speech(speech);

    let calls = Arc::new(AtomicUsize::new(0));
    let script = Arc::new(ScriptedBackend::new(
        vec![
            TextReceipt::from(TextOutcome::Answered(direct_npc)),
            TextReceipt::from(TextOutcome::Answered(json!({
                "line": "The watch captain barred the south pier before sunrise, friend."
            }))),
        ],
        Arc::clone(&calls),
    ));
    let text = Arc::new(TextRuntime::new(
        BackendChoice::Scripted(script, None),
        Arc::new(|_| {}),
    ));
    app.set_text(text);

    app.narrative()
        .open_opening_scene(&app, AdventureMode::FreeRoam)
        .await;

    let ask_1 = app.seats().talk().ask_of(1).expect("opening ask").id;
    app.seats()
        .say(
            1,
            Line {
                text: "Sela, what happened down at the docks?".to_owned(),
                to: Some("Sela Rook".to_owned()),
                kind: SayKind::Answer,
                thing: None,
                ask: Some(ask_1),
            },
        )
        .expect("submit direct npc line");

    wait_until(Duration::from_secs(5), || {
        app.seats()
            .talk()
            .ask_of(1)
            .is_some_and(|ask| ask.id != ask_1)
    })
    .await;

    // 1 opening narrator clip + 1 NPC clip ONLY — DM turn narration TTS was skipped completely!
    let voices = port.voices_called();
    assert_eq!(
        voices.len(),
        2,
        "quiet storyteller turn must skip DM TTS (expected 2 total clips, got {voices:?})"
    );
    assert_eq!(voices[0], "onwK4e9ZLuTAKqWW03F9");
    assert_ne!(voices[1], "onwK4e9ZLuTAKqWW03F9");

    // Story transcript must NOT record an empty DM line, and MUST record Sela's line.
    let heard = app.seats().talk().snapshot_heard();
    assert!(
        heard.iter().all(|line| !line.text.trim().is_empty()),
        "quiet storyteller must never push empty narration lines into Story: {heard:?}"
    );
    assert!(
        heard.iter().any(|line| {
            line.speaker.as_deref() == Some("Sela Rook")
                && line.text.contains("barred the south pier")
        }),
        "NPC reply must be recorded directly in Story: {heard:?}"
    );

    // NPC line was delivered immediately (zero delay) to the TV scene.
    let snap = app.playground().snapshot();
    match snap.scene.narration {
        Edit::Set(narration) => {
            assert_eq!(narration.speaker.as_deref(), Some("Sela Rook"));
            assert!(narration.text.contains("barred the south pier"));
        }
        other => panic!("expected immediate NPC delivery on TV, got {other:?}"),
    }

    app.narrative().stop_dm_session();
}

#[tokio::test]
async fn ask_storyteller_turn_logs_rejection_reason_and_retries_once() {
    let (_dir, app) = build_test_app();

    let invalid_first = json!({
        "narration": "   ",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "location": "Wayfarer's Rest",
        "prompt_for_party": "What do you do?",
        "suggested_actions": [],
        "story_lead_update": null,
        "music_mood": "calm",
        "camera_shot": "medium_ensemble",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let valid_retry = json!({
        "narration": "Embers pop inside the stone hearth as the tavern quiets.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "location": "Wayfarer's Rest",
        "prompt_for_party": "Where do you look first?",
        "suggested_actions": [
            {
                "label": "Inspect the hearth",
                "line": "I crouch by the hearthstones and search for scorched scraps."
            }
        ],
        "story_lead_update": null,
        "music_mood": "mystery",
        "camera_shot": "detail_insert",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": {
            "seat": 1,
            "kind": "skill_check",
            "ability": "intelligence",
            "skill": "investigation",
            "dc_or_ac": 40,
            "label": "Inspect the ashes",
            "target_name": null,
            "weapon_name": null,
            "damage_dice": null
        },
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });

    let calls = Arc::new(AtomicUsize::new(0));
    let script = Arc::new(ScriptedBackend::new(
        vec![
            TextReceipt::from(TextOutcome::Answered(invalid_first.clone())),
            TextReceipt::from(TextOutcome::Answered(valid_retry)),
            TextReceipt::from(TextOutcome::Answered(invalid_first.clone())),
            TextReceipt::from(TextOutcome::Answered(invalid_first)),
        ],
        Arc::clone(&calls),
    ));
    let text = Arc::new(TextRuntime::new(
        BackendChoice::Scripted(script, None),
        Arc::new(|_| {}),
    ));
    app.set_text(text);

    let turn = ask_storyteller_turn(&app, json!({"adventure": {}}), &[1])
        .await
        .expect("corrective retry must succeed on attempt 2");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(turn.roll_request.expect("roll").dc_or_ac, 30);

    let logs: Vec<String> = app
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .map(|entry| entry.text)
        .collect();
    assert!(
        logs.iter().any(|line| {
            line.contains("NARRATIVE turn_answer_rejected reason=") && line.contains("narration")
        }),
        "rejected parse must log exact reason: {logs:?}"
    );

    // Two consecutive rejections fail cleanly without looping past 1 retry.
    let second_failure = ask_storyteller_turn(&app, json!({"adventure": {}}), &[1]).await;
    assert_eq!(second_failure, Err(TurnFailure::Service("answer_refused")));
    assert_eq!(calls.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn suggested_actions_populate_asking_and_persist_in_checkpoint_across_restart() {
    let schema = storyteller_turn_schema();
    let required = schema["required"].as_array().expect("required array");
    assert!(required.iter().any(|field| field == "suggested_actions"));
    assert!(required.iter().any(|field| field == "story_lead_update"));
    assert!(
        STORYTELLER_TURN_INSTRUCTION.contains("NEVER ask players to roll, calculate, or report"),
        "instructions must forbid manual dice-math / Initiative total prompts"
    );
    assert!(
        STORYTELLER_TURN_INSTRUCTION.contains("suggested_actions"),
        "instructions must require contextual suggested_actions"
    );

    let raw_turn = json!({
        "narration": "A mud-splattered wagon sits crookedly beside the iron milestone.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "location": "Market Lane",
        "prompt_for_party": "How do you investigate the abandoned wagon?",
        "suggested_actions": [
            {
                "label": "Check the broken tag",
                "line": "I inspect where the brass license tag was pried off the wagon axle."
            },
            {
                "label": "Follow the mud tracks",
                "line": "I crouch and trace the fresh boot prints leading toward the alley."
            },
            {
                "label": "Report to Guild Clerk",
                "line": "I head back to the Carters' Guild Office with what we found."
            }
        ],
        "story_lead_update": "Abandoned mud-crusted wagon in Market Lane missing its brass tag.",
        "music_mood": "mystery",
        "camera_shot": "detail_insert",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let parsed = parse_turn_response(&raw_turn, &[1]).expect("valid contextual turn");
    let ask = asking_from_turn(&parsed, None);
    assert_eq!(ask.cards.len(), 3);
    assert_eq!(ask.cards[0].label, "Check the broken tag");
    assert_eq!(ask.cards[2].label, "Report to Guild Clerk");

    // Empty suggested_actions falls back cleanly to 3 scene-grounded non-generic cards.
    let mut fallback_turn = parsed.clone();
    fallback_turn.suggested_actions.clear();
    let fallback_ask = asking_from_turn(&fallback_turn, None);
    assert_eq!(fallback_ask.cards.len(), 3);
    assert_eq!(fallback_ask.cards[0].label, "Test the scene");
    assert!(fallback_ask.cards[0].line.contains("Market Lane"));
    for card in &fallback_ask.cards {
        assert!(
            card.label.split_whitespace().count() <= df_playground::limits::MAXIMUM_LABEL_WORDS,
            "fallback label '{}' exceeds {} words",
            card.label,
            df_playground::limits::MAXIMUM_LABEL_WORDS
        );
    }

    // End-to-end persistence into live-state.json and restart restoration.
    let (_dir, app) = build_test_app();
    seat_test_hero(&app, 1, "Aria").await;
    let calls = Arc::new(AtomicUsize::new(0));
    let script = Arc::new(ScriptedBackend::new(
        vec![TextReceipt::from(TextOutcome::Answered(raw_turn))],
        Arc::clone(&calls),
    ));
    app.set_text(Arc::new(TextRuntime::new(
        BackendChoice::Scripted(script, None),
        Arc::new(|_| {}),
    )));

    app.narrative()
        .open_opening_scene(&app, AdventureMode::FreeRoam)
        .await;
    let ask_1 = app.seats().talk().ask_of(1).expect("opening ask").id;
    app.seats()
        .say(
            1,
            Line {
                text: "I examine the mud-crusted wagon.".to_owned(),
                to: None,
                kind: SayKind::Answer,
                thing: None,
                ask: Some(ask_1),
            },
        )
        .expect("submit turn");
    wait_until(Duration::from_secs(5), || {
        app.seats()
            .talk()
            .ask_of(1)
            .is_some_and(|ask| ask.id != ask_1)
    })
    .await;

    let checkpoint = crate::seat::live_state::load_checkpoint(&app).expect("saved checkpoint");
    assert_eq!(checkpoint.active_cards.len(), 3);
    assert_eq!(checkpoint.active_cards[0].label, "Check the broken tag");
    assert_eq!(
        checkpoint.story_leads,
        vec!["Abandoned mud-crusted wagon in Market Lane missing its brass tag.".to_owned()]
    );

    app.narrative().stop_dm_session();
}

#[test]
fn build_room_plate_prompt_leads_with_current_action_and_combat_breaks_static_base() {
    use crate::world::atlas::{PartyStaging, RoomBlueprint, RoomState, RoomZone, ScreenPosition};

    let blueprint = RoomBlueprint {
        architecture: "Low-ceilinged stone tavern hall with timber posts.".to_owned(),
        lighting: "Flickering oil lamps and hearth fire.".to_owned(),
        palette: "Dark oak, iron, warm amber.".to_owned(),
        entry_threshold: "Heavy oak tavern doorway.".to_owned(),
        zones: vec![RoomZone {
            id: "hearth".to_owned(),
            name: "Stone Hearth".to_owned(),
            screen_position: ScreenPosition::Left,
            description: "Crackling fireplace with iron kettle.".to_owned(),
        }],
        discovered_features: Vec::new(),
    };
    let room_state = RoomState {
        party_staging: PartyStaging::Threshold {
            entrance: "Heavy oak tavern doorway.".to_owned(),
        },
        occupants: Vec::new(),
        state_changes: vec!["Overturned oak table splinters across the flagstones".to_owned()],
    };
    let prompt = scene_plate::build_room_plate_prompt(
        "The Wayfarer's Rest",
        &blueprint,
        &room_state,
        "A hooded brigand kicks a bench aside and lunges across the common room with steel drawn.",
        &[],
        false,
        scene_plate::CameraShot::LowAngleHeroic,
    );
    let action_idx = prompt
        .find("Current action: A hooded brigand kicks a bench aside")
        .expect("prompt must contain Current action:");
    let arch_idx = prompt
        .find("Architecture:")
        .expect("prompt must contain Architecture:");
    let zones_idx = prompt
        .find("Layout zones:")
        .expect("prompt must contain Layout zones:");
    assert!(
        action_idx < arch_idx && action_idx < zones_idx,
        "Current action must precede static architecture and zones: {prompt}"
    );

    // Combat start and dramatic wide/heroic danger beats break static continuity base.
    assert!(scene_plate::should_break_continuity_for_action(
        MusicMood::CombatStart,
        scene_plate::CameraShot::MediumEnsemble,
        false,
    ));
    assert!(scene_plate::should_break_continuity_for_action(
        MusicMood::Danger,
        scene_plate::CameraShot::LowAngleHeroic,
        true,
    ));
    assert!(scene_plate::should_break_continuity_for_action(
        MusicMood::Tension,
        scene_plate::CameraShot::EstablishingWide,
        true,
    ));
    assert!(!scene_plate::should_break_continuity_for_action(
        MusicMood::Calm,
        scene_plate::CameraShot::EstablishingWide,
        true,
    ));
    assert!(!scene_plate::should_break_continuity_for_action(
        MusicMood::Danger,
        scene_plate::CameraShot::TwoShot,
        true,
    ));
}

#[tokio::test]
async fn backtrack_cache_bypasses_restore_when_newly_present_npc_missing_from_layout() {
    let (dir, app) = build_test_app();
    seat_test_hero(&app, 1, "Aria").await;

    let media_dir = dir.path().join("assets").join("media");
    let layouts_dir = dir
        .path()
        .join("assets")
        .join(crate::locate::LAYOUT_DIRECTORY);
    std::fs::create_dir_all(&layouts_dir).unwrap();
    let png = valid_3x2_png();
    std::fs::write(media_dir.join("cached-crossroads.png"), &png).unwrap();
    let digest = df_imagery::oneshot_segment::picture_sha256(&png);

    // Cached layout at Lantern Crossroads has ONLY hero-1 (no Guild Clerk!).
    let hero_only_layout = df_scene_layout::SceneLayout::new(
        df_scene_layout::PictureBinding {
            name: "cached-crossroads.png".to_owned(),
            sha256: digest,
            width_px: 15,
            height_px: 10,
        },
        "sam-3.1",
        "person",
        sample_layout("cached-crossroads.png", &[("r00000001", "hero-1", "Aria")])
            .regions()
            .to_vec(),
    );
    crate::locate::write_layout(&layouts_dir, "cached-crossroads.png", &hero_only_layout).unwrap();

    // Pure coverage checks: empty NPCs covered, missing Guild Clerk NOT covered.
    assert!(scene_plate::cached_plate_covers_npcs(&app, "cached-crossroads.png", &[]).await);
    assert!(
        !scene_plate::cached_plate_covers_npcs(
            &app,
            "cached-crossroads.png",
            &["Guild Clerk".to_owned()],
        )
        .await
    );

    // Put the party in Wayfarer's Rest with a clean cached plate at Lantern Crossroads, then
    // backtrack to Lantern Crossroads where Guild Clerk is now standing by the charter board.
    let backend = RecordingImageBackend::new();
    app.set_image_generator(Arc::new(ImageGenerator::new(
        Arc::clone(&backend) as Arc<dyn ImageBackend>
    )));

    let backtrack_turn = json!({
        "narration": "Back at Lantern Crossroads, a Guild Clerk pins a fresh bounty sheet.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [
            {
                "name": "Guild Clerk",
                "look": "brisk guild clerk in ink-stained slate coat holding brass wax seal",
                "voice_gender": "male"
            }
        ],
        "location": "Lantern Crossroads",
        "prompt_for_party": "Do you speak with the Guild Clerk?",
        "suggested_actions": [
            {
                "label": "Talk to Guild Clerk",
                "line": "I step up to the Guild Clerk and ask about the fresh posting."
            }
        ],
        "story_lead_update": null,
        "music_mood": "exploration",
        "camera_shot": "establishing_wide",
        "render_scene_plate": false,
        "scene_visual_prompt": "Morning crossroads with the ink-stained guild clerk at the board.",
        "roll_request": null,
        "spatial_update": {
            "action": "move_to_known",
            "place_id": "lantern_crossroads",
            "edge_id": null
        },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "voluntary",
        "room_blueprint": null,
        "room_state_delta": null
    });

    let calls = Arc::new(AtomicUsize::new(0));
    let script = Arc::new(ScriptedBackend::new(
        vec![TextReceipt::from(TextOutcome::Answered(backtrack_turn))],
        Arc::clone(&calls),
    ));
    app.set_text(Arc::new(TextRuntime::new(
        BackendChoice::Scripted(script, None),
        Arc::new(|_| {}),
    )));

    app.narrative()
        .open_opening_scene(&app, AdventureMode::FreeRoam)
        .await;
    let _ = wait_for_backdrop(&app, "plate-opening-").await;

    // Move atlas party to wayfarers_rest and seed the clean cached plate on lantern_crossroads.
    app.narrative().with_atlas_mut(|atlas| {
        atlas
            .record_plate("lantern_crossroads", "cached-crossroads.png", true, 0)
            .unwrap();
        atlas
            .apply_spatial_update(
                crate::world::atlas::SpatialUpdate::MoveToKnown {
                    place_id: "wayfarers_rest".to_owned(),
                    edge_id: None,
                },
                &[],
                &[],
            )
            .unwrap();
    });

    let ask_1 = app.seats().talk().ask_of(1).expect("opening ask").id;
    app.seats()
        .say(
            1,
            Line {
                text: "I step back out onto Lantern Crossroads.".to_owned(),
                to: None,
                kind: SayKind::Answer,
                thing: None,
                ask: Some(ask_1),
            },
        )
        .expect("submit backtrack");

    let new_plate = wait_for_backdrop(&app, "plate-turn-").await;
    assert!(
        new_plate.starts_with("plate-turn-"),
        "missing Guild Clerk in cached layout must bypass restore and render a new plate"
    );
    let logs: Vec<String> = app
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .map(|entry| entry.text)
        .collect();
    assert!(
        logs.iter().any(|line| {
            line.contains("NARRATIVE backtrack_cache_bypassed")
                && line.contains("reason=missing_npc")
        }),
        "backtrack bypass must log reason=missing_npc: {logs:?}"
    );

    app.narrative().stop_dm_session();
}

#[test]
fn npc_epistemic_facts_include_legitimate_knowledge_and_leads_while_blocking_secrets() {
    use crate::seat::live_state::WitnessedBeat;
    use crate::world::atlas::{
        PartyStaging, RoomBlueprint, RoomOccupant, RoomState, RoomZone, ScreenPosition,
    };

    let schema = storyteller_turn_schema();
    let npc_obj = &schema["properties"]["npc_speech"]["anyOf"][1];
    let npc_required = npc_obj["required"].as_array().expect("npc required");
    assert!(npc_required.iter().any(|field| field == "npc_knows"));
    assert!(NPC_DIALOGUE_INSTRUCTION.contains("npc_legitimate_knowledge"));

    let blueprint = RoomBlueprint {
        architecture: "Compact ledger-lined guild office with oak clerk desk.".to_owned(),
        lighting: "Daylight through mullioned glass and a brass desk lamp.".to_owned(),
        palette: "Slate ink, aged oak, parchment.".to_owned(),
        entry_threshold: "Narrow timber door off Lantern Crossroads.".to_owned(),
        zones: vec![RoomZone {
            id: "clerk_desk".to_owned(),
            name: "Ledger Desk".to_owned(),
            screen_position: ScreenPosition::Center,
            description: "Stacked shipping manifests and wax stamps.".to_owned(),
        }],
        discovered_features: Vec::new(),
    };
    let room_state = RoomState {
        party_staging: PartyStaging::InZone {
            zone_id: "clerk_desk".to_owned(),
            posture: "handing over the guild bounty notice".to_owned(),
        },
        occupants: vec![RoomOccupant {
            name: "Merren Flint".to_owned(),
            look: "sharp-eyed Carters' Guild clerk in ink-stained waistcoat".to_owned(),
            voice_gender: Some("male".to_owned()),
            voice_age: None,
            portrait_media: None,
            zone_id: "clerk_desk".to_owned(),
            activity: "sorting wagon manifests".to_owned(),
        }],
        state_changes: Vec::new(),
    };
    let party = vec![PartyHeroSnapshot {
        seat: 1,
        name: "Rihanna".to_owned(),
        species: "Human".to_owned(),
        class: "Rogue".to_owned(),
        level: 1,
        hp: Some(10),
        max_hp: Some(10),
        armor_class: Some(14),
        backstory: "Carries a stolen cipher hidden in a false boot heel.".to_owned(),
        presentation: Some("woman".to_owned()),
        pronouns: "she/her".to_owned(),
        magic: None,
        ..PartyHeroSnapshot::default()
    }];
    let witnessed_beats = vec![WitnessedBeat {
        place_id: "lantern_crossroads".to_owned(),
        turn: 1,
        speaker: Some("Rihanna".to_owned()),
        text: "I pocket a black-wax secret letter behind the tavern barrel.".to_owned(),
        present_npcs: Vec::new(),
    }];
    let npc = NpcSpeech {
        speaker: "Merren Flint".to_owned(),
        line: "Draft line.".to_owned(),
        voice_gender: VoiceGender::Male,
        voice_age: VoiceAge::Adult,
        delivery: VoiceDelivery::Neutral,
        spoken_performance: None,
        emotion_shift: None,
        npc_knows: vec![
            "Merren Flint is the Carters' Guild Clerk who authored the bounty notice.".to_owned(),
            "Notice text handed to Merren: 12 gp reward to trace the mud-crusted wagon in Market \
             Lane whose brass tag was pried off."
                .to_owned(),
        ],
        addressed_npc: None,
        private_to_acting_hero: false,
    };

    let (facts, _count) = build_npc_epistemic_facts(&NpcEpistemicContext {
        npc: &npc,
        current_place_id: "carters_guild_office",
        place_name: "Carters' Guild Office",
        room_blueprint: Some(&blueprint),
        room_state: Some(&room_state),
        scene_npcs: &[],
        party: &party,
        witnessed_beats: &witnessed_beats,
        current_action_actor: "Rihanna",
        current_action_kind: "answer",
        current_action_text: "I hand Merren the 12-gold notice I pulled from the charter board.",
        current_action_target: Some("Merren Flint"),
    });

    let serialized = serde_json::to_string(&facts).expect("serialize facts");
    assert!(
        facts["npc_legitimate_knowledge"]
            .as_array()
            .expect("npc_legitimate_knowledge array")
            .len()
            == 2
    );
    assert!(
        serialized.contains("12 gp reward to trace the mud-crusted wagon in Market Lane"),
        "handed notice must be visible in npc_legitimate_knowledge: {serialized}"
    );
    assert!(
        !serialized.contains("black-wax secret letter") && !serialized.contains("stolen cipher"),
        "earlier-location pocketed secrets and private backstory must STAY blocked: {serialized}"
    );

    // Persistent story leads deduplicate case-insensitively and cap at 64 (`ALPHA-135`).
    let mut leads = Vec::new();
    for idx in 1..=66 {
        record_story_lead(&mut leads, Some(&format!("Lead number {idx}")));
    }
    record_story_lead(&mut leads, Some("lead number 66"));
    assert_eq!(leads.len(), 64);
    assert_eq!(leads[0], "Lead number 3");
    assert_eq!(leads[63], "Lead number 66");

    // Clue Board sync maps leads into validated ClueNotes and populates the shared TV ClueBoard
    // (`ALPHA-097`).
    let clue_leads = vec![
        "Charter Board Notice: 12 gp reward to trace the brass-tagged wagon in Market Lane"
            .to_owned(),
        "Tollhouse Route Stamp — wheel mark belongs to the north tollhouse ledger".to_owned(),
    ];
    let notes = turn_loop::clue_notes_from_leads(&clue_leads);
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0].name, "Charter Board Notice");
    assert_eq!(
        notes[0].detail,
        "12 gp reward to trace the brass-tagged wagon in Market Lane"
    );
    assert_eq!(notes[1].name, "Tollhouse Route Stamp");
    assert!(
        df_playground::clues::ClueBoard { notes }.check().is_ok(),
        "derived ClueBoard must pass playground range validation"
    );
}

#[test]
fn combat_trigger_schema_parses_closed_enums_and_rejects_invalid_values() {
    let schema = storyteller_turn_schema();
    let required = schema["required"].as_array().expect("required array");
    assert!(required.iter().any(|field| field == "combat_trigger"));
    assert!(STORYTELLER_TURN_INSTRUCTION.contains("combat_trigger"));

    let with_combat = json!({
        "narration": "Bandits kick open the heavy tavern doors with drawn blades!",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "location": "Wayfarer's Rest",
        "prompt_for_party": "Steel rings out — prepare for battle!",
        "suggested_actions": [],
        "story_lead_update": null,
        "music_mood": "combat_start",
        "camera_shot": "low_angle_heroic",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": null,
        "combat_trigger": {
            "preset": "bandit_captain",
            "scene": "barn",
            "title": "Ambush at the Toll House"
        },
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "forced",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let parsed = parse_turn_response(&with_combat, &[1]).expect("valid combat_trigger");
    let trigger = parsed.combat_trigger.expect("combat_trigger present");
    assert_eq!(trigger.preset, turn_loop::BattlePreset::BanditCaptain);
    assert_eq!(trigger.preset.key(), "bandit_captain");
    assert_eq!(trigger.scene, turn_loop::BattleScene::Barn);
    assert_eq!(trigger.scene.level_id(), "58d333ae");
    assert_eq!(turn_loop::BattleScene::Church.level_id(), "34eb266d");
    assert_eq!(trigger.title, "Ambush at the Toll House");

    // Empty title is rejected.
    let mut empty_title = with_combat.clone();
    empty_title["combat_trigger"]["title"] = json!("   ");
    assert!(parse_turn_response(&empty_title, &[1]).is_err());

    // Unknown preset is rejected by closed schema.
    let mut bad_preset = with_combat.clone();
    bad_preset["combat_trigger"]["preset"] = json!("dragon_boss");
    assert!(parse_turn_response(&bad_preset, &[1]).is_err());

    // Unknown scene is rejected by closed schema.
    let mut bad_scene = with_combat;
    bad_scene["combat_trigger"]["scene"] = json!("volcano");
    assert!(parse_turn_response(&bad_scene, &[1]).is_err());
}

#[test]
fn npc_dialogue_schema_and_exchange_target_validation_for_alpha_114() {
    let schema = npc_dialogue_schema();
    assert_eq!(schema["additionalProperties"], json!(false));
    let required = schema["required"].as_array().expect("required array");
    assert!(required.iter().any(|field| field == "line"));
    assert!(required.iter().any(|field| field == "addressed_npc"));
    assert_eq!(
        schema["properties"]["addressed_npc"],
        json!({ "anyOf": [{ "type": "null" }, { "type": "string" }] })
    );

    let turn_schema = storyteller_turn_schema();
    let npc_obj = &turn_schema["properties"]["npc_speech"]["anyOf"][1];
    let npc_required = npc_obj["required"].as_array().expect("npc required");
    assert!(npc_required.iter().any(|field| field == "addressed_npc"));

    // Parses null, whitespace-only (normalized to None), and named present NPC cleanly.
    let null_reply = parse_npc_dialogue_reply(&json!({
        "line": "Evening, traveler. Pull up a stool.",
        "addressed_npc": null
    }))
    .expect("null addressed_npc parses");
    assert_eq!(null_reply.line, "Evening, traveler. Pull up a stool.");
    assert_eq!(null_reply.addressed_npc, None);

    let blank_reply = parse_npc_dialogue_reply(&json!({
        "line": "The road east has been quiet since noon.",
        "addressed_npc": "   "
    }))
    .expect("blank addressed_npc normalizes to None");
    assert_eq!(blank_reply.addressed_npc, None);

    let named_reply = parse_npc_dialogue_reply(&json!({
        "line": "Darren, did you see who dropped that crate by the well?",
        "addressed_npc": "  Darren  "
    }))
    .expect("named addressed_npc parses");
    assert_eq!(named_reply.addressed_npc.as_deref(), Some("Darren"));

    // Epistemic facts expose `other_present_npcs` excluding the speaking NPC.
    let scene_npcs = vec![
        SceneNpc {
            name: "Corin".to_owned(),
            look: "tall lantern-maker in scorched leather apron".to_owned(),
            voice_gender: VoiceGender::Male,
            voice_age: VoiceAge::Adult,
            stage_layer: StageLayer::Foreground,
            damage_state: DamageState::None,
        },
        SceneNpc {
            name: "Darren".to_owned(),
            look: "stocky cooper leaning on a cedar barrel".to_owned(),
            voice_gender: VoiceGender::Male,
            voice_age: VoiceAge::Adult,
            stage_layer: StageLayer::Foreground,
            damage_state: DamageState::None,
        },
    ];
    let party = vec![PartyHeroSnapshot {
        seat: 1,
        name: "Aria".to_owned(),
        species: "Elf".to_owned(),
        class: "Ranger".to_owned(),
        level: 1,
        hp: Some(12),
        max_hp: Some(12),
        armor_class: Some(14),
        backstory: String::new(),
        presentation: Some("woman".to_owned()),
        pronouns: "she/her".to_owned(),
        magic: None,
        ..PartyHeroSnapshot::default()
    }];
    let corin_speech = NpcSpeech {
        speaker: "Corin".to_owned(),
        line: "Draft line.".to_owned(),
        voice_gender: VoiceGender::Male,
        voice_age: VoiceAge::Adult,
        delivery: VoiceDelivery::Neutral,
        spoken_performance: None,
        emotion_shift: None,
        npc_knows: Vec::new(),
        addressed_npc: Some("Darren".to_owned()),
        private_to_acting_hero: false,
    };
    let (facts, _) = build_npc_epistemic_facts(&NpcEpistemicContext {
        npc: &corin_speech,
        current_place_id: "lantern_crossroads",
        place_name: "Lantern Crossroads",
        room_blueprint: None,
        room_state: None,
        scene_npcs: &scene_npcs,
        party: &party,
        witnessed_beats: &[],
        current_action_actor: "Aria",
        current_action_kind: "talk",
        current_action_text: "Corin, who brought that crate?",
        current_action_target: Some("Corin"),
    });
    let others = facts["other_present_npcs"]
        .as_array()
        .expect("other_present_npcs array");
    assert_eq!(others.len(), 1);
    assert_eq!(others[0]["name"], json!("Darren"));

    // Pure `resolve_exchange_target` rules: match present NPC, reject self, reject unknown,
    // reject player hero, and honor beat cap.
    assert_eq!(MAXIMUM_NPC_EXCHANGE_BEATS, 3);
    let matched = resolve_exchange_target(Some("darren"), "Corin", &scene_npcs, &party, 3)
        .expect("case-insensitive present NPC match");
    assert_eq!(matched.name, "Darren");
    assert!(
        resolve_exchange_target(Some("Corin"), "Corin", &scene_npcs, &party, 3).is_none(),
        "self-addressing must be rejected"
    );
    assert!(
        resolve_exchange_target(Some("corin"), "Corin", &scene_npcs, &party, 3).is_none(),
        "case-insensitive self-addressing must be rejected"
    );
    assert!(
        resolve_exchange_target(Some("Ghost"), "Corin", &scene_npcs, &party, 3).is_none(),
        "unknown/absent NPC name must be rejected"
    );
    assert!(
        resolve_exchange_target(Some("Aria"), "Corin", &scene_npcs, &party, 3).is_none(),
        "player hero name must be rejected"
    );
    let mut npcs_with_hero = scene_npcs.clone();
    npcs_with_hero.push(SceneNpc {
        name: "Aria".to_owned(),
        look: "elf ranger".to_owned(),
        voice_gender: VoiceGender::Female,
        voice_age: VoiceAge::Adult,
        stage_layer: StageLayer::Foreground,
        damage_state: DamageState::None,
    });
    assert!(
        resolve_exchange_target(Some("Aria"), "Corin", &npcs_with_hero, &party, 3).is_none(),
        "player hero name must stay rejected even if listed in scene_npcs"
    );
    assert!(
        resolve_exchange_target(Some("Darren"), "Corin", &scene_npcs, &party, 0).is_none(),
        "beat cap exhaustion (beats_remaining == 0) must halt exchange"
    );
}

#[tokio::test]
async fn direct_npc_to_npc_exchange_loops_without_dm_interference_and_caps_at_three_replies() {
    let (_dir, app) = build_test_app();
    seat_test_hero(&app, 1, "Aria").await;

    let port = CountingTtsPort::new(b"ID3-fake-mp3-audio-payload".to_vec());
    let speech = Speech::new(Arc::clone(&app), Arc::clone(&port) as Arc<dyn SpeechPort>);
    app.playground()
        .change_all(vec![ControlsChange::Tts(true)], &[], 0, |_| {})
        .expect("enable tts");
    app.set_speech(speech);

    let calls = Arc::new(AtomicUsize::new(0));
    let script = Arc::new(ScriptedBackend::new(
        vec![
            // Call 1: Quiet Storyteller turn (empty narration -> zero DM TTS), Corin speaks first.
            TextReceipt::from(TextOutcome::Answered(json!({
                "narration": "",
                "speaker": "Corin",
                "speaker_kind": "npc",
                "npc_speech": {
                    "speaker": "Corin",
                    "line": "Draft line replaced by Pass-2.",
                    "voice_gender": "male",
                    "npc_knows": ["Corin saw a hooded carter unload a crate near dawn."],
                    "addressed_npc": "Darren"
                },
                "scene_npcs": [
                    {
                        "name": "Corin",
                        "look": "tall lantern-maker in scorched leather apron",
                        "voice_gender": "male"
                    },
                    {
                        "name": "Darren",
                        "look": "stocky cooper leaning on a cedar barrel",
                        "voice_gender": "male"
                    }
                ],
                "location": "Lantern Crossroads",
                "prompt_for_party": "Do you chime in or let Corin and Darren hash it out?",
                "suggested_actions": [],
                "story_lead_update": null,
                "music_mood": "calm",
                "camera_shot": "two_shot",
                "render_scene_plate": false,
                "scene_visual_prompt": "",
                "roll_request": null,
                "combat_trigger": null,
                "spatial_update": { "action": "stay" },
                "discoveries": [],
                "place_mutations": [],
                "arrival_mode": "none",
                "room_blueprint": null,
                "room_state_delta": null
            }))),
            // Call 2: Primary epistemic reply from Corin addressing Darren.
            TextReceipt::from(TextOutcome::Answered(json!({
                "line": "Darren, wasn't that the same wagon you patched yesterday?",
                "addressed_npc": "Darren"
            }))),
            // Call 3: Exchange beat 1 — Darren answers Corin directly.
            TextReceipt::from(TextOutcome::Answered(json!({
                "line": "Aye, Corin, cedar staves with a bent iron hoop—why do you ask?",
                "addressed_npc": "Corin"
            }))),
            // Call 4: Exchange beat 2 — Corin follows up with Darren.
            TextReceipt::from(TextOutcome::Answered(json!({
                "line": "Because the driver left it cold and ran off toward the canal, Darren!",
                "addressed_npc": "Darren"
            }))),
            // Call 5: Exchange beat 3 — Darren replies and even tries to address Corin again,
            // which MUST stop because MAXIMUM_NPC_EXCHANGE_BEATS == 3.
            TextReceipt::from(TextOutcome::Answered(json!({
                "line": concat!(
                    "Then we'd better check that tarpaulin before the watch ",
                    "comes round, Corin."
                ),
                "addressed_npc": "Corin"
            }))),
        ],
        Arc::clone(&calls),
    ));
    app.set_text(Arc::new(TextRuntime::new(
        BackendChoice::Scripted(script, None),
        Arc::new(|_| {}),
    )));

    app.narrative()
        .open_opening_scene(&app, AdventureMode::FreeRoam)
        .await;

    let ask_1 = app.seats().talk().ask_of(1).expect("opening ask").id;
    app.seats()
        .say(
            1,
            Line {
                text: "Corin, did you recognize that wagon?".to_owned(),
                to: Some("Corin".to_owned()),
                kind: SayKind::Answer,
                thing: None,
                ask: Some(ask_1),
            },
        )
        .expect("submit direct talk");

    wait_until(Duration::from_secs(5), || {
        app.log()
            .after_sequence(0, usize::MAX)
            .iter()
            .any(|entry| entry.text.contains("NARRATIVE turn_done turn=1"))
    })
    .await;

    assert_eq!(
        calls.load(Ordering::SeqCst),
        5,
        "1 Storyteller + 1 primary epistemic + 3 capped exchange beats = 5 text calls"
    );

    // Opening narrator clip + 4 direct NPC clips ONLY (ZERO Storyteller narration TTS on turn 1).
    let voices = port.voices_called();
    assert_eq!(
        voices.len(),
        5,
        "expected 1 opening narrator clip + 4 NPC clips, got {voices:?}"
    );
    assert_eq!(voices[0], "onwK4e9ZLuTAKqWW03F9");
    assert!(
        voices[1..]
            .iter()
            .all(|voice| voice != "onwK4e9ZLuTAKqWW03F9"),
        "NPC-to-NPC exchange must never invoke Storyteller narrator voice: {voices:?}"
    );

    let heard = app.seats().talk().snapshot_heard();
    assert!(heard.iter().any(|line| {
        line.speaker.as_deref() == Some("Corin") && line.text.contains("same wagon you patched")
    }));
    assert!(heard.iter().any(|line| {
        line.speaker.as_deref() == Some("Darren") && line.text.contains("bent iron hoop")
    }));
    assert!(heard.iter().any(|line| {
        line.speaker.as_deref() == Some("Corin") && line.text.contains("toward the canal")
    }));
    assert!(heard.iter().any(|line| {
        line.speaker.as_deref() == Some("Darren") && line.text.contains("check that tarpaulin")
    }));

    let exchange_logs: Vec<String> = app
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .map(|entry| entry.text)
        .filter(|line| line.starts_with("NARRATIVE npc_exchange_beat"))
        .collect();
    assert_eq!(
        exchange_logs.len(),
        3,
        "exchange loop must cap at exactly 3 additional replies: {exchange_logs:?}"
    );
    assert!(exchange_logs[0].contains("beat=1") && exchange_logs[0].contains("to=\"Darren\""));
    assert!(exchange_logs[1].contains("beat=2") && exchange_logs[1].contains("to=\"Corin\""));
    assert!(exchange_logs[2].contains("beat=3") && exchange_logs[2].contains("to=\"Darren\""));

    app.narrative().stop_dm_session();
}

#[tokio::test]
async fn post_roll_reaction_beat_suppresses_recursive_rolls_and_voices_npc_reaction() {
    assert_eq!(POST_ROLL_SETTLE_DELAY, Duration::from_millis(4_500));
    let injected = build_post_roll_action_text(
        "Rihanna rolled Intimidation (Charisma): d20(7) + 5 = 12 vs DC 10 -> Success",
    );
    assert!(injected.contains("Resolved mechanical roll outcome:"));
    assert!(injected.contains("Set roll_request to null"));

    // Pure guard check: `sanitize_post_roll_turn` ALWAYS clears `roll_request`.
    let raw_with_roll = json!({
        "narration": "",
        "speaker": "Elira Venn",
        "speaker_kind": "npc",
        "npc_speech": {
            "speaker": "Elira Venn",
            "line": "Easy! Put the blade down—I'll talk.",
            "voice_gender": "female",
            "npc_knows": ["Elira knows the buyer's name is Halen."],
            "addressed_npc": null
        },
        "scene_npcs": [
            {
                "name": "Elira Venn",
                "look": "wary merchant broker in dark wool cloak",
                "voice_gender": "female"
            }
        ],
        "location": "Wayfarer's Rest",
        "prompt_for_party": "What do you demand from Elira Venn now?",
        "suggested_actions": [
            {
                "label": "Demand the buyer's name",
                "line": "Tell me who paid for the wagon, Elira."
            },
            {
                "label": "Ease back slightly",
                "line": "I lower my hand and listen closely."
            },
            {
                "label": "Check the door",
                "line": "I glance over my shoulder to see if anyone heard."
            }
        ],
        "story_lead_update": null,
        "music_mood": "tension",
        "camera_shot": "tight_dramatic",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": {
            "seat": 1,
            "kind": "skill_check",
            "ability": "charisma",
            "skill": "intimidation",
            "dc_or_ac": 12,
            "label": "Recursive roll that must be suppressed",
            "target_name": "Elira Venn",
            "weapon_name": null,
            "damage_dice": null
        },
        "combat_trigger": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let parsed_with_roll = parse_turn_response(&raw_with_roll, &[1]).expect("valid turn");
    assert!(parsed_with_roll.roll_request.is_some());
    let sanitized = sanitize_post_roll_turn(parsed_with_roll);
    assert!(
        sanitized.roll_request.is_none(),
        "sanitize_post_roll_turn must ALWAYS strip roll_request so rolls never recurse"
    );

    // End-to-end test: Turn 1 requests Intimidation with `npc_speech: null`, then the automatic
    // post-roll pass runs, suppresses the sneaky follow-up `roll_request`, voices Elira Venn's
    // direct 1st-person reaction, and updates the party Ask prompt & cards.
    let (_dir, app) = build_test_app();
    seat_test_hero(&app, 1, "Rihanna").await;

    let port = CountingTtsPort::new(b"ID3-fake-mp3-audio-payload".to_vec());
    let speech = Speech::new(Arc::clone(&app), Arc::clone(&port) as Arc<dyn SpeechPort>);
    app.playground()
        .change_all(vec![ControlsChange::Tts(true)], &[], 0, |_| {})
        .expect("enable tts");
    app.set_speech(speech);

    let calls = Arc::new(AtomicUsize::new(0));
    let script = Arc::new(ScriptedBackend::new(
        vec![
            // Call 1: Pre-roll setup turn with `npc_speech: null` and Intimidation check.
            TextReceipt::from(TextOutcome::Answered(json!({
                "narration": "Rihanna leans over the ledger table, eyes fixed hard on Elira Venn.",
                "speaker": "Storyteller",
                "speaker_kind": "storyteller",
                "npc_speech": null,
                "scene_npcs": [
                    {
                        "name": "Elira Venn",
                        "look": "wary merchant broker in dark wool cloak",
                        "voice_gender": "female"
                    }
                ],
                "location": "Wayfarer's Rest",
                "prompt_for_party": "Pre-roll prompt that should be replaced after roll.",
                "suggested_actions": [],
                "story_lead_update": null,
                "music_mood": "tension",
                "camera_shot": "two_shot",
                "render_scene_plate": false,
                "scene_visual_prompt": "",
                "roll_request": {
                    "seat": 1,
                    "kind": "skill_check",
                    "ability": "charisma",
                    "skill": "intimidation",
                    "dc_or_ac": 10,
                    "label": "Intimidate Elira Venn",
                    "target_name": "Elira Venn",
                    "weapon_name": null,
                    "damage_dice": null
                },
                "combat_trigger": null,
                "spatial_update": { "action": "stay" },
                "discoveries": [],
                "place_mutations": [],
                "arrival_mode": "none",
                "room_blueprint": null,
                "room_state_delta": null
            }))),
            // Call 2: Post-roll reaction beat (even tries to emit another `roll_request`, which
            // MUST be suppressed!).
            TextReceipt::from(TextOutcome::Answered(raw_with_roll)),
            // Call 3: Pass-2 epistemic reply for Elira Venn.
            TextReceipt::from(TextOutcome::Answered(json!({
                "line": concat!(
                    "All right, keep your voice down—Halen paid me ten silver ",
                    "to hold the manifest!"
                ),
                "addressed_npc": null
            }))),
        ],
        Arc::clone(&calls),
    ));
    app.set_text(Arc::new(TextRuntime::new(
        BackendChoice::Scripted(script, None),
        Arc::new(|_| {}),
    )));

    app.narrative()
        .open_opening_scene(&app, AdventureMode::FreeRoam)
        .await;

    let ask_1 = app.seats().talk().ask_of(1).expect("opening ask").id;
    app.seats()
        .say(
            1,
            Line {
                text: "I slam my palm on the ledger and tell Elira to start talking.".to_owned(),
                to: Some("Elira Venn".to_owned()),
                kind: SayKind::Answer,
                thing: None,
                ask: Some(ask_1),
            },
        )
        .expect("submit intimidation turn");

    wait_until(Duration::from_secs(5), || {
        app.seats()
            .talk()
            .ask_of(1)
            .is_some_and(|ask| ask.id != ask_1)
    })
    .await;

    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "primary turn + post-roll beat + epistemic NPC reply = 3 calls (no recursive roll)"
    );

    let ask_2 = app.seats().talk().ask_of(1).expect("post-roll ask").clone();
    assert_eq!(ask_2.prompt, "What do you demand from Elira Venn now?");
    assert_eq!(ask_2.cards[0].label, "Demand the buyer's name");
    assert!(
        ask_2
            .note
            .as_deref()
            .is_some_and(|note| note.contains("Intimidation") && note.contains("DC 10")),
        "post-roll Ask must preserve mechanical roll summary on note: {:?}",
        ask_2.note
    );

    let heard = app.seats().talk().snapshot_heard();
    assert!(
        heard.iter().any(|line| {
            line.speaker.as_deref() == Some("Elira Venn")
                && line.text.contains("Halen paid me ten silver")
        }),
        "Elira Venn's immediate 1st-person post-roll reaction must be in Story: {heard:?}"
    );

    let logs: Vec<String> = app
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .map(|entry| entry.text)
        .collect();
    let roll_count = logs
        .iter()
        .filter(|line| line.starts_with("NARRATIVE roll_resolved"))
        .count();
    assert_eq!(
        roll_count, 1,
        "recursive roll_request on post-roll beat must NEVER execute: {logs:?}"
    );
    assert!(
        logs.iter().any(|line| {
            line.contains("NARRATIVE post_roll_reaction_done turn=1")
                && line.contains("npc_voiced=true")
        }),
        "post-roll reaction must emit structured audit log with npc_voiced=true: {logs:?}"
    );
    assert!(
        logs.iter().any(|line| {
            line.contains("NARRATIVE turn_done turn=1") && line.contains("npc_voiced=true")
        }),
        "ALPHA-170: turn_done must report npc_voiced=true when post-roll NPC reacted: {logs:?}"
    );

    // Opening narrator + Turn 1 setup narrator + Elira Venn distinct voice = 3 TTS calls.
    let voices = port.voices_called();
    assert_eq!(voices.len(), 3, "expected 3 TTS calls, got {voices:?}");
    assert_ne!(
        voices[2], "onwK4e9ZLuTAKqWW03F9",
        "Elira Venn must react in her own distinct non-narrator voice"
    );

    app.narrative().stop_dm_session();
}

#[test]
fn scene_plate_prompts_and_storyteller_instruction_enforce_gaze_and_focal_point_for_alpha_122() {
    use crate::world::atlas::{
        PartyStaging, RoomBlueprint, RoomOccupant, RoomState, RoomZone, ScreenPosition,
    };

    assert!(
        STORYTELLER_TURN_INSTRUCTION.contains("concrete visual focal point")
            && STORYTELLER_TURN_INSTRUCTION.contains("eye-lines converge naturally")
            && STORYTELLER_TURN_INSTRUCTION.contains("staring blankly off-camera"),
        "STORYTELLER_TURN_INSTRUCTION must require concrete focal point and character eye-lines"
    );

    let heroes = vec![
        scene_plate::SeatedHeroVisual {
            seat: Some(1),
            persona_id: "hero-1".to_owned(),
            display_name: "Kaelen".to_owned(),
            species: "Human".to_owned(),
            class: "Rogue".to_owned(),
            description: "lean human scout in weathered charcoal wool cloak".to_owned(),
            reference_picture: None,
            visual_condition: None,
        },
        scene_plate::SeatedHeroVisual {
            seat: Some(2),
            persona_id: "hero-2".to_owned(),
            display_name: "Bram".to_owned(),
            species: "Dwarf".to_owned(),
            class: "Cleric".to_owned(),
            description: "stocky bearded dwarf in dull mail hauberk".to_owned(),
            reference_picture: None,
            visual_condition: None,
        },
    ];

    let opening = scene_plate::build_opening_plate_prompt(
        "Lantern Crossroads",
        "Mist clings to wet flagstones around an iron lantern post.",
        &heroes,
    );
    let turn_fresh = scene_plate::build_turn_plate_prompt(
        "The Wayfarer's Rest",
        "An innkeeper holds up a wax-sealed ledger across the oak bar.",
        &heroes,
        false,
        scene_plate::CameraShot::TwoShot,
    );
    let turn_edit = scene_plate::build_turn_plate_prompt(
        "The Wayfarer's Rest",
        "The innkeeper taps a red wax seal on the oak counter as the heroes lean closer.",
        &heroes,
        true,
        scene_plate::CameraShot::DetailInsert,
    );

    let blueprint = RoomBlueprint {
        architecture: "Timber-framed common room with low oak beams and flagstone floor."
            .to_owned(),
        lighting: "Amber hearth fire and tallow candles.".to_owned(),
        palette: "Smoked oak, warm brass, charcoal slate.".to_owned(),
        entry_threshold: "Heavy plank doorway facing the square.".to_owned(),
        zones: vec![
            RoomZone {
                id: "oak_bar".to_owned(),
                name: "Oak Counter".to_owned(),
                screen_position: ScreenPosition::Right,
                description: "Long polished bar stacked with pewter tankards.".to_owned(),
            },
            RoomZone {
                id: "hearth".to_owned(),
                name: "Stone Hearth".to_owned(),
                screen_position: ScreenPosition::Left,
                description: "Wide stone fireplace with iron kettle.".to_owned(),
            },
        ],
        discovered_features: Vec::new(),
    };

    let state_threshold_with_occupant = RoomState {
        party_staging: PartyStaging::Threshold {
            entrance: "Heavy plank doorway facing the square.".to_owned(),
        },
        occupants: vec![RoomOccupant {
            name: "Nella Voss".to_owned(),
            look: "warm tavern keeper in a linen apron".to_owned(),
            voice_gender: Some("female".to_owned()),
            voice_age: None,
            portrait_media: None,
            zone_id: "oak_bar".to_owned(),
            activity: "lifting a ledger from beneath the counter".to_owned(),
        }],
        state_changes: Vec::new(),
    };
    let room_threshold_occupied = scene_plate::build_room_plate_prompt(
        "The Wayfarer's Rest",
        &blueprint,
        &state_threshold_with_occupant,
        "The tavern keeper holds up the stained ledger from behind the counter.",
        &heroes,
        false,
        scene_plate::CameraShot::EstablishingWide,
    );
    assert!(
        room_threshold_occupied
            .contains("gaze locked on the active occupants at Oak Counter (right)"),
        "threshold room prompt with occupants must lock gaze onto occupant zone: \
         {room_threshold_occupied}"
    );
    assert!(
        room_threshold_occupied.contains("coherent mutual eye-lines focused on the active"),
        "occupied room prompt must reinforce mutual eye-lines: {room_threshold_occupied}"
    );
    assert!(
        !room_threshold_occupied.contains("Nella Voss"),
        "NPC proper names must stay out of room plate prompt"
    );

    let state_threshold_empty = RoomState {
        party_staging: PartyStaging::Threshold {
            entrance: "Heavy plank doorway facing the square.".to_owned(),
        },
        occupants: Vec::new(),
        state_changes: Vec::new(),
    };
    let room_threshold_empty = scene_plate::build_room_plate_prompt(
        "The Wayfarer's Rest",
        &blueprint,
        &state_threshold_empty,
        "A wax-sealed note pinned with a dagger trembles on the oak post.",
        &heroes,
        false,
        scene_plate::CameraShot::EstablishingWide,
    );
    assert!(
        room_threshold_empty.contains("gaze focused on the room's central focal point"),
        "empty threshold room prompt must direct gaze toward central focal point: \
         {room_threshold_empty}"
    );

    let state_in_zone = RoomState {
        party_staging: PartyStaging::InZone {
            zone_id: "hearth".to_owned(),
            posture: "leaning across the timber bench".to_owned(),
        },
        occupants: state_threshold_with_occupant.occupants.clone(),
        state_changes: Vec::new(),
    };
    let room_in_zone = scene_plate::build_room_plate_prompt(
        "The Wayfarer's Rest",
        &blueprint,
        &state_in_zone,
        "The heroes question the tavern keeper over the missing toll ledger.",
        &heroes,
        true,
        scene_plate::CameraShot::TwoShot,
    );
    assert!(
        room_in_zone.contains("oriented toward the active occupants at Oak Counter (right)"),
        "in-zone room prompt with occupants must orient heroes toward occupants: {room_in_zone}"
    );

    for (label, prompt) in [
        ("opening", &opening),
        ("turn_fresh", &turn_fresh),
        ("turn_edit", &turn_edit),
        ("room_threshold_occupied", &room_threshold_occupied),
        ("room_threshold_empty", &room_threshold_empty),
        ("room_in_zone", &room_in_zone),
    ] {
        assert!(
            prompt.contains(scene_plate::HOUSE_EYE_LINE_DIRECTION),
            "{label} prompt must include HOUSE_EYE_LINE_DIRECTION: {prompt}"
        );
        assert!(
            prompt.contains(scene_plate::HOUSE_POSTURE_DIRECTION),
            "{label} prompt must include HOUSE_POSTURE_DIRECTION: {prompt}"
        );
        assert!(
            prompt.chars().count() <= scene_plate::MAXIMUM_SCENE_PROMPT_CHARS,
            "{label} prompt exceeded MAXIMUM_SCENE_PROMPT_CHARS: {}",
            prompt.chars().count()
        );
        assert!(
            !prompt.contains("Kaelen") && !prompt.contains("Bram"),
            "{label} prompt must omit hero proper names: {prompt}"
        );
        assert!(
            prompt.contains("real 35mm film")
                && prompt.ends_with("Strictly PG-13 with no explicit content."),
            "{label} prompt must preserve photorealism closing: {prompt}"
        );
    }

    // Overly verbose RoomBlueprint must still preserve heroes, gaze/eye-line directive, and
    // photorealism closing intact within MAXIMUM_SCENE_PROMPT_CHARS.
    let verbose_zones = (1..=6)
        .map(|idx| RoomZone {
            id: format!("zone_{idx}"),
            name: format!("Verbose Hallway Zone {idx}"),
            screen_position: ScreenPosition::Midground,
            description: format!(
                "Long architectural gallery section {idx} lined with timber arches, iron \
                 sconces, weathered stone benches, and stacked merchant crates stretching down \
                 the nave. {}",
                "Detailed stone masonry and carved oak lintels. ".repeat(10)
            ),
        })
        .collect();
    let verbose_blueprint = RoomBlueprint {
        architecture: "Vast vaulted stone and timber hall with recessed alcoves. ".repeat(25),
        lighting: "Layered practical candlelight and smoky hearth embers. ".repeat(15),
        palette: "Charcoal flagstone, smoked oak beams, tarnished brass fittings. ".repeat(15),
        entry_threshold: "Tall arched timber double doors bound in iron straps. ".repeat(10),
        zones: verbose_zones,
        discovered_features: Vec::new(),
    };
    let verbose_prompt = scene_plate::build_room_plate_prompt(
        "The Grand Exchange Hall",
        &verbose_blueprint,
        &state_threshold_with_occupant,
        &"The clerk unrolls a torn guild ledger across the counter while shadows shift. ".repeat(8),
        &heroes,
        false,
        scene_plate::CameraShot::MediumEnsemble,
    );
    assert!(
        verbose_prompt.chars().count() <= scene_plate::MAXIMUM_SCENE_PROMPT_CHARS,
        "verbose blueprint prompt must stay within cap: {}",
        verbose_prompt.chars().count()
    );
    assert!(
        verbose_prompt.contains("lean human scout in weathered charcoal wool cloak")
            && verbose_prompt.contains("stocky bearded dwarf in dull mail hauberk"),
        "verbose blueprint prompt must preserve all seated heroes: {verbose_prompt}"
    );
    assert!(
        verbose_prompt.contains(scene_plate::HOUSE_EYE_LINE_DIRECTION),
        "verbose blueprint prompt must preserve HOUSE_EYE_LINE_DIRECTION: {verbose_prompt}"
    );
    assert!(
        verbose_prompt.contains("real 35mm film")
            && verbose_prompt.ends_with("Strictly PG-13 with no explicit content."),
        "verbose blueprint prompt must preserve HOUSE_PHOTOREALISM_CLOSING: {verbose_prompt}"
    );
}

#[test]
fn room_plate_preserves_staging_and_occupants_with_verbose_blueprint_and_heroes_for_alpha_123() {
    use crate::world::atlas::{
        PartyStaging, RoomBlueprint, RoomOccupant, RoomState, RoomZone, ScreenPosition,
    };

    let detail_spec = scene_plate::CameraShot::DetailInsert.lens_spec();
    assert!(
        detail_spec.contains("without inventing a table or seating standing characters"),
        "DetailInsert lens_spec must forbid inventing tables or seating standing heroes: \
         {detail_spec}"
    );
    let two_shot_spec = scene_plate::CameraShot::TwoShot.lens_spec();
    assert!(
        two_shot_spec.contains("without inventing a table or seating standing characters"),
        "TwoShot lens_spec must forbid inventing tables or seating standing heroes: {two_shot_spec}"
    );
    assert!(
        STORYTELLER_TURN_INSTRUCTION.contains("Standing-by-default party staging")
            && STORYTELLER_TURN_INSTRUCTION.contains("NEVER describe or stage player characters")
            && STORYTELLER_TURN_INSTRUCTION.contains("Default hero posture is standing on foot"),
        "STORYTELLER_TURN_INSTRUCTION must enforce standing-by-default party staging"
    );

    let verbose_zones = (1..=6)
        .map(|idx| RoomZone {
            id: if idx == 1 {
                "bread_counter".to_owned()
            } else {
                format!("bakery_zone_{idx}")
            },
            name: if idx == 1 {
                "Bread Counter".to_owned()
            } else {
                format!("Bakery Shelf Alcove {idx}")
            },
            screen_position: if idx == 1 {
                ScreenPosition::Center
            } else {
                ScreenPosition::Midground
            },
            description: format!(
                "Flour-dusted timber bakery section {idx} packed with wicker bread baskets, \
                 iron cooling racks, brass scales, and stacked grain sacks. {}",
                "Warm stone brick and worn oak shelving. ".repeat(12)
            ),
        })
        .collect();
    let blueprint = RoomBlueprint {
        architecture: "Low-beamed timber bakery with brick hearth ovens and blue-shuttered \
                       mullioned windows. "
            .repeat(20),
        lighting: "Warm hearth glow mixed with morning light through blue shutters. ".repeat(15),
        palette: "Dusty flour white, warm brick, faded blue painted wood, dark oak. ".repeat(15),
        entry_threshold: "Open wooden doorway beneath a blue lintel, facing the bread counter. "
            .repeat(10),
        zones: verbose_zones,
        discovered_features: Vec::new(),
    };
    let room_state = RoomState {
        party_staging: PartyStaging::Threshold {
            entrance: "Open wooden doorway beneath a blue lintel, facing the bread counter"
                .to_owned(),
        },
        occupants: vec![
            RoomOccupant {
                name: "Baker".to_owned(),
                look: "stout flour-dusted baker in rolled linen sleeves".to_owned(),
                voice_gender: Some("male".to_owned()),
                voice_age: None,
                portrait_media: None,
                zone_id: "bread_counter".to_owned(),
                activity: "sliding hot loaves onto a wooden peel".to_owned(),
            },
            RoomOccupant {
                name: "Finn Venn".to_owned(),
                look: "wiry errand runner in a patched wool vest".to_owned(),
                voice_gender: Some("male".to_owned()),
                voice_age: None,
                portrait_media: None,
                zone_id: "bread_counter".to_owned(),
                activity: "leaning beside the bread counter listening closely".to_owned(),
            },
            RoomOccupant {
                name: "Brown-haired Boy".to_owned(),
                look: "quick-eyed apprentice boy holding a linen bread sack".to_owned(),
                voice_gender: Some("male".to_owned()),
                voice_age: None,
                portrait_media: None,
                zone_id: "bread_counter".to_owned(),
                activity: "tucking warm rolls into a basket".to_owned(),
            },
        ],
        state_changes: vec!["Fresh loaves steaming across the timber counter".to_owned()],
    };

    // Three verbose 800-char Look Studio hero descriptions — must be capped inline so they never
    // starve Party staging or Room occupants out of the 3,400-char prompt budget.
    let overflow_sentinel = "VERBOSE_TAIL_SENTINEL_MUST_BE_CAPPED";
    let make_verbose_hero = |id: &str, name: &str, lead: &str| {
        let padding =
            "Weathered travel gear, scuffed leather straps, fine woolen weave. ".repeat(12);
        let description = format!("{lead} {padding} {overflow_sentinel}");
        assert!(
            description.chars().count() > 800,
            "test fixture hero description must exceed 800 chars"
        );
        scene_plate::SeatedHeroVisual {
            seat: None,
            persona_id: id.to_owned(),
            display_name: name.to_owned(),
            species: "Human".to_owned(),
            class: "Ranger".to_owned(),
            description,
            reference_picture: None,
            visual_condition: None,
        }
    };
    let heroes = vec![
        make_verbose_hero(
            "hero-1",
            "Kaelen",
            "lean human scout in weathered charcoal cloak",
        ),
        make_verbose_hero(
            "hero-2",
            "Bram",
            "stocky bearded dwarf in dull mail hauberk",
        ),
        make_verbose_hero(
            "hero-3",
            "Lyra",
            "tall elf herbalist in moss-dyed wool tunic",
        ),
    ];

    let prompt = scene_plate::build_room_plate_prompt(
        "Blue Shutter Bakery",
        &blueprint,
        &room_state,
        "The baker pauses with his wooden peel while Finn speaks across the bread counter.",
        &heroes,
        false,
        scene_plate::CameraShot::DetailInsert,
    );

    assert!(
        prompt.chars().count() <= scene_plate::MAXIMUM_SCENE_PROMPT_CHARS,
        "prompt must stay within MAXIMUM_SCENE_PROMPT_CHARS: {}",
        prompt.chars().count()
    );
    assert!(
        prompt.contains(
            "standing on foot together at the entrance threshold (Open wooden doorway beneath a \
             blue lintel, facing the bread counter), never seated at a table"
        ),
        "standing threshold posture must survive verbose blueprint and heroes: {prompt}"
    );
    assert!(
        prompt.contains("man, stout flour-dusted baker in rolled linen sleeves")
            && prompt.contains("man, wiry errand runner in a patched wool vest")
            && prompt.contains("man, quick-eyed apprentice boy holding a linen bread sack"),
        "all 3 Room occupants must survive verbose blueprint and heroes: {prompt}"
    );
    assert!(
        prompt.contains("People in the scene:")
            && prompt.contains("lean human scout in weathered charcoal cloak")
            && prompt.contains("stocky bearded dwarf in dull mail hauberk")
            && prompt.contains("tall elf herbalist in moss-dyed wool tunic"),
        "all 3 heroes must survive in People in the scene: {prompt}"
    );
    assert!(
        !prompt.contains(overflow_sentinel),
        "inline hero descriptions must be capped at MAXIMUM_HERO_INLINE_CHARS ({}): {prompt}",
        scene_plate::MAXIMUM_HERO_INLINE_CHARS
    );
    assert!(
        prompt.contains(scene_plate::HOUSE_EYE_LINE_DIRECTION),
        "gaze/eye-line directive must survive: {prompt}"
    );
    assert!(
        prompt.contains(scene_plate::HOUSE_POSTURE_DIRECTION),
        "standing/non-seated posture directive must survive: {prompt}"
    );
    assert!(
        prompt.contains("real 35mm film")
            && prompt.ends_with("Strictly PG-13 with no explicit content."),
        "HOUSE_PHOTOREALISM_CLOSING must survive: {prompt}"
    );

    let action_idx = prompt
        .find("Current action:")
        .expect("Current action present");
    let staging_idx = prompt
        .find("Party staging:")
        .expect("Party staging present");
    let occupants_idx = prompt
        .find("Room occupants:")
        .expect("Room occupants present");
    let arch_idx = prompt.find("Architecture:").expect("Architecture present");
    assert!(
        action_idx < staging_idx && staging_idx < occupants_idx && occupants_idx < arch_idx,
        "Priority order must be Current action -> Party staging -> Room occupants -> Architecture: \
         {prompt}"
    );

    // Empty posture on PartyStaging::InZone must also default explicitly to standing on foot.
    let empty_posture_state = RoomState {
        party_staging: PartyStaging::InZone {
            zone_id: "bread_counter".to_owned(),
            posture: "   ".to_owned(),
        },
        occupants: room_state.occupants.clone(),
        state_changes: Vec::new(),
    };
    let in_zone_empty_prompt = scene_plate::build_room_plate_prompt(
        "Blue Shutter Bakery",
        &blueprint,
        &empty_posture_state,
        "The heroes question the baker across the counter.",
        &heroes,
        true,
        scene_plate::CameraShot::TwoShot,
    );
    assert!(
        in_zone_empty_prompt.contains(
            "Party staging: standing on foot at Bread Counter (center), never seated at a table"
        ),
        "empty InZone posture must default explicitly to standing on foot: {in_zone_empty_prompt}"
    );
    assert!(
        in_zone_empty_prompt.contains(scene_plate::HOUSE_POSTURE_DIRECTION),
        "empty InZone prompt must preserve HOUSE_POSTURE_DIRECTION: {in_zone_empty_prompt}"
    );
}

#[tokio::test]
async fn alpha_127_plate_swap_and_speaker_switch_clear_orphaned_hero3_bubble() {
    let (dir, app) = build_test_app();
    let media_dir = dir.path().join("assets").join("media");
    std::fs::write(
        media_dir.join("plate-opening-tavern-1.png"),
        valid_3x2_png(),
    )
    .unwrap();
    let backend = RecordingImageBackend::new();
    app.set_image_generator(Arc::new(ImageGenerator::new(
        Arc::clone(&backend) as Arc<dyn ImageBackend>
    )));

    let slot = scene_plate::PlateSlot::new();
    let layout_with_seat3 = sample_layout(
        "tv-lobby-hall.png",
        &[
            ("r00000001", "hero-1", "Kaelen"),
            ("r00000002", "sela_rook", "Sela Rook"),
            ("r00000003", "hero-3", "Rihanna"),
        ],
    );
    slot.seed_restored(
        "Wayfarer's Rest".to_owned(),
        "tv-lobby-hall.png".to_owned(),
        Some(layout_with_seat3.clone()),
    );
    crate::playground::apply_scene_change(
        &app,
        SceneChange::Image {
            slot: ImageSlot::TvBackdrop,
            media: "tv-lobby-hall.png".to_owned(),
            caption: None,
            rotation_degrees: 0,
            slide: None,
            layout: Some(layout_with_seat3),
            plate: PlateKind::Room,
        },
    )
    .await
    .expect("seed backdrop");

    // 1. Seat 3 speaks: bubble carries human display name "Rihanna", never raw "hero-3".
    let anchored = present_player_speech(
        &app,
        &slot,
        3,
        "Rihanna",
        "Watch the cellar stair behind the counter.",
        None,
    )
    .await;
    assert_eq!(anchored.as_deref(), Some("hero-3"));
    let Edit::Set(roleplay) = app.playground().snapshot().scene.roleplay else {
        panic!("expected roleplay bubble for Rihanna");
    };
    assert_eq!(roleplay.bubbles.len(), 1);
    assert_eq!(roleplay.bubbles[0].speaker, "Rihanna");
    assert_eq!(
        roleplay.bubbles[0].anchor.as_ref().unwrap().region,
        "hero-3"
    );

    // 2. Swapping to a newly rendered plate (`layout: None`) must clear the stale anchored bubble
    //    so it is never promoted into an off-screen Speaker Card.
    scene_plate::spawn_scene_plate_render(
        Arc::clone(&app),
        Arc::clone(&slot),
        scene_plate::PlateRenderSpec {
            kind: "turn",
            title_indicator: scene_plate::UPDATING_SCENE_TITLE,
            place_id: "wayfarers_rest".to_owned(),
            turn_number: 2,
            location: "Wayfarer's Rest".to_owned(),
            prompt: "Wide shot of the tavern counter in warm lantern light.".to_owned(),
            heroes: Vec::new(),
            scene_npcs: Vec::new(),
            continuity_base: None,
        },
    );
    let rendered = wait_for_backdrop(&app, "plate-turn-").await;
    assert!(rendered.starts_with("plate-turn-"));
    if let Edit::Set(card) = app.playground().snapshot().scene.roleplay {
        assert!(
            card.bubbles.iter().all(|b| b.anchor.is_none()),
            "plate swap must clear stale anchored bubbles: {:?}",
            card.bubbles
        );
    }

    // 3. Switching speakers when the current layout omits "hero-3" must STILL quiet "hero-3".
    let layout_missing_seat3 = sample_layout(
        &rendered,
        &[
            ("r00000001", "hero-1", "Kaelen"),
            ("r00000002", "sela_rook", "Sela Rook"),
        ],
    );
    slot.seed_restored(
        "Wayfarer's Rest".to_owned(),
        rendered.clone(),
        Some(layout_missing_seat3.clone()),
    );
    // Re-inject a stale anchored "hero-3" bubble onto the roleplay overlay.
    crate::playground::apply_scene_change(
        &app,
        SceneChange::Screen {
            edit: df_playground::lobby::change::ScreenEdit::Cue {
                cue: df_scene_layout::CharacterCue {
                    character: "hero-3".to_owned(),
                    display_name: Some("Rihanna".to_owned()),
                    kind: df_scene_layout::CueKind::Speaking {
                        line: "Stale seat 3 line.".to_owned(),
                    },
                },
            },
        },
    )
    .await
    .expect("inject stale hero-3 bubble");

    // NPC speaks on the new layout (which does NOT contain "hero-3").
    let npc = NpcSpeech {
        speaker: "Sela Rook".to_owned(),
        line: "Nobody goes below without my key.".to_owned(),
        voice_gender: VoiceGender::Female,
        voice_age: VoiceAge::Adult,
        delivery: VoiceDelivery::Neutral,
        spoken_performance: None,
        emotion_shift: None,
        npc_knows: Vec::new(),
        addressed_npc: None,
        private_to_acting_hero: false,
    };
    let npc_match = slot.find_speaker_region(&npc.speaker);
    assert!(npc_match.is_some());
    present_npc_speech(&app, &npc, None, None, npc_match).await;

    let Edit::Set(after_npc) = app.playground().snapshot().scene.roleplay else {
        panic!("expected roleplay card after NPC speech");
    };
    assert_eq!(after_npc.bubbles.len(), 1, "{:?}", after_npc.bubbles);
    assert_eq!(after_npc.bubbles[0].speaker, "Sela Rook");
    assert_eq!(
        after_npc.bubbles[0].anchor.as_ref().unwrap().region,
        "sela_rook"
    );

    // Re-inject stale "hero-3" bubble and verify `restore_cached_plate` clears it too.
    crate::playground::apply_scene_change(
        &app,
        SceneChange::Screen {
            edit: df_playground::lobby::change::ScreenEdit::Cue {
                cue: df_scene_layout::CharacterCue {
                    character: "hero-3".to_owned(),
                    display_name: Some("Rihanna".to_owned()),
                    kind: df_scene_layout::CueKind::Speaking {
                        line: "Another stale line.".to_owned(),
                    },
                },
            },
        },
    )
    .await
    .expect("inject stale hero-3 bubble before restore");
    let restored = scene_plate::restore_cached_plate(
        &app,
        &slot,
        "tavern",
        "Tavern",
        "plate-opening-tavern-1.png",
    )
    .await;
    assert!(restored);
    if let Edit::Set(after_restore) = app.playground().snapshot().scene.roleplay {
        assert!(
            after_restore.bubbles.iter().all(|b| b.anchor.is_none()),
            "restore_cached_plate must clear stale anchored bubbles: {:?}",
            after_restore.bubbles
        );
    }
}

#[tokio::test]
async fn alpha_127_three_seated_heroes_plus_continuity_base_attach_all_three_hero_refs() {
    let (dir, app) = build_test_app();
    let media_dir = dir.path().join("assets").join("media");
    for name in ["base-plate.png", "ref-1.png", "ref-2.png", "ref-3.png"] {
        std::fs::write(media_dir.join(name), valid_3x2_png()).unwrap();
    }
    let backend = RecordingImageBackend::new();
    app.set_image_generator(Arc::new(ImageGenerator::new(
        Arc::clone(&backend) as Arc<dyn ImageBackend>
    )));
    let slot = scene_plate::PlateSlot::new();

    let heroes = vec![
        scene_plate::SeatedHeroVisual {
            seat: Some(1),
            persona_id: "hero-1".to_owned(),
            display_name: "Kaelen".to_owned(),
            species: "Human".to_owned(),
            class: "Ranger".to_owned(),
            description: "lean scout in dark wool cloak".to_owned(),
            reference_picture: Some("ref-1.png".to_owned()),
            visual_condition: None,
        },
        scene_plate::SeatedHeroVisual {
            seat: Some(2),
            persona_id: "hero-2".to_owned(),
            display_name: "Bram".to_owned(),
            species: "Dwarf".to_owned(),
            class: "Fighter".to_owned(),
            description: "bearded dwarf in mail hauberk".to_owned(),
            reference_picture: Some("ref-2.png".to_owned()),
            visual_condition: None,
        },
        scene_plate::SeatedHeroVisual {
            seat: Some(3),
            persona_id: "hero-3".to_owned(),
            display_name: "Rihanna".to_owned(),
            species: "Human".to_owned(),
            class: "Rogue".to_owned(),
            description: "human rogue in weathered leather coat".to_owned(),
            reference_picture: Some("ref-3.png".to_owned()),
            visual_condition: None,
        },
    ];

    scene_plate::spawn_scene_plate_render(
        Arc::clone(&app),
        Arc::clone(&slot),
        scene_plate::PlateRenderSpec {
            kind: "turn",
            title_indicator: scene_plate::UPDATING_SCENE_TITLE,
            place_id: "market_lane".to_owned(),
            turn_number: 3,
            location: "Market Lane".to_owned(),
            prompt: "Three heroes standing along the cobblestone lane.".to_owned(),
            heroes,
            scene_npcs: Vec::new(),
            continuity_base: Some("base-plate.png".to_owned()),
        },
    );

    let rendered = wait_for_backdrop(&app, "plate-turn-").await;
    assert!(rendered.starts_with("plate-turn-"));
    let calls = backend.calls();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].has_base, "continuity base plate must be attached");
    assert_eq!(
        calls[0].reference_count, 3,
        "all 3 seated hero ref sheets (including ref-3.png) must attach alongside continuity base"
    );
    let logs: Vec<String> = app
        .log()
        .newest(50)
        .into_iter()
        .map(|entry| entry.text)
        .collect();
    assert!(
        logs.iter().any(|line| {
            line.starts_with("NARRATIVE scene_plate_request ")
                && line.contains("base=base-plate.png")
                && line.contains("count=3 left_out=0")
        }),
        "expected count=3 left_out=0 in logs: {logs:?}"
    );
}

#[tokio::test]
async fn alpha_133_female_hero_emits_she_her_in_turn_and_npc_epistemic_facts() {
    use std::collections::BTreeMap;

    use df_playground::look::wire::{ControlValue, LookDraft};

    // Closed presentation-to-pronouns mapping never defaults to he/him.
    let draft_with = |choice: &str| LookDraft {
        values: BTreeMap::from([(
            "presentation".to_owned(),
            ControlValue::Choice(choice.to_owned()),
        )]),
        details: Vec::new(),
    };
    assert_eq!(
        hero_presentation_and_pronouns(Some(&draft_with("Woman"))),
        (Some("woman"), "she/her")
    );
    assert_eq!(
        hero_presentation_and_pronouns(Some(&draft_with("man"))),
        (Some("man"), "he/him")
    );
    assert_eq!(
        hero_presentation_and_pronouns(Some(&draft_with("androgynous"))),
        (Some("androgynous"), "they/them")
    );
    assert_eq!(hero_presentation_and_pronouns(None), (None, "they/them"));
    assert_eq!(
        hero_presentation_and_pronouns(Some(&draft_with("custom"))),
        (None, "they/them")
    );

    assert!(
        STORYTELLER_TURN_INSTRUCTION.contains("pronouns / presentation")
            && STORYTELLER_TURN_INSTRUCTION.contains("never misgender any character"),
        "Storyteller prompt must require strict hero/NPC pronoun adherence"
    );
    assert!(
        NPC_DIALOGUE_INSTRUCTION.contains("pronouns / presentation")
            && NPC_DIALOGUE_INSTRUCTION.contains("never misgender any character"),
        "NPC dialogue prompt must require strict hero/NPC pronoun adherence"
    );

    // Seat a female hero with Look Studio presentation="woman" and collect party snapshot.
    let (_dir, app) = build_test_app();
    let phone = hex_digits(&[0x33; 32]);
    let key = KeyHash::of(&phone);
    {
        let mut open = app.seats().open().await.expect("open books");
        open.books().seat(&key, 1, Holder::Guest, "Ada", 1);
        let hero = open
            .books()
            .add_hero(1, "Lyra Vance", "elf", "wizard")
            .expect("add hero");
        open.books()
            .lock_hero(hero.id, None, Some(draft_with("woman")))
            .expect("lock hero look");
        open.books()
            .choose_hero(&key, hero.id)
            .expect("choose hero");
        let persona = format!("hero-{}", hero.id);
        open.books()
            .bind_persona(1, Some(&persona))
            .expect("bind persona");
        open.save(Book::Seats).await.expect("save seats");
        open.save(Book::Heroes).await.expect("save heroes");
    }

    let party = collect_party_snapshot(&app).await;
    assert_eq!(party.len(), 1);
    assert_eq!(party[0].presentation.as_deref(), Some("woman"));
    assert_eq!(party[0].pronouns, "she/her");

    // 1. Verify `build_turn_facts` emits presentation="woman" and pronouns="she/her" on party[].
    let loop_state = DmLoopState {
        adventure_title: "Lantern Crossroads".to_owned(),
        adventure_mode: AdventureMode::FreeRoam,
        current_location: "Wayfarer's Rest".to_owned(),
        total_scenes: 1,
        scene_index: 1,
        turn_number: 1,
        turns_since_last_plate: 0,
        recent_rolls: Vec::new(),
        scene_npcs: Vec::new(),
        witnessed_beats: Vec::new(),
        story_leads: Vec::new(),
        last_camera_shot: None,
        last_music_mood: MusicMood::Exploration,
        last_npc_speaker: None,
        last_activity_at: std::time::Instant::now(),
        last_clock_refresh_at: None,
        active_tv_speech_until: None,
        hero_visual_conditions: std::collections::BTreeMap::new(),
        npc_visual_conditions: std::collections::BTreeMap::new(),
        npc_voice_aliases: std::collections::BTreeMap::new(),
        active_timed_spells: Vec::new(),
    };
    let constraints = SessionZeroConstraints::default();
    let action = IncomingAction {
        seat: 1,
        kind: "talk",
        text: "Good evening, innkeeper.".to_owned(),
        target: Some("Bram".to_owned()),
        travel_place_id: None,
    };
    let turn_facts = build_turn_facts(
        &loop_state,
        TurnFactsContext {
            constraints: &constraints,
            party: &party,
            transcript: &[],
            action: &action,
            actor_name: "Lyra Vance",
            atlas_context: "",
            current_room: serde_json::Value::Null,
        },
    );
    assert_eq!(turn_facts["party"][0]["name"], json!("Lyra Vance"));
    assert_eq!(turn_facts["party"][0]["presentation"], json!("woman"));
    assert_eq!(turn_facts["party"][0]["pronouns"], json!("she/her"));

    // 2. Verify `build_npc_epistemic_facts` emits pronouns="she/her" on both `visible_party` and
    //    `present_heroes` so NPCs never misgender a hero.
    let npc = NpcSpeech {
        speaker: "Bram".to_owned(),
        line: "Evening, traveler.".to_owned(),
        voice_gender: VoiceGender::Male,
        voice_age: VoiceAge::Adult,
        delivery: VoiceDelivery::Neutral,
        spoken_performance: None,
        emotion_shift: None,
        npc_knows: Vec::new(),
        addressed_npc: None,
        private_to_acting_hero: false,
    };
    let (npc_facts, _) = build_npc_epistemic_facts(&NpcEpistemicContext {
        npc: &npc,
        current_place_id: "wayfarers_rest",
        place_name: "Wayfarer's Rest",
        room_blueprint: None,
        room_state: None,
        scene_npcs: &[],
        party: &party,
        witnessed_beats: &[],
        current_action_actor: "Lyra Vance",
        current_action_kind: "talk",
        current_action_text: "Good evening, innkeeper.",
        current_action_target: Some("Bram"),
    });
    assert_eq!(
        npc_facts["visible_party"][0]["presentation"],
        json!("woman")
    );
    assert_eq!(npc_facts["visible_party"][0]["pronouns"], json!("she/her"));
    assert_eq!(npc_facts["present_heroes"][0]["name"], json!("Lyra Vance"));
    assert_eq!(npc_facts["present_heroes"][0]["pronouns"], json!("she/her"));
}

#[tokio::test]
async fn alpha_124_voice_age_child_parses_and_routes_to_speak_as_with_profile() {
    use std::collections::BTreeMap;

    use df_providers::SupplierVoice;

    // 1. Verify schema exposes closed `voice_age` enum on npc_speech, scene_npcs, and occupants.
    let schema = storyteller_turn_schema();
    let expected_ages = json!(["child", "adult", "elder"]);
    assert_eq!(
        schema["properties"]["npc_speech"]["anyOf"][1]["properties"]["voice_age"]["enum"],
        expected_ages
    );
    assert_eq!(
        schema["properties"]["scene_npcs"]["items"]["properties"]["voice_age"]["enum"],
        expected_ages
    );
    let occupant_props =
        &schema["properties"]["room_state_delta"]["anyOf"][1]["properties"]["occupant_updates"];
    assert_eq!(
        occupant_props["items"]["anyOf"][0]["properties"]["voice_age"]["anyOf"][1]["enum"],
        expected_ages
    );

    // 2. Verify `parse_turn_response` parses `voice_age: "child"` cleanly into `VoiceAge::Child`.
    let child_turn_json = json!({
        "narration": "",
        "speaker": "Pip",
        "speaker_kind": "npc",
        "npc_speech": {
            "speaker": "Pip",
            "line": "Mister, the bell tower lantern just went dark!",
            "voice_gender": "male",
            "voice_age": "child",
            "npc_knows": ["Pip saw the tower lantern snuff out from the alley."],
            "addressed_npc": null
        },
        "scene_npcs": [
            {
                "name": "Pip",
                "look": "freckled street urchin boy clutching a leather satchel",
                "voice_gender": "male",
                "voice_age": "child"
            }
        ],
        "location": "Lantern Crossroads",
        "prompt_for_party": "Pip tugs at your sleeve. How do you answer?",
        "suggested_actions": [
            {
                "label": "Ask what he saw",
                "line": "Pip, did anyone climb up toward the belfry?"
            }
        ],
        "story_lead_update": null,
        "music_mood": "mystery",
        "camera_shot": "two_shot",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": null,
        "combat_trigger": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let parsed = parse_turn_response(&child_turn_json, &[1]).expect("parses child voice_age turn");
    assert_eq!(parsed.scene_npcs[0].voice_age, VoiceAge::Child);
    assert_eq!(
        parsed.npc_speech.as_ref().unwrap().voice_age,
        VoiceAge::Child
    );

    // 3. End-to-end DM turn routes `VoiceAge::Child` into `Speech::speak_as_with_profile`, picking
    //    the catalog's child male voice rather than an adult male voice.
    struct CatalogTtsPort {
        voices_called: Mutex<Vec<String>>,
        catalog: Vec<SupplierVoice>,
    }

    impl SpeechPort for CatalogTtsPort {
        fn status(&self) -> PortStatus {
            PortStatus {
                configured: true,
                missing: None,
                tts_model: TTS_MODEL,
                stt_model: STT_MODEL,
            }
        }

        fn synthesize(
            &self,
            call: SynthesisCall,
        ) -> PortFuture<'_, Result<Synthesis, SpeechError>> {
            self.voices_called
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(call.voice);
            Box::pin(async move {
                Ok(Synthesis {
                    audio: vec![0xff, 0xfb, 0x90, 0x00, 0x11, 0x22],
                    format: ClipFormat::Mp3,
                })
            })
        }

        fn transcribe(
            &self,
            _call: TranscriptionCall,
        ) -> PortFuture<'_, Result<Transcription, SpeechError>> {
            Box::pin(async move {
                Ok(Transcription {
                    text: "ok".to_owned(),
                    language: "eng".to_owned(),
                    words: 1,
                })
            })
        }

        fn voices(&self) -> PortFuture<'_, Result<VoiceListing, SpeechError>> {
            let list = self.catalog.clone();
            Box::pin(async move { Ok(VoiceListing::Listed(list)) })
        }
    }

    let child_voice_id = "child_boy_voice_id_1234";
    let adult_voice_id = "adult_man_voice_id_5678";
    let catalog = vec![
        SupplierVoice::new(
            child_voice_id,
            "Pip Child Voice",
            BTreeMap::from([
                ("gender".to_owned(), "male".to_owned()),
                ("age".to_owned(), "child".to_owned()),
            ]),
            None,
        )
        .unwrap(),
        SupplierVoice::new(
            adult_voice_id,
            "Adult Guard Voice",
            BTreeMap::from([
                ("gender".to_owned(), "male".to_owned()),
                ("age".to_owned(), "middle_aged".to_owned()),
            ]),
            None,
        )
        .unwrap(),
    ];

    let (_dir, app) = build_test_app();
    seat_test_hero(&app, 1, "Aria").await;
    let port = Arc::new(CatalogTtsPort {
        voices_called: Mutex::new(Vec::new()),
        catalog,
    });
    let speech = Speech::new(Arc::clone(&app), Arc::clone(&port) as Arc<dyn SpeechPort>);
    let _ = app
        .playground()
        .change_all(vec![ControlsChange::Tts(true)], &[], 0, |_| {});
    app.set_speech(speech);

    let script = Arc::new(ScriptedBackend::new(
        vec![
            TextReceipt::from(TextOutcome::Answered(child_turn_json)),
            TextReceipt::from(TextOutcome::Answered(json!({
                "line": "The belfry lantern went dark just a second ago!",
                "addressed_npc": null
            }))),
        ],
        Arc::new(AtomicUsize::new(0)),
    ));
    let runtime = Arc::new(TextRuntime::new(
        BackendChoice::Scripted(script, None),
        Arc::new(|_| {}),
    ));
    app.set_text(runtime);

    let handle = super::turn_loop::spawn_dm_loop(
        Arc::clone(&app),
        super::turn_loop::DmSessionSeed {
            adventure_title: "Lantern Crossroads".to_owned(),
            adventure_mode: AdventureMode::FreeRoam,
            current_location: "Lantern Crossroads".to_owned(),
            total_scenes: 1,
            scene_index: 1,
            turn_number: 0,
            turns_since_last_plate: 0,
            recent_rolls: Vec::new(),
            scene_npcs: Vec::new(),
            witnessed_beats: Vec::new(),
            story_leads: Vec::new(),
            last_camera_shot: None,
            hero_visual_conditions: std::collections::BTreeMap::new(),
            npc_voice_aliases: std::collections::BTreeMap::new(),
        },
    );

    app.seats()
        .say(
            1,
            Line {
                kind: SayKind::Talk,
                text: "Hey Pip, what happened?".to_owned(),
                to: Some("Pip".to_owned()),
                thing: None,
                ask: None,
            },
        )
        .expect("submit talk line");

    let mut spoke_child = false;
    for _ in 0..80 {
        let called = port
            .voices_called
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if called.iter().any(|voice| voice == child_voice_id) {
            spoke_child = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    handle.stop();

    assert!(
        spoke_child,
        "child NPC Pip must be voiced via speak_as_with_profile(VoiceAge::Child); called={:?}",
        port.voices_called
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    );
    let logs: Vec<String> = app
        .log()
        .newest(80)
        .into_iter()
        .map(|entry| entry.text)
        .collect();
    assert!(
        logs.iter().any(
            |line| line.contains("SPEECH npc_voice_assigned character=pip")
                && line.contains("age=child")
        ),
        "expected SPEECH npc_voice_assigned with age=child in logs: {logs:?}"
    );
}

#[tokio::test]
async fn alpha_113_new_npc_generates_metered_portrait_once_caches_in_atlas_and_surfaces_on_talk() {
    use axum::extract::State;
    use axum::http::{HeaderMap, HeaderValue, StatusCode};
    use df_playground::pages::wire::SeatPages;
    use df_playground::path::SEAT_KEY_HEADER;

    use crate::world::atlas::{FREE_ROAM_START_ID, OccupantDelta, RoomStateDelta, WorldAtlas};

    let (_dir, app) = build_test_app();
    let phone = hex_digits(&[0x44; 32]);
    let key = KeyHash::of(&phone);
    {
        let mut open = app.seats().open().await.expect("open books");
        open.books().seat(&key, 1, Holder::Guest, "Player 1", 1);
        let hero = open
            .books()
            .add_hero(1, "Aria", "elf", "ranger")
            .expect("add hero");
        open.books().choose_hero(&key, hero.id).expect("choose");
        let persona = format!("hero-{}", hero.id);
        open.books().bind_persona(1, Some(&persona)).expect("bind");
        open.save(Book::Seats).await.expect("save seats");
        open.save(Book::Heroes).await.expect("save heroes");
    }

    let mut atlas = WorldAtlas::seed_free_roam();
    atlas
        .apply_room_state_delta(
            FREE_ROAM_START_ID,
            &RoomStateDelta {
                party_staging: None,
                occupant_updates: vec![OccupantDelta::Upsert {
                    name: "Bram Thorn".to_owned(),
                    look: "weathered lantern-keeper in an oilskin coat".to_owned(),
                    voice_gender: Some("male".to_owned()),
                    voice_age: Some("adult".to_owned()),
                    zone_id: "central_cobbles".to_owned(),
                    activity: "trimming a wick".to_owned(),
                }],
                state_changes_added: Vec::new(),
                plate_dirty: false,
            },
        )
        .expect("add Bram Thorn to Lantern Crossroads");
    app.narrative().set_atlas(atlas);

    let backend = RecordingImageBackend::new();
    app.set_image_generator(Arc::new(ImageGenerator::new(
        Arc::clone(&backend) as Arc<dyn ImageBackend>
    )));
    let slot = scene_plate::PlateSlot::new();

    let npcs = vec![SceneNpc {
        name: "Bram Thorn".to_owned(),
        look: "weathered lantern-keeper in an oilskin coat".to_owned(),
        voice_gender: VoiceGender::Male,
        voice_age: VoiceAge::Adult,
        stage_layer: StageLayer::Foreground,
        damage_state: DamageState::None,
    }];

    // First spawn generates once; second immediate call for the same NPC is deduplicated (0).
    let first_spawned =
        scene_plate::spawn_missing_npc_portraits(Arc::clone(&app), Arc::clone(&slot), &npcs);
    let duplicate_spawned =
        scene_plate::spawn_missing_npc_portraits(Arc::clone(&app), Arc::clone(&slot), &npcs);
    assert_eq!(first_spawned, 1);
    assert_eq!(
        duplicate_spawned, 0,
        "duplicate portrait job must be skipped"
    );

    let mut stored_portrait = None;
    for _ in 0..80 {
        if let Some(media) = app
            .narrative()
            .atlas_snapshot()
            .and_then(|world| world.npc_portrait("Bram Thorn").map(str::to_owned))
        {
            stored_portrait = Some(media);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let media = stored_portrait.expect("NPC portrait must be cached in WorldAtlas");
    assert!(
        media.starts_with("npc-portrait-") && media.contains("bram-thorn"),
        "unexpected portrait filename: {media}"
    );
    assert_eq!(
        backend.calls().len(),
        1,
        "NPC portrait must be generated exactly once"
    );
    let prompt = &backend.prompts()[0];
    assert!(
        prompt.contains("man, weathered lantern-keeper in an oilskin coat")
            && prompt.contains("35mm")
            && !prompt.contains("Bram Thorn"),
        "portrait prompt must match house style without leaking proper name: {prompt}"
    );

    // Calling again after caching must still spawn 0 jobs (even on a brand-new PlateSlot).
    let fresh_slot = scene_plate::PlateSlot::new();
    assert_eq!(
        scene_plate::spawn_missing_npc_portraits(Arc::clone(&app), Arc::clone(&fresh_slot), &npcs),
        0,
        "cached WorldAtlas portrait must suppress regeneration across restarts/slots"
    );

    // Verify per-turn cap (`MAXIMUM_NPC_PORTRAITS_PER_TURN == 2`) when 3 new NPCs appear at once.
    let burst_npcs = vec![
        SceneNpc {
            name: "Npc One".to_owned(),
            look: "cloak".to_owned(),
            voice_gender: VoiceGender::Female,
            voice_age: VoiceAge::Adult,
            stage_layer: StageLayer::Foreground,
            damage_state: DamageState::None,
        },
        SceneNpc {
            name: "Npc Two".to_owned(),
            look: "vest".to_owned(),
            voice_gender: VoiceGender::Male,
            voice_age: VoiceAge::Elder,
            stage_layer: StageLayer::Foreground,
            damage_state: DamageState::None,
        },
        SceneNpc {
            name: "Npc Three".to_owned(),
            look: "cap".to_owned(),
            voice_gender: VoiceGender::Neutral,
            voice_age: VoiceAge::Child,
            stage_layer: StageLayer::Foreground,
            damage_state: DamageState::None,
        },
    ];
    let burst_spawned =
        scene_plate::spawn_missing_npc_portraits(Arc::clone(&app), Arc::clone(&slot), &burst_npcs);
    assert_eq!(burst_spawned, scene_plate::MAXIMUM_NPC_PORTRAITS_PER_TURN);
    slot.stop();

    // Verify `seat_pages` surfaces the cached NPC portrait in "Who is here" and `media_links`
    // extracts it for `?ml=` HMAC signing instead of returning `None`.
    let mut headers = HeaderMap::new();
    headers.insert(SEAT_KEY_HEADER, HeaderValue::from_str(&phone).unwrap());
    let response = crate::seat_pages::pages(State(Arc::clone(&app)), headers).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    let json: serde_json::Value = serde_json::from_slice(&body).expect("json");
    let pages: SeatPages = serde_json::from_value(json["value"].clone()).expect("seat pages");
    let bram = pages
        .people
        .iter()
        .find(|person| person.name == "Bram Thorn")
        .expect("Bram Thorn in Talk 'Who is here'");
    assert_eq!(
        bram.portrait.as_deref(),
        Some(media.as_str()),
        "Talk 'Who is here' must surface cached NPC portrait instead of None"
    );
    let signed = crate::media_links::extract_media_names(&body);
    assert!(
        signed.iter().any(|name| name == &media),
        "cached NPC portrait must be extracted by media_links for ?ml= signing: {signed:?}"
    );
}

#[tokio::test]
async fn alpha_137_same_room_turn_keeps_in_flight_render_while_room_change_supersedes() {
    let (_dir, app) = build_test_app();
    seat_test_hero(&app, 1, "Aria").await;
    app.narrative()
        .set_atlas(crate::world::atlas::WorldAtlas::seed_free_roam());

    let backend = RecordingImageBackend::with_delay(Duration::from_millis(350));
    app.set_image_generator(Arc::new(ImageGenerator::new(
        Arc::clone(&backend) as Arc<dyn ImageBackend>
    )));

    // Turn 1 moves to Blue Shutter Stall (spawning a 350ms render while active_location is still
    // the previous room). Turn 2 stays in Blue Shutter Stall immediately while Turn 1's render is
    // still in flight — must NOT supersede it! Turn 3 moves back to Wayfarer's Rest while a fresh
    // render is running — `location_changed == true` MUST supersede it!
    let turn_1_move = json!({
        "narration": "You step into the Blue Shutter Stall smelling of warm sourdough.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "location": "Blue Shutter Stall",
        "prompt_for_party": "What do you inspect at the stall?",
        "suggested_actions": [],
        "story_lead_update": null,
        "music_mood": "calm",
        "camera_shot": "establishing_wide",
        "render_scene_plate": true,
        "scene_visual_prompt": "Blue-shuttered wooden bakery stall with steam rising from loaves.",
        "roll_request": null,
        "combat_trigger": null,
        "spatial_update": {
            "action": "discover_and_move",
            "id": "blue_shutter_stall",
            "name": "Blue Shutter Stall",
            "kind": "market",
            "scale": "room",
            "parent_id": null,
            "edge_label": "Blue-shuttered doorway",
            "edge_kind": "door",
            "compass": "e",
            "summary": "A bustling timber stall with blue shutters."
        },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "voluntary",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let turn_2_same_room = json!({
        "narration": "You glance along the counter jars while flour settles in the air.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "location": "Blue Shutter Stall",
        "prompt_for_party": "What next?",
        "suggested_actions": [],
        "story_lead_update": null,
        "music_mood": "calm",
        "camera_shot": "two_shot",
        "render_scene_plate": true,
        "scene_visual_prompt": "Closer look at the wooden bread counter.",
        "roll_request": null,
        "combat_trigger": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let turn_3_move_away = json!({
        "narration": "You step back out into the cobbled square of Lantern Crossroads.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "location": "Lantern Crossroads",
        "prompt_for_party": "Where do you head from the crossroads?",
        "suggested_actions": [],
        "story_lead_update": null,
        "music_mood": "calm",
        "camera_shot": "establishing_wide",
        "render_scene_plate": true,
        "scene_visual_prompt": "Lantern-lit cobbled square at dusk.",
        "roll_request": null,
        "combat_trigger": null,
        "spatial_update": {
            "action": "move_to_known",
            "place_id": "lantern_crossroads",
            "edge_id": null
        },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "voluntary",
        "room_blueprint": null,
        "room_state_delta": null
    });

    let script = Arc::new(ScriptedBackend::new(
        vec![
            TextReceipt::from(TextOutcome::Answered(turn_1_move)),
            TextReceipt::from(TextOutcome::Answered(turn_2_same_room)),
            TextReceipt::from(TextOutcome::Answered(turn_3_move_away)),
        ],
        Arc::new(AtomicUsize::new(0)),
    ));
    app.set_text(Arc::new(TextRuntime::new(
        BackendChoice::Scripted(script, None),
        Arc::new(|_| {}),
    )));

    let handle = super::turn_loop::spawn_dm_loop(
        Arc::clone(&app),
        super::turn_loop::DmSessionSeed {
            adventure_title: "Lantern Crossroads".to_owned(),
            adventure_mode: AdventureMode::FreeRoam,
            current_location: "Lantern Crossroads".to_owned(),
            total_scenes: 1,
            scene_index: 1,
            turn_number: 0,
            turns_since_last_plate: 0,
            recent_rolls: Vec::new(),
            scene_npcs: Vec::new(),
            witnessed_beats: Vec::new(),
            story_leads: Vec::new(),
            last_camera_shot: None,
            hero_visual_conditions: std::collections::BTreeMap::new(),
            npc_voice_aliases: std::collections::BTreeMap::new(),
        },
    );
    let slot = handle.plate_slot();
    // Seed active plate as the previous room ("The Wayfarer's Rest") so `plate_location_mismatch`
    // is true during Turn 2 while Blue Shutter Stall's render is in flight.
    slot.seed_restored(
        "The Wayfarer's Rest".to_owned(),
        "plate-opening-wayfarers-1.png".to_owned(),
        None,
    );

    // Submit Turn 1: move to Blue Shutter Stall.
    app.seats()
        .say(
            1,
            Line {
                kind: SayKind::Talk,
                text: "I step into the Blue Shutter Stall.".to_owned(),
                to: None,
                thing: None,
                ask: None,
            },
        )
        .expect("submit turn 1");

    wait_until(Duration::from_secs(3), || {
        slot.is_rendering_location("Blue Shutter Stall") && app.seats().talk().ask_of(1).is_some()
    })
    .await;
    assert!(slot.is_rendering_location("blue shutter stall"));
    assert!(!slot.is_rendering_location("The Wayfarer's Rest"));

    // Submit Turn 2 immediately while Blue Shutter Stall render is STILL in flight.
    let ask_1 = app.seats().talk().ask_of(1).expect("turn 1 ask").id;
    app.seats()
        .say(
            1,
            Line {
                kind: SayKind::Answer,
                text: "I inspect the counter jars.".to_owned(),
                to: None,
                thing: None,
                ask: Some(ask_1),
            },
        )
        .expect("submit turn 2");
    wait_until(Duration::from_secs(3), || {
        app.seats()
            .talk()
            .ask_of(1)
            .is_some_and(|ask| ask.id != ask_1)
    })
    .await;

    // Wait for Blue Shutter Stall's render #1 to finish and verify it was NOT superseded/discarded.
    let delivered = wait_for_backdrop(&app, "plate-turn-blue_shutter_stall-").await;
    assert!(
        delivered.contains("blue_shutter_stall"),
        "Blue Shutter Stall plate must complete without starvation: {delivered}"
    );
    assert_eq!(
        backend.calls().len(),
        1,
        "same-room Turn 2 must NOT start a second render while Turn 1's render is in flight"
    );
    assert!(!slot.is_rendering_location("Blue Shutter Stall"));

    // Now start a slow same-room render on Blue Shutter Stall, then immediately move to a
    // DIFFERENT room on Turn 3 — `location_changed == true` MUST supersede it!
    scene_plate::spawn_scene_plate_render(
        Arc::clone(&app),
        Arc::clone(&slot),
        scene_plate::PlateRenderSpec {
            kind: "turn",
            title_indicator: scene_plate::UPDATING_SCENE_TITLE,
            place_id: "blue_shutter_stall".to_owned(),
            turn_number: 2,
            location: "Blue Shutter Stall".to_owned(),
            prompt: "In-flight same-room render to be superseded by room change.".to_owned(),
            heroes: Vec::new(),
            scene_npcs: Vec::new(),
            continuity_base: None,
        },
    );
    assert!(slot.is_rendering_location("Blue Shutter Stall"));

    let ask_2 = app.seats().talk().ask_of(1).expect("turn 2 ask").id;
    app.seats()
        .say(
            1,
            Line {
                kind: SayKind::Answer,
                text: "I walk back out to Lantern Crossroads.".to_owned(),
                to: None,
                thing: None,
                ask: Some(ask_2),
            },
        )
        .expect("submit turn 3");

    let moved_plate = wait_for_backdrop(&app, "plate-turn-lantern_crossroads-").await;
    assert!(
        moved_plate.contains("lantern_crossroads"),
        "moving to a different room must supersede in-flight render: {moved_plate}"
    );
    handle.stop();

    let logs: Vec<String> = app
        .log()
        .newest(80)
        .into_iter()
        .map(|entry| entry.text)
        .collect();
    assert!(
        logs.iter().any(|line| {
            line.contains("NARRATIVE plate_render_in_flight_kept")
                && line.contains("Blue Shutter Stall")
        }),
        "expected NARRATIVE plate_render_in_flight_kept in logs: {logs:?}"
    );
}

#[test]
fn alpha_139_npc_delivery_schema_and_parsing() {
    let dialogue_schema = npc_dialogue_schema();
    let dialogue_required = dialogue_schema["required"]
        .as_array()
        .expect("required array");
    assert!(dialogue_required.iter().any(|field| field == "delivery"));
    let dialogue_enum = dialogue_schema["properties"]["delivery"]["enum"]
        .as_array()
        .expect("delivery enum");
    assert!(dialogue_enum.iter().any(|val| val == "whisper"));
    assert!(dialogue_enum.iter().any(|val| val == "frightened"));

    let turn_schema = storyteller_turn_schema();
    let npc_obj = &turn_schema["properties"]["npc_speech"]["anyOf"][1];
    let npc_required = npc_obj["required"].as_array().expect("npc required");
    assert!(npc_required.iter().any(|field| field == "delivery"));

    let whisper_reply = parse_npc_dialogue_reply(&json!({
        "line": "Keep your voice down — the watch is listening.",
        "delivery": "whisper",
        "addressed_npc": null
    }))
    .expect("whisper reply parses");
    assert_eq!(whisper_reply.delivery, VoiceDelivery::Whisper);
    assert_eq!(
        whisper_reply.line,
        "Keep your voice down — the watch is listening."
    );
}

#[tokio::test(start_paused = true)]
async fn alpha_136_fifo_speech_queue_waits_for_clip_duration_caps_at_12s_and_aborts_on_cancel() {
    assert_eq!(
        turn_loop::voice_clip_duration_ms(None),
        turn_loop::MINIMUM_PLAYER_BUBBLE_DWELL_MS
    );
    assert_eq!(turn_loop::voice_clip_duration_ms(Some(0)), 2_400);
    assert_eq!(turn_loop::voice_clip_duration_ms(Some(36_000)), 9_000);
    assert_eq!(
        turn_loop::voice_clip_duration_ms(Some(100_000)),
        turn_loop::MAXIMUM_SPEECH_QUEUE_WAIT_MS
    );

    // Waiting on a 9s active voice clip holds the FIFO queue until the full 9s elapses.
    let (_cancel_tx, mut cancel_rx) = tokio::sync::watch::channel(false);
    let started = tokio::time::Instant::now();
    let until = started + Duration::from_millis(turn_loop::voice_clip_duration_ms(Some(36_000)));
    assert!(turn_loop::wait_for_active_tv_speech(Some(until), &mut cancel_rx).await);
    assert_eq!(started.elapsed(), Duration::from_secs(9));

    // Any deadline beyond 12s is strictly capped at MAXIMUM_SPEECH_QUEUE_WAIT_MS (12s).
    let cap_start = tokio::time::Instant::now();
    let far_until = cap_start + Duration::from_secs(30);
    assert!(turn_loop::wait_for_active_tv_speech(Some(far_until), &mut cancel_rx).await);
    assert_eq!(cap_start.elapsed(), Duration::from_secs(12));

    // Session cancellation aborts an active FIFO speech wait immediately without waiting 9s.
    let (abort_tx, mut abort_rx) = tokio::sync::watch::channel(false);
    let abort_start = tokio::time::Instant::now();
    let abort_until = abort_start + Duration::from_secs(9);
    let cancel_task = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let _ = abort_tx.send(true);
    });
    assert!(!turn_loop::wait_for_active_tv_speech(Some(abort_until), &mut abort_rx).await);
    cancel_task.await.expect("cancel task");
    assert!(abort_start.elapsed() < Duration::from_secs(1));
}

#[tokio::test]
async fn alpha_144_and_145_npc_rename_reconciles_state_atlas_voice_alias_and_sam3_region() {
    use crate::world::atlas::{
        PartyStaging, RoomBlueprint, RoomOccupant, RoomState, RoomZone, ScreenPosition, WorldAtlas,
    };

    let schema = storyteller_turn_schema();
    let npc_item = &schema["properties"]["scene_npcs"]["items"];
    let npc_required = npc_item["required"]
        .as_array()
        .expect("scene_npcs required");
    assert!(npc_required.iter().any(|field| field == "replaces_name"));
    assert!(STORYTELLER_TURN_INSTRUCTION.contains("replaces_name"));

    let turn_json = json!({
        "narration": "The shaking courier wipes grime from her brow and gives her real name.",
        "speaker": "Nell Bracken",
        "speaker_kind": "npc",
        "npc_speech": {
            "speaker": "Nell Bracken",
            "line": "Call me Nell Bracken. I hid under that stall when the grate blew.",
            "voice_gender": "female",
            "voice_age": "adult",
            "delivery": "urgent",
            "npc_knows": ["She escaped the floodgate drain"],
            "addressed_npc": null
        },
        "scene_npcs": [
            {
                "name": "Nell Bracken",
                "look": "wiry courier woman in a drenched wool shawl",
                "voice_gender": "female",
                "voice_age": "adult",
                "replaces_name": "Woman Beneath the Stall",
                "visual_condition": "drenched in sewer muck and shivering"
            }
        ],
        "visual_condition_updates": [],
        "location": "Market Lane",
        "prompt_for_party": "What do you ask Nell Bracken?",
        "suggested_actions": [],
        "story_lead_update": null,
        "music_mood": "mystery",
        "camera_shot": "two_shot",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": null,
        "combat_trigger": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let parsed = parse_turn_response(&turn_json, &[1]).expect("rename turn parses");
    assert_eq!(
        parsed.scene_npcs[0].replaces_name.as_deref(),
        Some("Woman Beneath the Stall")
    );

    let (_dir, app) = build_test_app();
    let mut atlas = WorldAtlas::seed_free_roam();
    atlas
        .install_room_blueprint(
            "market_lane",
            RoomBlueprint {
                architecture: "Canopied stone merchant alley.".to_owned(),
                lighting: "Dusk copper lamps.".to_owned(),
                palette: "Slate and wet timber.".to_owned(),
                entry_threshold: "North arch.".to_owned(),
                zones: vec![RoomZone {
                    id: "blue_stall".to_owned(),
                    name: "Blue Shutter Stall".to_owned(),
                    screen_position: ScreenPosition::Left,
                    description: "Canvas stall over a sewer grate.".to_owned(),
                }],
                discovered_features: Vec::new(),
            },
            RoomState {
                party_staging: PartyStaging::Threshold {
                    entrance: "North arch.".to_owned(),
                },
                occupants: vec![RoomOccupant {
                    name: "Woman Beneath the Stall".to_owned(),
                    look: "shaking woman under the stall".to_owned(),
                    voice_gender: Some("female".to_owned()),
                    voice_age: Some("adult".to_owned()),
                    portrait_media: None,
                    zone_id: "blue_stall".to_owned(),
                    activity: "crouching by the grate".to_owned(),
                }],
                state_changes: Vec::new(),
            },
        )
        .expect("install blueprint");
    atlas.set_npc_portrait(
        "Woman Beneath the Stall",
        "npc-portrait-demo-woman-beneath-the-stall.png".to_owned(),
    );
    app.narrative().set_atlas(atlas);

    // Seed an active SAM3 layout that only knows the old placeholder box `woman_beneath_the_stall`.
    let slot = scene_plate::PlateSlot::new();
    let layout = sample_layout(
        "plate-turn-market_lane-1700000000-1.png",
        &[(
            "r00000001",
            "woman_beneath_the_stall",
            "Woman Beneath the Stall",
        )],
    );
    slot.seed_restored(
        "Market Lane".to_owned(),
        "plate-turn-market_lane-1700000000-1.png".to_owned(),
        Some(layout),
    );
    assert!(
        slot.find_speaker_region("Nell Bracken").is_none(),
        "before rename reconciliation, Nell Bracken misses the old SAM3 region"
    );

    let mut state = DmLoopState {
        adventure_title: "Free Roam".to_owned(),
        adventure_mode: AdventureMode::FreeRoam,
        current_location: "Market Lane".to_owned(),
        total_scenes: 1,
        scene_index: 1,
        turn_number: 5,
        turns_since_last_plate: 0,
        recent_rolls: Vec::new(),
        scene_npcs: vec![SceneNpc {
            name: "Woman Beneath the Stall".to_owned(),
            look: "shaking woman under the stall".to_owned(),
            voice_gender: VoiceGender::Female,
            voice_age: VoiceAge::Adult,
            stage_layer: StageLayer::Foreground,
            damage_state: DamageState::None,
        }],
        witnessed_beats: Vec::new(),
        story_leads: Vec::new(),
        last_camera_shot: None,
        last_music_mood: MusicMood::Exploration,
        last_npc_speaker: Some("Woman Beneath the Stall".to_owned()),
        last_activity_at: std::time::Instant::now(),
        last_clock_refresh_at: None,
        active_tv_speech_until: None,
        hero_visual_conditions: std::collections::BTreeMap::new(),
        npc_visual_conditions: std::collections::BTreeMap::new(),
        npc_voice_aliases: std::collections::BTreeMap::new(),
        active_timed_spells: Vec::new(),
    };

    turn_loop::reconcile_npc_renames(&app, &mut state, &slot, &parsed.scene_npcs);

    assert_eq!(state.scene_npcs.len(), 1);
    assert_eq!(state.scene_npcs[0].name, "Nell Bracken");
    assert_eq!(state.last_npc_speaker.as_deref(), Some("Nell Bracken"));
    assert_eq!(
        turn_loop::voice_speaker_for(&state.npc_voice_aliases, "Nell Bracken"),
        "woman_beneath_the_stall",
        "renamed NPC must reuse original placeholder voice slug"
    );
    let (matched_region, _, _) = slot
        .find_speaker_region("Nell Bracken")
        .expect("Nell Bracken must immediately anchor to woman_beneath_the_stall SAM3 box");
    assert_eq!(matched_region, "woman_beneath_the_stall");

    let updated_atlas = app.narrative().atlas_snapshot().expect("atlas present");
    assert_eq!(
        updated_atlas.npc_portrait("Nell Bracken"),
        Some("npc-portrait-demo-woman-beneath-the-stall.png")
    );
    let occupants = &updated_atlas
        .node("market_lane")
        .unwrap()
        .room_state
        .as_ref()
        .unwrap()
        .occupants;
    assert_eq!(occupants.len(), 1);
    assert_eq!(occupants[0].name, "Nell Bracken");
}

#[test]
fn alpha_141_persistent_visual_conditions_update_clear_and_inject_into_plate_prompts() {
    use crate::world::atlas::{
        PartyStaging, RoomBlueprint, RoomOccupant, RoomState, RoomZone, ScreenPosition, WorldAtlas,
    };

    let schema = storyteller_turn_schema();
    let required = schema["required"].as_array().expect("required array");
    assert!(
        required
            .iter()
            .any(|field| field == "visual_condition_updates")
    );
    assert!(STORYTELLER_TURN_INSTRUCTION.contains("visual_condition_updates"));

    let (_dir, app) = build_test_app();
    app.narrative().set_atlas(WorldAtlas::seed_free_roam());

    let turn_json = json!({
        "narration": "You haul Nell out of the grate, both of you slick with black sewer muck.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [
            {
                "name": "Nell Bracken",
                "look": "wiry courier woman in a wool shawl",
                "voice_gender": "female",
                "voice_age": "adult",
                "replaces_name": null,
                "visual_condition": "drenched head-to-toe in dark sewer muck and wet grime"
            }
        ],
        "visual_condition_updates": [
            {
                "target_type": "hero",
                "seat": 1,
                "name": "Aria",
                "condition": "splattered with sewer mud up to the elbows and rain-soaked cloak"
            }
        ],
        "location": "Market Lane",
        "prompt_for_party": "How do you steady Nell?",
        "suggested_actions": [],
        "story_lead_update": null,
        "music_mood": "tension",
        "camera_shot": "medium_ensemble",
        "render_scene_plate": true,
        "scene_visual_prompt": "Hauling the drenched courier clear of the iron sewer grate.",
        "roll_request": null,
        "combat_trigger": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let parsed = parse_turn_response(&turn_json, &[1]).expect("condition turn parses");
    let party = vec![PartyHeroSnapshot {
        seat: 1,
        name: "Aria".to_owned(),
        species: "Elf".to_owned(),
        class: "Ranger".to_owned(),
        level: 1,
        hp: Some(10),
        max_hp: Some(10),
        armor_class: Some(14),
        backstory: String::new(),
        presentation: Some("woman".to_owned()),
        pronouns: "she/her".to_owned(),
        magic: None,
        ..PartyHeroSnapshot::default()
    }];
    let mut state = DmLoopState {
        adventure_title: "Free Roam".to_owned(),
        adventure_mode: AdventureMode::FreeRoam,
        current_location: "Market Lane".to_owned(),
        total_scenes: 1,
        scene_index: 1,
        turn_number: 6,
        turns_since_last_plate: 0,
        recent_rolls: Vec::new(),
        scene_npcs: vec![parsed.scene_npcs[0].as_scene_npc()],
        witnessed_beats: Vec::new(),
        story_leads: Vec::new(),
        last_camera_shot: None,
        last_music_mood: MusicMood::Exploration,
        last_npc_speaker: None,
        last_activity_at: std::time::Instant::now(),
        last_clock_refresh_at: None,
        active_tv_speech_until: None,
        hero_visual_conditions: std::collections::BTreeMap::new(),
        npc_visual_conditions: std::collections::BTreeMap::new(),
        npc_voice_aliases: std::collections::BTreeMap::new(),
        active_timed_spells: Vec::new(),
    };

    turn_loop::apply_visual_condition_updates(
        &app,
        &mut state,
        &party,
        &parsed.visual_condition_updates,
        &parsed.scene_npcs,
    );

    assert_eq!(
        state.hero_visual_conditions.get(&1).map(String::as_str),
        Some("splattered with sewer mud up to the elbows and rain-soaked cloak")
    );
    assert_eq!(
        state
            .npc_visual_conditions
            .get("nell_bracken")
            .map(String::as_str),
        Some("drenched head-to-toe in dark sewer muck and wet grime")
    );

    let mut heroes = vec![scene_plate::SeatedHeroVisual {
        seat: Some(1),
        persona_id: "hero-1".to_owned(),
        display_name: "Aria".to_owned(),
        species: "Elf".to_owned(),
        class: "Ranger".to_owned(),
        description: "slender elf ranger in a mossy green cloak".to_owned(),
        reference_picture: None,
        visual_condition: None,
    }];
    scene_plate::attach_hero_visual_conditions(&mut heroes, &state.hero_visual_conditions);

    let blueprint = RoomBlueprint {
        architecture: "Cobblestone lane beneath canvas awnings.".to_owned(),
        lighting: "Wet amber street lanterns.".to_owned(),
        palette: "Slate grey and ochre.".to_owned(),
        entry_threshold: "South stone arch.".to_owned(),
        zones: vec![RoomZone {
            id: "grate".to_owned(),
            name: "Iron Drain Grate".to_owned(),
            screen_position: ScreenPosition::Center,
            description: "Heavy iron grate beside the blue stall.".to_owned(),
        }],
        discovered_features: Vec::new(),
    };
    let room_state = RoomState {
        party_staging: PartyStaging::InZone {
            zone_id: "grate".to_owned(),
            posture: "standing beside the open grate".to_owned(),
        },
        occupants: vec![RoomOccupant {
            name: "Nell Bracken".to_owned(),
            look: "wiry courier woman in a wool shawl".to_owned(),
            voice_gender: Some("female".to_owned()),
            voice_age: Some("adult".to_owned()),
            portrait_media: None,
            zone_id: "grate".to_owned(),
            activity: "catching her breath beside the stall".to_owned(),
        }],
        state_changes: vec!["Iron grate pried open".to_owned()],
    };

    let room_prompt =
        scene_plate::build_room_plate_prompt_with_conditions(scene_plate::RoomPlatePromptInput {
            place_name: "Market Lane",
            blueprint: &blueprint,
            room_state: &room_state,
            visual_beat: "Helping the courier steady herself beside the grate.",
            heroes: &heroes,
            npc_conditions: &state.npc_visual_conditions,
            editing_base: false,
            camera_shot: scene_plate::CameraShot::MediumEnsemble,
        });
    assert!(
        room_prompt.contains("drenched head-to-toe in dark sewer muck and wet grime"),
        "room plate prompt must include NPC visual_condition: {room_prompt}"
    );
    assert!(
        room_prompt.contains("splattered with sewer mud up to the elbows and rain-soaked cloak"),
        "room plate prompt must include hero visual_condition: {room_prompt}"
    );

    let turn_prompt = scene_plate::build_turn_plate_prompt_with_conditions(
        "Market Lane",
        "Steadying the drenched courier.",
        &heroes,
        &state.scene_npcs,
        &state.npc_visual_conditions,
        false,
        scene_plate::CameraShot::TwoShot,
    );
    assert!(
        turn_prompt.contains("drenched head-to-toe in dark sewer muck and wet grime"),
        "turn plate prompt must include NPC visual_condition: {turn_prompt}"
    );
    assert!(
        turn_prompt.contains("splattered with sewer mud up to the elbows and rain-soaked cloak"),
        "turn plate prompt must include hero visual_condition: {turn_prompt}"
    );

    // Clearing via null removes both hero and NPC conditions.
    let clear_updates = vec![
        turn_loop::VisualConditionUpdate {
            target_type: turn_loop::VisualConditionTarget::Hero,
            seat: Some(1),
            name: "Aria".to_owned(),
            condition: None,
        },
        turn_loop::VisualConditionUpdate {
            target_type: turn_loop::VisualConditionTarget::Npc,
            seat: None,
            name: "Nell Bracken".to_owned(),
            condition: None,
        },
    ];
    turn_loop::apply_visual_condition_updates(&app, &mut state, &party, &clear_updates, &[]);
    assert!(state.hero_visual_conditions.is_empty());
    assert!(state.npc_visual_conditions.is_empty());
    assert_eq!(
        app.narrative()
            .atlas_snapshot()
            .unwrap()
            .npc_visual_condition("Nell Bracken"),
        None
    );
}

#[test]
fn alpha_147_clock_refresh_uses_prefer_latest_when_room_has_occupants_or_state_changes() {
    use crate::world::atlas::{CachedPlate, PartyStaging, RoomOccupant, RoomState};

    let empty_room = RoomState {
        party_staging: PartyStaging::Threshold {
            entrance: "Door.".to_owned(),
        },
        occupants: Vec::new(),
        state_changes: Vec::new(),
    };
    assert_eq!(
        scene_plate::clock_refresh_continuity_mode(Some(&empty_room), false, false),
        scene_plate::ContinuityMode::PreferAnchor
    );

    let room_with_changes = RoomState {
        state_changes: vec!["Chandelier shattered on the floorboards".to_owned()],
        ..empty_room.clone()
    };
    assert_eq!(
        scene_plate::clock_refresh_continuity_mode(Some(&room_with_changes), false, false),
        scene_plate::ContinuityMode::PreferLatest
    );

    let room_with_occupant = RoomState {
        occupants: vec![RoomOccupant {
            name: "Nell Bracken".to_owned(),
            look: "courier in a soaked shawl".to_owned(),
            voice_gender: Some("female".to_owned()),
            voice_age: Some("adult".to_owned()),
            portrait_media: None,
            zone_id: "hearth".to_owned(),
            activity: "warming her hands".to_owned(),
        }],
        ..empty_room
    };
    assert_eq!(
        scene_plate::clock_refresh_continuity_mode(Some(&room_with_occupant), true, false),
        scene_plate::ContinuityMode::PreferLatest
    );

    // Verify choose_continuity_base resolves latest_media instead of rewinding to anchor_media.
    let (_dir, app) = build_test_app();
    let media_dir = crate::media_library::media_directory(app.playground().files());
    std::fs::create_dir_all(&media_dir).unwrap();
    let anchor_file = "plate-turn-market_lane-1700000001-1.png";
    let latest_file = "plate-turn-market_lane-1700000099-9.png";
    std::fs::write(media_dir.join(anchor_file), b"anchor").unwrap();
    std::fs::write(media_dir.join(latest_file), b"latest").unwrap();

    let slot = scene_plate::PlateSlot::new();
    slot.seed_restored("Market Lane".to_owned(), latest_file.to_owned(), None);
    let cached = CachedPlate {
        media: latest_file.to_owned(),
        anchor_media: Some(anchor_file.to_owned()),
        has_layout: true,
        captured_turn: 9,
        dirty: false,
    };
    let mode = scene_plate::clock_refresh_continuity_mode(Some(&room_with_occupant), true, false);
    let chosen = scene_plate::choose_continuity_base(
        &app,
        &slot,
        "market_lane",
        "Market Lane",
        Some(&cached),
        false,
        mode,
    );
    assert_eq!(chosen.as_deref(), Some(latest_file));
}

#[tokio::test]
async fn alpha_155_moving_to_location_transition_pill_shows_destination_and_clears() {
    assert_eq!(
        scene_plate::moving_to_scene_title("The Wayfarer's Rest."),
        "Moving to The Wayfarer's Rest"
    );
    assert_eq!(
        scene_plate::moving_to_scene_title("   "),
        "Moving to new location"
    );

    let (_dir, app) = build_test_app();
    let backend = RecordingImageBackend::with_delay(Duration::from_millis(160));
    app.set_image_generator(Arc::new(ImageGenerator::new(
        Arc::clone(&backend) as Arc<dyn ImageBackend>
    )));
    let slot = scene_plate::PlateSlot::new();

    let title = scene_plate::moving_to_scene_title("The Wayfarer's Rest");
    scene_plate::spawn_scene_plate_render_with_title(
        Arc::clone(&app),
        Arc::clone(&slot),
        scene_plate::PlateRenderSpec {
            kind: "turn",
            title_indicator: scene_plate::UPDATING_SCENE_TITLE,
            place_id: "wayfarers_rest".to_owned(),
            turn_number: 2,
            location: "The Wayfarer's Rest".to_owned(),
            prompt: "Stepping into the timber tavern.".to_owned(),
            heroes: Vec::new(),
            scene_npcs: Vec::new(),
            continuity_base: None,
        },
        Some(title.clone()),
    );

    assert_eq!(
        slot.active_indicator_text().as_deref(),
        Some(title.as_str())
    );
    wait_until(Duration::from_secs(2), || {
        matches!(
            app.playground().snapshot().scene.roleplay,
            df_playground::overlay::Edit::Set(ref card)
                if card
                    .title
                    .as_ref()
                    .is_some_and(|banner| banner.text == "Moving to The Wayfarer's Rest")
        )
    })
    .await;

    wait_until(Duration::from_secs(2), || {
        slot.active_indicator_text().is_none()
    })
    .await;
    assert!(matches!(
        app.playground().snapshot().scene.roleplay,
        df_playground::overlay::Edit::Set(ref card) if card.title.is_none()
    ));
}

#[test]
fn alpha_135_story_leads_cap_lifted_to_64_and_respects_playground_clue_limit() {
    assert_eq!(turn_loop::MAXIMUM_STORY_LEADS, 64);
    let mut leads = Vec::new();
    for idx in 1..=64 {
        assert!(record_story_lead(
            &mut leads,
            Some(&format!("Clue {idx}: Discovered detail #{idx}"))
        ));
    }
    assert_eq!(leads.len(), 64);
    let notes = turn_loop::clue_notes_from_leads(&leads);
    let expected = 64_usize.min(df_playground::limits::MAXIMUM_CLUE_NOTES);
    assert_eq!(notes.len(), expected);
    assert!(
        df_playground::clues::ClueBoard { notes }.check().is_ok(),
        "64 derived clues must pass playground ClueBoard validation"
    );
}

#[tokio::test]
async fn alpha_162_plate_slot_supersede_and_stop_cancel_in_flight_image_generator_job() {
    let (_dir, app) = build_test_app();
    let backend = RecordingImageBackend::with_delay(Duration::from_secs(30));
    app.set_image_generator(Arc::new(ImageGenerator::new(
        Arc::clone(&backend) as Arc<dyn ImageBackend>
    )));
    let slot = scene_plate::PlateSlot::new();

    scene_plate::spawn_scene_plate_render(
        Arc::clone(&app),
        Arc::clone(&slot),
        scene_plate::PlateRenderSpec {
            kind: "turn",
            title_indicator: scene_plate::UPDATING_SCENE_TITLE,
            place_id: "wayfarers_rest".to_owned(),
            turn_number: 1,
            location: "Wayfarer's Rest".to_owned(),
            prompt: "Lantern-lit timber tavern common room.".to_owned(),
            heroes: Vec::new(),
            scene_npcs: Vec::new(),
            continuity_base: None,
        },
    );
    wait_until(Duration::from_secs(2), || {
        app.image_generator().running() == 1
    })
    .await;

    // Superseding plate 1 must immediately call `ImageGenerator::cancel(1)` and log
    // `IMAGEGEN cancelled`.
    scene_plate::spawn_scene_plate_render(
        Arc::clone(&app),
        Arc::clone(&slot),
        scene_plate::PlateRenderSpec {
            kind: "turn",
            title_indicator: scene_plate::UPDATING_SCENE_TITLE,
            place_id: "cinder_alley".to_owned(),
            turn_number: 2,
            location: "Cinder Alley".to_owned(),
            prompt: "Rain-slicked stone alley behind the tavern.".to_owned(),
            heroes: Vec::new(),
            scene_npcs: Vec::new(),
            continuity_base: None,
        },
    );
    wait_until(Duration::from_secs(2), || {
        app.log()
            .after_sequence(0, usize::MAX)
            .into_iter()
            .any(|entry| entry.text.contains("IMAGEGEN cancelled") && entry.text.contains("job=1"))
    })
    .await;
    wait_until(Duration::from_secs(2), || {
        app.image_generator().running() == 1
    })
    .await;

    // Stopping the slot must cancel job 2 as well so zero background jobs remain running.
    slot.stop();
    wait_until(Duration::from_secs(2), || {
        app.image_generator().running() == 0
            && app
                .log()
                .after_sequence(0, usize::MAX)
                .into_iter()
                .any(|entry| {
                    entry.text.contains("IMAGEGEN cancelled") && entry.text.contains("job=2")
                })
    })
    .await;
}

#[tokio::test]
async fn alpha_163_active_battle_suppresses_turn_and_clock_scene_plate_renders() {
    let (_dir, app) = build_test_app();
    app.narrative().set_atlas(WorldAtlas::seed_free_roam());
    let backend = RecordingImageBackend::new();
    app.set_image_generator(Arc::new(ImageGenerator::new(
        Arc::clone(&backend) as Arc<dyn ImageBackend>
    )));
    app.battle_session()
        .set_test_active(std::collections::BTreeMap::from([(1, "hero-1".to_owned())]));

    let slot = scene_plate::PlateSlot::new();
    let npc_followup = Arc::new(Mutex::new(None));
    let (_cancel_tx, mut cancel_rx) = tokio::sync::watch::channel(false);
    let mut state = DmLoopState {
        adventure_title: "Free Roam".to_owned(),
        adventure_mode: AdventureMode::FreeRoam,
        current_location: "Wayfarer's Rest".to_owned(),
        total_scenes: 1,
        scene_index: 1,
        turn_number: 2,
        turns_since_last_plate: 5,
        recent_rolls: Vec::new(),
        scene_npcs: Vec::new(),
        witnessed_beats: Vec::new(),
        story_leads: Vec::new(),
        last_camera_shot: None,
        last_music_mood: MusicMood::Exploration,
        last_npc_speaker: None,
        last_activity_at: std::time::Instant::now(),
        last_clock_refresh_at: None,
        active_tv_speech_until: None,
        hero_visual_conditions: std::collections::BTreeMap::new(),
        npc_visual_conditions: std::collections::BTreeMap::new(),
        npc_voice_aliases: std::collections::BTreeMap::new(),
        active_timed_spells: Vec::new(),
    };
    let turn_json = json!({
        "narration": "Steel clashes beneath the nave arches.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "visual_condition_updates": [],
        "location": "Wayfarer's Rest",
        "prompt_for_party": "What is your next tactical move?",
        "suggested_actions": [],
        "story_lead_update": null,
        "music_mood": "combat_start",
        "camera_shot": "low_angle_heroic",
        "render_scene_plate": true,
        "scene_visual_prompt": "Heroes facing bandits in the chapel.",
        "roll_request": null,
        "magic_action": null,
        "combat_trigger": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let parsed = parse_turn_response(&turn_json, &[1]).expect("battle turn parses");
    let party = vec![PartyHeroSnapshot {
        seat: 1,
        name: "Aria".to_owned(),
        species: "Elf".to_owned(),
        class: "Ranger".to_owned(),
        level: 1,
        hp: Some(10),
        max_hp: Some(10),
        armor_class: Some(14),
        backstory: String::new(),
        presentation: Some("woman".to_owned()),
        pronouns: "she/her".to_owned(),
        magic: None,
        ..PartyHeroSnapshot::default()
    }];

    turn_loop::apply_storyteller_turn(
        &app,
        &mut state,
        parsed,
        turn_loop::TurnDelivery {
            seat_ids: &[1],
            party: &party,
            action_seat: 1,
            actor_name: "Aria",
            action_kind: "answer",
            action_text: "I draw my bow.",
            action_target: None,
            thinking_region: None,
            player_speaking_region: None,
            plate_slot: &slot,
            npc_followup: &npc_followup,
            speculative_npc_reply: Vec::new(),
            turn_started: std::time::Instant::now(),
            fast_path: false,
            gm_escalation: turn_loop::GmAdjudicationNeeded::None,
            cancel_rx: &mut cancel_rx,
        },
    )
    .await;

    turn_loop::trigger_clock_plate_refresh(&app, &mut state, &slot).await;

    assert!(
        backend.calls().is_empty(),
        "active 3D battle must suppress both turn and clock scene plates"
    );
    assert!(!slot.is_render_in_flight());
    let skip_logs = app
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .filter(|entry| {
            entry
                .text
                .contains("NARRATIVE plate_skipped reason=battle_active")
        })
        .count();
    assert_eq!(
        skip_logs, 2,
        "expected both turn and clock plate skips to log reason=battle_active"
    );
}

#[tokio::test]
async fn alpha_166_plate_swap_preserves_active_speaking_npc_and_clears_stale() {
    let (_dir, app) = build_test_app();
    let backend = RecordingImageBackend::new();
    app.set_image_generator(Arc::new(ImageGenerator::new(
        Arc::clone(&backend) as Arc<dyn ImageBackend>
    )));

    let slot = scene_plate::PlateSlot::new();
    let layout = sample_layout(
        "tv-lobby-hall.png",
        &[
            ("r00000001", "sela_rook", "Sela Rook"),
            ("r00000002", "bren", "Bren"),
        ],
    );
    slot.seed_restored(
        "Wayfarer's Rest".to_owned(),
        "tv-lobby-hall.png".to_owned(),
        Some(layout.clone()),
    );
    crate::playground::apply_scene_change(
        &app,
        SceneChange::Image {
            slot: ImageSlot::TvBackdrop,
            media: "tv-lobby-hall.png".to_owned(),
            caption: None,
            rotation_degrees: 0,
            slide: None,
            layout: Some(layout),
            plate: PlateKind::Room,
        },
    )
    .await
    .expect("seed backdrop");

    // Sela Rook is actively speaking while Bren only has a thinking cue.
    let npc = NpcSpeech {
        speaker: "Sela Rook".to_owned(),
        line: "Keep your voice down — the watch checks the cellar at midnight.".to_owned(),
        voice_gender: VoiceGender::Female,
        voice_age: VoiceAge::Adult,
        delivery: VoiceDelivery::Hushed,
        spoken_performance: None,
        emotion_shift: None,
        npc_knows: Vec::new(),
        addressed_npc: None,
        private_to_acting_hero: false,
    };
    let npc_match = slot.find_speaker_region(&npc.speaker);
    present_npc_speech(&app, &npc, None, None, npc_match).await;
    crate::playground::apply_scene_change(
        &app,
        SceneChange::Screen {
            edit: df_playground::lobby::change::ScreenEdit::Cue {
                cue: df_scene_layout::CharacterCue {
                    character: "bren".to_owned(),
                    display_name: Some("Bren".to_owned()),
                    kind: df_scene_layout::CueKind::Thinking,
                },
            },
        },
    )
    .await
    .expect("inject thinking cue");
    slot.set_active_speech_until(Some(tokio::time::Instant::now() + Duration::from_secs(10)));

    // 1. Background plate swap during an active speech window keeps Sela Rook's speaking bubble
    //    alive (for SpeakerCard display) while clearing Bren's Thinking bubble.
    scene_plate::spawn_scene_plate_render(
        Arc::clone(&app),
        Arc::clone(&slot),
        scene_plate::PlateRenderSpec {
            kind: "clock",
            title_indicator: scene_plate::UPDATING_SCENE_TITLE,
            place_id: "wayfarers_rest".to_owned(),
            turn_number: 3,
            location: "Wayfarer's Rest".to_owned(),
            prompt: "Two-shot across the lantern-lit bar.".to_owned(),
            heroes: Vec::new(),
            scene_npcs: Vec::new(),
            continuity_base: None,
        },
    );
    let first_plate = wait_for_backdrop(&app, "plate-clock-").await;
    assert!(first_plate.starts_with("plate-clock-"));
    let Edit::Set(card) = app.playground().snapshot().scene.roleplay else {
        panic!("expected roleplay overlay after active-speech plate swap");
    };
    assert_eq!(
        card.bubbles.len(),
        1,
        "expected only active speaker bubble: {:?}",
        card.bubbles
    );
    assert_eq!(card.bubbles[0].speaker, "Sela Rook");
    assert_eq!(card.bubbles[0].line, npc.line);
    assert_ne!(
        card.bubbles[0].tone,
        df_playground::lobby::model::BubbleTone::Thought
    );

    // 2. Once the speech window expires, a subsequent plate swap clears the stale bubble.
    slot.set_active_speech_until(Some(
        tokio::time::Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(tokio::time::Instant::now),
    ));
    scene_plate::spawn_scene_plate_render(
        Arc::clone(&app),
        Arc::clone(&slot),
        scene_plate::PlateRenderSpec {
            kind: "turn",
            title_indicator: scene_plate::UPDATING_SCENE_TITLE,
            place_id: "wayfarers_rest".to_owned(),
            turn_number: 4,
            location: "Wayfarer's Rest".to_owned(),
            prompt: "Wide shot of the tavern after the speech ends.".to_owned(),
            heroes: Vec::new(),
            scene_npcs: Vec::new(),
            continuity_base: None,
        },
    );
    let second_plate = wait_for_backdrop(&app, "plate-turn-").await;
    assert!(second_plate.starts_with("plate-turn-"));
    if let Edit::Set(after_expired) = app.playground().snapshot().scene.roleplay {
        assert!(
            after_expired.bubbles.iter().all(|b| b.anchor.is_none()),
            "expired speaking bubble must be cleared on plate swap: {:?}",
            after_expired.bubbles
        );
    }
}

#[test]
fn alpha_158_turn_schema_has_magic_action_and_facts_surface_hero_magic() {
    let schema = storyteller_turn_schema();
    let required = schema["required"].as_array().expect("required array");
    assert!(required.iter().any(|field| field == "magic_action"));
    let magic_any_of = schema["properties"]["magic_action"]["anyOf"]
        .as_array()
        .expect("magic_action anyOf");
    assert_eq!(magic_any_of[0], json!({ "type": "null" }));
    assert!(STORYTELLER_TURN_INSTRUCTION.contains("magic_action"));

    let turn_json = json!({
        "narration": "Sera presses a glowing palm against her bruised shoulder.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "visual_condition_updates": [],
        "location": "Wayfarer's Rest",
        "prompt_for_party": "What do you do next?",
        "suggested_actions": [],
        "story_lead_update": null,
        "music_mood": "calm",
        "camera_shot": "medium_ensemble",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": null,
        "magic_action": {
            "kind": "cast_spell",
            "caster_seat": 1,
            "target_seat": 1,
            "spell_id": "cure-wounds",
            "slot_level": 1,
            "as_ritual": false,
            "healing_dice": null
        },
        "combat_trigger": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let parsed = parse_turn_response(&turn_json, &[1]).expect("magic_action turn parses");
    assert!(matches!(
        parsed.magic_action,
        Some(crate::creation::NarrativeMagicAction::CastSpell {
            caster_seat: 1,
            target_seat: Some(1),
            ref spell_id,
            slot_level: 1,
            as_ritual: false,
            healing_dice: None,
        }) if spell_id == "cure-wounds"
    ));

    let magic = crate::creation::HeroMagicSnapshot {
        current_hp: 7,
        max_hp: 12,
        temp_hp: 0,
        hit_dice_left: 1,
        hit_dice_max: 1,
        spell_slots: vec![crate::creation::HeroSpellSlotSnapshot {
            level: 1,
            left: 2,
            maximum: 2,
        }],
        features: vec![crate::creation::HeroFeatureSnapshot {
            feature: crate::creation::LAY_ON_HANDS.to_owned(),
            left: 5,
            maximum: 5,
        }],
        spellcasting_ability: Some("wisdom".to_owned()),
        spellcasting_mod: Some(3),
        spell_save_dc: Some(13),
        spell_attack_bonus: Some(5),
        cantrips: vec!["sacred-flame".to_owned()],
        prepared_spells: vec![crate::creation::HeroPreparedSpellSnapshot {
            id: "cure-wounds".to_owned(),
            name: "Cure Wounds".to_owned(),
            level: 1,
            ritual: false,
            concentration: false,
        }],
    };
    let party = vec![PartyHeroSnapshot {
        seat: 1,
        name: "Sera".to_owned(),
        species: "Human".to_owned(),
        class: "Cleric".to_owned(),
        level: 1,
        hp: Some(7),
        max_hp: Some(12),
        armor_class: Some(16),
        backstory: String::new(),
        presentation: Some("woman".to_owned()),
        pronouns: "she/her".to_owned(),
        magic: Some(magic),
        ..PartyHeroSnapshot::default()
    }];
    let state = DmLoopState {
        adventure_title: "Lantern Crossroads".to_owned(),
        adventure_mode: AdventureMode::FreeRoam,
        current_location: "Wayfarer's Rest".to_owned(),
        total_scenes: 1,
        scene_index: 1,
        turn_number: 1,
        turns_since_last_plate: 0,
        recent_rolls: Vec::new(),
        scene_npcs: Vec::new(),
        witnessed_beats: Vec::new(),
        story_leads: Vec::new(),
        last_camera_shot: None,
        last_music_mood: MusicMood::Exploration,
        last_npc_speaker: None,
        last_activity_at: std::time::Instant::now(),
        last_clock_refresh_at: None,
        active_tv_speech_until: None,
        hero_visual_conditions: std::collections::BTreeMap::new(),
        npc_visual_conditions: std::collections::BTreeMap::new(),
        npc_voice_aliases: std::collections::BTreeMap::new(),
        active_timed_spells: Vec::new(),
    };
    let constraints = SessionZeroConstraints::default();
    let action = IncomingAction {
        seat: 1,
        kind: "answer",
        text: "I cast Cure Wounds on myself.".to_owned(),
        target: None,
        travel_place_id: None,
    };
    let facts = build_turn_facts(
        &state,
        TurnFactsContext {
            constraints: &constraints,
            party: &party,
            transcript: &[],
            action: &action,
            actor_name: "Sera",
            atlas_context: "",
            current_room: serde_json::Value::Null,
        },
    );
    assert_eq!(facts["party"][0]["hp"], json!(7));
    assert_eq!(facts["party"][0]["max_hp"], json!(12));
    assert_eq!(facts["party"][0]["spellcasting_mod"], json!(3));
    assert_eq!(facts["party"][0]["spell_slots"][0]["level"], json!(1));
    assert_eq!(facts["party"][0]["spell_slots"][0]["left"], json!(2));
    assert_eq!(
        facts["party"][0]["features"][0]["feature"],
        json!("lay_on_hands")
    );
    assert_eq!(facts["party"][0]["cantrips"][0], json!("sacred-flame"));
    assert_eq!(
        facts["party"][0]["prepared_spells"][0]["id"],
        json!("cure-wounds")
    );
}

#[test]
fn collage_mode_routes_same_room_intimate_beats_to_insets_and_skips_clock_refreshes() {
    use df_playground::scene::VisualDisplayMode;

    let policy = scene_plate::ScenePlatePolicy::default();
    let elapsed = Some(Duration::from_secs(90));
    let active_idle = Duration::from_secs(10);

    // FullFrame default preserves 60s clock refreshes and never routes to beat insets.
    assert!(scene_plate::should_render_clock_plate_for_mode(
        VisualDisplayMode::FullFrame,
        policy,
        elapsed,
        active_idle,
        false,
        true,
    ));
    assert!(!scene_plate::should_render_beat_inset(
        VisualDisplayMode::FullFrame,
        false,
        true,
        CameraShot::TightDramatic,
        true,
    ));

    // CollagePip & CollageStrip skip 60s clock room re-renders.
    for mode in [
        VisualDisplayMode::CollagePip,
        VisualDisplayMode::CollageStrip,
    ] {
        assert!(!scene_plate::should_render_clock_plate_for_mode(
            mode,
            policy,
            elapsed,
            active_idle,
            false,
            true,
        ));
        // New room or missing room anchor must render a full 3:2 room anchor, not an inset.
        assert!(!scene_plate::should_render_beat_inset(
            mode,
            true,
            true,
            CameraShot::TightDramatic,
            true,
        ));
        assert!(!scene_plate::should_render_beat_inset(
            mode,
            false,
            false,
            CameraShot::DetailInsert,
            true,
        ));
        // Same-room intimate / detail / two-shot / heroic beats route to fast 1:1 beat insets.
        for shot in [
            CameraShot::TightDramatic,
            CameraShot::DetailInsert,
            CameraShot::TwoShot,
            CameraShot::LowAngleHeroic,
        ] {
            assert!(scene_plate::should_render_beat_inset(
                mode, false, true, shot, false,
            ));
        }
        // Same-room explicit render_scene_plate also routes to beat inset once room is anchored.
        assert!(scene_plate::should_render_beat_inset(
            mode,
            false,
            true,
            CameraShot::MediumEnsemble,
            true,
        ));
        assert!(!scene_plate::should_render_beat_inset(
            mode,
            false,
            true,
            CameraShot::EstablishingWide,
            false,
        ));
    }
}

#[test]
fn beat_inset_refs_stay_bounded_to_two_focal_subjects_and_zero_for_prop_inserts() {
    let dir = tempfile::tempdir().unwrap();
    let media_dir = dir.path();
    for name in ["ref-1.png", "ref-2.png", "ref-3.png", "npc-bram.png"] {
        std::fs::write(media_dir.join(name), b"\x89PNG\r\n\x1a\nref").unwrap();
    }
    let mut atlas = crate::world::atlas::WorldAtlas::seed_free_roam();
    atlas.set_npc_portrait("Bram", "npc-bram.png".to_owned());

    let heroes = vec![
        scene_plate::SeatedHeroVisual {
            seat: Some(1),
            persona_id: "hero-1".to_owned(),
            display_name: "Lyra".to_owned(),
            species: "Elf".to_owned(),
            class: "Wizard".to_owned(),
            description: "silver-haired elf".to_owned(),
            reference_picture: Some("ref-1.png".to_owned()),
            visual_condition: None,
        },
        scene_plate::SeatedHeroVisual {
            seat: Some(2),
            persona_id: "hero-2".to_owned(),
            display_name: "Kaelen".to_owned(),
            species: "Human".to_owned(),
            class: "Fighter".to_owned(),
            description: "scarred knight".to_owned(),
            reference_picture: Some("ref-2.png".to_owned()),
            visual_condition: None,
        },
        scene_plate::SeatedHeroVisual {
            seat: Some(3),
            persona_id: "hero-3".to_owned(),
            display_name: "Vex".to_owned(),
            species: "Tiefling".to_owned(),
            class: "Rogue".to_owned(),
            description: "cloaked scout".to_owned(),
            reference_picture: Some("ref-3.png".to_owned()),
            visual_condition: None,
        },
    ];
    let npcs = vec![SceneNpc {
        name: "Bram".to_owned(),
        look: "weathered innkeeper".to_owned(),
        voice_gender: crate::speech::VoiceGender::Male,
        voice_age: crate::speech::VoiceAge::Adult,
        stage_layer: StageLayer::Foreground,
        damage_state: DamageState::None,
    }];

    // Speaker-less DetailInsert prop close-up attaches 0 character refs.
    let prop_refs = scene_plate::select_beat_inset_refs(
        media_dir,
        Some(&atlas),
        CameraShot::DetailInsert,
        &heroes,
        &npcs,
        Some(1),
        None,
    );
    assert!(prop_refs.is_empty());

    // TwoShot with speaker + acting hero attaches strictly 2 focal refs (NPC + acting hero).
    let two_shot_refs = scene_plate::select_beat_inset_refs(
        media_dir,
        Some(&atlas),
        CameraShot::TwoShot,
        &heroes,
        &npcs,
        Some(2),
        Some("Bram"),
    );
    assert_eq!(two_shot_refs, vec!["npc-bram.png", "ref-2.png"]);
}

#[tokio::test]
async fn beat_inset_render_keeps_room_anchor_fifo_caps_at_three_and_auto_signs_media_field() {
    use df_playground::overlay::Edit;
    use df_playground::scene::{StoryboardInset, VisualDisplayMode};

    let (_dir, app) = build_test_app();
    let backend = RecordingImageBackend::new();
    app.set_image_generator(Arc::new(ImageGenerator::new(
        Arc::clone(&backend) as Arc<dyn ImageBackend>
    )));

    app.narrative()
        .set_visual_mode(VisualDisplayMode::CollagePip);
    let slot = scene_plate::PlateSlot::new();
    slot.seed_restored(
        "Wayfarer's Rest".to_owned(),
        "plate-anchor-wayfarers.png".to_owned(),
        None,
    );

    // Pre-seed 3 insets to verify FIFO cap at 3 when the 4th finishes.
    for idx in 1..=3 {
        app.narrative().push_storyboard_inset(StoryboardInset {
            id: app.narrative().next_storyboard_inset_id(),
            media: format!("inset-seed-{idx}.png"),
            caption: Some(format!("Earlier beat {idx}")),
            speaker: None,
            shot: Some("detail_insert".to_owned()),
        });
    }

    scene_plate::spawn_beat_inset_render(
        Arc::clone(&app),
        Arc::clone(&slot),
        scene_plate::BeatInsetRenderSpec {
            place_id: "wayfarers_rest".to_owned(),
            location: "Wayfarer's Rest".to_owned(),
            camera_shot: CameraShot::TightDramatic,
            prompt: "Close-up of the innkeeper sliding a bronze key across oak.".to_owned(),
            caption: Some("A bronze key slides across the bar".to_owned()),
            speaker: Some("Bram".to_owned()),
            attached_refs: Vec::new(),
        },
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let board = loop {
        if let Edit::Set(board) = app.playground().snapshot().scene.storyboard
            && board
                .insets
                .iter()
                .any(|inset| inset.media.starts_with("inset-") && inset.media != "inset-seed-3.png")
        {
            break board;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for SceneChange::Storyboard beat inset"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    assert_eq!(board.mode, VisualDisplayMode::CollagePip);
    assert_eq!(
        board.insets.len(),
        df_playground::limits::MAXIMUM_STORYBOARD_INSETS,
        "FIFO strip must retain at most 3 beat insets"
    );
    assert_eq!(board.insets[0].media, "inset-seed-2.png");
    assert_eq!(board.insets[1].media, "inset-seed-3.png");
    assert!(
        board.insets[2].media.starts_with("inset-"),
        "new beat inset filename must start with inset-: {}",
        board.insets[2].media
    );
    assert_eq!(board.insets[2].speaker.as_deref(), Some("Bram"));
    assert_eq!(board.insets[2].shot.as_deref(), Some("tight_dramatic"));

    // Room anchor was untouched by the beat inset render.
    assert_eq!(
        slot.active_media().as_deref(),
        Some("plate-anchor-wayfarers.png")
    );

    // Verify `media_links::extract_media_names` automatically discovers `inset.media` for `?ml=`
    // signing with zero edits to `media_links.rs`.
    let serialized = serde_json::to_vec(&board).expect("serializes StoryboardBoard");
    let signed_names = crate::media_links::extract_media_names(&serialized);
    assert!(
        signed_names.contains(&board.insets[2].media),
        "media_links.rs must automatically extract StoryboardInset.media: {signed_names:?}"
    );
}

#[test]
fn emotion_shift_and_expressive_schema_roundtrip_and_strip_display_tags() {
    let turn_schema = storyteller_turn_schema();
    let turn_required = turn_schema["required"]
        .as_array()
        .expect("turn required array");
    assert!(turn_required.iter().any(|f| f == "narration_delivery"));
    assert!(turn_required.iter().any(|f| f == "narration_performance"));

    let npc_obj = &turn_schema["properties"]["npc_speech"]["anyOf"][1];
    let npc_required = npc_obj["required"].as_array().expect("npc required");
    assert!(npc_required.iter().any(|f| f == "spoken_performance"));
    assert!(npc_required.iter().any(|f| f == "emotion_shift"));

    let dialogue_schema = npc_dialogue_schema();
    let dialogue_required = dialogue_schema["required"]
        .as_array()
        .expect("dialogue required");
    assert!(dialogue_required.iter().any(|f| f == "spoken_performance"));
    assert!(dialogue_required.iter().any(|f| f == "emotion_shift"));

    let parsed_reply = parse_npc_dialogue_reply(&json!({
        "line": "[sighs heavily] You shouldn't have mentioned the Third Bell.",
        "delivery": "solemn",
        "spoken_performance": null,
        "emotion_shift": {
            "primary_emotion": "grieving",
            "intensity": 78,
            "underlying_feeling": "old survivor's guilt",
            "triggered_by": "hero asked about the Toll Mutiny",
            "rapport_delta": -5,
            "hero_feeling": "wary of prying questions"
        },
        "addressed_npc": null
    }))
    .expect("parse reply with emotion_shift and stray tag");
    assert_eq!(
        parsed_reply.line, "You shouldn't have mentioned the Third Bell.",
        "display line must strip stray inline v3 tags"
    );
    assert_eq!(
        parsed_reply.spoken_performance.as_deref(),
        Some("[sighs heavily] You shouldn't have mentioned the Third Bell."),
        "stray inline v3 tag preserved in spoken_performance when omitted"
    );
    let shift = parsed_reply.emotion_shift.expect("emotion_shift parsed");
    assert_eq!(shift.primary_emotion, "grieving");
    assert_eq!(shift.intensity, 78);
    assert_eq!(shift.rapport_delta, -5);

    let raw_turn = json!({
        "narration": "[lowers voice] Lanterns sway over the cold stone pier.",
        "narration_delivery": "hushed",
        "narration_performance": null,
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "location": "Salt-Rib Pier",
        "prompt_for_party": "What do you do next?",
        "suggested_actions": [],
        "story_lead_update": null,
        "music_mood": "mystery",
        "camera_shot": "establishing_wide",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": null,
        "combat_trigger": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let parsed_turn = parse_turn_response(&raw_turn, &[1]).expect("parse turn");
    assert_eq!(
        parsed_turn.narration,
        "Lanterns sway over the cold stone pier."
    );
    assert_eq!(parsed_turn.narration_delivery, Some(VoiceDelivery::Hushed));
    assert_eq!(
        parsed_turn.narration_performance.as_deref(),
        Some("[lowers voice] Lanterns sway over the cold stone pier.")
    );
}

#[tokio::test]
async fn env_var_max_exchange_beats_above_three_and_stall_turns_world_move_on_zero_minute_turns() {
    // 1. Verify DF_NARRATIVE_MAX_EXCHANGE_BEATS=5 allows 5 NPC-to-NPC replies (exceeding legacy
    //    cap 3) while MAXIMUM_NPC_EXCHANGE_BEATS remains 3.
    assert_eq!(MAXIMUM_NPC_EXCHANGE_BEATS, 3);
    let (_dir, app) = build_test_app();
    seat_test_hero(&app, 1, "Aria").await;

    let mut cfg = df_narrative::engine::NarrativeEngineConfig::default().sanitized();
    cfg.max_exchange_beats = 5;
    cfg.stall_turns_world_move = 2;

    let port = CountingTtsPort::new(b"ID3-fake-mp3-audio-payload".to_vec());
    let speech = Speech::new(Arc::clone(&app), Arc::clone(&port) as Arc<dyn SpeechPort>);
    app.playground()
        .change_all(vec![ControlsChange::Tts(true)], &[], 0, |_| {})
        .expect("enable tts");
    app.set_speech(speech);

    let calls = Arc::new(AtomicUsize::new(0));
    let script = Arc::new(ScriptedBackend::new(
        vec![
            TextReceipt::from(TextOutcome::Answered(json!({
                "narration": "",
                "speaker": "Corin",
                "speaker_kind": "npc",
                "npc_speech": {
                    "speaker": "Corin",
                    "line": "Draft.",
                    "voice_gender": "male",
                    "npc_knows": [],
                    "addressed_npc": "Darren"
                },
                "scene_npcs": [
                    { "name": "Corin", "look": "lantern-maker", "voice_gender": "male" },
                    { "name": "Darren", "look": "cooper", "voice_gender": "male" }
                ],
                "location": "Salt-Rib Pier",
                "prompt_for_party": "What do you do?",
                "suggested_actions": [],
                "story_lead_update": null,
                "music_mood": "calm",
                "camera_shot": "two_shot",
                "render_scene_plate": false,
                "scene_visual_prompt": "",
                "roll_request": null,
                "combat_trigger": null,
                "spatial_update": { "action": "stay" },
                "discoveries": [],
                "place_mutations": [],
                "arrival_mode": "none",
                "room_blueprint": null,
                "room_state_delta": null
            }))),
            TextReceipt::from(TextOutcome::Answered(json!({
                "line": "Beat zero, Darren?",
                "addressed_npc": "Darren"
            }))),
            TextReceipt::from(TextOutcome::Answered(json!({
                "line": "Beat one, Corin.",
                "addressed_npc": "Corin"
            }))),
            TextReceipt::from(TextOutcome::Answered(json!({
                "line": "Beat two, Darren.",
                "addressed_npc": "Darren"
            }))),
            TextReceipt::from(TextOutcome::Answered(json!({
                "line": "Beat three, Corin.",
                "addressed_npc": "Corin"
            }))),
            TextReceipt::from(TextOutcome::Answered(json!({
                "line": "Beat four, Darren.",
                "addressed_npc": "Darren"
            }))),
            TextReceipt::from(TextOutcome::Answered(json!({
                "line": "Beat five, Corin.",
                "addressed_npc": "Corin"
            }))),
        ],
        Arc::clone(&calls),
    ));
    app.set_text(Arc::new(TextRuntime::new(
        BackendChoice::Scripted(script, None),
        Arc::new(|_| {}),
    )));

    app.narrative()
        .open_opening_scene(&app, AdventureMode::FreeRoam)
        .await;
    app.narrative().with_v2_mut(&app, |v2| {
        v2.config = cfg.clone();
    });

    let ask_1 = app.seats().talk().ask_of(1).expect("opening ask").id;
    app.seats()
        .say(
            1,
            Line {
                text: "Corin, talk it out with Darren.".to_owned(),
                to: Some("Corin".to_owned()),
                kind: SayKind::Answer,
                thing: None,
                ask: Some(ask_1),
            },
        )
        .expect("say");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let logs = loop {
        let entries: Vec<String> = app
            .log()
            .after_sequence(0, usize::MAX)
            .into_iter()
            .map(|entry| entry.text)
            .collect();
        if entries
            .iter()
            .any(|l| l.contains("npc_exchange_beat beat=5"))
        {
            break entries;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for 5th NPC exchange beat; calls={} logs={entries:?}",
            calls.load(Ordering::SeqCst)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(
        logs.iter().any(|l| l.contains("npc_exchange_beat beat=5")),
        "expected 5th NPC exchange beat when max_exchange_beats=5: {logs:?}"
    );

    // 2. Verify DF_NARRATIVE_STALL_TURNS_WORLD_MOVE=2 fires a Front portent on zero-minute turns.
    let forged = super::engine_v2::deterministic_grounded_wonder_world(None, &[], &cfg, None);
    let mut forged_graph = df_knowledge::memory::InMemoryFactGraph::new();
    let forged_runtime = df_narrative::engine::StoryRuntimeState::from_forged_world(
        forged.blueprint,
        forged.opening_place_id.clone(),
        &mut forged_graph,
        0,
    );
    app.narrative().with_v2_mut(&app, |v2| {
        v2.config = cfg.clone();
        v2.replace_state(forged_runtime, forged_graph)
            .expect("seed forged v2 state");
    });

    let mut stall_state = DmLoopState {
        adventure_title: "Marrowharbor".to_owned(),
        adventure_mode: AdventureMode::FreeRoam,
        current_location: "Salt-Rib Pier".to_owned(),
        total_scenes: 1,
        scene_index: 1,
        turn_number: 1,
        turns_since_last_plate: 0,
        recent_rolls: Vec::new(),
        scene_npcs: Vec::new(),
        witnessed_beats: Vec::new(),
        story_leads: Vec::new(),
        last_camera_shot: None,
        last_music_mood: MusicMood::Exploration,
        last_npc_speaker: None,
        last_activity_at: std::time::Instant::now(),
        last_clock_refresh_at: None,
        active_tv_speech_until: None,
        hero_visual_conditions: BTreeMap::new(),
        npc_visual_conditions: BTreeMap::new(),
        npc_voice_aliases: BTreeMap::new(),
        active_timed_spells: Vec::new(),
    };
    let zero_min_turn = parse_turn_response(
        &json!({
            "narration": "Mist drifts over the pier pilings.",
            "speaker": "Storyteller",
            "speaker_kind": "storyteller",
            "npc_speech": null,
            "scene_npcs": [],
            "location": "Salt-Rib Pier",
            "prompt_for_party": "What do you do?",
            "suggested_actions": [],
            "story_lead_update": null,
            "music_mood": "calm",
            "camera_shot": "establishing_wide",
            "render_scene_plate": false,
            "scene_visual_prompt": "",
            "roll_request": null,
            "combat_trigger": null,
            "spatial_update": { "action": "stay" },
            "discoveries": [],
            "place_mutations": [],
            "arrival_mode": "none",
            "room_blueprint": null,
            "room_state_delta": null
        }),
        &[1],
    )
    .expect("turn");
    let party = vec![PartyHeroSnapshot {
        seat: 1,
        name: "Aria".to_owned(),
        species: "Elf".to_owned(),
        class: "Ranger".to_owned(),
        level: 1,
        presentation: Some("woman".to_owned()),
        pronouns: "she/her".to_owned(),
        ..PartyHeroSnapshot::default()
    }];
    let initial_place = app
        .narrative()
        .with_v2_ref(&app, |v2| v2.runtime.current_place_id.clone());
    let initial_fired: usize = app.narrative().with_v2_ref(&app, |v2| {
        v2.runtime
            .fronts
            .iter()
            .flat_map(|f| f.portents.iter())
            .filter(|p| p.fired)
            .count()
    });
    app.narrative().with_v2_mut(&app, |v2| {
        v2.runtime.turns_since_progress = 0;
    });

    stall_state.turn_number = 10;
    turn_loop::commit_v2_turn_effects(
        &app,
        &stall_state,
        &zero_min_turn,
        &party,
        &initial_place,
        0,
        None,
        &[],
        false,
    );
    let after_one_fired: usize = app.narrative().with_v2_ref(&app, |v2| {
        v2.runtime
            .fronts
            .iter()
            .flat_map(|f| f.portents.iter())
            .filter(|p| p.fired)
            .count()
    });
    assert_eq!(after_one_fired, initial_fired);

    stall_state.turn_number = 11;
    turn_loop::commit_v2_turn_effects(
        &app,
        &stall_state,
        &zero_min_turn,
        &party,
        &initial_place,
        0,
        None,
        &[],
        false,
    );
    let (after_two_fired, reset_stall) = app.narrative().with_v2_ref(&app, |v2| {
        let fired = v2
            .runtime
            .fronts
            .iter()
            .flat_map(|f| f.portents.iter())
            .filter(|p| p.fired)
            .count();
        (fired, v2.runtime.turns_since_progress)
    });
    assert!(
        after_two_fired > initial_fired,
        "stall_turns_world_move=2 must fire an off-screen Front portent on zero-minute turns"
    );
    assert_eq!(
        reset_stall, 0,
        "turns_since_progress must reset to 0 after firing the stalled world move"
    );
}

#[test]
fn player_suggestions_enforce_high_agency_variety_label_bounds_and_pass1_history() {
    use df_playground::limits::{MAXIMUM_LABEL_WORDS, MAXIMUM_SUGGESTED_CHOICES};

    // 1. Both Pass-1 and Pass-2 system prompts require 3-4 high-agency, varied cards and ban filler.
    assert!(STORYTELLER_TURN_INSTRUCTION.contains("3 to 4"));
    assert!(STORYTELLER_TURN_INSTRUCTION.contains("2 to 4 word"));
    assert!(STORYTELLER_TURN_INSTRUCTION.contains("Look around"));
    assert!(STORYTELLER_TURN_INSTRUCTION.contains("previous_suggested_labels"));
    assert!(NPC_DIALOGUE_INSTRUCTION.contains("3 to 4"));
    assert!(NPC_DIALOGUE_INSTRUCTION.contains("2 to 4 word"));
    assert!(NPC_DIALOGUE_INSTRUCTION.contains("Look around"));

    // 2. Parser & asking_from_turn preserve up to MAXIMUM_SUGGESTED_CHOICES (4) distinct cards.
    let raw_four = json!({
        "narration": "Brass lanternlight catches a smeared wax seal beneath the counter.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "scene_npcs": [],
        "location": "Salt-Rib Pier",
        "prompt_for_party": "What do you do next?",
        "suggested_actions": [
            { "label": "Call Mara's bluff", "line": "I tap the smeared seal and ask Mara who paid her to hide it." },
            { "label": "Palm the ledger", "line": "I slip my fingers under the counter to snag the ledger while she talks." },
            { "label": "Sense faint magic", "line": "I focus on the wax seal to read any lingering ward or trace." },
            { "label": "Offer ten silver", "line": "I slide ten silver across the timber and offer to buy the truth outright." },
            { "label": "Extra fifth card", "line": "I should be trimmed past MAXIMUM_SUGGESTED_CHOICES." }
        ],
        "story_lead_update": null,
        "music_mood": "mystery",
        "camera_shot": "detail_insert",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": null,
        "spatial_update": { "action": "stay" },
        "discoveries": [],
        "place_mutations": [],
        "arrival_mode": "none",
        "room_blueprint": null,
        "room_state_delta": null
    });
    let parsed = parse_turn_response(&raw_four, &[1]).expect("valid 4-card turn");
    assert_eq!(parsed.suggested_actions.len(), MAXIMUM_SUGGESTED_CHOICES);
    let ask = asking_from_turn(&parsed, None);
    assert_eq!(ask.cards.len(), MAXIMUM_SUGGESTED_CHOICES);

    // 3. Free Roam opening, forged world opening, and fallback opening keep all labels <= 4 words
    //    and never emit generic filler.
    let banned = [
        "look around",
        "take a closer look",
        "survey the surroundings",
        "survey the scene",
        "ask about local news",
        "check the local notices",
        "stroll the market lane",
        "keep watch",
    ];
    let free_roam = opening::free_roam_opening(&["Aria".to_owned()]);
    let fallback_open = opening::fallback_opening_ask("Salt-Bone Harbor");
    let forged_world = engine_v2::deterministic_grounded_wonder_world(
        None,
        &[],
        &df_narrative::engine::NarrativeEngineConfig::default(),
        None,
    );
    let forged_open = opening::forged_world_opening(&forged_world, "Salt-Rib Pier");
    for (name, cards) in [
        ("free_roam_opening", &free_roam.asking.cards),
        ("fallback_opening_ask", &fallback_open.cards),
        ("forged_world_opening", &forged_open.asking.cards),
    ] {
        assert!(
            (3..=MAXIMUM_SUGGESTED_CHOICES).contains(&cards.len()),
            "{name} should emit 3..=4 cards, got {}",
            cards.len()
        );
        for card in cards {
            let words = card.label.split_whitespace().count();
            assert!(
                words <= MAXIMUM_LABEL_WORDS,
                "{name} label '{}' has {words} words (max {MAXIMUM_LABEL_WORDS})",
                card.label
            );
            let lower = card.label.to_ascii_lowercase();
            assert!(
                !banned.iter().any(|b| lower == *b),
                "{name} emitted banned generic label '{}'",
                card.label
            );
        }
    }

    // 4. Pass-1 turn facts include card anti-repetition history keys.
    let state = DmLoopState {
        adventure_title: "Test Harbor".to_owned(),
        adventure_mode: AdventureMode::FreeRoam,
        current_location: "Salt-Rib Pier".to_owned(),
        total_scenes: 1,
        scene_index: 1,
        turn_number: 1,
        turns_since_last_plate: 0,
        recent_rolls: Vec::new(),
        scene_npcs: Vec::new(),
        witnessed_beats: Vec::new(),
        story_leads: Vec::new(),
        last_camera_shot: None,
        last_music_mood: MusicMood::Exploration,
        last_npc_speaker: None,
        last_activity_at: std::time::Instant::now(),
        last_clock_refresh_at: None,
        active_tv_speech_until: None,
        hero_visual_conditions: std::collections::BTreeMap::new(),
        npc_visual_conditions: std::collections::BTreeMap::new(),
        npc_voice_aliases: std::collections::BTreeMap::new(),
        active_timed_spells: Vec::new(),
    };
    let action = IncomingAction {
        seat: 1,
        kind: "answer",
        text: "I check the pier.".to_owned(),
        target: None,
        travel_place_id: None,
    };
    let turn_facts = build_turn_facts(
        &state,
        TurnFactsContext {
            constraints: &SessionZeroConstraints::default(),
            party: &[],
            transcript: &[],
            action: &action,
            actor_name: "Aria",
            atlas_context: "",
            current_room: serde_json::Value::Null,
        },
    );
    assert!(turn_facts.get("previous_suggested_labels").is_some());
    assert!(turn_facts.get("recent_card_leading_verbs").is_some());
    assert!(turn_facts.get("recent_card_opening_stems").is_some());
}
