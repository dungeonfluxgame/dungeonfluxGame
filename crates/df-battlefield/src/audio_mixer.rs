//! The battle's sound on the TV page, through Web Audio: a mixer of buses (master, music,
//! ambience, effects, voices, cues) whose levels are the settings panel's "Sound" faders
//! (`audio_meter`, starting at the scene's `audio.mix`), the scene's ambience beds and one-shots,
//! the cues `audio_cues` hands out at their moments, and the music the host's tempo engine
//! directs (`audio_music`). The ambience ducks a little under every blow and far under a big
//! moment (a sound the manifest marks `ducks`, a dice moment, a music stinger), and the music
//! with it under a big one. Each sound takes its stereo place from where its source is on the
//! screen.
//!
//! A browser plays sound only after a person taps the page, so the page shows one "Sound on"
//! button until it may. Every sound played, stopped, ducked under or dropped is reported to the
//! host (`wire::path::AUDIO_LOG`), which records it as a `BATTLE audio` line with the moment it
//! reaches the speakers and the moment its visual starts, so the sync can be measured. A file
//! that fails to load is dropped (logged), never retried in a loop.
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use js_sys::{ArrayBuffer, Uint8Array};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    AudioBuffer, AudioBufferSourceNode, AudioContext, AudioContextState, AudioNode,
    AudioScheduledSourceNode, Document, GainNode, HtmlElement,
};

use crate::audio::{AudioManifest, Bus};
use crate::audio_cues::{Anchor, CueDirector, Play, Shuffle, Variants, VoiceLimit};
use crate::audio_meter::{MixerPanel, Tap};
use crate::audio_music::{MusicAction, MusicFollower};
use crate::controls::ControlPanel;
use crate::dice_moment::DiceCue;
use crate::fetch;
use crate::hud::element;
use crate::vfx::VfxManifest;
use crate::vfx_play::Landing;
use crate::wire::{
    AUDIO_MANIFEST_FILE, AudioLogEntry, AudioLogReport, AudioMix, AudioVerb, BattleView, FeedLine,
    VFX_MANIFEST_FILE, VfxLogEntry, audio_file_address, audio_log_address, audio_mix_address,
    vfx_file_address,
};

/// Sounds due this far ahead of the stage's clock are scheduled now, on the audio clock, so a
/// strike lands on its frame rather than a frame late, in milliseconds.
const AHEAD_MS: f64 = 60.0;
/// A sound tied to a picture that would start this far after its frame is dropped rather than
/// heard out of step (a walk read late, a page that was hidden), in milliseconds.
const MOST_LATE_MS: f64 = 150.0;
/// The log is sent at most this often, in milliseconds.
const LOG_EVERY_MS: f64 = 500.0;
/// How far the buses go down under a big moment (a `ducks` sound), as a share of their level:
/// the ambience far (-12 dB), the music less (-8 dB).
const BIG_DUCK: [(Bus, f32); 2] = [(Bus::Ambience, 0.25), (Bus::Music, 0.4)];
/// How far the buses go down under a dice moment's beat: the ambience -8 dB, the music -4 dB.
const DICE_DUCK: [(Bus, f32); 2] = [(Bus::Ambience, 0.4), (Bus::Music, 0.6)];
/// How far the ambience goes down under every other effect but a footstep (-4.4 dB).
const BLOW_DUCK: [(Bus, f32); 1] = [(Bus::Ambience, 0.6)];
/// How fast a duck goes down and comes back (time constants), and how long a sound's duck, a
/// blow's and a dice moment's hold.
const DUCK_DOWN_S: f64 = 0.04;
const DUCK_BACK_S: f64 = 0.35;
const DUCK_HOLD_MS: f64 = 700.0;
const BLOW_HOLD_MS: f64 = 450.0;
const DICE_HOLD_MS: f64 = 1_500.0;
/// How fast a fader's move reaches its bus (time constant), in seconds.
const FADER_GLIDE_S: f64 = 0.03;
/// How long a scene's ambience beds take to fade in or out, in seconds.
const BED_FADE_S: f64 = 4.0;
/// How wide sources spread across the stereo field, as a share of a hard pan.
const PAN_WIDTH: f32 = 0.75;

/// A file of the library or a music track, as far as the page has it.
#[derive(Clone)]
enum Loaded {
    Loading,
    Ready(AudioBuffer),
    Failed,
}

