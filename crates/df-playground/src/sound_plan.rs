//! What the page should do about sound, decided from numbers and data alone: which cues are new,
//! what a change of music means, and how loud this viewer's own preferences make each sound.
//!
//! The audio module starts and stops the browser's elements; this module only says which ones. It
//! reads no clock and touches no element, so native tests cover it.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::controls::Device;
use crate::scene::{Cue, Track};

/// Maximum waiting voice narration clips held in the FIFO queue before dropping the oldest.
pub const MAXIMUM_QUEUED_VOICES: usize = 16;

/// Equal-power crossfade duration between two distinct music tracks, in milliseconds.
pub const TRACK_CROSSFADE_MS: f64 = 2_800.0;

/// Tail window before a looping track's end during which the alternate deck crossfades in, in
/// seconds.
pub const LOOP_TAIL_CROSSFADE_S: f64 = 2.5;

/// Shortest track duration eligible for dual-deck loop-tail crossfading, in seconds; shorter or
/// unknown-duration tracks fall back to native `<audio loop>`.
pub const MINIMUM_LOOP_CROSSFADE_DURATION_S: f64 = 6.0;

/// Shortest loop-tail crossfade ramp duration, in milliseconds, if the timer wakes late in the
/// tail window.
pub const MINIMUM_LOOP_CROSSFADE_MS: f64 = 250.0;

/// Background music gain multiplier while a voice narration clip is playing.
pub const DUCKED_MUSIC_FACTOR: f64 = 0.28;

/// Time to ramp background music down from full to [`DUCKED_MUSIC_FACTOR`], in milliseconds.
pub const DUCK_ATTACK_MS: f64 = 200.0;

/// Time to ramp background music back up from [`DUCKED_MUSIC_FACTOR`] to full, in milliseconds.
pub const DUCK_RELEASE_MS: f64 = 600.0;

/// Interval between browser audio-mix envelope ticks while a crossfade, duck ramp, or looping
/// music deck is active, in milliseconds.
pub const AUDIO_MIX_TICK_MS: u32 = 40;

/// The playback preferences: sound on or muted, the background music on or off, and a master
/// volume over each sound's own. The host keeps them across restarts (`Controls::audio`), so every
/// page plays by the same ones; the host still says what plays, and the page only scales or mutes
/// its own output. The music is off by default (owner, 2026-11-10): composing a track spends money.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioPrefs {
    pub sound_on: bool,
    pub music_on: bool,
    /// The master volume, 0 to 100.
    pub volume_percent: u8,
}

impl Default for AudioPrefs {
    fn default() -> Self {
        Self {
            sound_on: true,
            music_on: false,
            volume_percent: 80,
        }
    }
}

impl AudioPrefs {
    /// The browser's volume, from 0 to 1, of a sound whose own volume is `percent`: its own
    /// scaled by the master volume. Muting is the element's own switch, so the volume stays.
    pub fn volume_for(&self, percent: u8) -> f64 {
        volume_of(percent) * volume_of(self.volume_percent.min(100))
    }

    /// Whether the background music plays: sound on and music on.
    pub fn music_plays(&self) -> bool {
        self.sound_on && self.music_on
    }
}

/// The cues a page should play now, and what to remember afterwards.
#[derive(Debug, PartialEq, Eq)]
pub struct FreshCues<'a> {
    /// Cues not played yet that are meant for this device, oldest first.
    pub play: Vec<&'a Cue>,
    /// The newest cue count the page has taken in. It never goes down within one run of the host
    /// (a slow answer that was overtaken must not make a played cue fresh again); a new run of the
    /// host starts the page's count again by its boot id.
    pub seen: u64,
    /// Cues that were made while the page was away and are no longer kept, so they cannot be
    /// played.
    pub missed: u64,
}

/// The cues to play given the newest count `seen` before (`None` before the first answer: cues from
/// before the page opened are not replayed) and the `count` and `cues` the host just said.
pub fn fresh_cues(seen: Option<u64>, count: u64, cues: &[Cue], device: Device) -> FreshCues<'_> {
    let Some(seen) = seen else {
        return FreshCues {
            play: Vec::new(),
            seen: count,
            missed: 0,
        };
    };
    if count <= seen {
        return FreshCues {
            play: Vec::new(),
            seen,
            missed: 0,
        };
    }
    let kept = cues.iter().filter(|cue| cue.id > seen && cue.id <= count);
    let newer = kept.clone().count() as u64;
    FreshCues {
        play: kept.filter(|cue| cue.target.plays_on(device)).collect(),
        seen: count,
        missed: (count - seen).saturating_sub(newer),
    }
}

