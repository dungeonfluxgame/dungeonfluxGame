//! Bounded native ElevenLabs Scribe v2 and Flash v2.5 profiles, and the account's voice list.
//! Wire sources observed 2026-10-11:
//! <https://elevenlabs.io/docs/api-reference/speech-to-text/convert>
//! <https://elevenlabs.io/docs/api-reference/text-to-speech/stream>
//! <https://elevenlabs.io/docs/api-reference/voices/search> (`GET /v1/voices`, observed 2026-11-08)
//! Encoded audio and transcripts remain candidates; neither settles supplier spend.

use std::{collections::BTreeMap, fmt, future::Future, io::Write, net::SocketAddr, time::Duration};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use df_model::checkpoint::ExecutionMode;
use df_provider_api::{
    CheckedRequest, ProviderEvent, ProviderRequestId as EventId, RequestBasis, RequestError,
    RequestIdentity, RequestLimits, RequestOwnerState, RequestUsage, SttEvent, SttEventKind,
    SttRequest, SttSemantics, TtsEvent, TtsEventKind, TtsRequest, TtsSemantics,
};
use df_types::{LocaleTag, Usage, UsageUnit};

use crate::http_contract::{encode_path_segment, lowercase_hex};
use crate::native_http::{
    BoundedRequestBody, NativeHttp, NativeHttpMetadata, NativeResponseProfile,
    is_literal_localhost, is_valid_credential,
};
use crate::text_schema::parse_unique_json;
use crate::{
    CandidateRouteId, HttpRequest, NativeHttpCause, NativeHttpLimits, ProviderFailureClass,
    ProviderRequestId, TextSchemaLimits,
};

const ELEVEN_BASE: &str = "https://api.elevenlabs.io";
/// Environment variable opting into ElevenLabs Zero Retention Mode (`enable_logging=false`).
/// Defaults to `false` because ElevenLabs restricts ZRM to Enterprise/trial tiers (HTTP 403).
const ELEVENLABS_ZRM_ENV: &str = "DF_ELEVENLABS_ZRM";
/// Environment variable controlling ElevenLabs TTS speaking speed (`0.7..=1.2`, default `1.08`).
const ELEVENLABS_TTS_SPEED_ENV: &str = "DF_TTS_SPEED";
/// Default ElevenLabs TTS speaking speed (`1.08` — 10% calmer than `1.2` for natural pacing).
const DEFAULT_ELEVENLABS_TTS_SPEED: f32 = 1.08;
/// Lowest speaking speed accepted by ElevenLabs `/v1/text-to-speech/:voice/stream`.
const MINIMUM_ELEVENLABS_TTS_SPEED: f32 = 0.7;
/// Highest speaking speed accepted by ElevenLabs `/v1/text-to-speech/:voice/stream`.
const MAXIMUM_ELEVENLABS_TTS_SPEED: f32 = 1.2;
/// Maximum sanitized length for logged ElevenLabs 4xx error codes and messages.
const MAXIMUM_CLIENT_ERROR_CODE_CHARS: usize = 64;
const MAXIMUM_CLIENT_ERROR_MESSAGE_CHARS: usize = 160;
/// The text-to-speech model every neutral request is sent with. Callers that key a stored clip
/// read it from here, so a changed model is a changed key.
pub const ELEVEN_TTS_MODEL: &str = "eleven_flash_v2_5";
/// The expressive text-to-speech model used when a non-neutral [`VoiceDelivery`] is requested.
pub const ELEVEN_V3_TTS_MODEL: &str = "eleven_v3";
/// The language every text-to-speech request is sent with (`language_code`).
pub const ELEVEN_TTS_LANGUAGE: &str = "en";
/// The speech-to-text model every transcription request is sent with.
pub const ELEVEN_STT_MODEL: &str = "scribe_v2";
/// The language every transcription request is sent with (`language_code`).
pub const ELEVEN_STT_LANGUAGE: &str = "en";
const MAXIMUM_STT_KEYTERMS: usize = 32;
const MAXIMUM_STT_KEYTERM_CHARACTERS: usize = 49;
// The PCM, transcript, word and text bounds below are pinned by the speech contract tests.
/// The shortest admitted clip: 100 ms of 16 kHz 16-bit mono PCM, in bytes.
const MINIMUM_PCM_BYTES: usize = 3200;
/// The longest admitted clip: 60 s of 16 kHz 16-bit mono PCM, in bytes.
const MAXIMUM_PCM_BYTES: usize = 1_920_000;
const MAXIMUM_TRANSCRIPT_BYTES: usize = 65_536;
const MAXIMUM_TRANSCRIPT_WORDS: usize = 4096;
/// The longest text one speech request may voice, in characters.
const MAXIMUM_SPEECH_CHARACTERS: usize = 4096;
/// The longest voice id, in bytes.
const MAXIMUM_VOICE_ID_BYTES: usize = 128;
/// The longest supplier transcription or error id kept, in bytes.
const MAXIMUM_SUPPLIER_ID_BYTES: usize = 256;
/// Nanoseconds of audio in one 16 kHz sample.
const NANOSECONDS_PER_SAMPLE: u64 = 62_500;
const JSON_LIMITS: TextSchemaLimits = TextSchemaLimits {
    maximum_schema_bytes: 1_048_576,
    maximum_depth: 16,
    maximum_nodes: 65_536,
};
/// Bounds of a voice list answer, which carries each voice's settings, samples and sharing record.
/// They only protect against mistakes; the transport's response limit bounds the bytes first.
const VOICE_LIST_JSON_LIMITS: TextSchemaLimits = TextSchemaLimits {
    maximum_schema_bytes: 256 * 1024 * 1024,
    maximum_depth: 64,
    maximum_nodes: 50_000_000,
};
/// The longest voice name, label or description kept, in bytes (a guard against mistakes).
const MAXIMUM_VOICE_TEXT_BYTES: usize = 65_536;
/// Minimum character count inside `[...]` for a valid ElevenLabs `eleven_v3` inline audio tag.
const MINIMUM_V3_AUDIO_TAG_CHARACTERS: usize = 2;
/// Maximum character count inside `[...]` for a valid ElevenLabs `eleven_v3` inline audio tag.
const MAXIMUM_V3_AUDIO_TAG_CHARACTERS: usize = 36;
/// Emotional intensity threshold (`0..=100`) at or above which `eleven_v3` uses Creative (`0.0`)
/// stability instead of Natural (`0.5`).
const CREATIVE_STABILITY_INTENSITY_THRESHOLD: u8 = 60;
/// Maximum emotional intensity value represented by [`VoiceExpression::intensity`].
const MAXIMUM_EXPRESSION_INTENSITY: u8 = 100;

/// Closed vocal delivery mode for ElevenLabs TTS (`eleven_v3` inline audio tags and stability).
/// `Neutral` uses `eleven_flash_v2_5` unchanged; expressive variants route to `eleven_v3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum VoiceDelivery {
    #[default]
    Neutral,
    Whisper,
    Hushed,
    Urgent,
    Frightened,
    Angry,
    Shouting,
    Warm,
    Sarcastic,
    Solemn,
    Amused,
    Weary,
}

const VOICE_DELIVERY_VARIANTS: &[&str] = &[
    "neutral",
    "whisper",
    "hushed",
    "urgent",
    "frightened",
    "angry",
    "shouting",
    "warm",
    "sarcastic",
    "solemn",
    "amused",
    "weary",
];

impl VoiceDelivery {
    /// Every closed delivery mode in canonical order.
    pub const ALL: [Self; 12] = [
        Self::Neutral,
        Self::Whisper,
        Self::Hushed,
        Self::Urgent,
        Self::Frightened,
        Self::Angry,
        Self::Shouting,
        Self::Warm,
        Self::Sarcastic,
        Self::Solemn,
        Self::Amused,
        Self::Weary,
    ];

    /// Parses a schema-validated delivery label (case-insensitive, trimmed).
    pub fn parse_label(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "neutral" => Some(Self::Neutral),
            "whisper" => Some(Self::Whisper),
            "hushed" => Some(Self::Hushed),
            "urgent" => Some(Self::Urgent),
            "frightened" => Some(Self::Frightened),
            "angry" => Some(Self::Angry),
            "shouting" => Some(Self::Shouting),
            "warm" => Some(Self::Warm),
            "sarcastic" => Some(Self::Sarcastic),
            "solemn" => Some(Self::Solemn),
            "amused" => Some(Self::Amused),
            "weary" => Some(Self::Weary),
            _ => None,
        }
    }

    /// Closed `snake_case` key matching serde serialization and audit logs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Neutral => "neutral",
            Self::Whisper => "whisper",
            Self::Hushed => "hushed",
            Self::Urgent => "urgent",
            Self::Frightened => "frightened",
            Self::Angry => "angry",
            Self::Shouting => "shouting",
            Self::Warm => "warm",
            Self::Sarcastic => "sarcastic",
            Self::Solemn => "solemn",
            Self::Amused => "amused",
            Self::Weary => "weary",
        }
    }

    /// Closed `snake_case` key matching serde serialization and audit logs.
    pub const fn key(self) -> &'static str {
        self.as_str()
    }

    /// Parses a closed `snake_case` delivery key.
    pub fn from_key(raw: &str) -> Option<Self> {
        Self::parse_label(raw)
    }

    /// Whether this delivery routes through expressive `eleven_v3` synthesis.
    pub const fn is_expressive(self) -> bool {
        !matches!(self, Self::Neutral)
    }

    /// Inline ElevenLabs `eleven_v3` audio tag for expressive deliveries, or `None` for `Neutral`.
    pub const fn eleven_v3_tag(self) -> Option<&'static str> {
        match self {
            Self::Neutral => None,
            Self::Whisper => Some("[whispers]"),
            Self::Hushed => Some("[softly]"),
            Self::Urgent => Some("[urgently]"),
            Self::Frightened => Some("[nervously]"),
            Self::Angry => Some("[angrily]"),
            Self::Shouting => Some("[shouts]"),
            Self::Warm => Some("[warmly]"),
            Self::Sarcastic => Some("[sarcastically]"),
            Self::Solemn => Some("[solemnly]"),
            Self::Amused => Some("[laughs softly]"),
            Self::Weary => Some("[sighs]"),
        }
    }

    /// Discrete `eleven_v3` stability setting (`0.0` Creative or `0.5` Natural).
    /// ElevenLabs `eleven_v3` rejects arbitrary stability values outside `{0.0, 0.5, 1.0}`.
    pub const fn eleven_v3_stability(self) -> f64 {
        match self {
            Self::Whisper
            | Self::Frightened
            | Self::Angry
            | Self::Shouting
            | Self::Sarcastic
            | Self::Amused => 0.0,
            Self::Neutral
            | Self::Hushed
            | Self::Urgent
            | Self::Warm
            | Self::Solemn
            | Self::Weary => 0.5,
        }
    }

    /// Prefixes `clean_text` with the `eleven_v3` inline tag unless it already begins with a
    /// valid `eleven_v3` audio tag or already contains this delivery's tag.
    #[must_use]
    pub fn apply_v3_tag(self, clean_text: &str) -> String {
        let Some(tag) = self.eleven_v3_tag() else {
            return clean_text.to_owned();
        };
        let trimmed = clean_text.trim_start();
        if trimmed.is_empty()
            || has_leading_v3_audio_tag(trimmed)
            || contains_v3_audio_tag_ignore_ascii_case(trimmed, tag)
        {
            return clean_text.to_owned();
        }
        format!("{tag} {trimmed}")
    }
}

