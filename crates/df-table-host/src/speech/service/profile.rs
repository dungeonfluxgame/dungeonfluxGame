//! Voice casting profiles, gender/age preferences, and typed TTS utterances.

use serde::{Deserialize, Serialize};

use df_playground::scene::Target;
use df_providers::{VoiceDelivery, VoiceExpression};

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

/// A strongly-typed text-to-speech utterance for [`super::Speech::speak_utterance`].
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
