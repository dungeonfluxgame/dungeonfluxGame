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
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use df_content::persona::{BriefScope, PublicPersona};
use df_playground::controls::ControlsChange;
use df_playground::limits::{MAXIMUM_CAPTURE_MS, MAXIMUM_QUESTION_CHARACTERS, MINIMUM_CAPTURE_MS};
use df_playground::scene::{SceneChange, Target};
use df_providers::{
    ELEVEN_V3_TTS_MODEL, SupplierVoice, VoiceDelivery, VoiceExpression, has_v3_audio_tags,
};
use df_types::saturating_millis;

use super::cast::{ask_cast, cast_facts};
use super::clips::{Clip, clips, store_clip};
use super::limits::{MAXIMUM_KEY_TERM_CHARACTERS, MAXIMUM_KEY_TERM_WORDS, MAXIMUM_KEY_TERMS};
use super::provider::{
    PortStatus, SpeechPort, SynthesisCall, TranscriptionCall, VoiceListing, port_from_environment,
};
use super::request::{
    CastAnswerCause, CastRequest, ClipPlayed, MissingSetting, QueryCause, SpeakRequest,
    SpeechError, SpeechFeature, SpeechProviderCause, SpeechStatus, Transcript, TtsState, VoiceCast,
    VoiceCastError, Voiced, current_limits,
};
use super::voices::{
    ResolvedVoice, VoiceBook, VoiceSource, change_voice, check_character, check_voice, claim_voice,
    replace_voice_if, voices_path,
};
use crate::audio_cost::tts_rate_for_model;
use crate::blocking::run_blocking;
use crate::command::DEFAULT_VOLUME;
use crate::persona::generate::load_persona;
use crate::persona::judge_route::judge_route;
use crate::persona::{PersonaError, summaries_of};
use crate::playground::apply_scene_changes;
use crate::shown_scene::shown_cast;
use crate::state::AppState;
use crate::text::TextRuntime;

/// How long a non-empty supplier voice catalog is cached before re-querying `GET /v1/voices`.
const VOICE_CATALOG_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
/// Brief cache window when a supplier reports it keeps no voice list (`VoiceListing::Unlisted`).
const UNLISTED_VOICE_CATALOG_CACHE_TTL: Duration = Duration::from_secs(60);
/// Upper bound on verified NPC voice entries retained per [`Speech`] instance.
const MAXIMUM_VERIFIED_NPC_VOICES: usize = 4_096;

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

struct FallbackSceneTerms {
    terms: Vec<String>,
    has_atlas_place: bool,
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

/// Closed voice gender preference for casting an NPC or player hero voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceGender {
    Female,
    Male,
    #[default]
    Neutral,
}

impl VoiceGender {
    /// Every closed voice gender key.
    pub const ALL: [Self; 3] = [Self::Female, Self::Male, Self::Neutral];

    /// Closed snake_case key matching serde serialization and audit log output.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Female => "female",
            Self::Male => "male",
            Self::Neutral => "neutral",
        }
    }

    /// Parses a closed voice gender key (`"female"`, `"male"`, `"neutral"`).
    pub fn from_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "female" => Some(Self::Female),
            "male" => Some(Self::Male),
            "neutral" => Some(Self::Neutral),
            _ => None,
        }
    }
}

/// Closed voice age band for casting an NPC or player hero voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceAge {
    Child,
    #[default]
    Adult,
    Elder,
}

impl VoiceAge {
    /// Every closed voice age key.
    pub const ALL: [Self; 3] = [Self::Child, Self::Adult, Self::Elder];

    /// Closed snake_case key matching serde serialization and audit log output.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Child => "child",
            Self::Adult => "adult",
            Self::Elder => "elder",
        }
    }

    /// Parses a closed voice age key (`"child"`, `"adult"`, `"elder"`).
    pub fn from_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "child" => Some(Self::Child),
            "adult" => Some(Self::Adult),
            "elder" => Some(Self::Elder),
            _ => None,
        }
    }
}

/// Voice casting and expressive delivery profile for a spoken character line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct VoiceProfile {
    #[serde(default)]
    pub gender: VoiceGender,
    #[serde(default)]
    pub age: VoiceAge,
    #[serde(default)]
    pub delivery: VoiceDelivery,
    #[serde(default)]
    pub intensity: Option<u8>,
}

impl VoiceProfile {
    /// Builds a profile with `gender`, `age`, and [`VoiceDelivery::Neutral`].
    #[must_use]
    pub const fn new(gender: VoiceGender, age: VoiceAge) -> Self {
        Self {
            gender,
            age,
            delivery: VoiceDelivery::Neutral,
            intensity: None,
        }
    }

    /// Sets the expressive vocal delivery mode for this line.
    #[must_use]
    pub const fn with_delivery(mut self, delivery: VoiceDelivery) -> Self {
        self.delivery = delivery;
        self
    }

    /// Sets an optional emotional intensity (`0..=100`) for `eleven_v3` vocal performance.
    #[must_use]
    pub const fn with_intensity(mut self, intensity: u8) -> Self {
        let clamped = if intensity > 100 { 100 } else { intensity };
        self.intensity = Some(clamped);
        self
    }

    /// Returns the [`VoiceExpression`] carried by this profile.
    #[must_use]
    pub const fn expression(self) -> VoiceExpression {
        VoiceExpression {
            delivery: self.delivery,
            intensity: self.intensity,
        }
    }
}

/// Maps Look Studio's closed `presentation` control option (`"woman"`, `"man"`, `"androgynous"`)
/// to a [`VoiceGender`]. Free-text backstory is never keyword-matched (owner decision 2026-11-07).
pub fn voice_gender_from_presentation(
    presentation: Option<&str>,
    _backstory: Option<&str>,
) -> VoiceGender {
    let Some(raw) = presentation else {
        return VoiceGender::Neutral;
    };
    match raw.trim().to_ascii_lowercase().as_str() {
        "woman" | "female" => VoiceGender::Female,
        "man" | "male" => VoiceGender::Male,
        "androgynous" | "neutral" => VoiceGender::Neutral,
        _ => VoiceGender::Neutral,
    }
}

/// Optional environment override for a male child voice id when [`VoiceAge::Child`] is requested.
pub(super) const CHILD_MALE_VOICE_VARIABLE: &str = "DF_ELEVENLABS_CHILD_MALE_VOICE";
/// Optional environment override for a female child voice id when [`VoiceAge::Child`] is requested.
pub(super) const CHILD_FEMALE_VOICE_VARIABLE: &str = "DF_ELEVENLABS_CHILD_FEMALE_VOICE";

/// Curated ElevenLabs Voice Library male child voice ids, preferred when present in the
/// account's listed voices so fresh accounts never fail with 404.
const CURATED_CHILD_MALE_VOICE_IDS: &[&str] = &[
    "Xb3zeLrTi6F4ziIcXdwk", // Austin - Timid and Casual (young boy)
    "loY1uopAz31XyhAEhNSa", // Valf (very young playful boy)
    "XjGYkUkzth8BPs29fmcV", // Teddy Twinkle (little boy)
];

/// Curated ElevenLabs Voice Library female child voice ids, preferred when present in the
/// account's listed voices so fresh accounts never fail with 404.
const CURATED_CHILD_FEMALE_VOICE_IDS: &[&str] = &[
    "nDJIICjR9zfJExIFeSCN", // Emmaline - young British girl
    "MkTSSXNgnBULS6ek4pon", // Tilly (young high-pitched kid)
    "h5EerLZbdVHFXe9rEGjM", // Georgia K (young British child)
];

/// Curated ElevenLabs Voice Library neutral/youthful child voice ids, preferred when present in
/// the account's listed voices.
const CURATED_CHILD_NEUTRAL_VOICE_IDS: &[&str] = &[
    "emSmWzY0c0xtx5IFMCVv", // Sarah - Fun, Open-minded and Youthful
];

/// Built-in ElevenLabs stock female voice ids used when `GET /v1/voices` is unavailable or
/// returns unlabeled voices, so a female character is never assigned a male voice such as Brian.
const STOCK_FEMALE_VOICE_IDS: &[&str] = &[
    "EXAVITQu4vr4xnSDxMaL", // Sarah
    "Xb7hH8MSUJpSbSDYk0k2", // Alice
    "pFZP5JQG7iQjIQuC4Bku", // Lily
    "XrExE9yKIg1WjnnlVkGX", // Matilda
    "cgSgspJ2msm6clMCkdW9", // Jessica
    "FGY2WhTYpPnrIDTdsKH5", // Laura
    "hpp4J3VqNfWAUOO0d1Us", // Bella
    "21m00Tcm4TlvDq8ikWAM", // Rachel
    "AZnzlk1XvdvUeBnXmlld", // Domi
    "MF3mGyEYCl7XYWbV9V6O", // Elli
    "ThT5KcBeYPX3keUQqHPh", // Dorothy
    "jsCqWAovK2LkecY7zXl4", // Freya
];

