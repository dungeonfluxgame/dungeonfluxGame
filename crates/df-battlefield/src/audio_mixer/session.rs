use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{AudioContext, AudioContextState, Document};

use super::BattleAudio;
use super::graph::Graph;
use super::loader::{AudioLoader, load_library};
use super::music::WaitingStart;
use super::performance::Performance;
use super::playback::AHEAD_MS;
use crate::audio::Bus;
use crate::audio_cues::{Anchor, Play, Shuffle, Variants, VoiceLimit};
use crate::audio_meter::{MixerPanel, Tap};
use crate::audio_music::{MusicAction, MusicFollower, NarrationOnce, StingerMoments};
use crate::controls::ControlPanel;
use crate::fetch;
use crate::hud::element;
use crate::vfx_play::Landing;
use crate::wire::{
    AudioLogEntry, AudioLogReport, AudioMix, AudioVerb, BattleView, FeedLine, VfxLogEntry,
    audio_log_address, audio_mix_address,
};

/// The log is sent at most this often, in milliseconds.
const LOG_EVERY_MS: f64 = 500.0;
/// How fast a fader's move reaches its bus (time constant), in seconds.
const FADER_GLIDE_S: f64 = 0.03;

impl BattleAudio {
    /// The sound of `level`'s page: it starts at once where the browser lets a page play sound
    /// unasked (a TV set up for it); else a quiet note asks for any key or tap, which starts it.
    /// Also the panel's "Sound" sliders, and the sound library loading in the background.
    pub fn new(document: &Document, panel: &mut ControlPanel, level: &str) -> Option<Self> {
        let gate = element(document, "button", "sound-gate")?;
        gate.set_text_content(Some("Press any key for sound"));
        gate.set_attribute("type", "button").ok()?;
        gate.set_hidden(true);
        document.body()?.append_child(&gate).ok()?;
        let context: Rc<RefCell<Option<AudioContext>>> =
            Rc::new(RefCell::new(AudioContext::new().ok()));
        let opened = Rc::clone(&context);
        let block_resume = Rc::new(Cell::new(false));
        let pause_guard = Rc::clone(&block_resume);
        // A key or a tap resumes the context, which is what a browser that held it back allows.
        let listener = Closure::<dyn FnMut()>::new(move || {
            if pause_guard.get() {
                return;
            }
            let mut slot = opened.borrow_mut();
            if slot.is_none() {
                *slot = AudioContext::new().ok();
            }
            if let Some(context) = slot.as_ref()
                && let Ok(resumed) = context.resume()
            {
                spawn_local(async move {
                    // A refused resume leaves the context suspended; the button stays shown.
                    let _ = JsFuture::from(resumed).await;
                });
            }
        });
        let window = document.default_view();
        if let Some(window) = &window {
            for kind in ["keydown", "pointerdown"] {
                window
                    .add_event_listener_with_callback(kind, listener.as_ref().unchecked_ref())
                    .ok()?;
            }
        }
        let section = panel.section("Sound")?;
        let mixer = MixerPanel::new(document, panel, &section, &AudioMix::default())?;
        let director = Rc::new(RefCell::new(None));
        spawn_local(load_library(Rc::clone(&director)));
        Some(Self {
            level: level.to_owned(),
            gate,
            sounded: false,
            context,
            graph: None,
            director,
            loader: Rc::new(RefCell::new(AudioLoader::default())),
            preloaded: false,
            mixer,
            applied: Vec::new(),
            user_muted: false,
            mix_for: None,
            stage_ms: 0.0,
            variants: Variants::default(),
            drop_sounds: BTreeMap::new(),
            felt: BTreeMap::new(),
            limit: VoiceLimit::default(),
            last_pain_burst_ms: None,
            last_pain_scheduled_ms: None,
            shuffle: Shuffle::new(seed()),
            music: MusicFollower::default(),
            performance: Performance::default(),
            music_voice: None,
            music_waiting: None,
            stingers_waiting: Vec::new(),
            battle_start_held: false,
            moments: StingerMoments::default(),
            reveals: Vec::new(),
            narration_waiting: None,
            narration: NarrationOnce::default(),
            music_match_db: BTreeMap::new(),
            beds_for: None,
            beds: Vec::new(),
            ambience: None,
            log: AudioLogReport::default(),
            log_sent_ms: 0.0,
            paused: false,
            block_resume,
            _gate_listener: listener,
            window,
        })
    }

