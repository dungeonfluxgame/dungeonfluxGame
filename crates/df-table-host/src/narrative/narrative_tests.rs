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
    audio_bytes: Vec<u8>,
}

impl CountingTtsPort {
    fn new(audio_bytes: Vec<u8>) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            audio_bytes,
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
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

    fn synthesize(&self, _call: SynthesisCall) -> PortFuture<'_, Result<Synthesis, SpeechError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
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

struct RecordingImageBackend {
    prompts: Mutex<Vec<String>>,
    png: Vec<u8>,
}

impl RecordingImageBackend {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            prompts: Mutex::new(Vec::new()),
            png: valid_16x9_png(),
        })
    }

    fn prompts(&self) -> Vec<String> {
        self.prompts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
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
        self.prompts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request.text.clone());
        Box::pin(async move {
            Ok(GeneratedImage {
                bytes: png,
                mime: "image/png".to_owned(),
                width_px: 16,
                height_px: 9,
                sha256_hex: "00".repeat(32),
                duration: Duration::from_millis(5),
                input_tokens: None,
                output_tokens: None,
                cleanup: None,
            })
        })
    }
}

fn valid_16x9_png() -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 16, 9);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    writer
        .write_image_data(&vec![120_u8; 16 * 9 * 3])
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
    std::fs::write(media.join("tv-lobby-hall.png"), valid_16x9_png()).unwrap();
    std::fs::write(
        assets.join("voices.json"),
        r#"{"default":"voice-narrator","voices":{}}"#,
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
                "location": "Old Lantern Alley",
                "prompt_for_party": "Do you break the seal or chase the courier down the alley?",
                "render_scene_plate": true,
                "scene_visual_prompt": "Rain-slicked cobblestone alley lit by iron wall \
                                        lanterns, a wax-sealed letter lying on a stone step, \
                                        shadowy figure turning a corner",
                "roll_request": {
                    "seat": 1,
                    "label": "Spot where the courier fled",
                    "ability_or_skill": "Perception",
                    "dc": 12
                }
            }))),
            TextReceipt::from(TextOutcome::Answered(json!({
                "narration": "You crack the red wax and read a crisp map leading toward \
                              the river lockhouse.",
                "speaker": "Storyteller",
                "location": "Old Lantern Alley",
                "prompt_for_party": "Will you head for the river lockhouse right away?",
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
            .is_some_and(|note| note.contains("Perception") && note.contains("DC 12")),
        "roll_request must surface clearly on the Ask note: {:?}",
        ask_2.note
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
        "location": "Wayfarer's Rest",
        "prompt_for_party": "What do you do next?",
        "render_scene_plate": false,
        "scene_visual_prompt": "ignored when false",
        "roll_request": null
    });
    let parsed = parse_turn_response(&valid, &[1]).expect("valid turn");
    assert!(parsed.scene_visual_prompt.is_empty());

    let bad_dc = json!({
        "narration": "You leap toward the ledge.",
        "speaker": "Storyteller",
        "location": "Quarry Rim",
        "prompt_for_party": "Hold tight!",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": {
            "seat": 1,
            "label": "Grab the ledge",
            "ability_or_skill": "Athletics",
            "dc": 99
        }
    });
    assert!(parse_turn_response(&bad_dc, &[1]).is_err());

    let bad_seat = json!({
        "narration": "You leap toward the ledge.",
        "speaker": "Storyteller",
        "location": "Quarry Rim",
        "prompt_for_party": "Hold tight!",
        "render_scene_plate": false,
        "scene_visual_prompt": "",
        "roll_request": {
            "seat": 4,
            "label": "Grab the ledge",
            "ability_or_skill": "Athletics",
            "dc": 15
        }
    });
    assert!(parse_turn_response(&bad_seat, &[1]).is_err());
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
