//! Dated supplier route evidence for native provider adapters.
//!
//! Published rates and model pages are research evidence. They do not establish
//! account access, current capacity, rights, or permission to dispatch provider work.

/// OpenAI Images Edit `prompt` maximum (`maxLength: 32000`), documented at:
/// <https://developers.openai.com/api/reference/resources/images/methods/edit>.
pub const IMAGE_EDIT_MAXIMUM_PROMPT_CHARACTERS: usize = 32_000;

mod http_contract;
mod output_fetch;
mod reconciliation;
mod registry;

#[cfg(not(target_arch = "wasm32"))]
mod metering;
#[cfg(not(target_arch = "wasm32"))]
mod native_http;
#[cfg(not(target_arch = "wasm32"))]
mod openai_image;
#[cfg(not(target_arch = "wasm32"))]
mod speech_adapter;
#[cfg(not(target_arch = "wasm32"))]
mod systemone;
#[cfg(not(target_arch = "wasm32"))]
mod text_response;
#[cfg(not(target_arch = "wasm32"))]
mod text_schema;
#[cfg(not(target_arch = "wasm32"))]
pub use metering::{
    AnsweredUsage, CallMeter, CallTicket, MeterSlot, MeteredClient, SentCall,
    refusal_may_be_billed, settle_refusal, settle_status, status_may_be_billed,
};
#[cfg(not(target_arch = "wasm32"))]
pub use systemone::{SystemOneChoiceProvider, SystemOneError};

#[cfg(not(target_arch = "wasm32"))]
pub use reconciliation::{reconcile_speech_attempt, reconcile_stt_attempt};
#[cfg(not(target_arch = "wasm32"))]
pub use registry::registered_speech_provider;
#[cfg(not(target_arch = "wasm32"))]
pub use speech_adapter::{
    ELEVEN_STT_LANGUAGE, ELEVEN_STT_MODEL, ELEVEN_TTS_LANGUAGE, ELEVEN_TTS_MODEL,
    ELEVEN_V3_TTS_MODEL, ElevenSpeechBasis, ElevenSpeechRequest, ElevenSttBasis, ElevenSttRequest,
    EncodedSpeechAudio, NativeSpeechObservation, NativeSpeechProvider, PreparedSpeechResponse,
    PreparedSttResponse, SpeechAdapterCause, SpeechAdapterError, SpeechInputFormat,
    SpeechOutputFormat, SpeechResponseMetadata, SpeechTranscriptProfile, SupplierVoice,
    TranscriptWord, TranscriptWordKind, ValidatedTranscript, VoiceDelivery, VoiceExpression,
    has_v3_audio_tags, strip_v3_audio_tags,
};

#[cfg(not(target_arch = "wasm32"))]
pub use native_http::{
    CODEX_MODE_VARIABLE, DISABLE_OPENAI_API_VARIABLE, MAXIMUM_BODY_BYTES, MAXIMUM_CHUNKS,
    MAXIMUM_EXCHANGE_TIME, MAXIMUM_HEADER_BYTES, NativeHttp, NativeHttpCause, NativeHttpError,
    NativeHttpLimits, NativeHttpMetadata, NativeHttpResponse, NativeRetryAfter,
    NativeRetryAfterValue, ProviderLimits, SendState, is_valid_credential,
};
#[cfg(not(target_arch = "wasm32"))]
pub use openai_image::{
    OPENAI_IMAGE_BACKEND, OPENAI_IMAGE_DEFAULT_BASE_URL, OPENAI_IMAGE_DEFAULT_MODEL,
    OpenAiImageCause, OpenAiImageClient, OpenAiImageConfig, OpenAiImageError, OpenAiImageInput,
    OpenAiImageOutput, OpenAiImageRequest,
};
#[cfg(not(target_arch = "wasm32"))]
pub use registry::registered_text_provider;
#[cfg(not(target_arch = "wasm32"))]
pub use text_response::{
    NativeTextProvider, PreparedTextResponse, ReasoningEffort, TextContractCause,
    TextProviderConfig, TextResponseError, TextResponseObservation, TextTokenUsage,
    ValidatedTextOutput,
};
#[cfg(not(target_arch = "wasm32"))]
pub use text_schema::{TextOutputSchema, TextSchemaError, TextSchemaLimits, parse_unique_json};

