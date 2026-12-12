//! Tests of the speech feature: its routes, its refusals, its stores, its audit lines and its
//! command line, over a fake supplier that never touches the network.
//!
//! TODO(DEV-12): a real-supplier fixture test of `ElevenLabsPort` over a loopback server (the
//! `df-providers` contract tests cover the adapter itself), a concurrent-eviction test, a test of
//! the oversized voices file, and the `Debug` redaction tests of `Transcript` and `SpeakRequest`.

use std::sync::Arc;

use axum::http::{HeaderMap, HeaderValue, StatusCode, header::CONTENT_TYPE};
use serde::de::DeserializeOwned;

use df_content::persona::PersonaError as ContentError;
use df_playground::controls::ControlsChange;

use super::cli::{SpeechCommand, pcm_of_file};
use super::clips::{clip_number, evict_clips, list_clips};
use super::fixtures::{FAKE_HEARD, FAKE_MP3, FakePort, speech_over};
use super::limits::{AUDIO_CONTENT_TYPE, KEY_VARIABLES};
use super::request::{
    ClipCause, ClipPlayed, ClipRow, ClipsCleared, MissingSetting, QueryCause, SpeechError,
    SpeechErrorKind, SpeechFeature, SpeechProviderCause, SpeechReply, SpeechStatus, Transcript,
    VoiceCause, VoiceChanged, Voiced, VoicesCause,
};
use super::routes::{check_content_type, path, router_with};
use super::voices::{VOICES_FILE, VoiceBook, VoiceSource, change_voice};
use crate::client::{self, Response};
use crate::command::{Command, CommandError, split_words};
use crate::dev_http::{BodyCause, BodyError, DevReply, RouteError};
use crate::io_cause::IoCause;
use crate::playground::PlaygroundChangeError;
use crate::test_support::{Running, STARTER_FILES, start};

const FIXTURE: &str = concat!(
    r#"{"name": "Roadside inn", "description": "A fire, a table, four travellers.", "#,
    r#""tv": {"place": "Here", "status": {"kind": "ok"}, "elements": [], "#,
    r#""backdrop": {"media": "plate.png", "caption": null}}, "#,
    r#""phone": {"hero": "Pip", "status": {"kind": "ok"}}}"#
);
const VOICES: &str =
    r#"{"default": "voice-default-id", "voices": {"innkeeper": "voice-marta-id"}}"#;
/// A second of silence: 16 000 samples of 16 bits.
const ONE_SECOND: usize = 32_000;

struct SpeechHost {
    running: Running,
    port: u16,
    fake: Arc<FakePort>,
}

async fn speech_host(fake: FakePort) -> SpeechHost {
    let running = start(&STARTER_FILES).await;
    running.write_asset("media/plate.png", "plate.png");
    running.write_asset("fixtures/one.json", FIXTURE);
    running.write_asset("voices.json", VOICES);
    running.switch_speech_on();
    let fake = Arc::new(fake);
    let app = router_with(speech_over(&running.state, &fake));
    let listener = crate::server::bind(0).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        // The server runs until the test's runtime stops; its end is the test's end.
        let _ = axum::serve(listener, app).await;
    });
    SpeechHost {
        running,
        port,
        fake,
    }
}

impl SpeechHost {
    fn lines(&self) -> Vec<String> {
        self.running
            .state
            .log()
            .after_sequence(0, usize::MAX)
            .into_iter()
            .map(|line| line.text)
            .filter(|text| text.starts_with("SPEECH"))
            .collect()
    }

    async fn transcribe(&self, content_type: &str, body: &[u8], query: &str) -> Response {
        let address = format!("{}{query}", path::SPEECH_TRANSCRIBE);
        client::post_bytes(self.port, &address, content_type, body)
            .await
            .unwrap()
    }

    async fn speak(&self, body: &str) -> SpeechReply<ClipPlayed> {
        let answer = client::post_json(self.port, path::SPEECH_SPEAK, body)
            .await
            .unwrap();
        reply_of(&answer)
    }
}

fn reply_of<T: DeserializeOwned>(response: &Response) -> SpeechReply<T> {
    serde_json::from_str(&response.body).unwrap()
}

fn done<T: std::fmt::Debug>(reply: SpeechReply<T>) -> T {
    match reply {
        DevReply::Done { value } => value,
        DevReply::Rejected { error, message } => panic!("refused: {error:?} {message}"),
    }
}

fn refused<T: std::fmt::Debug>(reply: SpeechReply<T>) -> SpeechError {
    match reply {
        DevReply::Rejected { error, .. } => error,
        DevReply::Done { value } => panic!("done: {value:?}"),
    }
}

fn words(text: &str) -> Vec<String> {
    split_words(text).unwrap()
}

#[tokio::test]
async fn the_status_says_whether_it_is_configured_and_lists_the_voices_and_limits() {
    let host = speech_host(FakePort::answering()).await;
    let answer = client::get(host.port, path::SPEECH_STATUS).await.unwrap();
    let status: SpeechStatus = done(reply_of(&answer));
    assert!(status.configured);
    assert_eq!(status.missing, None);
    assert_eq!(status.default_voice.as_deref(), Some("voice-default-id"));
    assert_eq!(status.voices.len(), 1);
    assert_eq!(status.voices[0].character, "innkeeper");
    assert_eq!(status.clips_kept, 0);
    assert_eq!(status.limits.minimum_audio_ms, 100);
    assert_eq!(status.limits.maximum_audio_ms, 60_000);

    let host = speech_host(FakePort::unconfigured()).await;
    let answer = client::get(host.port, path::SPEECH_STATUS).await.unwrap();
    let status: SpeechStatus = done(reply_of(&answer));
    assert!(!status.configured);
    assert_eq!(status.missing, Some(MissingSetting::SpeechKey));
}

#[tokio::test]
async fn a_recording_is_transcribed_and_neither_the_audio_nor_the_words_reach_a_log() {
    let host = speech_host(FakePort::answering()).await;
    let answer = host
        .transcribe(
            AUDIO_CONTENT_TYPE,
            &vec![0; ONE_SECOND],
            "?terms=Marta%20Venn&terms=Ember",
        )
        .await;
    assert_eq!(answer.status, StatusCode::OK);
    let transcript: Transcript = done(reply_of(&answer));
    assert_eq!(transcript.text, FAKE_HEARD);
    assert_eq!(transcript.language, "eng");
    assert_eq!(transcript.audio_ms, 1000);
    let heard = host.fake.heard();
    assert_eq!(heard.len(), 1);
    assert_eq!(heard[0].pcm_bytes, ONE_SECOND);
    assert_eq!(heard[0].key_terms, ["Marta Venn", "Ember"]);
    let lines = host.lines().join("\n");
    assert!(lines.contains("SPEECH transcribed audio_ms=1000 duration_ms="));
    assert!(lines.contains("words=5 terms=2"));
    let everything: Vec<String> = host
        .running
        .state
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .map(|line| line.text)
        .collect();
    assert!(
        everything.iter().all(|line| !line.contains("night")),
        "no line holds the transcript"
    );
}

#[tokio::test]
async fn a_transcription_without_terms_is_biased_toward_nothing_when_no_scene_names_exist() {
    let host = speech_host(FakePort::answering()).await;
    let answer = host
        .transcribe(AUDIO_CONTENT_TYPE, &vec![0; ONE_SECOND], "")
        .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(host.fake.heard()[0].key_terms, Vec::<String>::new());
    assert!(
        host.lines()
            .iter()
            .any(|line| line.starts_with("SPEECH key_terms_unavailable error=")),
        "the missing names are recorded, not swallowed"
    );
}

#[tokio::test]
async fn a_transcription_falls_back_to_seated_heroes_room_npcs_and_place_when_layout_is_not_ready()
{
    let host = speech_host(FakePort::answering()).await;
    // Show a fixture whose backdrop plate has no SAM3 `.layout.json` yet (`no_layout`).
    crate::playground::go_fixture(&host.running.state, "one.json")
        .await
        .unwrap();
    {
        let mut open = host.running.state.seats().open().await.unwrap();
        let key = crate::seat::key::KeyHash::of("test-seat-key-fallback");
        open.books()
            .seat(&key, 1, crate::seat::book::Holder::Guest, "Bramwell", 1);
        open.save(crate::seat::book::Book::Seats).await.unwrap();
    }
    let mut atlas = crate::world::atlas::WorldAtlas::seed_free_roam();
    let current_id = atlas.party_location.clone();
    atlas
        .set_place_npcs(
            &current_id,
            vec![crate::world::atlas::AtlasNpc {
                name: "Marta Venn".to_owned(),
                look: "Apron stained with hearth soot".to_owned(),
                voice_gender: Some("female".to_owned()),
                voice_age: Some("adult".to_owned()),
                portrait_media: None,
                visual_condition: None,
            }],
        )
        .unwrap();
    let place_name = atlas.current_node().unwrap().name.clone();
    host.running.state.narrative().set_atlas(atlas);

    let answer = host
        .transcribe(AUDIO_CONTENT_TYPE, &vec![0; ONE_SECOND], "")
        .await;
    assert_eq!(answer.status, StatusCode::OK);
    let terms = &host.fake.heard()[0].key_terms;
    assert!(
        terms.contains(&"Bramwell".to_owned()),
        "expected seated hero in key terms: {terms:?}"
    );
    assert!(
        terms.contains(&"Marta Venn".to_owned()),
        "expected room NPC in key terms: {terms:?}"
    );
    assert!(
        terms.contains(&place_name),
        "expected current place name in key terms: {terms:?}"
    );
    assert!(
        !host
            .lines()
            .iter()
            .any(|line| line.starts_with("SPEECH key_terms_unavailable")),
        "fallback should prevent key_terms_unavailable warning: {:?}",
        host.lines()
    );
    assert!(
        host.lines()
            .iter()
            .any(|line| line.starts_with("SPEECH key_terms_fallback cause=no_layout terms=")),
        "fallback should emit observable audit line: {:?}",
        host.lines()
    );
}

