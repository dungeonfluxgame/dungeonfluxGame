use web_sys::{AudioBuffer, AudioBufferSourceNode, AudioScheduledSourceNode, GainNode};

use super::loader::Loaded;
use super::session::{decibels, dropped, log_entry, now_page_ms};
use super::{BattleAudio, start_into};
use crate::audio::Bus;
use crate::audio_levels::{
    MUSIC_LUFS, NARRATION_DUCK, NARRATION_LUFS, integrated_loudness, matched_gain_db,
};
use crate::audio_music::percussion::Pulse;
use crate::audio_music::{MusicAction, stinger_rank};
use crate::dice_moment::outcome_at;
use crate::wire::{AudioMix, AudioVerb, NarrationView};

/// How far the music cue goes down under a stinger, for the stinger's length (-12 dB): one piece
/// of music is heard at a time.
const STINGER_DUCK: [(Bus, f32); 1] = [(Bus::Music, 0.25)];
/// The music table's stinger for the battle's start (`music.json`), held for the opening's
/// call for initiative.
const BATTLE_START_STINGER: &str = "battle_start";

/// A playing music cue.
pub(super) struct MusicVoice {
    pub(super) track: String,
    pub(super) source: AudioBufferSourceNode,
    pub(super) gain: GainNode,
    pub(super) pulse: Option<Pulse>,
}

/// A pending music start uses the same suspendable audio clock as the score.
pub(super) struct WaitingStart {
    pub(super) action: MusicAction,
    pub(super) asked_ms: f64,
}

impl BattleAudio {
    /// Whether the dice that decide feed event `seq` have landed on the effects' clock: a music
    /// cue or stinger marking it waits for them, as a fall's sound does.
    fn decided(&self, seq: u64) -> bool {
        outcome_at(&self.reveals, seq).is_none_or(|at_ms| at_ms <= self.stage_ms)
    }

    /// Starts the music cue waiting for its track, and the stingers, once the dice that decide
    /// what they mark have landed.
    pub(super) fn play_music(&mut self, page_ms: f64) {
        if let Some(waiting) = self.music_waiting.take() {
            let MusicAction::Start {
                address, at_seq, ..
            } = &waiting.action
            else {
                return;
            };
            match self.buffer(address) {
                // A cue chosen on a hero's fall waits for the die that fells them.
                Some(_) if !self.decided(*at_seq) => self.music_waiting = Some(waiting),
                Some(Loaded::Ready(buffer)) => self.start_music(&waiting, &buffer, page_ms),
                Some(Loaded::Failed) => {
                    let entry = dropped(address, None, "music_failed", page_ms, None, 0.0);
                    self.log.entries.push(entry);
                }
                _ => self.music_waiting = Some(waiting),
            }
        }
        let mut stingers = std::mem::take(&mut self.stingers_waiting);
        // The most important first: of one moment's stingers, it alone sounds.
        stingers.sort_by_key(|stinger| {
            std::cmp::Reverse(waiting_kind(stinger).map_or(0, stinger_rank))
        });
        for stinger in stingers {
            let MusicAction::Stinger {
                kind,
                track,
                address,
                gain,
                duck_ms,
                at_seq,
            } = &stinger
            else {
                continue;
            };
            match self.buffer(address) {
                Some(_) if !self.decided(*at_seq) => self.stingers_waiting.push(stinger),
                Some(_) if self.battle_start_held && kind == BATTLE_START_STINGER => {
                    self.stingers_waiting.push(stinger);
                }
                Some(Loaded::Ready(buffer)) => {
                    let waiting = self.stingers_waiting.iter().filter_map(waiting_kind);
                    if !self.moments.admit(kind, page_ms, waiting) {
                        let entry = dropped(track, None, "stinger_moment", page_ms, None, 0.0);
                        self.log.entries.push(entry);
                        continue;
                    }
                    let gain_db = level_db(*gain) + self.music_match_db(address, &buffer);
                    let Some(graph) = &self.graph else {
                        return;
                    };
                    let Some((volume, _)) = graph.buses.get(&Bus::Music) else {
                        continue;
                    };
                    let started =
                        start_into(graph, &buffer, volume, decibels(gain_db), 0.0, 1.0, 0.0);
                    if started.is_some() {
                        let length_ms = buffer.duration() * 1000.0;
                        let mut entry = log_entry(AudioVerb::Play, track, None, "stinger", page_ms);
                        entry.duration_ms = length_ms;
                        self.heard_on(&mut entry, Bus::Music, gain_db);
                        self.log.entries.push(entry);
                        let hold_ms = f64::from(*duck_ms).max(length_ms);
                        self.duck(hold_ms, kind, None, page_ms, &STINGER_DUCK);
                    }
                }
                Some(Loaded::Failed) => {
                    let entry = dropped(track, None, "stinger_failed", page_ms, None, 0.0);
                    self.log.entries.push(entry);
                }
                _ => self.stingers_waiting.push(stinger),
            }
        }
    }

