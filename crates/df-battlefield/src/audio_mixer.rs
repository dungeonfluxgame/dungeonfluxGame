//! The battle's sound on the TV page, through Web Audio: a mixer of buses (master, music,
//! ambience, effects, voices, cues) whose levels are the settings panel's "Sound" faders
//! (`audio_meter`, starting at the scene's `audio.mix`), the scene's ambience beds and one-shots,
//! the cues `audio_cues` hands out at their moments, and the music the host's tempo engine
//! directs (`audio_music`). The ambience ducks a little under every blow and far under a big
//! moment (a sound the manifest marks `ducks`, a dice moment, a music stinger), and the music
//! with it under a big one; a bus sits at the deepest duck holding it. Every music track and DM's
//! line is measured once and played at its reference loudness (`audio_levels`), so a track
//! composed louder than the library is not. Each sound takes its stereo place from where its
//! source is on the screen.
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

use self::performance::Performance;
use crate::audio::{AudioManifest, Bus};
use crate::audio_cues::{Anchor, CueDirector, Play, Shuffle, Variants, VoiceLimit};
use crate::audio_levels::{
    Ducks, MUSIC_LUFS, NARRATION_DUCK, NARRATION_LUFS, integrated_loudness, matched_gain_db,
};
use crate::audio_loader::{AssetState, AudioFetchQueue, FetchFailure};
use crate::audio_meter::{MixerPanel, Tap};
use crate::audio_music::percussion::Pulse;
use crate::audio_music::{MusicAction, MusicFollower, NarrationOnce, StingerMoments, stinger_rank};
use crate::controls::ControlPanel;
use crate::dice_moment::{DiceCue, outcome_at};
use crate::dropped_gear::{Material, SAMPLE_RATE};
use crate::fetch;
use crate::hud::element;
use crate::vfx::VfxManifest;
use crate::vfx_play::Landing;
use crate::wire::{
    AUDIO_MANIFEST_FILE, AudioLogEntry, AudioLogReport, AudioMix, AudioVerb, BattleView, FeedLine,
    NarrationView, VFX_MANIFEST_FILE, VfxLogEntry, audio_file_address, audio_log_address,
    audio_mix_address, vfx_file_address,
};

mod performance;

/// Sounds due this far ahead of the stage's clock are scheduled now, on the audio clock, so a
/// strike lands on its frame rather than a frame late, in milliseconds.
const AHEAD_MS: f64 = 88.0;
/// A sound tied to a picture that would start this far after its frame is dropped rather than
/// heard out of step (a walk read late, a page that was hidden), in milliseconds.
const MOST_LATE_MS: f64 = 150.0;
/// The log is sent at most this often, in milliseconds.
const LOG_EVERY_MS: f64 = 500.0;
/// How far the buses go down under a big moment (a `ducks` sound), as a share of their level:
/// the ambience far (-12 dB), the music less (-8 dB).
const BIG_DUCK: [(Bus, f32); 2] = [(Bus::Ambience, 0.25), (Bus::Music, 0.4)];
/// The roll and number each make brief room in the music without silencing the courtyard.
const DICE_DUCK: [(Bus, f32); 2] = [(Bus::Ambience, 0.73), (Bus::Music, 0.68)];
/// How far the ambience goes down under every other effect but a footstep (-4.4 dB).
const BLOW_DUCK: [(Bus, f32); 1] = [(Bus::Ambience, 0.6)];
/// How far the music cue goes down under a stinger, for the stinger's length (-12 dB): one piece
/// of music is heard at a time.
const STINGER_DUCK: [(Bus, f32); 1] = [(Bus::Music, 0.25)];
/// How fast a duck goes down and comes back (time constants), and how long a sound's duck, a
/// blow's and a dice moment's hold.
const DUCK_DOWN_S: f64 = 0.04;
const DUCK_BACK_S: f64 = 0.35;
const DUCK_HOLD_MS: f64 = 700.0;
const BLOW_HOLD_MS: f64 = 450.0;
const DICE_HOLD_MS: f64 = 460.0;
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

