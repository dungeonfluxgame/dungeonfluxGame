//! The battle replay's timeline: what the host sends about it, the addresses that move through it
//! (the host's `replay` module), and, on the page, the timeline bar that draws it. The host
//! records every battle and owns the timeline; the bar only draws what the host sends and posts
//! seek, step, play and resume requests.
//!
//! The position is a count of recorded steps: step `n` is the battle after its `n`-th tick (one
//! action, or one answer to a reaction offer); step 0 is the battle as it started.

use serde::{Deserialize, Serialize};

/// The timeline's routes. Route patterns use axum's syntax; the page builds addresses with the
/// functions below.
pub mod path {
    /// GET: a level's timeline, a [`super::TimelineView`].
    pub const TIMELINE: &str = "/battle/timeline/{level}";
    /// POST `?level=<id>&` one of `step=<n>`, `event=<seq>`, `steps=<±n>`, `turns=<±n>` or
    /// `end=true`: move the battle to that point of its recording, re-simulating from the nearest
    /// turn start before it. Answers a [`super::TimelineView`].
    pub const SEEK: &str = "/dev/battle/timeline/seek";
    /// POST `?level=<id>`: play on live from the point shown, in a new replay that branches from
    /// the old one (the old file stays as it was). Answers a [`super::TimelineView`].
    pub const RESUME: &str = "/dev/battle/timeline/resume";
    /// GET `?level=<id>`: the saved replays (of that level), a [`super::ReplayList`].
    pub const REPLAYS: &str = "/battle/replays";
    /// POST `?level=<id>&id=<replay>`: load a saved replay of that level at its step 0, paused.
    /// Answers a [`super::TimelineView`].
    pub const LOAD: &str = "/dev/battle/replays/load";
}

/// Where a seek goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SeekTarget {
    /// That step (clamped to the recording's end).
    Step(u32),
    /// The step whose tick added the feed event with this `seq`.
    Event(u64),
    /// This many steps on (negative: back).
    Steps(i32),
    /// To the start of the turn this many turns on (negative: back; -1 from inside a turn goes to
    /// its start).
    Turns(i32),
    /// The recording's last step: live play when nothing diverged.
    End,
}

impl SeekTarget {
    /// The target's query parameter, as [`path::SEEK`] reads it.
    pub fn query(self) -> String {
        match self {
            Self::Step(step) => format!("step={step}"),
            Self::Event(seq) => format!("event={seq}"),
            Self::Steps(count) => format!("steps={count}"),
            Self::Turns(count) => format!("turns={count}"),
            Self::End => "end=true".to_owned(),
        }
    }
}

/// The address of `level`'s timeline.
pub fn timeline_address(level: &str) -> String {
    format!("/battle/timeline/{level}")
}

/// The address that seeks `level`'s battle to `target`.
pub fn seek_address(level: &str, target: SeekTarget) -> String {
    format!("{}?level={level}&{}", path::SEEK, target.query())
}

/// The address that resumes live play of `level`'s battle from the point shown.
pub fn resume_address(level: &str) -> String {
    format!("{}?level={level}", path::RESUME)
}

/// The address of `level`'s saved replays.
pub fn replays_address(level: &str) -> String {
    format!("{}?level={level}", path::REPLAYS)
}

/// The address that loads replay `id` on `level`.
pub fn load_address(level: &str, id: &str) -> String {
    format!("{}?level={level}&id={id}", path::LOAD)
}

/// Whether the battle shown is the recording's newest point or an earlier one.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum TimelineMode {
    /// At the newest step: paced ticks play on and are recorded.
    Live,
    /// At an earlier step: playing re-simulates the recorded steps.
    Review,
    /// A re-simulated step did not match the recording; the battle shows the new outcome.
    Diverged,
}

/// A level's replay timeline.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct TimelineView {
    /// The replay being shown: its file is `<id>.jsonl` in the host's replay folder.
    pub replay: String,
    /// The replay it branched from, if it did.
    pub parent: Option<String>,
    pub level: String,
    pub mode: TimelineMode,
    /// The step shown.
    pub position: u32,
    /// The recording's last step.
    pub end: u32,
    /// Whether paced ticks play (review or live); false while paused.
    pub playing: bool,
    pub tick_ms: u32,
    /// Every recorded step, oldest first.
    pub steps: Vec<TimelineStep>,
    pub divergence: Option<DivergenceView>,
    /// The battle scripts differ from the ones the replay was recorded with, so re-simulating
    /// may diverge.
    pub scripts_changed: bool,
    /// A recording problem that does not stop the battle (the file could not be written).
    pub problem: Option<String>,
}

