//! Bounded native ElevenLabs Scribe v2 and Flash v2.5 profiles, and the account's voice list.
//! Wire sources observed 2026-10-11:
//! <https://elevenlabs.io/docs/api-reference/speech-to-text/convert>
//! <https://elevenlabs.io/docs/api-reference/text-to-speech/stream>
//! <https://elevenlabs.io/docs/api-reference/voices/search> (`GET /v1/voices`, observed 2026-11-08)
//! Encoded audio and transcripts remain candidates; neither settles supplier spend.

use std::{collections::BTreeMap, fmt, future::Future, io::Write, net::SocketAddr, time::Duration};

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
/// The text-to-speech model every request is sent with. Callers that key a stored clip read it
/// from here, so a changed model is a changed key.
pub const ELEVEN_TTS_MODEL: &str = "eleven_flash_v2_5";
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
    request_payload: Box<[u8]>,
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
        self.request_payload.as_ref() == request.payload()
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
}

impl fmt::Debug for NativeSpeechProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("NativeSpeechProvider([REDACTED])")
    }
}

impl NativeSpeechProvider {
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
        })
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
        let body = multipart(
            bytes,
            binding.identity,
            &semantic.keyterms,
            self.http.limits().maximum_request_bytes,
        )?;
        let mapped = HttpRequest::elevenlabs_native(
            &format!("{}/v1/speech-to-text", self.base),
            &self.credential,
            body.0,
            body.1,
        )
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
            })?;
        let metadata = SpeechResponseMetadata(response.metadata);
        let json =
            decode_json(&response.body, JSON_LIMITS).map_err(|cause| SpeechAdapterError {
                cause,
                metadata: Box::new(metadata.clone()),
                transcription_id: None,
                audio_duration_secs: None,
                error_request_id: None,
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
            request_payload: checked.payload().into(),
            request_usage: checked.usage(),
            request_limits: checked.limits(),
        };
        if response.status != 200 {
            return Err(supplier_error(response.status, &json, &observation));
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
        serde_json::to_writer(
            &mut body,
            &serde_json::json!({
                "text": text,
                "model_id": ELEVEN_TTS_MODEL,
                "language_code": ELEVEN_TTS_LANGUAGE,
            }),
        )
        .map_err(|_| {
            error(SpeechAdapterCause::Transport(
                NativeHttpCause::RequestTooLarge,
            ))
        })?;
        let endpoint = format!(
            "{}/v1/text-to-speech/{}/stream?output_format={}",
            self.base,
            encode_path_segment(&semantic.voice),
            semantic.output_format.query_value()
        );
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
            request_payload: checked.payload().into(),
            request_usage: checked.usage(),
            request_limits: checked.limits(),
        };
        if response.status != 200 {
            let json = decode_json(&response.body, JSON_LIMITS)
                .map_err(|cause| observation.refused(cause))?;
            return Err(supplier_error(response.status, &json, &observation));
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
            })?;
        let metadata = SpeechResponseMetadata(response.metadata);
        let refused = |cause| SpeechAdapterError {
            cause,
            metadata: Box::new(metadata.clone()),
            transcription_id: None,
            audio_duration_secs: None,
            error_request_id: None,
        };
        let json = decode_json(&response.body, VOICE_LIST_JSON_LIMITS).map_err(refused)?;
        if response.status != 200 {
            return Err(refused(SpeechAdapterCause::Supplier(failure_class(
                response.status,
                &json,
            ))));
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

/// The failure class of a supplier's non-200 answer, from its status and its `detail` type and
/// code.
fn failure_class(status: u16, json: &Value) -> ProviderFailureClass {
    let detail = json.get("detail").and_then(Value::as_object);
    let kind = detail.and_then(|d| d.get("type")).and_then(Value::as_str);
    let code = detail.and_then(|d| d.get("code")).and_then(Value::as_str);
    match (status, kind, code) {
        (400 | 422, Some("validation_error" | "invalid_request"), Some(_)) => {
            ProviderFailureClass::InvalidRequest
        }
        (401, Some("authentication_error"), Some(_))
        | (402, Some("payment_required"), Some(_))
        | (403, Some("authorization_error"), Some(_)) => ProviderFailureClass::Denied,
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

fn supplier_error(
    status: u16,
    json: &Value,
    observation: &NativeSpeechObservation,
) -> SpeechAdapterError {
    let detail = json.get("detail").and_then(Value::as_object);
    let class = failure_class(status, json);
    let mut refused = observation.refused(SpeechAdapterCause::Supplier(class));
    // The error's request id is a diagnostic extra: a malformed one is dropped, the failure stands.
    refused.error_request_id = optional_id(detail.and_then(|d| d.get("request_id")))
        .ok()
        .flatten();
    refused
}
