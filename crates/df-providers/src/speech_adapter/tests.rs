//! Unit tests for the native ElevenLabs speech adapter.

use std::{net::SocketAddr, time::Duration};

use serde_json::Value;

use df_model::checkpoint::{Basis, ContentDigest, ExecutionMode, JobId};
use df_provider_api::{
    CheckedRequest, RequestBinding, RequestIdentity, RequestLimits, RequestModality,
    RequestOwnerState, RequestUsage, SttSemantics, TtsSemantics,
};
use df_types::{
    LocaleTag, OperationId, RecoveryEpoch, RevisionLabel, RunId, SessionId, SessionRevision, Usage,
    UsageUnit,
};

use crate::http_contract::lowercase_hex;
use crate::{CandidateRouteId, NativeHttpLimits, ProviderFailureClass};

use super::config::{MAXIMUM_PCM_BYTES, MINIMUM_PCM_BYTES, parse_zrm_flag, tts_speed_json_number};
use super::digest::sha256;
use super::error_classify::{failure_class, format_client_error_line};
use super::types::SpeechObservationBasis;
use super::*;

#[test]
fn sha256_matches_nist_fips_180_4_test_vectors() {
    assert_eq!(
        lowercase_hex(&sha256(b"")),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        lowercase_hex(&sha256(b"abc")),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        lowercase_hex(&sha256(
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
        )),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
    assert_eq!(
        lowercase_hex(&sha256(&[b'a'; 64])),
        "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb"
    );
}

#[test]
fn observation_retains_digest_and_length_without_raw_pcm_bytes() {
    let make_binding = || stt_binding(test_identity());
    let current = make_binding();
    let make_owner = || RequestOwnerState {
        current: Some(&current),
        elapsed: Duration::ZERO,
        cancelled: false,
    };
    let pcm = vec![0x5au8; MINIMUM_PCM_BYTES];
    let usage = RequestUsage::new(
        0,
        Duration::from_millis(100),
        Usage::new(100, UsageUnit::AudioMillisecond),
    );
    let limits = RequestLimits::new(
        MAXIMUM_PCM_BYTES,
        0,
        Duration::from_secs(60),
        Usage::new(60_000, UsageUnit::AudioMillisecond),
    )
    .unwrap();
    let checked = CheckedRequest::new(make_binding(), &pcm, usage, limits, make_owner()).unwrap();
    let observation = NativeSpeechObservation::from_checked(
        CandidateRouteId::ElevenScribeV2Stt,
        SpeechResponseMetadata::default(),
        &checked,
        SpeechObservationBasis::Stt(current.semantic_basis.clone()),
    );
    assert_eq!(observation.request_payload_sha256(), sha256(&pcm));
    assert_eq!(observation.request_payload_bytes(), MINIMUM_PCM_BYTES);
    assert!(observation.matches_stt(&checked));

    // Mutating even a single byte of PCM audio fails matching.
    let mut altered = pcm.clone();
    altered[123] ^= 0x01;
    let other = CheckedRequest::new(make_binding(), &altered, usage, limits, make_owner()).unwrap();
    assert!(!observation.matches_stt(&other));

    // Different payload length also fails matching.
    let longer = vec![0x5au8; MINIMUM_PCM_BYTES + 2];
    let other_len =
        CheckedRequest::new(make_binding(), &longer, usage, limits, make_owner()).unwrap();
    assert!(!observation.matches_stt(&other_len));
}

async fn capture_request(
    content_type: &'static str,
    body: Vec<u8>,
) -> (SocketAddr, tokio::task::JoinHandle<(String, Vec<u8>)>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut raw = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            let n = socket.read(&mut chunk).await.unwrap();
            assert!(n > 0, "unexpected EOF before HTTP headers");
            raw.extend_from_slice(&chunk[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let header_text = String::from_utf8_lossy(&raw[..header_end]).into_owned();
        let content_len = header_text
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
        let reply_head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        socket.write_all(reply_head.as_bytes()).await.unwrap();
        socket.write_all(&body).await.unwrap();
        let request_line = header_text.lines().next().unwrap_or_default().to_owned();
        let request_body = raw[header_end..header_end + content_len].to_vec();
        (request_line, request_body)
    });
    (addr, handle)
}

fn test_http_limits() -> NativeHttpLimits {
    NativeHttpLimits {
        connect_timeout: Duration::from_secs(2),
        read_timeout: Duration::from_secs(5),
        total_timeout: Duration::from_secs(5),
        maximum_request_bytes: 32_768,
        maximum_response_bytes: 32_768,
        maximum_header_bytes: 4096,
        maximum_chunks: 1024,
    }
}

fn test_identity() -> RequestIdentity {
    RequestIdentity {
        basis: Basis {
            session: SessionId::from_bytes(&[1; 16]).unwrap(),
            run: RunId::from_bytes(&[2; 16]).unwrap(),
            revision: SessionRevision::new(RecoveryEpoch::new(1).unwrap(), 2),
        },
        job: JobId::from_bytes(&[3; 16]).unwrap(),
        operation: OperationId::from_bytes(&[4; 16]).unwrap(),
        generation: 1,
    }
}

fn stt_binding(identity: RequestIdentity) -> RequestBinding<ElevenSttBasis> {
    RequestBinding {
        identity,
        semantic_basis: ElevenSttBasis {
            modality: RequestModality::Stt,
            source: ContentDigest([5; 32]),
            rights_revision: RevisionLabel::new(Some("r")).unwrap(),
            output_format_revision: RevisionLabel::new(Some("f")).unwrap(),
            semantic: SttSemantics {
                locale: LocaleTag::parse("en-US").unwrap(),
                audio_format: SpeechInputFormat::PcmS16Le16Mono,
                transcript_profile: SpeechTranscriptProfile::FinalWords,
                keyterms: Vec::new(),
            },
        },
        mode: ExecutionMode::Live,
        deadline: Duration::from_secs(5),
    }
}

fn speech_fixture(
    text: &str,
    digest_byte: u8,
) -> (RequestBinding<ElevenSpeechBasis>, ElevenSpeechRequest) {
    let make_binding = || RequestBinding {
        identity: test_identity(),
        semantic_basis: ElevenSpeechBasis {
            modality: RequestModality::Tts,
            source: ContentDigest([digest_byte; 32]),
            rights_revision: RevisionLabel::new(Some("r")).unwrap(),
            output_format_revision: RevisionLabel::new(Some("f")).unwrap(),
            semantic: TtsSemantics {
                locale: LocaleTag::parse("en-US").unwrap(),
                text: text.to_owned(),
                voice: "voice-1".to_owned(),
                output_format: SpeechOutputFormat::Mp3At22050Hz32Kbps,
                pcm_format: None,
                timebase: None,
            },
        },
        mode: ExecutionMode::Live,
        deadline: Duration::from_secs(5),
    };
    let current = make_binding();
    let owner = RequestOwnerState {
        current: Some(&current),
        elapsed: Duration::ZERO,
        cancelled: false,
    };
    let request = ElevenSpeechRequest::new(
        make_binding(),
        text.as_bytes(),
        RequestUsage::new(
            0,
            Duration::ZERO,
            Usage::new(text.chars().count() as u128, UsageUnit::Character),
        ),
        RequestLimits::new(
            32_768,
            0,
            Duration::ZERO,
            Usage::new(10_000, UsageUnit::Character),
        )
        .unwrap(),
        owner,
    )
    .unwrap();
    (current, request)
}

fn tts_fixture_provider(addr: SocketAddr) -> NativeSpeechProvider {
    NativeSpeechProvider::new(
        CandidateRouteId::ElevenFlashV25Tts,
        "test-credential",
        test_http_limits(),
    )
    .unwrap()
    .for_loopback_fixture(addr)
    .unwrap()
}

#[test]
fn zrm_flag_defaults_false_and_accepts_explicit_opt_in() {
    assert!(!parse_zrm_flag(None));
    assert!(!parse_zrm_flag(Some("")));
    assert!(!parse_zrm_flag(Some("false")));
    assert!(!parse_zrm_flag(Some("0")));
    assert!(parse_zrm_flag(Some("true")));
    assert!(parse_zrm_flag(Some(" TRUE ")));
    assert!(parse_zrm_flag(Some("1")));
}

#[test]
fn client_error_logging_surfaces_detail_status_and_message_without_secrets() {
    let zrm_error = serde_json::json!({
        "detail": {
            "status": "only_for_enterprise",
            "message": "Only users from the enterprise or trial tier can use ZRM mode.\n"
        }
    });
    assert_eq!(failure_class(403, &zrm_error), ProviderFailureClass::Denied);
    let line = format_client_error_line("speech_to_text", 403, &zrm_error).unwrap();
    assert!(line.contains("operation=speech_to_text"), "{line}");
    assert!(line.contains("status=403"), "{line}");
    assert!(line.contains("detail_status=only_for_enterprise"), "{line}");
    assert!(line.contains("enterprise or trial tier"), "{line}");
    assert!(!line.contains('\n'), "must be single-line: {line}");
    assert!(format_client_error_line("speech_to_text", 500, &zrm_error).is_none());
}

#[tokio::test]
async fn transcribe_omits_enable_logging_by_default_and_sends_it_when_zrm_enabled() {
    let reply = serde_json::json!({
        "language_code": "eng",
        "language_probability": 0.99,
        "text": "hello",
        "words": [
            {"text": "hello", "type": "word", "logprob": -0.1, "start": 0.0, "end": 0.09}
        ]
    });
    let current = stt_binding(test_identity());
    let make_owner = || RequestOwnerState {
        current: Some(&current),
        elapsed: Duration::ZERO,
        cancelled: false,
    };
    let pcm = vec![0u8; MINIMUM_PCM_BYTES];
    let request = ElevenSttRequest::new(
        stt_binding(test_identity()),
        &pcm,
        RequestUsage::new(
            0,
            Duration::from_millis(100),
            Usage::new(100, UsageUnit::AudioMillisecond),
        ),
        RequestLimits::new(
            MAXIMUM_PCM_BYTES,
            0,
            Duration::from_secs(60),
            Usage::new(60_000, UsageUnit::AudioMillisecond),
        )
        .unwrap(),
        make_owner(),
    )
    .unwrap();

    for (zrm, expected) in [
        (false, "POST /v1/speech-to-text HTTP/1.1"),
        (
            true,
            "POST /v1/speech-to-text?enable_logging=false HTTP/1.1",
        ),
    ] {
        let (addr, handle) =
            capture_request("application/json", serde_json::to_vec(&reply).unwrap()).await;
        let provider = NativeSpeechProvider::new(
            CandidateRouteId::ElevenScribeV2Stt,
            "test-credential",
            test_http_limits(),
        )
        .unwrap()
        .for_loopback_fixture(addr)
        .unwrap()
        .with_zrm(zrm);

        let _ = provider
            .transcribe(&request, make_owner(), std::future::pending())
            .await
            .unwrap();
        let (request_line, _) = handle.await.unwrap();
        assert_eq!(request_line, expected);
    }
}

#[tokio::test]
async fn speak_omits_enable_logging_by_default_and_sends_it_when_zrm_enabled() {
    let (current, request) = speech_fixture("Hello adventurer.", 5);
    let make_owner = || RequestOwnerState {
        current: Some(&current),
        elapsed: Duration::ZERO,
        cancelled: false,
    };

    for (zrm, expected) in [
        (
            false,
            "POST /v1/text-to-speech/voice-1/stream?output_format=mp3_22050_32 HTTP/1.1",
        ),
        (
            true,
            concat!(
                "POST /v1/text-to-speech/voice-1/stream",
                "?output_format=mp3_22050_32&enable_logging=false HTTP/1.1"
            ),
        ),
    ] {
        let (addr, handle) = capture_request("audio/mpeg", b"ID3-audio".to_vec()).await;
        let provider = tts_fixture_provider(addr).with_zrm(zrm);

        let _ = provider
            .speak(&request, make_owner(), std::future::pending())
            .await
            .unwrap();
        let (request_line, _) = handle.await.unwrap();
        assert_eq!(request_line, expected);
    }
}

#[test]
fn tts_speed_defaults_to_1_08_clamps_to_elevenlabs_bounds_and_falls_back_on_invalid() {
    assert!((NativeSpeechProvider::parse_tts_speed(None) - 1.08).abs() < f32::EPSILON);
    assert!((NativeSpeechProvider::parse_tts_speed(Some("")) - 1.08).abs() < f32::EPSILON);
    assert!((NativeSpeechProvider::parse_tts_speed(Some("  ")) - 1.08).abs() < f32::EPSILON);
    assert!((NativeSpeechProvider::parse_tts_speed(Some("fast")) - 1.08).abs() < f32::EPSILON);
    assert!((NativeSpeechProvider::parse_tts_speed(Some("NaN")) - 1.08).abs() < f32::EPSILON);
    assert!((NativeSpeechProvider::parse_tts_speed(Some("inf")) - 1.08).abs() < f32::EPSILON);
    assert!((NativeSpeechProvider::parse_tts_speed(Some("-inf")) - 1.08).abs() < f32::EPSILON);
    assert!((NativeSpeechProvider::parse_tts_speed(Some("0.2")) - 0.7).abs() < f32::EPSILON);
    assert!((NativeSpeechProvider::parse_tts_speed(Some("-1.0")) - 0.7).abs() < f32::EPSILON);
    assert!((NativeSpeechProvider::parse_tts_speed(Some("0.7")) - 0.7).abs() < f32::EPSILON);
    assert!((NativeSpeechProvider::parse_tts_speed(Some(" 1.0 ")) - 1.0).abs() < f32::EPSILON);
    assert!((NativeSpeechProvider::parse_tts_speed(Some("1.15")) - 1.15).abs() < 1e-6);
    assert!((NativeSpeechProvider::parse_tts_speed(Some("1.2")) - 1.2).abs() < f32::EPSILON);
    assert!((NativeSpeechProvider::parse_tts_speed(Some("1.8")) - 1.2).abs() < f32::EPSILON);
    assert_eq!(tts_speed_json_number(1.2), 1.2);
    assert_eq!(tts_speed_json_number(0.7), 0.7);
    assert_eq!(tts_speed_json_number(f32::NAN), 1.08);
}

#[tokio::test]
async fn speak_sends_voice_settings_speed_with_clamping_and_nan_fallback() {
    let (current, request) = speech_fixture("Keep your lantern raised.", 5);
    let make_owner = || RequestOwnerState {
        current: Some(&current),
        elapsed: Duration::ZERO,
        cancelled: false,
    };

    for (configured, expected_speed) in [
        (None, 1.08),
        (Some(0.85), 0.85),
        (Some(1.0), 1.0),
        (Some(0.3), 0.7),
        (Some(1.9), 1.2),
        (Some(f32::NAN), 1.08),
    ] {
        let (addr, handle) = capture_request("audio/mpeg", b"ID3-audio".to_vec()).await;
        let mut provider = tts_fixture_provider(addr);
        if let Some(speed) = configured {
            provider = provider.with_tts_speed(speed);
        }
        let _ = provider
            .speak(&request, make_owner(), std::future::pending())
            .await
            .unwrap();
        let (_, body) = handle.await.unwrap();
        let sent: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            sent["voice_settings"]["speed"],
            serde_json::json!(expected_speed)
        );
    }
}

