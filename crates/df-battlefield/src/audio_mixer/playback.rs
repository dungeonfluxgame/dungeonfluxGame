use web_sys::{AudioContextState, AudioScheduledSourceNode};

use super::BattleAudio;
use super::graph::{BED_FADE_S, Voice, start_bed, start_voice};
use super::loader::Loaded;
use super::music::waiting_kind;
use super::session::{decibels, dropped, log_entry, now_page_ms};
use crate::audio::Bus;
use crate::audio_cues::{Anchor, Play};
use crate::dice_moment::DiceCue;
use crate::dropped_gear::Material;
use crate::wire::{AudioVerb, audio_file_address};

/// Sounds due this far ahead of the stage's clock are scheduled now, on the audio clock, so a
/// strike lands on its frame rather than a frame late, in milliseconds.
pub(super) const AHEAD_MS: f64 = 88.0;
/// A sound tied to a picture that would start this far after its frame is dropped rather than
/// heard out of step (a walk read late, a page that was hidden), in milliseconds.
const MOST_LATE_MS: f64 = 150.0;
/// How far the buses go down under a big moment (a `ducks` sound), as a share of their level:
/// the ambience far (-12 dB), the music less (-8 dB).
const BIG_DUCK: [(Bus, f32); 2] = [(Bus::Ambience, 0.25), (Bus::Music, 0.4)];
/// The roll and number each make brief room in the music without silencing the courtyard.
const DICE_DUCK: [(Bus, f32); 2] = [(Bus::Ambience, 0.73), (Bus::Music, 0.68)];
/// How far the ambience goes down under every other effect but a footstep (-4.4 dB).
const BLOW_DUCK: [(Bus, f32); 1] = [(Bus::Ambience, 0.6)];
/// How long a sound's duck, a blow's and a dice moment's hold, in milliseconds.
const DUCK_HOLD_MS: f64 = 700.0;
const BLOW_HOLD_MS: f64 = 450.0;
const DICE_HOLD_MS: f64 = 460.0;
/// How wide sources spread across the stereo field, as a share of a hard pan.
const PAN_WIDTH: f32 = 0.75;

impl BattleAudio {
    /// Keep regular dice under the action. A natural 20 or 1 still gets its stinger.
    pub fn dice(&mut self, cues: &[(u64, DiceCue)], page_ms: f64, bounce: Option<(u64, f32, f32)>) {
        if self.paused || (cues.is_empty() && bounce.is_none()) {
            return;
        }
        let plays: Vec<Play> = match self.director.borrow_mut().as_mut() {
            Some(director) => cues
                .iter()
                .filter(|(_, cue)| !matches!(cue, DiceCue::Breath | DiceCue::Reveal))
                .map(|(seq, cue)| {
                    let mut play = director.dice(*seq, *cue, self.stage_ms);
                    if *cue == DiceCue::Throw {
                        play.sound = "felt_roll".into();
                        play.cause = "roll";
                        play.gain_db = -12.;
                    } else {
                        play.gain_db -= 4.;
                    }
                    play
                })
                .collect(),
            None => return,
        };
        let running = self
            .graph
            .as_ref()
            .is_some_and(|graph| graph.context.state() == AudioContextState::Running);
        if !running {
            return;
        }
        let in_the_middle = |anchor: &Anchor| match anchor {
            Anchor::Pan(pan) => Some(*pan),
            _ => None,
        };
        for play in plays {
            self.play(&play, self.stage_ms, page_ms, &in_the_middle);
        }
        if let Some((seq, pan, strength)) = bounce {
            let play = Play {
                sound: "felt_tap".into(),
                at_ms: self.stage_ms,
                anchor: Anchor::Pan(pan * 0.62),
                gain_db: -21. + 6. * strength,
                seq: Some(seq),
                cause: "bounce",
                visual: true,
            };
            self.play(&play, self.stage_ms, page_ms, &in_the_middle);
        }
    }