/// Vocal delivery paired with optional emotional intensity for ElevenLabs `eleven_v3` synthesis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct VoiceExpression {
    pub delivery: VoiceDelivery,
    /// Optional emotional intensity (0..=100). Values >= 60 select `eleven_v3` Creative
    /// stability (`0.0`) for richer vocal dynamics even on normally-Natural deliveries like
    /// `Warm`, `Solemn`, `Urgent`, `Hushed`, or `Weary`.
    pub intensity: Option<u8>,
}

impl VoiceExpression {
    /// Creates an expression from a closed [`VoiceDelivery`] with no intensity override.
    #[must_use]
    pub const fn from_delivery(delivery: VoiceDelivery) -> Self {
        Self {
            delivery,
            intensity: None,
        }
    }

    /// Creates an expression from a closed [`VoiceDelivery`] and an intensity clamped to `0..=100`.
    #[must_use]
    pub const fn with_intensity(delivery: VoiceDelivery, intensity: u8) -> Self {
        let clamped = if intensity > MAXIMUM_EXPRESSION_INTENSITY {
            MAXIMUM_EXPRESSION_INTENSITY
        } else {
            intensity
        };
        Self {
            delivery,
            intensity: Some(clamped),
        }
    }

    /// Discrete `eleven_v3` stability (`0.0` Creative or `0.5` Natural). Intensity `>= 60`
    /// elevates normally-Natural deliveries to Creative (`0.0`).
    #[must_use]
    pub const fn eleven_v3_stability(self) -> f64 {
        match self.intensity {
            Some(level) if level >= CREATIVE_STABILITY_INTENSITY_THRESHOLD => 0.0,
            _ => self.delivery.eleven_v3_stability(),
        }
    }
}

fn is_valid_v3_audio_tag_inner(inner: &str) -> bool {
    if !(MINIMUM_V3_AUDIO_TAG_CHARACTERS..=MAXIMUM_V3_AUDIO_TAG_CHARACTERS).contains(&inner.len()) {
        return false;
    }
    let trimmed = inner.trim();
    if trimmed.len() < MINIMUM_V3_AUDIO_TAG_CHARACTERS {
        return false;
    }
    let mut alphabetic_count = 0usize;
    for byte in inner.bytes() {
        if byte.is_ascii_alphabetic() {
            alphabetic_count += 1;
        } else if !matches!(byte, b' ' | b'-' | b'\'') {
            return false;
        }
    }
    alphabetic_count >= MINIMUM_V3_AUDIO_TAG_CHARACTERS
        && trimmed
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphabetic())
}

fn v3_audio_tag_end_at(text: &str, open_index: usize) -> Option<usize> {
    let bytes = text.as_bytes().get(open_index..)?;
    if bytes.first() != Some(&b'[') {
        return None;
    }
    let search_limit = bytes.len().min(MAXIMUM_V3_AUDIO_TAG_CHARACTERS + 2);
    let close_rel = bytes
        .get(1..search_limit)?
        .iter()
        .position(|&byte| byte == b']')?;
    let inner = text.get(open_index + 1..open_index + 1 + close_rel)?;
    if is_valid_v3_audio_tag_inner(inner) {
        Some(open_index + 1 + close_rel + 1)
    } else {
        None
    }
}

fn has_leading_v3_audio_tag(trimmed: &str) -> bool {
    v3_audio_tag_end_at(trimmed, 0).is_some()
}

fn contains_v3_audio_tag_ignore_ascii_case(text: &str, expected_tag: &str) -> bool {
    let mut index = 0;
    while let Some(rel) = text.get(index..).and_then(|slice| slice.find('[')) {
        let open = index + rel;
        if let Some(end) = v3_audio_tag_end_at(text, open) {
            if text
                .get(open..end)
                .is_some_and(|found| found.eq_ignore_ascii_case(expected_tag))
            {
                return true;
            }
            index = end;
        } else {
            index = open + 1;
        }
    }
    false
}

fn is_opening_delimiter(prefix: &str) -> bool {
    let mut chars = prefix.chars().rev();
    let Some(last) = chars.next() else {
        return false;
    };
    if matches!(last, '(' | '[' | '{' | '\u{201C}' | '\u{2018}') {
        return true;
    }
    if matches!(last, '"' | '\'') {
        return chars
            .next()
            .is_none_or(|prev| prev.is_whitespace() || matches!(prev, '(' | '[' | '{'));
    }
    false
}

fn is_attached_following_punctuation(rest: &str) -> bool {
    let mut chars = rest.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if matches!(
        first,
        '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '\u{2026}' | '\u{201D}' | '\u{2019}'
    ) {
        return true;
    }
    if first == '"' {
        return chars.next().is_none_or(|next| {
            next.is_whitespace()
                || matches!(next, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}')
        });
    }
    false
}

fn skip_horizontal_spaces(text: &str, mut index: usize) -> usize {
    let bytes = text.as_bytes();
    while bytes
        .get(index)
        .is_some_and(|&byte| byte == b' ' || byte == b'\t')
    {
        index += 1;
    }
    index
}

/// Returns `true` when `text` contains at least one valid ElevenLabs `eleven_v3` inline
/// performance tag such as `[sighs]`, `[whispers]`, or `[voice trembling]`.
#[must_use]
pub fn has_v3_audio_tags(text: &str) -> bool {
    let mut index = 0;
    while let Some(rel) = text.get(index..).and_then(|slice| slice.find('[')) {
        let open = index + rel;
        if v3_audio_tag_end_at(text, open).is_some() {
            return true;
        }
        index = open + 1;
    }
    false
}

/// Strips valid ElevenLabs `eleven_v3` inline performance tags (such as `[whispers]` or
/// `[sighs]`) from `text` and normalizes whitespace at removed tag boundaries while leaving
/// regular text and non-tag brackets (such as `[12]` or `[HP: 5]`) untouched.
#[must_use]
pub fn strip_v3_audio_tags(text: &str) -> String {
    if !has_v3_audio_tags(text) {
        return text.to_owned();
    }
    let mut output = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(slice) = text.get(cursor..) {
        let Some(rel) = slice.find('[') else {
            output.push_str(slice);
            break;
        };
        let open = cursor + rel;
        let Some(tag_end) = v3_audio_tag_end_at(text, open) else {
            if let Some(chunk) = text.get(cursor..open + 1) {
                output.push_str(chunk);
            }
            cursor = open + 1;
            continue;
        };
        if let Some(before) = text.get(cursor..open) {
            output.push_str(before);
        }
        let len_before_trim = output.len();
        while output.ends_with([' ', '\t']) {
            output.pop();
        }
        let had_space_before = output.len() < len_before_trim;

        let mut next = tag_end;
        let mut had_space_in_or_after = false;
        loop {
            let after_spaces = skip_horizontal_spaces(text, next);
            if after_spaces > next {
                had_space_in_or_after = true;
            }
            if let Some(chained_end) = v3_audio_tag_end_at(text, after_spaces) {
                next = chained_end;
            } else {
                next = after_spaces;
                break;
            }
        }

        let rest = text.get(next..).unwrap_or_default();
        let prev_char = output.chars().last();
        let next_char = rest.chars().next();
        let needs_space = (had_space_before || had_space_in_or_after)
            && prev_char.is_some_and(|ch| ch != '\n' && ch != '\r')
            && next_char.is_some_and(|ch| ch != '\n' && ch != '\r')
            && !is_opening_delimiter(&output)
            && !is_attached_following_punctuation(rest);
        if needs_space {
            output.push(' ');
        }
        cursor = next;
    }
    output
}

impl Serialize for VoiceDelivery {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for VoiceDelivery {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct VoiceDeliveryVisitor;

        impl serde::de::Visitor<'_> for VoiceDeliveryVisitor {
            type Value = VoiceDelivery;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a snake_case voice delivery label")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                VoiceDelivery::ALL
                    .into_iter()
                    .find(|delivery| delivery.as_str() == value)
                    .ok_or_else(|| E::unknown_variant(value, VOICE_DELIVERY_VARIANTS))
            }
        }

        deserializer.deserialize_str(VoiceDeliveryVisitor)
    }
}

/// Only raw signed little-endian 16-bit mono PCM at 16 kHz is admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeechInputFormat {
    PcmS16Le16Mono,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeechTranscriptProfile {
    FinalWords,
    Characters,
}