/// Bounded concurrent fetch state shared across audio loader tasks.
#[derive(Default)]
struct AudioLoader {
    queue: AudioFetchQueue,
    buffers: BTreeMap<String, AudioBuffer>,
}

/// The audio graph: the master and each bus. A bus is its volume gain, fed by its duck gain;
/// sounds go into the duck, music stingers straight into the bus. The meters tap the master and
/// each bus after its volume.
struct Graph {
    context: AudioContext,
    master: GainNode,
    _makeup: GainNode,
    _limiter: web_sys::DynamicsCompressorNode,
    _pre_shaper: GainNode,
    _shaper: web_sys::WaveShaperNode,
    _capture: Option<web_sys::MediaStreamAudioDestinationNode>,
    buses: BTreeMap<Bus, (GainNode, GainNode)>,
    /// The master's tap, then each bus's in [`Bus::ALL`] order.
    taps: Vec<Tap>,
    /// The ducks holding each bus down.
    ducks: BTreeMap<Bus, Ducks>,
}

impl Graph {
    fn new(context: AudioContext) -> Option<Self> {
        let master = context.create_gain().ok()?;
        // +6.0 dB theatrical make-up gain into a 6:1 / -3 dB compressor so integrated loudness
        // sits near -19 LUFS while the 4x-oversampled soft-knee shaper caps AAC true peak <= -1.4.
        let makeup = context.create_gain().ok()?;
        makeup.gain().set_value(2.00);
        let limiter = context.create_dynamics_compressor().ok()?;
        limiter.threshold().set_value(-3.0);
        limiter.knee().set_value(4.0);
        limiter.ratio().set_value(6.0);
        limiter.attack().set_value(0.003);
        limiter.release().set_value(0.14);
        let pre_shaper = context.create_gain().ok()?;
        pre_shaper.gain().set_value(0.5);
        let shaper = context.create_wave_shaper().ok()?;
        let knee = 0.46_f32;
        let headroom = 0.19_f32; // knee + headroom = 0.65 (-3.7 dBFS, keeps AAC <= -1.4 dBTP)
        let mut curve = vec![0.0_f32; 4097];
        for (i, sample) in curve.iter_mut().enumerate() {
            let x = (i as f32 / 2048.0) - 1.0; // maps [-1, 1] after 0.5x pad => [-2, 2] (+6 dBFS)
            let u = 2.0 * x;
            let mag = u.abs();
            *sample = if mag <= knee {
                u
            } else {
                u.signum() * (knee + headroom * ((mag - knee) / headroom).tanh())
            };
        }
        #[allow(deprecated, reason = "web-sys WaveShaperNode::set_curve")]
        shaper.set_curve(Some(&mut curve));
        shaper.set_oversample(web_sys::OverSampleType::N4x);
        master.connect_with_audio_node(&makeup).ok()?;
        makeup.connect_with_audio_node(&limiter).ok()?;
        limiter.connect_with_audio_node(&pre_shaper).ok()?;
        pre_shaper.connect_with_audio_node(&shaper).ok()?;
        shaper
            .connect_with_audio_node(&context.destination())
            .ok()?;
        let capture = web_sys::window()
            .and_then(|w| w.location().search().ok())
            .and_then(|q| web_sys::UrlSearchParams::new_with_str(&q).ok())
            .filter(|params| params.has("audio_tap"))
            .and_then(|_| context.create_media_stream_destination().ok());
        if let Some(ref dest) = capture
            && shaper.connect_with_audio_node(dest).is_ok()
            && let Some(window) = web_sys::window()
            && let Err(err) =
                js_sys::Reflect::set(&window, &"__dfAudioStream".into(), &dest.stream())
        {
            web_sys::console::warn_1(&err);
        }
        let mut buses = BTreeMap::new();
        let mut taps = vec![Tap::new(&context, &shaper)?];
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
            _makeup: makeup,
            _limiter: limiter,
            _pre_shaper: pre_shaper,
            _shaper: shaper,
            _capture: capture,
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
    pulse: Option<Pulse>,
}

/// A pending music start uses the same suspendable audio clock as the score.
struct WaitingStart {
    action: MusicAction,
    asked_ms: f64,
}

/// The page's sound.
pub struct BattleAudio {
    level: String,
    /// The quiet "press for sound" note, shown only while the browser holds the sound back
    /// before it first plays.
    gate: HtmlElement,
    /// Whether the sound has played: the note never comes back after.
    sounded: bool,
    context: Rc<RefCell<Option<AudioContext>>>,
    graph: Option<Graph>,
    director: Rc<RefCell<Option<CueDirector>>>,
    loader: Rc<RefCell<AudioLoader>>,
    preloaded: bool,
    mixer: MixerPanel,
    /// Each strip's gain as last set on its bus, the master's first (none before the graph).
    applied: Vec<f32>,
    /// Quick master mute override toggled by `M`.
    user_muted: bool,
    /// The scene whose mix the faders were last set to (`Some(None)`: the house mix).
    mix_for: Option<Option<String>>,
    /// The effects' clock at the last frame, for the dice beats.
    stage_ms: f64,
    variants: Variants,
    drop_sounds: BTreeMap<Material, AudioBuffer>,
    felt: BTreeMap<(crate::dice_sound::Felt, u32), AudioBuffer>,
    /// The sounds playing on each bus, so none piles up.
    limit: VoiceLimit,
    /// Origin timestamp of the current AoE pain burst (unpushed) and monotonic scheduled cursor
    /// so every victim in a simultaneous burst gets a distinct 55-105 ms stagger without colliding.
    last_pain_burst_ms: Option<f64>,
    last_pain_scheduled_ms: Option<f64>,
    shuffle: Shuffle,
    music: MusicFollower,
    performance: Performance,
    music_voice: Option<MusicVoice>,
    music_waiting: Option<WaitingStart>,
    stingers_waiting: Vec<MusicAction>,
    /// The music's battle-start stinger waits while this is set (`hold_battle_start`).
    battle_start_held: bool,
    /// The stingers sounded lately: one moment sounds one, the most important.
    moments: StingerMoments,
    /// When the rolls still to land reveal, on the effects' clock, as of the last read: a music
    /// cue or stinger waits for the dice that decide what it marks.
    reveals: Vec<(u64, f64)>,
    /// The DM's line waiting for its clip with the page time it arrived, and the lines taken.
    narration_waiting: Option<(NarrationView, f64)>,
    narration: NarrationOnce,
    /// Each music file's gain to [`MUSIC_LUFS`], in dB, by address: measured once (bounded by
    /// the tracks, as the decoded files are).
    music_match_db: BTreeMap<String, f64>,
    /// The ambience set the beds play for, and the beds.
    beds_for: Option<String>,
    beds: Vec<(AudioBufferSourceNode, GainNode)>,
    ambience: Option<String>,
    log: AudioLogReport,
    log_sent_ms: f64,
    /// Whether the battle is paused: the sound stands still with it (`set_paused`).
    paused: bool,
    block_resume: Rc<Cell<bool>>,
    _gate_listener: Closure<dyn FnMut()>,
    window: Option<web_sys::Window>,
}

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