/// One recorded step: one tick of the battle.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
pub struct TimelineStep {
    pub step: u32,
    /// The round after the step.
    pub round: u32,
    /// The combatant whose decision the step played (or whose turn it was).
    pub actor: Option<String>,
    /// The step began a new turn: the battle is checkpointed after it.
    pub turn_start: bool,
    /// The `seq` of the step's first feed event, when it added any.
    pub first_event: Option<u64>,
    /// How many feed events the step added.
    pub events: u32,
}

/// Where and how a re-simulation differed from its recording.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
pub struct DivergenceView {
    pub step: u32,
    /// What differed first: `decision 1`, `roll 2`, `event 3`, `error` or `ran`.
    pub what: String,
    /// The recording's, as JSON (shortened).
    pub expected: String,
    /// The re-simulation's, as JSON (shortened).
    pub found: String,
}

/// The saved replays.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ReplayList {
    /// Newest first.
    pub replays: Vec<ReplayEntry>,
}

/// One saved replay.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
pub struct ReplayEntry {
    pub id: String,
    pub level: String,
    /// When its recording began, in milliseconds since the Unix epoch.
    pub recorded_at_ms: u64,
    pub parent: Option<String>,
    pub bytes: u64,
}

#[cfg(target_arch = "wasm32")]
pub(crate) use bar::start_bar;

/// The timeline bar, a section of the HUD panel under the level picker (open; its heading shows
/// the mode): buttons, a scrubber with a mark at each turn start (taller and gold at a new round),
/// the step, round and actor, the replay, a divergence in red, and the saved replays to load.
/// Keys: `,` `.` a step, `[` `]` a turn, Shift+Home and Shift+End the start and the end, Space
/// play or pause. The look is the page's (`timeline-*` classes in `static/index.html`).
#[cfg(target_arch = "wasm32")]
mod bar {
    use std::cell::RefCell;
    use std::rc::Rc;

    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen_futures::spawn_local;
    use web_sys::{
        Document, Event, EventTarget, HtmlElement, HtmlInputElement, HtmlOptionElement,
        HtmlSelectElement, KeyboardEvent, Window,
    };

    use super::{
        ReplayList, SeekTarget, TimelineMode, TimelineView, load_address, replays_address,
        resume_address, seek_address, timeline_address,
    };
    use crate::fetch::{self, FetchError};
    use crate::hud::{element, key_row, text_child};
    use crate::wire::{DevReply, dev_address, path};

    /// How often the bar reads the timeline, in milliseconds.
    const READ_EVERY_MS: i32 = 500;
    /// The bar's keys and what each does, as its key list shows them.
    const KEYS: [(&str, &str); 4] = [
        (", .", "A step back or on"),
        ("[ ]", "A turn back or on"),
        ("Shift+Home Shift+End", "The start or the end"),
        ("Space", "Play or pause"),
    ];

    /// What a button or key asks the host for.
    #[derive(Clone, Copy)]
    enum Action {
        Seek(SeekTarget),
        Play,
        Resume,
        Load,
    }

    type Listener = Closure<dyn FnMut(Event)>;

    struct Bar {
        level: String,
        document: Document,
        scrubber: HtmlInputElement,
        marks: HtmlElement,
        /// The mode on the section's heading.
        mode: HtmlElement,
        status: HtmlElement,
        /// The replay shown and the one it branched from.
        replay: HtmlElement,
        problem: HtmlElement,
        play: HtmlElement,
        replays: HtmlSelectElement,
        /// The scrubber is held: reads leave it where it is until it is let go.
        dragging: bool,
        /// The replay and step count the marks were drawn for.
        marked: Option<(String, u32)>,
        /// The replay the list of saved replays was read for.
        listed_for: Option<String>,
        /// Reads the battle again after the timeline moved.
        refresh: Rc<dyn Fn()>,
        /// The bar's listeners and read timer, for the page's life (they hold the bar).
        listeners: Vec<Listener>,
        timer: Option<Closure<dyn FnMut()>>,
    }

    /// Puts the bar on the page for `level`; `refresh` reads the battle again after each move.
    pub(crate) fn start_bar(
        document: &Document,
        window: &Window,
        level: &str,
        refresh: Rc<dyn Fn()>,
    ) -> Result<(), String> {
        build(document, window, level, refresh)
            .ok_or_else(|| "the page refused the timeline bar".to_owned())
    }

