//! Sound on the page: music that plays until it is stopped, sounds played once, and an honest
//! account of what the browser allowed.
//!
//! A browser plays sound only after the person has clicked or pressed a key on the page, so a
//! sound an agent asks for may be refused. This module never hides that: a refusal is recorded and
//! reported to the host, where `df-table dev clients` shows it, so the agent knows to ask a person
//! to click the page. It decides nothing about what to play: the scene overlay does, `sound_plan`
//! says which cues are new and what a change of music means, and `scene` has already checked the
//! volumes. Each sound and song started is a timeline record (`page_log`) that ends when it plays
//! out, is stopped or replaced, or is refused.
//!
//! The preferences (`AudioPrefs`: sound muted or not, the music on or off, a master volume over
//! each sound's own) scale and mute what the page plays, never what the scene asks for. The host
//! keeps them (`Controls::audio`) and the page takes them from each reply, so a page that opens
//! plays as it was last left; the page keeps none of its own.

use std::cell::RefCell;

use gloo_timers::future::TimeoutFuture;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{Event, HtmlAudioElement};

use crate::controls::Device;
use crate::dom::js_message;
use crate::limits::MAXIMUM_LIVE_EFFECTS;
use crate::media::AudioState;
use crate::page_log::{self, now_ms, with_log};
use crate::path::media_file;
use crate::scene::{Cue, Track};
use crate::sound_plan::{
    AUDIO_MIX_TICK_MS, AudioPrefs, DuckEnvelope, MusicChange, NominalVolumeRamp, QueuedVoice,
    TRACK_CROSSFADE_MS, VoiceQueue, effective_music_volume, equal_power_gains, fresh_cues,
    is_voice_cue, loop_crossfade_duration_ms, music_change, should_start_loop_crossfade,
};
use crate::timeline::{EndReason, ErrorSource, TimelineKind};

/// The attribute of an audio element that holds the sequence number of its timeline record.
const TIMELINE_SEQ_ATTRIBUTE: &str = "data-timeline-seq";
/// The attribute of an audio element that holds its own volume, in percent, for the master volume
/// to scale again.
const VOLUME_ATTRIBUTE: &str = "data-volume-percent";

/// Tracks whether browser autoplay policy is currently blocking playback and which active media
/// awaits a user gesture to unlock and replay.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct AutoplayGate {
    music_blocked: bool,
    voice_blocked: bool,
    effect_blocked: bool,
}

/// Actions to execute immediately when a user gesture unlocks browser audio.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct UnlockActions {
    retry_music: bool,
    retry_voice: bool,
    was_blocked: bool,
}

impl AutoplayGate {
    /// Whether any sound or song is currently waiting on a user gesture to play.
    fn is_blocked(&self) -> bool {
        self.music_blocked || self.voice_blocked || self.effect_blocked
    }

    /// Records that browser autoplay policy (`NotAllowedError`) refused playback of `kind`.
    fn note_blocked(&mut self, kind: Kind) {
        match kind {
            Kind::Music => self.music_blocked = true,
            Kind::Voice => self.voice_blocked = true,
            Kind::Effect => self.effect_blocked = true,
        }
    }

    /// Records that playback of `kind` succeeded, clearing any blocked state for it.
    fn note_played(&mut self, kind: Kind) {
        match kind {
            Kind::Music => self.music_blocked = false,
            Kind::Voice => self.voice_blocked = false,
            Kind::Effect => {}
        }
        self.effect_blocked = false;
    }

    /// Clears music lock state when music is stopped or turned off.
    fn clear_music(&mut self) {
        self.music_blocked = false;
    }

    /// Clears voice lock state when the active voice clip finishes, fails permanently, or resets.
    fn clear_voice(&mut self) {
        self.voice_blocked = false;
    }

    /// Consumes blocked flags on a user gesture and reports what to replay immediately.
    fn unlock(&mut self) -> UnlockActions {
        let was_blocked = self.is_blocked();
        let retry_music = std::mem::replace(&mut self.music_blocked, false);
        let retry_voice = std::mem::replace(&mut self.voice_blocked, false);
        self.effect_blocked = false;
        UnlockActions {
            retry_music,
            retry_voice,
            was_blocked,
        }
    }
}

/// Currently active voice narration element, retained if autoplay blocks it so unlock replays it.
struct ActiveVoice {
    id: u64,
    media: String,
    audio: HtmlAudioElement,
}

/// One music playback deck (Deck A or Deck B) for dual-deck crossfading and seamless loop-tail
/// handoffs.
struct MusicDeck {
    track: Track,
    audio: HtmlAudioElement,
    /// Smooth nominal volume ramp (`0.0..=100.0`) toward `track.volume_percent`.
    nominal_ramp: NominalVolumeRamp,
    /// Normalized equal-power crossfade gain for this deck (`0.0..=1.0`).
    gain: f64,
    /// Whether this deck has already spawned the alternate deck for a loop-tail crossfade.
    loop_handoff_started: bool,
}

/// Active equal-power crossfade ramping `fading_music` out and `music` in.
struct MusicCrossfade {
    started_ms: u64,
    duration_ms: f64,
    outgoing_start_gain: f64,
    outgoing_end_reason: EndReason,
}

