//! ElevenLabs speech route constants, bounds, and runtime environment configuration.

use crate::TextSchemaLimits;

pub(super) const ELEVEN_BASE: &str = "https://api.elevenlabs.io";
/// Environment variable opting into ElevenLabs Zero Retention Mode (`enable_logging=false`).
/// Defaults to `false` because ElevenLabs restricts ZRM to Enterprise/trial tiers (HTTP 403).
const ELEVENLABS_ZRM_ENV: &str = "DF_ELEVENLABS_ZRM";
/// Environment variable controlling ElevenLabs TTS speaking speed (`0.7..=1.2`, default `1.08`).
pub(super) const ELEVENLABS_TTS_SPEED_ENV: &str = "DF_TTS_SPEED";
/// Default ElevenLabs TTS speaking speed (`1.08` — 10% calmer than `1.2` for natural pacing).
pub(super) const DEFAULT_ELEVENLABS_TTS_SPEED: f32 = 1.08;
/// Lowest speaking speed accepted by ElevenLabs `/v1/text-to-speech/:voice/stream`.
pub(super) const MINIMUM_ELEVENLABS_TTS_SPEED: f32 = 0.7;
/// Highest speaking speed accepted by ElevenLabs `/v1/text-to-speech/:voice/stream`.
pub(super) const MAXIMUM_ELEVENLABS_TTS_SPEED: f32 = 1.2;
/// Maximum sanitized length for logged ElevenLabs 4xx error codes and messages.
pub(super) const MAXIMUM_CLIENT_ERROR_CODE_CHARS: usize = 64;
pub(super) const MAXIMUM_CLIENT_ERROR_MESSAGE_CHARS: usize = 160;

/// The text-to-speech model every neutral request is sent with. Callers that key a stored clip
/// read it from here, so a changed model is a changed key.
pub const ELEVEN_TTS_MODEL: &str = "eleven_flash_v2_5";
/// The expressive text-to-speech model used when a non-neutral [`super::VoiceDelivery`] is
/// requested.
pub const ELEVEN_V3_TTS_MODEL: &str = "eleven_v3";
/// The language every text-to-speech request is sent with (`language_code`).
pub const ELEVEN_TTS_LANGUAGE: &str = "en";
/// The speech-to-text model every transcription request is sent with.
pub const ELEVEN_STT_MODEL: &str = "scribe_v2";
/// The language every transcription request is sent with (`language_code`).
pub const ELEVEN_STT_LANGUAGE: &str = "en";

pub(super) const MAXIMUM_STT_KEYTERMS: usize = 32;
pub(super) const MAXIMUM_STT_KEYTERM_CHARACTERS: usize = 49;
// The PCM, transcript, word and text bounds below are pinned by the speech contract tests.
/// The shortest admitted clip: 100 ms of 16 kHz 16-bit mono PCM, in bytes.
pub(super) const MINIMUM_PCM_BYTES: usize = 3200;
/// The longest admitted clip: 60 s of 16 kHz 16-bit mono PCM, in bytes.
pub(super) const MAXIMUM_PCM_BYTES: usize = 1_920_000;
pub(super) const MAXIMUM_TRANSCRIPT_BYTES: usize = 65_536;
pub(super) const MAXIMUM_TRANSCRIPT_WORDS: usize = 4096;
/// The longest text one speech request may voice, in characters.
pub(super) const MAXIMUM_SPEECH_CHARACTERS: usize = 4096;
/// The longest voice id, in bytes.
pub(super) const MAXIMUM_VOICE_ID_BYTES: usize = 128;
/// The longest supplier transcription or error id kept, in bytes.
pub(super) const MAXIMUM_SUPPLIER_ID_BYTES: usize = 256;
/// Nanoseconds of audio in one 16 kHz sample.
pub(super) const NANOSECONDS_PER_SAMPLE: u64 = 62_500;
pub(super) const JSON_LIMITS: TextSchemaLimits = TextSchemaLimits {
    maximum_schema_bytes: 1_048_576,
    maximum_depth: 16,
    maximum_nodes: 65_536,
};
/// Bounds of a voice list answer, which carries each voice's settings, samples and sharing record.
/// They only protect against mistakes; the transport's response limit bounds the bytes first.
pub(super) const VOICE_LIST_JSON_LIMITS: TextSchemaLimits = TextSchemaLimits {
    maximum_schema_bytes: 256 * 1024 * 1024,
    maximum_depth: 64,
    maximum_nodes: 50_000_000,
};
/// The longest voice name, label or description kept, in bytes (a guard against mistakes).
pub(super) const MAXIMUM_VOICE_TEXT_BYTES: usize = 65_536;

pub(super) fn parse_zrm_flag(value: Option<&str>) -> bool {
    value.is_some_and(|raw| {
        let trimmed = raw.trim();
        trimmed.eq_ignore_ascii_case("true") || trimmed == "1"
    })
}

pub(super) fn elevenlabs_zrm_enabled() -> bool {
    parse_zrm_flag(std::env::var(ELEVENLABS_ZRM_ENV).ok().as_deref())
}

pub(super) fn sanitize_tts_speed(speed: f32) -> f32 {
    if !speed.is_finite() {
        return DEFAULT_ELEVENLABS_TTS_SPEED;
    }
    speed.clamp(MINIMUM_ELEVENLABS_TTS_SPEED, MAXIMUM_ELEVENLABS_TTS_SPEED)
}

/// Converts a clamped `f32` speed into a clean 3-decimal `f64` JSON number so IEEE-754 widening
/// (e.g. `1.2_f32 as f64 == 1.2000000476837158`) never exceeds ElevenLabs' strict `1.2` ceiling.
pub(super) fn tts_speed_json_number(speed: f32) -> f64 {
    let clamped = sanitize_tts_speed(speed);
    ((f64::from(clamped) * 1_000.0).round() / 1_000.0).clamp(
        f64::from(MINIMUM_ELEVENLABS_TTS_SPEED),
        f64::from(MAXIMUM_ELEVENLABS_TTS_SPEED),
    )
}