    fn build(
        document: &Document,
        window: &Window,
        level: &str,
        refresh: Rc<dyn Fn()>,
    ) -> Option<()> {
        let root = element(document, "details", "timeline hud-section")?;
        root.set_attribute("open", "").ok()?;
        let heading = element(document, "summary", "timeline-heading")?;
        text_child(document, &heading, "span", "", "Replay")?;
        let mode = text_child(document, &heading, "span", "timeline-mode", "")?;
        root.append_child(&heading).ok()?;
        let buttons = element(document, "div", "timeline-buttons")?;
        let scrubber: HtmlInputElement = document.create_element("input").ok()?.dyn_into().ok()?;
        scrubber.set_type("range");
        scrubber.set_min("0");
        scrubber.set_max("0");
        scrubber.set_step("1");
        scrubber.set_class_name("timeline-scrubber");
        scrubber.set_title("Drag to a step");
        let track = element(document, "div", "timeline-track")?;
        let marks = element(document, "div", "timeline-marks")?;
        let status = element(document, "div", "timeline-status")?;
        let replay = element(document, "div", "timeline-replay")?;
        let problem = element(document, "div", "timeline-problem")?;
        let saved = element(document, "div", "timeline-saved")?;
        let replays: HtmlSelectElement =
            element(document, "select", "bt-select")?.dyn_into().ok()?;
        replays.set_title("Saved replays");
        let play = element(document, "button", "bt-button bt-gold timeline-play")?;
        play.set_text_content(Some("Play"));
        let bar = Rc::new(RefCell::new(Bar {
            level: level.to_owned(),
            document: document.clone(),
            scrubber: scrubber.clone(),
            marks: marks.clone(),
            mode,
            status: status.clone(),
            replay: replay.clone(),
            problem: problem.clone(),
            play: play.clone(),
            replays: replays.clone(),
            dragging: false,
            marked: None,
            listed_for: None,
            refresh,
            listeners: Vec::new(),
            timer: None,
        }));
        let moves = [
            (
                "\u{21e4}",
                Action::Seek(SeekTarget::Step(0)),
                "The start (Shift+Home)",
            ),
            (
                "\u{00ab}",
                Action::Seek(SeekTarget::Turns(-1)),
                "A turn back ([)",
            ),
            (
                "\u{2039}",
                Action::Seek(SeekTarget::Steps(-1)),
                "A step back (,)",
            ),
        ];
        let onward = [
            (
                "\u{203a}",
                Action::Seek(SeekTarget::Steps(1)),
                "A step on (.)",
            ),
            (
                "\u{00bb}",
                Action::Seek(SeekTarget::Turns(1)),
                "A turn on (])",
            ),
            (
                "\u{21e5}",
                Action::Seek(SeekTarget::End),
                "The end: live play (Shift+End)",
            ),
        ];
        for (label, action, title) in moves {
            let made = button(&bar, label, title, action)?;
            buttons.append_child(&made).ok()?;
        }
        play.set_title("Play or pause (Space)");
        on(&bar, &play, "click", |bar, event| {
            pressed(bar, event, Action::Play)
        })?;
        buttons.append_child(&play).ok()?;
        for (label, action, title) in onward {
            let made = button(&bar, label, title, action)?;
            buttons.append_child(&made).ok()?;
        }
        on(&bar, &scrubber, "input", |bar, _| {
            bar.borrow_mut().dragging = true
        })?;
        on(&bar, &scrubber, "change", |bar, _| {
            let step = {
                let mut shown = bar.borrow_mut();
                shown.dragging = false;
                shown.scrubber.value().parse::<u32>().ok()
            };
            if let Some(step) = step {
                act(bar, Action::Seek(SeekTarget::Step(step)));
            }
        })?;
        let resume = button(
            &bar,
            "Play on from here",
            "Play on live from the step shown, as a new replay",
            Action::Resume,
        )?;
        resume.set_class_name("bt-button timeline-resume");
        saved.append_child(&replays).ok()?;
        let load = button(&bar, "Load", "Load the saved replay picked", Action::Load)?;
        saved.append_child(&load).ok()?;
        track.append_child(&marks).ok()?;
        track.append_child(&scrubber).ok()?;
        for part in [
            &buttons, &track, &status, &problem, &resume, &replay, &saved,
        ] {
            root.append_child(part).ok()?;
        }
        let hud = document.query_selector(".hud").ok()??;
        hud.append_child(&root).ok()?;
        // The bar's keys join the panel's key list.
        let keys = hud.query_selector(".key-list").ok()??;
        for (key, does) in KEYS {
            key_row(document, &keys, key, does)?;
        }
        on(&bar, window, "keydown", key)?;
        let reader = Rc::clone(&bar);
        let timer = Closure::<dyn FnMut()>::new(move || read_timeline(&reader));
        window
            .set_interval_with_callback_and_timeout_and_arguments_0(
                timer.as_ref().unchecked_ref(),
                READ_EVERY_MS,
            )
            .ok()?;
        bar.borrow_mut().timer = Some(timer);
        read_timeline(&bar);
        Some(())
    }