#[derive(Default)]
struct Engine {
    /// The preferences of the host's controls last taken in, the defaults before the first.
    prefs: AudioPrefs,
    /// Whether the person has clicked or pressed a key on the page.
    gesture_seen: bool,
    /// Whether the browser has let a sound start. It does so without a click in some settings (a
    /// page opened by automation, a site the person allowed), and a sound that played is better
    /// proof than a guess about clicks.
    played_ok: bool,
    /// The newest cue count this page has taken in, so it plays each cue once. `None` until the
    /// first frame of a run of the host: cues from before the page opened are not replayed.
    seen_cue: Option<u64>,
    /// The newest cue this page played or tried to play.
    last_cue: u64,
    /// Primary (or incoming during a crossfade) music deck.
    music: Option<MusicDeck>,
    /// Outgoing music deck fading smoothly to 0 during a track switch or loop-tail crossfade.
    fading_music: Option<MusicDeck>,
    /// Active equal-power crossfade state between `fading_music` and `music`.
    crossfade: Option<MusicCrossfade>,
    /// Smooth voice-ducking envelope multiplied into every music deck's effective volume.
    duck: DuckEnvelope,
    /// Whether the single periodic audio-mix task is currently running.
    mix_loop_running: bool,
    /// Page clock timestamp (`now_ms`) of the previous mix tick.
    last_mix_ms: Option<u64>,
    /// Autoplay-lock state across music, voice narration, and one-shot effects.
    gate: AutoplayGate,
    /// Last autoplay-blocked value pushed to the TV banner so unchanged frames skip DOM writes.
    last_notified_blocked: bool,
    /// Sounds started and not yet over. One the browser refuses or cannot load is let go at once.
    effects: Vec<HtmlAudioElement>,
    /// Sequential FIFO playback queue for TTS/voice narration clips so two voices never overlap.
    voice_queue: VoiceQueue,
    /// Currently playing or autoplay-blocked voice narration element, if any.
    active_voice: Option<ActiveVoice>,
}

thread_local! {
    static ENGINE: RefCell<Engine> = RefCell::new(Engine::default());
    /// The one handler every effect's `error` event calls.
    static EFFECT_FAILED: Closure<dyn FnMut(Event)> =
        Closure::<dyn FnMut(Event)>::new(|event: Event| on_effect_error(&event));
    /// The one handler every sound's and song's `ended` event calls.
    static MEDIA_ENDED: Closure<dyn FnMut(Event)> =
        Closure::<dyn FnMut(Event)>::new(|event: Event| on_media_ended(&event));
}

fn with_engine<R>(change: impl FnOnce(&mut Engine) -> R) -> R {
    ENGINE.with(|engine| change(&mut engine.borrow_mut()))
}

/// Whether browser autoplay policy is currently blocking any audio waiting for a user gesture.
pub fn is_blocked() -> bool {
    with_engine(|engine| engine.gate.is_blocked())
}

/// Notifies the TV autoplay banner whenever the blocked state changes.
fn sync_blocked_ui() {
    let changed = with_engine(|engine| {
        let blocked = engine.gate.is_blocked();
        if engine.last_notified_blocked == blocked {
            None
        } else {
            engine.last_notified_blocked = blocked;
            Some(blocked)
        }
    });
    if let Some(blocked) = changed {
        crate::view::tv::sync_audio_banner(blocked);
    }
}

/// The sound preferences now.
pub fn prefs() -> AudioPrefs {
    with_engine(|engine| engine.prefs)
}

/// Takes `prefs` as the page's: every sound and the song playing take the master volume and the
/// mute at once, and the music stops or plays on where it was. Keeping them is the host's.
pub fn set_prefs(prefs: AudioPrefs) {
    enum MusicAction {
        None,
        Start(String, HtmlAudioElement),
        Pause(HtmlAudioElement),
    }

    let (action, stopped_fading) = with_engine(|engine| {
        let before = std::mem::replace(&mut engine.prefs, prefs);
        if !prefs.music_on {
            engine.gate.clear_music();
        }
        for audio in &engine.effects {
            apply_prefs(audio, &prefs, false);
        }
        if let Some(voice) = &engine.active_voice {
            apply_prefs(&voice.audio, &prefs, false);
        }
        let duck_gain = engine.duck.gain();
        let mut stopped_fading = None;
        if !prefs.music_on {
            engine.crossfade = None;
            stopped_fading = engine.fading_music.take();
            if let Some(deck) = &mut engine.music {
                deck.gain = 1.0;
            }
        } else if let Some(fading) = &engine.fading_music {
            apply_music_deck_prefs(fading, prefs, duck_gain);
        }
        let Some(deck) = &engine.music else {
            return (MusicAction::None, stopped_fading);
        };
        apply_music_deck_prefs(deck, prefs, duck_gain);
        let action = if prefs.music_on {
            if before.music_on != prefs.music_on || deck.audio.paused() {
                MusicAction::Start(deck.track.media.clone(), deck.audio.clone())
            } else {
                MusicAction::None
            }
        } else if before.music_on != prefs.music_on || !deck.audio.paused() {
            MusicAction::Pause(deck.audio.clone())
        } else {
            MusicAction::None
        };
        (action, stopped_fading)
    });
    sync_blocked_ui();
    if let Some(fading) = stopped_fading {
        teardown_music_deck(fading, EndReason::Removed);
    }
    match action {
        MusicAction::None => {}
        MusicAction::Start(media, audio) => start(&audio, media, Kind::Music),
        MusicAction::Pause(audio) => {
            end_record(&audio, EndReason::Removed);
            if let Err(error) = audio.pause() {
                note_error(format!("could not pause the music: {}", js_message(&error)));
            }
        }
    }
    ensure_mix_loop();
}

/// Gives `audio` the volume and the mute of `prefs`, over its own volume.
fn apply_prefs(audio: &HtmlAudioElement, prefs: &AudioPrefs, is_music: bool) {
    let own = audio
        .get_attribute(VOLUME_ATTRIBUTE)
        .and_then(|percent| percent.parse::<u8>().ok())
        .unwrap_or(100);
    audio.set_volume(prefs.volume_for(own));
    audio.set_muted(!prefs.sound_on || (is_music && !prefs.music_on));
}