    /// Takes a read of the battle at `now_ms`: its new feed lines, the landings the effects
    /// staged for them, when the rolls still to land reveal (`reveals`: a fall's sounds wait for
    /// them), its scene's ambience and its music.
    pub fn read(
        &mut self,
        fresh: &[&FeedLine],
        battle: &BattleView,
        landings: &[Landing],
        reveals: &[(u64, f64)],
        now_ms: f64,
    ) {
        self.ambience = battle
            .scene
            .as_ref()
            .and_then(|scene| scene.ambience.clone());
        let scene_id = battle.scene.as_ref().map(|scene| scene.scene_id.clone());
        if self.mix_for.as_ref() != Some(&scene_id) {
            let mix = battle
                .scene
                .as_ref()
                .and_then(|scene| scene.mix)
                .unwrap_or_default();
            self.mixer.set_mix(&mix);
            self.mix_for = Some(scene_id);
        }
        if let Some(director) = self.director.borrow_mut().as_mut() {
            director.set_ambience(self.ambience.as_deref());
            director.set_landed(reveals.to_vec());
        }
        self.reveals = reveals.to_vec();
        if let Some(director) = self.director.borrow_mut().as_mut() {
            director.read(fresh, &battle.combatants, now_ms);
            director.landings(landings);
        }
        if self.performance.read(battle, reveals) {
            self.stingers_waiting.clear();
            self.music_waiting = None;
            self.moments.clear();
        }
        let actions = self.music.follow(battle.music.as_ref());
        for action in actions {
            match action {
                MusicAction::Start { .. } => {
                    self.music_waiting = Some(WaitingStart {
                        action,
                        asked_ms: self.audio_time_ms(),
                    });
                }
                MusicAction::Stop { crossfade_ms } => {
                    self.music_waiting = None;
                    self.stop_music(crossfade_ms, now_ms);
                }
                MusicAction::Stinger { .. } => self.stingers_waiting.push(action),
                MusicAction::SkipStinger { kind, age_ms } => {
                    let mut entry = dropped(&kind, None, "stale_stinger", now_ms, None, 0.0);
                    entry.duration_ms = age_ms as f64;
                    self.log.entries.push(entry);
                }
            }
        }
    }

    /// Holds the music's battle-start stinger while `held`: an opening plays and has not called
    /// for initiative yet (`IntroPlayer::before_call`), so the stinger sounds at the call, once
    /// an opening; without an opening it sounds as it comes.
    pub fn hold_battle_start(&mut self, held: bool) {
        self.battle_start_held = held;
    }

    pub fn scatter(&mut self, calls: Vec<Play>) {
        if let Some(director) = self.director.borrow_mut().as_mut() {
            director.scatter(calls);
        }
    }

    /// A walk by `id` from `started_ms` over `squares` squares, `step_ms` a square, for its
    /// footsteps.
    pub fn walk(&mut self, id: &str, started_ms: f64, squares: usize, step_ms: f64) {
        if let Some(director) = self.director.borrow_mut().as_mut() {
            director.walk(id, started_ms, squares, step_ms);
        }
    }

    pub fn plant(&mut self, id: &str, start: f64, now_ms: f64, step: crate::battle_stride::Plant) {
        if let Some(director) = self.director.borrow_mut().as_mut() {
            director.plant(id, start, now_ms, step.right, step.at);
        }
    }

    pub fn finish_steps(&mut self, id: &str, start: f64, now_ms: f64, standing: bool) {
        if let Some(director) = self.director.borrow_mut().as_mut() {
            director.finish_steps(id, start, now_ms, standing);
        }
    }

    /// Forgets the battle's waiting sounds and its DM's lines (a restarted battle).
    pub fn clear(&mut self) {
        if let Some(director) = self.director.borrow_mut().as_mut() {
            director.clear();
        }
        self.limit.clear();
        self.stingers_waiting.clear();
        self.music_waiting = None;
        self.performance.reset();
        self.reveals.clear();
        self.narration.clear();
        self.narration_waiting = None;
        self.moments.clear();
    }