pub use df_provider_api::ProviderFailureClass;
pub use http_contract::{
    ElevenLabsAudioObservation, FalQueueObservation, FalSubmitObservation, HttpMethod, HttpRequest,
    HttpRequestError, ProviderImageMetadata, ProviderName, ProviderRequestId, classify_fal_status,
    classify_fal_status_response, classify_fal_submit_response, elevenlabs_stream_request,
    fal_result_request, fal_status_request, fal_submit_request, validate_elevenlabs_audio,
    validate_fal_images,
};
pub use reconciliation::{
    ProviderAttemptIdentity, ReconciliationCapability, ReconciliationInput, ReconciliationLookup,
    reconcile_provider_attempt, reconciliation_capability,
};
pub use registry::{
    BillingUnit, CandidateRoute, CandidateRouteId, Capability, DispatchBlockError,
    EvidenceReference, Gate, GateStatus, LicenseEvidence, PublishedRate, RoundingRule,
    UnsupportedCapabilityError, assess_dispatch_gates, candidate_for, candidate_routes,
};

pub use output_fetch::{
    DecodedImageFacts, DecoderPolicy, DecoderRequirements, DnsInspection, FetchResponseFacts,
    OutputFetchError, OutputFetchPlan, decode_output, fetch_output, inspect_decoded_image,
    inspect_dns_answers, inspect_fetch_response, prepare_output_fetch_plan,
};