    /// A button that asks for `action`.
    fn button(
        bar: &Rc<RefCell<Bar>>,
        label: &str,
        title: &str,
        action: Action,
    ) -> Option<HtmlElement> {
        let document = bar.borrow().document.clone();
        let button = element(&document, "button", "bt-button timeline-button")?;
        button.set_text_content(Some(label));
        button.set_title(title);
        on(bar, &button, "click", move |bar, event| {
            pressed(bar, event, action)
        })?;
        Some(button)
    }

    /// A click: the button gives the focus back, so Space is the bar's key again.
    fn pressed(bar: &Rc<RefCell<Bar>>, event: &Event, action: Action) {
        if let Some(button) = event
            .current_target()
            .and_then(|target| target.dyn_into::<HtmlElement>().ok())
        {
            // A button that keeps the focus only means Space presses it as well.
            let _ = button.blur();
        }
        act(bar, action);
    }

    fn key(bar: &Rc<RefCell<Bar>>, event: &Event) {
        let Some(event) = event.dyn_ref::<KeyboardEvent>() else {
            return;
        };
        if event.ctrl_key() || event.meta_key() || event.alt_key() {
            return;
        }
        // The key's character, so the bar's keys are the same on every keyboard layout.
        let action = match (event.key().as_str(), event.shift_key()) {
            (",", _) => Action::Seek(SeekTarget::Steps(-1)),
            (".", _) => Action::Seek(SeekTarget::Steps(1)),
            ("[", _) => Action::Seek(SeekTarget::Turns(-1)),
            ("]", _) => Action::Seek(SeekTarget::Turns(1)),
            ("Home", true) => Action::Seek(SeekTarget::Step(0)),
            ("End", true) => Action::Seek(SeekTarget::End),
            (" ", false) if !event.repeat() => Action::Play,
            _ => return,
        };
        event.prevent_default();
        act(bar, action);
    }

    fn on(
        bar: &Rc<RefCell<Bar>>,
        target: &EventTarget,
        kind: &str,
        handler: impl Fn(&Rc<RefCell<Bar>>, &Event) + 'static,
    ) -> Option<()> {
        let held = Rc::clone(bar);
        let listener = Closure::<dyn FnMut(Event)>::new(move |event: Event| handler(&held, &event));
        target
            .add_event_listener_with_callback(kind, listener.as_ref().unchecked_ref())
            .ok()?;
        bar.borrow_mut().listeners.push(listener);
        Some(())
    }

    /// Asks the host for `action`, shows the timeline it answers and reads the battle again.
    fn act(bar: &Rc<RefCell<Bar>>, action: Action) {
        let (bar, level) = (Rc::clone(bar), bar.borrow().level.clone());
        spawn_local(async move {
            let read = match action {
                Action::Seek(target) => fetch::post_json(&seek_address(&level, target)).await,
                Action::Resume => fetch::post_json(&resume_address(&level)).await,
                Action::Play => {
                    match fetch::post_json::<DevReply>(&dev_address(path::PAUSE, &level)).await {
                        Ok(_) => fetch::json(&timeline_address(&level)).await,
                        Err(error) => Err(error),
                    }
                }
                Action::Load => {
                    let id = bar.borrow().replays.value();
                    if id.is_empty() {
                        return;
                    }
                    fetch::post_json(&load_address(&level, &id)).await
                }
            };
            bar.borrow_mut().show_read(read);
            let refresh = Rc::clone(&bar.borrow().refresh);
            refresh();
        });
    }

    fn read_timeline(bar: &Rc<RefCell<Bar>>) {
        let (bar, level) = (Rc::clone(bar), bar.borrow().level.clone());
        spawn_local(async move {
            let read = fetch::json(&timeline_address(&level)).await;
            bar.borrow_mut().show_read(read);
            let listed_for = bar.borrow().listed_for.clone();
            let shown = bar
                .borrow()
                .marked
                .as_ref()
                .map(|(replay, _)| replay.clone());
            if shown.is_some() && shown != listed_for {
                bar.borrow_mut().listed_for = shown;
                let list: Result<ReplayList, _> = fetch::json(&replays_address(&level)).await;
                bar.borrow().show_replays(list);
            }
        });
    }