/// The PCM variant is explicitly unsupported by this encoded-only adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeechOutputFormat {
    Mp3At22050Hz32Kbps,
    PcmAt16000Hz,
}

impl SpeechOutputFormat {
    /// The `output_format` query value the format is requested with. The request URL and the key
    /// of a stored clip both take it from here.
    pub const fn query_value(self) -> &'static str {
        match self {
            Self::Mp3At22050Hz32Kbps => "mp3_22050_32",
            Self::PcmAt16000Hz => "pcm_16000",
        }
    }
}

pub type ElevenSttRequest = SttRequest<SpeechInputFormat, SpeechTranscriptProfile>;
pub type ElevenSttBasis = RequestBasis<SttSemantics<SpeechInputFormat, SpeechTranscriptProfile>>;
pub type ElevenSpeechRequest =
    TtsRequest<String, String, SpeechOutputFormat, Option<()>, Option<()>>;
pub type ElevenSpeechBasis =
    RequestBasis<TtsSemantics<String, String, SpeechOutputFormat, Option<()>, Option<()>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeechAdapterCause {
    UnregisteredRoute,
    InvalidCredential,
    InvalidProfile,
    InvalidInput,
    UnsupportedLocale,
    ModeDoesNotDispatch,
    Json,
    Transcript,
    EmptyAudio,
    /// The voice list answer is not a list of voices.
    VoiceList,
    Owner(RequestError),
    Transport(NativeHttpCause),
    Supplier(ProviderFailureClass),
}

impl fmt::Display for SpeechAdapterCause {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnregisteredRoute => formatter.write_str("the speech route is not registered"),
            Self::InvalidCredential => formatter.write_str("the speech credential is invalid"),
            Self::InvalidProfile => formatter.write_str("the speech profile is invalid"),
            Self::InvalidInput => formatter.write_str("the speech input is invalid"),
            Self::UnsupportedLocale => formatter.write_str("the speech locale is not supported"),
            Self::ModeDoesNotDispatch => formatter.write_str("this mode does not dispatch speech"),
            Self::Json => formatter.write_str("the speech answer is not valid JSON"),
            Self::Transcript => formatter.write_str("the transcript is unusable"),
            Self::EmptyAudio => formatter.write_str("the speech answer carried no audio"),
            Self::VoiceList => formatter.write_str("the voice list is not a list of voices"),
            Self::Owner(cause) => write!(formatter, "the request owner refused it ({cause:?})"),
            Self::Transport(cause) => write!(formatter, "the speech call failed: {cause}"),
            Self::Supplier(class) => write!(formatter, "the speech supplier failed ({class:?})"),
        }
    }
}

impl std::error::Error for SpeechAdapterCause {}

/// Explicitly accessed supplier metadata; Debug never prints identifiers or meters.
#[derive(Clone, Default)]
pub struct SpeechResponseMetadata(NativeHttpMetadata);

impl SpeechResponseMetadata {
    pub fn request_id(&self) -> Option<&ProviderRequestId> {
        self.0.request_id.as_ref()
    }
    pub fn transport_request_id(&self) -> Option<&ProviderRequestId> {
        self.0.transport_request_id.as_ref()
    }
    pub fn trace_id(&self) -> Option<&str> {
        self.0.trace_id.as_deref()
    }
    /// Raw supplier-reported character metadata, not verified billing or input count.
    pub fn character_cost(&self) -> Option<&str> {
        self.0.character_cost.as_deref()
    }
}

impl fmt::Debug for SpeechResponseMetadata {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SpeechResponseMetadata([REDACTED])")
    }
}

/// Failure retains facts captured before body cancellation, truncation or refusal.
pub struct SpeechAdapterError {
    cause: SpeechAdapterCause,
    metadata: Box<SpeechResponseMetadata>,
    transcription_id: Option<ProviderRequestId>,
    audio_duration_secs: Option<f64>,
    error_request_id: Option<ProviderRequestId>,
    supplier_status: Option<String>,
}

impl SpeechAdapterError {
    pub fn cause(&self) -> SpeechAdapterCause {
        self.cause
    }
    pub fn metadata(&self) -> &SpeechResponseMetadata {
        &self.metadata
    }
    pub fn transcription_id(&self) -> Option<&ProviderRequestId> {
        self.transcription_id.as_ref()
    }
    pub fn audio_duration_seconds(&self) -> Option<f64> {
        self.audio_duration_secs
    }
    pub fn error_request_id(&self) -> Option<&ProviderRequestId> {
        self.error_request_id.as_ref()
    }
    /// Sanitized ElevenLabs `detail.status` or `detail.code` from a 4xx JSON error, if present.
    pub fn supplier_status(&self) -> Option<&str> {
        self.supplier_status.as_deref()
    }
    pub fn failure_class(&self) -> ProviderFailureClass {
        match self.cause {
            SpeechAdapterCause::Owner(RequestError::Cancelled) => ProviderFailureClass::Cancelled,
            SpeechAdapterCause::Owner(RequestError::DeadlineExceeded) => {
                ProviderFailureClass::Deadline
            }
            SpeechAdapterCause::Owner(_)
            | SpeechAdapterCause::Json
            | SpeechAdapterCause::Transcript
            | SpeechAdapterCause::EmptyAudio
            | SpeechAdapterCause::VoiceList => ProviderFailureClass::Contract,
            SpeechAdapterCause::Transport(cause) => cause.failure_class(),
            SpeechAdapterCause::Supplier(class) => class,
            _ => ProviderFailureClass::InvalidRequest,
        }
    }
}

impl fmt::Debug for SpeechAdapterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SpeechAdapterError")
            .field("cause", &self.cause)
            .finish_non_exhaustive()
    }
}

impl fmt::Display for SpeechAdapterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.cause.fmt(formatter)
    }
}

/// The message is the cause's own, so the cause is not repeated as a source.
impl std::error::Error for SpeechAdapterError {}

fn error(cause: SpeechAdapterCause) -> SpeechAdapterError {
    SpeechAdapterError {
        cause,
        metadata: Box::default(),
        transcription_id: None,
        audio_duration_secs: None,
        error_request_id: None,
        supplier_status: None,
    }
}

/// One voice of the account's library as `GET /v1/voices` lists it: the id a speech request
/// names, the voice's name, the supplier's descriptive labels (such as `gender`, `age`, `accent`,
/// `descriptive` and `use_case`, each when the supplier gives it) and its description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupplierVoice {
    voice_id: String,
    name: String,
    labels: BTreeMap<String, String>,
    description: Option<String>,
}

impl SupplierVoice {
    /// The voice, when `voice_id` can be sent as a voice, the name is not blank and every text is
    /// plain: no control characters and at most [`MAXIMUM_VOICE_TEXT_BYTES`]. Refused as
    /// `VoiceList` otherwise.
    pub fn new(
        voice_id: &str,
        name: &str,
        labels: BTreeMap<String, String>,
        description: Option<&str>,
    ) -> Result<Self, SpeechAdapterError> {
        let plain = |text: &str| {
            text.len() <= MAXIMUM_VOICE_TEXT_BYTES && !text.chars().any(char::is_control)
        };
        let id_ok = !voice_id.is_empty()
            && voice_id.len() <= MAXIMUM_VOICE_ID_BYTES
            && !voice_id
                .chars()
                .any(|character| character.is_whitespace() || character.is_control());
        let texts_ok = !name.trim().is_empty()
            && plain(name)
            && labels.iter().all(|(key, value)| plain(key) && plain(value))
            && description.is_none_or(plain);
        if !(id_ok && texts_ok) {
            return Err(error(SpeechAdapterCause::VoiceList));
        }
        Ok(Self {
            voice_id: voice_id.to_owned(),
            name: name.to_owned(),
            labels,
            description: description.map(str::to_owned),
        })
    }