/// What a change of the wanted music means for the music that is playing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MusicChange {
    /// The same music is wanted as is playing.
    Keep,
    /// The same song with another volume or loop setting: change it where it plays, without
    /// starting the song again.
    Update { volume_percent: u8, looping: bool },
    /// Another song: stop what plays and start the new one (or start one when none plays).
    Replace,
    /// No music is wanted: stop what plays.
    Stop,
}

/// A song is told by its file and the screens it is for; its volume and loop setting change in
/// place.
pub fn music_change(playing: Option<&Track>, wanted: Option<&Track>) -> MusicChange {
    match (playing, wanted) {
        (None, None) => MusicChange::Keep,
        (Some(_), None) => MusicChange::Stop,
        (None, Some(_)) => MusicChange::Replace,
        (Some(playing), Some(wanted)) => {
            if playing.media != wanted.media || playing.target != wanted.target {
                MusicChange::Replace
            } else if playing.volume_percent == wanted.volume_percent
                && playing.looping == wanted.looping
            {
                MusicChange::Keep
            } else {
                MusicChange::Update {
                    volume_percent: wanted.volume_percent,
                    looping: wanted.looping,
                }
            }
        }
    }
}

/// The `data-action` of the phone's local sound mute toggle in the "more" sheet.
pub const MUTE_TOGGLE_ACTION: &str = "audio:mute-toggle";

/// Combines the host's audio preferences with the phone's local mute override so host pref polls
/// never unmute a player who muted locally.
pub fn apply_local_mute(host_prefs: AudioPrefs, locally_muted: bool) -> AudioPrefs {
    AudioPrefs {
        sound_on: host_prefs.sound_on && !locally_muted,
        ..host_prefs
    }
}

/// The browser's volume, from 0 to 1, for a percent. A percent over 100 is held at full (the
/// scene checks it before it gets here).
pub fn volume_of(percent: u8) -> f64 {
    f64::from(percent.min(crate::limits::MAXIMUM_VOLUME_PERCENT)) / 100.0
}

/// Whether `media` is a spoken TTS/narration clip (`voice-*.mp3`, etc.) that must play one at a
/// time in FIFO order instead of overlapping. Short SFX stings (such as `sting-reveal.mp3`) return
/// `false` so they play independently without blocking or being blocked by voice narration.
pub fn is_voice_cue(media: &str) -> bool {
    let name = media.rsplit('/').next().unwrap_or(media);
    name.len() > 6
        && name
            .get(..6)
            .is_some_and(|head| head.eq_ignore_ascii_case("voice-"))
}

/// One voice narration cue waiting in [`VoiceQueue`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedVoice {
    pub id: u64,
    pub media: String,
    pub volume_percent: u8,
}

/// Strict sequential FIFO queue for voice narration clips: only one clip plays at a time and the
/// next starts only when the active clip ends or fails.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VoiceQueue {
    active: Option<u64>,
    pending: VecDeque<QueuedVoice>,
}

impl VoiceQueue {
    /// Queues `voice`. Returns `Some(voice)` immediately if no voice clip is currently playing, or
    /// `None` if another clip is active (in which case `voice` waits in FIFO order).
    pub fn enqueue(&mut self, voice: QueuedVoice) -> Option<QueuedVoice> {
        if self.active == Some(voice.id) || self.pending.iter().any(|item| item.id == voice.id) {
            return None;
        }
        if self.active.is_none() {
            self.active = Some(voice.id);
            return Some(voice);
        }
        if self.pending.len() >= MAXIMUM_QUEUED_VOICES {
            self.pending.pop_front();
        }
        self.pending.push_back(voice);
        None
    }

    /// Marks the active clip `cue_id` finished (ended or failed) and returns the next waiting
    /// voice clip to start, if any. Stale completions for non-active ids are ignored.
    pub fn finish(&mut self, cue_id: u64) -> Option<QueuedVoice> {
        if self.active != Some(cue_id) {
            return None;
        }
        match self.pending.pop_front() {
            Some(next) => {
                self.active = Some(next.id);
                Some(next)
            }
            None => {
                self.active = None;
                None
            }
        }
    }

    /// Drops active and queued voice clips (called when the host restarts).
    pub fn clear(&mut self) {
        self.active = None;
        self.pending.clear();
    }

    pub fn active(&self) -> Option<u64> {
        self.active
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }
}