/// The audio graph: the master and each bus. A bus is its volume gain, fed by its duck gain;
/// sounds go into the duck, music stingers straight into the bus. The meters tap the master and
/// each bus after its volume.
struct Graph {
    context: AudioContext,
    master: GainNode,
    buses: BTreeMap<Bus, (GainNode, GainNode)>,
    /// The master's tap, then each bus's in [`Bus::ALL`] order.
    taps: Vec<Tap>,
    /// Each bus's duck: how far down (share) and until when (audio clock, seconds).
    ducks: BTreeMap<Bus, (f32, f64)>,
}

impl Graph {
    fn new(context: AudioContext) -> Option<Self> {
        let master = context.create_gain().ok()?;
        master
            .connect_with_audio_node(&context.destination())
            .ok()?;
        let mut buses = BTreeMap::new();
        let mut taps = vec![Tap::new(&context, &master)?];
        for bus in Bus::ALL {
            let volume = context.create_gain().ok()?;
            let duck = context.create_gain().ok()?;
            duck.connect_with_audio_node(&volume).ok()?;
            volume.connect_with_audio_node(&master).ok()?;
            taps.push(Tap::new(&context, &volume)?);
            buses.insert(bus, (volume, duck));
        }
        Some(Self {
            context,
            master,
            buses,
            taps,
            ducks: BTreeMap::new(),
        })
    }

    fn input(&self, bus: Bus) -> Option<&GainNode> {
        self.buses.get(&bus).map(|(_, duck)| duck)
    }

    /// Seconds the speakers lag the audio clock: the context's processing and output latency,
    /// each 0 where the browser does not say.
    fn latency_s(&self) -> f64 {
        ["baseLatency", "outputLatency"]
            .iter()
            .filter_map(|key| js_sys::Reflect::get(&self.context, &(*key).into()).ok())
            .filter_map(|value| value.as_f64())
            .sum()
    }
}

/// A playing music cue.
struct MusicVoice {
    track: String,
    source: AudioBufferSourceNode,
    gain: GainNode,
}

/// A music start that waits for its track to load, and when it was asked for on the page's clock.
struct WaitingStart {
    action: MusicAction,
    asked_ms: f64,
}

/// The page's sound.
pub struct BattleAudio {
    level: String,
    gate: HtmlElement,
    gate_pressed: Rc<Cell<bool>>,
    context: Rc<RefCell<Option<AudioContext>>>,
    graph: Option<Graph>,
    director: Rc<RefCell<Option<CueDirector>>>,
    buffers: Rc<RefCell<BTreeMap<String, Loaded>>>,
    mixer: MixerPanel,
    /// Each strip's gain as last set on its bus, the master's first (none before the graph).
    applied: Vec<f32>,
    /// The scene whose mix the faders were last set to (`Some(None)`: the house mix).
    mix_for: Option<Option<String>>,
    /// The effects' clock at the last frame, for the dice beats.
    stage_ms: f64,
    variants: Variants,
    limit: VoiceLimit,
    shuffle: Shuffle,
    music: MusicFollower,
    music_voice: Option<MusicVoice>,
    music_waiting: Option<WaitingStart>,
    stingers_waiting: Vec<MusicAction>,
    /// The ambience set the beds play for, and the beds.
    beds_for: Option<String>,
    beds: Vec<(AudioBufferSourceNode, GainNode)>,
    ambience: Option<String>,
    log: AudioLogReport,
    log_sent_ms: f64,
    _gate_listener: Closure<dyn FnMut()>,
}