    pub fn voice_id(&self) -> &str {
        &self.voice_id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn labels(&self) -> &BTreeMap<String, String> {
        &self.labels
    }

    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptWordKind {
    Word,
    Spacing,
}

pub struct TranscriptWord {
    pub text: String,
    pub kind: TranscriptWordKind,
    pub start_seconds: Option<f64>,
    pub end_seconds: Option<f64>,
    pub log_probability: f64,
}

impl fmt::Debug for TranscriptWord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TranscriptWord")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// Verbatim transcript and detected language remain distinct from requested locale.
pub struct ValidatedTranscript {
    locale: LocaleTag,
    text: String,
    detected_language: String,
    language_probability: f64,
    words: Vec<TranscriptWord>,
}

impl ValidatedTranscript {
    pub fn locale(&self) -> &LocaleTag {
        &self.locale
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn detected_language(&self) -> &str {
        &self.detected_language
    }
    pub fn language_probability(&self) -> f64 {
        self.language_probability
    }
    pub fn words(&self) -> &[TranscriptWord] {
        &self.words
    }
}

impl fmt::Debug for ValidatedTranscript {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ValidatedTranscript([REDACTED])")
    }
}

/// Exact encoded bytes with the requested profile; no decoder or sample-time claim.
pub struct EncodedSpeechAudio {
    bytes: Vec<u8>,
    locale: LocaleTag,
    voice: String,
    format: SpeechOutputFormat,
}

impl EncodedSpeechAudio {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
    pub fn locale(&self) -> &LocaleTag {
        &self.locale
    }
    pub fn voice(&self) -> &str {
        &self.voice
    }
    pub fn requested_format(&self) -> SpeechOutputFormat {
        self.format
    }
}

impl fmt::Debug for EncodedSpeechAudio {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("EncodedSpeechAudio([REDACTED])")
    }
}

/// Constructed only after the actual native response reaches a validated EOF.
/// Identity and source observations are result facts, never spend/publication grants.
#[derive(Clone)]
pub struct NativeSpeechObservation {
    pub(crate) identity: RequestIdentity,
    pub(crate) route: CandidateRouteId,
    metadata: SpeechResponseMetadata,
    workload: Usage,
    transcription_id: Option<ProviderRequestId>,
    audio_duration_secs: Option<f64>,
    basis: SpeechObservationBasis,
    mode: ExecutionMode,
    deadline: Duration,
    /// SHA-256 digest of the admitted request payload; raw PCM audio is never retained.
    request_payload_sha256: [u8; 32],
    /// Byte length of the admitted request payload.
    request_payload_bytes: usize,
    request_usage: RequestUsage,
    request_limits: RequestLimits,
}

#[derive(Clone)]
enum SpeechObservationBasis {
    Stt(ElevenSttBasis),
    Speech(ElevenSpeechBasis),
}

impl NativeSpeechObservation {
    pub fn identity(&self) -> RequestIdentity {
        self.identity
    }
    pub fn route(&self) -> CandidateRouteId {
        self.route
    }
    pub fn metadata(&self) -> &SpeechResponseMetadata {
        &self.metadata
    }
    /// Exact admitted input workload, not supplier-metered or verified billed usage.
    pub fn workload(&self) -> Usage {
        self.workload
    }
    pub fn transcription_id(&self) -> Option<&ProviderRequestId> {
        self.transcription_id.as_ref()
    }
    pub fn audio_duration_seconds(&self) -> Option<f64> {
        self.audio_duration_secs
    }
    pub(crate) fn matches_stt(&self, request: &CheckedRequest<ElevenSttBasis>) -> bool {
        let binding = request.binding();
        let same_basis = matches!(
            &self.basis,
            SpeechObservationBasis::Stt(basis) if basis == &binding.semantic_basis
        );
        self.identity == binding.identity
            && self.mode == binding.mode
            && self.deadline == binding.deadline
            && same_basis
            && self.matches_checked(request)
    }
    pub(crate) fn matches_speech(&self, request: &CheckedRequest<ElevenSpeechBasis>) -> bool {
        let binding = request.binding();
        let same_basis = matches!(
            &self.basis,
            SpeechObservationBasis::Speech(basis) if basis == &binding.semantic_basis
        );
        self.identity == binding.identity
            && self.mode == binding.mode
            && self.deadline == binding.deadline
            && same_basis
            && self.matches_checked(request)
    }
    fn matches_checked<Semantic>(&self, request: &CheckedRequest<Semantic>) -> bool {
        let payload = request.payload();
        self.request_payload_bytes == payload.len()
            && self.request_payload_sha256 == sha256(payload)
            && self.request_usage == request.usage()
            && self.request_limits == request.limits()
    }
    fn refused(&self, cause: SpeechAdapterCause) -> SpeechAdapterError {
        SpeechAdapterError {
            cause,
            metadata: Box::new(self.metadata.clone()),
            transcription_id: self.transcription_id.clone(),
            audio_duration_secs: self.audio_duration_secs,
            error_request_id: None,
            supplier_status: None,
        }
    }
}

impl fmt::Debug for NativeSpeechObservation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("NativeSpeechObservation([REDACTED])")
    }
}

pub struct PreparedSttResponse<'a> {
    request: &'a ElevenSttRequest,
    transcript: ValidatedTranscript,
    observation: NativeSpeechObservation,
}
pub struct PreparedSpeechResponse<'a> {
    request: &'a ElevenSpeechRequest,
    audio: EncodedSpeechAudio,
    observation: NativeSpeechObservation,
}

impl fmt::Debug for PreparedSttResponse<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PreparedSttResponse([REDACTED])")
    }
}
impl fmt::Debug for PreparedSpeechResponse<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PreparedSpeechResponse([REDACTED])")
    }
}

impl PreparedSttResponse<'_> {
    pub fn observation(&self) -> NativeSpeechObservation {
        self.observation.clone()
    }
    /// Final and Completed repeat one nonadditive admitted input workload.
    pub fn complete(
        self,
        owner: RequestOwnerState<'_, ElevenSttBasis>,
    ) -> Result<[SttEvent<Option<ProviderRequestId>, ValidatedTranscript>; 2], SpeechAdapterError>
    {
        self.request
            .checked()
            .validate_current(owner)
            .map_err(|e| self.observation.refused(SpeechAdapterCause::Owner(e)))?;
        let id = self.observation.metadata.0.request_id.clone();
        let usage = self.observation.workload;
        Ok([
            ProviderEvent {
                provider_request_id: EventId(id.clone()),
                usage,
                kind: SttEventKind::Final(self.transcript),
            },
            ProviderEvent {
                provider_request_id: EventId(id),
                usage,
                kind: SttEventKind::Completed {
                    identity: self.observation.identity,
                },
            },
        ])
    }
}

impl PreparedSpeechResponse<'_> {
    pub fn observation(&self) -> NativeSpeechObservation {
        self.observation.clone()
    }
    /// One retained encoded chunk follows actual EOF; Completed follows the chunk.
    /// Both events repeat the same nonadditive admitted workload, not billed usage.
    pub fn complete(
        self,
        owner: RequestOwnerState<'_, ElevenSpeechBasis>,
    ) -> Result<[TtsEvent<Option<ProviderRequestId>, EncodedSpeechAudio>; 2], SpeechAdapterError>
    {
        self.request
            .checked()
            .validate_current(owner)
            .map_err(|e| self.observation.refused(SpeechAdapterCause::Owner(e)))?;
        let id = self.observation.metadata.0.request_id.clone();
        let usage = self.observation.workload;
        Ok([
            ProviderEvent {
                provider_request_id: EventId(id.clone()),
                usage,
                kind: TtsEventKind::Chunk {
                    sequence: 0,
                    chunk: self.audio,
                },
            },
            ProviderEvent {
                provider_request_id: EventId(id),
                usage,
                kind: TtsEventKind::Completed {
                    identity: self.observation.identity,
                },
            },
        ])
    }
}

/// One configured route using the existing native HTTP owner; one submit future,
/// no resend, no task spawning, and no ambient credential/model/profile defaults.
pub struct NativeSpeechProvider {
    route: CandidateRouteId,
    credential: String,
    base: String,
    http: NativeHttp,
    zrm: Option<bool>,
    tts_speed: Option<f32>,
}

impl fmt::Debug for NativeSpeechProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("NativeSpeechProvider([REDACTED])")
    }
}

fn parse_zrm_flag(value: Option<&str>) -> bool {
    value.is_some_and(|raw| {
        let trimmed = raw.trim();
        trimmed.eq_ignore_ascii_case("true") || trimmed == "1"
    })
}

fn elevenlabs_zrm_enabled() -> bool {
    parse_zrm_flag(std::env::var(ELEVENLABS_ZRM_ENV).ok().as_deref())
}

fn sanitize_tts_speed(speed: f32) -> f32 {
    if !speed.is_finite() {
        return DEFAULT_ELEVENLABS_TTS_SPEED;
    }
    speed.clamp(MINIMUM_ELEVENLABS_TTS_SPEED, MAXIMUM_ELEVENLABS_TTS_SPEED)
}

/// Converts a clamped `f32` speed into a clean 3-decimal `f64` JSON number so IEEE-754 widening
/// (e.g. `1.2_f32 as f64 == 1.2000000476837158`) never exceeds ElevenLabs' strict `1.2` ceiling.
fn tts_speed_json_number(speed: f32) -> f64 {
    let clamped = sanitize_tts_speed(speed);
    ((f64::from(clamped) * 1_000.0).round() / 1_000.0).clamp(
        f64::from(MINIMUM_ELEVENLABS_TTS_SPEED),
        f64::from(MAXIMUM_ELEVENLABS_TTS_SPEED),
    )
}

impl NativeSpeechProvider {
    /// Env var controlling ElevenLabs TTS speaking speed (`0.7..=1.2`, default `1.08`).
    pub const TTS_SPEED_ENV: &'static str = ELEVENLABS_TTS_SPEED_ENV;
    /// Default ElevenLabs TTS speaking speed (`1.08`).
    pub const DEFAULT_TTS_SPEED: f32 = DEFAULT_ELEVENLABS_TTS_SPEED;
    /// Minimum supported ElevenLabs TTS speaking speed (`0.7`).
    pub const MINIMUM_TTS_SPEED: f32 = MINIMUM_ELEVENLABS_TTS_SPEED;
    /// Maximum supported ElevenLabs TTS speaking speed (`1.2`).
    pub const MAXIMUM_TTS_SPEED: f32 = MAXIMUM_ELEVENLABS_TTS_SPEED;

    /// Parses an optional `DF_TTS_SPEED` string, clamping finite values to `0.7..=1.2` and falling
    /// back to [`Self::DEFAULT_TTS_SPEED`] (`1.08`) when unset, unparseable, or non-finite.
    pub fn parse_tts_speed(value: Option<&str>) -> f32 {
        value
            .map(str::trim)
            .filter(|trimmed| !trimmed.is_empty())
            .and_then(|trimmed| trimmed.parse::<f32>().ok())
            .map_or(Self::DEFAULT_TTS_SPEED, sanitize_tts_speed)
    }

    /// Reads [`Self::TTS_SPEED_ENV`] at runtime and returns a clamped speed in `0.7..=1.2`.
    pub fn configured_tts_speed() -> f32 {
        Self::parse_tts_speed(std::env::var(Self::TTS_SPEED_ENV).ok().as_deref())
    }

    pub(crate) fn new(
        route: CandidateRouteId,
        credential: &str,
        limits: NativeHttpLimits,
    ) -> Result<Self, SpeechAdapterError> {
        if !matches!(
            route,
            CandidateRouteId::ElevenScribeV2Stt | CandidateRouteId::ElevenFlashV25Tts
        ) {
            return Err(error(SpeechAdapterCause::UnregisteredRoute));
        }
        if !is_valid_credential(credential) {
            return Err(error(SpeechAdapterCause::InvalidCredential));
        }
        let http = NativeHttp::new(limits, false)
            .map_err(|failure| error(SpeechAdapterCause::Transport(failure.cause)))?;
        Ok(Self {
            route,
            credential: credential.to_owned(),
            base: ELEVEN_BASE.to_owned(),
            http,
            zrm: None,
            tts_speed: None,
        })
    }