/// Built-in ElevenLabs stock male voice ids used when `GET /v1/voices` is unavailable or returns
/// unlabeled voices, and to detect gender mismatches on persisted voices (e.g. Brian).
const STOCK_MALE_VOICE_IDS: &[&str] = &[
    "JBFqnCBsd6RMkjVDRZzb", // George
    "CwhRBWXzGAHq8TQ4Fs17", // Roger
    "N2lVS1w4EtoT3dr4eOWO", // Callum
    "TX3LPaxmHKxFdv7VOQHJ", // Liam
    "bIHbv24MWmeRgasZH58o", // Will
    "IKne3meq5aSn9XLyUdCD", // Charlie
    "SOYHLrjzK2X1ezoPC6cr", // Harry
    "iP95p4xoKVk53GoZ742B", // Chris
    "pqHfZKP75CvOlQylNhV4", // Bill
    "onwK4e9ZLuTAKqWW03F9", // Daniel
    "nPczCjzI2devNBz1zQrb", // Brian
    "cjVigY5qzO86Huf0OWal", // Eric
];

/// Built-in ElevenLabs stock neutral/non-binary voice ids.
const STOCK_NEUTRAL_VOICE_IDS: &[&str] = &[
    "SAz9YHcvj6GT2YYXdXww", // River
];

/// Premade ElevenLabs youthful male voice ids (always available on every account; used as a safe
/// fallback for [`VoiceAge::Child`] when no child voice is listed).
const STOCK_YOUNG_MALE_VOICE_IDS: &[&str] = &[
    "TX3LPaxmHKxFdv7VOQHJ", // Liam
    "bIHbv24MWmeRgasZH58o", // Will
    "SOYHLrjzK2X1ezoPC6cr", // Harry
];

/// Premade ElevenLabs youthful female voice ids (always available on every account; used as a
/// safe fallback for [`VoiceAge::Child`] when no child voice is listed).
const STOCK_YOUNG_FEMALE_VOICE_IDS: &[&str] = &[
    "EXAVITQu4vr4xnSDxMaL", // Sarah
    "cgSgspJ2msm6clMCkdW9", // Jessica
    "FGY2WhTYpPnrIDTdsKH5", // Laura
    "hpp4J3VqNfWAUOO0d1Us", // Bella
    "21m00Tcm4TlvDq8ikWAM", // Rachel
    "MF3mGyEYCl7XYWbV9V6O", // Elli
    "ThT5KcBeYPX3keUQqHPh", // Dorothy
    "jsCqWAovK2LkecY7zXl4", // Freya
];

/// Premade ElevenLabs older/mature male voice ids (fallback for [`VoiceAge::Elder`] when the
/// voice list is unavailable or unlabeled).
const STOCK_MATURE_MALE_VOICE_IDS: &[&str] = &[
    "pqHfZKP75CvOlQylNhV4", // Bill
    "JBFqnCBsd6RMkjVDRZzb", // George
    "CwhRBWXzGAHq8TQ4Fs17", // Roger
    "onwK4e9ZLuTAKqWW03F9", // Daniel
    "nPczCjzI2devNBz1zQrb", // Brian
];

/// Premade ElevenLabs mature female voice ids (fallback for [`VoiceAge::Elder`] when the voice
/// list is unavailable or unlabeled).
const STOCK_MATURE_FEMALE_VOICE_IDS: &[&str] = &[
    "Xb7hH8MSUJpSbSDYk0k2", // Alice
    "pFZP5JQG7iQjIQuC4Bku", // Lily
    "XrExE9yKIg1WjnnlVkGX", // Matilda
];

/// Who speaks a [`TtsUtterance`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TtsSpeaker {
    /// The dungeon master / narrator voice (`"narrator"` in `voices.json`, or default).
    Narrator,
    /// A character's voice (using `voices.json` or auto-casting from their persona).
    Character(String),
    /// An explicit supplier voice identifier.
    Voice(String),
    /// The configured default voice in `voices.json`.
    Default,
}

/// A strongly-typed text-to-speech utterance for [`Speech::speak_utterance`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TtsUtterance {
    pub text: String,
    pub speaker: TtsSpeaker,
    pub target: Target,
    pub delivery: VoiceDelivery,
}

impl TtsUtterance {
    /// Narration spoken by the dungeon master on the shared TV screen.
    pub fn narrator(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            speaker: TtsSpeaker::Narrator,
            target: Target::Tv,
            delivery: VoiceDelivery::Neutral,
        }
    }

    /// Dialogue spoken in `character`'s voice on the shared TV screen.
    pub fn character(character: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            speaker: TtsSpeaker::Character(character.into()),
            target: Target::Tv,
            delivery: VoiceDelivery::Neutral,
        }
    }

    /// Text spoken in an explicit supplier voice id on the shared TV screen.
    pub fn voice(voice: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            speaker: TtsSpeaker::Voice(voice.into()),
            target: Target::Tv,
            delivery: VoiceDelivery::Neutral,
        }
    }

    /// Text spoken in the host's default voice on the shared TV screen.
    pub fn default_voice(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            speaker: TtsSpeaker::Default,
            target: Target::Tv,
            delivery: VoiceDelivery::Neutral,
        }
    }

    /// Restricts playback to a specific screen target (defaults to `Target::Tv`).
    #[must_use]
    pub fn with_target(mut self, target: Target) -> Self {
        self.target = target;
        self
    }

    /// Sets the expressive vocal delivery mode (defaults to [`VoiceDelivery::Neutral`]).
    #[must_use]
    pub const fn with_delivery(mut self, delivery: VoiceDelivery) -> Self {
        self.delivery = delivery;
        self
    }
}

/// Whether a cast may replace the voice a character has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Replace {
    /// `speech cast`: the character's voice is the judge's choice, whatever it was.
    Yes,
    /// A first line's cast: a voice the character was given meanwhile is kept.
    No,
}

/// A line that was voiced and kept as a clip.
pub(super) struct Synthesized {
    pub(super) clip: Clip,
    pub(super) voice_profile: String,
    pub(super) synthesis_ms: u64,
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

    /// The names the shown scene gives to bias recognition: persona display names from the shown
    /// layout merged with in-memory seated hero names, active room NPCs, and current place name.
    /// When the SAM3 layout is not ready yet (`no_layout`), falls back to those in-memory names
    /// directly. Recognition is biased toward them; nothing is matched against them.
    async fn scene_terms(&self) -> Vec<String> {
        let fallback = self.collect_fallback_scene_terms().await;
        let cast = match shown_cast(&self.app).await {
            Ok(cast) => cast,
            Err(error) => {
                let terms = dedup_valid_key_terms(fallback.terms);
                if !terms.is_empty() {
                    self.app.record_line(format!(
                        "SPEECH key_terms_fallback cause={} terms={}",
                        error.key(),
                        terms.len()
                    ));
                    return terms;
                }
                self.app.record_line(format!(
                    "SPEECH key_terms_unavailable error={}",
                    error.key()
                ));
                return Vec::new();
            }
        };
        let names = cast.layout.names().into_iter().map(str::to_owned).collect();
        let mut terms: Vec<String> = summaries_of(&self.app, names)
            .await
            .into_iter()
            .map(|summary| summary.display_name)
            .collect();
        terms.extend(fallback.terms);
        if !(fallback.has_atlas_place && is_internal_fixture_name(&cast.fixture.name)) {
            terms.push(cast.fixture.name);
        }
        dedup_valid_key_terms(terms)
    }

    /// Collects seated hero names, active room NPCs, and the current place name from in-memory
    /// session state (`Book`, `WorldAtlas`, `live-state`, and scene story progress).
    async fn collect_fallback_scene_terms(&self) -> FallbackSceneTerms {
        let mut terms = Vec::new();
        let mut has_atlas_place = false;
        if let Ok(mut open) = self.app.seats().open().await {
            let books = open.books();
            let mut records = books.records().to_vec();
            records.sort_by_key(|record| record.seat);
            for record in &records {
                let hero_name = record
                    .hero
                    .and_then(|hero_id| books.hero(hero_id))
                    .map(|hero| hero.name.as_str())
                    .unwrap_or(record.name.as_str());
                let trimmed = hero_name.trim();
                if !trimmed.is_empty() {
                    terms.push(trimmed.to_owned());
                }
            }
        }
        if let Some(atlas) = self.app.narrative().atlas_snapshot()
            && let Some(node) = atlas.current_node()
        {
            for npc in &node.npcs {
                let trimmed = npc.name.trim();
                if !trimmed.is_empty() {
                    terms.push(trimmed.to_owned());
                }
            }
            if let Some(room) = &node.room_state {
                for occupant in &room.occupants {
                    let trimmed = occupant.name.trim();
                    if !trimmed.is_empty() {
                        terms.push(trimmed.to_owned());
                    }
                }
            }
            let place = node.name.trim();
            if !place.is_empty() {
                has_atlas_place = true;
                terms.push(place.to_owned());
            }
        }
        let app_for_checkpoint = Arc::clone(&self.app);
        if let Ok(Some(checkpoint)) = tokio::task::spawn_blocking(move || {
            crate::seat::live_state::load_checkpoint(&app_for_checkpoint)
        })
        .await
        {
            for npc in &checkpoint.scene_npcs {
                let trimmed = npc.name.trim();
                if !trimmed.is_empty() {
                    terms.push(trimmed.to_owned());
                }
            }
            let place = checkpoint.current_location.trim();
            if !place.is_empty() {
                if !is_internal_fixture_name(place) {
                    has_atlas_place = true;
                }
                terms.push(place.to_owned());
            }
        }
        if let df_playground::overlay::Edit::Set(mark) =
            self.app.playground().snapshot().scene.story
            && let Some(place) = mark.progress.and_then(|progress| progress.title)
        {
            let trimmed = place.trim();
            if !trimmed.is_empty() {
                terms.push(trimmed.to_owned());
            }
        }
        FallbackSceneTerms {
            terms,
            has_atlas_place,
        }
    }