#[tokio::test]
async fn free_roam_shown_cast_merges_cast_and_place_without_personas() {
    use df_scene_layout::{PictureBinding, RegionGeometry, SceneLayout, SceneRegion};

    let host = speech_host(FakePort::answering()).await;
    // Free Roam fixture using an internal fixture filename and a SAM3 layout, with zero
    // `personas/*.json` files on disk.
    let free_roam_fixture = concat!(
        r#"{"name": "painters_day", "description": "Free Roam scene.", "#,
        r#""tv": {"place": "", "status": {"kind": "ok"}, "elements": [], "#,
        r#""backdrop": {"media": "plate.png", "caption": null}}, "#,
        r#""phone": {"hero": "Bram Ironheart", "status": {"kind": "ok"}}}"#
    );
    host.running
        .write_asset("fixtures/painters_day.json", free_roam_fixture);
    let binding = PictureBinding {
        name: "plate.png".to_owned(),
        sha256: df_imagery::oneshot_segment::picture_sha256(b"plate.png"),
        width_px: 100,
        height_px: 50,
    };
    let geometry = RegionGeometry {
        left_permille: 300,
        top_permille: 200,
        right_permille: 600,
        bottom_permille: 1000,
        head_x_permille: 450,
        head_y_permille: 200,
    };
    let anchored = SceneRegion::new(df_scene_layout::region_id(b"orrin_pike"), geometry, 900)
        .unwrap()
        .with_label(Some("orrin_pike".to_owned()));
    let layout = SceneLayout::new(binding, "sam-3.1", "person", vec![anchored]);
    host.running.write_asset(
        "layouts/plate.png.layout.json",
        &serde_json::to_string(&layout).unwrap(),
    );
    crate::playground::go_fixture(&host.running.state, "painters_day.json")
        .await
        .unwrap();

    // Seat three Free Roam heroes.
    {
        let mut open = host.running.state.seats().open().await.unwrap();
        for (seat, label, name) in [
            (1, "seat-key-1", "Bram Ironheart"),
            (2, "seat-key-2", "Silvain"),
            (3, "seat-key-3", "Adolferu Hiteru"),
        ] {
            let key = crate::seat::key::KeyHash::of(label);
            open.books()
                .seat(&key, seat, crate::seat::book::Holder::Guest, name, 1);
        }
        open.save(crate::seat::book::Book::Seats).await.unwrap();
    }

    // Populate Free Roam Atlas with NPCs (including a case-duplicate) and a real place name.
    let mut atlas = crate::world::atlas::WorldAtlas::seed_free_roam();
    let current_id = atlas.party_location.clone();
    atlas
        .set_place_npcs(
            &current_id,
            vec![
                crate::world::atlas::AtlasNpc {
                    name: "Orrin Pike".to_owned(),
                    look: "Grey-bearded carpenter".to_owned(),
                    voice_gender: Some("male".to_owned()),
                    voice_age: Some("elder".to_owned()),
                    portrait_media: None,
                    visual_condition: None,
                },
                crate::world::atlas::AtlasNpc {
                    name: "Nell Bracken".to_owned(),
                    look: "Ink-stained mapmaker".to_owned(),
                    voice_gender: Some("female".to_owned()),
                    voice_age: Some("adult".to_owned()),
                    portrait_media: None,
                    visual_condition: None,
                },
                crate::world::atlas::AtlasNpc {
                    name: "orrin pike".to_owned(),
                    look: "Duplicate casing check".to_owned(),
                    voice_gender: Some("male".to_owned()),
                    voice_age: Some("elder".to_owned()),
                    portrait_media: None,
                    visual_condition: None,
                },
            ],
        )
        .unwrap();
    let place_name = atlas.current_node().unwrap().name.clone();
    host.running.state.narrative().set_atlas(atlas);

    let answer = host
        .transcribe(AUDIO_CONTENT_TYPE, &vec![0; ONE_SECOND], "")
        .await;
    assert_eq!(answer.status, StatusCode::OK);

    let terms = &host.fake.heard()[0].key_terms;
    assert!(
        terms.len() >= 6,
        "Free Roam STT must include seated heroes, active NPCs, and place name (got {terms:?})"
    );
    for expected in [
        "Bram Ironheart",
        "Silvain",
        "Adolferu Hiteru",
        "Orrin Pike",
        "Nell Bracken",
        place_name.as_str(),
    ] {
        assert!(
            terms.iter().any(|term| term == expected),
            "expected {expected:?} in key terms: {terms:?}"
        );
    }
    assert!(
        !terms.iter().any(|term| term == "painters_day"),
        "internal fixture name must be stripped when a real Atlas place name is present: {terms:?}"
    );
    assert_eq!(
        terms
            .iter()
            .filter(|term| term.eq_ignore_ascii_case("orrin pike"))
            .count(),
        1,
        "key terms must deduplicate case-insensitively: {terms:?}"
    );
}

#[tokio::test]
async fn a_recording_that_is_not_declared_or_not_sized_right_is_refused_before_the_supplier() {
    let host = speech_host(FakePort::answering()).await;
    let cases: [(&str, usize, SpeechError); 6] = [
        ("audio/wav", ONE_SECOND, SpeechError::UnsupportedContentType),
        (
            "application/json",
            ONE_SECOND,
            SpeechError::UnsupportedContentType,
        ),
        (AUDIO_CONTENT_TYPE, 0, SpeechError::AudioEmpty),
        (AUDIO_CONTENT_TYPE, 3_201, SpeechError::AudioMisaligned),
        (
            AUDIO_CONTENT_TYPE,
            3_198,
            SpeechError::AudioTooShort {
                audio_ms: 99,
                minimum_ms: 100,
            },
        ),
        (
            AUDIO_CONTENT_TYPE,
            1_920_064,
            SpeechError::AudioTooLong {
                audio_ms: 60_002,
                maximum_ms: 60_000,
            },
        ),
    ];
    for (content_type, bytes, expected) in cases {
        let answer = host.transcribe(content_type, &vec![0; bytes], "").await;
        let error = refused::<Transcript>(reply_of(&answer));
        assert_eq!(error, expected, "{content_type} {bytes}");
        assert_eq!(answer.status, error.status());
    }
    assert!(host.fake.heard().is_empty(), "nothing reached the supplier");
}

#[tokio::test]
async fn a_transcription_refuses_unknown_query_keys_bad_terms_and_an_unset_service() {
    let host = speech_host(FakePort::answering()).await;
    let cases = [
        ("?language=fr", QueryCause::UnknownKey),
        ("?terms=%3Cscript%3E", QueryCause::InvalidTermCharacters),
        ("?terms=", QueryCause::BlankTerm),
        (
            "?terms=one%20two%20three%20four%20five%20six",
            QueryCause::WordyTerm,
        ),
    ];
    for (query, cause) in cases {
        let answer = host
            .transcribe(AUDIO_CONTENT_TYPE, &vec![0; ONE_SECOND], query)
            .await;
        assert_eq!(
            refused::<Transcript>(reply_of(&answer)),
            SpeechError::InvalidTerms { cause },
            "{query}"
        );
    }
    let unset = speech_host(FakePort::unconfigured()).await;
    let answer = unset
        .transcribe(AUDIO_CONTENT_TYPE, &vec![0; ONE_SECOND], "")
        .await;
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        refused::<Transcript>(reply_of(&answer)),
        SpeechError::NotConfigured {
            missing: MissingSetting::SpeechKey
        }
    );
    assert!(
        unset
            .lines()
            .contains(&"SPEECH refused verb=transcribe error=not_configured".to_owned())
    );
}

#[test]
fn the_content_type_must_be_audio_l16_at_16_khz_mono_in_any_case() {
    let check = |text: &str| {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_str(text).unwrap());
        check_content_type(&headers)
    };
    assert_eq!(check("audio/L16;rate=16000"), Ok(()));
    assert_eq!(check("Audio/L16; rate=16000; channels=1"), Ok(()));
    assert!(check("audio/L16;rate=44100").is_err());
    assert!(check("audio/L16").is_err());
    assert!(check("audio/L16;rate=16000;channels=2").is_err());
    assert!(check_content_type(&HeaderMap::new()).is_err());
}