    /// Availability of the audio graph at the submitted frame.
    pub fn review_state(&self) -> &'static str {
        if self.paused {
            "paused"
        } else if self
            .graph
            .as_ref()
            .is_none_or(|g| g.context.state() != AudioContextState::Running)
        {
            "locked"
        } else if self.director.borrow().is_none() {
            "loading"
        } else {
            "running"
        }
    }

    /// One frame at `stage_ms` (the effects' clock) and `page_ms`: plays the sounds of the effect
    /// `parts` that started this frame and every sound now due, placed by `pan_of`.
    pub fn frame(
        &mut self,
        stage_ms: f64,
        page_ms: f64,
        parts: &[VfxLogEntry],
        pan_of: &dyn Fn(&Anchor) -> Option<f32>,
    ) {
        self.stage_ms = stage_ms;
        if self.paused {
            return;
        }
        self.open();
        self.preload_manifest();
        self.pump_loader(page_ms);
        self.meter(page_ms);
        let running = self
            .graph
            .as_ref()
            .map(|graph| graph.context.state() == AudioContextState::Running);
        if running != Some(true) {
            self.gate.set_hidden(self.sounded);
            return;
        }
        self.sounded = true;
        self.gate.set_hidden(true);
        self.apply_gains();
        let due = {
            let mut director = self.director.borrow_mut();
            let Some(director) = director.as_mut() else {
                return;
            };
            // The asynchronous manifest may arrive after the initial battle read.
            // Attach the scene before the first bed load or the mixer may cache silence.
            director.set_ambience(self.ambience.as_deref());
            director.parts(parts);
            director.due(stage_ms, AHEAD_MS)
        };
        for play in due {
            self.play(&play, stage_ms, page_ms, pan_of);
        }
        self.play_beds();
        self.play_music(page_ms);
        if let (Some(graph), Some(voice)) = (&self.graph, &mut self.music_voice) {
            self.performance.schedule(graph, voice, stage_ms);
        }
        self.play_narration(page_ms);
        self.flush_log(page_ms);
    }

    /// Builds the graph on the page's context.
    fn open(&mut self) {
        if self.graph.is_some() {
            return;
        }
        let Some(context) = self.context.borrow().clone() else {
            return;
        };
        let Some(graph) = Graph::new(context) else {
            web_sys::console::warn_1(&"BATTLE audio graph refused".into());
            return;
        };
        self.graph = Some(graph);
        self.applied.clear();
    }

    /// The mixer's frame: its meters off the graph's taps, and a saved mix sent to the host.
    fn meter(&mut self, page_ms: f64) {
        let (taps, sample_rate): (Vec<&Tap>, f32) = match &self.graph {
            Some(graph) => (graph.taps.iter().collect(), graph.context.sample_rate()),
            None => (Vec::new(), 0.0),
        };
        self.mixer.frame(page_ms, &taps, sample_rate);
        if !self.mixer.take_save() {
            return;
        }
        let mix = self.mixer.mix();
        let Ok(body) = serde_json::to_string(&mix) else {
            return;
        };
        web_sys::console::info_1(&format!("BATTLE audio mix level={} {body}", self.level).into());
        let (address, status) = (audio_mix_address(&self.level), self.mixer.status());
        status.set_text_content(Some("Saving…"));
        spawn_local(async move {
            let text = match fetch::post_text(&address, &body).await {
                Ok(()) => "Saved to the scene manifest (audio.mix).".to_owned(),
                Err(error) => format!("Not saved ({error}). The mix: {body}"),
            };
            status.set_text_content(Some(&text));
        });
    }

    /// Mutes or unmutes the master WebAudio bus immediately.
    pub fn set_muted(&mut self, muted: bool) {
        self.user_muted = muted;
        self.apply_gains();
    }

    /// Sets each bus's level to its strip's gain (fader, mute, solo) where it changed.
    fn apply_gains(&mut self) {
        let Some(graph) = &self.graph else {
            return;
        };
        let gains = self.mixer.gains();
        self.applied.resize(gains.len(), f32::NAN);
        let now_s = graph.context.current_time();
        for ((bus, raw_gain), applied) in gains.into_iter().zip(&mut self.applied) {
            let gain = if bus.is_none() && self.user_muted {
                0.0
            } else {
                raw_gain
            };
            if gain == *applied {
                continue;
            }
            *applied = gain;
            let node = match bus {
                None => &graph.master,
                Some(bus) => match graph.buses.get(&bus) {
                    Some((volume, _)) => volume,
                    None => continue,
                },
            };
            // A refused glide leaves the bus where it was until the next move.
            let _ = node.gain().set_target_at_time(gain, now_s, FADER_GLIDE_S);
        }
    }

    /// Stops every sound where it is while the battle is `paused` (the context is suspended, so
    /// a clip, the music and the beds resume exactly where they were), and starts them again.
    pub fn set_paused(&mut self, paused: bool) {
        if paused == self.paused {
            return;
        }
        self.paused = paused;
        // After unlock, an unrelated key press must not resume a paused soundtrack.
        self.block_resume.set(paused && self.sounded);
        let Some(graph) = &self.graph else {
            return;
        };
        let turned = if paused {
            graph.context.suspend()
        } else {
            graph.context.resume()
        };
        if let Ok(turned) = turned {
            spawn_local(async move {
                // A refused change leaves the sound as it was.
                let _ = JsFuture::from(turned).await;
            });
        }
    }

    /// Notes in `entry` that it plays on `bus` at `own_db` (its own gain), and its gain to the
    /// speakers: that, the bus's fader and the master's (`None` when silenced).
    pub(super) fn heard_on(&self, entry: &mut AudioLogEntry, bus: Bus, own_db: f32) {
        let gains = self.mixer.gains();
        let fader = |wanted: Option<Bus>| {
            gains
                .iter()
                .find(|(strip, _)| *strip == wanted)
                .map(|(_, gain)| *gain)
        };
        entry.bus = Some(bus);
        entry.gain_db = fader(None)
            .zip(fader(Some(bus)))
            .and_then(|(master, level)| crate::audio_levels::decibels(master * level))
            .map(|faders_db| faders_db as f32 + own_db);
    }

    /// Sends the log at most every `LOG_EVERY_MS`; a report the host does not take is dropped.
    fn flush_log(&mut self, page_ms: f64) {
        if self.log.entries.is_empty() || page_ms - self.log_sent_ms < LOG_EVERY_MS {
            return;
        }
        self.log_sent_ms = page_ms;
        let report = std::mem::take(&mut self.log);
        let Ok(body) = serde_json::to_string(&report) else {
            return;
        };
        let address = audio_log_address(&self.level);
        spawn_local(async move {
            // The fight goes on without its sound log; the host records what reaches it.
            let _ = fetch::post_text(&address, &body).await;
        });
    }
}