/// Applies master preferences, live nominal volume ramp, voice-duck gain, and crossfade deck gain
/// to a music deck.
fn apply_music_deck_prefs(deck: &MusicDeck, prefs: AudioPrefs, duck_gain: f64) {
    deck.audio.set_volume(effective_music_volume(
        deck.nominal_ramp.current_percent(),
        prefs,
        duck_gain,
        deck.gain,
    ));
    deck.audio.set_muted(!prefs.music_plays());
}

/// Stops a retired music deck, closes its timeline record, and releases its media source.
fn teardown_music_deck(deck: MusicDeck, reason: EndReason) {
    end_record(&deck.audio, reason);
    // A pause that fails leaves nothing playing that the next line does not also drop.
    if let Err(error) = deck.audio.pause() {
        note_error(format!("could not pause the music: {}", js_message(&error)));
    }
    deck.audio.set_src("");
}

/// Updates the ducking target from live voice-queue state (`true` when narration is actively
/// playing and not autoplay-blocked).
fn refresh_duck_target(engine: &mut Engine) {
    let voice_active = engine.active_voice.is_some() && !engine.gate.voice_blocked;
    engine.duck.set_voice_active(voice_active);
}

/// Whether the periodic audio-mix loop must run to drive crossfades, ducking ramps, nominal
/// volume ramps, or loop-tail monitoring.
fn needs_mix_loop(engine: &Engine) -> bool {
    engine.crossfade.is_some()
        || engine.fading_music.is_some()
        || engine.duck.is_ramping()
        || engine
            .music
            .as_ref()
            .is_some_and(|deck| deck.nominal_ramp.is_ramping())
        || engine.music.as_ref().is_some_and(|deck| {
            deck.track.looping && engine.prefs.music_plays() && !engine.gate.music_blocked
        })
}

/// Starts the single bounded mix timer task if crossfading, ducking, or looping music needs it.
fn ensure_mix_loop() {
    let should_spawn = with_engine(|engine| {
        if engine.mix_loop_running || !needs_mix_loop(engine) {
            return false;
        }
        engine.mix_loop_running = true;
        engine.last_mix_ms = Some(now_ms());
        true
    });
    if !should_spawn {
        return;
    }
    spawn_local(async move {
        loop {
            TimeoutFuture::new(AUDIO_MIX_TICK_MS).await;
            if !tick_audio_mix() {
                break;
            }
        }
    });
}

/// Advances voice-ducking envelopes, active equal-power crossfades, and seamless loop-tail
/// handoffs. Returns `false` once idle so the mix loop exits without leaking timers.
fn tick_audio_mix() -> bool {
    let now = now_ms();
    let (finished_fading, loop_handoff, keep_running) = with_engine(|engine| {
        let elapsed_ms = engine
            .last_mix_ms
            .map_or(0.0, |prev| now.saturating_sub(prev) as f64);
        engine.last_mix_ms = Some(now);

        let duck_before = engine.duck.gain();
        let duck_gain = engine.duck.step(elapsed_ms);
        let duck_changed = (duck_gain - duck_before).abs() > 1e-9;

        let mut nominal_changed = false;
        if let Some(deck) = &mut engine.music {
            let before = deck.nominal_ramp.current_percent();
            let after = deck.nominal_ramp.step(elapsed_ms);
            if (after - before).abs() > 1e-9 {
                nominal_changed = true;
            }
        }
        if let Some(fading) = &mut engine.fading_music {
            let before = fading.nominal_ramp.current_percent();
            let after = fading.nominal_ramp.step(elapsed_ms);
            if (after - before).abs() > 1e-9 {
                nominal_changed = true;
            }
        }

        let mut finished_fading: Option<(MusicDeck, EndReason)> = None;
        let mut crossfade_updated = false;
        if let Some(crossfade) = &engine.crossfade {
            let elapsed = now.saturating_sub(crossfade.started_ms) as f64;
            let progress = if crossfade.duration_ms > 0.0 {
                elapsed / crossfade.duration_ms
            } else {
                1.0
            };
            let (out_gain, in_gain) = equal_power_gains(progress);
            if let Some(deck) = &mut engine.music {
                deck.gain = in_gain;
            }
            if let Some(fading) = &mut engine.fading_music {
                fading.gain = (crossfade.outgoing_start_gain * out_gain).clamp(0.0, 1.0);
            }
            crossfade_updated = true;
            if progress >= 1.0 {
                let reason = crossfade.outgoing_end_reason;
                engine.crossfade = None;
                if let Some(deck) = &mut engine.music {
                    deck.gain = 1.0;
                }
                if let Some(fading) = engine.fading_music.take() {
                    finished_fading = Some((fading, reason));
                }
            }
        }

        if duck_changed || crossfade_updated || nominal_changed {
            let prefs = engine.prefs;
            if let Some(deck) = &engine.music {
                apply_music_deck_prefs(deck, prefs, duck_gain);
            }
            if let Some(fading) = &engine.fading_music {
                apply_music_deck_prefs(fading, prefs, duck_gain);
            }
        }

        let loop_handoff = if engine.crossfade.is_none()
            && engine.fading_music.is_none()
            && engine.prefs.music_plays()
            && !engine.gate.music_blocked
        {
            engine.music.as_mut().and_then(|deck| {
                if deck.loop_handoff_started || deck.audio.paused() {
                    return None;
                }
                let duration_s = deck.audio.duration();
                let current_time_s = deck.audio.current_time();
                if should_start_loop_crossfade(deck.track.looping, duration_s, current_time_s) {
                    deck.loop_handoff_started = true;
                    deck.audio.set_loop(false);
                    Some((
                        deck.track.clone(),
                        deck.nominal_ramp,
                        loop_crossfade_duration_ms(duration_s, current_time_s),
                        engine.prefs,
                        duck_gain,
                    ))
                } else {
                    None
                }
            })
        } else {
            None
        };

        let keep_running = loop_handoff.is_some() || needs_mix_loop(engine);
        if !keep_running {
            engine.mix_loop_running = false;
            engine.last_mix_ms = None;
        }
        (finished_fading, loop_handoff, keep_running)
    });

    if let Some((fading, reason)) = finished_fading {
        teardown_music_deck(fading, reason);
    }

    if let Some((track, nominal_ramp, duration_ms, current_prefs, duck_gain)) = loop_handoff {
        start_loop_handoff(track, nominal_ramp, duration_ms, current_prefs, duck_gain);
    }

    keep_running
}

