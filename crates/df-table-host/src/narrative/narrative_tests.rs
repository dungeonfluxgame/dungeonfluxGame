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

use super::turn_loop::{INSUFFICIENT_POOL_NOTICE, parse_turn_response, storyteller_turn_schema};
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
                "location": "Old Lantern Alley",
                "prompt_for_party": "Do you break the seal or chase the courier down the alley?",
                "music_mood": "mystery",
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
                }
            }))),
            TextReceipt::from(TextOutcome::Answered(json!({
                "narration": "You crack the red wax and read a crisp map leading toward \
                              the river lockhouse.",
                "speaker": "Storyteller",
                "speaker_kind": "storyteller",
                "npc_speech": null,
                "location": "Old Lantern Alley",
                "prompt_for_party": "Will you head for the river lockhouse right away?",
                "music_mood": "exploration",
                "render_scene_plate": false,
                "scene_visual_prompt": "",
                "roll_request": null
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
    assert_eq!(calls.load(Ordering::SeqCst), 2);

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
        "location": "Wayfarer's Rest",
        "prompt_for_party": "What do you do next?",
        "music_mood": "calm",
        "render_scene_plate": false,
        "scene_visual_prompt": "ignored when false",
        "roll_request": null
    });
    let parsed = parse_turn_response(&valid, &[1]).expect("valid turn");
    assert!(parsed.scene_visual_prompt.is_empty());

    let bad_dc = json!({
        "narration": "You leap toward the ledge.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "location": "Quarry Rim",
        "prompt_for_party": "Hold tight!",
        "music_mood": "tension",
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
        }
    });
    assert!(parse_turn_response(&bad_dc, &[1]).is_err());

    let bad_seat = json!({
        "narration": "You leap toward the ledge.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "location": "Quarry Rim",
        "prompt_for_party": "Hold tight!",
        "music_mood": "tension",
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
        }
    });
    assert!(parse_turn_response(&bad_seat, &[1]).is_err());

    let missing_skill = json!({
        "narration": "You listen at the door.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "location": "Cellar Stair",
        "prompt_for_party": "What do you hear?",
        "music_mood": "mystery",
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
        }
    });
    assert!(parse_turn_response(&missing_skill, &[1]).is_err());

    let valid_attack = json!({
        "narration": "You lunge at the brigand with steel drawn.",
        "speaker": "Storyteller",
        "speaker_kind": "storyteller",
        "npc_speech": null,
        "location": "Bridge Tollhouse",
        "prompt_for_party": "Press the advantage?",
        "music_mood": "combat_start",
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
        }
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
            location: "Lantern Crossroads".to_owned(),
            prompt: prompt_1,
            heroes: heroes.clone(),
            continuity_base: None,
        },
    );
    tokio::time::sleep(Duration::from_millis(10)).await;
    let prompt_2 = scene_plate::build_turn_plate_prompt(
        "Old Lantern Alley",
        "Wet stones beneath iron lamps.",
        &heroes,
        false,
    );
    scene_plate::spawn_scene_plate_render(
        Arc::clone(&app),
        Arc::clone(&slot),
        scene_plate::PlateRenderSpec {
            kind: "turn",
            title_indicator: scene_plate::UPDATING_SCENE_TITLE,
            location: "Old Lantern Alley".to_owned(),
            prompt: prompt_2,
            heroes: heroes.clone(),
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
                )
            },
            "location": "Wayfarer's Rest",
            "prompt_for_party": "How do you answer Old Garrick?",
            "music_mood": "mystery",
            "render_scene_plate": false,
            "scene_visual_prompt": "",
            "roll_request": null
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
    // Opening (narrator) + Turn 1 narration (narrator) + Turn 1 NPC speech (distinct NPC voice).
    assert_eq!(voices.len(), 3, "expected 3 TTS calls, got {voices:?}");
    assert_eq!(voices[0], "onwK4e9ZLuTAKqWW03F9");
    assert_eq!(voices[1], "onwK4e9ZLuTAKqWW03F9");
    assert_ne!(
        voices[2], "onwK4e9ZLuTAKqWW03F9",
        "NPC must speak in a distinct non-narrator voice"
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