    /// Whether a speech supplier is set up to write speech down.
    pub fn stt_available(&self) -> bool {
        self.port.status().configured
    }

    /// Transcribes `pcm` (16 kHz mono signed 16-bit little-endian), biased toward `terms`, or
    /// toward the shown scene's names when none are given. The recording and the transcript live
    /// only in this call. Refused `disabled` while the playground's STT switch is off: it is the
    /// one gate of every paid transcription (a seat's own voice switch is checked in front of it).
    pub async fn transcribe(
        &self,
        pcm: Vec<u8>,
        terms: Vec<String>,
    ) -> Result<Transcript, SpeechError> {
        self.require_on(SpeechFeature::Stt)?;
        let audio_ms = check_audio(&pcm)?;
        if let Some(cause) = terms.iter().find_map(|term| key_term_problem(term)) {
            return Err(SpeechError::InvalidTerms { cause });
        }
        if terms.len() > MAXIMUM_KEY_TERMS {
            return Err(SpeechError::InvalidTerms {
                cause: QueryCause::TooManyTerms,
            });
        }
        self.check_configured()?;
        let stt_supplier = df_commerce::margin::stt_supplier_micro_usd(
            audio_ms,
            df_commerce::margin::DEFAULT_STT_MICRO_USD_PER_SECOND,
        );
        let pool_reservation = match self.app.spend().reserve_pool(stt_supplier) {
            Ok(reservation) => reservation,
            Err(refusal) => {
                let (balance_micro_usd, required_micro_usd) = match refusal {
                    crate::spend::SpendRefusal::InsufficientPool {
                        balance_micro_usd,
                        required_micro_usd,
                    } => (balance_micro_usd, required_micro_usd),
                    crate::spend::SpendRefusal::InvalidMargin(_) => (0, stt_supplier),
                };
                self.app.record_line_and_echo(format!(
                    "SPEND refused kind=stt audio_ms={audio_ms} reason={refusal:?}"
                ));
                return Err(SpeechError::BudgetExceeded {
                    spent_micro_dollars: 0,
                    budget_micro_dollars: balance_micro_usd,
                    requested_micro_dollars: required_micro_usd,
                });
            }
        };
        let key_terms = if terms.is_empty() {
            self.scene_terms().await
        } else {
            terms
        };
        let terms_used = key_terms.len();
        let started = Instant::now();
        let heard = self
            .port
            .transcribe(TranscriptionCall { pcm, key_terms })
            .await;
        let duration_ms = saturating_millis(started.elapsed());
        match heard {
            Ok(heard) => {
                let port_status = self.port.status();
                let (entry, balance) = pool_reservation.commit(crate::spend::SpendCharge {
                    kind: df_commerce::margin::ModelKind::Stt,
                    provider: "speech".to_owned(),
                    model: port_status.stt_model.to_owned(),
                    supplier_micro_usd: stt_supplier,
                    seat: None,
                });
                self.app
                    .record_line_and_echo(crate::spend::format_spend_audit_line(&entry, balance));
                self.app.record_line(format!(
                    "SPEECH transcribed audio_ms={audio_ms} duration_ms={duration_ms} words={} \
                     terms={terms_used}",
                    heard.words
                ));
                Ok(Transcript {
                    text: heard.text,
                    language: heard.language,
                    audio_ms,
                    duration_ms,
                })
            }
            Err(error) => {
                if matches!(
                    error,
                    SpeechError::Provider {
                        cause: SpeechProviderCause::Deadline | SpeechProviderCause::Unusable,
                    }
                ) {
                    let port_status = self.port.status();
                    let (entry, balance) = pool_reservation.commit(crate::spend::SpendCharge {
                        kind: df_commerce::margin::ModelKind::Stt,
                        provider: "speech".to_owned(),
                        model: port_status.stt_model.to_owned(),
                        supplier_micro_usd: stt_supplier,
                        seat: None,
                    });
                    self.app
                        .record_line_and_echo(crate::spend::format_spend_audit_line(
                            &entry, balance,
                        ));
                } else {
                    pool_reservation.release();
                }
                self.record_failure(SpeechVerb::Transcribe, &error, duration_ms);
                Err(error)
            }
        }
    }

    fn record_failure(&self, verb: SpeechVerb, error: &SpeechError, duration_ms: u64) {
        self.app.record_line(format!(
            "SPEECH failed verb={} error={} duration_ms={duration_ms}",
            verb.key(),
            error.key()
        ));
    }

    /// Voices `text` in the voice of `character` (or `voice` when named) with `delivery`, keeps
    /// the clip in the media library and answers its name. It plays nothing.
    pub(super) async fn synthesize_with_delivery(
        &self,
        text: &str,
        character: Option<&str>,
        voice: Option<&str>,
        delivery: VoiceDelivery,
    ) -> Result<Synthesized, SpeechError> {
        self.synthesize_with_expression(
            text,
            character,
            voice,
            VoiceExpression::from_delivery(delivery),
        )
        .await
    }

    /// Voices `text` in the voice of `character` (or `voice` when named) with `expression`, keeps
    /// the clip in the media library and answers its name. It plays nothing.
    pub(super) async fn synthesize_with_expression(
        &self,
        text: &str,
        character: Option<&str>,
        voice: Option<&str>,
        expression: VoiceExpression,
    ) -> Result<Synthesized, SpeechError> {
        // The one place the voice supplier is called, so the switch is checked here: nothing that
        // costs money is sent while text to speech is off, whoever asks.
        self.require_on(SpeechFeature::Tts)?;
        let mut stop_rx = self.tts_stop.subscribe();
        let start_generation = *stop_rx.borrow_and_update();
        check_text(text)?;
        if let Some(character) = character {
            check_character(character)?;
        }
        self.check_configured()?;
        let book = self.voice_book().await?;
        let resolved = match (character, voice) {
            (Some(character), None) if book.voice_of(character).is_none() => {
                match self.cast_first_voice(character).await {
                    Some(id) => ResolvedVoice {
                        id,
                        source: VoiceSource::Character,
                    },
                    None => book.resolve(Some(character), None)?,
                }
            }
            _ => book.resolve(character, voice)?,
        };
        if !self.tts_running() || *self.tts_stop.borrow() != start_generation {
            self.app
                .record_line("SPEECH cancelled verb=speak reason=tts_stopped".to_owned());
            return Err(SpeechError::Disabled {
                feature: SpeechFeature::Tts,
            });
        }
        let characters = u64::try_from(text.chars().count()).unwrap_or(u64::MAX);
        let requested_model = self.port.expression_tts_model(expression, text);
        let base_tts_rate = self
            .app
            .audio_cost()
            .today_report()
            .tts_micro_dollars_per_char;
        let tts_rate = tts_rate_for_model(requested_model, base_tts_rate);
        let tts_supplier = df_commerce::margin::tts_supplier_micro_usd(characters, tts_rate);
        let pool_reservation = match self.app.spend().reserve_pool(tts_supplier) {
            Ok(reservation) => reservation,
            Err(refusal) => {
                let (balance_micro_usd, required_micro_usd) = match refusal {
                    crate::spend::SpendRefusal::InsufficientPool {
                        balance_micro_usd,
                        required_micro_usd,
                    } => (balance_micro_usd, required_micro_usd),
                    crate::spend::SpendRefusal::InvalidMargin(_) => (0, tts_supplier),
                };
                self.app.record_line_and_echo(format!(
                    "SPEND refused kind=tts chars={characters} reason={refusal:?}"
                ));
                return Err(SpeechError::BudgetExceeded {
                    spent_micro_dollars: 0,
                    budget_micro_dollars: balance_micro_usd,
                    requested_micro_dollars: required_micro_usd,
                });
            }
        };
        let reservation = match self
            .app
            .audio_cost()
            .reserve_tts_for_model(requested_model, characters)
        {
            Ok(reservation) => reservation,
            Err(exceeded) => {
                self.app.record_line_and_echo(format!(
                    "SPEECH budget_capped chars={characters} requested_micro_dollars={} \
                     today_tts_micro_dollars={} budget_micro_dollars={}",
                    exceeded.requested_micro_dollars,
                    exceeded.spent_micro_dollars,
                    exceeded.budget_micro_dollars
                ));
                return Err(SpeechError::BudgetExceeded {
                    spent_micro_dollars: exceeded.spent_micro_dollars,
                    budget_micro_dollars: exceeded.budget_micro_dollars,
                    requested_micro_dollars: exceeded.requested_micro_dollars,
                });
            }
        };
        if !self.tts_running() || *self.tts_stop.borrow() != start_generation {
            pool_reservation.release();
            self.app
                .record_line("SPEECH cancelled verb=speak reason=tts_stopped".to_owned());
            return Err(SpeechError::Disabled {
                feature: SpeechFeature::Tts,
            });
        }
        let voice_tag = redact_voice_id(&resolved.id);
        let speaker_label = character.unwrap_or(resolved.source.key());
        let started = Instant::now();
        let made = tokio::select! {
            biased;
            _ = stop_rx.changed() => {
                // Synthesis was already dispatched to the provider; commit supplier spend so a
                // mid-flight stop never un-bills characters already sent to TTS.
                let recorded = reservation.commit();
                let (spend_entry, pool_balance) =
                    pool_reservation.commit(crate::spend::SpendCharge {
                        kind: df_commerce::margin::ModelKind::Tts,
                        provider: "speech".to_owned(),
                        model: requested_model.to_owned(),
                        supplier_micro_usd: recorded.cost_micro_dollars,
                        seat: None,
                    });
                self.app
                    .record_line_and_echo(crate::spend::format_spend_audit_line(
                        &spend_entry,
                        pool_balance,
                    ));
                self.app.record_line("SPEECH cancelled verb=speak reason=tts_stopped".to_owned());
                return Err(SpeechError::Disabled {
                    feature: SpeechFeature::Tts,
                });
            }
            result = self.port.synthesize_with_expression(
                SynthesisCall {
                    text: text.to_owned(),
                    voice: resolved.id.clone(),
                },
                expression,
            ) => result,
        };
        let synthesis_ms = saturating_millis(started.elapsed());
        let delivered = match made {
            Ok(delivered) => delivered,
            Err(error) => {
                if matches!(
                    error,
                    SpeechError::Provider {
                        cause: SpeechProviderCause::Deadline | SpeechProviderCause::Unusable,
                    }
                ) {
                    let recorded = reservation.commit();
                    let (spend_entry, pool_balance) =
                        pool_reservation.commit(crate::spend::SpendCharge {
                            kind: df_commerce::margin::ModelKind::Tts,
                            provider: "speech".to_owned(),
                            model: requested_model.to_owned(),
                            supplier_micro_usd: recorded.cost_micro_dollars,
                            seat: None,
                        });
                    self.app
                        .record_line_and_echo(crate::spend::format_spend_audit_line(
                            &spend_entry,
                            pool_balance,
                        ));
                } else {
                    pool_reservation.release();
                }
                self.record_failure(SpeechVerb::Speak, &error, synthesis_ms);
                return Err(error);
            }
        };
        let actual_model = delivered.model;
        let profile = format_voice_profile(&resolved, actual_model, expression, text);
        let recorded = reservation.commit_for_model(actual_model);
        let (spend_entry, pool_balance) = pool_reservation.commit(crate::spend::SpendCharge {
            kind: df_commerce::margin::ModelKind::Tts,
            provider: "speech".to_owned(),
            model: actual_model.to_owned(),
            supplier_micro_usd: recorded.cost_micro_dollars,
            seat: None,
        });
        self.app
            .record_line_and_echo(crate::spend::format_spend_audit_line(
                &spend_entry,
                pool_balance,
            ));
        if !self.tts_running() || *self.tts_stop.borrow() != start_generation {
            self.app
                .record_line("SPEECH cancelled verb=speak reason=tts_stopped".to_owned());
            return Err(SpeechError::Disabled {
                feature: SpeechFeature::Tts,
            });
        }
        let clip = store_clip(
            &self.app,
            &delivered.synthesis.audio,
            delivered.synthesis.format,
        )
        .await?;
        self.app.record_line(format!(
            "SPEECH synthesized clip={} bytes={} duration_ms={synthesis_ms} profile={profile} \
             character={speaker_label} voice_id={voice_tag} chars={} cost_micro_dollars={} \
             today_tts_micro_dollars={} budget_micro_dollars={}",
            clip.name,
            clip.bytes,
            recorded.characters,
            recorded.cost_micro_dollars,
            recorded.today_tts_micro_dollars,
            recorded.budget_micro_dollars
        ));
        Ok(Synthesized {
            clip,
            voice_profile: profile,
            synthesis_ms,
        })
    }

