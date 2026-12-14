//! The public tempo view drives a layer under the host's music. It is routed
//! through the cue's own gain so every fade, duck, solo and mute applies.
use std::collections::BTreeMap;

use web_sys::AudioBuffer;

use super::{Graph, MusicVoice, start_into};
use crate::audio_cues::Play;
use crate::audio_music::percussion::{Instrument, RATE_HZ, contact};
use crate::dice_moment::outcome_at;
use crate::wire::{BattleView, MusicPhase};

#[derive(Default)]
pub(super) struct Performance {
    epoch: Option<u64>,
    drive: f32,
    pending: Option<(f64, f32)>,
    // Bounded by the instrument enum. The samples survive replay and pause.
    kit: BTreeMap<Instrument, AudioBuffer>,
}

impl Performance {
    pub(super) fn reset(&mut self) {
        self.epoch = None;
        self.drive = 0.;
        self.pending = None;
    }

    /// A pending intensity change must never reveal a die result early.
    pub(super) fn read(&mut self, battle: &BattleView, reveals: &[(u64, f64)]) -> bool {
        let Some(view) = &battle.music else {
            let changed = self.epoch.is_some();
            self.reset();
            return changed;
        };
        let changed = self.epoch != Some(view.epoch);
        if changed {
            self.reset();
            self.epoch = Some(view.epoch);
        }
        let drive = match view.phase {
            MusicPhase::Calm | MusicPhase::Release => 0.,
            MusicPhase::Build | MusicPhase::Anticipation => view.intensity,
            // The peak score already carries bass drums. Leave headroom
            // for its brass and use the extra layer for rhythmic detail.
            MusicPhase::Peak => view.intensity * 0.88,
        };
        let reveal = battle
            .feed
            .last()
            .and_then(|line| outcome_at(reveals, line.seq));
        self.pending = Some((reveal.unwrap_or(0.), drive));
        changed
    }

    fn buffer(&mut self, graph: &Graph, instrument: Instrument) -> Option<AudioBuffer> {
        if let Some(ready) = self.kit.get(&instrument) {
            return Some(ready.clone());
        }
        let samples = instrument.samples();
        let buffer = graph
            .context
            .create_buffer(1, samples.len() as u32, RATE_HZ as f32)
            .ok()?;
        buffer.copy_to_channel(&samples, 0).ok()?;
        self.kit.insert(instrument, buffer.clone());
        Some(buffer)
    }

    pub(super) fn schedule(&mut self, graph: &Graph, voice: &mut MusicVoice, stage_ms: f64) {
        if let Some((at, drive)) = self.pending
            && stage_ms >= at
        {
            self.drive = drive;
            self.pending = None;
        }
        let Some(pulse) = &mut voice.pulse else {
            return;
        };
        let Some(note) = pulse.due(graph.context.current_time(), self.drive) else {
            return;
        };
        let Some(buffer) = self.buffer(graph, note.instrument) else {
            return;
        };
        // A missed ornamental note is dropped. Never retry on a later beat.
        let _played = start_into(graph, &buffer, &voice.gain, note.gain, 0., 1., note.when_s);
    }

    pub(super) fn contact(&mut self, graph: &Graph, play: &Play) -> Option<(AudioBuffer, f32)> {
        let (instrument, share) = contact(&play.sound, play.cause)?;
        Some((self.buffer(graph, instrument)?, share))
    }
}