impl BattleAudio {
    /// The sound of `level`'s page: the "Sound on" button, the panel's "Sound" sliders, and the
    /// sound library loading in the background.
    pub fn new(document: &Document, panel: &mut ControlPanel, level: &str) -> Option<Self> {
        let gate = element(document, "button", "sound-gate bt-button bt-gold")?;
        gate.set_text_content(Some("Sound on"));
        gate.set_attribute("type", "button").ok()?;
        document.body()?.append_child(&gate).ok()?;
        let context: Rc<RefCell<Option<AudioContext>>> = Rc::new(RefCell::new(None));
        let gate_pressed = Rc::new(Cell::new(false));
        let (opened, pressed) = (Rc::clone(&context), Rc::clone(&gate_pressed));
        // The context is made and resumed inside the tap, which is what the browser allows.
        let listener = Closure::<dyn FnMut()>::new(move || {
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
            pressed.set(true);
        });
        gate.add_event_listener_with_callback("click", listener.as_ref().unchecked_ref())
            .ok()?;
        let section = panel.section("Sound")?;
        let mixer = MixerPanel::new(document, panel, &section, &AudioMix::default())?;
        let director = Rc::new(RefCell::new(None));
        spawn_local(load_library(Rc::clone(&director)));
        Some(Self {
            level: level.to_owned(),
            gate,
            gate_pressed,
            context,
            graph: None,
            director,
            buffers: Rc::new(RefCell::new(BTreeMap::new())),
            mixer,
            applied: Vec::new(),
            mix_for: None,
            stage_ms: 0.0,
            variants: Variants::default(),
            limit: VoiceLimit::default(),
            shuffle: Shuffle::new(seed()),
            music: MusicFollower::default(),
            music_voice: None,
            music_waiting: None,
            stingers_waiting: Vec::new(),
            beds_for: None,
            beds: Vec::new(),
            ambience: None,
            log: AudioLogReport::default(),
            log_sent_ms: 0.0,
            _gate_listener: listener,
        })
    }