    impl Bar {
        fn show_read(&mut self, read: Result<TimelineView, FetchError>) {
            match read {
                Ok(view) => self.show(&view),
                Err(error) => self
                    .problem
                    .set_text_content(Some(&format!("Cannot read the timeline: {error}"))),
            }
        }

        fn show(&mut self, view: &TimelineView) {
            self.scrubber.set_max(&view.end.to_string());
            if !self.dragging {
                self.scrubber.set_value(&view.position.to_string());
            }
            if self.marked.as_ref() != Some(&(view.replay.clone(), view.end)) {
                self.draw_marks(view);
                self.marked = Some((view.replay.clone(), view.end));
            }
            let (mode, mode_class) = match view.mode {
                TimelineMode::Live => ("Live", "live"),
                TimelineMode::Review => ("Review", "review"),
                TimelineMode::Diverged => ("Diverged", "diverged"),
            };
            self.mode.set_text_content(Some(mode));
            self.mode
                .set_class_name(&format!("timeline-mode {mode_class}"));
            let at = view
                .position
                .checked_sub(1)
                .and_then(|index| view.steps.get(index as usize));
            let (round, actor) = at.map_or((0, "the start"), |step| {
                (step.round, step.actor.as_deref().unwrap_or("nobody"))
            });
            let branch = view
                .parent
                .as_ref()
                .map_or_else(String::new, |parent| format!(", a branch of {parent}"));
            self.status.set_text_content(Some(&format!(
                "{}, step {} of {}, round {round}, {actor}",
                if view.playing { "Playing" } else { "Paused" },
                view.position,
                view.end,
            )));
            self.replay
                .set_text_content(Some(&format!("Replay {}{branch}", view.replay)));
            self.play
                .set_text_content(Some(if view.playing { "Pause" } else { "Play" }));
            let mut problems = Vec::new();
            if let Some(divergence) = &view.divergence {
                problems.push(format!(
                    "Diverged at step {}: {} differs.\nrecorded: {}\nnow:      {}",
                    divergence.step, divergence.what, divergence.expected, divergence.found
                ));
            }
            if view.scripts_changed {
                problems.push("The battle scripts changed since this was recorded.".to_owned());
            }
            problems.extend(view.problem.clone());
            self.problem.set_text_content(Some(&problems.join("\n")));
        }

        /// A mark over the scrubber at each turn start, taller at a new round.
        fn draw_marks(&self, view: &TimelineView) {
            self.marks.set_text_content(None);
            let end = view.end.max(1) as f32;
            let mut round = 0;
            for step in &view.steps {
                let new_round = step.round != round;
                round = step.round;
                if !step.turn_start {
                    continue;
                }
                let class = if new_round {
                    "timeline-mark round"
                } else {
                    "timeline-mark"
                };
                let Some(mark) = element(&self.document, "div", class) else {
                    return;
                };
                let left = step.step as f32 / end * 100.0;
                // A mark that will not take its place is left at the start.
                let _ = mark.style().set_property("left", &format!("{left:.2}%"));
                mark.set_title(&format!(
                    "step {}: round {}, {}",
                    step.step,
                    step.round,
                    step.actor.as_deref().unwrap_or("nobody")
                ));
                if self.marks.append_child(&mark).is_err() {
                    return;
                }
            }
        }

        fn show_replays(&self, list: Result<ReplayList, FetchError>) {
            let list = match list {
                Ok(list) => list,
                Err(error) => {
                    self.problem
                        .set_text_content(Some(&format!("Cannot list the replays: {error}")));
                    return;
                }
            };
            let picked = self.replays.value();
            self.replays.set_length(0);
            for replay in list.replays {
                let Ok(option) = self
                    .document
                    .create_element("option")
                    .map(|created| created.unchecked_into::<HtmlOptionElement>())
                else {
                    return;
                };
                option.set_value(&replay.id);
                option.set_text(&format!(
                    "{}{} - {} KB",
                    replay.id,
                    if replay.parent.is_some() {
                        " (branch)"
                    } else {
                        ""
                    },
                    replay.bytes / 1024
                ));
                if self.replays.append_child(&option).is_err() {
                    return;
                }
            }
            if !picked.is_empty() {
                self.replays.set_value(&picked);
            }
        }
    }
}