    /// The voice cast for `character` before their first line, when they have a persona and the
    /// service a text surface: `None` speaks the line in the default voice. A failed cast is
    /// logged (`SPEECH voice_cast_failed`) and never stops the line; it is tried again on the
    /// character's next line.
    async fn cast_first_voice(&self, character: &str) -> Option<String> {
        let text = self.text.as_ref()?;
        let _casting = self.casting.lock().await;
        let started = Instant::now();
        let failed = |error: VoiceCastError| {
            self.app.record_line(format!(
                "SPEECH voice_cast_failed character={character} error={} duration_ms={}",
                error.key(),
                saturating_millis(started.elapsed())
            ));
            None
        };
        let book = match self.voice_book().await {
            Ok(book) => book,
            Err(error) => return failed(error.into()),
        };
        // Another line of the character cast their voice while this one waited.
        if let Some(own) = book.voice_of(character) {
            return Some(own.to_owned());
        }
        let persona = match load_persona(&self.app, character).await {
            Ok(persona) => persona,
            Err(PersonaError::UnknownPersona { .. }) => return None,
            Err(cause) => return failed(VoiceCastError::PersonaUnreadable { cause }),
        };
        let public = persona.brief(BriefScope::Listener).public;
        match self
            .cast_locked(text, character, &public, &book, None, Replace::No)
            .await
        {
            Ok(cast) => Some(cast.voice),
            Err(error) => failed(error),
        }
    }

    /// Casts the voice of the character `request` names from their persona, replacing the voice
    /// they have (`speech cast`).
    pub(super) async fn cast(&self, request: CastRequest) -> Result<VoiceCast, VoiceCastError> {
        check_character(&request.character)?;
        let text = self.text.as_ref().ok_or(VoiceCastError::NoJudge)?;
        let _casting = self.casting.lock().await;
        let persona =
            load_persona(&self.app, &request.character)
                .await
                .map_err(|error| match error {
                    PersonaError::UnknownPersona { .. } => VoiceCastError::NoPersona {
                        character: request.character.clone(),
                    },
                    cause => VoiceCastError::PersonaUnreadable { cause },
                })?;
        let book = self.voice_book().await?;
        let public = persona.brief(BriefScope::Listener).public;
        self.cast_locked(
            text,
            &request.character,
            &public,
            &book,
            request.model.as_deref(),
            Replace::Yes,
        )
        .await
    }

    /// Lists the supplier's voices, asks the judge which fits `public` (preferring one nobody in
    /// `book` speaks in) and writes it as `character`'s voice. The caller holds `casting`.
    async fn cast_locked(
        &self,
        text: &TextRuntime,
        character: &str,
        public: &PublicPersona,
        book: &VoiceBook,
        model: Option<&str>,
        replace: Replace,
    ) -> Result<VoiceCast, VoiceCastError> {
        let started = Instant::now();
        let route = judge_route::<CastAnswerCause>(text, model)?;
        let voices = match self.fetch_voice_listing().await? {
            VoiceListing::Listed(voices) => voices,
            VoiceListing::Unlisted => return Err(VoiceCastError::Unlisted),
        };
        if voices.is_empty() {
            return Err(VoiceCastError::NoVoices);
        }
        let in_use = book.voices_in_use(character);
        let facts = cast_facts(public, &voices, &in_use);
        let choice = ask_cast(&self.app, character, &route, facts, &voices).await?;
        let path = voices_path(&self.app);
        let (owned_character, chosen) = (character.to_owned(), choice.voice.clone());
        let (voice, changed) = match replace {
            Replace::Yes => {
                let changed = run_blocking(
                    move || change_voice(&path, &owned_character, Some(&chosen)),
                    SpeechError::Stopped,
                )
                .await?
                .changed;
                (choice.voice, changed)
            }
            Replace::No => {
                let claimed = run_blocking(
                    move || claim_voice(&path, &owned_character, &chosen),
                    SpeechError::Stopped,
                )
                .await?;
                (claimed.voice, claimed.given)
            }
        };
        let voice_name = voices
            .iter()
            .find(|listed| listed.voice_id() == voice)
            .map_or_else(|| "-".to_owned(), |listed| listed.name().to_owned());
        let reused = in_use.contains(&voice.as_str());
        self.app.record_line(format!(
            "SPEECH voice_cast character={character} voice_name={voice_name:?} reused={reused} \
             changed={changed} duration_ms={}",
            saturating_millis(started.elapsed())
        ));
        Ok(VoiceCast {
            character: character.to_owned(),
            voice,
            voice_name,
            reused,
            why: choice.why,
            changed,
        })
    }

    /// Voices a line `character` says and answers what came of it. A failure is the answer, not
    /// an error: a line is never blocked by its voice.
    pub(crate) async fn voice_line(&self, character: &str, line: &str) -> Voiced {
        self.voice_line_with_delivery(character, line, VoiceDelivery::Neutral)
            .await
    }

    /// Voices a line `character` says with an explicit [`VoiceDelivery`] mode.
    pub(crate) async fn voice_line_with_delivery(
        &self,
        character: &str,
        line: &str,
        delivery: VoiceDelivery,
    ) -> Voiced {
        self.voice_line_with_expression(character, line, VoiceExpression::from_delivery(delivery))
            .await
    }

    /// Voices a line `character` says with an explicit [`VoiceExpression`].
    pub(crate) async fn voice_line_with_expression(
        &self,
        character: &str,
        line: &str,
        expression: VoiceExpression,
    ) -> Voiced {
        match self
            .synthesize_with_expression(line, Some(character), None, expression)
            .await
        {
            Ok(made) => Voiced::Played {
                clip: made.clip.name,
                bytes: made.clip.bytes,
                voice_profile: made.voice_profile,
                synthesis_ms: made.synthesis_ms,
            },
            Err(error) => {
                self.app.record_line(format!(
                    "SPEECH line_unvoiced character={character} error={}",
                    error.key()
                ));
                Voiced::Failed { error }
            }
        }
    }

    /// Voices a narrator line when TTS is running; returns `None` immediately when TTS is stopped.
    /// A synthesis failure is returned as `Some(Voiced::Failed { .. })` and never blocks gameplay.
    pub async fn narrate(&self, text: &str) -> Option<Voiced> {
        self.narrate_with_delivery(text, VoiceDelivery::Neutral)
            .await
    }