/// Spawns the alternate deck at `0:00` and equal-power crossfades out the ending tail of the
/// current looping track.
fn start_loop_handoff(
    track: Track,
    nominal_ramp: NominalVolumeRamp,
    duration_ms: f64,
    current_prefs: AudioPrefs,
    duck_gain: f64,
) {
    let audio = match new_music_audio(
        &track,
        nominal_ramp.current_percent(),
        current_prefs,
        duck_gain,
        0.0,
    ) {
        Ok(audio) => audio,
        Err(error) => {
            note_error(format!(
                "could not loop '{}': {}",
                track.media,
                js_message(&error)
            ));
            with_engine(|engine| {
                if let Some(deck) = &mut engine.music
                    && deck.track.media == track.media
                {
                    deck.loop_handoff_started = false;
                    deck.audio.set_loop(deck.track.looping);
                }
            });
            return;
        }
    };
    audio.set_current_time(0.0);
    let media = track.media.clone();
    let should_start = with_engine(|engine| {
        if !engine.prefs.music_plays() || engine.gate.music_blocked {
            return false;
        }
        let Some(outgoing) = engine.music.take() else {
            return false;
        };
        if outgoing.track.media != track.media {
            // A track switch beat the loop handoff; keep the newer track untouched.
            engine.music = Some(outgoing);
            return false;
        }
        let outgoing_start_gain = outgoing.gain;
        let active_ramp = outgoing.nominal_ramp;
        engine.fading_music = Some(outgoing);
        engine.music = Some(MusicDeck {
            track,
            audio: audio.clone(),
            nominal_ramp: active_ramp,
            gain: 0.0,
            loop_handoff_started: false,
        });
        engine.crossfade = Some(MusicCrossfade {
            started_ms: now_ms(),
            duration_ms,
            outgoing_start_gain,
            outgoing_end_reason: EndReason::Ended,
        });
        true
    });
    if should_start {
        start(&audio, media, Kind::Music);
        ensure_mix_loop();
    } else {
        audio.set_src("");
    }
}

/// What the page can say about its sound.
#[cfg(feature = "studio")]
pub struct Status {
    pub state: AudioState,
    pub last_cue: u64,
    /// The music playing now, by media name.
    pub music: Option<String>,
}

/// Records something that went wrong with sound, for the report. A repeat of the newest error is
/// dropped.
pub fn note_error(message: String) {
    page_log::note_error(ErrorSource::Audio, &message);
}

/// Starts the timeline record of a sound or a song and marks the element with it.
fn open_record(audio: &HtmlAudioElement, media: &str, kind: Kind) {
    let kind = match kind {
        Kind::Music => TimelineKind::Music,
        Kind::Effect | Kind::Voice => TimelineKind::Sound,
    };
    let now = now_ms();
    if let Some(seq) = with_log(|log| log.open(kind, media, now, None, None))
        && let Err(error) = audio.set_attribute(TIMELINE_SEQ_ATTRIBUTE, &seq.to_string())
    {
        note_error(format!("could not mark a sound: {}", js_message(&error)));
    }
}

/// Ends the timeline record of a sound or a song. One already ended is left.
fn end_record(audio: &HtmlAudioElement, reason: EndReason) {
    let Some(seq) = audio
        .get_attribute(TIMELINE_SEQ_ATTRIBUTE)
        .and_then(|seq| seq.parse::<u64>().ok())
    else {
        return;
    };
    let now = now_ms();
    with_log(|log| log.close(seq, now, reason));
}

/// A sound or a song played to its end.
fn on_media_ended(event: &Event) {
    if let Some(audio) = event
        .target()
        .and_then(|target| target.dyn_into::<HtmlAudioElement>().ok())
    {
        end_record(&audio, EndReason::Ended);
        advance_voice_if_active(&audio);
    }
}

/// Forgets which cues were taken in, because the host that numbered them started again.
pub fn forget_cues() {
    let stopped_voice = with_engine(|engine| {
        engine.seen_cue = None;
        engine.voice_queue.clear();
        engine.gate.clear_voice();
        let stopped = engine.active_voice.take();
        refresh_duck_target(engine);
        stopped
    });
    sync_blocked_ui();
    ensure_mix_loop();
    if let Some(voice) = stopped_voice {
        end_record(&voice.audio, EndReason::Removed);
        if let Err(error) = voice.audio.pause() {
            note_error(format!("could not pause narration: {}", js_message(&error)));
        }
        voice.audio.set_src("");
    }
}

