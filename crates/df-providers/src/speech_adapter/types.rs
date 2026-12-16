//! Speech adapter contract types, typed errors, observations, and prepared responses.

use std::{collections::BTreeMap, fmt, time::Duration};

use df_model::checkpoint::ExecutionMode;
use df_provider_api::{
    CheckedModalityRequest, CheckedRequest, ProviderEvent, ProviderRequestId as EventId,
    RequestBasis, RequestError, RequestIdentity, RequestLimits, RequestOwnerState, RequestUsage,
    SttEvent, SttEventKind, SttRequest, SttSemantics, TtsEvent, TtsEventKind, TtsRequest,
    TtsSemantics,
};
use df_types::{LocaleTag, Usage};

use crate::native_http::{NativeHttpError, NativeHttpMetadata};
use crate::{CandidateRouteId, NativeHttpCause, ProviderFailureClass, ProviderRequestId};

use super::config::{MAXIMUM_VOICE_ID_BYTES, MAXIMUM_VOICE_TEXT_BYTES};
use super::digest::sha256;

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
    pub(super) fn from_native(metadata: NativeHttpMetadata) -> Self {
        Self(metadata)
    }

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
    pub(super) fn new(cause: SpeechAdapterCause) -> Self {
        Self::with_metadata(cause, SpeechResponseMetadata::default())
    }

    pub(super) fn with_metadata(
        cause: SpeechAdapterCause,
        metadata: SpeechResponseMetadata,
    ) -> Self {
        Self {
            cause,
            metadata: Box::new(metadata),
            transcription_id: None,
            audio_duration_secs: None,
            error_request_id: None,
            supplier_status: None,
        }
    }

    pub(super) fn from_transport(error: NativeHttpError) -> Self {
        Self::with_metadata(
            SpeechAdapterCause::Transport(error.cause),
            SpeechResponseMetadata::from_native(*error.metadata),
        )
    }

    pub(super) fn with_supplier_details(
        mut self,
        error_request_id: Option<ProviderRequestId>,
        supplier_status: Option<String>,
    ) -> Self {
        self.error_request_id = error_request_id;
        self.supplier_status = supplier_status;
        self
    }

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
            return Err(SpeechAdapterError::new(SpeechAdapterCause::VoiceList));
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
    pub(super) fn new(
        locale: LocaleTag,
        text: String,
        detected_language: String,
        language_probability: f64,
        words: Vec<TranscriptWord>,
    ) -> Self {
        Self {
            locale,
            text,
            detected_language,
            language_probability,
            words,
        }
    }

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
    pub(super) fn new(
        bytes: Vec<u8>,
        locale: LocaleTag,
        voice: String,
        format: SpeechOutputFormat,
    ) -> Self {
        Self {
            bytes,
            locale,
            voice,
            format,
        }
    }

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
pub(super) enum SpeechObservationBasis {
    Stt(ElevenSttBasis),
    Speech(ElevenSpeechBasis),
}

impl NativeSpeechObservation {
    fn from_parts<Semantic>(
        route: CandidateRouteId,
        metadata: SpeechResponseMetadata,
        binding: &df_provider_api::RequestBinding<Semantic>,
        payload: &[u8],
        usage: RequestUsage,
        limits: RequestLimits,
        basis: SpeechObservationBasis,
    ) -> Self {
        Self {
            identity: binding.identity,
            route,
            metadata,
            workload: usage.usage(),
            transcription_id: None,
            audio_duration_secs: None,
            basis,
            mode: binding.mode,
            deadline: binding.deadline,
            request_payload_sha256: sha256(payload),
            request_payload_bytes: payload.len(),
            request_usage: usage,
            request_limits: limits,
        }
    }

    pub(super) fn new<Semantic>(
        route: CandidateRouteId,
        metadata: SpeechResponseMetadata,
        checked: &CheckedModalityRequest<Semantic>,
        basis: SpeechObservationBasis,
    ) -> Self {
        Self::from_parts(
            route,
            metadata,
            checked.binding(),
            checked.payload(),
            checked.usage(),
            checked.limits(),
            basis,
        )
    }

    #[cfg(test)]
    pub(super) fn from_checked<Semantic>(
        route: CandidateRouteId,
        metadata: SpeechResponseMetadata,
        checked: &CheckedRequest<Semantic>,
        basis: SpeechObservationBasis,
    ) -> Self {
        Self::from_parts(
            route,
            metadata,
            checked.binding(),
            checked.payload(),
            checked.usage(),
            checked.limits(),
            basis,
        )
    }

    pub(super) fn set_transcription_facts(
        &mut self,
        transcription_id: Option<ProviderRequestId>,
        audio_duration_secs: Option<f64>,
    ) {
        self.transcription_id = transcription_id;
        self.audio_duration_secs = audio_duration_secs;
    }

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
    pub(super) fn refused(&self, cause: SpeechAdapterCause) -> SpeechAdapterError {
        SpeechAdapterError {
            cause,
            metadata: Box::new(self.metadata.clone()),
            transcription_id: self.transcription_id.clone(),
            audio_duration_secs: self.audio_duration_secs,
            error_request_id: None,
            supplier_status: None,
        }
    }

    #[cfg(test)]
    pub(super) fn request_payload_sha256(&self) -> [u8; 32] {
        self.request_payload_sha256
    }

    #[cfg(test)]
    pub(super) fn request_payload_bytes(&self) -> usize {
        self.request_payload_bytes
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

impl<'a> PreparedSttResponse<'a> {
    pub(super) fn new(
        request: &'a ElevenSttRequest,
        transcript: ValidatedTranscript,
        observation: NativeSpeechObservation,
    ) -> Self {
        Self {
            request,
            transcript,
            observation,
        }
    }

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

impl<'a> PreparedSpeechResponse<'a> {
    pub(super) fn new(
        request: &'a ElevenSpeechRequest,
        audio: EncodedSpeechAudio,
        observation: NativeSpeechObservation,
    ) -> Self {
        Self {
            request,
            audio,
            observation,
        }
    }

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
