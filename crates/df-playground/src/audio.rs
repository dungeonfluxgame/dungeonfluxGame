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
    AudioPrefs, MusicChange, QueuedVoice, VoiceQueue, fresh_cues, is_voice_cue, music_change,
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
    music: Option<(Track, HtmlAudioElement)>,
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

    let action = with_engine(|engine| {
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
        let Some((track, audio)) = &engine.music else {
            return MusicAction::None;
        };
        apply_prefs(audio, &prefs, true);
        if prefs.music_on {
            if before.music_on != prefs.music_on || audio.paused() {
                MusicAction::Start(track.media.clone(), audio.clone())
            } else {
                MusicAction::None
            }
        } else if before.music_on != prefs.music_on || !audio.paused() {
            MusicAction::Pause(audio.clone())
        } else {
            MusicAction::None
        }
    });
    sync_blocked_ui();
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
        engine.active_voice.take()
    });
    sync_blocked_ui();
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
        engine.voice_queue.finish(voice.id)
    });
    sync_blocked_ui();
    if let Some(next) = next {
        play_voice(next);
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
                });
                start(&audio, media, Kind::Voice);
                return;
            }
            Err(error) => {
                note_error(format!(
                    "could not play '{}': {}",
                    voice.media,
                    js_message(&error)
                ));
                let next = with_engine(|engine| engine.voice_queue.finish(voice.id));
                match next {
                    Some(queued) => voice = queued,
                    None => return,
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
                });
                sync_blocked_ui();
                if kind == Kind::Music && !prefs().music_on {
                    audio.set_muted(true);
                    let _ = audio.pause();
                    end_record(&audio, EndReason::Removed);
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
        with_engine(|engine| match kind {
            Kind::Music => {
                if engine
                    .music
                    .as_ref()
                    .is_some_and(|(_, current)| current == audio)
                {
                    engine.gate.note_blocked(Kind::Music);
                }
            }
            Kind::Voice => {
                if engine
                    .active_voice
                    .as_ref()
                    .is_some_and(|current| &current.audio == audio)
                {
                    engine.gate.note_blocked(Kind::Voice);
                }
            }
            Kind::Effect => engine.gate.note_blocked(Kind::Effect),
        });
        if kind == Kind::Effect {
            release_effect(audio);
        }
        sync_blocked_ui();
        return;
    }
    match kind {
        Kind::Effect => release_effect(audio),
        Kind::Voice => fail_voice(audio),
        Kind::Music => {}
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
        let music_retry = (actions.retry_music && engine.prefs.music_on)
            .then(|| {
                engine
                    .music
                    .as_ref()
                    .map(|(track, audio)| (track.media.clone(), audio.clone()))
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
    changed
}

pub fn state() -> AudioState {
    if with_engine(|engine| engine.gesture_seen || engine.played_ok) || user_activation_seen() {
        AudioState::Unlocked
    } else {
        AudioState::Locked
    }
}

/// Stops the music, ending its record with `reason`.
fn stop_music(reason: EndReason) {
    let stopped = with_engine(|engine| {
        engine.gate.clear_music();
        engine.music.take()
    });
    sync_blocked_ui();
    if let Some((_, audio)) = stopped {
        end_record(&audio, reason);
        // A pause that fails leaves nothing playing that the next line does not also drop.
        if let Err(error) = audio.pause() {
            note_error(format!("could not pause the music: {}", js_message(&error)));
        }
        audio.set_src("");
    }
}

/// Makes the music match what the scene wants for this device: nothing, the same song as before
/// (left alone, or with its volume and loop changed where it plays) or another song that replaces
/// the old one.
pub fn sync_music(desired: Option<&Track>, device: Device) {
    let wanted = desired.filter(|track| track.target.plays_on(device));
    let change =
        with_engine(|engine| music_change(engine.music.as_ref().map(|(track, _)| track), wanted));
    match change {
        MusicChange::Keep => {}
        MusicChange::Update {
            volume_percent,
            looping,
        } => with_engine(|engine| {
            if let Some((track, audio)) = &mut engine.music {
                if let Err(error) =
                    audio.set_attribute(VOLUME_ATTRIBUTE, &volume_percent.to_string())
                {
                    note_error(format!("could not mark the music: {}", js_message(&error)));
                }
                audio.set_volume(engine.prefs.volume_for(volume_percent));
                audio.set_loop(looping);
                track.volume_percent = volume_percent;
                track.looping = looping;
            }
        }),
        MusicChange::Stop => stop_music(EndReason::Removed),
        MusicChange::Replace => {
            stop_music(EndReason::Replaced);
            if let Some(track) = wanted {
                start_music(track);
            }
        }
    }
}

fn start_music(track: &Track) {
    match new_audio(&track.media, track.volume_percent, track.looping, true) {
        Ok(audio) => {
            with_engine(|engine| engine.music = Some((track.clone(), audio.clone())));
            // With the music off the song is kept, not played, so turning it on plays it.
            if prefs().music_on {
                start(&audio, track.media.clone(), Kind::Music);
            }
        }
        Err(error) => note_error(format!(
            "could not play '{}': {}",
            track.media,
            js_message(&error)
        )),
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
            .filter(|(_, audio)| !audio.paused() && !engine.gate.music_blocked)
            .map(|(track, _)| track.media.clone()),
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