fn new_audio(
    media: &str,
    volume_percent: u8,
    looping: bool,
    is_music: bool,
) -> Result<HtmlAudioElement, JsValue> {
    let audio = HtmlAudioElement::new_with_src(&media_file(media))?;
    audio.set_attribute(VOLUME_ATTRIBUTE, &volume_percent.to_string())?;
    apply_prefs(&audio, &prefs(), is_music);
    audio.set_loop(looping);
    MEDIA_ENDED.with(|handler| {
        audio.add_event_listener_with_callback("ended", handler.as_ref().unchecked_ref())
    })?;
    Ok(audio)
}

/// Creates a music deck audio element already scaled through `nominal_percent`, `prefs`,
/// `duck_gain`, and `deck_gain` so incoming crossfades start cleanly at `0.0` without a single
/// loud sample.
fn new_music_audio(
    track: &Track,
    nominal_percent: f64,
    prefs: AudioPrefs,
    duck_gain: f64,
    deck_gain: f64,
) -> Result<HtmlAudioElement, JsValue> {
    let audio = HtmlAudioElement::new_with_src(&media_file(&track.media))?;
    audio.set_attribute(VOLUME_ATTRIBUTE, &track.volume_percent.to_string())?;
    audio.set_volume(effective_music_volume(
        nominal_percent,
        prefs,
        duck_gain,
        deck_gain,
    ));
    audio.set_muted(!prefs.music_plays());
    audio.set_loop(track.looping);
    MEDIA_ENDED.with(|handler| {
        audio.add_event_listener_with_callback("ended", handler.as_ref().unchecked_ref())
    })?;
    Ok(audio)
}

/// Whether a DOMException or JS error name represents a browser autoplay-policy block.
fn is_lock_error_name(name: &str) -> bool {
    name == "NotAllowedError"
}

/// Whether a refusal means the browser has not been given permission to play yet.
fn is_lock(error: &JsValue) -> bool {
    if error
        .dyn_ref::<web_sys::DomException>()
        .is_some_and(|exception| is_lock_error_name(&exception.name()))
    {
        return true;
    }
    js_sys::Reflect::get(error, &JsValue::from_str("name"))
        .ok()
        .and_then(|name| name.as_string())
        .is_some_and(|name| is_lock_error_name(&name))
}

/// What a started sound is, which decides what a refusal means for it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Music,
    Effect,
    Voice,
}

/// Lets an effect go: it will not play, so nothing should keep it.
fn release_effect(audio: &HtmlAudioElement) {
    end_record(audio, EndReason::Failed);
    with_engine(|engine| engine.effects.retain(|held| held != audio));
}

/// If `audio` is the currently active voice clip, finishes it and starts the next queued clip.
fn advance_voice_if_active(audio: &HtmlAudioElement) {
    let next = with_engine(|engine| {
        let is_active = engine
            .active_voice
            .as_ref()
            .is_some_and(|current| &current.audio == audio);
        if !is_active {
            return None;
        }
        engine.gate.clear_voice();
        let voice = engine.active_voice.take()?;
        let next = engine.voice_queue.finish(voice.id);
        if next.is_none() {
            refresh_duck_target(engine);
        }
        next
    });
    sync_blocked_ui();
    if let Some(next) = next {
        play_voice(next);
    } else {
        ensure_mix_loop();
    }
}

/// Marks a voice clip failed and advances the FIFO queue to the next waiting voice clip.
fn fail_voice(audio: &HtmlAudioElement) {
    end_record(audio, EndReason::Failed);
    advance_voice_if_active(audio);
}

/// Starts a queued voice narration clip, stepping to the next clip if element creation fails.
fn play_voice(mut voice: QueuedVoice) {
    loop {
        match new_audio(&voice.media, voice.volume_percent, false, false) {
            Ok(audio) => {
                EFFECT_FAILED.with(|handler| {
                    if let Err(error) = audio
                        .add_event_listener_with_callback("error", handler.as_ref().unchecked_ref())
                    {
                        note_error(format!(
                            "could not watch narration for failure: {}",
                            js_message(&error)
                        ));
                    }
                });
                let media = voice.media.clone();
                with_engine(|engine| {
                    engine.active_voice = Some(ActiveVoice {
                        id: voice.id,
                        media: voice.media,
                        audio: audio.clone(),
                    });
                    refresh_duck_target(engine);
                });
                ensure_mix_loop();
                start(&audio, media, Kind::Voice);
                return;
            }
            Err(error) => {
                note_error(format!(
                    "could not play '{}': {}",
                    voice.media,
                    js_message(&error)
                ));
                let next = with_engine(|engine| {
                    let next = engine.voice_queue.finish(voice.id);
                    if next.is_none() {
                        refresh_duck_target(engine);
                    }
                    next
                });
                match next {
                    Some(queued) => voice = queued,
                    None => {
                        ensure_mix_loop();
                        return;
                    }
                }
            }
        }
    }
}

/// Starts an audio element and its timeline record. An autoplay lock retains music and active
/// voice narration for replay on the next user gesture; non-lock failures release effects and
/// advance the voice queue so subsequent narration is never stalled.
fn start(audio: &HtmlAudioElement, media: String, kind: Kind) {
    open_record(audio, &media, kind);
    let promise = match audio.play() {
        Ok(promise) => promise,
        Err(error) => {
            handle_play_failure(audio, &error, &media, kind);
            return;
        }
    };
    let audio = audio.clone();
    spawn_local(async move {
        match JsFuture::from(promise).await {
            Ok(_) => {
                with_engine(|engine| {
                    engine.played_ok = true;
                    engine.gate.note_played(kind);
                    if kind == Kind::Voice {
                        refresh_duck_target(engine);
                    }
                });
                sync_blocked_ui();
                if kind == Kind::Music && !prefs().music_on {
                    audio.set_muted(true);
                    let _ = audio.pause();
                    end_record(&audio, EndReason::Removed);
                } else {
                    ensure_mix_loop();
                }
            }
            Err(error) => handle_play_failure(&audio, &error, &media, kind),
        }
    });
}