#[test]
fn voice_delivery_closed_labels_serde_tags_and_stability_bounds() {
    assert_eq!(VoiceDelivery::default(), VoiceDelivery::Neutral);
    assert_eq!(VoiceDelivery::ALL.len(), 12);
    for delivery in VoiceDelivery::ALL {
        let key = delivery.as_str();
        assert_eq!(delivery.key(), key);
        assert_eq!(VoiceDelivery::parse_label(key), Some(delivery));
        assert_eq!(
            VoiceDelivery::parse_label(&format!("  {}  ", key.to_ascii_uppercase())),
            Some(delivery)
        );
        assert_eq!(VoiceDelivery::from_key(key), Some(delivery));
        let serialized = serde_json::to_value(delivery).unwrap();
        assert_eq!(serialized, serde_json::json!(key));
        let roundtrip: VoiceDelivery = serde_json::from_value(serialized).unwrap();
        assert_eq!(roundtrip, delivery);
        let stability = delivery.eleven_v3_stability();
        assert!(
            stability == 0.0 || stability == 0.5,
            "eleven_v3 stability must be discrete 0.0 or 0.5 for {delivery:?}"
        );
    }
    assert_eq!(VoiceDelivery::parse_label("unknown"), None);
    assert!(serde_json::from_str::<VoiceDelivery>("\"WHISPER\"").is_err());

    assert!(!VoiceDelivery::Neutral.is_expressive());
    assert_eq!(VoiceDelivery::Neutral.eleven_v3_tag(), None);
    assert_eq!(
        VoiceDelivery::Neutral.apply_v3_tag("Keep your voice down."),
        "Keep your voice down."
    );

    assert!(VoiceDelivery::Whisper.is_expressive());
    assert_eq!(VoiceDelivery::Whisper.eleven_v3_tag(), Some("[whispers]"));
    assert_eq!(VoiceDelivery::Whisper.eleven_v3_stability(), 0.0);
    assert_eq!(
        VoiceDelivery::Whisper.apply_v3_tag("Keep your voice down."),
        "[whispers] Keep your voice down."
    );
    assert_eq!(
        VoiceDelivery::Whisper.apply_v3_tag("[whispers] Keep your voice down."),
        "[whispers] Keep your voice down."
    );

    assert_eq!(VoiceDelivery::Hushed.eleven_v3_tag(), Some("[softly]"));
    assert_eq!(VoiceDelivery::Hushed.eleven_v3_stability(), 0.5);
    assert_eq!(VoiceDelivery::Urgent.eleven_v3_tag(), Some("[urgently]"));
    assert_eq!(VoiceDelivery::Urgent.eleven_v3_stability(), 0.5);
    assert_eq!(
        VoiceDelivery::Frightened.eleven_v3_tag(),
        Some("[nervously]")
    );
    assert_eq!(VoiceDelivery::Frightened.eleven_v3_stability(), 0.0);
    assert_eq!(VoiceDelivery::Angry.eleven_v3_tag(), Some("[angrily]"));
    assert_eq!(VoiceDelivery::Angry.eleven_v3_stability(), 0.0);
    assert_eq!(VoiceDelivery::Shouting.eleven_v3_tag(), Some("[shouts]"));
    assert_eq!(VoiceDelivery::Shouting.eleven_v3_stability(), 0.0);
    assert_eq!(VoiceDelivery::Warm.eleven_v3_tag(), Some("[warmly]"));
    assert_eq!(VoiceDelivery::Warm.eleven_v3_stability(), 0.5);
    assert_eq!(
        VoiceDelivery::Sarcastic.eleven_v3_tag(),
        Some("[sarcastically]")
    );
    assert_eq!(VoiceDelivery::Sarcastic.eleven_v3_stability(), 0.0);
    assert_eq!(VoiceDelivery::Solemn.eleven_v3_tag(), Some("[solemnly]"));
    assert_eq!(VoiceDelivery::Solemn.eleven_v3_stability(), 0.5);
    assert_eq!(
        VoiceDelivery::Amused.eleven_v3_tag(),
        Some("[laughs softly]")
    );
    assert_eq!(VoiceDelivery::Amused.eleven_v3_stability(), 0.0);
    assert_eq!(VoiceDelivery::Weary.eleven_v3_tag(), Some("[sighs]"));
    assert_eq!(VoiceDelivery::Weary.eleven_v3_stability(), 0.5);
}