    /// Explicitly overrides ElevenLabs Zero Retention Mode (`enable_logging=false`) instead of
    /// reading [`ELEVENLABS_ZRM_ENV`].
    #[must_use]
    pub fn with_zrm(mut self, enabled: bool) -> Self {
        self.zrm = Some(enabled);
        self
    }

    /// Explicitly overrides ElevenLabs TTS speaking speed (clamped to `0.7..=1.2`; non-finite
    /// values fall back to `1.08`) instead of reading [`Self::TTS_SPEED_ENV`].
    #[must_use]
    pub fn with_tts_speed(mut self, speed: f32) -> Self {
        self.tts_speed = Some(sanitize_tts_speed(speed));
        self
    }

    fn zrm_enabled(&self) -> bool {
        self.zrm.unwrap_or_else(elevenlabs_zrm_enabled)
    }

    fn tts_speed(&self) -> f32 {
        self.tts_speed.unwrap_or_else(Self::configured_tts_speed)
    }

    /// Separate fixture construction accepts only literal loopback, fixed paths,
    /// and no DNS/production fallback. It does not change production factories.
    pub fn for_loopback_fixture(mut self, address: SocketAddr) -> Result<Self, SpeechAdapterError> {
        if !is_literal_localhost(address) {
            return Err(error(SpeechAdapterCause::Transport(
                NativeHttpCause::InvalidEndpoint,
            )));
        }
        self.http = NativeHttp::new(self.http.limits(), true)
            .map_err(|failure| error(SpeechAdapterCause::Transport(failure.cause)))?;
        self.base = format!("http://{address}");
        Ok(self)
    }

    pub async fn transcribe<'a>(
        &self,
        request: &'a ElevenSttRequest,
        owner: RequestOwnerState<'_, ElevenSttBasis>,
        cancellation: impl Future<Output = ()>,
    ) -> Result<PreparedSttResponse<'a>, SpeechAdapterError> {
        let elapsed = owner.elapsed;
        request
            .checked()
            .validate_current(owner)
            .map_err(|e| error(SpeechAdapterCause::Owner(e)))?;
        if self.route != CandidateRouteId::ElevenScribeV2Stt {
            return Err(error(SpeechAdapterCause::UnregisteredRoute));
        }
        let checked = request.checked();
        let binding = checked.binding();
        if binding.mode != ExecutionMode::Live {
            return Err(error(SpeechAdapterCause::ModeDoesNotDispatch));
        }
        let semantic = &binding.semantic_basis.semantic;
        if semantic.audio_format != SpeechInputFormat::PcmS16Le16Mono
            || semantic.transcript_profile != SpeechTranscriptProfile::FinalWords
        {
            return Err(error(SpeechAdapterCause::InvalidProfile));
        }
        english_locale(&semantic.locale)?;
        validate_keyterms(&semantic.keyterms)?;
        let bytes = checked.payload();
        if !(MINIMUM_PCM_BYTES..=MAXIMUM_PCM_BYTES).contains(&bytes.len())
            || !bytes.len().is_multiple_of(2)
        {
            return Err(error(SpeechAdapterCause::InvalidInput));
        }
        let duration = Duration::from_nanos((bytes.len() as u64 / 2) * NANOSECONDS_PER_SAMPLE);
        let milliseconds = duration.as_nanos().div_ceil(1_000_000);
        if checked.usage().tokens() != 0
            || checked.usage().duration() != duration
            || checked.usage().usage() != Usage::new(milliseconds, UsageUnit::AudioMillisecond)
        {
            return Err(error(SpeechAdapterCause::InvalidInput));
        }
        let request_payload_sha256 = sha256(bytes);
        let request_payload_bytes = bytes.len();
        let body = multipart(
            bytes,
            binding.identity,
            &semantic.keyterms,
            self.http.limits().maximum_request_bytes,
        )?;
        let endpoint = if self.zrm_enabled() {
            format!("{}/v1/speech-to-text?enable_logging=false", self.base)
        } else {
            format!("{}/v1/speech-to-text", self.base)
        };
        let mapped = HttpRequest::elevenlabs_native(&endpoint, &self.credential, body.0, body.1)
            .with_operation("speech_to_text");
        let response = self
            .http
            .execute_profile(
                mapped,
                binding.deadline.saturating_sub(elapsed),
                cancellation,
                NativeResponseProfile::ElevenJson,
            )
            .await
            .map_err(|e| SpeechAdapterError {
                cause: SpeechAdapterCause::Transport(e.cause),
                metadata: Box::new(SpeechResponseMetadata(*e.metadata)),
                transcription_id: None,
                audio_duration_secs: None,
                error_request_id: None,
                supplier_status: None,
            })?;
        let metadata = SpeechResponseMetadata(response.metadata);
        let json =
            decode_json(&response.body, JSON_LIMITS).map_err(|cause| SpeechAdapterError {
                cause,
                metadata: Box::new(metadata.clone()),
                transcription_id: None,
                audio_duration_secs: None,
                error_request_id: None,
                supplier_status: None,
            })?;
        let mut observation = NativeSpeechObservation {
            identity: binding.identity,
            route: self.route,
            metadata,
            workload: checked.usage().usage(),
            transcription_id: None,
            audio_duration_secs: None,
            basis: SpeechObservationBasis::Stt(binding.semantic_basis.clone()),
            mode: binding.mode,
            deadline: binding.deadline,
            request_payload_sha256,
            request_payload_bytes,
            request_usage: checked.usage(),
            request_limits: checked.limits(),
        };
        if response.status != 200 {
            return Err(supplier_error(
                "speech_to_text",
                response.status,
                &json,
                &observation,
            ));
        }
        // A malformed id is refused below by `parse_transcript`; here it is only not kept.
        observation.transcription_id = optional_id(json.get("transcription_id")).ok().flatten();
        observation.audio_duration_secs = json
            .get("audio_duration_secs")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n >= 0.0);
        let transcript = parse_transcript(
            &json,
            &semantic.locale,
            duration,
            checked.limits().max_duration(),
        )
        .map_err(|cause| observation.refused(cause))?;
        Ok(PreparedSttResponse {
            request,
            transcript,
            observation,
        })
    }

    pub async fn speak<'a>(
        &self,
        request: &'a ElevenSpeechRequest,
        owner: RequestOwnerState<'_, ElevenSpeechBasis>,
        cancellation: impl Future<Output = ()>,
    ) -> Result<PreparedSpeechResponse<'a>, SpeechAdapterError> {
        self.speak_with_delivery(request, owner, cancellation, VoiceDelivery::Neutral)
            .await
    }

    /// Synthesizes speech with an explicit [`VoiceDelivery`]. `VoiceDelivery::Neutral` with plain
    /// text dispatches on `eleven_flash_v2_5` with speaking speed; expressive deliveries or text
    /// carrying inline `eleven_v3` audio tags dispatch on `eleven_v3` with discrete stability
    /// (`0.0` or `0.5`) and no `speed` field.
    pub async fn speak_with_delivery<'a>(
        &self,
        request: &'a ElevenSpeechRequest,
        owner: RequestOwnerState<'_, ElevenSpeechBasis>,
        cancellation: impl Future<Output = ()>,
        delivery: VoiceDelivery,
    ) -> Result<PreparedSpeechResponse<'a>, SpeechAdapterError> {
        self.speak_with_expression(
            request,
            owner,
            cancellation,
            VoiceExpression::from_delivery(delivery),
        )
        .await
    }

    /// Synthesizes speech with an explicit [`VoiceExpression`]. Dispatches on `eleven_v3` with
    /// inline audio tags and discrete stability (`0.0` or `0.5`, no `speed` field) when the
    /// delivery is expressive or `text` carries inline `eleven_v3` audio tags; otherwise
    /// dispatches on `eleven_flash_v2_5` with speaking speed.
    pub async fn speak_with_expression<'a>(
        &self,
        request: &'a ElevenSpeechRequest,
        owner: RequestOwnerState<'_, ElevenSpeechBasis>,
        cancellation: impl Future<Output = ()>,
        expression: VoiceExpression,
    ) -> Result<PreparedSpeechResponse<'a>, SpeechAdapterError> {
        let elapsed = owner.elapsed;
        request
            .checked()
            .validate_current(owner)
            .map_err(|e| error(SpeechAdapterCause::Owner(e)))?;
        if self.route != CandidateRouteId::ElevenFlashV25Tts {
            return Err(error(SpeechAdapterCause::UnregisteredRoute));
        }
        let checked = request.checked();
        let binding = checked.binding();
        if binding.mode != ExecutionMode::Live {
            return Err(error(SpeechAdapterCause::ModeDoesNotDispatch));
        }
        let semantic = &binding.semantic_basis.semantic;
        if semantic.output_format != SpeechOutputFormat::Mp3At22050Hz32Kbps
            || semantic.pcm_format.is_some()
            || semantic.timebase.is_some()
        {
            return Err(error(SpeechAdapterCause::InvalidProfile));
        }
        english_locale(&semantic.locale)?;
        let text = std::str::from_utf8(checked.payload())
            .map_err(|_| error(SpeechAdapterCause::InvalidInput))?;
        let characters = text.chars().count();
        if text != semantic.text
            || text.trim().is_empty()
            || characters > MAXIMUM_SPEECH_CHARACTERS
            || semantic.voice.trim().is_empty()
            || semantic.voice.len() > MAXIMUM_VOICE_ID_BYTES
            || checked.usage().tokens() != 0
            || !checked.usage().duration().is_zero()
            || checked.usage().usage() != Usage::new(characters as u128, UsageUnit::Character)
        {
            return Err(error(SpeechAdapterCause::InvalidInput));
        }
        let mut body = BoundedRequestBody::new(self.http.limits().maximum_request_bytes);
        // ElevenLabs `eleven_v3` only accepts discrete stability `{0.0, 0.5, 1.0}` and rejects
        // `voice_settings.speed`.
        let payload = if expression.delivery.is_expressive() || has_v3_audio_tags(text) {
            serde_json::json!({
                "text": expression.delivery.apply_v3_tag(text),
                "model_id": ELEVEN_V3_TTS_MODEL,
                "language_code": ELEVEN_TTS_LANGUAGE,
                "voice_settings": {
                    "stability": expression.eleven_v3_stability(),
                },
            })
        } else {
            let speed = tts_speed_json_number(self.tts_speed());
            serde_json::json!({
                "text": strip_v3_audio_tags(text),
                "model_id": ELEVEN_TTS_MODEL,
                "language_code": ELEVEN_TTS_LANGUAGE,
                "voice_settings": {
                    "speed": speed,
                },
            })
        };
        serde_json::to_writer(&mut body, &payload).map_err(|_| {
            error(SpeechAdapterCause::Transport(
                NativeHttpCause::RequestTooLarge,
            ))
        })?;
        let endpoint = if self.zrm_enabled() {
            format!(
                "{}/v1/text-to-speech/{}/stream?output_format={}&enable_logging=false",
                self.base,
                encode_path_segment(&semantic.voice),
                semantic.output_format.query_value()
            )
        } else {
            format!(
                "{}/v1/text-to-speech/{}/stream?output_format={}",
                self.base,
                encode_path_segment(&semantic.voice),
                semantic.output_format.query_value()
            )
        };
        let mapped = HttpRequest::elevenlabs_native(
            &endpoint,
            &self.credential,
            "application/json".to_owned(),
            body.into_bytes(),
        )
        .with_operation("text_to_speech");
        let response = self
            .http
            .execute_profile(
                mapped,
                binding.deadline.saturating_sub(elapsed),
                cancellation,
                NativeResponseProfile::AudioMpeg,
            )
            .await
            .map_err(|e| SpeechAdapterError {
                cause: SpeechAdapterCause::Transport(e.cause),
                metadata: Box::new(SpeechResponseMetadata(*e.metadata)),
                transcription_id: None,
                audio_duration_secs: None,
                error_request_id: None,
                supplier_status: None,
            })?;
        let observation = NativeSpeechObservation {
            identity: binding.identity,
            route: self.route,
            metadata: SpeechResponseMetadata(response.metadata),
            workload: checked.usage().usage(),
            transcription_id: None,
            audio_duration_secs: None,
            basis: SpeechObservationBasis::Speech(binding.semantic_basis.clone()),
            mode: binding.mode,
            deadline: binding.deadline,
            request_payload_sha256: sha256(checked.payload()),
            request_payload_bytes: checked.payload().len(),
            request_usage: checked.usage(),
            request_limits: checked.limits(),
        };
        if response.status != 200 {
            let json = decode_json(&response.body, JSON_LIMITS)
                .map_err(|cause| observation.refused(cause))?;
            return Err(supplier_error(
                "text_to_speech",
                response.status,
                &json,
                &observation,
            ));
        }
        if response.body.is_empty() {
            return Err(observation.refused(SpeechAdapterCause::EmptyAudio));
        }
        let audio = EncodedSpeechAudio {
            bytes: response.body,
            locale: semantic.locale.clone(),
            voice: semantic.voice.clone(),
            format: semantic.output_format,
        };
        Ok(PreparedSpeechResponse {
            request,
            audio,
            observation,
        })
    }

    /// The voices of the account's library (`GET /v1/voices`), for choosing a character's voice.
    /// Only the text-to-speech route lists voices. One call within `deadline`, never retried; the
    /// list spends no characters.
    pub async fn voices(
        &self,
        deadline: Duration,
        cancellation: impl Future<Output = ()>,
    ) -> Result<Vec<SupplierVoice>, SpeechAdapterError> {
        if self.route != CandidateRouteId::ElevenFlashV25Tts {
            return Err(error(SpeechAdapterCause::UnregisteredRoute));
        }
        let request = HttpRequest::elevenlabs_native_get(
            &format!("{}/v1/voices", self.base),
            &self.credential,
        )
        .with_operation("voices");
        let response = self
            .http
            .execute_profile(
                request,
                deadline,
                cancellation,
                NativeResponseProfile::ElevenJson,
            )
            .await
            .map_err(|failure| SpeechAdapterError {
                cause: SpeechAdapterCause::Transport(failure.cause),
                metadata: Box::new(SpeechResponseMetadata(*failure.metadata)),
                transcription_id: None,
                audio_duration_secs: None,
                error_request_id: None,
                supplier_status: None,
            })?;
        let metadata = SpeechResponseMetadata(response.metadata);
        let refused = |cause| SpeechAdapterError {
            cause,
            metadata: Box::new(metadata.clone()),
            transcription_id: None,
            audio_duration_secs: None,
            error_request_id: None,
            supplier_status: None,
        };
        let json = decode_json(&response.body, VOICE_LIST_JSON_LIMITS).map_err(refused)?;
        if response.status != 200 {
            record_client_error("voices", response.status, &json);
            let mut err = refused(SpeechAdapterCause::Supplier(failure_class(
                response.status,
                &json,
            )));
            err.supplier_status = extract_supplier_status(&json);
            return Err(err);
        }
        parse_voice_list(&json).map_err(refused)
    }
}