/// Handles a synchronous or asynchronous `HTMLAudioElement::play()` rejection.
fn handle_play_failure(audio: &HtmlAudioElement, error: &JsValue, media: &str, kind: Kind) {
    let locked = is_lock(error);
    note_refusal(error, media, locked);
    end_record(audio, EndReason::Failed);
    if locked {
        let dropped_fading = with_engine(|engine| match kind {
            Kind::Music => {
                if engine
                    .music
                    .as_mut()
                    .is_some_and(|current| &current.audio == audio)
                {
                    engine.gate.note_blocked(Kind::Music);
                    engine.crossfade = None;
                    if let Some(current) = &mut engine.music {
                        current.gain = 1.0;
                        apply_music_deck_prefs(current, engine.prefs, engine.duck.gain());
                    }
                    return engine.fading_music.take();
                }
                None
            }
            Kind::Voice => {
                if engine
                    .active_voice
                    .as_ref()
                    .is_some_and(|current| &current.audio == audio)
                {
                    engine.gate.note_blocked(Kind::Voice);
                    refresh_duck_target(engine);
                }
                None
            }
            Kind::Effect => {
                engine.gate.note_blocked(Kind::Effect);
                None
            }
        });
        if let Some(fading) = dropped_fading {
            teardown_music_deck(fading, EndReason::Replaced);
        }
        if kind == Kind::Effect {
            release_effect(audio);
        }
        sync_blocked_ui();
        ensure_mix_loop();
        return;
    }
    match kind {
        Kind::Effect => release_effect(audio),
        Kind::Voice => fail_voice(audio),
        Kind::Music => {
            let dropped_fading = with_engine(|engine| {
                if engine
                    .music
                    .as_ref()
                    .is_some_and(|current| &current.audio == audio)
                {
                    engine.crossfade = None;
                    return engine.fading_music.take();
                }
                None
            });
            if let Some(fading) = dropped_fading {
                teardown_music_deck(fading, EndReason::Replaced);
            }
        }
    }
}

/// Records why a sound did not start. A lock is the browser waiting for someone to click the page.
fn note_refusal(error: &JsValue, media: &str, locked: bool) {
    if locked {
        note_error(format!(
            "'{media}' was blocked: the browser plays sound only after someone clicks the page"
        ));
    } else {
        note_error(format!("could not play '{media}': {}", js_message(error)));
    }
}

/// An effect or voice clip failed to load or play: let it go and advance the voice queue if needed.
fn on_effect_error(event: &Event) {
    let Some(audio) = event
        .target()
        .and_then(|target| target.dyn_into::<HtmlAudioElement>().ok())
    else {
        return;
    };
    note_error(format!("a sound did not load: {}", audio.src()));
    let is_voice = with_engine(|engine| {
        engine
            .active_voice
            .as_ref()
            .is_some_and(|current| current.audio == audio)
    });
    if is_voice {
        fail_voice(&audio);
    } else {
        release_effect(&audio);
    }
}

fn user_activation_seen() -> bool {
    // No window is no activation: the sound stays reported as locked.
    web_sys::window().is_some_and(|window| window.navigator().user_activation().has_been_active())
}

/// Called when the person clicks or presses a key on the page. Returns whether this changed what
/// the page can say about its sound. Blocked music and queued voice narration replay immediately.
pub fn unlock() -> bool {
    let (changed, music_retry, voice_retry) = with_engine(|engine| {
        let first = !std::mem::replace(&mut engine.gesture_seen, true);
        let actions = engine.gate.unlock();
        refresh_duck_target(engine);
        let music_retry = (actions.retry_music && engine.prefs.music_on)
            .then(|| {
                engine
                    .music
                    .as_ref()
                    .map(|deck| (deck.track.media.clone(), deck.audio.clone()))
            })
            .flatten();
        let voice_retry = actions
            .retry_voice
            .then(|| {
                engine
                    .active_voice
                    .as_ref()
                    .map(|voice| (voice.media.clone(), voice.audio.clone()))
            })
            .flatten();
        (first || actions.was_blocked, music_retry, voice_retry)
    });
    sync_blocked_ui();
    if let Some((media, audio)) = music_retry {
        start(&audio, media, Kind::Music);
    }
    if let Some((media, audio)) = voice_retry {
        start(&audio, media, Kind::Voice);
    }
    ensure_mix_loop();
    changed
}

pub fn state() -> AudioState {
    if with_engine(|engine| engine.gesture_seen || engine.played_ok) || user_activation_seen() {
        AudioState::Unlocked
    } else {
        AudioState::Locked
    }
}

/// Stops all music decks, ending their records with `reason`.
fn stop_music(reason: EndReason) {
    let (stopped, fading) = with_engine(|engine| {
        engine.gate.clear_music();
        engine.crossfade = None;
        (engine.music.take(), engine.fading_music.take())
    });
    sync_blocked_ui();
    if let Some(deck) = stopped {
        teardown_music_deck(deck, reason);
    }
    if let Some(deck) = fading {
        teardown_music_deck(deck, reason);
    }
}

