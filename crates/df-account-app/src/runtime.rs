//! The browser runtime: owns the `Model`, the current `Node` tree, every listener, request and
//! timer, and feeds messages through `Model::update`.
//!
//! One dispatch loop: `dispatch_all` queues messages, runs `Model::update` for each, performs the
//! returned effects, then renders once, synchronously (a background tab starves
//! `requestAnimationFrame`), and only then moves focus. A message that arrives while a dispatch is
//! running is queued; a DOM event that arrives while a dispatch is running is a consequence of our
//! own DOM changes (a blur while an element is replaced), never of the person, so it is ignored.
//!
//! Ownership: the `Closure`s of the four delegated listeners live in `App::listeners`, the closure
//! of each timer and each request deadline lives in its `Timeout`, and dropping the `App` removes
//! the listeners, clears the timers and aborts the requests. Nothing is leaked with
//! `Closure::forget`. A closure never drops itself while it runs (that is undefined in
//! wasm-bindgen), so a timer that finishes or is cancelled moves to `State::retired` and is dropped
//! at the start of the next browser callback.
//!
//! Events carry no handlers: the runtime listens once on the mount, computes the child-index path
//! of the target (`dom.rs`) and resolves the intent from the current tree (`patch.rs`).

mod browser;
mod events;
mod network;
mod qr;
mod storage;

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    rc::{Rc, Weak},
};

use wasm_bindgen::{JsValue, prelude::wasm_bindgen};
use web_sys::{Document, Element, Window};

use crate::{
    ack::AckTracker,
    dom::Dom,
    entry,
    node::Node,
    patch,
    poll_timer::PollTimer,
    state::{Model, Msg},
    view,
};

use browser::{
    BrowserHost, Listener, Timeout, browser_offset_east_at, location_key, read_location, refused,
};
use network::InFlight;
use qr::{QrScanner, stop_stream_tracks};

thread_local! {
    /// The running app. Owned here so its listeners live as long as the page.
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

struct State {
    model: Model,
    /// The tree the DOM currently shows; `None` before the first render.
    tree: Option<Node>,
    queue: VecDeque<Msg>,
    in_flight: HashMap<u64, InFlight>,
    timers: HashMap<u64, Timeout>,
    /// The session page's one live poll timer, among `timers`.
    poll_timer: PollTimer,
    /// Which drawn table step the server has been told of, and the retries of a lost report.
    ack: AckTracker,
    /// Active inline camera QR scanner on `/app/join`, if open.
    qr_scanner: Option<QrScanner>,
    /// Timers that finished or were cancelled, dropped at the next browser callback.
    retired: Vec<Timeout>,
    next_id: u64,
    /// Path and query of the address as last seen; a `popstate` that changes only the fragment
    /// (the skip link, an error-summary link) is not a navigation.
    location_key: String,
}

impl State {
    fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
}

struct App {
    window: Window,
    dom: Dom,
    state: RefCell<State>,
    listeners: RefCell<Vec<Listener>>,
    /// True from the first message of a dispatch to the focus move after its render.
    is_dispatching: Cell<bool>,
    this: Weak<App>,
}

impl Drop for App {
    fn drop(&mut self) {
        let state = self.state.get_mut();
        for (_, flight) in state.in_flight.drain() {
            flight.controller.abort();
        }
        if let Some(scanner) = state.qr_scanner.take()
            && let Some(stream) = scanner.stream
        {
            stop_stream_tracks(&stream);
        }
    }
}

impl App {
    fn start(window: Window, document: Document, mount: Element) -> Result<Rc<Self>, JsValue> {
        let location_key = location_key(&read_location(&window));
        let app = Rc::new_cyclic(|this| Self {
            dom: Dom::new(document, mount),
            state: RefCell::new(State {
                model: Model::default(),
                tree: None,
                queue: VecDeque::new(),
                in_flight: HashMap::new(),
                timers: HashMap::new(),
                poll_timer: PollTimer::default(),
                ack: AckTracker::default(),
                qr_scanner: None,
                retired: Vec::new(),
                next_id: 0,
                location_key,
            }),
            listeners: RefCell::new(Vec::new()),
            is_dispatching: Cell::new(false),
            this: this.clone(),
            window,
        });
        app.install_listeners()?;
        Ok(app)
    }

    fn drop_retired(&self) {
        let retired = std::mem::take(&mut self.state.borrow_mut().retired);
        drop(retired);
    }

    fn retire(&self, timeout: Timeout) {
        timeout.cancel();
        self.state.borrow_mut().retired.push(timeout);
    }

    fn enqueue(&self, messages: Vec<Msg>) {
        self.state.borrow_mut().queue.extend(messages);
    }

    fn dispatch(&self, message: Msg) {
        self.dispatch_all(vec![message]);
    }

    fn dispatch_all(&self, messages: Vec<Msg>) {
        self.state.borrow_mut().queue.extend(messages);
        if self.is_dispatching.replace(true) {
            return;
        }
        loop {
            let mut focus = None;
            loop {
                let next = self.state.borrow_mut().queue.pop_front();
                let Some(message) = next else {
                    break;
                };
                let effects = self.state.borrow_mut().model.update(message);
                for effect in effects {
                    self.perform(effect, &mut focus);
                }
            }
            let is_drawn = self.render();
            self.acknowledge_rendered(Some(is_drawn));
            if let Some(target) = focus
                && self.dom.focus(target).is_err()
            {
                refused("focus");
            }
            if self.state.borrow().queue.is_empty() {
                break;
            }
        }
        self.is_dispatching.set(false);
    }

    /// Patches the page; whether the DOM now shows the tree.
    fn render(&self) -> bool {
        let new_tree = view::view(&self.state.borrow().model);
        let ops = {
            let mut state = self.state.borrow_mut();
            let ops = state.tree.as_ref().map(|old| patch::diff(old, &new_tree));
            state.tree = Some(new_tree);
            ops
        };
        match ops.map(|ops| self.dom.apply(&ops).is_ok()) {
            Some(true) => return true,
            // An operation the DOM could not take (something outside the app changed it).
            Some(false) => refused("render"),
            // The first render has nothing to patch.
            None => {}
        }
        let tree = self.state.borrow().tree.clone();
        if let Some(tree) = tree
            && self.dom.rebuild(&tree).is_err()
        {
            refused("render");
            // The DOM does not show this tree, so it is not kept as what is shown: the next
            // render rebuilds instead of patching against it, and a step is reported as drawn
            // only once a patch or a rebuild took it.
            self.state.borrow_mut().tree = None;
            return false;
        }
        true
    }
}

#[wasm_bindgen(start)]
pub fn start() {
    crate::money::set_offset_provider(browser_offset_east_at);

    let Some(window) = web_sys::window() else {
        refused("window");
        return;
    };
    entry::boot(&mut BrowserHost { window });
}
