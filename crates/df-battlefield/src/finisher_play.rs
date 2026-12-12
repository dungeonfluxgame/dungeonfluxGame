//! Finishing-move clips on the TV (`finisher` decides when each plays): a letterboxed frame over
//! the battlefield with the attacker's name and the move, fading in and out; a clip in the recap
//! after the battle carries a "Finishing moves" kicker. Escape or the Skip button ends a clip. The
//! battle's own music and sounds keep playing, so the video is always muted and says so ("Muted"
//! for a clip with a sound track, "No sound" for one without). Each play, end and skip is reported
//! to the host for its `BATTLE finisher` lines.
//! The page reads the host's list once a second and stops when the finisher is off.
use std::cell::Cell;
use std::rc::Rc;

use js_sys::{Function, Promise, Reflect};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{Document, Element, Event, EventTarget, HtmlElement, KeyboardEvent, Window};

use crate::app::sleep_ms;
use crate::fetch;
use crate::finisher::{
    FADE_MS, FinisherCue, FinisherEntry, FinisherList, FinisherLogEntry, FinisherLogReport,
    FinisherPhase, FinisherQueue, FinisherReason, MAXIMUM_SHOW_MS, clip_address, list_address,
    log_address,
};
use crate::hud::{element, text_child};

/// The page looks at the clip this often, in milliseconds.
const TICK_MS: u32 = 250;
/// Active polling cadence when a finisher is pending, queued, or playing (1 second).
const ACTIVE_LIST_EVERY_TICKS: u32 = 4;
/// Idle polling cadence when no finisher activity has been signalled (10 seconds).
const IDLE_LIST_EVERY_TICKS: u32 = 40;
/// The name of the error `play()` refuses an unplayable source with (a DOM exception name).
const UNPLAYABLE_ERROR: &str = "NotSupportedError";
/// The class that shows the frame (`static/battle-theme.css`).
const SHOWN_CLASS: &str = "finisher-on";
/// The class that marks a recap clip and shows its kicker.
const RECAP_CLASS: &str = "finisher-recap";
/// The recap's kicker above the attacker's name.
const RECAP_KICKER: &str = "Finishing moves";
/// The note on a clip with a sound track, and on one without.
const MUTED_NOTE: &str = "Muted";
const SILENT_NOTE: &str = "No sound";

/// How a clip on screen ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// It played to its end.
    Played,
    /// The viewer skipped it.
    Viewer,
    /// The video could not play.
    Broken,
}

/// The clip on screen.
struct Showing {
    id: u64,
    started_ms: f64,
    /// When the frame finishes fading out, once the clip has ended.
    gone_at_ms: Option<f64>,
}

/// The frame and what it shows.
struct Player {
    level: String,
    window: Window,
    root: HtmlElement,
    video: Element,
    name: HtmlElement,
    move_line: HtmlElement,
    note: HtmlElement,
    queue: FinisherQueue,
    showing: Option<Showing>,
    /// Set by the video's and the viewer's listeners; read on the next look.
    ending: Rc<Cell<Option<Ending>>>,
    /// Signalled by the battlefield app when a lethal blow or battle end occurs so polling wakes
    /// immediately instead of waiting for the idle backoff window.
    wake: Rc<Cell<bool>>,
    /// Remaining ticks of fast 1s polling after a wake or active clip before backing off to idle.
    active_ticks: u32,
    log: Vec<FinisherLogEntry>,
}