/// Makes the music match what the scene wants for this device: nothing, the same song as before
/// (left alone, or with its volume and loop changed where it plays) or another song that
/// equal-power crossfades in over the old one.
pub fn sync_music(desired: Option<&Track>, device: Device) {
    let wanted = desired.filter(|track| track.target.plays_on(device));
    let change =
        with_engine(|engine| music_change(engine.music.as_ref().map(|deck| &deck.track), wanted));
    match change {
        MusicChange::Keep => {}
        MusicChange::Update {
            volume_percent,
            looping,
        } => {
            with_engine(|engine| {
                if let Some(deck) = &mut engine.music {
                    if let Err(error) = deck
                        .audio
                        .set_attribute(VOLUME_ATTRIBUTE, &volume_percent.to_string())
                    {
                        note_error(format!("could not mark the music: {}", js_message(&error)));
                    }
                    deck.track.volume_percent = volume_percent;
                    deck.track.looping = looping;
                    // Ramp nominal volume smoothly in `tick_audio_mix` instead of snapping in one
                    // frame, leaving any active crossfade uninterrupted.
                    deck.nominal_ramp.set_target(volume_percent);
                    if !deck.loop_handoff_started {
                        deck.audio.set_loop(looping);
                    }
                    if let Some(fading) = &mut engine.fading_music
                        && fading.track.media == deck.track.media
                    {
                        fading.track.volume_percent = volume_percent;
                        fading.nominal_ramp.set_target(volume_percent);
                    }
                }
            });
            ensure_mix_loop();
        }
        MusicChange::Stop => stop_music(EndReason::Removed),
        MusicChange::Replace => match wanted {
            Some(track) => replace_music(track),
            None => stop_music(EndReason::Replaced),
        },
    }
}

/// Replaces the current music deck with `track`, running a dual-deck equal-power crossfade when
/// an outgoing track is audibly playing so there is zero silence gap or abrupt cut.
fn replace_music(track: &Track) {
    let (current_prefs, duck_gain, can_crossfade) = with_engine(|engine| {
        let can_crossfade = engine.prefs.music_on
            && !engine.gate.music_blocked
            && engine
                .music
                .as_ref()
                .is_some_and(|deck| !deck.audio.paused());
        (engine.prefs, engine.duck.gain(), can_crossfade)
    });
    let initial_gain = if can_crossfade { 0.0 } else { 1.0 };
    let initial_nominal = NominalVolumeRamp::new(track.volume_percent);
    let audio = match new_music_audio(
        track,
        initial_nominal.current_percent(),
        current_prefs,
        duck_gain,
        initial_gain,
    ) {
        Ok(audio) => audio,
        Err(error) => {
            note_error(format!(
                "could not play '{}': {}",
                track.media,
                js_message(&error)
            ));
            return;
        }
    };
    let (dropped_main, dropped_fading, play_now) = with_engine(|engine| {
        let should_crossfade = engine.prefs.music_on
            && !engine.gate.music_blocked
            && engine
                .music
                .as_ref()
                .is_some_and(|deck| !deck.audio.paused());
        let (dropped_main, dropped_fading) = if should_crossfade {
            let old_fading = engine.fading_music.take();
            if let Some(outgoing) = engine.music.take() {
                outgoing.audio.set_loop(false);
                let outgoing_start_gain = outgoing.gain;
                engine.fading_music = Some(outgoing);
                engine.crossfade = Some(MusicCrossfade {
                    started_ms: now_ms(),
                    duration_ms: TRACK_CROSSFADE_MS,
                    outgoing_start_gain,
                    outgoing_end_reason: EndReason::Replaced,
                });
            }
            (None, old_fading)
        } else {
            engine.crossfade = None;
            (engine.music.take(), engine.fading_music.take())
        };
        let deck_gain = if should_crossfade { 0.0 } else { 1.0 };
        let new_deck = MusicDeck {
            track: track.clone(),
            audio: audio.clone(),
            nominal_ramp: initial_nominal,
            gain: deck_gain,
            loop_handoff_started: false,
        };
        apply_music_deck_prefs(&new_deck, engine.prefs, engine.duck.gain());
        engine.music = Some(new_deck);
        (dropped_main, dropped_fading, engine.prefs.music_on)
    });
    if let Some(deck) = dropped_main {
        teardown_music_deck(deck, EndReason::Replaced);
    }
    if let Some(deck) = dropped_fading {
        teardown_music_deck(deck, EndReason::Replaced);
    }
    // With the music off the song is kept, not played, so turning it on plays it.
    if play_now {
        start(&audio, track.media.clone(), Kind::Music);
        ensure_mix_loop();
    }
}

/// Plays each cue this page has not taken in yet, once. The first frame of a run of the host only
/// learns the count, so a page that opens does not replay old sounds; a count that is not newer
/// than the one taken in plays nothing.
pub fn play_cues(cues: &[Cue], cue_count: u64, device: Device) {
    let seen = with_engine(|engine| engine.seen_cue);
    let fresh = fresh_cues(seen, cue_count, cues, device);
    with_engine(|engine| {
        engine.seen_cue = Some(fresh.seen);
        engine.effects.retain(|audio| !audio.ended());
    });
    if fresh.missed > 0 {
        note_error(format!(
            "{} sounds were made while this page was not listening and are no longer kept",
            fresh.missed
        ));
    }
    for cue in fresh.play {
        with_engine(|engine| engine.last_cue = engine.last_cue.max(cue.id));
        if is_voice_cue(&cue.media) {
            let start_now = with_engine(|engine| {
                engine.voice_queue.enqueue(QueuedVoice {
                    id: cue.id,
                    media: cue.media.clone(),
                    volume_percent: cue.volume_percent,
                })
            });
            if let Some(voice) = start_now {
                play_voice(voice);
            }
            continue;
        }
        match new_audio(&cue.media, cue.volume_percent, false, false) {
            Ok(audio) => {
                hold_effect(&audio);
                start(&audio, cue.media.clone(), Kind::Effect);
            }
            Err(error) => note_error(format!(
                "could not play '{}': {}",
                cue.media,
                js_message(&error)
            )),
        }
    }
}