fn english_locale(locale: &LocaleTag) -> Result<(), SpeechAdapterError> {
    if locale
        .as_str()
        .split('-')
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("en"))
    {
        Ok(())
    } else {
        Err(error(SpeechAdapterCause::UnsupportedLocale))
    }
}

fn multipart(
    payload: &[u8],
    identity: RequestIdentity,
    keyterms: &[String],
    limit: usize,
) -> Result<(String, Vec<u8>), SpeechAdapterError> {
    let operation = lowercase_hex(identity.operation.as_bytes());
    let boundary = (0..8)
        .map(|n| format!("df-scribe-v2-{operation}-{n}"))
        .find(|b| !payload.windows(b.len()).any(|w| w == b.as_bytes()))
        .ok_or_else(|| error(SpeechAdapterCause::InvalidInput))?;
    let mut body = BoundedRequestBody::new(limit);
    let append_error = |_| {
        error(SpeechAdapterCause::Transport(
            NativeHttpCause::RequestTooLarge,
        ))
    };
    for (name, value) in [
        ("model_id", ELEVEN_STT_MODEL),
        ("language_code", ELEVEN_STT_LANGUAGE),
        ("file_format", "pcm_s16le_16"),
        ("timestamps_granularity", "word"),
        ("diarize", "false"),
        ("tag_audio_events", "false"),
        ("webhook", "false"),
        ("use_multi_channel", "false"),
        ("no_verbatim", "false"),
        ("use_speaker_library", "false"),
        ("detect_speaker_roles", "false"),
    ] {
        let part = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        );
        body.write_all(part.as_bytes()).map_err(append_error)?;
    }
    // The supplier takes one `keyterms` field per term; a JSON array in one field is refused
    // ("invalid_keyword"), observed against the live API 2026-11-06.
    for term in keyterms {
        let part = format!(
            concat!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"keyterms\"\r\n\r\n",
                "{term}\r\n"
            ),
            boundary = boundary,
            term = term
        );
        body.write_all(part.as_bytes()).map_err(append_error)?;
    }
    let file_header = format!(
        concat!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; ",
            "filename=\"audio.pcm\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        ),
        boundary = boundary
    );
    body.write_all(file_header.as_bytes())
        .map_err(append_error)?;
    body.write_all(payload).map_err(append_error)?;
    body.write_all(format!("\r\n--{boundary}--\r\n").as_bytes())
        .map_err(append_error)?;
    Ok((
        format!("multipart/form-data; boundary={boundary}"),
        body.into_bytes(),
    ))
}

fn validate_keyterms(keyterms: &[String]) -> Result<(), SpeechAdapterError> {
    if keyterms.len() > MAXIMUM_STT_KEYTERMS
        || keyterms.iter().any(|term| {
            term.trim().is_empty()
                || term.chars().count() > MAXIMUM_STT_KEYTERM_CHARACTERS
                || term.split_whitespace().count() > 5
                || term.chars().any(|character| {
                    character.is_control()
                        || matches!(character, '<' | '>' | '{' | '}' | '[' | ']' | '\\')
                })
        })
    {
        return Err(error(SpeechAdapterCause::InvalidInput));
    }
    Ok(())
}

fn decode_json(bytes: &[u8], limits: TextSchemaLimits) -> Result<Value, SpeechAdapterCause> {
    if bytes.len() > limits.maximum_schema_bytes {
        return Err(SpeechAdapterCause::Json);
    }
    parse_unique_json(bytes, limits).map_err(|_| SpeechAdapterCause::Json)
}

/// The voices of a `GET /v1/voices` answer, in the supplier's order. A voice that cannot be used
/// (no id, an id that cannot be sent, no name, a text with control characters) is left out; an
/// answer without a `voices` list is refused. Labels that are not text are left out.
fn parse_voice_list(json: &Value) -> Result<Vec<SupplierVoice>, SpeechAdapterCause> {
    let listed = json
        .get("voices")
        .and_then(Value::as_array)
        .ok_or(SpeechAdapterCause::VoiceList)?;
    Ok(listed
        .iter()
        .filter_map(|voice| {
            let labels = voice
                .get("labels")
                .and_then(Value::as_object)
                .map(|labels| {
                    labels
                        .iter()
                        .filter_map(|(key, value)| {
                            value
                                .as_str()
                                .filter(|value| !value.trim().is_empty())
                                .map(|value| (key.clone(), value.to_owned()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let description = voice
                .get("description")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty());
            SupplierVoice::new(
                voice.get("voice_id")?.as_str()?,
                voice.get("name")?.as_str()?,
                labels,
                description,
            )
            .ok()
        })
        .collect())
}

fn optional_id(value: Option<&Value>) -> Result<Option<ProviderRequestId>, SpeechAdapterCause> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s))
            if s.len() <= MAXIMUM_SUPPLIER_ID_BYTES && !s.chars().any(char::is_control) =>
        {
            ProviderRequestId::new(s)
                .map(Some)
                .map_err(|_| SpeechAdapterCause::Transcript)
        }
        _ => Err(SpeechAdapterCause::Transcript),
    }
}

fn optional_time(value: Option<&Value>, maximum: f64) -> Result<Option<f64>, SpeechAdapterCause> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0 && *n <= maximum)
            .map(Some)
            .ok_or(SpeechAdapterCause::Transcript),
    }
}

