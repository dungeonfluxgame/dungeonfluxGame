//! Expressive TTS resolution for NPC spoken lines and Storyteller narration.

use df_knowledge::memory::{EmotionalState, EmotionalTone};
use df_providers::{VoiceDelivery, VoiceExpression, has_v3_audio_tags, strip_v3_audio_tags};

use crate::narrative::MusicMood;
use crate::narrative::story_spine::trimmed_non_empty;
use crate::state::AppState;

/// Returns whether expressive TTS cues and dynamic emotion delivery scaling are enabled for `app`,
/// honoring the live `narration.expressive_tts` toggle over `NarrativeEngineConfig`.
#[must_use]
pub(crate) fn is_expressive_tts_enabled(app: &AppState) -> bool {
    app.toggles().is_enabled(
        "narration.expressive_tts",
        app.narrative().v2_config().expressive_tts,
    )
}

/// High-drama vocal deliveries that always receive at least this intensity floor so ElevenLabs
/// `eleven_v3` uses Creative stability (`0.0`).
const HIGH_DRAMA_DELIVERY_INTENSITY_FLOOR: u8 = 65;

/// Strips inline `[v3_audio_tags]` from `primary`, falling back to stripped `performance` when empty.
#[must_use]
fn clean_display_text(primary: &str, performance: Option<&str>) -> String {
    let stripped = strip_v3_audio_tags(primary);
    if stripped.is_empty() {
        performance.map(strip_v3_audio_tags).unwrap_or_default()
    } else {
        stripped
    }
}

/// Builds a [`VoiceExpression`] from `delivery` and an optional intensity level.
#[must_use]
fn voice_expression_for(delivery: VoiceDelivery, intensity: Option<u8>) -> VoiceExpression {
    match intensity {
        Some(level) => VoiceExpression::with_intensity(delivery, level),
        None => VoiceExpression::from_delivery(delivery),
    }
}

/// Resolves `(clean_display_line, tts_text, voice_expression)` for an NPC line.
///
/// Guarantees `clean_display_line` never contains inline `[v3_audio_tags]`. When expressive TTS is
/// enabled, lifts flat `Neutral` requests using the NPC's live [`EmotionalState`] and weaves
/// `spoken_performance` (or the emotion's suggested v3 cue) into `tts_text`.
#[must_use]
pub(crate) fn resolve_npc_tts_expression(
    clean_line: &str,
    spoken_performance: Option<&str>,
    requested_delivery: VoiceDelivery,
    emotional_state: Option<&EmotionalState>,
    expressive_tts_enabled: bool,
) -> (String, String, VoiceExpression) {
    let clean_display_line = clean_display_text(clean_line, spoken_performance);
    if !expressive_tts_enabled {
        return (
            clean_display_line.clone(),
            clean_display_line,
            VoiceExpression::from_delivery(VoiceDelivery::Neutral),
        );
    }

    let effective_delivery = if requested_delivery.is_expressive() {
        requested_delivery
    } else if let Some(state) = emotional_state
        && state.primary_emotion != EmotionalTone::Calm
    {
        VoiceDelivery::from_key(state.primary_emotion.default_delivery_key())
            .unwrap_or(VoiceDelivery::Neutral)
    } else {
        VoiceDelivery::Neutral
    };

    let base_intensity = emotional_state.map(|state| state.intensity);
    // Use ElevenLabs v3 Creative stability (`>= 60`) for ALL expressive deliveries (not just
    // shout/angry/whisper) so weary, hushed, warm, sarcastic, suspicious, and excited NPC lines
    // sound genuinely acted rather than flat/monotonic.
    let intensity = if effective_delivery.is_expressive() {
        Some(
            base_intensity
                .unwrap_or(HIGH_DRAMA_DELIVERY_INTENSITY_FLOOR)
                .max(HIGH_DRAMA_DELIVERY_INTENSITY_FLOOR),
        )
    } else {
        base_intensity
    };

    let tts_text = if let Some(perf) = trimmed_non_empty(spoken_performance) {
        perf.to_owned()
    } else if let Some(state) = emotional_state
        && let Some(cue) = state
            .primary_emotion
            .suggested_v3_cue(intensity.unwrap_or(state.intensity))
        && !has_v3_audio_tags(&clean_display_line)
        && !clean_display_line.is_empty()
    {
        format!("{cue} {clean_display_line}")
    } else {
        clean_display_line.clone()
    };

    let expression = voice_expression_for(effective_delivery, intensity);
    (clean_display_line, tts_text, expression)
}

/// Resolves `(clean_display_narration, tts_text, voice_expression)` for Storyteller narration.
///
/// Guarantees `clean_display_narration` never contains inline `[v3_audio_tags]`. When expressive
/// TTS is enabled, chooses an expressive delivery from `requested_delivery` or `mood` so
/// Storyteller narration is atmospheric instead of flat.
#[must_use]
pub(crate) fn resolve_narration_tts_expression(
    narration: &str,
    narration_performance: Option<&str>,
    requested_delivery: Option<VoiceDelivery>,
    mood: MusicMood,
    expressive_tts_enabled: bool,
) -> (String, String, VoiceExpression) {
    let clean_display_narration = clean_display_text(narration, narration_performance);
    if !expressive_tts_enabled {
        return (
            clean_display_narration.clone(),
            clean_display_narration,
            VoiceExpression::from_delivery(VoiceDelivery::Neutral),
        );
    }

    let mood_delivery = match mood {
        MusicMood::Calm | MusicMood::Victory => VoiceDelivery::Warm,
        MusicMood::Exploration | MusicMood::Mystery => VoiceDelivery::Hushed,
        MusicMood::Tension | MusicMood::Danger | MusicMood::CombatStart => VoiceDelivery::Urgent,
    };
    let effective_delivery = requested_delivery
        .filter(|delivery| delivery.is_expressive())
        .unwrap_or(mood_delivery);

    let intensity = match mood {
        MusicMood::CombatStart | MusicMood::Danger => Some(70),
        MusicMood::Tension => Some(60),
        MusicMood::Calm | MusicMood::Exploration | MusicMood::Mystery | MusicMood::Victory => None,
    };

    let tts_text = narration_performance
        .map(str::trim)
        .filter(|s| {
            let mut depth = 0usize;
            s.chars().any(|ch| match ch {
                '[' => {
                    depth += 1;
                    false
                }
                ']' if depth > 0 => {
                    depth -= 1;
                    false
                }
                _ if depth == 0 => !ch.is_whitespace(),
                _ => false,
            })
        })
        .map_or_else(|| clean_display_narration.clone(), str::to_owned);

    let expression = voice_expression_for(effective_delivery, intensity);
    (clean_display_narration, tts_text, expression)
}