    /// Enqueues every manifest file once both the audio graph and library manifest are ready.
    fn preload_manifest(&mut self) {
        if self.preloaded || self.graph.is_none() {
            return;
        }
        let files: Vec<String> = {
            let director = self.director.borrow();
            let Some(director) = director.as_ref() else {
                return;
            };
            director.manifest().files().map(str::to_owned).collect()
        };
        self.preloaded = true;
        let mut loader = self.loader.borrow_mut();
        for file in files {
            loader.queue.enqueue_preload(&audio_file_address(&file));
        }
    }

    /// Dispatches queued or backoff-ready audio fetches up to the bounded concurrency limit.
    fn pump_loader(&self, page_ms: f64) {
        let Some(context) = self.graph.as_ref().map(|graph| graph.context.clone()) else {
            return;
        };
        dispatch_audio_fetches(context, Rc::clone(&self.loader), page_ms_u64(page_ms));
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

    fn buffer(&self, address: &str) -> Option<Loaded> {
        let now_ms = page_ms_u64(now_page_ms());
        let state = {
            let mut loader = self.loader.borrow_mut();
            if let Some(buffer) = loader.buffers.get(address) {
                return Some(Loaded::Ready(buffer.clone()));
            }
            loader.queue.request_now(address, now_ms);
            loader.queue.state(address)
        };
        if let Some(context) = self.graph.as_ref().map(|graph| graph.context.clone()) {
            dispatch_audio_fetches(context, Rc::clone(&self.loader), now_ms);
        }
        match state {
            Some(AssetState::PermanentFailed) => Some(Loaded::Failed),
            Some(AssetState::TransientFailed { .. }) => {
                // Retryable on a future play once cooldown elapses; drop this one-shot attempt
                // rather than blocking waiting queues forever while still allowing recovery.
                Some(Loaded::Failed)
            }
            Some(
                AssetState::Queued { .. }
                | AssetState::Loading { .. }
                | AssetState::Backoff { .. }
                | AssetState::Ready,
            ) => Some(Loaded::Loading),
            None => None,
        }
    }

    fn evict_buffer(&self, address: &str) {
        let mut loader = self.loader.borrow_mut();
        loader.buffers.remove(address);
        loader.queue.remove(address);
    }

    fn drop_buffer(&mut self, material: Material) -> Option<AudioBuffer> {
        if let Some(buffer) = self.drop_sounds.get(&material) {
            return Some(buffer.clone());
        }
        let context = &self.graph.as_ref()?.context;
        let samples = material.sample();
        let buffer = context
            .create_buffer(1, samples.len() as u32, SAMPLE_RATE as f32)
            .ok()?;
        buffer.copy_to_channel(&samples, 0).ok()?;
        self.drop_sounds.insert(material, buffer.clone());
        Some(buffer)
    }

    /// Plays `play` from the library, scheduled for its moment on the audio clock.
    fn play(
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
            let Some((_, duck)) = graph.buses.get(bus) else {
                continue;
            };
            let ducks = graph.ducks.entry(*bus).or_default();
            let Some(steps) = ducks.add(*share, now_s, until_s) else {
                continue;
            };
            let gain = duck.gain();
            // A refused automation leaves the bus where it is; the duck line still records it.
            let mut level = gain.value();
            let _ = gain.cancel_scheduled_values(now_s);
            for (at_s, to) in steps {
                let glide_s = if to < level { DUCK_DOWN_S } else { DUCK_BACK_S };
                let _ = gain.set_target_at_time(to, at_s, glide_s);
                level = to;
            }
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
                self.heard_on(&mut entry, Bus::Ambience, gain_db);
                self.log.entries.push(entry);
            }
        }
        self.beds_for = self.ambience.clone();
    }

    /// Whether the dice that decide feed event `seq` have landed on the effects' clock: a music
    /// cue or stinger marking it waits for them, as a fall's sound does.
    fn decided(&self, seq: u64) -> bool {
        outcome_at(&self.reveals, seq).is_none_or(|at_ms| at_ms <= self.stage_ms)
    }

    /// Starts the music cue waiting for its track, and the stingers, once the dice that decide
    /// what they mark have landed.
    fn play_music(&mut self, page_ms: f64) {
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
    fn play_narration(&mut self, page_ms: f64) {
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

    fn audio_time_ms(&self) -> f64 {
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

    /// Notes in `entry` that it plays on `bus` at `own_db` (its own gain), and its gain to the
    /// speakers: that, the bus's fader and the master's (`None` when silenced).
    fn heard_on(&self, entry: &mut AudioLogEntry, bus: Bus, own_db: f32) {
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

/// How one sound plays.
struct Voice {
    gain: f32,
    pan: f32,
    rate: f32,
    /// When it starts, on the audio clock, in seconds.
    when_s: f64,
}

fn start_voice(
    graph: &Graph,
    buffer: &AudioBuffer,
    bus: Bus,
    voice: Voice,
    layer: Option<(AudioBuffer, f32)>,
) -> Option<()> {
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
    if let Some((accent, gain)) = layer {
        // One placement and one scheduled onset for both parts of this voice.
        let _started = start_into(
            graph,
            &accent,
            &panner,
            voice.gain * gain,
            0.,
            voice.rate,
            voice.when_s,
        );
    }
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

fn page_ms_u64(page_ms: f64) -> u64 {
    if page_ms.is_finite() && page_ms > 0.0 {
        page_ms as u64
    } else {
        0
    }
}

fn dispatch_audio_fetches(context: AudioContext, loader: Rc<RefCell<AudioLoader>>, now_ms: u64) {
    loop {
        let next = loader.borrow_mut().queue.pop_next(now_ms);
        let Some(address) = next else {
            break;
        };
        let task_context = context.clone();
        let task_loader = Rc::clone(&loader);
        spawn_local(async move {
            let outcome = decode(&task_context, &address).await;
            let done_ms = page_ms_u64(now_page_ms());
            {
                let mut state = task_loader.borrow_mut();
                match outcome {
                    Ok(buffer) => {
                        state.buffers.insert(address.clone(), buffer);
                        state.queue.finish_ready(&address);
                    }
                    Err(failure) => {
                        let next_state = state.queue.finish_failed(&address, failure, done_ms);
                        match next_state {
                            AssetState::PermanentFailed => {
                                web_sys::console::warn_1(
                                    &format!("BATTLE audio load_failed permanent file={address}")
                                        .into(),
                                );
                            }
                            AssetState::TransientFailed { .. } => {
                                let msg = format!(
                                    "BATTLE audio load_failed transient_exhausted file={address}"
                                );
                                web_sys::console::warn_1(&msg.into());
                            }
                            _ => {}
                        }
                    }
                }
            }
            dispatch_audio_fetches(task_context, task_loader, done_ms);
        });
    }
}

async fn decode(context: &AudioContext, address: &str) -> Result<AudioBuffer, FetchFailure> {
    let bytes = fetch::bytes(address).await.map_err(|error| {
        if error.is_transient() {
            FetchFailure::Transient
        } else {
            FetchFailure::Permanent
        }
    })?;
    let array: ArrayBuffer = Uint8Array::from(bytes.as_slice()).buffer();
    let promise = context
        .decode_audio_data(&array)
        .map_err(|_| FetchFailure::Permanent)?;
    match JsFuture::from(promise)
        .await
        .map(JsCast::dyn_into::<AudioBuffer>)
    {
        Ok(Ok(buffer)) => Ok(buffer),
        _ => Err(FetchFailure::Permanent),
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
                let mut cue_director = CueDirector::new(sounds, effects, seed());
                cue_director.set_physical_falls(true);
                *director.borrow_mut() = Some(cue_director);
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
        bus: None,
        gain_db: None,
    }
}

fn decibels(gain_db: f32) -> f32 {
    10f32.powf(gain_db / 20.0)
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

fn now_page_ms() -> f64 {
    web_sys::window()
        .and_then(|window| window.performance())
        .map_or(0.0, |clock| clock.now())
}

/// A seed from the page's clock, so two pages do not play the same variants in step.
fn seed() -> u64 {
    now_page_ms().to_bits()
}

/// The music table's stinger for the battle's start (`music.json`), held for the opening's
/// call for initiative.
const BATTLE_START_STINGER: &str = "battle_start";

/// The kind of a music stinger waiting to sound.
fn waiting_kind(action: &MusicAction) -> Option<&str> {
    match action {
        MusicAction::Stinger { kind, .. } => Some(kind),
        _ => None,
    }
}