/// Puts the finisher frame on the page for `level` and starts reading its clips, waking
/// immediately whenever `wake` is set.
pub(crate) fn start(
    document: &Document,
    window: &Window,
    level: &str,
    wake: Rc<Cell<bool>>,
) -> Result<(), String> {
    let refused = || "the page refused the finisher frame".to_owned();
    let root = element(document, "div", "finisher").ok_or_else(refused)?;
    root.set_attribute("aria-hidden", "true")
        .map_err(|_| refused())?;
    let frame = element(document, "div", "finisher-frame").ok_or_else(refused)?;
    let video = document.create_element("video").map_err(|_| refused())?;
    video.set_class_name("finisher-video");
    for attribute in ["muted", "playsinline"] {
        video.set_attribute(attribute, "").map_err(|_| refused())?;
    }
    // The property, not only the attribute, lets a muted video start on its own.
    Reflect::set(&video, &JsValue::from_str("muted"), &JsValue::TRUE).map_err(|_| refused())?;
    frame.append_child(&video).map_err(|_| refused())?;
    let title = element(document, "div", "finisher-title").ok_or_else(refused)?;
    text_child(document, &title, "div", "finisher-kicker", RECAP_KICKER).ok_or_else(refused)?;
    let name = text_child(document, &title, "div", "finisher-name", "").ok_or_else(refused)?;
    let move_line = text_child(document, &title, "div", "finisher-move", "").ok_or_else(refused)?;
    frame.append_child(&title).map_err(|_| refused())?;
    let skip = element(document, "button", "bt-button finisher-skip").ok_or_else(refused)?;
    skip.set_text_content(Some("Skip (Esc)"));
    frame.append_child(&skip).map_err(|_| refused())?;
    let note =
        text_child(document, &frame, "div", "finisher-note", SILENT_NOTE).ok_or_else(refused)?;
    root.append_child(&frame).map_err(|_| refused())?;
    document
        .body()
        .ok_or_else(refused)?
        .append_child(&root)
        .map_err(|_| refused())?;
    let ending = Rc::new(Cell::new(None));
    let mut listeners = Listeners::default();
    listeners.add(video.as_ref(), "ended", &ending, |_| Some(Ending::Played))?;
    listeners.add(video.as_ref(), "error", &ending, |_| Some(Ending::Broken))?;
    listeners.add(skip.as_ref(), "click", &ending, |_| Some(Ending::Viewer))?;
    listeners.add(window.as_ref(), "keydown", &ending, |event| {
        let key = event.dyn_ref::<KeyboardEvent>()?.key();
        (key == "Escape").then_some(Ending::Viewer)
    })?;
    let player = Player {
        level: level.to_owned(),
        window: window.clone(),
        root,
        video,
        name,
        move_line,
        note,
        queue: FinisherQueue::default(),
        showing: None,
        ending,
        wake,
        active_ticks: 0,
        log: Vec::new(),
    };
    spawn_local(run(player, listeners));
    Ok(())
}

/// One listener: what it listens on, for which event.
struct Held {
    target: EventTarget,
    kind: &'static str,
    listener: Closure<dyn FnMut(Event)>,
}

/// The frame's listeners, removed when the page stops reading clips.
#[derive(Default)]
struct Listeners {
    held: Vec<Held>,
}

impl Listeners {
    /// Listens for `kind` on `target`; `ending` tells what the event means, if anything.
    fn add(
        &mut self,
        target: &EventTarget,
        kind: &'static str,
        ending: &Rc<Cell<Option<Ending>>>,
        means: impl Fn(&Event) -> Option<Ending> + 'static,
    ) -> Result<(), String> {
        let ending = Rc::clone(ending);
        let listener = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if let Some(meant) = means(&event) {
                ending.set(Some(meant));
            }
        });
        target
            .add_event_listener_with_callback(kind, listener.as_ref().unchecked_ref())
            .map_err(|_| format!("the page refused the finisher's {kind} listener"))?;
        self.held.push(Held {
            target: target.clone(),
            kind,
            listener,
        });
        Ok(())
    }

    fn remove(self) {
        for Held {
            target,
            kind,
            listener,
        } in self.held
        {
            // A listener the page no longer has needs no removing.
            let _ =
                target.remove_event_listener_with_callback(kind, listener.as_ref().unchecked_ref());
        }
    }
}

/// Looks at the clip every tick and reads the list on demand: every second while a finisher is
/// active or recently triggered, backing off to every 10 seconds when idle, and stopping when
/// disabled.
async fn run(mut player: Player, listeners: Listeners) {
    let mut ticks_since_poll = IDLE_LIST_EVERY_TICKS;
    loop {
        let woken = player.wake.replace(false);
        if woken {
            // Stay on fast 1s polling for 20 seconds after a lethal blow / battle end.
            player.active_ticks = 80;
        }
        let cadence = if player.showing.is_some() || player.active_ticks > 0 {
            ACTIVE_LIST_EVERY_TICKS
        } else {
            IDLE_LIST_EVERY_TICKS
        };
        if woken || ticks_since_poll >= cadence {
            ticks_since_poll = 0;
            match fetch::json::<FinisherList>(&list_address(&player.level)).await {
                Ok(list) if !list.enabled => break,
                Ok(list) => {
                    if !list.finishers.is_empty() {
                        player.active_ticks = player.active_ticks.max(40);
                    }
                    player.read(&list);
                }
                // A missed read is tried again on the next poll tick.
                Err(_) => {}
            }
        }
        player.look();
        player.report().await;
        player.active_ticks = player.active_ticks.saturating_sub(1);
        ticks_since_poll = ticks_since_poll.saturating_add(1);
        sleep_ms(&player.window, TICK_MS).await;
    }
    listeners.remove();
    player.root.remove();
}

impl Player {
    fn now_ms(&self) -> f64 {
        self.window.performance().map_or(0.0, |clock| clock.now())
    }