#[tokio::test]
async fn speak_with_delivery_routes_neutral_to_flash_and_expressive_to_v3_without_speed() {
    let text = "Keep your voice down.";
    let (current, request) = speech_fixture(text, 5);
    let make_owner = || RequestOwnerState {
        current: Some(&current),
        elapsed: Duration::ZERO,
        cancelled: false,
    };

    // 1. Neutral routes to eleven_flash_v2_5 with speed and clean untagged text.
    let (addr, handle) = capture_request("audio/mpeg", b"ID3-audio".to_vec()).await;
    let _ = tts_fixture_provider(addr)
        .speak_with_delivery(
            &request,
            make_owner(),
            std::future::pending(),
            VoiceDelivery::Neutral,
        )
        .await
        .unwrap();
    let (_, neutral_raw) = handle.await.unwrap();
    let neutral_body: Value = serde_json::from_slice(&neutral_raw).unwrap();
    assert_eq!(neutral_body["model_id"], ELEVEN_TTS_MODEL);
    assert_eq!(neutral_body["text"], text);
    assert_eq!(neutral_body["language_code"], ELEVEN_TTS_LANGUAGE);
    assert!(neutral_body["voice_settings"].get("speed").is_some());
    assert!(neutral_body["voice_settings"].get("stability").is_none());

    // 2. Whisper routes to eleven_v3 with [whispers], stability 0.0, and NO speed key.
    let (addr, handle) = capture_request("audio/mpeg", b"ID3-audio".to_vec()).await;
    let _ = tts_fixture_provider(addr)
        .speak_with_delivery(
            &request,
            make_owner(),
            std::future::pending(),
            VoiceDelivery::Whisper,
        )
        .await
        .unwrap();
    let (_, whisper_raw) = handle.await.unwrap();
    let whisper_body: Value = serde_json::from_slice(&whisper_raw).unwrap();
    assert_eq!(whisper_body["model_id"], ELEVEN_V3_TTS_MODEL);
    assert_eq!(whisper_body["text"], "[whispers] Keep your voice down.");
    assert_eq!(whisper_body["language_code"], ELEVEN_TTS_LANGUAGE);
    assert_eq!(
        whisper_body["voice_settings"]["stability"],
        serde_json::json!(0.0)
    );
    assert!(
        whisper_body["voice_settings"].get("speed").is_none(),
        "eleven_v3 must not send voice_settings.speed"
    );

    // 3. Solemn routes to eleven_v3 with [solemnly], stability 0.5, and NO speed key.
    let (addr, handle) = capture_request("audio/mpeg", b"ID3-audio".to_vec()).await;
    let _ = tts_fixture_provider(addr)
        .speak_with_delivery(
            &request,
            make_owner(),
            std::future::pending(),
            VoiceDelivery::Solemn,
        )
        .await
        .unwrap();
    let (_, solemn_raw) = handle.await.unwrap();
    let solemn_body: Value = serde_json::from_slice(&solemn_raw).unwrap();
    assert_eq!(solemn_body["model_id"], ELEVEN_V3_TTS_MODEL);
    assert_eq!(solemn_body["text"], "[solemnly] Keep your voice down.");
    assert_eq!(
        solemn_body["voice_settings"]["stability"],
        serde_json::json!(0.5)
    );
    assert!(solemn_body["voice_settings"].get("speed").is_none());
}