    /// Voices a narrator line with an explicit [`VoiceDelivery`] mode when TTS is running.
    pub async fn narrate_with_delivery(
        &self,
        text: &str,
        delivery: VoiceDelivery,
    ) -> Option<Voiced> {
        self.narrate_with_expression(text, VoiceExpression::from_delivery(delivery))
            .await
    }

    /// Voices a narrator line with an explicit [`VoiceExpression`] when TTS is running.
    pub async fn narrate_with_expression(
        &self,
        text: &str,
        expression: VoiceExpression,
    ) -> Option<Voiced> {
        if !self.tts_running() {
            return None;
        }
        Some(
            self.voice_line_with_expression("narrator", text, expression)
                .await,
        )
    }

    /// Normalizes an NPC display name into a valid `PersonaId` slug for voice and layout matching.
    pub(crate) fn npc_voice_slug(name: &str) -> Option<String> {
        npc_voice_slug(name)
    }

    /// Voices a character's 1st-person spoken dialogue in a distinct, session-consistent
    /// non-narrator voice matching `gender` when specified (assuming [`VoiceAge::Adult`]).
    /// Returns `None` when TTS is stopped.
    pub async fn speak_as_with_gender(
        &self,
        character_name: &str,
        gender: VoiceGender,
        text: &str,
    ) -> Option<Voiced> {
        self.speak_as(
            character_name,
            VoiceProfile::new(gender, VoiceAge::Adult),
            text,
        )
        .await
    }

    /// Voices a character's 1st-person spoken dialogue in a distinct, session-consistent
    /// non-narrator voice matching `gender` and `age`. Returns `None` when TTS is stopped.
    pub async fn speak_as_with_profile(
        &self,
        character_name: &str,
        gender: VoiceGender,
        age: VoiceAge,
        text: &str,
    ) -> Option<Voiced> {
        self.speak_as(character_name, VoiceProfile::new(gender, age), text)
            .await
    }

    /// Voices a character's 1st-person spoken dialogue using `profile` (gender, age, optional
    /// expressive [`VoiceDelivery`], and optional intensity). Returns `None` when TTS is stopped.
    pub async fn speak_as(
        &self,
        character_name: &str,
        profile: VoiceProfile,
        text: &str,
    ) -> Option<Voiced> {
        if !self.tts_running() {
            return None;
        }
        let expression = profile.expression();
        let Some(npc_id) = npc_voice_slug(character_name) else {
            return Some(
                self.voice_line_with_expression("narrator", text, expression)
                    .await,
            );
        };
        if npc_id == "narrator" || npc_id == "storyteller" {
            return Some(
                self.voice_line_with_expression("narrator", text, expression)
                    .await,
            );
        }
        self.ensure_npc_voice(&npc_id, profile.gender, profile.age)
            .await;
        Some(
            self.voice_line_with_expression(&npc_id, text, expression)
                .await,
        )
    }

    /// Returns the supplier's voice catalog, reusing an in-memory TTL cache so repeated voice
    /// checks do not fire redundant `GET /v1/voices` requests.
    async fn fetch_voice_listing(&self) -> Result<VoiceListing, SpeechError> {
        {
            let cache = self
                .voice_catalog
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(entry) = cache.as_ref()
                && entry.fetched_at.elapsed() < entry.ttl
            {
                return Ok(entry.listing.clone());
            }
        }
        let listing = self.port.voices().await?;
        let ttl = match &listing {
            VoiceListing::Listed(voices) if !voices.is_empty() => Some(VOICE_CATALOG_CACHE_TTL),
            VoiceListing::Unlisted => Some(UNLISTED_VOICE_CATALOG_CACHE_TTL),
            VoiceListing::Listed(_) => None,
        };
        if let Some(ttl) = ttl {
            let mut cache = self
                .voice_catalog
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *cache = Some(CachedVoiceListing {
                fetched_at: Instant::now(),
                ttl,
                listing: listing.clone(),
            });
        }
        Ok(listing)
    }

    async fn listed_voices(&self) -> (Vec<SupplierVoice>, bool) {
        match self.fetch_voice_listing().await {
            Ok(VoiceListing::Listed(voices)) => {
                let checked = !voices.is_empty();
                (voices, checked)
            }
            Ok(VoiceListing::Unlisted) => (Vec::new(), true),
            Err(_) => (Vec::new(), false),
        }
    }

    fn is_verified_npc_voice(
        &self,
        npc_id: &str,
        voice_id: &str,
        gender: VoiceGender,
        age: VoiceAge,
    ) -> bool {
        let verified = self
            .verified_npc_voices
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        verified.get(npc_id).is_some_and(|entry| {
            entry.voice_id == voice_id && entry.gender == gender && entry.age == age
        })
    }

    fn mark_verified_npc_voice(
        &self,
        npc_id: &str,
        voice_id: &str,
        gender: VoiceGender,
        age: VoiceAge,
    ) {
        let mut verified = self
            .verified_npc_voices
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if verified.len() >= MAXIMUM_VERIFIED_NPC_VOICES && !verified.contains_key(npc_id) {
            verified.clear();
        }
        verified.insert(
            npc_id.to_owned(),
            VerifiedNpcVoice {
                voice_id: voice_id.to_owned(),
                gender,
                age,
            },
        );
    }

    /// Ensures `npc_id` has a dedicated non-narrator voice persisted in `voices.json` matching
    /// `gender` and `age` when specified. Reuses a persisted voice unless known catalog labels
    /// or stock metadata show a gender mismatch or a strictly better age match is available.
    async fn ensure_npc_voice(&self, npc_id: &str, gender: VoiceGender, age: VoiceAge) {
        let Ok(book) = self.voice_book().await else {
            return;
        };
        let child_overrides = ChildVoiceOverrides::from_environment();
        if let Some(existing) = book.voice_of(npc_id) {
            if self.is_verified_npc_voice(npc_id, existing, gender, age)
                || matches_profile_without_catalog(existing, gender, age, &child_overrides)
            {
                return;
            }
            self.recast_mismatched_npc_voice(npc_id, existing, gender, age, &child_overrides)
                .await;
            return;
        }
        if self.cast_first_voice(npc_id).await.is_some() {
            return;
        }
        let _casting = self.casting.lock().await;
        let Ok(book) = self.voice_book().await else {
            return;
        };
        if book.voice_of(npc_id).is_some() {
            return;
        }
        let narrator_voice = book.voice_of("narrator").map(str::to_owned);
        let in_use: Vec<String> = book
            .voices_in_use(npc_id)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let (listed, catalog_checked) = self.listed_voices().await;
        let ctx = VoicePickContext {
            narrator_voice: narrator_voice.as_deref(),
            in_use: &in_use,
            listed: &listed,
            book: &book,
            child_overrides: &child_overrides,
        };
        let Some(chosen) = pick_distinct_npc_voice(npc_id, gender, age, &ctx) else {
            return;
        };
        let path = voices_path(&self.app);
        let owned_id = npc_id.to_owned();
        let owned_voice = chosen.clone();
        if let Ok(claimed) = run_blocking(
            move || claim_voice(&path, &owned_id, &owned_voice),
            SpeechError::Stopped,
        )
        .await
        {
            if claimed.given && catalog_checked {
                self.mark_verified_npc_voice(npc_id, &claimed.voice, gender, age);
            }
            self.app.record_line(format!(
                "SPEECH npc_voice_assigned character={npc_id} gender={} voice_id={} age={} \
                 given={}",
                gender.key(),
                redact_voice_id(&claimed.voice),
                age.key(),
                claimed.given
            ));
        }
    }

    async fn recast_mismatched_npc_voice(
        &self,
        npc_id: &str,
        existing: &str,
        gender: VoiceGender,
        age: VoiceAge,
        child_overrides: &ChildVoiceOverrides,
    ) {
        let (listed, catalog_checked) = self.listed_voices().await;
        let gender_mismatches = |voice: &str| {
            gender != VoiceGender::Neutral
                && known_voice_gender(voice, &listed).is_some_and(|actual| actual != gender)
        };
        let target_fit = target_age_fit(gender, age, child_overrides);
        let existing_fit = voice_age_fit(existing, gender, age, &listed, child_overrides);
        if !gender_mismatches(existing) && existing_fit >= target_fit {
            if catalog_checked {
                self.mark_verified_npc_voice(npc_id, existing, gender, age);
            }
            return;
        }
        let _casting = self.casting.lock().await;
        let Ok(book) = self.voice_book().await else {
            return;
        };
        let Some(current) = book.voice_of(npc_id).map(str::to_owned) else {
            return;
        };
        let current_gender_mismatch = gender_mismatches(&current);
        let current_fit = voice_age_fit(&current, gender, age, &listed, child_overrides);
        if !current_gender_mismatch && current_fit >= target_fit {
            if catalog_checked {
                self.mark_verified_npc_voice(npc_id, &current, gender, age);
            }
            return;
        }
        let narrator_voice = book.voice_of("narrator").map(str::to_owned);
        let in_use: Vec<String> = book
            .voices_in_use(npc_id)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let ctx = VoicePickContext {
            narrator_voice: narrator_voice.as_deref(),
            in_use: &in_use,
            listed: &listed,
            book: &book,
            child_overrides,
        };
        let Some(chosen) = pick_distinct_npc_voice(npc_id, gender, age, &ctx) else {
            if catalog_checked && !current_gender_mismatch {
                self.mark_verified_npc_voice(npc_id, &current, gender, age);
            }
            return;
        };
        let chosen_fit = voice_age_fit(&chosen, gender, age, &listed, child_overrides);
        if chosen == current || (!current_gender_mismatch && chosen_fit <= current_fit) {
            if catalog_checked {
                self.mark_verified_npc_voice(npc_id, &current, gender, age);
            }
            return;
        }
        let path = voices_path(&self.app);
        let owned_id = npc_id.to_owned();
        let owned_voice = chosen.clone();
        if let Ok(claimed) = run_blocking(
            move || replace_voice_if(&path, &owned_id, &current, &owned_voice),
            SpeechError::Stopped,
        )
        .await
        {
            if claimed.given && catalog_checked {
                self.mark_verified_npc_voice(npc_id, &claimed.voice, gender, age);
            }
            self.app.record_line(format!(
                "SPEECH npc_voice_assigned character={npc_id} gender={} voice_id={} age={} \
                 given={}",
                gender.key(),
                redact_voice_id(&claimed.voice),
                age.key(),
                claimed.given
            ));
        }
    }