fn closed_object<'a>(
    value: &'a Value,
    allowed: &[&str],
) -> Result<&'a Map<String, Value>, SpeechAdapterCause> {
    let object = value.as_object().ok_or(SpeechAdapterCause::Transcript)?;
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(SpeechAdapterCause::Transcript);
    }
    Ok(object)
}

fn absent_or_empty(value: Option<&Value>) -> bool {
    matches!(value, None | Some(Value::Null))
        || value.is_some_and(|v| v.as_array().is_some_and(Vec::is_empty))
}

fn parse_transcript(
    json: &Value,
    locale: &LocaleTag,
    duration: Duration,
    maximum: Duration,
) -> Result<ValidatedTranscript, SpeechAdapterCause> {
    let o = closed_object(
        json,
        &[
            "language_code",
            "language_probability",
            "text",
            "words",
            "channel_index",
            "additional_formats",
            "transcription_id",
            "entities",
            "audio_duration_secs",
            "edited_transcript",
        ],
    )?;
    if !matches!(o.get("channel_index"), None | Some(Value::Null))
        || !matches!(o.get("edited_transcript"), None | Some(Value::Null))
        || !absent_or_empty(o.get("entities"))
        || !absent_or_empty(o.get("additional_formats"))
    {
        return Err(SpeechAdapterCause::Transcript);
    }
    optional_id(o.get("transcription_id"))?;
    optional_time(o.get("audio_duration_secs"), maximum.as_secs_f64())?;
    let detected = o
        .get("language_code")
        .and_then(Value::as_str)
        .filter(|s| (2..=3).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphabetic()))
        .ok_or(SpeechAdapterCause::Transcript)?;
    let probability = o
        .get("language_probability")
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite() && (0.0..=1.0).contains(n))
        .ok_or(SpeechAdapterCause::Transcript)?;
    let text = o
        .get("text")
        .and_then(Value::as_str)
        .filter(|s| s.len() <= MAXIMUM_TRANSCRIPT_BYTES)
        .ok_or(SpeechAdapterCause::Transcript)?;
    let values = o
        .get("words")
        .and_then(Value::as_array)
        .filter(|w| w.len() <= MAXIMUM_TRANSCRIPT_WORDS)
        .ok_or(SpeechAdapterCause::Transcript)?;
    let mut words = Vec::new();
    words
        .try_reserve(values.len())
        .map_err(|_| SpeechAdapterCause::Transcript)?;
    let mut bytes = 0usize;
    let mut last_start = 0.0;
    for value in values {
        let w = closed_object(
            value,
            &[
                "text",
                "type",
                "logprob",
                "start",
                "end",
                "speaker_id",
                "characters",
                "channel_index",
            ],
        )?;
        if !matches!(w.get("channel_index"), None | Some(Value::Null))
            || !matches!(w.get("speaker_id"), None | Some(Value::Null))
            || !absent_or_empty(w.get("characters"))
        {
            return Err(SpeechAdapterCause::Transcript);
        }
        let word = w
            .get("text")
            .and_then(Value::as_str)
            .ok_or(SpeechAdapterCause::Transcript)?;
        bytes = bytes
            .checked_add(word.len())
            .filter(|n| *n <= MAXIMUM_TRANSCRIPT_BYTES)
            .ok_or(SpeechAdapterCause::Transcript)?;
        let kind = match w.get("type").and_then(Value::as_str) {
            Some("word") => TranscriptWordKind::Word,
            Some("spacing") => TranscriptWordKind::Spacing,
            _ => return Err(SpeechAdapterCause::Transcript),
        };
        let log_probability = w
            .get("logprob")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n <= 0.0)
            .ok_or(SpeechAdapterCause::Transcript)?;
        let start = optional_time(w.get("start"), duration.as_secs_f64())?;
        let end = optional_time(w.get("end"), duration.as_secs_f64())?;
        if kind == TranscriptWordKind::Word && (start.is_none() || end.is_none()) {
            return Err(SpeechAdapterCause::Transcript);
        }
        if start.zip(end).is_some_and(|(s, e)| s > e) || start.is_some_and(|s| s < last_start) {
            return Err(SpeechAdapterCause::Transcript);
        }
        if let Some(start) = start {
            last_start = start;
        }
        words.push(TranscriptWord {
            text: word.to_owned(),
            kind,
            start_seconds: start,
            end_seconds: end,
            log_probability,
        });
    }
    Ok(ValidatedTranscript {
        locale: locale.clone(),
        text: text.to_owned(),
        detected_language: detected.to_owned(),
        language_probability: probability,
        words,
    })
}

/// The failure class of a supplier's non-200 answer, from its status and its `detail` type,
/// code, or status.
fn failure_class(status: u16, json: &Value) -> ProviderFailureClass {
    let detail = json.get("detail").and_then(Value::as_object);
    let kind = detail.and_then(|d| d.get("type")).and_then(Value::as_str);
    let code = detail.and_then(|d| d.get("code")).and_then(Value::as_str);
    let detail_status = detail.and_then(|d| d.get("status")).and_then(Value::as_str);
    match (status, kind, code) {
        (400 | 422, Some("validation_error" | "invalid_request"), Some(_)) => {
            ProviderFailureClass::InvalidRequest
        }
        (401, Some("authentication_error"), Some(_))
        | (402, Some("payment_required"), Some(_))
        | (403, Some("authorization_error"), Some(_)) => ProviderFailureClass::Denied,
        (401..=403, None, None) if detail_status.is_some() => ProviderFailureClass::Denied,
        (
            429,
            Some("rate_limit_error"),
            Some("rate_limit_exceeded" | "concurrent_limit_exceeded"),
        ) => ProviderFailureClass::Capacity,
        (503, Some("service_unavailable"), Some("service_unavailable" | "maintenance")) => {
            ProviderFailureClass::Unavailable
        }
        _ => ProviderFailureClass::Unknown,
    }
}

fn sanitize_code(raw: &str) -> Option<String> {
    let clean: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .take(MAXIMUM_CLIENT_ERROR_CODE_CHARS)
        .collect();
    (!clean.is_empty()).then_some(clean)
}