#[tokio::test]
async fn speaking_voices_the_text_keeps_a_clip_and_cues_it_once_with_a_line_that_has_no_text() {
    let host = speech_host(FakePort::answering()).await;
    let played = done(
        host.speak(
            r#"{"text": "Welcome to the Ember Roads inn, love.", "character": "innkeeper"}"#,
        )
        .await,
    );
    assert!(clip_number(&played.clip).is_some(), "a clip the host made");
    assert_eq!(played.bytes, u64::try_from(FAKE_MP3.len()).unwrap());
    assert_eq!(played.voice_profile, "eleven_flash_v2_5/character");
    assert_eq!(host.fake.voices(), ["voice-marta-id"]);
    let kept = host
        .running
        .playground_path(&format!("assets/media/{}", played.clip));
    assert_eq!(std::fs::read(kept).unwrap(), FAKE_MP3);
    let scene = host.running.state.playground().snapshot().scene;
    assert_eq!(scene.cue_count, 1);
    assert_eq!(scene.cues.last().unwrap().media, played.clip);
    let second = done(host.speak(r#"{"text": "Another."}"#).await);
    assert_ne!(second.clip, played.clip, "a line voiced twice is two clips");
    assert_eq!(second.voice_profile, "eleven_flash_v2_5/default");
    assert_eq!(host.fake.voices(), ["voice-marta-id", "voice-default-id"]);
    let overridden = done(
        host.speak(r#"{"text": "Third.", "voice": "explicit-id"}"#)
            .await,
    );
    assert_eq!(overridden.voice_profile, "eleven_flash_v2_5/override");
    let lines = host.lines().join("\n");
    assert!(lines.contains(&format!("SPEECH synthesized clip={} bytes=", played.clip)));
    assert!(lines.contains("profile=eleven_flash_v2_5/character"));
    for secret in [
        "Welcome",
        "Ember Roads",
        "voice-marta-id",
        "voice-default-id",
        "explicit-id",
    ] {
        assert!(!lines.contains(secret), "{secret} reached an audit line");
    }
}

#[tokio::test]
async fn speaking_refuses_blank_or_oversized_text_bad_voices_and_a_missing_voice() {
    let host = speech_host(FakePort::answering()).await;
    let long = "a".repeat(4097);
    let cases = [
        (r#"{"text": "  "}"#.to_owned(), SpeechError::TextBlank),
        (
            format!(r#"{{"text": "{long}"}}"#),
            SpeechError::TextTooLong {
                characters: 4097,
                maximum: 4096,
            },
        ),
        (
            r#"{"text": "x", "voice": "has space"}"#.to_owned(),
            SpeechError::InvalidVoice {
                cause: VoiceCause::InvalidCharacters,
            },
        ),
    ];
    for (body, expected) in cases {
        assert_eq!(refused(host.speak(&body).await), expected);
    }
    assert!(matches!(
        refused(
            host.speak(r#"{"text": "x", "character": "bad name"}"#)
                .await
        ),
        SpeechError::InvalidCharacter { .. }
    ));
    assert!(matches!(
        refused(host.speak(r#"{"text": "x", "unknown": 1}"#).await),
        SpeechError::InvalidBody(_)
    ));
    assert!(
        host.fake.voices().is_empty(),
        "nothing reached the supplier"
    );
    host.running.write_asset("voices.json", "{}");
    assert_eq!(
        refused(host.speak(r#"{"text": "x", "character": "elf"}"#).await),
        SpeechError::NoVoice {
            character: Some("elf".to_owned())
        }
    );
}

#[tokio::test]
async fn a_call_of_a_feature_that_is_switched_off_is_refused_before_the_supplier() {
    let host = speech_host(FakePort::answering()).await;
    let switch = |change: ControlsChange| {
        host.running
            .state
            .playground()
            .change_all(vec![change], &[], 0, |_| {})
            .expect("applies");
    };
    switch(ControlsChange::Stt(false));
    let answer = host
        .transcribe(AUDIO_CONTENT_TYPE, &vec![0; ONE_SECOND], "")
        .await;
    assert_eq!(
        refused(reply_of::<Transcript>(&answer)),
        SpeechError::Disabled {
            feature: SpeechFeature::Stt
        }
    );
    assert_eq!(answer.status, StatusCode::CONFLICT);
    // Speaking is a different switch, still on.
    done(
        host.speak(r#"{"text": "Welcome.", "character": "innkeeper"}"#)
            .await,
    );
    switch(ControlsChange::Tts(false));
    let refusal = refused(
        host.speak(r#"{"text": "Welcome.", "character": "innkeeper"}"#)
            .await,
    );
    assert_eq!(
        refusal,
        SpeechError::Disabled {
            feature: SpeechFeature::Tts
        }
    );
    // The one voice call is the speak made while text to speech was on.
    assert_eq!(host.fake.voices().len(), 1, "no voice call while it is off");
    assert!(
        host.fake.heard().is_empty(),
        "no transcription call while it is off"
    );
    switch(ControlsChange::Stt(true));
    done(reply_of::<Transcript>(
        &host
            .transcribe(AUDIO_CONTENT_TYPE, &vec![0; ONE_SECOND], "")
            .await,
    ));
}

#[tokio::test]
async fn a_host_whose_switches_were_never_touched_sends_nothing_to_the_supplier() {
    let running = start(&STARTER_FILES).await;
    running.write_asset("voices.json", VOICES);
    let fake = Arc::new(FakePort::answering());
    let speech = speech_over(&running.state, &fake);

    let voiced = speech.voice_line("innkeeper", "Welcome.").await;
    assert!(
        matches!(
            voiced,
            Voiced::Failed {
                error: SpeechError::Disabled {
                    feature: SpeechFeature::Tts
                }
            }
        ),
        "a line is shown as text only while TTS is off"
    );
    let heard = speech.transcribe(vec![0; ONE_SECOND], Vec::new()).await;
    assert!(matches!(
        heard,
        Err(SpeechError::Disabled {
            feature: SpeechFeature::Stt
        })
    ));
    assert!(fake.voices().is_empty(), "no voice call was made");
    assert!(fake.heard().is_empty(), "no transcription call was made");
    let lines: Vec<String> = running
        .state
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .map(|line| line.text)
        .collect();
    assert!(
        lines
            .iter()
            .any(|line| line == "SPEECH line_unvoiced character=innkeeper error=disabled"),
        "{lines:?}"
    );
}

#[tokio::test]
async fn a_failing_supplier_is_a_typed_error_with_its_time_and_keeps_no_clip() {
    let host = speech_host(FakePort::failing(SpeechProviderCause::Capacity)).await;
    let error = refused(host.speak(r#"{"text": "x"}"#).await);
    assert_eq!(
        error,
        SpeechError::Provider {
            cause: SpeechProviderCause::Capacity
        }
    );
    assert_eq!(error.key(), "capacity");
    let lines = host.lines();
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("SPEECH failed verb=speak error=capacity duration_ms="))
    );
    assert!(
        !host
            .running
            .playground_path("assets/media/voice-1.mp3")
            .exists()
    );
}

#[test]
fn eviction_removes_the_oldest_voice_clips_and_nothing_else() {
    let directory = tempfile::TempDir::new().unwrap();
    for name in [
        "voice-1.mp3",
        "voice-2.mp3",
        "voice-10.mp3",
        "voice-x.mp3",
        "voice-4.wav",
        "voice-3.ogg",
        "voice-.mp3",
        "my-voice-4.mp3",
        "narration.mp3",
        "plate.png",
    ] {
        std::fs::write(directory.path().join(name), b"x").unwrap();
    }
    assert_eq!(clip_number("voice-10.mp3"), Some(10));
    assert_eq!(clip_number("voice-4.wav"), Some(4));
    assert_eq!(clip_number("voice-x.mp3"), None);
    let names = |directory: &std::path::Path| -> Vec<String> {
        list_clips(directory)
            .unwrap()
            .into_iter()
            .map(|(_, clip): (u64, ClipRow)| clip.name)
            .collect()
    };
    assert_eq!(
        names(directory.path()),
        ["voice-1.mp3", "voice-2.mp3", "voice-4.wav", "voice-10.mp3"]
    );
    assert_eq!(evict_clips(directory.path(), 1).unwrap(), 3);
    assert_eq!(names(directory.path()), ["voice-10.mp3"]);
    for kept in [
        "voice-x.mp3",
        "voice-3.ogg",
        "voice-.mp3",
        "my-voice-4.mp3",
        "narration.mp3",
        "plate.png",
    ] {
        assert!(directory.path().join(kept).exists(), "{kept} was removed");
    }
    assert_eq!(evict_clips(directory.path(), 0).unwrap(), 1);
    assert_eq!(evict_clips(directory.path(), 0).unwrap(), 0);
}

#[tokio::test]
async fn the_clips_route_lists_the_hosts_clips_and_clear_removes_only_them() {
    let host = speech_host(FakePort::answering()).await;
    let one = done(host.speak(r#"{"text": "One."}"#).await);
    let two = done(host.speak(r#"{"text": "Two."}"#).await);
    let other = host.running.playground_path("assets/media/ambience.mp3");
    std::fs::write(&other, b"keep").unwrap();
    let answer = client::get(host.port, path::SPEECH_CLIPS).await.unwrap();
    let clips: Vec<ClipRow> = done(reply_of(&answer));
    assert_eq!(
        clips
            .iter()
            .map(|clip| clip.name.as_str())
            .collect::<Vec<_>>(),
        [one.clip.as_str(), two.clip.as_str()]
    );
    let answer = client::post_json(host.port, path::SPEECH_CLEAR, "")
        .await
        .unwrap();
    assert_eq!(done::<ClipsCleared>(reply_of(&answer)).removed, 2);
    assert!(other.exists());
    assert!(
        host.lines()
            .contains(&"SPEECH cleared removed=2".to_owned())
    );
}

#[test]
fn a_voice_is_set_cleared_and_resolved_from_a_file_written_whole() {
    let directory = tempfile::TempDir::new().unwrap();
    let file = directory.path().join(VOICES_FILE);
    let empty = VoiceBook::read(&file).unwrap();
    assert!(matches!(
        empty.resolve(Some("innkeeper"), None),
        Err(SpeechError::NoVoice { .. })
    ));
    let set: VoiceChanged = change_voice(&file, "innkeeper", Some("abc123")).unwrap();
    assert!(set.has_voice && set.changed);
    let again = change_voice(&file, "innkeeper", Some("abc123")).unwrap();
    assert!(!again.changed, "the same voice changes nothing");
    let book = VoiceBook::read(&file).unwrap();
    let voice = book.resolve(Some("innkeeper"), None).unwrap();
    assert_eq!(
        (voice.id.as_str(), voice.source),
        ("abc123", VoiceSource::Character)
    );
    assert_eq!(book.rows().len(), 1);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.ends_with("}\n") && !text.contains('\r'));
    let cleared = change_voice(&file, "innkeeper", None).unwrap();
    assert!(!cleared.has_voice && cleared.changed);
    assert!(!change_voice(&file, "innkeeper", None).unwrap().changed);
    assert!(change_voice(&file, "bad name", Some("x")).is_err());
    assert!(change_voice(&file, "elf", Some("")).is_err());
    std::fs::write(&file, r#"{"voices": {"elf": 7}}"#).unwrap();
    assert!(matches!(
        VoiceBook::read(&file),
        Err(SpeechError::VoicesInvalid {
            cause: VoicesCause::Malformed(BodyError {
                cause: BodyCause::Data,
                ..
            })
        })
    ));
    std::fs::write(&file, r#"{"voices": {"elf": "has space"}}"#).unwrap();
    assert_eq!(
        VoiceBook::read(&file).err(),
        Some(SpeechError::VoicesInvalid {
            cause: VoicesCause::InvalidVoiceId
        })
    );
}

#[test]
fn the_speech_grammar_reads_every_verb() {
    let read = |text: &str| match crate::command::parse(&words(text)) {
        Ok(Command::Speech(command)) => command,
        other => panic!("not a speech command: {other:?}"),
    };
    assert_eq!(read("speech"), SpeechCommand::Status);
    assert_eq!(read("speech status"), SpeechCommand::Status);
    assert_eq!(
        read("speech speak innkeeper Welcome, love."),
        SpeechCommand::Speak {
            character: Some("innkeeper".to_owned()),
            text: "Welcome, love.".to_owned()
        }
    );
    assert_eq!(
        read("speech speak - hello"),
        SpeechCommand::Speak {
            character: None,
            text: "hello".to_owned()
        }
    );
    assert_eq!(
        read("speech voice innkeeper abc"),
        SpeechCommand::Voice {
            character: "innkeeper".to_owned(),
            voice: Some("abc".to_owned())
        }
    );
    assert_eq!(
        read("speech voice innkeeper clear"),
        SpeechCommand::Voice {
            character: "innkeeper".to_owned(),
            voice: None
        }
    );
    assert_eq!(read("speech clips"), SpeechCommand::Clips);
    assert_eq!(read("speech clear"), SpeechCommand::Clear);
    assert!(matches!(
        read("speech transcribe a.wav"),
        SpeechCommand::Transcribe { .. }
    ));
    for bad in [
        "speech speak innkeeper",
        "speech speak",
        "speech transcribe",
        "speech voice innkeeper",
        "speech clips now",
        "speech mumble",
    ] {
        assert!(
            matches!(
                crate::command::parse(&words(bad)),
                Err(CommandError::Usage(_))
            ),
            "{bad}"
        );
    }
    assert!(matches!(
        crate::command::parse(&words("speech speak bad!name hello")),
        Err(CommandError::BadChoice { .. })
    ));
}

#[test]
fn a_wav_of_16_khz_mono_16_bit_pcm_gives_its_samples_and_any_other_is_refused() {
    let wav = |rate: u32, channels: u16, with_list: bool| {
        let mut bytes = b"RIFF\0\0\0\0WAVE".to_vec();
        if with_list {
            bytes.extend_from_slice(b"LIST\x05\0\0\0abcde\0");
        }
        bytes.extend_from_slice(b"fmt \x10\0\0\0");
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&channels.to_le_bytes());
        bytes.extend_from_slice(&rate.to_le_bytes());
        bytes.extend_from_slice(&(rate * 2).to_le_bytes());
        bytes.extend_from_slice(&2_u16.to_le_bytes());
        bytes.extend_from_slice(&16_u16.to_le_bytes());
        bytes.extend_from_slice(b"data\x04\0\0\0\x01\x02\x03\x04");
        bytes
    };
    assert_eq!(pcm_of_file(wav(16_000, 1, false)).unwrap(), [1, 2, 3, 4]);
    assert_eq!(pcm_of_file(wav(16_000, 1, true)).unwrap(), [1, 2, 3, 4]);
    assert_eq!(
        pcm_of_file(wav(44_100, 1, false)),
        Err(SpeechError::UnsupportedWav)
    );
    assert_eq!(
        pcm_of_file(wav(16_000, 2, false)),
        Err(SpeechError::UnsupportedWav)
    );
    assert_eq!(
        pcm_of_file(vec![9, 8, 7, 6]).unwrap(),
        [9, 8, 7, 6],
        "raw PCM is kept as is"
    );
}

#[tokio::test]
async fn the_running_servers_guard_lets_a_recording_reach_the_transcribe_handler() {
    let running = start(&STARTER_FILES).await;
    running.switch_speech_on();
    let sent = client::post_bytes(
        running.port,
        path::SPEECH_TRANSCRIBE,
        AUDIO_CONTENT_TYPE,
        &[0; 100],
    )
    .await
    .unwrap();
    assert_eq!(sent.status, StatusCode::BAD_REQUEST, "{}", sent.body);
    assert!(matches!(
        refused::<Transcript>(reply_of(&sent)),
        SpeechError::AudioTooShort { .. }
    ));
    let as_json = client::post_json(running.port, path::SPEECH_TRANSCRIBE, "{}")
        .await
        .unwrap();
    assert_eq!(as_json.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(as_json.body.contains("audio/L16"));
}

fn body_error() -> BodyError {
    BodyError {
        cause: BodyCause::Data,
        line: 1,
        column: 2,
        detail: "wrong shape".to_owned(),
    }
}

/// One of every refusal.
fn every_error() -> Vec<SpeechError> {
    vec![
        SpeechError::InvalidBody(body_error()),
        SpeechError::InvalidQuery(crate::dev_http::QueryError {
            detail: "x".to_owned(),
        }),
        SpeechError::InvalidTerms {
            cause: QueryCause::UnknownKey,
        },
        SpeechError::NotConfigured {
            missing: MissingSetting::SpeechKey,
        },
        SpeechError::UnsupportedContentType,
        SpeechError::UnsupportedWav,
        SpeechError::AudioEmpty,
        SpeechError::AudioMisaligned,
        SpeechError::AudioTooShort {
            audio_ms: 1,
            minimum_ms: 100,
        },
        SpeechError::AudioTooLong {
            audio_ms: 70_000,
            maximum_ms: 60_000,
        },
        SpeechError::TextBlank,
        SpeechError::TextTooLong {
            characters: 5_000,
            maximum: 4_096,
        },
        SpeechError::InvalidCharacter {
            cause: ContentError::InvalidId {
                id: "bad name".to_owned(),
            },
        },
        SpeechError::InvalidVoice {
            cause: VoiceCause::Empty,
        },
        SpeechError::NoVoice { character: None },
        SpeechError::VoicesUnreadable {
            cause: IoCause::from_kind(std::io::ErrorKind::PermissionDenied),
        },
        SpeechError::VoicesInvalid {
            cause: VoicesCause::TooLarge,
        },
        SpeechError::VoicesUnwritable {
            cause: IoCause::from_kind(std::io::ErrorKind::PermissionDenied),
        },
        SpeechError::Provider {
            cause: SpeechProviderCause::Capacity,
        },
        SpeechError::ClipUnstored {
            cause: ClipCause::LibraryFull,
        },
        SpeechError::ClipsUnreadable {
            cause: IoCause::from_kind(std::io::ErrorKind::NotFound),
        },
        SpeechError::Cue {
            cause: PlaygroundChangeError::InvalidBody(body_error()),
        },
        SpeechError::Disabled {
            feature: SpeechFeature::Stt,
        },
        SpeechError::BudgetExceeded {
            spent_micro_dollars: 20_000_000,
            budget_micro_dollars: 20_000_000,
            requested_micro_dollars: 1_500,
        },
        SpeechError::Stopped,
    ]
}

#[test]
fn every_refusal_is_written_with_the_tag_of_its_kind() {
    let errors = every_error();
    for error in &errors {
        let written = serde_json::to_value(error).unwrap();
        assert_eq!(written["error"], error.kind().key(), "{error:?}");
        let read: SpeechError = serde_json::from_value(written).unwrap();
        assert_eq!(&read, error);
    }
    let kinds: Vec<SpeechErrorKind> = errors.iter().map(SpeechError::kind).collect();
    for kind in SpeechErrorKind::ALL {
        assert!(kinds.contains(&kind), "no sample error of kind {kind:?}");
    }
}

#[test]
fn the_audit_key_of_a_provider_failure_is_its_cause_and_any_other_is_its_kind() {
    for error in every_error() {
        match &error {
            SpeechError::Provider { cause } => assert_eq!(error.key(), cause.key()),
            other => assert_eq!(error.key(), other.kind().key()),
        }
    }
}

/// That `key()` is the serde name of each value, `from_key` reads it back and `ALL` lists every
/// value once.
fn assert_closed_keys<T>(all: &[T], key: fn(T) -> &'static str, from_key: fn(&str) -> Option<T>)
where
    T: Copy + PartialEq + std::fmt::Debug + serde::Serialize,
{
    for &value in all {
        assert_eq!(
            serde_json::to_value(value).unwrap(),
            serde_json::json!(key(value))
        );
        assert_eq!(from_key(key(value)), Some(value));
    }
    assert_eq!(from_key("no_such_key"), None);
}

#[test]
fn the_closed_causes_have_keys_equal_to_their_serde_names() {
    assert_closed_keys(&VoiceCause::ALL, VoiceCause::key, VoiceCause::from_key);
    assert_closed_keys(&ClipCause::ALL, ClipCause::key, ClipCause::from_key);
    assert_closed_keys(&QueryCause::ALL, QueryCause::key, QueryCause::from_key);
    assert_closed_keys(
        &SpeechProviderCause::ALL,
        SpeechProviderCause::key,
        SpeechProviderCause::from_key,
    );
}

#[test]
fn a_voice_and_a_clip_cause_each_have_their_own_sentence() {
    let error = SpeechError::InvalidVoice {
        cause: VoiceCause::TooLong,
    };
    assert_eq!(
        error.to_string(),
        "the voice id is not valid: it is too long"
    );
    let error = SpeechError::ClipUnstored {
        cause: ClipCause::LibraryFull,
    };
    assert_eq!(
        error.to_string(),
        "the voice clip could not be kept in the media library: the library is full"
    );
    let sentences: std::collections::HashSet<String> = VoiceCause::ALL
        .iter()
        .map(ToString::to_string)
        .chain(ClipCause::ALL.iter().map(ToString::to_string))
        .chain(QueryCause::ALL.iter().map(ToString::to_string))
        .collect();
    assert_eq!(sentences.len(), 3 + 3 + 6);
}

#[test]
fn the_variable_a_missing_setting_names_is_the_first_the_host_reads() {
    assert_eq!(MissingSetting::SpeechKey.variable(), KEY_VARIABLES[0]);
}

#[tokio::test]
async fn tts_start_and_stop_api_gates_synthesis_and_exposes_http_controls() {
    use super::request::{TtsAction, TtsState};
    use super::service::{TtsSpeaker, TtsUtterance};

    let host = speech_host(FakePort::answering()).await;
    let speech = speech_over(&host.running.state, &host.fake);

    // Stop via Rust API and verify state + zero provider calls when stopped.
    let stopped = speech.stop_tts();
    assert!(!stopped.running);
    assert!(stopped.configured);
    assert_eq!(stopped.generation, 1);
    assert!(!speech.tts_running());

    let blocked = speech
        .speak_utterance(TtsUtterance::narrator("The storm breaks."))
        .await
        .unwrap_err();
    assert!(matches!(
        blocked,
        SpeechError::Disabled {
            feature: SpeechFeature::Tts
        }
    ));
    assert!(host.fake.voices().is_empty());
    assert!(speech.narrate("Silent while stopped.").await.is_none());

    // Start via HTTP POST /dev/speech/tts/start and speak via typed TtsUtterance.
    let started: TtsState = done(reply_of(
        &client::post_json(host.port, path::SPEECH_TTS_START, "{}")
            .await
            .unwrap(),
    ));
    assert!(started.running);
    assert!(speech.tts_running());

    let played = speech
        .speak_utterance(TtsUtterance {
            text: "Welcome to the square.".to_owned(),
            speaker: TtsSpeaker::Character("innkeeper".to_owned()),
            target: df_playground::scene::Target::Both,
            delivery: df_providers::VoiceDelivery::Neutral,
        })
        .await
        .unwrap();
    assert_eq!(played.bytes, u64::try_from(FAKE_MP3.len()).unwrap());
    assert_eq!(host.fake.voices(), vec!["voice-marta-id".to_owned()]);

    // Stop via HTTP POST /dev/speech/tts {"action":"stop"} and check GET /dev/speech/tts.
    let stopped_http: TtsState = done(reply_of(
        &client::post_json(host.port, path::SPEECH_TTS, r#"{"action":"stop"}"#)
            .await
            .unwrap(),
    ));
    assert!(!stopped_http.running);
    let polled: TtsState = done(reply_of(
        &client::get(host.port, path::SPEECH_TTS).await.unwrap(),
    ));
    assert!(!polled.running);

    // CLI grammar parses start/stop/status cleanly.
    assert_eq!(
        super::cli::parse(&words("tts")).unwrap(),
        SpeechCommand::Tts { action: None }
    );
    assert_eq!(
        super::cli::parse(&words("tts start")).unwrap(),
        SpeechCommand::Tts {
            action: Some(TtsAction::Start)
        }
    );
    assert_eq!(
        super::cli::parse(&words("tts stop")).unwrap(),
        SpeechCommand::Tts {
            action: Some(TtsAction::Stop)
        }
    );
}

#[tokio::test]
async fn stop_tts_cancels_in_flight_synthesis_before_clip_is_stored() {
    use super::provider::{
        PortFuture, PortStatus, SpeechPort, Synthesis, SynthesisCall, Transcription,
        TranscriptionCall, VoiceListing,
    };
    use super::service::TtsUtterance;

    struct SlowPort {
        entered: Arc<tokio::sync::Notify>,
    }

    impl SpeechPort for SlowPort {
        fn status(&self) -> PortStatus {
            PortStatus {
                configured: true,
                missing: None,
                tts_model: "fake-tts",
                stt_model: "fake-stt",
            }
        }
        fn synthesize(
            &self,
            _call: SynthesisCall,
        ) -> PortFuture<'_, Result<Synthesis, SpeechError>> {
            let entered = Arc::clone(&self.entered);
            Box::pin(async move {
                entered.notify_one();
                std::future::pending::<Result<Synthesis, SpeechError>>().await
            })
        }
        fn transcribe(
            &self,
            _call: TranscriptionCall,
        ) -> PortFuture<'_, Result<Transcription, SpeechError>> {
            Box::pin(async { unreachable!() })
        }
        fn voices(&self) -> PortFuture<'_, Result<VoiceListing, SpeechError>> {
            Box::pin(async { Ok(VoiceListing::Unlisted) })
        }
    }

    let running = start(&STARTER_FILES).await;
    running.write_asset("voices.json", VOICES);
    let entered = Arc::new(tokio::sync::Notify::new());
    let port: Arc<dyn SpeechPort> = Arc::new(SlowPort {
        entered: Arc::clone(&entered),
    });
    let speech = super::service::Speech::new(Arc::clone(&running.state), port);
    speech.start_tts();

    let speech_call = speech.clone();
    let task = tokio::spawn(async move {
        speech_call
            .speak_utterance(TtsUtterance::default_voice("Hold on..."))
            .await
    });

    entered.notified().await;
    let state = speech.stop_tts();
    assert!(!state.running);
    assert_eq!(state.generation, 1);

    let err = task.await.unwrap().unwrap_err();
    assert!(matches!(
        err,
        SpeechError::Disabled {
            feature: SpeechFeature::Tts
        }
    ));
}

#[tokio::test]
async fn tts_daily_budget_blocks_live_provider_call_and_reports_spend() {
    let host = speech_host(FakePort::answering()).await;
    // Set daily TTS cap to 3,000 micro-dollars (20 chars at default 150 micro-dollars/char).
    host.running
        .state
        .audio_cost()
        .set_tts_daily_budget_micro_dollars(3_000);

    // 10 chars = 1,500 micro-dollars -> allowed, provider called once.
    let first = done(host.speak(r#"{"text": "1234567890"}"#).await);
    assert!(first.clip.starts_with("voice-"));
    assert_eq!(host.fake.spoken_characters(), vec![10]);

    // Next 15 chars = 2,250 micro-dollars -> 3,750 > 3,000 -> blocked BEFORE calling provider.
    let blocked = refused(host.speak(r#"{"text": "123456789012345"}"#).await);
    assert_eq!(
        blocked,
        SpeechError::BudgetExceeded {
            spent_micro_dollars: 1_500,
            budget_micro_dollars: 3_000,
            requested_micro_dollars: 2_250,
        }
    );
    assert_eq!(host.fake.spoken_characters(), vec![10]);

    // Inspect spend via GET /dev/speech/spend.
    let response = client::get(host.port, path::SPEECH_SPEND).await.unwrap();
    let report: crate::audio_cost::AudioSpendReport = done(reply_of(&response));
    assert_eq!(report.tts_daily_budget_micro_dollars, 3_000);
    assert_eq!(report.tts_spent_micro_dollars, 1_500);
    assert_eq!(report.tts_remaining_micro_dollars, 1_500);
    assert_eq!(report.tts_requests, 1);
    assert_eq!(report.tts_characters, 10);
    assert_eq!(report.tts_budget_blocked, 1);
    assert!(
        host.lines()
            .iter()
            .any(|line| line.starts_with("SPEECH budget_capped "))
    );
}

#[tokio::test]
async fn speech_tts_and_stt_enforce_session_pool_and_bill_mid_flight_cancel_and_timeouts() {
    use super::provider::{
        ClipFormat, PortFuture, PortStatus, SpeechPort, Synthesis, SynthesisCall, Transcription,
        TranscriptionCall, VoiceListing,
    };
    use super::request::SpeechProviderCause;
    use super::service::TtsUtterance;

    struct FailingPort {
        stt_error: SpeechProviderCause,
        tts_error: SpeechProviderCause,
    }
    impl SpeechPort for FailingPort {
        fn status(&self) -> PortStatus {
            PortStatus {
                configured: true,
                missing: None,
                tts_model: "eleven_flash_v2_5",
                stt_model: "scribe_v2",
            }
        }
        fn synthesize(
            &self,
            _call: SynthesisCall,
        ) -> PortFuture<'_, Result<Synthesis, SpeechError>> {
            let cause = self.tts_error;
            Box::pin(async move { Err(SpeechError::Provider { cause }) })
        }
        fn transcribe(
            &self,
            _call: TranscriptionCall,
        ) -> PortFuture<'_, Result<Transcription, SpeechError>> {
            let cause = self.stt_error;
            Box::pin(async move { Err(SpeechError::Provider { cause }) })
        }
        fn voices(&self) -> PortFuture<'_, Result<VoiceListing, SpeechError>> {
            Box::pin(async { Ok(VoiceListing::Unlisted) })
        }
    }

    let running = start(&STARTER_FILES).await;
    running.write_asset("voices.json", VOICES);
    running.switch_speech_on();
    running.state.spend().set_enforced(true);
    running.state.spend().set_profit_margin_bps(2_000).unwrap();
    running
        .state
        .spend()
        .set_account_balance("seat-1", 10_000_000);
    running.state.spend().contribute("seat-1", 10).unwrap(); // $0.10 = 100_000 micro-USD

    let port: Arc<dyn SpeechPort> = Arc::new(FailingPort {
        stt_error: SpeechProviderCause::Deadline,
        tts_error: SpeechProviderCause::Unusable,
    });
    let speech = super::service::Speech::new(Arc::clone(&running.state), port);
    speech.start_tts();

    // 1. STT post-egress Deadline (1s = 100 supplier @ 20% = 120 billed) STILL debits pool.
    let err = speech
        .transcribe(vec![0; ONE_SECOND], Vec::new())
        .await
        .expect_err("stt deadline");
    assert!(matches!(
        err,
        SpeechError::Provider {
            cause: SpeechProviderCause::Deadline
        }
    ));
    assert_eq!(
        running.state.spend().pool_balance_micro_usd(),
        100_000 - 120
    );

    // 2. TTS post-egress Unusable (10 chars = 1_500 supplier @ 20% = 1_800 billed) STILL debits.
    let err = speech
        .speak_utterance(TtsUtterance::default_voice("1234567890"))
        .await
        .expect_err("tts unusable");
    assert!(matches!(
        err,
        SpeechError::Provider {
            cause: SpeechProviderCause::Unusable
        }
    ));
    assert_eq!(
        running.state.spend().pool_balance_micro_usd(),
        100_000 - 120 - 1_800
    );

    // 3. Mid-flight TTS stop AFTER dispatch STILL debits pool (10 chars = 1_800 billed).
    struct HangingTtsPort {
        entered: Arc<tokio::sync::Notify>,
    }
    impl SpeechPort for HangingTtsPort {
        fn status(&self) -> PortStatus {
            PortStatus {
                configured: true,
                missing: None,
                tts_model: "eleven_flash_v2_5",
                stt_model: "scribe_v2",
            }
        }
        fn synthesize(
            &self,
            _call: SynthesisCall,
        ) -> PortFuture<'_, Result<Synthesis, SpeechError>> {
            let entered = Arc::clone(&self.entered);
            Box::pin(async move {
                entered.notify_one();
                std::future::pending::<Result<Synthesis, SpeechError>>().await
            })
        }
        fn transcribe(
            &self,
            _call: TranscriptionCall,
        ) -> PortFuture<'_, Result<Transcription, SpeechError>> {
            Box::pin(async { unreachable!() })
        }
        fn voices(&self) -> PortFuture<'_, Result<VoiceListing, SpeechError>> {
            Box::pin(async { Ok(VoiceListing::Unlisted) })
        }
    }
    let entered = Arc::new(tokio::sync::Notify::new());
    let hang_speech = super::service::Speech::new(
        Arc::clone(&running.state),
        Arc::new(HangingTtsPort {
            entered: Arc::clone(&entered),
        }),
    );
    hang_speech.start_tts();
    let call_speech = hang_speech.clone();
    let task = tokio::spawn(async move {
        call_speech
            .speak_utterance(TtsUtterance::default_voice("1234567890"))
            .await
    });
    entered.notified().await;
    hang_speech.stop_tts();
    assert!(matches!(
        task.await.unwrap(),
        Err(SpeechError::Disabled {
            feature: SpeechFeature::Tts
        })
    ));
    assert_eq!(
        running.state.spend().pool_balance_micro_usd(),
        100_000 - 120 - 1_800 - 1_800
    );

    // 4. Drained pool blocks both TTS and STT BEFORE calling provider.
    let rem = running.state.spend().pool_balance_micro_usd();
    running
        .state
        .spend()
        .record_call(crate::spend::SpendCharge {
            kind: df_commerce::margin::ModelKind::Video,
            provider: "fal".into(),
            model: "drain".into(),
            supplier_micro_usd: rem,
            seat: None,
        });
    assert!(matches!(
        speech.transcribe(vec![0; ONE_SECOND], Vec::new()).await,
        Err(SpeechError::BudgetExceeded { .. })
    ));
    speech.start_tts();
    assert!(matches!(
        speech
            .speak_utterance(TtsUtterance::default_voice("hello"))
            .await,
        Err(SpeechError::BudgetExceeded { .. })
    ));
    let _ = ClipFormat::Mp3;
}

#[test]
fn voice_gender_closed_keys_and_presentation_mapping() {
    use super::service::{VoiceGender, voice_gender_from_presentation};

    assert_closed_keys(&VoiceGender::ALL, VoiceGender::key, VoiceGender::from_key);
    assert_eq!(VoiceGender::from_key(" FEMALE "), Some(VoiceGender::Female));
    assert_eq!(VoiceGender::from_key("Male"), Some(VoiceGender::Male));
    assert_eq!(VoiceGender::from_key("neutral"), Some(VoiceGender::Neutral));

    assert_eq!(
        voice_gender_from_presentation(Some("woman"), None),
        VoiceGender::Female
    );
    assert_eq!(
        voice_gender_from_presentation(Some(" Woman "), Some("he fought at sea")),
        VoiceGender::Female
    );
    assert_eq!(
        voice_gender_from_presentation(Some("man"), Some("she guarded the gate")),
        VoiceGender::Male
    );
    assert_eq!(
        voice_gender_from_presentation(Some("androgynous"), Some("she is a noblewoman")),
        VoiceGender::Neutral
    );
    // Backstory free text is never keyword-matched when presentation is absent or unknown.
    assert_eq!(
        voice_gender_from_presentation(None, Some("She is a proud woman warrior.")),
        VoiceGender::Neutral
    );
    assert_eq!(
        voice_gender_from_presentation(Some("other"), Some("He is a bearded king.")),
        VoiceGender::Neutral
    );
}

#[tokio::test]
async fn female_npc_nella_selects_female_voice_and_never_male_brian_from_catalog_or_fallback() {
    use std::collections::BTreeMap;

    use df_providers::SupplierVoice;

    use super::provider::VoiceListing;
    use super::service::VoiceGender;

    let make_voice = |id: &str, name: &str, gender: &str| {
        let mut labels = BTreeMap::new();
        labels.insert("gender".to_owned(), gender.to_owned());
        SupplierVoice::new(id, name, labels, None).unwrap()
    };

    let brian_id = "nPczCjzI2devNBz1zQrb";
    let george_id = "JBFqnCBsd6RMkjVDRZzb";
    let sarah_id = "EXAVITQu4vr4xnSDxMaL";
    let alice_id = "Xb7hH8MSUJpSbSDYk0k2";

    // 1. Mixed catalog: Nella (Female) deterministically picks a female voice, never Brian/George;
    //    Bram (Male) picks a male voice, never Sarah/Alice.
    let catalog = vec![
        make_voice(brian_id, "Brian", "male"),
        make_voice(george_id, "George", "male"),
        make_voice(sarah_id, "Sarah", "female"),
        make_voice(alice_id, "Alice", "female"),
    ];
    let host = speech_host(FakePort::answering().listing(Ok(VoiceListing::Listed(catalog)))).await;
    let speech = speech_over(&host.running.state, &host.fake);

    let first = speech
        .speak_as_with_gender("Nella", VoiceGender::Female, "The cistern gate is open.")
        .await
        .expect("voiced");
    assert!(matches!(first, Voiced::Played { .. }));

    let second = speech
        .speak_as_with_gender("Nella", VoiceGender::Female, "Follow my lantern.")
        .await
        .expect("voiced");
    assert!(matches!(second, Voiced::Played { .. }));

    let bram = speech
        .speak_as_with_gender("Bram", VoiceGender::Male, "Hold the bridge!")
        .await
        .expect("voiced");
    assert!(matches!(bram, Voiced::Played { .. }));

    let spoken_voices = host.fake.voices();
    assert_eq!(spoken_voices.len(), 3);
    assert!(
        matches!(spoken_voices[0].as_str(), id if id == sarah_id || id == alice_id),
        "Nella must receive a female catalog voice, got {}",
        spoken_voices[0]
    );
    assert_eq!(
        spoken_voices[0], spoken_voices[1],
        "Nella keeps the same female voice across turns"
    );
    assert!(
        matches!(spoken_voices[2].as_str(), id if id == brian_id || id == george_id),
        "Bram must receive a male catalog voice, got {}",
        spoken_voices[2]
    );

    let lines = host.lines();
    assert!(
        lines.iter().any(|line| {
            line.starts_with("SPEECH npc_voice_assigned character=nella gender=female voice_id=")
                && line.ends_with(" given=true")
        }),
        "expected female audit line, got {lines:?}"
    );
    assert!(
        lines.iter().any(|line| {
            line.starts_with("SPEECH npc_voice_assigned character=bram gender=male voice_id=")
                && line.ends_with(" given=true")
        }),
        "expected male audit line, got {lines:?}"
    );

    // 2. Catalog containing ONLY male Brian: Nella (Female) falls back to stock female voice,
    //    NEVER assigning Brian.
    let male_only = vec![make_voice(brian_id, "Brian", "male")];
    let fallback_host =
        speech_host(FakePort::answering().listing(Ok(VoiceListing::Listed(male_only)))).await;
    let fallback_speech = speech_over(&fallback_host.running.state, &fallback_host.fake);
    let fallback_voiced = fallback_speech
        .speak_as_with_gender("Nella", VoiceGender::Female, "Step quietly.")
        .await
        .expect("voiced");
    assert!(matches!(fallback_voiced, Voiced::Played { .. }));
    let fallback_voice = &fallback_host.fake.voices()[0];
    assert_ne!(
        fallback_voice, brian_id,
        "Female NPC must NEVER be assigned male voice Brian"
    );

    // 3. Unlisted port: Nella (Female) still receives a deterministic stock female voice.
    let unlisted_a = speech_host(FakePort::answering()).await;
    let unlisted_b = speech_host(FakePort::answering()).await;
    let _ = speech_over(&unlisted_a.running.state, &unlisted_a.fake)
        .speak_as_with_gender("Nella", VoiceGender::Female, "One.")
        .await;
    let _ = speech_over(&unlisted_b.running.state, &unlisted_b.fake)
        .speak_as_with_gender("Nella", VoiceGender::Female, "Two.")
        .await;
    assert_eq!(unlisted_a.fake.voices(), unlisted_b.fake.voices());
    assert_ne!(unlisted_a.fake.voices()[0], brian_id);
}

#[tokio::test]
async fn mismatched_persisted_npc_voice_is_recast_once_to_matching_gender() {
    use std::collections::BTreeMap;

    use df_providers::SupplierVoice;

    use super::provider::VoiceListing;
    use super::service::VoiceGender;

    let make_voice = |id: &str, name: &str, gender: &str| {
        let mut labels = BTreeMap::new();
        labels.insert("gender".to_owned(), gender.to_owned());
        SupplierVoice::new(id, name, labels, None).unwrap()
    };

    let brian_id = "nPczCjzI2devNBz1zQrb";
    let lily_id = "pFZP5JQG7iQjIQuC4Bku";
    let catalog = vec![
        make_voice(brian_id, "Brian", "male"),
        make_voice(lily_id, "Lily", "female"),
    ];

    let host = speech_host(FakePort::answering().listing(Ok(VoiceListing::Listed(catalog)))).await;
    // Simulate a legacy voices.json where female NPC Nella was previously given male Brian.
    host.running.write_asset(
        "voices.json",
        &format!(r#"{{"default": "voice-default-id", "voices": {{"nella": "{brian_id}"}}}}"#),
    );
    let speech = speech_over(&host.running.state, &host.fake);

    let first = speech
        .speak_as_with_gender("Nella", VoiceGender::Female, "This way, quickly.")
        .await
        .expect("voiced");
    assert!(matches!(first, Voiced::Played { .. }));
    assert_eq!(host.fake.voices(), vec![lily_id.to_owned()]);
    assert_eq!(host.fake.listings(), 1, "re-cast queries catalog once");

    // Second line reuses Lily immediately without another catalog query or re-cast.
    let second = speech
        .speak_as_with_gender("Nella", VoiceGender::Female, "Watch the loose stones.")
        .await
        .expect("voiced");
    assert!(matches!(second, Voiced::Played { .. }));
    assert_eq!(
        host.fake.voices(),
        vec![lily_id.to_owned(), lily_id.to_owned()]
    );
    assert_eq!(
        host.fake.listings(),
        1,
        "persisted matching female stock voice is reused with zero extra catalog queries"
    );
}

#[test]
fn voice_age_closed_keys_and_default() {
    use super::service::VoiceAge;

    assert_closed_keys(&VoiceAge::ALL, VoiceAge::key, VoiceAge::from_key);
    assert_eq!(VoiceAge::default(), VoiceAge::Adult);
    assert_eq!(VoiceAge::from_key("child"), Some(VoiceAge::Child));
    assert_eq!(VoiceAge::from_key(" ADULT "), Some(VoiceAge::Adult));
    assert_eq!(VoiceAge::from_key("Elder"), Some(VoiceAge::Elder));
    assert_eq!(VoiceAge::from_key("teen"), None);
    assert_eq!(VoiceAge::from_key("senior"), None);
    assert_eq!(VoiceAge::from_key(""), None);
}

#[tokio::test]
async fn child_npc_selects_listed_child_voice_and_falls_back_cleanly_on_premade_only_accounts() {
    use std::collections::BTreeMap;

    use df_providers::SupplierVoice;

    use super::provider::VoiceListing;
    use super::service::{VoiceAge, VoiceGender};

    let make_voice = |id: &str, name: &str, gender: &str, age: &str| {
        let labels = BTreeMap::from([
            ("gender".to_owned(), gender.to_owned()),
            ("age".to_owned(), age.to_owned()),
        ]);
        SupplierVoice::new(id, name, labels, None).unwrap()
    };

    let austin_id = "Xb3zeLrTi6F4ziIcXdwk";
    let valf_id = "loY1uopAz31XyhAEhNSa";
    let teddy_id = "XjGYkUkzth8BPs29fmcV";
    let emmaline_id = "nDJIICjR9zfJExIFeSCN";
    let tilly_id = "MkTSSXNgnBULS6ek4pon";
    let georgia_id = "h5EerLZbdVHFXe9rEGjM";
    let neutral_child_id = "emSmWzY0c0xtx5IFMCVv";

    let brian_id = "nPczCjzI2devNBz1zQrb";
    let bill_id = "pqHfZKP75CvOlQylNhV4";
    let liam_id = "TX3LPaxmHKxFdv7VOQHJ";
    let sarah_id = "EXAVITQu4vr4xnSDxMaL";
    let alice_id = "Xb7hH8MSUJpSbSDYk0k2";

    let male_child_ids = [austin_id, valf_id, teddy_id];
    let female_child_ids = [emmaline_id, tilly_id, georgia_id];

    // 1. Account with curated child voices listed alongside adult voices.
    let full_catalog = vec![
        make_voice(brian_id, "Brian", "male", "middle_aged"),
        make_voice(bill_id, "Bill", "male", "old"),
        make_voice(liam_id, "Liam", "male", "young"),
        make_voice(sarah_id, "Sarah", "female", "young"),
        make_voice(alice_id, "Alice", "female", "middle_aged"),
        make_voice(austin_id, "Austin", "male", "young"),
        make_voice(valf_id, "Valf", "male", "young"),
        make_voice(teddy_id, "Teddy Twinkle", "male", "young"),
        make_voice(emmaline_id, "Emmaline", "female", "young"),
        make_voice(tilly_id, "Tilly", "female", "young"),
        make_voice(georgia_id, "Georgia K", "female", "young"),
        make_voice(neutral_child_id, "Sarah Youthful", "female", "young"),
    ];
    let host =
        speech_host(FakePort::answering().listing(Ok(VoiceListing::Listed(full_catalog)))).await;
    let speech = speech_over(&host.running.state, &host.fake);

    let finn_first = speech
        .speak_as_with_profile(
            "Finn Venn",
            VoiceGender::Male,
            VoiceAge::Child,
            "I saw lantern light by the mill!",
        )
        .await
        .expect("voiced");
    assert!(matches!(finn_first, Voiced::Played { .. }));
    let listings_after_finn_first = host.fake.listings();

    let finn_second = speech
        .speak_as_with_profile(
            "Finn Venn",
            VoiceGender::Male,
            VoiceAge::Child,
            "Come quick before it goes out!",
        )
        .await
        .expect("voiced");
    assert!(matches!(finn_second, Voiced::Played { .. }));
    assert_eq!(
        host.fake.listings(),
        listings_after_finn_first,
        "persisted curated child voice is reused with zero extra catalog queries"
    );

    let pippa = speech
        .speak_as_with_profile(
            "Pippa",
            VoiceGender::Female,
            VoiceAge::Child,
            "Wait for me!",
        )
        .await
        .expect("voiced");
    assert!(matches!(pippa, Voiced::Played { .. }));

    let mote = speech
        .speak_as_with_profile(
            "Mote",
            VoiceGender::Neutral,
            VoiceAge::Child,
            "Who goes there?",
        )
        .await
        .expect("voiced");
    assert!(matches!(mote, Voiced::Played { .. }));

    // Adult male in the same catalog must NOT be assigned a curated child voice.
    let bram = speech
        .speak_as_with_gender("Bram", VoiceGender::Male, "Stand clear of the forge.")
        .await
        .expect("voiced");
    assert!(matches!(bram, Voiced::Played { .. }));

    let spoken = host.fake.voices();
    assert_eq!(spoken.len(), 5);
    assert!(
        male_child_ids.contains(&spoken[0].as_str()),
        "Finn Venn must receive a listed male child voice, got {}",
        spoken[0]
    );
    assert_eq!(spoken[0], spoken[1], "Finn keeps the same child voice");
    assert!(
        female_child_ids.contains(&spoken[2].as_str()),
        "Pippa must receive a listed female child voice, got {}",
        spoken[2]
    );
    assert_eq!(
        spoken[3], neutral_child_id,
        "Neutral child selects the listed neutral child voice"
    );
    assert!(
        !male_child_ids.contains(&spoken[4].as_str()),
        "Adult male Bram must never be assigned a child voice, got {}",
        spoken[4]
    );
    assert!(
        host.lines().iter().any(|line| {
            line.starts_with("SPEECH npc_voice_assigned character=finn_venn gender=male voice_id=")
                && line.contains(" age=child ")
                && line.ends_with(" given=true")
        }),
        "expected child audit line, got {:?}",
        host.lines()
    );

    // 2. Fresh account with ONLY premade adult voices (no library child voices added):
    //    never emits an unlisted library id (avoiding 404) and picks youthful `young` voice.
    let premade_only = vec![
        make_voice(brian_id, "Brian", "male", "middle_aged"),
        make_voice(bill_id, "Bill", "male", "old"),
        make_voice(liam_id, "Liam", "male", "young"),
        make_voice(sarah_id, "Sarah", "female", "young"),
        make_voice(alice_id, "Alice", "female", "middle_aged"),
    ];
    let fresh_host =
        speech_host(FakePort::answering().listing(Ok(VoiceListing::Listed(premade_only)))).await;
    let fresh_speech = speech_over(&fresh_host.running.state, &fresh_host.fake);

    let fresh_finn = fresh_speech
        .speak_as_with_profile(
            "Finn Venn",
            VoiceGender::Male,
            VoiceAge::Child,
            "Did you hear that?",
        )
        .await
        .expect("voiced");
    assert!(matches!(fresh_finn, Voiced::Played { .. }));
    let fresh_pippa = fresh_speech
        .speak_as_with_profile(
            "Pippa",
            VoiceGender::Female,
            VoiceAge::Child,
            "Over by the well!",
        )
        .await
        .expect("voiced");
    assert!(matches!(fresh_pippa, Voiced::Played { .. }));

    let fresh_voices = fresh_host.fake.voices();
    assert_eq!(
        fresh_voices[0], liam_id,
        "fresh account falls back to listed young male voice instead of Brian/Bill or 404 id"
    );
    assert_eq!(
        fresh_voices[1], sarah_id,
        "fresh account falls back to listed young female voice instead of Alice or 404 id"
    );

    // 3. Unlisted port: falls back cleanly without error to a premade youthful male voice.
    let unlisted_host = speech_host(FakePort::answering()).await;
    let unlisted_speech = speech_over(&unlisted_host.running.state, &unlisted_host.fake);
    let unlisted_finn = unlisted_speech
        .speak_as_with_profile("Finn Venn", VoiceGender::Male, VoiceAge::Child, "Hello!")
        .await
        .expect("voiced");
    assert!(matches!(unlisted_finn, Voiced::Played { .. }));
    let unlisted_voice = &unlisted_host.fake.voices()[0];
    assert_ne!(unlisted_voice, brian_id);
    assert!(
        !male_child_ids.contains(&unlisted_voice.as_str()),
        "unlisted port must not emit unverified library voice ids, got {unlisted_voice}"
    );

    // 4. Legacy persisted adult voice for a child NPC upgrades once when a child voice is listed.
    let upgrade_catalog = vec![
        make_voice(brian_id, "Brian", "male", "middle_aged"),
        make_voice(austin_id, "Austin", "male", "young"),
    ];
    let upgrade_host =
        speech_host(FakePort::answering().listing(Ok(VoiceListing::Listed(upgrade_catalog)))).await;
    upgrade_host.running.write_asset(
        "voices.json",
        &format!(r#"{{"default": "voice-default-id", "voices": {{"finn_venn": "{brian_id}"}}}}"#),
    );
    let upgrade_speech = speech_over(&upgrade_host.running.state, &upgrade_host.fake);
    let upgraded = upgrade_speech
        .speak_as_with_profile("Finn Venn", VoiceGender::Male, VoiceAge::Child, "Look!")
        .await
        .expect("voiced");
    assert!(matches!(upgraded, Voiced::Played { .. }));
    let after_upgrade = upgrade_speech
        .speak_as_with_profile("Finn Venn", VoiceGender::Male, VoiceAge::Child, "Up there!")
        .await
        .expect("voiced");
    assert!(matches!(after_upgrade, Voiced::Played { .. }));
    assert_eq!(
        upgrade_host.fake.voices(),
        vec![austin_id.to_owned(), austin_id.to_owned()]
    );
    assert_eq!(upgrade_host.fake.listings(), 1);
}

#[tokio::test]
async fn elder_npc_prefers_old_then_middle_aged_listed_voices() {
    use std::collections::BTreeMap;

    use df_providers::SupplierVoice;

    use super::provider::VoiceListing;
    use super::service::{VoiceAge, VoiceGender};

    let make_voice = |id: &str, name: &str, gender: &str, age: &str| {
        let labels = BTreeMap::from([
            ("gender".to_owned(), gender.to_owned()),
            ("age".to_owned(), age.to_owned()),
        ]);
        SupplierVoice::new(id, name, labels, None).unwrap()
    };

    let liam_id = "TX3LPaxmHKxFdv7VOQHJ";
    let george_id = "JBFqnCBsd6RMkjVDRZzb";
    let bill_id = "pqHfZKP75CvOlQylNhV4";
    let sarah_id = "EXAVITQu4vr4xnSDxMaL";
    let alice_id = "Xb7hH8MSUJpSbSDYk0k2";

    let catalog = vec![
        make_voice(liam_id, "Liam", "male", "young"),
        make_voice(george_id, "George", "male", "middle_aged"),
        make_voice(bill_id, "Bill", "male", "old"),
        make_voice(sarah_id, "Sarah", "female", "young"),
        make_voice(alice_id, "Alice", "female", "middle_aged"),
    ];
    let host = speech_host(FakePort::answering().listing(Ok(VoiceListing::Listed(catalog)))).await;
    let speech = speech_over(&host.running.state, &host.fake);

    let corvus = speech
        .speak_as_with_profile(
            "Old Corvus",
            VoiceGender::Male,
            VoiceAge::Elder,
            "I remember when that bridge was stone.",
        )
        .await
        .expect("voiced");
    assert!(matches!(corvus, Voiced::Played { .. }));

    let vess = speech
        .speak_as_with_profile(
            "Grandmother Vess",
            VoiceGender::Female,
            VoiceAge::Elder,
            "Sit by the hearth, child.",
        )
        .await
        .expect("voiced");
    assert!(matches!(vess, Voiced::Played { .. }));

    let voices = host.fake.voices();
    assert_eq!(
        voices[0], bill_id,
        "male elder must prefer `old` voice Bill over middle_aged/young"
    );
    assert_eq!(
        voices[1], alice_id,
        "female elder must prefer `middle_aged` voice Alice when no `old` female voice is listed"
    );
}

#[tokio::test]
async fn elder_npc_caches_voice_catalog_and_skips_redundant_recast_checks_across_lines() {
    use std::collections::BTreeMap;

    use df_providers::SupplierVoice;

    use super::provider::VoiceListing;
    use super::service::{VoiceAge, VoiceGender};

    let make_voice = |id: &str, name: &str, gender: &str, age: &str| {
        let labels = BTreeMap::from([
            ("gender".to_owned(), gender.to_owned()),
            ("age".to_owned(), age.to_owned()),
        ]);
        SupplierVoice::new(id, name, labels, None).unwrap()
    };

    let bill_id = "pqHfZKP75CvOlQylNhV4";
    let george_id = "JBFqnCBsd6RMkjVDRZzb";
    let alice_id = "Xb7hH8MSUJpSbSDYk0k2";
    let catalog = vec![
        make_voice(george_id, "George", "male", "middle_aged"),
        make_voice(bill_id, "Bill", "male", "old"),
        make_voice(alice_id, "Alice", "female", "middle_aged"),
    ];

    // 1. Fresh Elder NPCs speaking 3 consecutive lines each invoke `port.voices()` only once total.
    let host =
        speech_host(FakePort::answering().listing(Ok(VoiceListing::Listed(catalog.clone())))).await;
    let speech = speech_over(&host.running.state, &host.fake);

    for line in [
        "Mind the loose boards on the jetty.",
        "The tide turns before dusk.",
        "Keep your lantern shaded near the reeds.",
    ] {
        let voiced = speech
            .speak_as_with_profile("Orrin Pike", VoiceGender::Male, VoiceAge::Elder, line)
            .await
            .expect("voiced");
        assert!(matches!(voiced, Voiced::Played { .. }));
    }
    assert_eq!(
        host.fake.listings(),
        1,
        "elder NPC speaking 3 consecutive lines must fetch /v1/voices at most once"
    );
    assert_eq!(host.fake.voices(), vec![bill_id, bill_id, bill_id]);

    // A second Elder NPC whose best available voice is middle-aged (Alice) reuses the cached
    // catalog and never re-fetches /v1/voices across 3 consecutive lines either.
    for line in [
        "Warm your hands.",
        "The stew is nearly done.",
        "Stay till dawn.",
    ] {
        let voiced = speech
            .speak_as_with_profile(
                "Grandmother Vess",
                VoiceGender::Female,
                VoiceAge::Elder,
                line,
            )
            .await
            .expect("voiced");
        assert!(matches!(voiced, Voiced::Played { .. }));
    }
    assert_eq!(
        host.fake.listings(),
        1,
        "cached voice catalog and verified elder cache prevent extra /v1/voices calls"
    );

    // 2. Persisted Elder voice already in `voices.json` on a fresh `Speech` instance verifies
    //    once against the catalog and skips catalog calls on subsequent lines.
    let persisted_host =
        speech_host(FakePort::answering().listing(Ok(VoiceListing::Listed(catalog)))).await;
    persisted_host.running.write_asset(
        "voices.json",
        &format!(r#"{{"default": "voice-default-id", "voices": {{"orrin_pike": "{bill_id}"}}}}"#),
    );
    let persisted_speech = speech_over(&persisted_host.running.state, &persisted_host.fake);
    for line in [
        "First persisted line.",
        "Second persisted line.",
        "Third persisted line.",
    ] {
        let voiced = persisted_speech
            .speak_as_with_profile("Orrin Pike", VoiceGender::Male, VoiceAge::Elder, line)
            .await
            .expect("voiced");
        assert!(matches!(voiced, Voiced::Played { .. }));
    }
    assert_eq!(
        persisted_host.fake.listings(),
        1,
        "persisted elder voice must be verified once and cached, not fetched on every line"
    );
    assert_eq!(
        persisted_host.fake.voices(),
        vec![bill_id, bill_id, bill_id]
    );
}

#[test]
fn child_voice_env_overrides_take_precedence_for_matching_gender() {
    use super::service::{
        CHILD_FEMALE_VOICE_VARIABLE, CHILD_MALE_VOICE_VARIABLE, ChildVoiceOverrides, VoiceAge,
        VoiceGender, VoicePickContext, pick_distinct_npc_voice,
    };

    assert_eq!(CHILD_MALE_VOICE_VARIABLE, "DF_ELEVENLABS_CHILD_MALE_VOICE");
    assert_eq!(
        CHILD_FEMALE_VOICE_VARIABLE,
        "DF_ELEVENLABS_CHILD_FEMALE_VOICE"
    );

    let dir = tempfile::TempDir::new().unwrap();
    let book = VoiceBook::read(&dir.path().join(VOICES_FILE)).unwrap();
    let overrides = ChildVoiceOverrides {
        male: Some("custom-boy-voice".to_owned()),
        female: Some("custom-girl-voice".to_owned()),
    };
    let ctx = VoicePickContext {
        narrator_voice: Some("voice-narrator"),
        in_use: &[],
        listed: &[],
        book: &book,
        child_overrides: &overrides,
    };

    assert_eq!(
        pick_distinct_npc_voice("finn_venn", VoiceGender::Male, VoiceAge::Child, &ctx).as_deref(),
        Some("custom-boy-voice")
    );
    assert_eq!(
        pick_distinct_npc_voice("pippa", VoiceGender::Female, VoiceAge::Child, &ctx).as_deref(),
        Some("custom-girl-voice")
    );
}

#[tokio::test]
async fn voice_profile_with_delivery_passes_delivery_differentiates_profile_and_meters_v3() {
    use std::sync::{Mutex, PoisonError};

    use df_providers::{ELEVEN_TTS_MODEL, ELEVEN_V3_TTS_MODEL, VoiceDelivery};

    use super::provider::{
        ClipFormat, DeliveredSynthesis, PortFuture, PortStatus, STT_MODEL, SpeechPort, Synthesis,
        SynthesisCall, TTS_MODEL, Transcription, TranscriptionCall, VoiceListing,
    };
    use super::service::{Speech, VoiceAge, VoiceGender, VoiceProfile};

    struct RecordingDeliveryPort {
        calls: Mutex<Vec<(String, String, VoiceDelivery)>>,
    }

    impl SpeechPort for RecordingDeliveryPort {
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
            self.calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((call.voice, call.text, VoiceDelivery::Neutral));
            Box::pin(async {
                Ok(Synthesis {
                    audio: FAKE_MP3.to_vec(),
                    format: ClipFormat::Mp3,
                })
            })
        }
        fn synthesize_with_delivery(
            &self,
            call: SynthesisCall,
            delivery: VoiceDelivery,
        ) -> PortFuture<'_, Result<DeliveredSynthesis, SpeechError>> {
            self.calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((call.voice, call.text, delivery));
            let model = self.delivery_tts_model(delivery);
            Box::pin(async move {
                Ok(DeliveredSynthesis {
                    synthesis: Synthesis {
                        audio: FAKE_MP3.to_vec(),
                        format: ClipFormat::Mp3,
                    },
                    model,
                })
            })
        }
        fn transcribe(
            &self,
            _call: TranscriptionCall,
        ) -> PortFuture<'_, Result<Transcription, SpeechError>> {
            Box::pin(async { unreachable!() })
        }
        fn voices(&self) -> PortFuture<'_, Result<VoiceListing, SpeechError>> {
            Box::pin(async { Ok(VoiceListing::Unlisted) })
        }
    }

    let running = start(&STARTER_FILES).await;
    running.write_asset("voices.json", VOICES);
    running.switch_speech_on();
    let port = Arc::new(RecordingDeliveryPort {
        calls: Mutex::new(Vec::new()),
    });
    let speech = Speech::new(
        Arc::clone(&running.state),
        Arc::clone(&port) as Arc<dyn SpeechPort>,
    );

    let line = "Keep your voice down."; // 21 chars
    let neutral = speech
        .speak_as(
            "innkeeper",
            VoiceProfile::new(VoiceGender::Female, VoiceAge::Adult),
            line,
        )
        .await
        .expect("neutral voiced");
    let whispered = speech
        .speak_as(
            "innkeeper",
            VoiceProfile::new(VoiceGender::Female, VoiceAge::Adult)
                .with_delivery(VoiceDelivery::Whisper),
            line,
        )
        .await
        .expect("whisper voiced");

    let Voiced::Played {
        voice_profile: neutral_profile,
        ..
    } = neutral
    else {
        panic!("expected neutral Voiced::Played");
    };
    let Voiced::Played {
        voice_profile: whisper_profile,
        ..
    } = whispered
    else {
        panic!("expected whisper Voiced::Played");
    };
    assert_eq!(neutral_profile, format!("{ELEVEN_TTS_MODEL}/character"));
    assert_eq!(
        whisper_profile,
        format!("{ELEVEN_V3_TTS_MODEL}/character/whisper")
    );
    assert_ne!(neutral_profile, whisper_profile);

    let recorded = port.calls.lock().unwrap().clone();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].1, line);
    assert_eq!(recorded[0].2, VoiceDelivery::Neutral);
    assert_eq!(recorded[1].1, line);
    assert_eq!(recorded[1].2, VoiceDelivery::Whisper);

    // 21 chars @ 150 (flash_v2_5 = 3150) + 21 chars @ 80 (eleven_v3 = 1680) = 4830 micro-USD.
    let report = speech.spend();
    assert_eq!(report.tts_spent_micro_dollars, 21 * 150 + 21 * 80);

    let audit: Vec<String> = running
        .state
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .map(|entry| entry.text)
        .collect();
    assert!(
        audit
            .iter()
            .any(|line| line.starts_with("SPEND ") && line.contains("model=eleven_v3")),
        "SPEND log must record eleven_v3 model: {audit:?}"
    );
    assert!(
        audit
            .iter()
            .any(|line| line.contains("profile=eleven_v3/character/whisper")),
        "SPEECH synthesized log must record whisper profile: {audit:?}"
    );
}

#[tokio::test]
async fn elevenlabs_port_falls_back_from_v3_to_flash_with_clean_text_and_accurate_spend() {
    use df_providers::{
        CandidateRouteId, ELEVEN_TTS_MODEL, ELEVEN_V3_TTS_MODEL, ProviderLimits, VoiceDelivery,
        registered_speech_provider,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::limits::{
        MAXIMUM_PROVIDER_REQUEST_BYTES, MAXIMUM_PROVIDER_RESPONSE_BYTES, SPEECH_DEADLINE,
    };
    use super::provider::{ElevenLabsPort, SpeechPort};
    use super::service::{Speech, VoiceAge, VoiceGender, VoiceProfile};

    // Loopback server: rejects first request (eleven_v3) with HTTP 400 and serves second
    // request (eleven_flash_v2_5 fallback) with HTTP 200 audio/mpeg.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let mut bodies: Vec<serde_json::Value> = Vec::new();
        for attempt in 0..2 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut raw = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end = loop {
                let n = socket.read(&mut chunk).await.unwrap();
                assert!(n > 0, "unexpected EOF before headers");
                raw.extend_from_slice(&chunk[..n]);
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
            };
            let headers = String::from_utf8_lossy(&raw[..header_end]);
            let content_len = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.trim()
                        .eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            while raw.len() < header_end + content_len {
                let n = socket.read(&mut chunk).await.unwrap();
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&chunk[..n]);
            }
            let parsed: serde_json::Value =
                serde_json::from_slice(&raw[header_end..header_end + content_len]).unwrap();
            bodies.push(parsed);

            if attempt == 0 {
                let err_body = concat!(
                    r#"{"detail":{"type":"invalid_request","code":"voice_not_supported","#,
                    r#""message":"Voice incompatible with eleven_v3"}}"#
                )
                .as_bytes();
                let head = format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    err_body.len()
                );
                socket.write_all(head.as_bytes()).await.unwrap();
                socket.write_all(err_body).await.unwrap();
            } else {
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    FAKE_MP3.len()
                );
                socket.write_all(head.as_bytes()).await.unwrap();
                socket.write_all(FAKE_MP3).await.unwrap();
            }
        }
        bodies
    });

    let limits = ProviderLimits::new(
        SPEECH_DEADLINE,
        MAXIMUM_PROVIDER_REQUEST_BYTES,
        MAXIMUM_PROVIDER_RESPONSE_BYTES,
    )
    .build();
    let tts = registered_speech_provider(CandidateRouteId::ElevenFlashV25Tts, "test-key", limits)
        .unwrap()
        .for_loopback_fixture(addr)
        .unwrap();
    let stt = registered_speech_provider(CandidateRouteId::ElevenScribeV2Stt, "test-key", limits)
        .unwrap()
        .for_loopback_fixture(addr)
        .unwrap();
    let port: Arc<dyn SpeechPort> = Arc::new(ElevenLabsPort::from_providers(tts, stt));

    let running = start(&STARTER_FILES).await;
    // Stock female voice Sarah is reused without querying `GET /v1/voices`.
    running.write_asset(
        "voices.json",
        r#"{"default": "voice-default-id", "voices": {"innkeeper": "EXAVITQu4vr4xnSDxMaL"}}"#,
    );
    running.switch_speech_on();
    let speech = Speech::new(Arc::clone(&running.state), port);

    let line = "Meet me behind the stable."; // 26 chars
    let voiced = speech
        .speak_as(
            "innkeeper",
            VoiceProfile::new(VoiceGender::Female, VoiceAge::Adult)
                .with_delivery(VoiceDelivery::Whisper),
            line,
        )
        .await
        .expect("voiced via fallback");

    let Voiced::Played { voice_profile, .. } = voiced else {
        panic!("expected fallback Voiced::Played, got {voiced:?}");
    };
    assert_eq!(
        voice_profile,
        format!("{ELEVEN_TTS_MODEL}/character"),
        "fallback clip profile must reflect eleven_flash_v2_5, not eleven_v3"
    );

    let sent = server.await.unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["model_id"], ELEVEN_V3_TTS_MODEL);
    assert_eq!(sent[0]["text"], "[whispers] Meet me behind the stable.");
    assert_eq!(
        sent[0]["voice_settings"]["stability"],
        serde_json::json!(0.0)
    );
    assert!(sent[0]["voice_settings"].get("speed").is_none());

    assert_eq!(sent[1]["model_id"], ELEVEN_TTS_MODEL);
    assert_eq!(
        sent[1]["text"], line,
        "fallback to eleven_flash_v2_5 must send clean untagged text"
    );
    assert!(sent[1]["voice_settings"].get("speed").is_some());
    assert!(sent[1]["voice_settings"].get("stability").is_none());

    // Fallback billed at eleven_flash_v2_5 rate (26 * 150 = 3_900 micro-USD).
    assert_eq!(speech.spend().tts_spent_micro_dollars, 26 * 150);
    let audit: Vec<String> = running
        .state
        .log()
        .after_sequence(0, usize::MAX)
        .into_iter()
        .map(|entry| entry.text)
        .collect();
    assert!(
        audit
            .iter()
            .any(|entry| entry.starts_with("SPEND ") && entry.contains("model=eleven_flash_v2_5")),
        "SPEND log must record fallback model eleven_flash_v2_5: {audit:?}"
    );
}

#[tokio::test]
async fn elevenlabs_port_expression_uses_creative_stability_and_strips_tags_on_flash_fallback() {
    use df_providers::{
        CandidateRouteId, ELEVEN_TTS_MODEL, ELEVEN_V3_TTS_MODEL, ProviderLimits, VoiceDelivery,
        VoiceExpression, registered_speech_provider,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::limits::{
        MAXIMUM_PROVIDER_REQUEST_BYTES, MAXIMUM_PROVIDER_RESPONSE_BYTES, SPEECH_DEADLINE,
    };
    use super::provider::{ElevenLabsPort, SpeechPort};
    use super::service::{Speech, VoiceAge, VoiceGender, VoiceProfile};

    // Loopback server handling 3 requests:
    // 1. High-intensity Solemn (75) -> HTTP 200 on eleven_v3 (Creative stability 0.0 + tags kept)
    // 2. High-intensity Warm (80) with inline tags -> HTTP 400 on eleven_v3
    // 3. Fallback on eleven_flash_v2_5 -> HTTP 200 (inline tags stripped!)
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let mut bodies: Vec<serde_json::Value> = Vec::new();
        for attempt in 0..3 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut raw = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end = loop {
                let n = socket.read(&mut chunk).await.unwrap();
                assert!(n > 0, "unexpected EOF before headers");
                raw.extend_from_slice(&chunk[..n]);
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
            };
            let headers = String::from_utf8_lossy(&raw[..header_end]);
            let content_len = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.trim()
                        .eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            while raw.len() < header_end + content_len {
                let n = socket.read(&mut chunk).await.unwrap();
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&chunk[..n]);
            }
            let parsed: serde_json::Value =
                serde_json::from_slice(&raw[header_end..header_end + content_len]).unwrap();
            bodies.push(parsed);

            if attempt == 1 {
                let err_body = concat!(
                    r#"{"detail":{"type":"invalid_request","code":"voice_not_supported","#,
                    r#""message":"Voice incompatible with eleven_v3"}}"#
                )
                .as_bytes();
                let head = format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    err_body.len()
                );
                socket.write_all(head.as_bytes()).await.unwrap();
                socket.write_all(err_body).await.unwrap();
            } else {
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    FAKE_MP3.len()
                );
                socket.write_all(head.as_bytes()).await.unwrap();
                socket.write_all(FAKE_MP3).await.unwrap();
            }
        }
        bodies
    });

    let limits = ProviderLimits::new(
        SPEECH_DEADLINE,
        MAXIMUM_PROVIDER_REQUEST_BYTES,
        MAXIMUM_PROVIDER_RESPONSE_BYTES,
    )
    .build();
    let tts = registered_speech_provider(CandidateRouteId::ElevenFlashV25Tts, "test-key", limits)
        .unwrap()
        .for_loopback_fixture(addr)
        .unwrap();
    let stt = registered_speech_provider(CandidateRouteId::ElevenScribeV2Stt, "test-key", limits)
        .unwrap()
        .for_loopback_fixture(addr)
        .unwrap();
    let port: Arc<dyn SpeechPort> = Arc::new(ElevenLabsPort::from_providers(tts, stt));

    let running = start(&STARTER_FILES).await;
    running.write_asset(
        "voices.json",
        r#"{"default": "voice-default-id", "voices": {"innkeeper": "EXAVITQu4vr4xnSDxMaL", "narrator": "JBFqnCBsd6RMkjVDRZzb"}}"#,
    );
    running.switch_speech_on();
    let speech = Speech::new(Arc::clone(&running.state), port);

    // 1. High-intensity Solemn uses Creative stability (0.0), preserves inline cues, and gets /high profile.
    let solemn = speech
        .speak_as(
            "innkeeper",
            VoiceProfile::new(VoiceGender::Female, VoiceAge::Adult)
                .with_delivery(VoiceDelivery::Solemn)
                .with_intensity(75),
            "[sighs heavily] The harbor bell tolled twice.",
        )
        .await
        .expect("solemn voiced");
    let Voiced::Played {
        voice_profile: solemn_profile,
        ..
    } = solemn
    else {
        panic!("expected Voiced::Played, got {solemn:?}");
    };
    assert_eq!(
        solemn_profile,
        format!("{ELEVEN_V3_TTS_MODEL}/character/solemn/high")
    );

    // 2. Fallback from v3 to Flash v2.5 strips inline `[chuckles warmly]` tag cleanly!
    let warm_fallback = speech
        .narrate_with_expression(
            "[chuckles warmly] Pull up a chair, friend.",
            VoiceExpression::with_intensity(VoiceDelivery::Warm, 80),
        )
        .await
        .expect("narrate voiced via fallback");
    let Voiced::Played {
        voice_profile: fallback_profile,
        ..
    } = warm_fallback
    else {
        panic!("expected fallback Voiced::Played, got {warm_fallback:?}");
    };
    assert_eq!(fallback_profile, format!("{ELEVEN_TTS_MODEL}/character"));

    let sent = server.await.unwrap();
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[0]["model_id"], ELEVEN_V3_TTS_MODEL);
    assert_eq!(
        sent[0]["text"],
        "[sighs heavily] The harbor bell tolled twice."
    );
    assert_eq!(
        sent[0]["voice_settings"]["stability"],
        serde_json::json!(0.0)
    );

    assert_eq!(sent[1]["model_id"], ELEVEN_V3_TTS_MODEL);
    assert_eq!(
        sent[1]["text"],
        "[chuckles warmly] Pull up a chair, friend."
    );
    assert_eq!(
        sent[1]["voice_settings"]["stability"],
        serde_json::json!(0.0)
    );

    assert_eq!(sent[2]["model_id"], ELEVEN_TTS_MODEL);
    assert_eq!(
        sent[2]["text"], "Pull up a chair, friend.",
        "Flash v2.5 fallback MUST strip inline v3 tags so it never speaks them aloud"
    );
}