    /// Plays `play` from the library, scheduled for its moment on the audio clock.
    pub(super) fn play(
        &mut self,
        play: &Play,
        stage_ms: f64,
        page_ms: f64,
        pan_of: &dyn Fn(&Anchor) -> Option<f32>,
    ) {
        let material = Material::from_sound(&play.sound);
        use crate::dice_sound::Felt;
        let felt = match play.sound.as_str() {
            "felt_roll" => Some(Felt::Roll),
            "felt_tap" => Some(Felt::Tap),
            _ => None,
        };
        let sound = if material.is_some() || felt.is_some() {
            crate::audio::Sound {
                category: crate::audio::Category::Sfx,
                files: Vec::new(),
                gain_db: 0.,
                pitch_jitter: 0.065,
                ducks: false,
            }
        } else {
            let Some(sound) = self
                .director
                .borrow()
                .as_ref()
                .and_then(|director| director.manifest().sounds.get(&play.sound).cloned())
            else {
                return;
            };
            sound
        };
        let stinger = self.director.borrow().as_ref().and_then(|director| {
            let manifest = director.manifest();
            if play.sound == manifest.dice.fumble {
                Some("fumble")
            } else if play.sound == manifest.dice.critical || play.sound == manifest.events.critical
            {
                Some("critical")
            } else {
                None
            }
        });
        if let Some(kind) = stinger {
            let waiting = self.stingers_waiting.iter().filter_map(waiting_kind);
            if !self.moments.admit(kind, page_ms, waiting) {
                let entry = dropped(&play.sound, play.seq, "stinger_moment", page_ms, None, 0.0);
                self.log.entries.push(entry);
                return;
            }
        }
        let pan = pan_of(&play.anchor).unwrap_or(0.0) * PAN_WIDTH;
        let visual_ms = play.visual.then_some(page_ms + (play.at_ms - stage_ms));
        let buffer = if let Some(kind) = felt {
            let variant = (play.seq.unwrap_or(0) % 4) as u32;
            let key = (kind, variant);
            if let Some(buffer) = self.felt.get(&key) {
                Some(buffer.clone())
            } else {
                let samples = kind.samples(variant);
                let buffer = self
                    .graph
                    .as_ref()
                    .and_then(|g| {
                        g.context
                            .create_buffer(1, samples.len() as u32, crate::dice_sound::RATE as f32)
                            .ok()
                    })
                    .filter(|buffer| buffer.copy_to_channel(&samples, 0).is_ok());
                if let Some(b) = &buffer {
                    self.felt.insert(key, b.clone());
                }
                buffer
            }
        } else if let Some(material) = material {
            self.drop_buffer(material)
        } else {
            let variant = self
                .variants
                .pick(&play.sound, sound.files.len(), &mut self.shuffle);
            let Some(file) = sound.files.get(variant) else {
                return;
            };
            match self.buffer(&audio_file_address(file)) {
                Some(Loaded::Ready(buffer)) => Some(buffer),
                _ => None,
            }
        };
        let Some(buffer) = buffer else {
            let entry = dropped(&play.sound, play.seq, "not_loaded", page_ms, visual_ms, pan);
            self.log.entries.push(entry);
            return;
        };
        let Some((latency_ms, clock_s)) = self
            .graph
            .as_ref()
            .map(|graph| (graph.latency_s() * 1000.0, graph.context.current_time()))
        else {
            return;
        };
        // A softer secondary contact excites a smaller, brighter patch.
        let rebound = if material.is_some() {
            ((-play.gain_db - 4.) / 18.).clamp(0., 1.) * 0.16
        } else {
            0.
        };
        let rate = 1.0
            + rebound
            + self
                .shuffle
                .between(-sound.pitch_jitter, sound.pitch_jitter);
        let length_ms = buffer.duration() * 1000.0 / f64::from(rate);
        // Discard stale background cues when a spectator enables sound mid-fight, but preserve
        // combat-critical beats (strikes, criticals, deaths) with -3 dB trim if a stall occurs.
        let critical_beat = matches!(play.cause, "strike" | "critical" | "died" | "down");
        let max_late = if critical_beat {
            1500.0
        } else if play.visual {
            MOST_LATE_MS
        } else {
            420.0
        };
        let late_by = stage_ms - play.at_ms;
        if late_by > max_late {
            let entry = dropped(&play.sound, play.seq, "late", page_ms, visual_ms, pan);
            self.log.entries.push(entry);
            return;
        }
        let late_trim_db = if critical_beat && late_by > 420.0 {
            -3.0
        } else {
            0.0
        };
        // Calibrated visual presentation offset (~40 ms): WebGPU + compositor lag stage_ms
        // slightly while MediaStreamAudioDestinationNode delivers WebAudio immediately.
        const VISUAL_PRESENT_OFFSET_MS: f64 = 40.0;
        let delay_ms = (play.at_ms - stage_ms).max(0.0);
        let mut lead_ms = if play.visual {
            delay_ms + VISUAL_PRESENT_OFFSET_MS
        } else {
            (delay_ms - latency_ms).max(0.0)
        };
        let mut heard_ms = page_ms + lead_ms + if play.visual { 0.0 } else { latency_ms };
        let bus = sound.category.bus();
        let admit_res = if critical_beat {
            let mut res = self
                .limit
                .admit_priority(bus, &play.sound, heard_ms, heard_ms + length_ms);
            for _ in 0..2 {
                if !matches!(res, Err(crate::audio_cues::DropReason::TooSoon)) {
                    break;
                }
                // Multi-kill stagger: offset duplicate death/fall cues by 110 ms per collision.
                lead_ms += 110.0;
                heard_ms += 110.0;
                res = self
                    .limit
                    .admit_priority(bus, &play.sound, heard_ms, heard_ms + length_ms);
            }
            res
        } else if play.cause == "pain" {
            // Cross-family AoE stagger with natural jitter (55-105 ms): compare raw arrival
            // against burst origin, and advance monotonically past the previous scheduled cue.
            let raw_heard_ms = heard_ms;
            let in_burst = self
                .last_pain_burst_ms
                .is_some_and(|origin| (raw_heard_ms - origin).abs() <= 450.0);
            if in_burst
                && let Some(prev_sched) = self.last_pain_scheduled_ms
            {
                let gap = f64::from(self.shuffle.between(55.0, 105.0));
                if heard_ms < prev_sched + gap {
                    let bump = (prev_sched + gap) - heard_ms;
                    lead_ms += bump;
                    heard_ms += bump;
                }
            }
            let mut res = self
                .limit
                .admit(bus, &play.sound, heard_ms, heard_ms + length_ms);
            for _ in 0..3 {
                if !matches!(res, Err(crate::audio_cues::DropReason::TooSoon)) {
                    break;
                }
                let gap = f64::from(self.shuffle.between(55.0, 105.0));
                lead_ms += gap;
                heard_ms += gap;
                res = self
                    .limit
                    .admit(bus, &play.sound, heard_ms, heard_ms + length_ms);
            }
            if res.is_ok() {
                if !in_burst {
                    self.last_pain_burst_ms = Some(raw_heard_ms);
                }
                self.last_pain_scheduled_ms = Some(
                    self.last_pain_scheduled_ms
                        .filter(|_| in_burst)
                        .map_or(heard_ms, |prev| prev.max(heard_ms)),
                );
            }
            res
        } else {
            self.limit
                .admit(bus, &play.sound, heard_ms, heard_ms + length_ms)
        };
        if let Err(reason) = admit_res {
            let entry = dropped(
                &play.sound,
                play.seq,
                reason.key(),
                heard_ms,
                visual_ms,
                pan,
            );
            self.log.entries.push(entry);
            return;
        }
        let voice = Voice {
            gain: decibels(sound.gain_db + play.gain_db + late_trim_db),
            pan,
            rate,
            when_s: clock_s + lead_ms / 1000.0,
        };
        let started = self.graph.as_ref().and_then(|graph| {
            let layer = self.performance.contact(graph, play);
            start_voice(graph, &buffer, bus, voice, layer)
        });
        if started.is_none() {
            let entry = dropped(&play.sound, play.seq, "graph", heard_ms, visual_ms, pan);
            self.log.entries.push(entry);
            return;
        }
        let mut entry = log_entry(AudioVerb::Play, &play.sound, play.seq, play.cause, heard_ms);
        entry.visual_ms = visual_ms;
        entry.duration_ms = length_ms;
        entry.pan = pan;
        self.heard_on(&mut entry, bus, sound.gain_db + play.gain_db + late_trim_db);
        self.log.entries.push(entry);
        if play.cause == "dice" {
            self.duck(DICE_HOLD_MS, &play.sound, play.seq, heard_ms, &DICE_DUCK);
        } else if sound.ducks {
            self.duck(DUCK_HOLD_MS, &play.sound, play.seq, heard_ms, &BIG_DUCK);
        } else if matches!(play.cause, "retort" | "call") {
            self.duck(
                length_ms,
                &play.sound,
                play.seq,
                heard_ms,
                &[(Bus::Music, 0.74)],
            );
        } else if bus == Bus::Sfx
            && !matches!(
                play.cause,
                "step" | "gear" | "draw" | "flight" | "roll" | "bounce" | "weapon_drop"
            )
        {
            self.duck(BLOW_HOLD_MS, &play.sound, play.seq, heard_ms, &BLOW_DUCK);
        }
    }