    /// Takes the DM's line `line` to play at stage time `now_ms`, once: the page hands it over
    /// when its dice have landed (`app`), and a line whose clip is already over is not played.
    pub fn narrate(&mut self, line: &NarrationView, now_ms: f64) {
        if !self.narration.take(line.number) {
            return;
        }
        if line.age_ms < u64::from(line.duration_ms) {
            self.narration_waiting = Some((line.clone(), now_page_ms()));
        } else {
            let mut entry = dropped(&line.clip, None, "stale_narration", now_ms, None, 0.0);
            entry.duration_ms = line.age_ms as f64;
            self.log.entries.push(entry);
        }
    }

    /// Plays the DM's line waiting for its clip on the voice bus, the music and the ambience
    /// ducked under it for its length; the clip is let go once started.
    pub(super) fn play_narration(&mut self, page_ms: f64) {
        let Some((line, arrived_ms)) = self.narration_waiting.take() else {
            return;
        };
        // A line whose clip would already be over (the sound was off, the clip slow) is dropped.
        let late_ms = line.age_ms as f64 + (page_ms - arrived_ms);
        if late_ms >= f64::from(line.duration_ms) {
            let mut entry = dropped(&line.clip, None, "late_narration", page_ms, None, 0.0);
            entry.duration_ms = late_ms;
            self.log.entries.push(entry);
            return;
        }
        match self.buffer(&line.address) {
            Some(Loaded::Ready(buffer)) => {
                let gain_db = matched_gain_db(loudness(&buffer), NARRATION_LUFS) as f32;
                let Some(graph) = &self.graph else {
                    return;
                };
                let Some((volume, _)) = graph.buses.get(&Bus::Voice) else {
                    return;
                };
                let gain = decibels(gain_db);
                if start_into(graph, &buffer, volume, gain, 0.0, 1.0, 0.0).is_some() {
                    let mut entry =
                        log_entry(AudioVerb::Play, &line.clip, None, "narration", page_ms);
                    entry.duration_ms = buffer.duration() * 1000.0;
                    self.heard_on(&mut entry, Bus::Voice, gain_db);
                    self.log.entries.push(entry);
                    let hold_ms = buffer.duration() * 1000.0;
                    self.duck(hold_ms, &line.clip, None, page_ms, &NARRATION_DUCK);
                }
                self.evict_buffer(&line.address);
            }
            Some(Loaded::Failed) => {
                let entry = dropped(&line.clip, None, "narration_failed", page_ms, None, 0.0);
                self.log.entries.push(entry);
                self.evict_buffer(&line.address);
            }
            _ => self.narration_waiting = Some((line, arrived_ms)),
        }
    }

    pub(super) fn audio_time_ms(&self) -> f64 {
        self.context
            .borrow()
            .as_ref()
            .map_or(0., |ctx| ctx.current_time() * 1000.)
    }