#[test]
fn v3_audio_tag_detection_recognizes_valid_tags_and_ignores_non_tag_brackets() {
    for tagged in [
        "[sighs] Long day.",
        "[whispers] Keep your voice down.",
        "[voice trembling] Do not look behind you.",
        "[chuckles warmly] Pull up a chair.",
        "Wait... [pauses] did you hear that?",
        "[exhales heavily] We made it.",
        "[short-lived gasp] There!",
        "[can't stop laughing] That worked!",
        "[ha] Nice try.",
        &format!("[{}] Boundary length.", "a".repeat(36)),
        "[unclosed [sighs] still detected.",
    ] {
        assert!(
            has_v3_audio_tags(tagged),
            "expected valid v3 audio tag in {tagged:?}"
        );
    }

    for untagged in [
        "Keep your voice down.",
        "Empty [] brackets.",
        "Single [a] letter.",
        "Roll [12] for initiative.",
        "Status [HP: 5] remaining.",
        "Bonus [+2] to hit.",
        "Blank [   ] spaces.",
        "Dashes [---] only.",
        "Hyphen start [-sighs] invalid.",
        "Single alpha [a-] invalid.",
        "Newline [sighs\nnow] invalid.",
        &format!("[{}] Too long.", "a".repeat(37)),
    ] {
        assert!(
            !has_v3_audio_tags(untagged),
            "expected no valid v3 audio tag in {untagged:?}"
        );
    }
}

