//! The speech surface the routes and the persona routes share: transcribe a recording, voice a
//! line and keep the clip, and cue a clip on the scene.
//!
//! Audit lines (`SPEECH ...`) hold counts, names of clips, closed keys and times only, never a
//! recording, a transcript, the text of a line, a voice id or a key:
//!
//! - `SPEECH port backend=<elevenlabs|forge|unknown> configured=<bool>` when the service is built
//! - `SPEECH synthesized clip=<name> bytes=<n> duration_ms=<n> profile=<label> character=<id>`
//!   `voice_id=<tag>`
//! - `SPEECH transcribed audio_ms=<n> duration_ms=<n> words=<n> terms=<n>`
//! - `SPEECH failed verb=<speak|transcribe> error=<key> duration_ms=<n>` for a supplier call
//!   that did not give an answer
//! - `SPEECH refused verb=<verb> error=<key>` for every refused request (routes)
//! - `SPEECH key_terms_unavailable error=<key>` when the shown scene could not give names
//! - `SPEECH voice_cast character=<id> voice_name=<"name"> reused=<bool> changed=<bool>
//!   duration_ms=<n>` when a character's voice was cast (by `speech cast`, or before the first
//!   line of a character with a persona and no voice of their own)
//! - `SPEECH voice_cast_retried character=<id> error=<cause>` when the judge is asked again
//! - `SPEECH voice_cast_failed character=<id> error=<key> duration_ms=<n>` when a first line's
//!   cast failed and the line is spoken in the default voice
//!
//! Only text the host itself produced or the operator typed is voiced; a transcript is a draft
//! for the player to edit and is never an action.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use df_playground::controls::ControlsChange;

use super::clips::clips;
use super::provider::{PortStatus, SpeechPort, VoiceListing, port_from_environment};
use super::request::{
    MissingSetting, SpeechError, SpeechFeature, SpeechStatus, TtsState, current_limits,
};
use super::voices::{VoiceBook, voices_path};
use crate::blocking::run_blocking;
use crate::state::AppState;
use crate::text::TextRuntime;

mod casting;
mod profile;
mod stt;
mod tts;
mod voice_picker;

pub use self::profile::{
    TtsSpeaker, TtsUtterance, VoiceAge, VoiceGender, VoiceProfile, voice_gender_from_presentation,
};
pub(crate) use self::tts::sound_change;
#[cfg(test)]
pub(super) use self::voice_picker::{
    CHILD_FEMALE_VOICE_VARIABLE, CHILD_MALE_VOICE_VARIABLE, ChildVoiceOverrides, VoicePickContext,
    pick_distinct_npc_voice,
};

#[derive(Clone)]
struct CachedVoiceListing {
    fetched_at: Instant,
    ttl: Duration,
    listing: VoiceListing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct VerifiedNpcVoice {
    voice_id: String,
    gender: VoiceGender,
    age: VoiceAge,
}

/// Which speech call an audit line is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpeechVerb {
    Transcribe,
    Speak,
}

impl SpeechVerb {
    fn key(self) -> &'static str {
        match self {
            Self::Transcribe => "transcribe",
            Self::Speak => "speak",
        }
    }
}

/// The host, the supplier its speech is asked of, and the text surface a character's voice is
/// cast through.
#[derive(Clone)]
pub struct Speech {
    app: Arc<AppState>,
    port: Arc<dyn SpeechPort>,
    /// The text surface the casting judge is asked through; without it nothing is cast and a
    /// character without a voice speaks in the default.
    text: Option<Arc<TextRuntime>>,
    /// Held around each cast, so a character is never cast twice (two first lines at once) and
    /// each cast sees the voices the casts before it gave.
    casting: Arc<tokio::sync::Mutex<()>>,
    /// Monotonic stop generation; bumped by [`Speech::stop_tts`] to cancel in-flight synthesis.
    tts_stop: tokio::sync::watch::Sender<u64>,
    /// Cached supplier voice catalog, shared across clones and bounded by TTL.
    voice_catalog: Arc<Mutex<Option<CachedVoiceListing>>>,
    /// Persisted NPC voices already verified for `(voice_id, gender, age)` in this process.
    verified_npc_voices: Arc<Mutex<HashMap<String, VerifiedNpcVoice>>>,
}