    /// Starts the scene's ambience beds once their files are in, and fades out a scene's beds
    /// when the scene changes.
    pub(super) fn play_beds(&mut self) {
        if self.beds_for == self.ambience {
            return;
        }
        let Some(graph) = &self.graph else {
            return;
        };
        let now_s = graph.context.current_time();
        for (source, gain) in self.beds.drain(..) {
            let _ = gain.gain().set_target_at_time(0.0, now_s, BED_FADE_S / 3.0);
            // A refused stop only leaves a silent loop running until the page closes.
            let _ = AudioScheduledSourceNode::stop_with_when(&source, now_s + BED_FADE_S);
        }
        let beds: Vec<(String, f32, String)> = {
            let director = self.director.borrow();
            let Some(director) = director.as_ref() else {
                return;
            };
            let Some(set) = director.ambience() else {
                self.beds_for = self.ambience.clone();
                return;
            };
            set.beds
                .iter()
                .filter_map(|bed| {
                    let sound = director.manifest().sounds.get(&bed.sound)?;
                    Some((
                        bed.sound.clone(),
                        sound.gain_db + bed.gain_db,
                        sound.files.first()?.clone(),
                    ))
                })
                .collect()
        };
        let mut ready = Vec::with_capacity(beds.len());
        for (sound, gain_db, file) in &beds {
            match self.buffer(&audio_file_address(file)) {
                Some(Loaded::Ready(buffer)) => ready.push((sound.clone(), *gain_db, buffer)),
                Some(Loaded::Failed) => {}
                _ => return,
            }
        }
        let Some(graph) = &self.graph else {
            return;
        };
        let page_ms = now_page_ms();
        for (sound, gain_db, buffer) in ready {
            let offset_s = buffer.duration() * f64::from(self.shuffle.share());
            if let Some(bed) = start_bed(graph, &buffer, decibels(gain_db), offset_s) {
                self.beds.push(bed);
                let mut entry = log_entry(AudioVerb::Play, &sound, None, "ambience_bed", page_ms);
                entry.duration_ms = buffer.duration() * 1000.0;
                self.heard_on(&mut entry, Bus::Ambience, gain_db);
                self.log.entries.push(entry);
            }
        }
        self.beds_for = self.ambience.clone();
    }
}
