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

use wasm_bindgen::closure::Closure;
use web_sys::{AudioBuffer, AudioBufferSourceNode, AudioContext, GainNode, HtmlElement};

mod graph;
mod loader;
mod music;
mod performance;
mod playback;
mod session;

use self::graph::{Graph, start_into};
use self::loader::AudioLoader;
use self::music::{MusicVoice, WaitingStart};
use self::performance::Performance;
use crate::audio_cues::{CueDirector, Shuffle, Variants, VoiceLimit};
use crate::audio_meter::MixerPanel;
use crate::audio_music::{MusicAction, MusicFollower, NarrationOnce, StingerMoments};
use crate::dropped_gear::Material;
use crate::wire::{AudioLogReport, NarrationView};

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
    /// Each music file's gain to [`crate::audio_levels::MUSIC_LUFS`], in dB, by address: measured
    /// once (bounded by the tracks, as the decoded files are).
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