impl Speech {
    pub fn new(app: Arc<AppState>, port: Arc<dyn SpeechPort>) -> Self {
        let (tts_stop, _) = tokio::sync::watch::channel(0_u64);
        Self {
            app,
            port,
            text: None,
            casting: Arc::new(tokio::sync::Mutex::new(())),
            tts_stop,
            voice_catalog: Arc::new(Mutex::new(None)),
            verified_npc_voices: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// This service casting characters' voices through `text` (the host's one text surface).
    #[must_use]
    pub fn with_text(mut self, text: Arc<TextRuntime>) -> Self {
        self.text = Some(text);
        self
    }

    /// Whether the playground has `feature` turned on (`playground set tts=..` or `stt=..`).
    pub fn is_on(&self, feature: SpeechFeature) -> bool {
        let controls = self.app.playground().snapshot().controls;
        match feature {
            SpeechFeature::Tts => controls.tts_on,
            SpeechFeature::Stt => controls.stt_on,
        }
    }

    /// Whether the single TTS engine is currently started.
    pub fn tts_running(&self) -> bool {
        self.is_on(SpeechFeature::Tts)
    }

    /// Current live state of the single TTS engine.
    pub fn tts_state(&self) -> TtsState {
        let port = self.port.status();
        TtsState {
            running: self.tts_running(),
            configured: port.configured,
            missing: port.missing,
            tts_model: port.tts_model.to_owned(),
            generation: *self.tts_stop.borrow(),
        }
    }

    /// Today's persistent TTS and music spend summary (including daily TTS cap and remaining).
    pub fn spend(&self) -> crate::audio_cost::AudioSpendReport {
        self.app.audio_cost().today_report()
    }

    /// Starts the single TTS engine so narration and character lines are voiced via the configured
    /// supplier (ElevenLabs by default).
    pub fn start_tts(&self) -> TtsState {
        let _ = self
            .app
            .playground()
            .change_all(vec![ControlsChange::Tts(true)], &[], 0, |_| {});
        let state = self.tts_state();
        self.app.record_line(format!(
            "SPEECH tts_state running=true configured={} generation={}",
            state.configured, state.generation
        ));
        state
    }

    /// Stops the single TTS engine immediately, refusing new synthesis and cancelling any
    /// in-flight provider synthesis call before it can store or cue a clip.
    pub fn stop_tts(&self) -> TtsState {
        let _ = self
            .app
            .playground()
            .change_all(vec![ControlsChange::Tts(false)], &[], 0, |_| {});
        self.tts_stop
            .send_modify(|generation| *generation = generation.wrapping_add(1));
        let state = self.tts_state();
        self.app.record_line(format!(
            "SPEECH tts_state running=false configured={} generation={}",
            state.configured, state.generation
        ));
        state
    }

    /// Refuses a call of a feature that is turned off.
    fn require_on(&self, feature: SpeechFeature) -> Result<(), SpeechError> {
        if self.is_on(feature) {
            Ok(())
        } else {
            Err(SpeechError::Disabled { feature })
        }
    }

    /// The speech service over the supplier this process's environment asks for
    /// (`DF_SPEECH_BACKEND`).
    pub fn from_environment(app: Arc<AppState>) -> Self {
        let (port, backend) = port_from_environment();
        app.record_line(format!(
            "SPEECH port backend={backend} configured={}",
            port.status().configured
        ));
        Self::new(app, port)
    }

    pub(crate) fn app(&self) -> &AppState {
        &self.app
    }

    /// Whether the supplier is set up, without reading the voices or the clips.
    pub fn port_status(&self) -> PortStatus {
        self.port.status()
    }

    fn check_configured(&self) -> Result<(), SpeechError> {
        let status = self.port.status();
        if status.configured {
            Ok(())
        } else {
            Err(SpeechError::NotConfigured {
                missing: status.missing.unwrap_or(MissingSetting::SpeechKey),
            })
        }
    }

    async fn voice_book(&self) -> Result<VoiceBook, SpeechError> {
        let path = voices_path(&self.app);
        run_blocking(move || VoiceBook::read(&path), SpeechError::Stopped).await
    }

    /// How the service is set up and how it stands.
    pub async fn status(&self) -> Result<SpeechStatus, SpeechError> {
        let port = self.port.status();
        let book = self.voice_book().await?;
        let kept = clips(&self.app).await?;
        Ok(SpeechStatus {
            configured: port.configured,
            missing: port.missing,
            tts_model: port.tts_model.to_owned(),
            stt_model: port.stt_model.to_owned(),
            default_voice: book.default_voice().map(str::to_owned),
            voices: book.rows(),
            clips_kept: u64::try_from(kept.len()).unwrap_or(u64::MAX),
            limits: current_limits(),
        })
    }

    /// Whether a speech supplier is set up to write speech down.
    pub fn stt_available(&self) -> bool {
        self.port.status().configured
    }

    fn record_failure(&self, verb: SpeechVerb, error: &SpeechError, duration_ms: u64) {
        self.app.record_line(format!(
            "SPEECH failed verb={} error={} duration_ms={duration_ms}",
            verb.key(),
            error.key()
        ));
    }
}