    /// Voices a strongly-typed [`TtsUtterance`] through the single TTS engine and cues the clip on
    /// the scene. Refused with `SpeechError::Disabled` when TTS is stopped or stopped mid-flight.
    pub async fn speak_utterance(
        &self,
        utterance: TtsUtterance,
    ) -> Result<ClipPlayed, SpeechError> {
        let (character, voice) = match &utterance.speaker {
            TtsSpeaker::Narrator => (Some("narrator"), None),
            TtsSpeaker::Character(character) => (Some(character.as_str()), None),
            TtsSpeaker::Voice(voice) => (None, Some(voice.as_str())),
            TtsSpeaker::Default => (None, None),
        };
        let made = self
            .synthesize_with_delivery(&utterance.text, character, voice, utterance.delivery)
            .await?;
        self.require_on(SpeechFeature::Tts)?;
        let applied = apply_scene_changes(
            &self.app,
            vec![sound_change_for(&made.clip.name, utterance.target)],
        )
        .await
        .map_err(|error| SpeechError::Cue {
            cause: error.into(),
        })?;
        Ok(ClipPlayed {
            clip: made.clip.name,
            bytes: made.clip.bytes,
            voice_profile: made.voice_profile,
            synthesis_ms: made.synthesis_ms,
            revision: applied.revision,
        })
    }

    /// Voices the operator's text and cues the clip on the scene, as `scene sound` does.
    pub async fn speak(&self, request: SpeakRequest) -> Result<ClipPlayed, SpeechError> {
        let speaker = match (request.voice, request.character) {
            (Some(voice), _) => TtsSpeaker::Voice(voice),
            (None, Some(character)) => TtsSpeaker::Character(character),
            (None, None) => TtsSpeaker::Default,
        };
        self.speak_utterance(TtsUtterance {
            text: request.text,
            speaker,
            target: Target::Tv,
            delivery: VoiceDelivery::Neutral,
        })
        .await
    }
}

/// Intensity threshold at which `eleven_v3` uses Creative stability (`0.0`), matching
/// `df_providers::VoiceExpression::eleven_v3_stability`.
const HIGH_INTENSITY_PROFILE_THRESHOLD: u8 = 60;

/// Formats the clip profile key: includes the delivery suffix (and `/high` when high-intensity
/// Creative stability applies) when expressive `eleven_v3` spoke, and preserves `<model>/<source>`
/// for `VoiceDelivery::Neutral` untagged and fallback/non-v3 clips.
fn format_voice_profile(
    resolved: &ResolvedVoice,
    model: &str,
    expression: VoiceExpression,
    text: &str,
) -> String {
    if model == ELEVEN_V3_TTS_MODEL
        && (expression.delivery.is_expressive() || has_v3_audio_tags(text))
    {
        let base = format!(
            "{model}/{}/{}",
            resolved.source.key(),
            expression.delivery.as_str()
        );
        if expression
            .intensity
            .is_some_and(|level| level >= HIGH_INTENSITY_PROFILE_THRESHOLD)
        {
            format!("{base}/high")
        } else {
            base
        }
    } else {
        resolved.profile(model)
    }
}

/// The scene change that plays `clip` once on the shared TV screen (never doubled on phones).
pub(crate) fn sound_change(clip: &str) -> SceneChange {
    sound_change_for(clip, Target::Tv)
}

/// The scene change that plays `clip` once on `target`.
pub(crate) fn sound_change_for(clip: &str, target: Target) -> SceneChange {
    SceneChange::Sound {
        media: clip.to_owned(),
        target,
        volume_percent: DEFAULT_VOLUME,
    }
}

/// The length of `pcm` in whole milliseconds, or why it is not a recording the supplier takes.
pub(super) fn check_audio(pcm: &[u8]) -> Result<u64, SpeechError> {
    if pcm.is_empty() {
        return Err(SpeechError::AudioEmpty);
    }
    if !pcm.len().is_multiple_of(2) {
        return Err(SpeechError::AudioMisaligned);
    }
    let audio_ms = u64::try_from(pcm.len() / super::limits::AUDIO_BYTES_PER_MS).unwrap_or(u64::MAX);
    if audio_ms < MINIMUM_CAPTURE_MS {
        return Err(SpeechError::AudioTooShort {
            audio_ms,
            minimum_ms: MINIMUM_CAPTURE_MS,
        });
    }
    // Compared in bytes, so audio even a sample over the limit is refused here and not by the
    // supplier's exact-length check.
    let maximum_bytes = usize::try_from(MAXIMUM_CAPTURE_MS).unwrap_or(usize::MAX)
        * super::limits::AUDIO_BYTES_PER_MS;
    if pcm.len() > maximum_bytes {
        return Err(SpeechError::AudioTooLong {
            audio_ms,
            maximum_ms: MAXIMUM_CAPTURE_MS,
        });
    }
    Ok(audio_ms)
}

/// That `text` is a line a voice takes (rejects blank or tag-only strings before calling TTS).
pub(super) fn check_text(text: &str) -> Result<(), SpeechError> {
    let mut stripped = String::with_capacity(text.len());
    let mut depth = 0usize;
    for ch in text.chars() {
        match ch {
            '[' => depth += 1,
            ']' if depth > 0 => depth -= 1,
            _ if depth == 0 => stripped.push(ch),
            _ => {}
        }
    }
    if stripped.trim().is_empty() {
        return Err(SpeechError::TextBlank);
    }
    let characters = text.chars().count();
    if characters > MAXIMUM_QUESTION_CHARACTERS {
        return Err(SpeechError::TextTooLong {
            characters: u64::try_from(characters).unwrap_or(u64::MAX),
            maximum: u64::try_from(MAXIMUM_QUESTION_CHARACTERS).unwrap_or(u64::MAX),
        });
    }
    Ok(())
}

/// Normalizes an NPC display name into a valid `PersonaId` slug for per-session voice tracking.
pub(crate) fn npc_voice_slug(name: &str) -> Option<String> {
    let mut slug = String::new();
    let mut prev_underscore = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if !slug.is_empty() && !prev_underscore {
            slug.push('_');
            prev_underscore = true;
        }
        if slug.len() >= 40 {
            break;
        }
    }
    while slug.ends_with('_') {
        slug.pop();
    }
    if slug.is_empty() || check_character(&slug).is_err() {
        return None;
    }
    Some(slug)
}

/// Optional per-gender child voice id overrides read from environment variables.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ChildVoiceOverrides {
    pub(super) male: Option<String>,
    pub(super) female: Option<String>,
}

impl ChildVoiceOverrides {
    fn from_environment() -> Self {
        Self {
            male: env_voice(CHILD_MALE_VOICE_VARIABLE),
            female: env_voice(CHILD_FEMALE_VOICE_VARIABLE),
        }
    }

    fn for_gender(&self, gender: VoiceGender) -> Option<&str> {
        match gender {
            VoiceGender::Male => self.male.as_deref(),
            VoiceGender::Female => self.female.as_deref(),
            VoiceGender::Neutral => self.female.as_deref().or(self.male.as_deref()),
        }
    }
}

fn env_voice(variable: &str) -> Option<String> {
    let voice = crate::environment::text(variable)?;
    check_voice(&voice).ok()?;
    Some(voice)
}

/// Inputs for deterministic non-narrator NPC voice selection.
pub(super) struct VoicePickContext<'a> {
    pub(super) narrator_voice: Option<&'a str>,
    pub(super) in_use: &'a [String],
    pub(super) listed: &'a [SupplierVoice],
    pub(super) book: &'a VoiceBook,
    pub(super) child_overrides: &'a ChildVoiceOverrides,
}

/// Normalized `labels.age` band from the supplier's voice catalog metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SupplierAgeLabel {
    Child,
    Young,
    MiddleAged,
    Old,
}

fn supplier_label_age(voice: &SupplierVoice) -> Option<SupplierAgeLabel> {
    let raw = voice
        .labels()
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("age"))
        .map(|(_, value)| value.as_str())?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "child" | "kid" | "youth" => Some(SupplierAgeLabel::Child),
        "young" => Some(SupplierAgeLabel::Young),
        "middle_aged" | "middle aged" | "adult" => Some(SupplierAgeLabel::MiddleAged),
        "old" | "elder" | "elderly" | "senior" => Some(SupplierAgeLabel::Old),
        _ => None,
    }
}