#[test]
fn strip_v3_audio_tags_removes_cues_and_normalizes_whitespace_while_preserving_regular_text() {
    let cases = [
        ("Keep your voice down.", "Keep your voice down."),
        (
            "Take [12] damage, [HP: 5] left.",
            "Take [12] damage, [HP: 5] left.",
        ),
        ("[whispers] Keep your voice down.", "Keep your voice down."),
        (
            "  [sighs] [whispers] Keep your voice down.",
            "Keep your voice down.",
        ),
        (
            "[sighs][whispers] Keep your voice down.",
            "Keep your voice down.",
        ),
        (
            "Wait... [whispers] someone is here.",
            "Wait... someone is here.",
        ),
        (
            "I thought  [pauses]  we were safe.",
            "I thought we were safe.",
        ),
        ("Hello  [sighs]  [whispers]  world.", "Hello world."),
        ("No [pauses], wait.", "No, wait."),
        ("Run [gasps]!", "Run!"),
        ("Who's there [whispers]?", "Who's there?"),
        (
            "Listen [clears throat]: we leave at dawn.",
            "Listen: we leave at dawn.",
        ),
        ("I tried [sighs].", "I tried."),
        ("Wait [pauses]...", "Wait..."),
        ("\"[whispers] Come closer.\"", "\"Come closer.\""),
        (
            "\"Come closer.\" [sighs] He paused.",
            "\"Come closer.\" He paused.",
        ),
        (
            "He said [whispers] \"Come closer.\"",
            "He said \"Come closer.\"",
        ),
        ("\"Come closer [whispers]\"", "\"Come closer\""),
        ("([whispers] quietly)", "(quietly)"),
        ("We should go. [sighs]", "We should go."),
        ("[sighs]", ""),
        ("[sighs] [whispers]", ""),
        (
            "[sighs] First line.\n[whispers] Second line.",
            "First line.\nSecond line.",
        ),
        (
            "First line. [sighs]\nSecond line.",
            "First line.\nSecond line.",
        ),
        (
            "[urgently] You take [12] damage, [HP: 5] left!",
            "You take [12] damage, [HP: 5] left!",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(
            strip_v3_audio_tags(input),
            expected,
            "unexpected stripped output for {input:?}"
        );
    }
}

#[test]
fn apply_v3_tag_avoids_double_prefixing_existing_or_matching_v3_tags() {
    assert_eq!(
        VoiceDelivery::Whisper.apply_v3_tag("[sighs heavily] Keep your voice down."),
        "[sighs heavily] Keep your voice down."
    );
    assert_eq!(
        VoiceDelivery::Weary.apply_v3_tag("  [exhales heavily] Long road ahead."),
        "  [exhales heavily] Long road ahead."
    );
    assert_eq!(
        VoiceDelivery::Urgent.apply_v3_tag("Wait... [whispers] someone is here."),
        "[urgently] Wait... [whispers] someone is here."
    );
    assert_eq!(
        VoiceDelivery::Whisper.apply_v3_tag("Wait... [whispers] someone is here."),
        "Wait... [whispers] someone is here."
    );
    assert_eq!(
        VoiceDelivery::Urgent.apply_v3_tag("[12] steps remain."),
        "[urgently] [12] steps remain."
    );
    assert_eq!(
        VoiceDelivery::Neutral.apply_v3_tag("[sighs] Keep your voice down."),
        "[sighs] Keep your voice down."
    );
}

#[test]
fn voice_expression_intensity_elevates_natural_deliveries_to_creative_stability() {
    assert_eq!(
        VoiceExpression::default(),
        VoiceExpression {
            delivery: VoiceDelivery::Neutral,
            intensity: None,
        }
    );
    assert_eq!(VoiceExpression::default().eleven_v3_stability(), 0.5);

    for delivery in VoiceDelivery::ALL {
        assert_eq!(
            VoiceExpression::from_delivery(delivery).eleven_v3_stability(),
            delivery.eleven_v3_stability()
        );
    }

    for natural in [
        VoiceDelivery::Neutral,
        VoiceDelivery::Hushed,
        VoiceDelivery::Urgent,
        VoiceDelivery::Warm,
        VoiceDelivery::Solemn,
        VoiceDelivery::Weary,
    ] {
        assert_eq!(
            VoiceExpression::with_intensity(natural, 0).eleven_v3_stability(),
            0.5
        );
        assert_eq!(
            VoiceExpression::with_intensity(natural, 59).eleven_v3_stability(),
            0.5
        );
        assert_eq!(
            VoiceExpression::with_intensity(natural, 60).eleven_v3_stability(),
            0.0
        );
        assert_eq!(
            VoiceExpression::with_intensity(natural, 100).eleven_v3_stability(),
            0.0
        );
    }

    assert_eq!(
        VoiceExpression::with_intensity(VoiceDelivery::Whisper, 20).eleven_v3_stability(),
        0.0
    );
    let clamped = VoiceExpression::with_intensity(VoiceDelivery::Solemn, 150);
    assert_eq!(clamped.intensity, Some(100));
    assert_eq!(clamped.eleven_v3_stability(), 0.0);
}

#[tokio::test]
async fn speak_with_expression_routes_tags_and_intensity_to_v3_and_neutral_to_flash() {
    async fn send_expression(text: &str, expression: VoiceExpression) -> Value {
        let (current, request) = speech_fixture(text, 6);
        let owner = RequestOwnerState {
            current: Some(&current),
            elapsed: Duration::ZERO,
            cancelled: false,
        };
        let (addr, handle) = capture_request("audio/mpeg", b"ID3-audio".to_vec()).await;
        let _ = tts_fixture_provider(addr)
            .speak_with_expression(&request, owner, std::future::pending(), expression)
            .await
            .unwrap();
        let (_, body) = handle.await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    // Plain Neutral text stays on Flash v2.5 with speaking speed and no stability key.
    let plain_neutral = send_expression(
        "Keep your voice down.",
        VoiceExpression::from_delivery(VoiceDelivery::Neutral),
    )
    .await;
    assert_eq!(plain_neutral["model_id"], ELEVEN_TTS_MODEL);
    assert_eq!(plain_neutral["text"], "Keep your voice down.");
    assert!(plain_neutral["voice_settings"].get("speed").is_some());
    assert!(plain_neutral["voice_settings"].get("stability").is_none());

    // Neutral delivery with inline v3 tags routes to eleven_v3 with discrete stability
    // and no speed key.
    let inline_tagged = send_expression(
        "Wait... [whispers] someone is here.",
        VoiceExpression::from_delivery(VoiceDelivery::Neutral),
    )
    .await;
    assert_eq!(inline_tagged["model_id"], ELEVEN_V3_TTS_MODEL);
    assert_eq!(inline_tagged["text"], "Wait... [whispers] someone is here.");
    assert_eq!(
        inline_tagged["voice_settings"]["stability"],
        serde_json::json!(0.5)
    );
    assert!(inline_tagged["voice_settings"].get("speed").is_none());

    // High intensity (>= 60) elevates Solemn to Creative stability (0.0).
    let intense_solemn = send_expression(
        "The oath is broken.",
        VoiceExpression::with_intensity(VoiceDelivery::Solemn, 75),
    )
    .await;
    assert_eq!(intense_solemn["model_id"], ELEVEN_V3_TTS_MODEL);
    assert_eq!(intense_solemn["text"], "[solemnly] The oath is broken.");
    assert_eq!(
        intense_solemn["voice_settings"]["stability"],
        serde_json::json!(0.0)
    );
    assert!(intense_solemn["voice_settings"].get("speed").is_none());

    // Moderate intensity (< 60) keeps Solemn at Natural stability (0.5).
    let calm_solemn = send_expression(
        "The oath is broken.",
        VoiceExpression::with_intensity(VoiceDelivery::Solemn, 40),
    )
    .await;
    assert_eq!(calm_solemn["model_id"], ELEVEN_V3_TTS_MODEL);
    assert_eq!(
        calm_solemn["voice_settings"]["stability"],
        serde_json::json!(0.5)
    );
    assert!(calm_solemn["voice_settings"].get("speed").is_none());

    // Text that already starts with a v3 tag is not double-prefixed.
    let leading_tag = send_expression(
        "[sighs heavily] Keep your voice down.",
        VoiceExpression::from_delivery(VoiceDelivery::Whisper),
    )
    .await;
    assert_eq!(leading_tag["model_id"], ELEVEN_V3_TTS_MODEL);
    assert_eq!(leading_tag["text"], "[sighs heavily] Keep your voice down.");
    assert_eq!(
        leading_tag["voice_settings"]["stability"],
        serde_json::json!(0.0)
    );
    assert!(leading_tag["voice_settings"].get("speed").is_none());
}
