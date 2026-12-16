//! Bounded native ElevenLabs Scribe v2 and Flash v2.5 profiles, and the account's voice list.
//! Wire sources observed 2026-10-11:
//! <https://elevenlabs.io/docs/api-reference/speech-to-text/convert>
//! <https://elevenlabs.io/docs/api-reference/text-to-speech/stream>
//! <https://elevenlabs.io/docs/api-reference/voices/search> (`GET /v1/voices`, observed 2026-11-08)
//! Encoded audio and transcripts remain candidates; neither settles supplier spend.

mod config;
mod delivery;
mod digest;
mod error_classify;
mod provider;
mod types;
mod wire;

#[cfg(test)]
mod tests;

pub use config::{
    ELEVEN_STT_LANGUAGE, ELEVEN_STT_MODEL, ELEVEN_TTS_LANGUAGE, ELEVEN_TTS_MODEL,
    ELEVEN_V3_TTS_MODEL,
};
pub use delivery::{VoiceDelivery, VoiceExpression, has_v3_audio_tags, strip_v3_audio_tags};
pub use provider::NativeSpeechProvider;
pub use types::{
    ElevenSpeechBasis, ElevenSpeechRequest, ElevenSttBasis, ElevenSttRequest, EncodedSpeechAudio,
    NativeSpeechObservation, PreparedSpeechResponse, PreparedSttResponse, SpeechAdapterCause,
    SpeechAdapterError, SpeechInputFormat, SpeechOutputFormat, SpeechResponseMetadata,
    SpeechTranscriptProfile, SupplierVoice, TranscriptWord, TranscriptWordKind,
    ValidatedTranscript,
};