fn is_any_curated_child_voice(voice_id: &str) -> bool {
    CURATED_CHILD_MALE_VOICE_IDS.contains(&voice_id)
        || CURATED_CHILD_FEMALE_VOICE_IDS.contains(&voice_id)
        || CURATED_CHILD_NEUTRAL_VOICE_IDS.contains(&voice_id)
}

fn is_curated_child_voice_for_gender(voice_id: &str, gender: VoiceGender) -> bool {
    match gender {
        VoiceGender::Male => CURATED_CHILD_MALE_VOICE_IDS.contains(&voice_id),
        VoiceGender::Female => CURATED_CHILD_FEMALE_VOICE_IDS.contains(&voice_id),
        VoiceGender::Neutral => is_any_curated_child_voice(voice_id),
    }
}

fn is_child_voice(voice_id: &str, listed: &[SupplierVoice]) -> bool {
    is_any_curated_child_voice(voice_id)
        || listed
            .iter()
            .find(|voice| voice.voice_id() == voice_id)
            .and_then(supplier_label_age)
            == Some(SupplierAgeLabel::Child)
}

fn stock_voice_gender(voice_id: &str) -> Option<VoiceGender> {
    if STOCK_FEMALE_VOICE_IDS.contains(&voice_id)
        || CURATED_CHILD_FEMALE_VOICE_IDS.contains(&voice_id)
    {
        Some(VoiceGender::Female)
    } else if STOCK_MALE_VOICE_IDS.contains(&voice_id)
        || CURATED_CHILD_MALE_VOICE_IDS.contains(&voice_id)
    {
        Some(VoiceGender::Male)
    } else if STOCK_NEUTRAL_VOICE_IDS.contains(&voice_id)
        || CURATED_CHILD_NEUTRAL_VOICE_IDS.contains(&voice_id)
    {
        Some(VoiceGender::Neutral)
    } else {
        None
    }
}

fn supplier_label_gender(voice: &SupplierVoice) -> Option<VoiceGender> {
    let raw = voice
        .labels()
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("gender"))
        .map(|(_, value)| value.as_str())?;
    if let Some(gender) = VoiceGender::from_key(raw) {
        return Some(gender);
    }
    match raw.trim().to_ascii_lowercase().as_str() {
        "non-binary" | "nonbinary" => Some(VoiceGender::Neutral),
        _ => None,
    }
}

fn known_voice_gender(voice_id: &str, listed: &[SupplierVoice]) -> Option<VoiceGender> {
    listed
        .iter()
        .find(|voice| voice.voice_id() == voice_id)
        .and_then(supplier_label_gender)
        .or_else(|| stock_voice_gender(voice_id))
}

fn stock_voices_for_gender(gender: VoiceGender) -> &'static [&'static str] {
    match gender {
        VoiceGender::Female => STOCK_FEMALE_VOICE_IDS,
        VoiceGender::Male => STOCK_MALE_VOICE_IDS,
        VoiceGender::Neutral => STOCK_NEUTRAL_VOICE_IDS,
    }
}

fn stock_young_voices_for_gender(gender: VoiceGender) -> &'static [&'static str] {
    match gender {
        VoiceGender::Female => STOCK_YOUNG_FEMALE_VOICE_IDS,
        VoiceGender::Male => STOCK_YOUNG_MALE_VOICE_IDS,
        VoiceGender::Neutral => STOCK_NEUTRAL_VOICE_IDS,
    }
}

fn stock_mature_voices_for_gender(gender: VoiceGender) -> &'static [&'static str] {
    match gender {
        VoiceGender::Female => STOCK_MATURE_FEMALE_VOICE_IDS,
        VoiceGender::Male => STOCK_MATURE_MALE_VOICE_IDS,
        VoiceGender::Neutral => STOCK_NEUTRAL_VOICE_IDS,
    }
}

fn matches_profile_without_catalog(
    voice_id: &str,
    gender: VoiceGender,
    age: VoiceAge,
    child_overrides: &ChildVoiceOverrides,
) -> bool {
    let gender_ok = gender == VoiceGender::Neutral || stock_voice_gender(voice_id) == Some(gender);
    match age {
        VoiceAge::Adult => gender_ok && !is_any_curated_child_voice(voice_id),
        VoiceAge::Child => {
            child_overrides.for_gender(gender) == Some(voice_id)
                || is_curated_child_voice_for_gender(voice_id, gender)
        }
        VoiceAge::Elder => false,
    }
}

fn target_age_fit(gender: VoiceGender, age: VoiceAge, child_overrides: &ChildVoiceOverrides) -> u8 {
    match age {
        VoiceAge::Child => {
            if child_overrides.for_gender(gender).is_some() {
                4
            } else {
                3
            }
        }
        VoiceAge::Elder => 3,
        VoiceAge::Adult => 2,
    }
}

fn voice_age_fit(
    voice_id: &str,
    gender: VoiceGender,
    age: VoiceAge,
    listed: &[SupplierVoice],
    child_overrides: &ChildVoiceOverrides,
) -> u8 {
    let label_age = listed
        .iter()
        .find(|voice| voice.voice_id() == voice_id)
        .and_then(supplier_label_age);
    match age {
        VoiceAge::Child => {
            if child_overrides.for_gender(gender) == Some(voice_id) {
                4
            } else if is_curated_child_voice_for_gender(voice_id, gender)
                || label_age == Some(SupplierAgeLabel::Child)
            {
                3
            } else if label_age == Some(SupplierAgeLabel::Young)
                || (label_age.is_none()
                    && (STOCK_YOUNG_MALE_VOICE_IDS.contains(&voice_id)
                        || STOCK_YOUNG_FEMALE_VOICE_IDS.contains(&voice_id)))
            {
                2
            } else if matches!(
                label_age,
                Some(SupplierAgeLabel::MiddleAged | SupplierAgeLabel::Old)
            ) || STOCK_MATURE_MALE_VOICE_IDS.contains(&voice_id)
                || STOCK_MATURE_FEMALE_VOICE_IDS.contains(&voice_id)
            {
                0
            } else {
                1
            }
        }
        VoiceAge::Elder => {
            if is_child_voice(voice_id, listed) {
                0
            } else if label_age == Some(SupplierAgeLabel::Old) {
                3
            } else if label_age == Some(SupplierAgeLabel::MiddleAged)
                || (label_age.is_none()
                    && (STOCK_MATURE_MALE_VOICE_IDS.contains(&voice_id)
                        || STOCK_MATURE_FEMALE_VOICE_IDS.contains(&voice_id)))
            {
                2
            } else {
                1
            }
        }
        VoiceAge::Adult => {
            if is_child_voice(voice_id, listed) {
                0
            } else {
                2
            }
        }
    }
}

fn pick_hash(npc_id: &str, candidates: &[&str]) -> Option<String> {
    if candidates.is_empty() {
        return None;
    }
    let index = (fnv1a_32(npc_id.as_bytes()) as usize) % candidates.len();
    Some(candidates[index].to_owned())
}

fn pick_unused_then_any(npc_id: &str, candidates: &[&str], in_use: &[String]) -> Option<String> {
    let unused: Vec<&str> = candidates
        .iter()
        .copied()
        .filter(|voice| !in_use.iter().any(|used| used == voice))
        .collect();
    pick_hash(npc_id, &unused).or_else(|| pick_hash(npc_id, candidates))
}