    fn start_music(&mut self, waiting: &WaitingStart, buffer: &AudioBuffer, page_ms: f64) {
        let MusicAction::Start {
            track,
            address,
            position_ms,
            loop_ms,
            looping,
            crossfade_ms,
            gain,
            ..
        } = &waiting.action
        else {
            return;
        };
        let length_ms = if *loop_ms > 0 {
            f64::from(*loop_ms).min(buffer.duration() * 1000.0)
        } else {
            buffer.duration() * 1000.0
        };
        let waited_ms = (self.audio_time_ms() - waiting.asked_ms).max(0.);
        let mut into_ms = *position_ms as f64 + waited_ms;
        if *looping && length_ms > 0.0 {
            into_ms %= length_ms;
        } else if into_ms >= length_ms {
            let entry = dropped(track, None, "music_over", page_ms, None, 0.0);
            self.log.entries.push(entry);
            return;
        }
        let fade_s = f64::from(*crossfade_ms) / 1000.0;
        let gain_db = level_db(*gain) + self.music_match_db(address, buffer);
        self.stop_music(*crossfade_ms, page_ms);
        let Some(graph) = &self.graph else {
            return;
        };
        let start_s = graph.context.current_time();
        let Some((source, voice_gain)) = graph
            .input(Bus::Music)
            .and_then(|input| start_into(graph, buffer, input, 0.0, into_ms / 1000.0, 1.0, 0.0))
        else {
            return;
        };
        source.set_loop(*looping);
        if *loop_ms > 0 {
            source.set_loop_end(length_ms / 1000.0);
        }
        let now_s = graph.context.current_time();
        let _ = voice_gain.gain().set_value_at_time(0.0, now_s);
        let _ = voice_gain
            .gain()
            .linear_ramp_to_value_at_time(decibels(gain_db), now_s + fade_s.max(0.05));
        self.music_voice = Some(MusicVoice {
            track: track.clone(),
            source,
            gain: voice_gain,
            pulse: Pulse::for_track(
                *looping,
                *loop_ms,
                length_ms / 1000.,
                start_s,
                into_ms / 1000.,
            ),
        });
        let mut entry = log_entry(AudioVerb::Play, track, None, "music", page_ms);
        entry.duration_ms = f64::from(*crossfade_ms);
        self.heard_on(&mut entry, Bus::Music, gain_db);
        self.log.entries.push(entry);
    }

    pub(super) fn stop_music(&mut self, crossfade_ms: u32, page_ms: f64) {
        let (Some(voice), Some(graph)) = (self.music_voice.take(), &self.graph) else {
            return;
        };
        let now_s = graph.context.current_time();
        let fade_s = (f64::from(crossfade_ms) / 1000.0).max(0.05);
        let gain = voice.gain.gain();
        let _ = gain.cancel_scheduled_values(now_s);
        let _ = gain.set_value_at_time(gain.value(), now_s);
        let _ = gain.linear_ramp_to_value_at_time(0.0, now_s + fade_s);
        let _ = AudioScheduledSourceNode::stop_with_when(&voice.source, now_s + fade_s);
        let mut entry = log_entry(AudioVerb::Stop, &voice.track, None, "music", page_ms);
        entry.duration_ms = f64::from(crossfade_ms);
        entry.bus = Some(Bus::Music);
        self.log.entries.push(entry);
    }

    /// The gain that brings music file `address` (decoded as `buffer`) to [`MUSIC_LUFS`], in dB,
    /// measured the first time it plays.
    fn music_match_db(&mut self, address: &str, buffer: &AudioBuffer) -> f32 {
        let match_db = *self
            .music_match_db
            .entry(address.to_owned())
            .or_insert_with(|| matched_gain_db(loudness(buffer), MUSIC_LUFS));
        match_db as f32
    }
}

/// A linear `gain` in decibels; a silent one is the quietest a fader goes.
fn level_db(gain: f32) -> f32 {
    crate::audio_levels::decibels(gain).map_or(AudioMix::SILENT_DB, |level| level as f32)
}

/// The integrated loudness of `buffer`, in LUFS (`None` for silence, a too-short file or a
/// channel the browser would not give).
fn loudness(buffer: &AudioBuffer) -> Option<f64> {
    let channels: Option<Vec<Vec<f32>>> = (0..buffer.number_of_channels())
        .map(|channel| buffer.get_channel_data(channel).ok())
        .collect();
    integrated_loudness(&channels?, buffer.sample_rate())
}

/// The kind of a music stinger waiting to sound.
pub(super) fn waiting_kind(action: &MusicAction) -> Option<&str> {
    match action {
        MusicAction::Stinger { kind, .. } => Some(kind),
        _ => None,
    }
}
