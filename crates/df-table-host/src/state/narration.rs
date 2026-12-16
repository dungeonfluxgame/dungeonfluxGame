//! DM narration dwell scheduling, audio clip completion handling, and camera/strip rest timers.

use std::sync::{Arc, PoisonError};
use std::time::Duration;

use super::app::AppState;
use crate::cast::routes::SpeakerRest;

impl AppState {
    /// The pending pull-back of the camera after the last spoken line.
    pub(crate) fn speaker_rest(&self) -> &SpeakerRest {
        &self.speaker_rest
    }

    /// The pending clearing of the dungeon master's box after its last line.
    pub(crate) fn narration_rest(&self) -> &SpeakerRest {
        &self.narration_rest
    }

    /// How long the DM narration box dwells after the DM finishes speaking (5 s).
    pub(crate) const DM_DONE_DWELL: Duration = Duration::from_secs(5);
    /// How long the DM narration box dwells when another character starts speaking (2 s).
    pub(crate) const DM_SPEAKER_DWELL: Duration = Duration::from_secs(2);
    /// Encoded bitrate of `SpeechOutputFormat::Mp3At22050Hz32Kbps` in bytes per second.
    pub(crate) const VOICE_CLIP_BYTES_PER_SEC: u64 = 4_000;

    /// Estimates spoken MP3 duration from `clip_bytes` at 32 kbps (`4_000` bytes/sec).
    pub(crate) fn estimated_audio_duration(clip_bytes: u64) -> Duration {
        let millis = clip_bytes
            .saturating_mul(1_000)
            .div_ceil(Self::VOICE_CLIP_BYTES_PER_SEC);
        Duration::from_millis(millis)
    }

    /// Scales a 1.0x narration reading/dwell duration when TTS runs faster than 1.0x
    /// (`DF_TTS_SPEED > 1.0`), leaving durations unchanged for `<= 1.0` or non-finite speeds.
    pub(crate) fn scale_duration_for_tts_speed(duration: Duration, speed: f32) -> Duration {
        if !speed.is_finite() || speed <= 1.0 {
            return duration;
        }
        let scale = (f64::from(speed) * 1_000.0).round() / 1_000.0;
        if !scale.is_finite() || scale <= 1.0 {
            return duration;
        }
        duration.div_f64(scale)
    }

    /// Computes the DM narration fallback dwell floor: at least `fallback` (reading time), and
    /// when a voice clip of `clip_bytes` is attached, at least `estimated_audio_duration +
    /// DM_DONE_DWELL` so TV subtitles remain visible for the full spoken clip.
    pub(crate) fn narration_dwell_for_clip(
        fallback: Duration,
        clip_bytes: Option<u64>,
    ) -> Duration {
        match clip_bytes {
            Some(bytes) if bytes > 0 => fallback
                .max(Self::estimated_audio_duration(bytes).saturating_add(Self::DM_DONE_DWELL)),
            _ => fallback,
        }
    }

    /// Computes the DM narration dwell floor for a voiced clip generated at `tts_speed`, scaling
    /// the 1.0x reading-time `fallback` down when `tts_speed > 1.0` while preserving the encoded
    /// MP3 audio duration floor (`estimated_audio_duration + DM_DONE_DWELL`).
    pub(crate) fn scaled_narration_dwell_for_clip(
        fallback: Duration,
        clip_bytes: Option<u64>,
        tts_speed: f32,
    ) -> Duration {
        let scaled_fallback = Self::scale_duration_for_tts_speed(fallback, tts_speed);
        Self::narration_dwell_for_clip(scaled_fallback, clip_bytes)
    }

    /// Schedules clearing the DM narration box after `fallback` (reading-time ceiling) and tracks
    /// `clip` so [`Self::on_dm_clip_ended`] switches to [`Self::DM_DONE_DWELL`] (5 s) as soon as
    /// the DM's TTS clip finishes playing on `/tv`. When `clip` names a stored media file, its
    /// byte length extends the fallback ceiling to cover the entire spoken audio clip.
    pub(crate) fn schedule_dm_narration_clear(
        self: &Arc<Self>,
        clip: Option<String>,
        fallback: Duration,
    ) {
        let clip_bytes = clip.as_deref().and_then(|name| {
            let path = crate::media_library::media_directory(self.playground().files()).join(name);
            std::fs::metadata(path).ok().map(|meta| meta.len())
        });
        self.schedule_dm_narration_clear_with_bytes(clip, clip_bytes, fallback);
    }

    /// Schedules clearing the DM narration box using an explicit `clip_bytes` length (avoiding a
    /// filesystem stat when the caller already has `Voiced::Played { bytes, .. }`), cancelling any
    /// prior clear timer first.
    pub(crate) fn schedule_dm_narration_clear_with_bytes(
        self: &Arc<Self>,
        clip: Option<String>,
        clip_bytes: Option<u64>,
        fallback: Duration,
    ) {
        self.narration_rest.cancel();
        let dwell = if clip.is_some() {
            let speed = df_providers::NativeSpeechProvider::configured_tts_speed();
            Self::scaled_narration_dwell_for_clip(fallback, clip_bytes, speed)
        } else {
            Self::narration_dwell_for_clip(fallback, clip_bytes)
        };
        *self
            .dm_voice_clip
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = clip;
        self.arm_narration_clear(dwell);
    }

    /// Called when `/tv` reports that `media` finished playing. If it matches the active DM voice
    /// clip, dwells the DM narration box for [`Self::DM_DONE_DWELL`] (5 s) and then clears it.
    pub(crate) fn on_dm_clip_ended(self: &Arc<Self>, media: &str) {
        let matched = {
            let mut active = self
                .dm_voice_clip
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if active.as_deref() == Some(media) {
                *active = None;
                true
            } else {
                false
            }
        };
        if matched {
            self.record_line(format!(
                "PERSONA narration_dwell media={media} dwell_ms={} reason=dm_done",
                Self::DM_DONE_DWELL.as_millis()
            ));
            self.arm_narration_clear(Self::DM_DONE_DWELL);
        }
    }

    /// Called when another character speaks: if the DM narration box is currently onscreen,
    /// shortens its remaining dwell to [`Self::DM_SPEAKER_DWELL`] (2 s).
    pub(crate) fn on_character_speaking(self: &Arc<Self>) {
        if !matches!(
            self.playground().snapshot().scene.narration,
            df_playground::overlay::Edit::Set(_)
        ) {
            return;
        }
        *self
            .dm_voice_clip
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        self.record_line(format!(
            "PERSONA narration_dwell dwell_ms={} reason=character_speaking",
            Self::DM_SPEAKER_DWELL.as_millis()
        ));
        self.arm_narration_clear(Self::DM_SPEAKER_DWELL);
    }

    fn arm_narration_clear(self: &Arc<Self>, dwell: Duration) {
        let armed_narration = self.playground().snapshot().scene.narration.clone();
        let app = Arc::downgrade(self);
        self.narration_rest.keep(tokio::spawn(async move {
            tokio::time::sleep(dwell).await;
            if let Some(app) = app.upgrade() {
                // Only clear if the narration box still holds the exact line that armed this timer;
                // never wipe a newer player or NPC caption that arrived in the meantime.
                if app.playground().snapshot().scene.narration == armed_narration {
                    let _ = crate::playground::apply_scene_changes(
                        &app,
                        vec![df_playground::scene::SceneChange::ClearNarration {}],
                    )
                    .await;
                }
            }
        }));
    }

    pub(crate) fn party_strip_rest(&self) -> &SpeakerRest {
        &self.party_strip_rest
    }
}