    /// Acts on the cues `list` gives now.
    fn read(&mut self, list: &FinisherList) {
        let now_ms = self.now_ms();
        for cue in self.queue.cues(list, now_ms) {
            match cue {
                FinisherCue::Play {
                    entry,
                    waited_ms,
                    recap,
                } => self.play(&entry, waited_ms, recap, now_ms),
                FinisherCue::Skip {
                    id,
                    reason,
                    waited_ms,
                } => self.log.push(FinisherLogEntry {
                    id,
                    phase: FinisherPhase::Skipped,
                    reason: Some(reason),
                    waited_ms,
                    duration_ms: 0.0,
                }),
            }
        }
    }

    /// Shows `entry`'s clip, `waited_ms` after the page first saw it; `recap` in the recap.
    fn play(&mut self, entry: &FinisherEntry, waited_ms: f64, recap: bool, now_ms: f64) {
        let Some(clip) = &entry.clip else {
            return;
        };
        self.ending.set(None);
        let _ = self.root.class_list().toggle_with_force(RECAP_CLASS, recap);
        self.note
            .set_text_content(Some(if entry.audio { MUTED_NOTE } else { SILENT_NOTE }));
        self.name.set_text_content(Some(&entry.attacker));
        let move_text = match &entry.move_name {
            Some(name) => {
                let mut letters = name.chars();
                let first: String = letters
                    .next()
                    .into_iter()
                    .flat_map(char::to_uppercase)
                    .collect();
                format!(
                    "{first}{}, the finishing blow on {}",
                    letters.as_str(),
                    entry.target
                )
            }
            None => format!("The finishing blow on {}", entry.target),
        };
        self.move_line.set_text_content(Some(&move_text));
        let started = self
            .video
            .set_attribute("src", &fetch::scoped(&clip_address(clip)))
            .is_ok()
            && self.call_video("play").is_some_and(|promise| {
                let ending = Rc::clone(&self.ending);
                spawn_local(async move {
                    // Only a source the browser cannot play ends the clip here; a play paused by
                    // the browser (a hidden page saving power) resumes or runs into
                    // `MAXIMUM_SHOW_MS`.
                    if let Err(refusal) = JsFuture::from(promise).await {
                        let name = Reflect::get(&refusal, &JsValue::from_str("name"))
                            .ok()
                            .and_then(|name| name.as_string());
                        if name.as_deref() == Some(UNPLAYABLE_ERROR) {
                            ending.set(Some(Ending::Broken));
                        }
                    }
                });
                true
            });
        if !started {
            self.ending.set(Some(Ending::Broken));
        }
        // Shown now: the frame fades in while the first frames load.
        let _ = self.root.class_list().add_1(SHOWN_CLASS);
        self.showing = Some(Showing {
            id: entry.id,
            started_ms: now_ms,
            gone_at_ms: None,
        });
        self.log.push(FinisherLogEntry {
            id: entry.id,
            phase: FinisherPhase::Play,
            reason: recap.then_some(FinisherReason::LateRecap),
            waited_ms,
            duration_ms: 0.0,
        });
    }

    /// Ends the clip on screen when it has ended, and clears the frame once it has faded out.
    fn look(&mut self) {
        let now_ms = self.now_ms();
        let Some(showing) = &mut self.showing else {
            return;
        };
        if let Some(gone_at_ms) = showing.gone_at_ms {
            if now_ms >= gone_at_ms {
                let _ = self.video.remove_attribute("src");
                let _ = self.call_video("load");
                self.showing = None;
                self.queue.finished();
            }
            return;
        }
        let shown_ms = now_ms - showing.started_ms;
        let reason = match self.ending.take() {
            None if shown_ms < MAXIMUM_SHOW_MS => return,
            None => Some(FinisherReason::Stalled),
            Some(Ending::Played) => None,
            Some(Ending::Viewer) => Some(FinisherReason::Viewer),
            Some(Ending::Broken) => Some(FinisherReason::InvalidClip),
        };
        showing.gone_at_ms = Some(now_ms + FADE_MS);
        let id = showing.id;
        let _ = self.call_video("pause");
        let _ = self.root.class_list().remove_1(SHOWN_CLASS);
        self.log.push(FinisherLogEntry {
            id,
            phase: FinisherPhase::End,
            reason,
            waited_ms: 0.0,
            duration_ms: shown_ms,
        });
    }

    /// Calls the video's method `name` (`play`, `pause`, `load`); its answer.
    fn call_video(&self, name: &str) -> Option<Promise> {
        let method: Function = Reflect::get(&self.video, &JsValue::from_str(name))
            .ok()?
            .dyn_into()
            .ok()?;
        method.call0(&self.video).ok()?.dyn_into().ok()
    }

    /// Sends the host what the page did since the last report.
    async fn report(&mut self) {
        if self.log.is_empty() {
            return;
        }
        let report = FinisherLogReport {
            entries: std::mem::take(&mut self.log),
        };
        let Ok(body) = serde_json::to_string(&report) else {
            return;
        };
        // A lost report loses its log lines only; the clips play on.
        let _ = fetch::post_text(&log_address(&self.level), &body).await;
    }
}