impl Drop for BattleAudio {
    fn drop(&mut self) {
        self.gate.remove();
        if let Some(window) = &self.window {
            for kind in ["keydown", "pointerdown"] {
                let _ = window.remove_event_listener_with_callback(
                    kind,
                    self._gate_listener.as_ref().unchecked_ref(),
                );
            }
        }
    }
}

/// A drop of `sound`: why (`cause`), when it would have been heard and where.
pub(super) fn dropped(
    sound: &str,
    seq: Option<u64>,
    cause: &str,
    at_ms: f64,
    visual_ms: Option<f64>,
    pan: f32,
) -> AudioLogEntry {
    AudioLogEntry {
        visual_ms,
        pan,
        ..log_entry(AudioVerb::Drop, sound, seq, cause, at_ms)
    }
}

pub(super) fn log_entry(
    verb: AudioVerb,
    sound: &str,
    seq: Option<u64>,
    cause: &str,
    at_ms: f64,
) -> AudioLogEntry {
    AudioLogEntry {
        verb,
        sound: sound.to_owned(),
        seq,
        cause: cause.to_owned(),
        at_ms,
        visual_ms: None,
        duration_ms: 0.0,
        pan: 0.0,
        bus: None,
        gain_db: None,
    }
}

pub(super) fn decibels(gain_db: f32) -> f32 {
    10f32.powf(gain_db / 20.0)
}

pub(super) fn now_page_ms() -> f64 {
    web_sys::window()
        .and_then(|window| window.performance())
        .map_or(0.0, |clock| clock.now())
}

/// A seed from the page's clock, so two pages do not play the same variants in step.
pub(super) fn seed() -> u64 {
    now_page_ms().to_bits()
}