/// Equal-power crossfade gains `(outgoing_gain, incoming_gain)` for normalized progress in
/// `0.0..=1.0`, maintaining constant acoustic power (`out^2 + in^2 == 1.0`).
pub fn equal_power_gains(progress: f64) -> (f64, f64) {
    if !progress.is_finite() || progress >= 1.0 {
        return (0.0, 1.0);
    }
    if progress <= 0.0 {
        return (1.0, 0.0);
    }
    let angle = progress * std::f64::consts::FRAC_PI_2;
    (angle.cos(), angle.sin())
}

/// Whether a looping music track of `duration_s` seconds can use seamless dual-deck loop-tail
/// crossfading instead of a native `<audio loop>` jump.
pub fn can_crossfade_loop(duration_s: f64) -> bool {
    duration_s.is_finite() && duration_s > MINIMUM_LOOP_CROSSFADE_DURATION_S
}

/// Whether an active looping deck at `current_time_s` of `duration_s` is inside the loop-tail
/// window and should start the alternate deck at `0.0s` for an equal-power loop crossfade.
pub fn should_start_loop_crossfade(looping: bool, duration_s: f64, current_time_s: f64) -> bool {
    if !looping || !can_crossfade_loop(duration_s) || !current_time_s.is_finite() {
        return false;
    }
    let remaining_s = duration_s - current_time_s;
    remaining_s > 0.0 && remaining_s <= LOOP_TAIL_CROSSFADE_S
}

/// Duration in milliseconds for a loop-tail crossfade started at `current_time_s` of `duration_s`.
pub fn loop_crossfade_duration_ms(duration_s: f64, current_time_s: f64) -> f64 {
    let remaining_ms = if duration_s.is_finite() && current_time_s.is_finite() {
        (duration_s - current_time_s) * 1_000.0
    } else {
        LOOP_TAIL_CROSSFADE_S * 1_000.0
    };
    remaining_ms.clamp(MINIMUM_LOOP_CROSSFADE_MS, LOOP_TAIL_CROSSFADE_S * 1_000.0)
}

/// Smooth gain envelope that ducks background music while voice narration plays and releases back
/// to full volume once the voice queue becomes idle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DuckEnvelope {
    gain: f64,
    target: f64,
}

impl Default for DuckEnvelope {
    fn default() -> Self {
        Self {
            gain: 1.0,
            target: 1.0,
        }
    }
}

impl DuckEnvelope {
    pub fn gain(&self) -> f64 {
        self.gain
    }

    pub fn target(&self) -> f64 {
        self.target
    }

    pub fn is_ducked(&self) -> bool {
        self.target < 1.0
    }

    /// Sets whether voice narration is currently active (`true` ducks toward
    /// [`DUCKED_MUSIC_FACTOR`]; `false` releases toward `1.0`).
    pub fn set_voice_active(&mut self, active: bool) {
        self.target = if active { DUCKED_MUSIC_FACTOR } else { 1.0 };
    }

    /// Whether the duck gain is still ramping toward its target.
    pub fn is_ramping(&self) -> bool {
        (self.gain - self.target).abs() > 1e-6
    }

    /// Advances the duck gain by `elapsed_ms` using [`DUCK_ATTACK_MS`] when lowering and
    /// [`DUCK_RELEASE_MS`] when raising.
    pub fn step(&mut self, elapsed_ms: f64) -> f64 {
        if !elapsed_ms.is_finite() || elapsed_ms <= 0.0 || !self.is_ramping() {
            return self.gain;
        }
        let full_span = 1.0 - DUCKED_MUSIC_FACTOR;
        if self.target < self.gain {
            let delta = full_span * (elapsed_ms / DUCK_ATTACK_MS);
            self.gain = (self.gain - delta).max(self.target);
        } else {
            let delta = full_span * (elapsed_ms / DUCK_RELEASE_MS);
            self.gain = (self.gain + delta).min(self.target);
        }
        self.gain
    }
}

/// Final browser volume (`0.0..=1.0`) for a music deck: nominal scene percent scaled by master
/// preferences, live voice-duck gain, and crossfade deck gain.
pub fn effective_music_volume(
    nominal_percent: u8,
    prefs: AudioPrefs,
    duck_gain: f64,
    deck_gain: f64,
) -> f64 {
    let duck = if duck_gain.is_finite() {
        duck_gain.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let deck = if deck_gain.is_finite() {
        deck_gain.clamp(0.0, 1.0)
    } else {
        1.0
    };
    (prefs.volume_for(nominal_percent) * duck * deck).clamp(0.0, 1.0)
}