fn sanitize_message(raw: &str) -> Option<String> {
    let mut clean = String::new();
    let mut prev_space = false;
    for ch in raw.chars() {
        let mapped = if ch.is_ascii_graphic() {
            ch
        } else if ch.is_whitespace() || ch.is_control() {
            ' '
        } else {
            continue;
        };
        if mapped == ' ' {
            if prev_space || clean.is_empty() {
                continue;
            }
            prev_space = true;
        } else {
            prev_space = false;
        }
        if clean.chars().count() >= MAXIMUM_CLIENT_ERROR_MESSAGE_CHARS {
            break;
        }
        clean.push(mapped);
    }
    let trimmed = clean.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn extract_supplier_status(json: &Value) -> Option<String> {
    let detail = json.get("detail").and_then(Value::as_object)?;
    detail
        .get("status")
        .or_else(|| detail.get("code"))
        .and_then(Value::as_str)
        .and_then(sanitize_code)
}

fn format_client_error_line(operation: &'static str, status: u16, json: &Value) -> Option<String> {
    if !(400..=499).contains(&status) {
        return None;
    }
    let detail = json.get("detail").and_then(Value::as_object);
    let detail_status = extract_supplier_status(json).unwrap_or_else(|| "-".to_owned());
    let detail_type = detail
        .and_then(|d| d.get("type"))
        .and_then(Value::as_str)
        .and_then(sanitize_code)
        .unwrap_or_else(|| "-".to_owned());
    let message = detail
        .and_then(|d| d.get("message"))
        .and_then(Value::as_str)
        .and_then(sanitize_message)
        .unwrap_or_else(|| "-".to_owned());
    Some(format!(
        "PROVIDER elevenlabs_error operation={operation} status={status} \
         detail_status={detail_status} detail_type={detail_type} message={message:?}"
    ))
}

fn record_client_error(operation: &'static str, status: u16, json: &Value) {
    if let Some(line) = format_client_error_line(operation, status, json) {
        df_observe::record_audit_line("PROVIDER", line);
    }
}

fn supplier_error(
    operation: &'static str,
    status: u16,
    json: &Value,
    observation: &NativeSpeechObservation,
) -> SpeechAdapterError {
    record_client_error(operation, status, json);
    let detail = json.get("detail").and_then(Value::as_object);
    let class = failure_class(status, json);
    let mut refused = observation.refused(SpeechAdapterCause::Supplier(class));
    // The error's request id is a diagnostic extra: a malformed one is dropped, the failure stands.
    refused.error_request_id = optional_id(detail.and_then(|d| d.get("request_id")))
        .ok()
        .flatten();
    refused.supplier_status = extract_supplier_status(json);
    refused
}

/// FIPS 180-4 SHA-256 computed in fixed 64-byte blocks with zero heap allocation.
fn sha256(data: &[u8]) -> [u8; 32] {
    const H0: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];
    fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, &chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(chunk);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, delta) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(delta);
        }
    }

    let mut state = H0;
    let (chunks, rem) = data.as_chunks::<64>();
    for chunk in chunks {
        compress(&mut state, chunk);
    }
    let mut block = [0u8; 64];
    block[..rem.len()].copy_from_slice(rem);
    block[rem.len()] = 0x80;
    if rem.len() >= 56 {
        compress(&mut state, &block);
        block = [0u8; 64];
    }
    let bit_len = (data.len() as u64).wrapping_mul(8);
    block[56..64].copy_from_slice(&bit_len.to_be_bytes());
    compress(&mut state, &block);

    let mut out = [0u8; 32];
    for (i, word) in state.into_iter().enumerate() {
        out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use df_model::checkpoint::{Basis, ContentDigest, JobId};
    use df_provider_api::{RequestBinding, RequestModality};
    use df_types::{OperationId, RecoveryEpoch, RevisionLabel, RunId, SessionId, SessionRevision};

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
        let identity = RequestIdentity {
            basis: Basis {
                session: SessionId::from_bytes(&[1; 16]).unwrap(),
                run: RunId::from_bytes(&[2; 16]).unwrap(),
                revision: SessionRevision::new(RecoveryEpoch::new(1).unwrap(), 2),
            },
            job: JobId::from_bytes(&[3; 16]).unwrap(),
            operation: OperationId::from_bytes(&[4; 16]).unwrap(),
            generation: 1,
        };
        let make_binding = || RequestBinding {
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
        };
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
        let checked =
            CheckedRequest::new(make_binding(), &pcm, usage, limits, make_owner()).unwrap();
        let observation = NativeSpeechObservation {
            identity,
            route: CandidateRouteId::ElevenScribeV2Stt,
            metadata: SpeechResponseMetadata::default(),
            workload: usage.usage(),
            transcription_id: None,
            audio_duration_secs: None,
            basis: SpeechObservationBasis::Stt(current.semantic_basis.clone()),
            mode: current.mode,
            deadline: current.deadline,
            request_payload_sha256: sha256(&pcm),
            request_payload_bytes: pcm.len(),
            request_usage: usage,
            request_limits: limits,
        };
        assert_eq!(observation.request_payload_sha256, sha256(&pcm));
        assert_eq!(observation.request_payload_bytes, MINIMUM_PCM_BYTES);
        assert!(observation.matches_stt(&checked));

        // Mutating even a single byte of PCM audio fails matching.
        let mut altered = pcm.clone();
        altered[123] ^= 0x01;
        let other =
            CheckedRequest::new(make_binding(), &altered, usage, limits, make_owner()).unwrap();
        assert!(!observation.matches_stt(&other));

        // Different payload length also fails matching.
        let longer = vec![0x5au8; MINIMUM_PCM_BYTES + 2];
        let other_len =
            CheckedRequest::new(make_binding(), &longer, usage, limits, make_owner()).unwrap();
        assert!(!observation.matches_stt(&other_len));
    }

    async fn capture_request_line(
        content_type: &'static str,
        body: Vec<u8>,
    ) -> (SocketAddr, tokio::task::JoinHandle<String>) {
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
            header_text.lines().next().unwrap_or_default().to_owned()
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
        let make_binding = || RequestBinding {
            identity: test_identity(),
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
        };
        let current = make_binding();
        let make_owner = || RequestOwnerState {
            current: Some(&current),
            elapsed: Duration::ZERO,
            cancelled: false,
        };
        let pcm = vec![0u8; MINIMUM_PCM_BYTES];
        let request = ElevenSttRequest::new(
            make_binding(),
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
                capture_request_line("application/json", serde_json::to_vec(&reply).unwrap()).await;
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
            let request_line = handle.await.unwrap();
            assert_eq!(request_line, expected);
        }
    }

    #[tokio::test]
    async fn speak_omits_enable_logging_by_default_and_sends_it_when_zrm_enabled() {
        let text = "Hello adventurer.";
        let make_binding = || RequestBinding {
            identity: test_identity(),
            semantic_basis: ElevenSpeechBasis {
                modality: RequestModality::Tts,
                source: ContentDigest([5; 32]),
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
        let make_owner = || RequestOwnerState {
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
            make_owner(),
        )
        .unwrap();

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
            let (addr, handle) = capture_request_line("audio/mpeg", b"ID3-audio".to_vec()).await;
            let provider = NativeSpeechProvider::new(
                CandidateRouteId::ElevenFlashV25Tts,
                "test-credential",
                test_http_limits(),
            )
            .unwrap()
            .for_loopback_fixture(addr)
            .unwrap()
            .with_zrm(zrm);

            let _ = provider
                .speak(&request, make_owner(), std::future::pending())
                .await
                .unwrap();
            let request_line = handle.await.unwrap();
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

    async fn capture_request_body(
        content_type: &'static str,
        body: Vec<u8>,
    ) -> (SocketAddr, tokio::task::JoinHandle<Vec<u8>>) {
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
            let header_text = String::from_utf8_lossy(&raw[..header_end]);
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
            raw[header_end..header_end + content_len].to_vec()
        });
        (addr, handle)
    }

    #[tokio::test]
    async fn speak_sends_voice_settings_speed_with_clamping_and_nan_fallback() {
        let text = "Keep your lantern raised.";
        let make_binding = || RequestBinding {
            identity: test_identity(),
            semantic_basis: ElevenSpeechBasis {
                modality: RequestModality::Tts,
                source: ContentDigest([5; 32]),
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
        let make_owner = || RequestOwnerState {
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
            make_owner(),
        )
        .unwrap();

        for (configured, expected_speed) in [
            (None, 1.08),
            (Some(0.85), 0.85),
            (Some(1.0), 1.0),
            (Some(0.3), 0.7),
            (Some(1.9), 1.2),
            (Some(f32::NAN), 1.08),
        ] {
            let (addr, handle) = capture_request_body("audio/mpeg", b"ID3-audio".to_vec()).await;
            let mut provider = NativeSpeechProvider::new(
                CandidateRouteId::ElevenFlashV25Tts,
                "test-credential",
                test_http_limits(),
            )
            .unwrap()
            .for_loopback_fixture(addr)
            .unwrap();
            if let Some(speed) = configured {
                provider = provider.with_tts_speed(speed);
            }
            let _ = provider
                .speak(&request, make_owner(), std::future::pending())
                .await
                .unwrap();
            let sent: Value = serde_json::from_slice(&handle.await.unwrap()).unwrap();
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
        let make_binding = || RequestBinding {
            identity: test_identity(),
            semantic_basis: ElevenSpeechBasis {
                modality: RequestModality::Tts,
                source: ContentDigest([5; 32]),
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
        let make_owner = || RequestOwnerState {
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
            make_owner(),
        )
        .unwrap();

        // 1. Neutral routes to eleven_flash_v2_5 with speed and clean untagged text.
        let (addr, handle) = capture_request_body("audio/mpeg", b"ID3-audio".to_vec()).await;
        let provider = NativeSpeechProvider::new(
            CandidateRouteId::ElevenFlashV25Tts,
            "test-credential",
            test_http_limits(),
        )
        .unwrap()
        .for_loopback_fixture(addr)
        .unwrap();
        let _ = provider
            .speak_with_delivery(
                &request,
                make_owner(),
                std::future::pending(),
                VoiceDelivery::Neutral,
            )
            .await
            .unwrap();
        let neutral_body: Value = serde_json::from_slice(&handle.await.unwrap()).unwrap();
        assert_eq!(neutral_body["model_id"], ELEVEN_TTS_MODEL);
        assert_eq!(neutral_body["text"], text);
        assert_eq!(neutral_body["language_code"], ELEVEN_TTS_LANGUAGE);
        assert!(neutral_body["voice_settings"].get("speed").is_some());
        assert!(neutral_body["voice_settings"].get("stability").is_none());

        // 2. Whisper routes to eleven_v3 with [whispers], stability 0.0, and NO speed key.
        let (addr, handle) = capture_request_body("audio/mpeg", b"ID3-audio".to_vec()).await;
        let provider = NativeSpeechProvider::new(
            CandidateRouteId::ElevenFlashV25Tts,
            "test-credential",
            test_http_limits(),
        )
        .unwrap()
        .for_loopback_fixture(addr)
        .unwrap();
        let _ = provider
            .speak_with_delivery(
                &request,
                make_owner(),
                std::future::pending(),
                VoiceDelivery::Whisper,
            )
            .await
            .unwrap();
        let whisper_body: Value = serde_json::from_slice(&handle.await.unwrap()).unwrap();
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
        let (addr, handle) = capture_request_body("audio/mpeg", b"ID3-audio".to_vec()).await;
        let provider = NativeSpeechProvider::new(
            CandidateRouteId::ElevenFlashV25Tts,
            "test-credential",
            test_http_limits(),
        )
        .unwrap()
        .for_loopback_fixture(addr)
        .unwrap();
        let _ = provider
            .speak_with_delivery(
                &request,
                make_owner(),
                std::future::pending(),
                VoiceDelivery::Solemn,
            )
            .await
            .unwrap();
        let solemn_body: Value = serde_json::from_slice(&handle.await.unwrap()).unwrap();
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
            let make_binding = || RequestBinding {
                identity: test_identity(),
                semantic_basis: ElevenSpeechBasis {
                    modality: RequestModality::Tts,
                    source: ContentDigest([6; 32]),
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
            let make_owner = || RequestOwnerState {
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
                make_owner(),
            )
            .unwrap();
            let (addr, handle) = capture_request_body("audio/mpeg", b"ID3-audio".to_vec()).await;
            let provider = NativeSpeechProvider::new(
                CandidateRouteId::ElevenFlashV25Tts,
                "test-credential",
                test_http_limits(),
            )
            .unwrap()
            .for_loopback_fixture(addr)
            .unwrap();
            let _ = provider
                .speak_with_expression(&request, make_owner(), std::future::pending(), expression)
                .await
                .unwrap();
            serde_json::from_slice(&handle.await.unwrap()).unwrap()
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
}
