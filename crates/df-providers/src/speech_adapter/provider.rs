//! Native ElevenLabs speech provider: transcription, expressive/neutral TTS, and voice listing.

use std::{fmt, future::Future, net::SocketAddr, time::Duration};

use serde_json::Value;

use df_model::checkpoint::ExecutionMode;
use df_provider_api::{CheckedModalityRequest, RequestBasis, RequestOwnerState};
use df_types::{Usage, UsageUnit};

use crate::http_contract::encode_path_segment;
use crate::native_http::{
    BoundedRequestBody, NativeHttp, NativeHttpResponse, NativeResponseProfile,
    is_literal_localhost, is_valid_credential,
};
use crate::{CandidateRouteId, HttpRequest, NativeHttpCause, NativeHttpLimits};

use super::config::{
    DEFAULT_ELEVENLABS_TTS_SPEED, ELEVEN_BASE, ELEVEN_TTS_LANGUAGE, ELEVEN_TTS_MODEL,
    ELEVEN_V3_TTS_MODEL, ELEVENLABS_TTS_SPEED_ENV, JSON_LIMITS, MAXIMUM_ELEVENLABS_TTS_SPEED,
    MAXIMUM_PCM_BYTES, MAXIMUM_SPEECH_CHARACTERS, MAXIMUM_VOICE_ID_BYTES,
    MINIMUM_ELEVENLABS_TTS_SPEED, MINIMUM_PCM_BYTES, NANOSECONDS_PER_SAMPLE,
    VOICE_LIST_JSON_LIMITS, elevenlabs_zrm_enabled, sanitize_tts_speed, tts_speed_json_number,
};
use super::delivery::{VoiceDelivery, VoiceExpression, has_v3_audio_tags, strip_v3_audio_tags};
use super::error_classify::{supplier_error, supplier_error_with_metadata};
use super::types::{
    ElevenSpeechBasis, ElevenSpeechRequest, ElevenSttBasis, ElevenSttRequest, EncodedSpeechAudio,
    NativeSpeechObservation, PreparedSpeechResponse, PreparedSttResponse, SpeechAdapterCause,
    SpeechAdapterError, SpeechInputFormat, SpeechObservationBasis, SpeechOutputFormat,
    SpeechResponseMetadata, SpeechTranscriptProfile, SupplierVoice,
};
use super::wire::{
    decode_json, english_locale, multipart, optional_id, parse_transcript, parse_voice_list,
    validate_keyterms,
};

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
            return Err(SpeechAdapterError::new(
                SpeechAdapterCause::UnregisteredRoute,
            ));
        }
        if !is_valid_credential(credential) {
            return Err(SpeechAdapterError::new(
                SpeechAdapterCause::InvalidCredential,
            ));
        }
        let http = NativeHttp::new(limits, false).map_err(|failure| {
            SpeechAdapterError::new(SpeechAdapterCause::Transport(failure.cause))
        })?;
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
    /// reading `DF_ELEVENLABS_ZRM`.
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

    fn validate_live_dispatch<Semantic: Eq>(
        &self,
        checked: &CheckedModalityRequest<Semantic>,
        owner: RequestOwnerState<'_, RequestBasis<Semantic>>,
        expected_route: CandidateRouteId,
    ) -> Result<(), SpeechAdapterError> {
        checked
            .validate_current(owner)
            .map_err(|e| SpeechAdapterError::new(SpeechAdapterCause::Owner(e)))?;
        if self.route != expected_route {
            return Err(SpeechAdapterError::new(
                SpeechAdapterCause::UnregisteredRoute,
            ));
        }
        if checked.binding().mode != ExecutionMode::Live {
            return Err(SpeechAdapterError::new(
                SpeechAdapterCause::ModeDoesNotDispatch,
            ));
        }
        Ok(())
    }

    async fn execute_http(
        &self,
        request: HttpRequest,
        remaining_deadline: Duration,
        cancellation: impl Future<Output = ()>,
        profile: NativeResponseProfile,
    ) -> Result<NativeHttpResponse, SpeechAdapterError> {
        self.http
            .execute_profile(request, remaining_deadline, cancellation, profile)
            .await
            .map_err(SpeechAdapterError::from_transport)
    }

    fn stt_endpoint(&self) -> String {
        if self.zrm_enabled() {
            format!("{}/v1/speech-to-text?enable_logging=false", self.base)
        } else {
            format!("{}/v1/speech-to-text", self.base)
        }
    }

    fn tts_endpoint(&self, voice: &str, format: SpeechOutputFormat) -> String {
        let encoded_voice = encode_path_segment(voice);
        let output_format = format.query_value();
        if self.zrm_enabled() {
            format!(
                "{}/v1/text-to-speech/{encoded_voice}/stream?output_format={output_format}&enable_logging=false",
                self.base
            )
        } else {
            format!(
                "{}/v1/text-to-speech/{encoded_voice}/stream?output_format={output_format}",
                self.base
            )
        }
    }

    /// Separate fixture construction accepts only literal loopback, fixed paths,
    /// and no DNS/production fallback. It does not change production factories.
    pub fn for_loopback_fixture(mut self, address: SocketAddr) -> Result<Self, SpeechAdapterError> {
        if !is_literal_localhost(address) {
            return Err(SpeechAdapterError::new(SpeechAdapterCause::Transport(
                NativeHttpCause::InvalidEndpoint,
            )));
        }
        self.http = NativeHttp::new(self.http.limits(), true).map_err(|failure| {
            SpeechAdapterError::new(SpeechAdapterCause::Transport(failure.cause))
        })?;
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
        let checked = request.checked();
        self.validate_live_dispatch(checked, owner, CandidateRouteId::ElevenScribeV2Stt)?;
        let binding = checked.binding();
        let semantic = &binding.semantic_basis.semantic;
        if semantic.audio_format != SpeechInputFormat::PcmS16Le16Mono
            || semantic.transcript_profile != SpeechTranscriptProfile::FinalWords
        {
            return Err(SpeechAdapterError::new(SpeechAdapterCause::InvalidProfile));
        }
        english_locale(&semantic.locale)?;
        validate_keyterms(&semantic.keyterms)?;
        let bytes = checked.payload();
        if !(MINIMUM_PCM_BYTES..=MAXIMUM_PCM_BYTES).contains(&bytes.len())
            || !bytes.len().is_multiple_of(2)
        {
            return Err(SpeechAdapterError::new(SpeechAdapterCause::InvalidInput));
        }
        let duration = Duration::from_nanos((bytes.len() as u64 / 2) * NANOSECONDS_PER_SAMPLE);
        let milliseconds = duration.as_nanos().div_ceil(1_000_000);
        if checked.usage().tokens() != 0
            || checked.usage().duration() != duration
            || checked.usage().usage() != Usage::new(milliseconds, UsageUnit::AudioMillisecond)
        {
            return Err(SpeechAdapterError::new(SpeechAdapterCause::InvalidInput));
        }
        let (content_type, body) = multipart(
            bytes,
            binding.identity,
            &semantic.keyterms,
            self.http.limits().maximum_request_bytes,
        )?;
        let endpoint = self.stt_endpoint();
        let mapped =
            HttpRequest::elevenlabs_native(&endpoint, &self.credential, content_type, body)
                .with_operation("speech_to_text");
        let response = self
            .execute_http(
                mapped,
                binding.deadline.saturating_sub(elapsed),
                cancellation,
                NativeResponseProfile::ElevenJson,
            )
            .await?;
        let metadata = SpeechResponseMetadata::from_native(response.metadata);
        let json = decode_json(&response.body, JSON_LIMITS)
            .map_err(|cause| SpeechAdapterError::with_metadata(cause, metadata.clone()))?;
        let mut observation = NativeSpeechObservation::new(
            self.route,
            metadata,
            checked,
            SpeechObservationBasis::Stt(binding.semantic_basis.clone()),
        );
        if response.status != 200 {
            return Err(supplier_error(
                "speech_to_text",
                response.status,
                &json,
                &observation,
            ));
        }
        // A malformed id is refused below by `parse_transcript`; here it is only not kept.
        let transcription_id = optional_id(json.get("transcription_id")).ok().flatten();
        let audio_duration_secs = json
            .get("audio_duration_secs")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n >= 0.0);
        observation.set_transcription_facts(transcription_id, audio_duration_secs);
        let transcript = parse_transcript(
            &json,
            &semantic.locale,
            duration,
            checked.limits().max_duration(),
        )
        .map_err(|cause| observation.refused(cause))?;
        Ok(PreparedSttResponse::new(request, transcript, observation))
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
        let checked = request.checked();
        self.validate_live_dispatch(checked, owner, CandidateRouteId::ElevenFlashV25Tts)?;
        let binding = checked.binding();
        let semantic = &binding.semantic_basis.semantic;
        if semantic.output_format != SpeechOutputFormat::Mp3At22050Hz32Kbps
            || semantic.pcm_format.is_some()
            || semantic.timebase.is_some()
        {
            return Err(SpeechAdapterError::new(SpeechAdapterCause::InvalidProfile));
        }
        english_locale(&semantic.locale)?;
        let text = std::str::from_utf8(checked.payload())
            .map_err(|_| SpeechAdapterError::new(SpeechAdapterCause::InvalidInput))?;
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
            return Err(SpeechAdapterError::new(SpeechAdapterCause::InvalidInput));
        }
        let mut body = BoundedRequestBody::new(self.http.limits().maximum_request_bytes);
        let payload = build_tts_payload(text, expression, self.tts_speed());
        serde_json::to_writer(&mut body, &payload).map_err(|_| {
            SpeechAdapterError::new(SpeechAdapterCause::Transport(
                NativeHttpCause::RequestTooLarge,
            ))
        })?;
        let endpoint = self.tts_endpoint(&semantic.voice, semantic.output_format);
        let mapped = HttpRequest::elevenlabs_native(
            &endpoint,
            &self.credential,
            "application/json".to_owned(),
            body.into_bytes(),
        )
        .with_operation("text_to_speech");
        let response = self
            .execute_http(
                mapped,
                binding.deadline.saturating_sub(elapsed),
                cancellation,
                NativeResponseProfile::AudioMpeg,
            )
            .await?;
        let observation = NativeSpeechObservation::new(
            self.route,
            SpeechResponseMetadata::from_native(response.metadata),
            checked,
            SpeechObservationBasis::Speech(binding.semantic_basis.clone()),
        );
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
        let audio = EncodedSpeechAudio::new(
            response.body,
            semantic.locale.clone(),
            semantic.voice.clone(),
            semantic.output_format,
        );
        Ok(PreparedSpeechResponse::new(request, audio, observation))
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
            return Err(SpeechAdapterError::new(
                SpeechAdapterCause::UnregisteredRoute,
            ));
        }
        let request = HttpRequest::elevenlabs_native_get(
            &format!("{}/v1/voices", self.base),
            &self.credential,
        )
        .with_operation("voices");
        let response = self
            .execute_http(
                request,
                deadline,
                cancellation,
                NativeResponseProfile::ElevenJson,
            )
            .await?;
        let metadata = SpeechResponseMetadata::from_native(response.metadata);
        let json = decode_json(&response.body, VOICE_LIST_JSON_LIMITS)
            .map_err(|cause| SpeechAdapterError::with_metadata(cause, metadata.clone()))?;
        if response.status != 200 {
            return Err(supplier_error_with_metadata(
                "voices",
                response.status,
                &json,
                metadata,
            ));
        }
        parse_voice_list(&json).map_err(|cause| SpeechAdapterError::with_metadata(cause, metadata))
    }
}

/// ElevenLabs `eleven_v3` only accepts discrete stability `{0.0, 0.5, 1.0}` and rejects
/// `voice_settings.speed`.
fn build_tts_payload(text: &str, expression: VoiceExpression, tts_speed: f32) -> Value {
    if expression.delivery.is_expressive() || has_v3_audio_tags(text) {
        serde_json::json!({
            "text": expression.delivery.apply_v3_tag(text),
            "model_id": ELEVEN_V3_TTS_MODEL,
            "language_code": ELEVEN_TTS_LANGUAGE,
            "voice_settings": {
                "stability": expression.eleven_v3_stability(),
            },
        })
    } else {
        let speed = tts_speed_json_number(tts_speed);
        serde_json::json!({
            "text": strip_v3_audio_tags(text),
            "model_id": ELEVEN_TTS_MODEL,
            "language_code": ELEVEN_TTS_LANGUAGE,
            "voice_settings": {
                "speed": speed,
            },
        })
    }
}