fn pick_child_voice(
    npc_id: &str,
    gender: VoiceGender,
    ctx: &VoicePickContext<'_>,
) -> Option<String> {
    let is_narrator = |voice: &str| ctx.narrator_voice == Some(voice);
    let is_listed = |voice: &str| ctx.listed.iter().any(|entry| entry.voice_id() == voice);
    let gender_ok = |voice: &str| {
        gender == VoiceGender::Neutral || known_voice_gender(voice, ctx.listed) == Some(gender)
    };

    // 1. Explicit gender-specific env override (operator-configured voice on their account).
    let direct_override = match gender {
        VoiceGender::Male => ctx.child_overrides.male.as_deref(),
        VoiceGender::Female => ctx.child_overrides.female.as_deref(),
        VoiceGender::Neutral => None,
    };
    if let Some(voice) = direct_override
        && !is_narrator(voice)
    {
        return Some(voice.to_owned());
    }

    // 2. Curated ElevenLabs child library voices that exist in the account's listed voices.
    let curated_primary: &[&str] = match gender {
        VoiceGender::Male => CURATED_CHILD_MALE_VOICE_IDS,
        VoiceGender::Female => CURATED_CHILD_FEMALE_VOICE_IDS,
        VoiceGender::Neutral => CURATED_CHILD_NEUTRAL_VOICE_IDS,
    };
    let listed_curated: Vec<&str> = curated_primary
        .iter()
        .copied()
        .filter(|voice| is_listed(voice) && !is_narrator(voice))
        .collect();
    if let Some(picked) = pick_unused_then_any(npc_id, &listed_curated, ctx.in_use) {
        return Some(picked);
    }
    if gender == VoiceGender::Neutral {
        let listed_any_curated: Vec<&str> = CURATED_CHILD_FEMALE_VOICE_IDS
            .iter()
            .chain(CURATED_CHILD_MALE_VOICE_IDS.iter())
            .copied()
            .filter(|voice| is_listed(voice) && !is_narrator(voice))
            .collect();
        if let Some(picked) = pick_unused_then_any(npc_id, &listed_any_curated, ctx.in_use) {
            return Some(picked);
        }
        if let Some(voice) = ctx.child_overrides.for_gender(VoiceGender::Neutral)
            && !is_narrator(voice)
        {
            return Some(voice.to_owned());
        }
    }

    // 3. Account-listed voices explicitly labeled as child/kid/youth.
    let child_labeled: Vec<&str> = ctx
        .listed
        .iter()
        .filter(|voice| {
            let id = voice.voice_id();
            !is_narrator(id)
                && gender_ok(id)
                && supplier_label_age(voice) == Some(SupplierAgeLabel::Child)
        })
        .map(SupplierVoice::voice_id)
        .collect();
    if let Some(picked) = pick_unused_then_any(npc_id, &child_labeled, ctx.in_use) {
        return Some(picked);
    }

    // 4. Account-listed youthful voices (`labels.age == "young"`) so fresh accounts without
    //    added library voices never 404 and still avoid deep middle-aged/old adult voices.
    let young_labeled: Vec<&str> = ctx
        .listed
        .iter()
        .filter(|voice| {
            let id = voice.voice_id();
            !is_narrator(id)
                && gender_ok(id)
                && supplier_label_age(voice) == Some(SupplierAgeLabel::Young)
        })
        .map(SupplierVoice::voice_id)
        .collect();
    if let Some(picked) = pick_unused_then_any(npc_id, &young_labeled, ctx.in_use) {
        return Some(picked);
    }

    // 5. Fallback to gender-matched listed voices, then premade youthful stock voices.
    if gender != VoiceGender::Neutral {
        let listed_matching: Vec<&str> = ctx
            .listed
            .iter()
            .map(SupplierVoice::voice_id)
            .filter(|voice| !is_narrator(voice) && gender_ok(voice))
            .collect();
        if let Some(picked) = pick_unused_then_any(npc_id, &listed_matching, ctx.in_use) {
            return Some(picked);
        }
        let young_stock: Vec<&str> = stock_young_voices_for_gender(gender)
            .iter()
            .copied()
            .filter(|voice| !is_narrator(voice))
            .collect();
        if let Some(picked) = pick_unused_then_any(npc_id, &young_stock, ctx.in_use) {
            return Some(picked);
        }
    }

    None
}

fn pick_elder_voice(
    npc_id: &str,
    gender: VoiceGender,
    ctx: &VoicePickContext<'_>,
) -> Option<String> {
    let is_narrator = |voice: &str| ctx.narrator_voice == Some(voice);
    let gender_ok = |voice: &str| {
        gender == VoiceGender::Neutral || known_voice_gender(voice, ctx.listed) == Some(gender)
    };

    for target_label in [SupplierAgeLabel::Old, SupplierAgeLabel::MiddleAged] {
        let matching: Vec<&str> = ctx
            .listed
            .iter()
            .filter(|voice| {
                let id = voice.voice_id();
                !is_narrator(id)
                    && gender_ok(id)
                    && !is_any_curated_child_voice(id)
                    && supplier_label_age(voice) == Some(target_label)
            })
            .map(SupplierVoice::voice_id)
            .collect();
        if let Some(picked) = pick_unused_then_any(npc_id, &matching, ctx.in_use) {
            return Some(picked);
        }
    }

    if gender != VoiceGender::Neutral {
        let listed_matching: Vec<&str> = ctx
            .listed
            .iter()
            .map(SupplierVoice::voice_id)
            .filter(|voice| {
                !is_narrator(voice) && gender_ok(voice) && !is_child_voice(voice, ctx.listed)
            })
            .collect();
        if let Some(picked) = pick_unused_then_any(npc_id, &listed_matching, ctx.in_use) {
            return Some(picked);
        }
        let mature_stock: Vec<&str> = stock_mature_voices_for_gender(gender)
            .iter()
            .copied()
            .filter(|voice| !is_narrator(voice))
            .collect();
        if let Some(picked) = pick_unused_then_any(npc_id, &mature_stock, ctx.in_use) {
            return Some(picked);
        }
    }

    None
}

/// Picks a deterministic non-narrator voice id for `npc_id`, matching `gender` and `age` first
/// (and falling back to gender-matched premade ElevenLabs voices before ever crossing genders or
/// emitting an unlisted Voice Library id).
pub(super) fn pick_distinct_npc_voice(
    npc_id: &str,
    gender: VoiceGender,
    age: VoiceAge,
    ctx: &VoicePickContext<'_>,
) -> Option<String> {
    match age {
        VoiceAge::Child => {
            if let Some(picked) = pick_child_voice(npc_id, gender, ctx) {
                return Some(picked);
            }
        }
        VoiceAge::Elder => {
            if let Some(picked) = pick_elder_voice(npc_id, gender, ctx) {
                return Some(picked);
            }
        }
        VoiceAge::Adult => {}
    }

    let is_narrator = |voice: &str| ctx.narrator_voice == Some(voice);

    if gender != VoiceGender::Neutral {
        let listed_non_child: Vec<&str> = ctx
            .listed
            .iter()
            .map(SupplierVoice::voice_id)
            .filter(|voice| {
                !is_narrator(voice)
                    && !is_child_voice(voice, ctx.listed)
                    && known_voice_gender(voice, ctx.listed) == Some(gender)
            })
            .collect();
        if let Some(picked) = pick_unused_then_any(npc_id, &listed_non_child, ctx.in_use) {
            return Some(picked);
        }
        let stock: Vec<&str> = stock_voices_for_gender(gender)
            .iter()
            .copied()
            .filter(|voice| !is_narrator(voice))
            .collect();
        return pick_unused_then_any(npc_id, &stock, ctx.in_use);
    }

    let listed_non_child: Vec<&str> = ctx
        .listed
        .iter()
        .map(SupplierVoice::voice_id)
        .filter(|voice| !is_narrator(voice) && !is_child_voice(voice, ctx.listed))
        .collect();
    if let Some(picked) = pick_unused_then_any(npc_id, &listed_non_child, ctx.in_use) {
        return Some(picked);
    }
    let listed_any: Vec<&str> = ctx
        .listed
        .iter()
        .map(SupplierVoice::voice_id)
        .filter(|voice| !is_narrator(voice))
        .collect();
    if let Some(picked) = pick_unused_then_any(npc_id, &listed_any, ctx.in_use) {
        return Some(picked);
    }
    let mut pool: Vec<String> = Vec::new();
    for row in ctx.book.rows() {
        if row.character != "narrator" && !is_narrator(&row.voice) && !pool.contains(&row.voice) {
            pool.push(row.voice);
        }
    }
    if pool.is_empty()
        && let Some(default_voice) = ctx.book.default_voice()
        && !is_narrator(default_voice)
    {
        pool.push(default_voice.to_owned());
    }
    if pool.is_empty() {
        return None;
    }
    let index = (fnv1a_32(npc_id.as_bytes()) as usize) % pool.len();
    Some(pool.swap_remove(index))
}

/// Short non-reversible audit tag for a supplier voice id so logs distinguish voices without
/// printing raw opaque supplier ids.
pub(crate) fn redact_voice_id(voice_id: &str) -> String {
    if voice_id.is_ascii() && voice_id.len() > 10 {
        format!("{}..{}", &voice_id[..4], &voice_id[voice_id.len() - 4..])
    } else {
        format!("v{:08x}", fnv1a_32(voice_id.as_bytes()))
    }
}

fn fnv1a_32(bytes: &[u8]) -> u32 {
    const OFFSET: u32 = 0x811c_9dc5;
    const PRIME: u32 = 0x0100_0193;
    bytes.iter().fold(OFFSET, |hash, byte| {
        (hash ^ u32::from(*byte)).wrapping_mul(PRIME)
    })
}

fn is_internal_fixture_name(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.contains('_')
        || trimmed.ends_with(".json")
        || trimmed.eq_ignore_ascii_case(crate::seat::lobby::LOBBY_FIXTURE)
        || trimmed.eq_ignore_ascii_case("The painter's day")
}

/// Keeps valid supplier key terms in first-seen order, deduplicated case-insensitively and capped
/// at [`MAXIMUM_KEY_TERMS`].
fn dedup_valid_key_terms(terms: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    let mut seen_lower: Vec<String> = Vec::new();
    for term in terms {
        let trimmed = term.trim();
        if key_term_problem(trimmed).is_some() {
            continue;
        }
        let lowered = trimmed.to_lowercase();
        if !seen_lower.iter().any(|existing| existing == &lowered) {
            seen_lower.push(lowered);
            kept.push(trimmed.to_owned());
        }
    }
    kept.truncate(MAXIMUM_KEY_TERMS);
    kept
}

/// What is wrong with `term` as a key term, or `None` when it is one the supplier takes.
fn key_term_problem(term: &str) -> Option<QueryCause> {
    let bad_character =
        |c: char| c.is_control() || matches!(c, '<' | '>' | '{' | '}' | '[' | ']' | '\\');
    if term.trim().is_empty() {
        Some(QueryCause::BlankTerm)
    } else if term.chars().count() > MAXIMUM_KEY_TERM_CHARACTERS {
        Some(QueryCause::LongTerm)
    } else if term.split_whitespace().count() > MAXIMUM_KEY_TERM_WORDS {
        Some(QueryCause::WordyTerm)
    } else if term.chars().any(bad_character) {
        Some(QueryCause::InvalidTermCharacters)
    } else {
        None
    }
}