#[cfg(not(target_arch = "wasm32"))]
mod fal_media;
#[cfg(not(target_arch = "wasm32"))]
mod media_container;
#[cfg(not(target_arch = "wasm32"))]
mod native_media_fetch;
#[cfg(not(target_arch = "wasm32"))]
pub use fal_media::{
    EncodedFalMedia, FalCancellationObservation, FalHttpFacts, FalLoopFrames, FalMediaCause,
    FalMediaCompletion, FalMediaConfig, FalMediaError, FalMediaFamily, FalMediaJob,
    FalReferenceFrame, FalSoundBasis, FalSoundJob, FalSoundProfile, FalSoundRequest,
    FalSoundSemantics, FalVideoBasis, FalVideoCompletionEvent, FalVideoJob, FalVideoProfile,
    FalVideoRequest, FalVideoSemantics, HAPPY_WAN_PRIME_REFERENCE_TO_VIDEO,
    HAPPY_WAN_REFERENCE_TO_VIDEO, HAPPY_WAN_US_PRIME_REFERENCE_TO_VIDEO, KLING_O1_IMAGE_TO_VIDEO,
    NativeFalMediaProvider, PreparedFalMediaResponse, SEEDANCE_2_FAST_IMAGE_TO_VIDEO,
    SEEDANCE_2_FAST_REFERENCE_TO_VIDEO, SEEDANCE_2_IMAGE_TO_VIDEO, SEEDANCE_2_REFERENCE_TO_VIDEO,
    SEEDANCE_25_FLASH_REFERENCE_TO_VIDEO, SEEDANCE_25_IMAGE_TO_VIDEO,
    SEEDANCE_25_REFERENCE_TO_VIDEO, SEEDANCE_25_US_REFERENCE_TO_VIDEO,
    WAN_3_PRIME_REFERENCE_TO_VIDEO, WAN_3_REFERENCE_TO_VIDEO, WAN_27_REFERENCE_TO_VIDEO,
};
#[cfg(not(target_arch = "wasm32"))]
pub use media_container::{
    EncodedMediaFacts, MediaContainerCause, MediaContainerError, MediaTimebase,
    inspect_png_off_worker,
};
#[cfg(not(target_arch = "wasm32"))]
pub use native_media_fetch::{
    BflDeliveryCause, BflDeliveryError, FalCdnPin, FalCdnPinError, fetch_bfl_delivery,
    fetch_fal_binary,
};
#[cfg(not(target_arch = "wasm32"))]
pub use registry::registered_fal_media_provider;
#[cfg(not(target_arch = "wasm32"))]
mod head_locate;
#[cfg(not(target_arch = "wasm32"))]
pub use head_locate::{HeadBox, LocatedHead};
#[cfg(not(target_arch = "wasm32"))]
mod embeddings;
#[cfg(not(target_arch = "wasm32"))]
pub use embeddings::{
    EMBEDDING_DIMENSIONS, EMBEDDING_MAXIMUM_INPUT_CHARACTERS, EMBEDDING_MAXIMUM_INPUTS,
    EMBEDDING_MODEL_SMALL, EmbeddingBatch, EmbeddingConfig, EmbeddingError,
    NativeEmbeddingProvider,
};
#[cfg(not(target_arch = "wasm32"))]
mod bfl_image;
#[cfg(not(target_arch = "wasm32"))]
mod fal_image;
#[cfg(not(target_arch = "wasm32"))]
pub use bfl_image::BFL_FLUX3_IMAGE;
#[cfg(not(target_arch = "wasm32"))]
pub use fal_image::{BACKGROUND_REMOVAL, FLUX_KONTEXT_MULTI, FLUX_ULTRA};
#[cfg(not(target_arch = "wasm32"))]
mod eleven_music;
#[cfg(not(target_arch = "wasm32"))]
pub use eleven_music::{
    AMBIENCE_MAXIMUM_SECONDS, ElevenMusicConfig, ElevenMusicError, GeneratedAudio,
    MUSIC_MAXIMUM_LENGTH_MS, MUSIC_MAXIMUM_PROMPT_CHARACTERS, MUSIC_MINIMUM_LENGTH_MS, MUSIC_MODEL,
    NativeElevenMusicProvider, SOUND_MODEL,
};
#[cfg(not(target_arch = "wasm32"))]
mod fal_segment;
#[cfg(not(target_arch = "wasm32"))]
pub use fal_segment::{
    FalSegmentError, MAXIMUM_MASKS, MaskError, MaskRows, MaskRun, PixelBox, SegmentInstance,
    SegmentModel,
};
#[cfg(not(target_arch = "wasm32"))]
mod worldlabs;
#[cfg(not(target_arch = "wasm32"))]
pub use worldlabs::{
    MarbleModel, NativeWorldLabs, OperationId, PlyResolution, WorldLabsConfig, WorldLabsError,
    WorldPoll, WorldRequest, WorldResult,
};
#[cfg(not(target_arch = "wasm32"))]
mod forge;
#[cfg(not(target_arch = "wasm32"))]
pub use forge::{
    FORGE_DEFAULT_ORIGIN, FORGE_IMAGE_MAXIMUM_DESCRIPTION_CHARACTERS,
    FORGE_IMAGE_MAXIMUM_NEGATIVE_CHARACTERS, FORGE_IMAGE_MAXIMUM_SIDE_PX,
    FORGE_IMAGE_MAXIMUM_STEPS, FORGE_IMAGE_NEGATIVE_GUIDANCE, FORGE_IMAGE_SIDE_STEP_PX,
    FORGE_SEGMENTATION_MAXIMUM_INSTANCES, FORGE_STT_MODEL, FORGE_TTS_MAXIMUM_CHARACTERS,
    FORGE_TTS_MODEL, FORGE_TTS_SAMPLE_RATE_HZ, FORGE_TTS_SPEAKERS, ForgeCause, ForgeClient,
    ForgeConfig, ForgeEngine, ForgeError, ForgeJobKind, ForgeMatches, ForgeMedia, ForgePriority,
    ForgeReference, ForgeRender, forge_speaker,
};
#[cfg(not(target_arch = "wasm32"))]
mod plate_judge;
#[cfg(not(target_arch = "wasm32"))]
pub use plate_judge::PhotoJudgeKind;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod image_transport_tests;