/// Keeps an effect until it is over, listening for it to fail to load. At most
/// `MAXIMUM_LIVE_EFFECTS` are held; the oldest is let go first.
fn hold_effect(audio: &HtmlAudioElement) {
    EFFECT_FAILED.with(|handler| {
        if let Err(error) =
            audio.add_event_listener_with_callback("error", handler.as_ref().unchecked_ref())
        {
            note_error(format!(
                "could not watch a sound for failure: {}",
                js_message(&error)
            ));
        }
    });
    let let_go = with_engine(|engine| {
        engine.effects.push(audio.clone());
        (engine.effects.len() > MAXIMUM_LIVE_EFFECTS).then(|| engine.effects.remove(0))
    });
    if let Some(oldest) = let_go {
        end_record(&oldest, EndReason::Expired);
    }
}

#[cfg(feature = "studio")]
pub fn status() -> Status {
    let state = state();
    with_engine(|engine| Status {
        state,
        last_cue: engine.last_cue,
        music: engine
            .music
            .as_ref()
            .filter(|deck| !deck.audio.paused() && !engine.gate.music_blocked)
            .map(|deck| deck.track.media.clone()),
    })
}

#[cfg(test)]
mod tests {
    use super::{AutoplayGate, Kind, UnlockActions, is_lock_error_name};
    use crate::sound_plan::{QueuedVoice, VoiceQueue};

    #[test]
    fn autoplay_gate_starts_unblocked_and_stays_unblocked_when_playback_succeeds() {
        let mut gate = AutoplayGate::default();
        assert!(!gate.is_blocked());
        gate.note_played(Kind::Music);
        gate.note_played(Kind::Voice);
        assert!(!gate.is_blocked());
        assert_eq!(
            gate.unlock(),
            UnlockActions {
                retry_music: false,
                retry_voice: false,
                was_blocked: false,
            }
        );
    }

    #[test]
    fn autoplay_gate_blocks_music_and_voice_and_unlock_requests_replay_of_both() {
        let mut gate = AutoplayGate::default();
        gate.note_blocked(Kind::Music);
        assert!(gate.is_blocked());
        gate.note_blocked(Kind::Voice);
        assert!(gate.is_blocked());

        let actions = gate.unlock();
        assert_eq!(
            actions,
            UnlockActions {
                retry_music: true,
                retry_voice: true,
                was_blocked: true,
            }
        );
        assert!(!gate.is_blocked());
        assert_eq!(
            gate.unlock(),
            UnlockActions {
                retry_music: false,
                retry_voice: false,
                was_blocked: false,
            },
            "a second gesture after unlock does not restart media"
        );
    }

    #[test]
    fn autoplay_blocked_voice_stays_retained_in_voice_queue_until_unlock_and_replays_fifo() {
        let mut gate = AutoplayGate::default();
        let mut queue = VoiceQueue::default();
        let opening = QueuedVoice {
            id: 1,
            media: "voice-1.mp3".to_owned(),
            volume_percent: 90,
        };
        let followup = QueuedVoice {
            id: 2,
            media: "voice-2.mp3".to_owned(),
            volume_percent: 90,
        };

        assert_eq!(queue.enqueue(opening.clone()), Some(opening));
        gate.note_blocked(Kind::Voice);
        assert!(gate.is_blocked());
        assert_eq!(queue.active(), Some(1));

        // Second narration arrives while first is blocked: retained behind clip 1, nothing dropped.
        assert_eq!(queue.enqueue(followup.clone()), None);
        assert_eq!(queue.active(), Some(1));
        assert_eq!(queue.pending_len(), 1);

        // User gesture unlocks and replays active clip 1 without losing clip 2.
        let actions = gate.unlock();
        assert!(actions.retry_voice);
        assert!(!actions.retry_music);
        assert!(actions.was_blocked);
        assert!(!gate.is_blocked());
        assert_eq!(queue.active(), Some(1));
        assert_eq!(queue.pending_len(), 1);

        // Once clip 1 finishes playing, clip 2 starts next in FIFO order.
        assert_eq!(queue.finish(1), Some(followup));
        assert_eq!(queue.active(), Some(2));
        assert_eq!(queue.finish(2), None);
        assert_eq!(queue.active(), None);
    }

    #[test]
    fn clearing_music_or_voice_only_unblocks_when_no_other_blocked_media_remains() {
        let mut gate = AutoplayGate::default();
        gate.note_blocked(Kind::Music);
        gate.note_blocked(Kind::Voice);
        gate.clear_music();
        assert!(gate.is_blocked(), "blocked voice still awaits unlock");
        gate.clear_voice();
        assert!(!gate.is_blocked());

        gate.note_blocked(Kind::Effect);
        assert!(gate.is_blocked());
        gate.note_played(Kind::Voice);
        assert!(!gate.is_blocked());
    }

    #[test]
    fn not_allowed_error_name_matches_only_browser_autoplay_lock() {
        assert!(is_lock_error_name("NotAllowedError"));
        assert!(!is_lock_error_name("NotSupportedError"));
        assert!(!is_lock_error_name("AbortError"));
        assert!(!is_lock_error_name(""));
    }
}