    /// Takes a read of the battle at `now_ms`: its new feed lines, the landings the effects
    /// staged for them, its scene's ambience and its music.
    pub fn read(
        &mut self,
        fresh: &[&FeedLine],
        battle: &BattleView,
        landings: &[Landing],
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
            director.read(fresh, &battle.combatants, now_ms);
            director.landings(landings);
        }
        let actions = self.music.follow(battle.music.as_ref());
        for action in actions {
            match action {
                MusicAction::Start { .. } => {
                    self.music_waiting = Some(WaitingStart {
                        action,
                        asked_ms: now_ms,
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

    /// A walk by `id` from `started_ms` over `squares` squares, for its footsteps.
    pub fn walk(&mut self, id: &str, started_ms: f64, squares: usize) {
        if let Some(director) = self.director.borrow_mut().as_mut() {
            director.walk(id, started_ms, squares);
        }
    }

    /// The beats of the dice moments shown since the last call, each with its roll's sequence
    /// number (`dice_moment::DiceQueue::take_cues`), at `page_ms`: their sounds at once, with the
    /// ambience and the music down under them.
    pub fn dice(&mut self, cues: &[(u64, DiceCue)], page_ms: f64) {
        let plays: Vec<Play> = match self.director.borrow().as_ref() {
            Some(director) => cues
                .iter()
                .map(|(seq, cue)| director.dice(*seq, *cue, self.stage_ms))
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
    }

    /// Forgets the battle's waiting sounds (a restarted battle).
    pub fn clear(&mut self) {
        if let Some(director) = self.director.borrow_mut().as_mut() {
            director.clear();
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
        self.open();
        self.meter(page_ms);
        let running = self
            .graph
            .as_ref()
            .map(|graph| graph.context.state() == AudioContextState::Running);
        if running != Some(true) {
            self.gate.set_hidden(false);
            return;
        }
        self.gate.set_hidden(true);
        self.apply_gains();
        let due = {
            let mut director = self.director.borrow_mut();
            let Some(director) = director.as_mut() else {
                return;
            };
            director.parts(parts);
            director.due(stage_ms, AHEAD_MS)
        };
        for play in due {
            self.play(&play, stage_ms, page_ms, pan_of);
        }
        self.play_beds();
        self.play_music(page_ms);
        self.flush_log(page_ms);
    }

    /// Builds the graph once the tap made a context, and starts loading the library's files.
    fn open(&mut self) {
        if self.graph.is_some() || !self.gate_pressed.get() {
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
        let files: Vec<String> = self
            .director
            .borrow()
            .as_ref()
            .map(|director| director.manifest().files().map(str::to_owned).collect())
            .unwrap_or_default();
        for file in files {
            self.load(&audio_file_address(&file));
        }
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

    /// Sets each bus's level to its strip's gain (fader, mute, solo) where it changed.
    fn apply_gains(&mut self) {
        let Some(graph) = &self.graph else {
            return;
        };
        let gains = self.mixer.gains();
        self.applied.resize(gains.len(), f32::NAN);
        let now_s = graph.context.current_time();
        for ((bus, gain), applied) in gains.into_iter().zip(&mut self.applied) {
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

    /// Starts fetching and decoding `address` once.
    fn load(&self, address: &str) {
        let Some(context) = self.graph.as_ref().map(|graph| graph.context.clone()) else {
            return;
        };
        let mut buffers = self.buffers.borrow_mut();
        if buffers.contains_key(address) {
            return;
        }
        buffers.insert(address.to_owned(), Loaded::Loading);
        let (buffers, address) = (Rc::clone(&self.buffers), address.to_owned());
        spawn_local(async move {
            let loaded = decode(&context, &address).await;
            if matches!(loaded, Loaded::Failed) {
                web_sys::console::warn_1(
                    &format!("BATTLE audio load_failed file={address}").into(),
                );
            }
            buffers.borrow_mut().insert(address, loaded);
        });
    }

    fn buffer(&self, address: &str) -> Option<Loaded> {
        let loaded = self.buffers.borrow().get(address).cloned();
        if loaded.is_none() {
            self.load(address);
        }
        loaded
    }

    /// Plays `play` from the library, scheduled for its moment on the audio clock.
    fn play(
        &mut self,
        play: &Play,
        stage_ms: f64,
        page_ms: f64,
        pan_of: &dyn Fn(&Anchor) -> Option<f32>,
    ) {
        let Some(sound) = self
            .director
            .borrow()
            .as_ref()
            .and_then(|director| director.manifest().sounds.get(&play.sound).cloned())
        else {
            return;
        };
        let variant = self
            .variants
            .pick(&play.sound, sound.files.len(), &mut self.shuffle);
        let Some(file) = sound.files.get(variant) else {
            return;
        };
        let pan = pan_of(&play.anchor).unwrap_or(0.0) * PAN_WIDTH;
        let visual_ms = play.visual.then_some(page_ms + (play.at_ms - stage_ms));
        let Some(Loaded::Ready(buffer)) = self.buffer(&audio_file_address(file)) else {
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
        let rate = 1.0
            + self
                .shuffle
                .between(-sound.pitch_jitter, sound.pitch_jitter);
        let length_ms = buffer.duration() * 1000.0 / f64::from(rate);
        if play.visual && stage_ms - play.at_ms > MOST_LATE_MS {
            let entry = dropped(&play.sound, play.seq, "late", page_ms, visual_ms, pan);
            self.log.entries.push(entry);
            return;
        }
        let delay_ms = (play.at_ms - stage_ms).max(0.0);
        let lead_ms = (delay_ms - latency_ms).max(0.0);
        let heard_ms = page_ms + lead_ms + latency_ms;
        let bus = sound.category.bus();
        if let Err(reason) = self
            .limit
            .admit(bus, &play.sound, heard_ms, heard_ms + length_ms)
        {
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
            gain: decibels(sound.gain_db + play.gain_db),
            pan,
            rate,
            when_s: clock_s + lead_ms / 1000.0,
        };
        let started = self
            .graph
            .as_ref()
            .and_then(|graph| start_voice(graph, &buffer, bus, voice));
        if started.is_none() {
            let entry = dropped(&play.sound, play.seq, "graph", heard_ms, visual_ms, pan);
            self.log.entries.push(entry);
            return;
        }
        let mut entry = log_entry(AudioVerb::Play, &play.sound, play.seq, play.cause, heard_ms);
        entry.visual_ms = visual_ms;
        entry.duration_ms = length_ms;
        entry.pan = pan;
        self.log.entries.push(entry);
        if play.cause == "dice" {
            self.duck(DICE_HOLD_MS, &play.sound, play.seq, heard_ms, &DICE_DUCK);
        } else if sound.ducks {
            self.duck(DUCK_HOLD_MS, &play.sound, play.seq, heard_ms, &BIG_DUCK);
        } else if bus == Bus::Sfx && play.cause != "step" {
            self.duck(BLOW_HOLD_MS, &play.sound, play.seq, heard_ms, &BLOW_DUCK);
        }
    }

    /// Lowers each of `buses` to its share for `hold_ms` from `heard_ms`, then brings it back. A
    /// bus already further down for longer stays as it is; only a duck that moved a bus is logged.
    fn duck(
        &mut self,
        hold_ms: f64,
        sound: &str,
        seq: Option<u64>,
        heard_ms: f64,
        buses: &[(Bus, f32)],
    ) {
        let Some(graph) = &mut self.graph else {
            return;
        };
        let now_s = graph.context.current_time();
        let until_s = now_s + hold_ms / 1000.0;
        let mut moved = false;
        for (bus, share) in buses {
            if let Some((deeper, longer_s)) = graph.ducks.get(bus)
                && *longer_s > now_s
                && *deeper <= *share
                && *longer_s >= until_s
            {
                continue;
            }
            let Some((_, duck)) = graph.buses.get(bus) else {
                continue;
            };
            let gain = duck.gain();
            // A refused automation leaves the bus where it is; the duck line still records it.
            let _ = gain.cancel_scheduled_values(now_s);
            let _ = gain.set_target_at_time(*share, now_s, DUCK_DOWN_S);
            let _ = gain.set_target_at_time(1.0, until_s, DUCK_BACK_S);
            graph.ducks.insert(*bus, (*share, until_s));
            moved = true;
        }
        if moved {
            let mut entry = log_entry(AudioVerb::Duck, sound, seq, "duck", heard_ms);
            entry.duration_ms = hold_ms;
            self.log.entries.push(entry);
        }
    }

    /// Starts the scene's ambience beds once their files are in, and fades out a scene's beds
    /// when the scene changes.
    fn play_beds(&mut self) {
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
                self.log.entries.push(entry);
            }
        }
        self.beds_for = self.ambience.clone();
    }

    /// Starts the music cue waiting for its track, and the stingers.
    fn play_music(&mut self, page_ms: f64) {
        if let Some(waiting) = self.music_waiting.take() {
            let MusicAction::Start { address, .. } = &waiting.action else {
                return;
            };
            match self.buffer(address) {
                Some(Loaded::Ready(buffer)) => self.start_music(&waiting, &buffer, page_ms),
                Some(Loaded::Failed) => {
                    let entry = dropped(address, None, "music_failed", page_ms, None, 0.0);
                    self.log.entries.push(entry);
                }
                _ => self.music_waiting = Some(waiting),
            }
        }
        let stingers = std::mem::take(&mut self.stingers_waiting);
        for stinger in stingers {
            let MusicAction::Stinger {
                kind,
                track,
                address,
                gain,
                duck_ms,
            } = &stinger
            else {
                continue;
            };
            match self.buffer(address) {
                Some(Loaded::Ready(buffer)) => {
                    let Some(graph) = &self.graph else {
                        return;
                    };
                    let Some((volume, _)) = graph.buses.get(&Bus::Music) else {
                        continue;
                    };
                    let started = start_into(graph, &buffer, volume, *gain, 0.0, 1.0, 0.0);
                    if started.is_some() {
                        let mut entry = log_entry(AudioVerb::Play, track, None, "stinger", page_ms);
                        entry.duration_ms = buffer.duration() * 1000.0;
                        self.log.entries.push(entry);
                        let music = [(Bus::Music, BIG_DUCK[1].1)];
                        self.duck(f64::from(*duck_ms), kind, None, page_ms, &music);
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

    fn start_music(&mut self, waiting: &WaitingStart, buffer: &AudioBuffer, page_ms: f64) {
        let MusicAction::Start {
            track,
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
        let waited_ms = page_ms - waiting.asked_ms;
        let mut into_ms = *position_ms as f64 + waited_ms;
        if *looping && length_ms > 0.0 {
            into_ms %= length_ms;
        } else if into_ms >= length_ms {
            let entry = dropped(track, None, "music_over", page_ms, None, 0.0);
            self.log.entries.push(entry);
            return;
        }
        let fade_s = f64::from(*crossfade_ms) / 1000.0;
        self.stop_music(*crossfade_ms, page_ms);
        let Some(graph) = &self.graph else {
            return;
        };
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
            .linear_ramp_to_value_at_time(*gain, now_s + fade_s.max(0.05));
        self.music_voice = Some(MusicVoice {
            track: track.clone(),
            source,
            gain: voice_gain,
        });
        let mut entry = log_entry(AudioVerb::Play, track, None, "music", page_ms);
        entry.duration_ms = f64::from(*crossfade_ms);
        self.log.entries.push(entry);
    }

    fn stop_music(&mut self, crossfade_ms: u32, page_ms: f64) {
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
        self.log.entries.push(entry);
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
    }
}

/// How one sound plays.
struct Voice {
    gain: f32,
    pan: f32,
    rate: f32,
    /// When it starts, on the audio clock, in seconds.
    when_s: f64,
}

fn start_voice(graph: &Graph, buffer: &AudioBuffer, bus: Bus, voice: Voice) -> Option<()> {
    let input = graph.input(bus)?;
    let panner = graph.context.create_stereo_panner().ok()?;
    panner.pan().set_value(voice.pan);
    panner.connect_with_audio_node(input).ok()?;
    let (source, _) = start_into(
        graph,
        buffer,
        &panner,
        voice.gain,
        0.0,
        voice.rate,
        voice.when_s,
    )?;
    drop(source);
    Some(())
}

/// Plays `buffer` from `offset_s` at `rate` into `into` through its own gain of `gain`, at
/// `when_s` on the audio clock (now when it has passed).
fn start_into(
    graph: &Graph,
    buffer: &AudioBuffer,
    into: &AudioNode,
    gain: f32,
    offset_s: f64,
    rate: f32,
    when_s: f64,
) -> Option<(AudioBufferSourceNode, GainNode)> {
    let source = graph.context.create_buffer_source().ok()?;
    source.set_buffer(Some(buffer));
    source.playback_rate().set_value(rate);
    let level = graph.context.create_gain().ok()?;
    level.gain().set_value(gain);
    source.connect_with_audio_node(&level).ok()?;
    level.connect_with_audio_node(into).ok()?;
    source
        .start_with_when_and_grain_offset(when_s, offset_s)
        .ok()?;
    Some((source, level))
}

fn start_bed(
    graph: &Graph,
    buffer: &AudioBuffer,
    gain: f32,
    offset_s: f64,
) -> Option<(AudioBufferSourceNode, GainNode)> {
    let input = graph.input(Bus::Ambience)?;
    let (source, level) = start_into(graph, buffer, input, 0.0, offset_s, 1.0, 0.0)?;
    source.set_loop(true);
    let now_s = graph.context.current_time();
    let _ = level.gain().set_value_at_time(0.0, now_s);
    let _ = level
        .gain()
        .linear_ramp_to_value_at_time(gain, now_s + BED_FADE_S);
    Some((source, level))
}

async fn decode(context: &AudioContext, address: &str) -> Loaded {
    let Ok(bytes) = fetch::bytes(address).await else {
        return Loaded::Failed;
    };
    let array: ArrayBuffer = Uint8Array::from(bytes.as_slice()).buffer();
    let Ok(promise) = context.decode_audio_data(&array) else {
        return Loaded::Failed;
    };
    match JsFuture::from(promise)
        .await
        .map(JsCast::dyn_into::<AudioBuffer>)
    {
        Ok(Ok(buffer)) => Loaded::Ready(buffer),
        _ => Loaded::Failed,
    }
}

/// Loads the sound library and the effect library (for the effects' families) and makes the
/// director; a library that fails leaves the page silent, said once on the console.
async fn load_library(director: Rc<RefCell<Option<CueDirector>>>) {
    let sounds: Result<AudioManifest, _> =
        fetch::json(&audio_file_address(AUDIO_MANIFEST_FILE)).await;
    let effects: Result<VfxManifest, _> = fetch::json(&vfx_file_address(VFX_MANIFEST_FILE)).await;
    match (sounds, effects) {
        (Ok(sounds), Ok(effects)) => match sounds.validate() {
            Ok(()) => {
                let count = sounds.sounds.len();
                *director.borrow_mut() = Some(CueDirector::new(sounds, effects, seed()));
                web_sys::console::info_1(&format!("BATTLE audio library sounds={count}").into());
            }
            Err(error) => web_sys::console::warn_1(&format!("BATTLE audio library {error}").into()),
        },
        (Err(error), _) | (_, Err(error)) => {
            web_sys::console::warn_1(&format!("BATTLE audio library {error}").into());
        }
    }
}

/// A drop of `sound`: why (`cause`), when it would have been heard and where.
fn dropped(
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

fn log_entry(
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
    }
}

fn decibels(gain_db: f32) -> f32 {
    10f32.powf(gain_db / 20.0)
}

fn now_page_ms() -> f64 {
    web_sys::window()
        .and_then(|window| window.performance())
        .map_or(0.0, |clock| clock.now())
}

/// A seed from the page's clock, so two pages do not play the same variants in step.
fn seed() -> u64 {
    now_page_ms().to_bits()
}
