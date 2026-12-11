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

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    rc::{Rc, Weak},
};

use js_sys::{Array, Date, Function, Object, Promise, Reflect};
use wasm_bindgen::{JsCast, JsValue, closure::Closure, prelude::wasm_bindgen};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    AbortController, AbortSignal, Document, Element, Event, EventTarget, Headers, HtmlVideoElement,
    MediaStream, MediaStreamConstraints, MediaStreamTrack, MouseEvent, Request, RequestCache,
    RequestCredentials, RequestInit, Response, Window, console,
};

use crate::{
    ack::AckTracker,
    api::{ApiCall, Guard, HttpRequest, Method, Reply},
    diagnostics::{self, Event as Log},
    dom::Dom,
    entry::{self, Host, Location},
    node::Node,
    patch,
    poll_timer::PollTimer,
    qr_scan::{QR_VIDEO_ID, QrScanOutcome, QrScanProblem, parse_qr_payload},
    route::Route,
    state::{Effect, FocusTarget, Model, Msg, OperationSlot, PendingCheckout, PendingTableAction},
    view,
    wire_campaign::{PlacementAction, TableSeenRequest},
};

/// Requests allowed in flight at once; a seventeenth is refused as lost instead of queued.
const MAXIMUM_IN_FLIGHT: usize = 16;
/// Interval between `BarcodeDetector.detect()` frames while scanning a QR code, in milliseconds.
const QR_SCAN_INTERVAL_MS: i32 = 250;

thread_local! {
    /// The running app. Owned here so its listeners live as long as the page.
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn console_error(event: Log<'_>) {
    console::error_1(&JsValue::from_str(&diagnostics::line(event)));
}

fn console_warn(event: Log<'_>) {
    console::warn_1(&JsValue::from_str(&diagnostics::line(event)));
}

fn refused(what: &'static str) {
    console_error(Log::BrowserRefused { what });
}

fn now_ms() -> u64 {
    // `Date.now()` is a whole number of milliseconds, never negative.
    Date::now().max(0.0) as u64
}

/// The page's monotonic clock: milliseconds since the page opened (`performance.now()`), which a
/// change of the device's time never moves. The page's timers (polling, freshness, the retries of
/// an acknowledgement) run on it.
fn elapsed_ms() -> u64 {
    // Never negative; the fraction is dropped. Every browser that runs this page has
    // `performance`; without it the wall clock still keeps the timers going.
    web_sys::window()
        .and_then(|window| window.performance())
        .map_or_else(now_ms, |performance| performance.now().max(0.0) as u64)
}

/// Both of the browser's clocks, as the model takes them.
fn clock() -> Msg {
    Msg::Clock {
        now_ms: now_ms(),
        elapsed_ms: elapsed_ms(),
    }
}

/// A `setTimeout` whose closure it owns; dropping it clears the timer.
struct Timeout {
    window: Window,
    handle: i32,
    _closure: Closure<dyn FnMut()>,
}

impl Timeout {
    fn start(
        window: &Window,
        delay_ms: i32,
        callback: impl FnMut() + 'static,
    ) -> Result<Self, JsValue> {
        let closure = Closure::<dyn FnMut()>::new(callback);
        let handle = window.set_timeout_with_callback_and_timeout_and_arguments_0(
            closure.as_ref().unchecked_ref(),
            delay_ms,
        )?;
        Ok(Self {
            window: window.clone(),
            handle,
            _closure: closure,
        })
    }

    fn cancel(&self) {
        self.window.clear_timeout_with_handle(self.handle);
    }
}

impl Drop for Timeout {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// A listener and its closure; dropping it removes the listener.
struct Listener {
    target: EventTarget,
    kind: &'static str,
    closure: Closure<dyn FnMut(Event)>,
}

impl Listener {
    fn add(
        target: &EventTarget,
        kind: &'static str,
        handler: impl FnMut(Event) + 'static,
    ) -> Result<Self, JsValue> {
        let closure = Closure::<dyn FnMut(Event)>::new(handler);
        target.add_event_listener_with_callback(kind, closure.as_ref().unchecked_ref())?;
        Ok(Self {
            target: target.clone(),
            kind,
            closure,
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if self
            .target
            .remove_event_listener_with_callback(self.kind, self.closure.as_ref().unchecked_ref())
            .is_err()
        {
            refused("listener");
        }
    }
}

#[derive(Clone, Copy)]
enum Purpose {
    /// The answer is a `Msg::Replied`.
    Reply,
    /// The answer is an issued operation id for this form slot.
    Operation(OperationSlot),
    /// The answer to the report that a step was drawn: it only settles that report.
    Seen,
}

/// A request that has been sent and not yet answered, cancelled or timed out.
struct InFlight {
    call: ApiCall,
    method: Method,
    generation: u64,
    purpose: Purpose,
    controller: AbortController,
    deadline: Timeout,
}

enum Outcome {
    Answered {
        status: u16,
        body: String,
    },
    /// A network error: the request never got an answer.
    NoAnswer,
    TimedOut,
}

/// An active inline camera QR scanner owned by the runtime; stopping it releases all video tracks.
struct QrScanner {
    id: u64,
    generation: u64,
    stream: Option<MediaStream>,
    detector: JsValue,
    timer: Option<Timeout>,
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

    fn install_listeners(&self) -> Result<(), JsValue> {
        let mount: &EventTarget = self.dom.mount().as_ref();
        let window: &EventTarget = self.window.as_ref();
        let listeners = vec![
            self.listen(mount, "click", |app, event| app.on_click(&event))?,
            self.listen(mount, "submit", |app, event| app.on_submit(&event))?,
            self.listen(mount, "input", |app, event| app.on_field(&event))?,
            self.listen(mount, "change", |app, event| app.on_field(&event))?,
            self.listen(window, "popstate", |app, _| app.on_popstate())?,
        ];
        *self.listeners.borrow_mut() = listeners;
        Ok(())
    }

    fn listen(
        &self,
        target: &EventTarget,
        kind: &'static str,
        handler: fn(&App, Event),
    ) -> Result<Listener, JsValue> {
        let this = self.this.clone();
        Listener::add(target, kind, move |event| {
            if let Some(app) = this.upgrade() {
                // A callback starts here, so nothing retired by an earlier one is still running.
                app.drop_retired();
                handler(&app, event);
            }
        })
    }

    fn drop_retired(&self) {
        let retired = std::mem::take(&mut self.state.borrow_mut().retired);
        drop(retired);
    }

    fn retire(&self, timeout: Timeout) {
        timeout.cancel();
        self.state.borrow_mut().retired.push(timeout);
    }

    fn target_path(&self, event: &Event) -> Option<patch::Path> {
        let target = event.target()?.dyn_into::<web_sys::Node>().ok()?;
        self.dom.path_of(&target)
    }

    fn on_click(&self, event: &Event) {
        if self.is_dispatching.get() {
            return;
        }
        let Some(mouse) = event.dyn_ref::<MouseEvent>() else {
            return;
        };
        let Some(path) = self.target_path(event) else {
            return;
        };
        let hit = {
            let state = self.state.borrow();
            state.tree.as_ref().and_then(|tree| {
                patch::click_target(tree, &path).map(|hit| {
                    let is_link = hit.element.tag == "a";
                    let opens_new_tab =
                        is_link && hit.element.attribute("target") == Some("_blank");
                    (hit.value, is_link, opens_new_tab)
                })
            })
        };
        let Some((intent, is_link, opens_new_tab)) = hit else {
            return;
        };
        // A link that opens a new tab is always the browser's to follow; the page only hears that
        // it was used (the dashboard takes a fresh Play now key for its next press).
        if is_link && !opens_new_tab {
            // A modified click means "open in a new tab or window": the browser's job.
            if !is_plain_left_click(mouse) {
                return;
            }
            event.prevent_default();
        }
        self.dispatch(Msg::Intent(intent));
    }

    fn on_submit(&self, event: &Event) {
        if event
            .target()
            .and_then(|target| target.dyn_into::<Element>().ok())
            .is_some_and(|element| {
                element.get_attribute("data-df-oauth").as_deref() == Some("google")
            })
        {
            return;
        }
        // Always ours: a page reload would lose the form.
        event.prevent_default();
        if self.is_dispatching.get() {
            return;
        }
        let Some(path) = self.target_path(event) else {
            return;
        };
        let intent = {
            let state = self.state.borrow();
            state
                .tree
                .as_ref()
                .and_then(|tree| patch::submit_target(tree, &path).map(|hit| hit.value))
        };
        if let Some(intent) = intent {
            self.dispatch(Msg::Intent(intent));
        }
    }

    /// `input` and `change`: the same control may fire both; the model takes the repeat as a no-op.
    fn on_field(&self, event: &Event) {
        if self.is_dispatching.get() {
            return;
        }
        let Some(path) = self.target_path(event) else {
            return;
        };
        let found = {
            let state = self.state.borrow();
            state.tree.as_ref().and_then(|tree| {
                patch::field_target(tree, &path)
                    .map(|hit| (hit.value, patch::control(hit.element), hit.path))
            })
        };
        let Some((field, control, element_path)) = found else {
            return;
        };
        let is_change = event.type_() == "change";
        let message = match control {
            patch::Control::Text | patch::Control::Select => self
                .dom
                .value_at(&element_path)
                .map(|value| Msg::Edit(field, value)),
            patch::Control::Checkbox => self
                .dom
                .is_checked_at(&element_path)
                .map(|is_on| Msg::Toggle(field, is_on)),
            // A radio is answered once, when it becomes the checked one of its group.
            patch::Control::Radio if is_change => match self.dom.is_checked_at(&element_path) {
                Some(true) => self
                    .dom
                    .value_at(&element_path)
                    .map(|value| Msg::Edit(field, value)),
                Some(false) | None => None,
            },
            patch::Control::Radio => None,
        };
        if let Some(message) = message {
            self.dispatch(message);
        }
    }

    fn on_popstate(&self) {
        if self.is_dispatching.get() {
            return;
        }
        let location = read_location(&self.window);
        let key = location_key(&location);
        {
            let mut state = self.state.borrow_mut();
            // A fragment that carries a token is a new link opened in this tab: handle it so the
            // token is used and removed from the address bar.
            if state.location_key == key && !location.fragment.contains("token=") {
                return;
            }
            state.location_key = key;
        }
        let route = Route::parse(&location.path, &location.query, &location.fragment);
        self.dispatch(Msg::LocationChanged(route));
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

    /// Tells the server which step of the table is now drawn, after the patch is applied (`Some`:
    /// whether the DOM took it) or when a retry timer fires (`None`): the only thing that lets a
    /// preview count a person as having seen it. A step is counted as told only once the server
    /// accepted the report; a lost one is sent again after a bounded, growing wait (`ack`).
    fn acknowledge_rendered(&self, is_drawn: Option<bool>) {
        let (shown, generation) = {
            let state = self.state.borrow();
            (state.model.shown_table(), state.model.generation)
        };
        let now = elapsed_ms();
        let due = {
            let mut state = self.state.borrow_mut();
            match is_drawn {
                Some(is_drawn) => state.ack.rendered(shown, is_drawn, now),
                None => state.ack.retry(shown, now),
            }
        };
        let Some((session_id, revision, step)) = due else {
            return;
        };
        self.start_request(
            generation,
            ApiCall::TableSeen {
                session_id,
                request: TableSeenRequest { revision, step },
            },
            Purpose::Seen,
        );
    }

    /// The report of a drawn step was answered or lost: settles it, and waits to try again when
    /// it was lost and there are tries left.
    fn seen_answered(&self, call: &ApiCall, is_accepted: bool) {
        let ApiCall::TableSeen {
            session_id,
            request,
        } = call
        else {
            return;
        };
        let wait = self.state.borrow_mut().ack.answered(
            session_id,
            request.revision,
            is_accepted,
            elapsed_ms(),
        );
        if let Some(wait) = wait {
            self.start_ack_timer(wait);
        }
    }

    fn start_ack_timer(&self, delay_ms: u64) {
        let id = self.state.borrow_mut().next_id();
        let this = self.this.clone();
        let delay = i32::try_from(delay_ms).unwrap_or(i32::MAX);
        let started = Timeout::start(&self.window, delay, move || {
            if let Some(app) = this.upgrade() {
                app.drop_retired();
                app.ack_timer_fired(id);
            }
        });
        match started {
            Ok(timeout) => {
                self.state.borrow_mut().timers.insert(id, timeout);
            }
            Err(_) => refused("timer"),
        }
    }

    fn ack_timer_fired(&self, id: u64) {
        let timer = self.state.borrow_mut().timers.remove(&id);
        let Some(timer) = timer else {
            return;
        };
        self.retire(timer);
        self.acknowledge_rendered(None);
    }

    fn enqueue(&self, messages: Vec<Msg>) {
        self.state.borrow_mut().queue.extend(messages);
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

    fn perform(&self, effect: Effect, focus: &mut Option<FocusTarget>) {
        match effect {
            Effect::Api { generation, call } => {
                self.start_request(generation, call, Purpose::Reply)
            }
            Effect::IssueOperation { generation, slot } => {
                self.start_request(generation, ApiCall::Operation, Purpose::Operation(slot));
            }
            Effect::PushUrl(path) => self.change_history(&path, true),
            Effect::ReplaceUrl(path) => self.change_history(&path, false),
            Effect::Leave(url) => self.leave(&url),
            Effect::CancelPending => self.cancel_pending(),
            Effect::Remember { attempt } => {
                if remember_checkout(&self.window, &attempt).is_err() {
                    self.dispatch(Msg::ReferenceNotKept);
                }
            }
            Effect::Forget { checkout } => {
                if forget_checkout(&self.window, checkout.as_deref()).is_err() {
                    self.dispatch(Msg::ReferenceNotKept);
                }
            }
            Effect::Bind { checkout } => {
                if bind_checkout(&self.window, &checkout).is_err() {
                    self.dispatch(Msg::ReferenceNotKept);
                }
            }
            Effect::Recall { checkout } => {
                match recall_checkout(&self.window, checkout.as_deref()) {
                    Ok(pending) => self.dispatch(Msg::Recalled(pending)),
                    Err(StorageRefused) => self.dispatch(Msg::ReferenceNotKept),
                }
            }
            Effect::RememberTableAction {
                session_id,
                pending,
            } => {
                let is_kept = remember_table_action(&self.window, &session_id, &pending).is_ok();
                if !is_kept {
                    refused("table action storage");
                }
                self.dispatch(Msg::TableActionKept {
                    session_id,
                    is_kept,
                });
            }
            Effect::PollAfter {
                generation,
                delay_ms,
            } => {
                if let Some(id) = self.start_timer(generation, delay_ms) {
                    let replaced = self.state.borrow_mut().poll_timer.replace(id);
                    if let Some(old) = replaced {
                        self.cancel_timer(old);
                    }
                }
            }
            Effect::CancelPoll => {
                let live = self.state.borrow_mut().poll_timer.clear();
                if let Some(old) = live {
                    self.cancel_timer(old);
                }
            }
            Effect::ForgetTableAction {
                session_id,
                account,
            } => {
                if forget_table_action(&self.window, &session_id, &account).is_err() {
                    refused("table action storage");
                }
            }
            Effect::ForgetOtherAccountActions {
                session_id,
                keep_account,
            } => {
                if forget_other_accounts(&self.window, &session_id, &keep_account).is_err() {
                    refused("table action storage");
                }
            }
            Effect::RecallTableAction {
                session_id,
                account,
            } => {
                let (own, has_other_account) =
                    recall_table_action(&self.window, &session_id, &account).unwrap_or_else(|_| {
                        refused("table action storage");
                        (None, false)
                    });
                self.dispatch(Msg::TableActionRecalled {
                    session_id,
                    own,
                    has_other_account,
                });
            }
            Effect::KeepLauncherKey(operation) => {
                if keep_launcher_key(&self.window, &operation).is_err() {
                    refused("launcher key storage");
                }
            }
            Effect::CheckLauncherKey(operation) => {
                // A key that cannot be read back counts as not kept: the host presses Start.
                let is_kept = kept_launcher_key(&self.window).is_ok_and(|kept| kept == operation);
                self.dispatch(Msg::LauncherKeyChecked { operation, is_kept });
            }
            Effect::After {
                generation,
                delay_ms,
            } => {
                self.start_timer(generation, delay_ms);
            }
            Effect::Focus(target) => *focus = Some(target),
            Effect::Title(title) => self.dom.set_title(&title),
            Effect::RememberLanguage(language) => {
                let kept = self
                    .window
                    .session_storage()
                    .ok()
                    .flatten()
                    .is_some_and(|storage| storage.set_item(LANGUAGE_KEY, language.code()).is_ok());
                if !kept {
                    refused("language");
                }
            }
            Effect::SetLanguage(language) => {
                if let Some(root) = self.window.document().and_then(|d| d.document_element())
                    && root.set_attribute("lang", language.code()).is_err()
                {
                    refused("language");
                }
            }
            Effect::CopyText(text) => copy_text(&self.window, &text),
            Effect::CopySecret(secret) => copy_text(&self.window, &secret.0),
            Effect::DownloadFile { filename, content } => {
                let is_started = download_text(&self.window, &filename, &content);
                self.enqueue(vec![Msg::FileSaveAttempted { is_started }]);
            }
            Effect::StartQrScanner { generation } => self.start_qr_scanner(generation),
            Effect::StopQrScanner => self.stop_qr_scanner(),
        }
    }

    fn start_request(&self, generation: u64, call: ApiCall, purpose: Purpose) {
        let http = call.request();
        let method = http.method;
        let (id, csrf, is_full) = {
            let mut state = self.state.borrow_mut();
            (
                state.next_id(),
                state.model.csrf().to_owned(),
                state.in_flight.len() >= MAXIMUM_IN_FLIGHT,
            )
        };
        if is_full {
            refused("request");
            self.lost_before_sending(generation, purpose, &call);
            return;
        }
        match self.send(id, &call, &http, &csrf) {
            Ok((controller, deadline, request)) => {
                self.state.borrow_mut().in_flight.insert(
                    id,
                    InFlight {
                        call,
                        method,
                        generation,
                        purpose,
                        controller,
                        deadline,
                    },
                );
                let this = self.this.clone();
                let window = self.window.clone();
                spawn_local(async move {
                    let outcome = match fetch_answer(&window, &request).await {
                        Some((status, body)) => Outcome::Answered { status, body },
                        None => Outcome::NoAnswer,
                    };
                    if let Some(app) = this.upgrade() {
                        app.drop_retired();
                        app.complete(id, outcome);
                    }
                });
            }
            Err(_) => {
                console_error(Log::RequestFailed { method, status: 0 });
                self.lost_before_sending(generation, purpose, &call);
            }
        }
    }

    /// A request that could not be sent is answered as lost.
    fn lost_before_sending(&self, generation: u64, purpose: Purpose, call: &ApiCall) {
        if matches!(purpose, Purpose::Seen) {
            self.seen_answered(call, false);
            return;
        }
        self.enqueue(reply_messages(generation, purpose, call.lost()));
    }

    /// Builds the request, its abort controller and its deadline timer.
    fn send(
        &self,
        id: u64,
        call: &ApiCall,
        http: &HttpRequest,
        csrf: &str,
    ) -> Result<(AbortController, Timeout, Request), JsValue> {
        let controller = AbortController::new()?;
        let request = build_request(http, csrf, &controller.signal())?;
        let this = self.this.clone();
        let timeout = i32::try_from(call.timeout_ms()).unwrap_or(i32::MAX);
        let deadline = Timeout::start(&self.window, timeout, move || {
            if let Some(app) = this.upgrade() {
                app.drop_retired();
                app.complete(id, Outcome::TimedOut);
            }
        })?;
        Ok((controller, deadline, request))
    }

    /// A request ended. Unknown ids were cancelled (navigation), so their late end is dropped.
    fn complete(&self, id: u64, outcome: Outcome) {
        let flight = self.state.borrow_mut().in_flight.remove(&id);
        let Some(flight) = flight else {
            return;
        };
        let InFlight {
            call,
            method,
            generation,
            purpose,
            controller,
            deadline,
        } = flight;
        self.retire(deadline);
        let reply = match outcome {
            Outcome::Answered { status, body } => {
                if !(200..300).contains(&status) {
                    console_warn(Log::RequestFailed { method, status });
                }
                call.decode(status, &body)
            }
            Outcome::NoAnswer => {
                console_error(Log::RequestFailed { method, status: 0 });
                call.lost()
            }
            Outcome::TimedOut => {
                controller.abort();
                console_error(Log::RequestTimedOut { method });
                call.lost()
            }
        };
        if matches!(purpose, Purpose::Seen) {
            self.seen_answered(&call, matches!(reply, Reply::TableSeen(Ok(_))));
            return;
        }
        self.dispatch_all(reply_messages(generation, purpose, reply));
    }

    fn cancel_pending(&self) {
        self.stop_qr_scanner();
        let (flights, timers) = {
            let mut state = self.state.borrow_mut();
            state.poll_timer.clear();
            state.ack.reset();
            (
                std::mem::take(&mut state.in_flight),
                std::mem::take(&mut state.timers),
            )
        };
        for (_, flight) in flights {
            flight.controller.abort();
            self.retire(flight.deadline);
        }
        for (_, timer) in timers {
            self.retire(timer);
        }
    }

    /// Cancels one timer by its handle; one that already fired is gone and nothing happens.
    fn cancel_timer(&self, id: u64) {
        let timer = self.state.borrow_mut().timers.remove(&id);
        if let Some(timer) = timer {
            self.retire(timer);
        }
    }

    fn start_timer(&self, generation: u64, delay_ms: u32) -> Option<u64> {
        let id = self.state.borrow_mut().next_id();
        let this = self.this.clone();
        let delay = i32::try_from(delay_ms).unwrap_or(i32::MAX);
        let started = Timeout::start(&self.window, delay, move || {
            if let Some(app) = this.upgrade() {
                app.drop_retired();
                app.timer_fired(id, generation);
            }
        });
        match started {
            Ok(timeout) => {
                self.state.borrow_mut().timers.insert(id, timeout);
                Some(id)
            }
            Err(_) => {
                refused("timer");
                None
            }
        }
    }

    fn timer_fired(&self, id: u64, generation: u64) {
        self.state.borrow_mut().poll_timer.fired(id);
        let timer = self.state.borrow_mut().timers.remove(&id);
        // A cancelled timer is gone from the map; a fire that raced the cancel is dropped.
        let Some(timer) = timer else {
            return;
        };
        self.retire(timer);
        self.dispatch_all(vec![clock(), Msg::TimerFired { generation }]);
    }

    fn change_history(&self, path: &str, is_push: bool) {
        let result = self.window.history().and_then(|history| {
            if is_push {
                history.push_state_with_url(&JsValue::NULL, "", Some(path))
            } else {
                history.replace_state_with_url(&JsValue::NULL, "", Some(path))
            }
        });
        if result.is_err() {
            refused("history");
            return;
        }
        self.state.borrow_mut().location_key = location_key(&read_location(&self.window));
    }

    fn leave(&self, url: &str) {
        if !patch::is_allowed_destination(url, self.state.borrow().model.credit_is_test_mode())
            || self.window.location().assign(url).is_err()
        {
            refused("navigation");
            self.dispatch(Msg::LeaveRefused);
        }
        // The kept attempt stays: the return for this checkout finds it, and it is dropped only
        // when that return resolves (a definite status).
    }

    fn stop_qr_scanner(&self) {
        let scanner = self.state.borrow_mut().qr_scanner.take();
        if let Some(scanner) = scanner {
            if let Some(stream) = scanner.stream {
                stop_stream_tracks(&stream);
            }
            if let Some(timer) = scanner.timer {
                self.retire(timer);
            }
        }
    }

    fn start_qr_scanner(&self, generation: u64) {
        self.stop_qr_scanner();
        let Some(detector) = make_qr_detector(&self.window) else {
            self.enqueue(vec![Msg::QrScanOutcome {
                generation,
                outcome: QrScanOutcome::Unavailable(QrScanProblem::NoDetector),
            }]);
            return;
        };
        let Ok(media_devices) = self.window.navigator().media_devices() else {
            self.enqueue(vec![Msg::QrScanOutcome {
                generation,
                outcome: QrScanOutcome::Unavailable(QrScanProblem::NoCamera),
            }]);
            return;
        };
        let video_opts = Object::new();
        let _ = Reflect::set(
            &video_opts,
            &JsValue::from_str("facingMode"),
            &JsValue::from_str("environment"),
        );
        let constraints = MediaStreamConstraints::new();
        constraints.set_video(&video_opts.into());
        let Ok(promise) = media_devices.get_user_media_with_constraints(&constraints) else {
            self.enqueue(vec![Msg::QrScanOutcome {
                generation,
                outcome: QrScanOutcome::Unavailable(QrScanProblem::NoCamera),
            }]);
            return;
        };
        let id = self.state.borrow_mut().next_id();
        self.state.borrow_mut().qr_scanner = Some(QrScanner {
            id,
            generation,
            stream: None,
            detector,
            timer: None,
        });
        let this = self.this.clone();
        spawn_local(async move {
            let outcome = JsFuture::from(promise).await;
            let Some(app) = this.upgrade() else {
                if let Ok(stream_js) = outcome
                    && let Ok(stream) = stream_js.dyn_into::<MediaStream>()
                {
                    stop_stream_tracks(&stream);
                }
                return;
            };
            app.drop_retired();
            app.on_qr_stream_ready(id, generation, outcome);
        });
    }

    fn on_qr_stream_ready(&self, id: u64, generation: u64, outcome: Result<JsValue, JsValue>) {
        let stream = match outcome.and_then(|value| value.dyn_into::<MediaStream>()) {
            Ok(stream) => stream,
            Err(_) => {
                let active = self
                    .state
                    .borrow()
                    .qr_scanner
                    .as_ref()
                    .is_some_and(|scanner| scanner.id == id);
                if active {
                    self.stop_qr_scanner();
                    self.dispatch(Msg::QrScanOutcome {
                        generation,
                        outcome: QrScanOutcome::Unavailable(QrScanProblem::NoCamera),
                    });
                }
                return;
            }
        };
        let attached = {
            let mut state = self.state.borrow_mut();
            match state.qr_scanner.as_mut() {
                Some(scanner) if scanner.id == id => {
                    scanner.stream = Some(stream.clone());
                    true
                }
                _ => false,
            }
        };
        if !attached {
            stop_stream_tracks(&stream);
            return;
        }
        let Some(video) = self
            .window
            .document()
            .and_then(|document| document.get_element_by_id(QR_VIDEO_ID))
            .and_then(|element| element.dyn_into::<HtmlVideoElement>().ok())
        else {
            self.stop_qr_scanner();
            return;
        };
        video.set_muted(true);
        video.set_src_object(Some(&stream));
        if let Ok(play_promise) = video.play() {
            spawn_local(async move {
                let _ = JsFuture::from(play_promise).await;
            });
        }
        self.schedule_qr_tick(id, generation);
    }

    fn schedule_qr_tick(&self, id: u64, generation: u64) {
        let this = self.this.clone();
        let started = Timeout::start(&self.window, QR_SCAN_INTERVAL_MS, move || {
            if let Some(app) = this.upgrade() {
                app.drop_retired();
                app.qr_scan_tick(id, generation);
            }
        });
        match started {
            Ok(timeout) => {
                let replaced = {
                    let mut state = self.state.borrow_mut();
                    match state.qr_scanner.as_mut() {
                        Some(scanner) if scanner.id == id => scanner.timer.replace(timeout),
                        _ => Some(timeout),
                    }
                };
                if let Some(old) = replaced {
                    self.retire(old);
                }
            }
            Err(_) => {
                refused("timer");
                self.stop_qr_scanner();
            }
        }
    }

    fn qr_scan_tick(&self, id: u64, generation: u64) {
        let (detector, old_timer) = {
            let mut state = self.state.borrow_mut();
            let Some(scanner) = state.qr_scanner.as_mut().filter(|s| s.id == id) else {
                return;
            };
            (scanner.detector.clone(), scanner.timer.take())
        };
        if let Some(timer) = old_timer {
            self.retire(timer);
        }
        let Some(video) = self
            .window
            .document()
            .and_then(|document| document.get_element_by_id(QR_VIDEO_ID))
            .and_then(|element| element.dyn_into::<HtmlVideoElement>().ok())
        else {
            self.stop_qr_scanner();
            return;
        };
        if video.ready_state() < 2 {
            self.schedule_qr_tick(id, generation);
            return;
        }
        let Ok(detect_fn) = Reflect::get(&detector, &JsValue::from_str("detect"))
            .and_then(|value| value.dyn_into::<Function>())
        else {
            self.stop_qr_scanner();
            self.dispatch(Msg::QrScanOutcome {
                generation,
                outcome: QrScanOutcome::Unavailable(QrScanProblem::NoDetector),
            });
            return;
        };
        let Ok(promise) = detect_fn
            .call1(&detector, &video)
            .and_then(|value| value.dyn_into::<Promise>())
        else {
            self.schedule_qr_tick(id, generation);
            return;
        };
        let this = self.this.clone();
        let origin = self.window.location().origin().unwrap_or_default();
        spawn_local(async move {
            let detected = JsFuture::from(promise).await.ok();
            let Some(app) = this.upgrade() else {
                return;
            };
            app.drop_retired();
            let still_active = app
                .state
                .borrow()
                .qr_scanner
                .as_ref()
                .is_some_and(|scanner| scanner.id == id && scanner.generation == generation);
            if !still_active {
                return;
            }
            if let Some(raw) = detected.as_ref().and_then(first_qr_raw_value) {
                match parse_qr_payload(&raw, &origin) {
                    Ok(scanned) => {
                        app.stop_qr_scanner();
                        app.dispatch(Msg::QrScanOutcome {
                            generation,
                            outcome: QrScanOutcome::Scanned(scanned),
                        });
                        return;
                    }
                    Err(problem) => {
                        app.dispatch(Msg::QrScanOutcome {
                            generation,
                            outcome: QrScanOutcome::Problem(problem),
                        });
                    }
                }
            }
            let still_active = app
                .state
                .borrow()
                .qr_scanner
                .as_ref()
                .is_some_and(|scanner| scanner.id == id && scanner.generation == generation);
            if still_active {
                app.schedule_qr_tick(id, generation);
            }
        });
    }
}

fn stop_stream_tracks(stream: &MediaStream) {
    let tracks = stream.get_tracks();
    for index in 0..tracks.length() {
        if let Ok(track) = tracks.get(index).dyn_into::<MediaStreamTrack>() {
            track.stop();
        }
    }
}

fn make_qr_detector(window: &Window) -> Option<JsValue> {
    let ctor = Reflect::get(window, &JsValue::from_str("BarcodeDetector"))
        .ok()?
        .dyn_into::<Function>()
        .ok()?;
    let formats = Array::new();
    formats.push(&JsValue::from_str("qr_code"));
    let options = Object::new();
    Reflect::set(&options, &JsValue::from_str("formats"), &formats).ok()?;
    let args = Array::new();
    args.push(&options);
    Reflect::construct(&ctor, &args).ok()
}

fn first_qr_raw_value(found: &JsValue) -> Option<String> {
    let array = found.dyn_ref::<Array>()?;
    for index in 0..array.length() {
        let item = array.get(index);
        if let Ok(raw) = Reflect::get(&item, &JsValue::from_str("rawValue"))
            && let Some(text) = raw.as_string()
            && !text.trim().is_empty()
        {
            return Some(text);
        }
    }
    None
}

/// Where a checkout attempt is kept until its outcome is resolved; per tab, gone when it closes.
/// The value is `operation|amount_cents|checkout_id|method|account`, the checkout empty until the
/// server issued it.
const PENDING_CHECKOUT_KEY: &str = "dungeonflux.credit.pending";

/// Where the dashboard keeps the Play now key of the launcher tab it opens. It is the device's
/// (the new tab shares it; a tab's own storage would not), one key at a time, so only the latest
/// link the dashboard opened presses Play now by itself. A key is an operation id, not a secret.
const LAUNCHER_KEY: &str = "dungeonflux.launcher.key";

fn launcher_storage(window: &Window) -> Result<web_sys::Storage, StorageRefused> {
    window.local_storage().ok().flatten().ok_or(StorageRefused)
}

fn keep_launcher_key(window: &Window, operation: &str) -> Result<(), StorageRefused> {
    launcher_storage(window)?
        .set_item(LAUNCHER_KEY, operation)
        .map_err(|_| StorageRefused)
}

fn kept_launcher_key(window: &Window) -> Result<String, StorageRefused> {
    launcher_storage(window)?
        .get_item(LAUNCHER_KEY)
        .ok()
        .flatten()
        .ok_or(StorageRefused)
}

/// Where a table's action whose answer may be lost is kept until its replay is answered; per tab,
/// so a reload finds it, per table, so another table's action never replaces it, and per account,
/// so another account that signs in on this device neither finds it, sends it nor erases it. The
/// key is this prefix, the session id, a dot and the account's stable id (hex); the value is
/// `operation|action|revision`.
const PENDING_TABLE_ACTION_KEY: &str = "dungeonflux.table.pending.";

fn table_action_prefix(session_id: &str) -> String {
    format!("{PENDING_TABLE_ACTION_KEY}{session_id}.")
}

fn table_action_key(session_id: &str, account: &str) -> String {
    format!("{}{}", table_action_prefix(session_id), account)
}

fn remember_table_action(
    window: &Window,
    session_id: &str,
    pending: &PendingTableAction,
) -> Result<(), StorageRefused> {
    let storage = checkout_storage(window)?;
    let key = table_action_key(session_id, &pending.account);
    storage
        .set_item(
            &key,
            &format!(
                "{}|{}|{}",
                pending.operation,
                pending.action.key(),
                pending.revision
            ),
        )
        .map_err(|_| StorageRefused)?;
    // Written is not kept until it reads back: a storage that drops writes must not look kept.
    match storage.get_item(&key) {
        Ok(Some(text)) if text.starts_with(&pending.operation) => Ok(()),
        _ => Err(StorageRefused),
    }
}

/// Drops this account's kept action for this table; nobody else's is touched.
fn forget_table_action(
    window: &Window,
    session_id: &str,
    account: &str,
) -> Result<(), StorageRefused> {
    checkout_storage(window)?
        .remove_item(&table_action_key(session_id, account))
        .map_err(|_| StorageRefused)
}

/// The keys of every account's kept actions for this table.
fn table_action_keys(
    storage: &web_sys::Storage,
    session_id: &str,
) -> Result<Vec<String>, StorageRefused> {
    let prefix = table_action_prefix(session_id);
    let count = storage.length().map_err(|_| StorageRefused)?;
    let mut keys = Vec::new();
    for index in 0..count {
        if let Some(key) = storage.key(index).map_err(|_| StorageRefused)?
            && key.starts_with(&prefix)
        {
            keys.push(key);
        }
    }
    Ok(keys)
}

/// Drops the actions other accounts kept for this table, on this device only.
fn forget_other_accounts(
    window: &Window,
    session_id: &str,
    keep_account: &str,
) -> Result<(), StorageRefused> {
    let storage = checkout_storage(window)?;
    let keep = table_action_key(session_id, keep_account);
    for key in table_action_keys(&storage, session_id)? {
        if key != keep {
            storage.remove_item(&key).map_err(|_| StorageRefused)?;
        }
    }
    Ok(())
}

/// This account's kept action for this table, when readable, and whether another account kept one.
fn recall_table_action(
    window: &Window,
    session_id: &str,
    account: &str,
) -> Result<(Option<PendingTableAction>, bool), StorageRefused> {
    let storage = checkout_storage(window)?;
    let own_key = table_action_key(session_id, account);
    let has_other = table_action_keys(&storage, session_id)?
        .iter()
        .any(|key| *key != own_key);
    let Some(text) = storage.get_item(&own_key).map_err(|_| StorageRefused)? else {
        return Ok((None, has_other));
    };
    let fields: Vec<&str> = text.split('|').collect();
    let [operation, action, revision] = fields.as_slice() else {
        return Err(StorageRefused);
    };
    Ok((
        Some(PendingTableAction {
            account: account.to_owned(),
            operation: (*operation).to_owned(),
            action: PlacementAction::from_key(action).ok_or(StorageRefused)?,
            revision: revision.parse().map_err(|_| StorageRefused)?,
        }),
        has_other,
    ))
}

/// The tab's session storage is missing, refused the call, or held text that is not an attempt.
struct StorageRefused;

fn checkout_storage(window: &Window) -> Result<web_sys::Storage, StorageRefused> {
    window
        .session_storage()
        .ok()
        .flatten()
        .ok_or(StorageRefused)
}

fn remember_checkout(window: &Window, attempt: &PendingCheckout) -> Result<(), StorageRefused> {
    // Fields are `operation|amount|checkout|method|account`; the checkout is empty until issued.
    checkout_storage(window)?
        .set_item(
            PENDING_CHECKOUT_KEY,
            &format!(
                "{}|{}||{}|{}",
                attempt.operation,
                attempt.amount_cents,
                attempt.method.as_deref().unwrap_or_default(),
                attempt.account.as_deref().unwrap_or_default()
            ),
        )
        .map_err(|_| StorageRefused)
}

/// Ties the kept attempt to the checkout issued for it. An attempt already bound to another
/// checkout is left alone.
fn bind_checkout(window: &Window, checkout: &str) -> Result<(), StorageRefused> {
    let storage = checkout_storage(window)?;
    let Some(text) = storage
        .get_item(PENDING_CHECKOUT_KEY)
        .map_err(|_| StorageRefused)?
    else {
        return Ok(());
    };
    let mut fields: Vec<&str> = text.split('|').collect();
    // Only an attempt not yet bound to a checkout is bound.
    if fields.len() < 3 || !fields[2].is_empty() {
        return Ok(());
    }
    fields[2] = checkout;
    storage
        .set_item(PENDING_CHECKOUT_KEY, &fields.join("|"))
        .map_err(|_| StorageRefused)
}

/// Drops the kept attempt. With `only`, an attempt bound to a different checkout (or to none) is
/// left alone, so resolving one return never erases another attempt.
fn forget_checkout(window: &Window, only: Option<&str>) -> Result<(), StorageRefused> {
    let storage = checkout_storage(window)?;
    if let Some(only) = only {
        let kept = storage
            .get_item(PENDING_CHECKOUT_KEY)
            .map_err(|_| StorageRefused)?;
        if kept.as_deref().and_then(|text| text.split('|').nth(2)) != Some(only) {
            return Ok(());
        }
    }
    storage
        .remove_item(PENDING_CHECKOUT_KEY)
        .map_err(|_| StorageRefused)
}

/// The kept attempt. With `checkout`, only an attempt bound to exactly that checkout is returned,
/// so a return never replays an unrelated attempt from the same tab.
fn recall_checkout(
    window: &Window,
    checkout: Option<&str>,
) -> Result<Option<PendingCheckout>, StorageRefused> {
    let Some(text) = checkout_storage(window)?
        .get_item(PENDING_CHECKOUT_KEY)
        .map_err(|_| StorageRefused)?
    else {
        return Ok(None);
    };
    let fields: Vec<&str> = text.split('|').collect();
    let operation = fields.first().ok_or(StorageRefused)?;
    let amount_cents = fields
        .get(1)
        .ok_or(StorageRefused)?
        .parse()
        .map_err(|_| StorageRefused)?;
    let bound = fields.get(2).copied().filter(|bound| !bound.is_empty());
    if checkout.is_some_and(|wanted| bound != Some(wanted)) {
        return Ok(None);
    }
    let text = |index: usize| {
        fields
            .get(index)
            .copied()
            .filter(|field| !field.is_empty())
            .map(str::to_owned)
    };
    Ok(Some(PendingCheckout {
        operation: (*operation).to_owned(),
        amount_cents,
        method: text(3),
        account: text(4),
    }))
}

fn is_plain_left_click(event: &MouseEvent) -> bool {
    event.button() == 0
        && !event.ctrl_key()
        && !event.meta_key()
        && !event.shift_key()
        && !event.alt_key()
}

/// The browser's clock, then the delivery: the model's deadlines read the clock.
fn reply_messages(generation: u64, purpose: Purpose, reply: Reply) -> Vec<Msg> {
    let clock = clock();
    match (purpose, reply) {
        (Purpose::Operation(slot), Reply::Operation(result)) => vec![
            clock,
            Msg::OperationIssued {
                generation,
                slot,
                result,
            },
        ],
        (Purpose::Operation(_), _) => {
            // `ApiCall::Operation` only ever decodes to `Reply::Operation`.
            refused("operation");
            vec![clock]
        }
        // The report of a drawn step is settled by the runtime, never by the model.
        (Purpose::Seen, _) => Vec::new(),
        (Purpose::Reply, reply) => vec![clock, Msg::Replied { generation, reply }],
    }
}

fn build_request(http: &HttpRequest, csrf: &str, signal: &AbortSignal) -> Result<Request, JsValue> {
    let headers = Headers::new()?;
    headers.set("Accept", "application/json")?;
    if http.body.is_some() {
        headers.set("Content-Type", "application/json")?;
    }
    match http.guard {
        Guard::None => {}
        Guard::Csrf => headers.set("x-df-csrf", csrf)?,
        Guard::Device => headers.set("x-df-device", "1")?,
    }
    let init = RequestInit::new();
    init.set_method(http.method.as_str());
    init.set_headers_headers(&headers);
    init.set_credentials(RequestCredentials::SameOrigin);
    // Reads (the lobby, the pairing status) must never come from a cache.
    init.set_cache(RequestCache::NoStore);
    init.set_signal(Some(signal));
    if let Some(body) = &http.body {
        init.set_body(&JsValue::from_str(body));
    }
    Request::new_with_str_and_init(&http.path, &init)
}

/// The status and body text of the answer, or `None` when no answer arrived.
async fn fetch_answer(window: &Window, request: &Request) -> Option<(u16, String)> {
    let response = JsFuture::from(window.fetch_with_request(request))
        .await
        .ok()?
        .dyn_into::<Response>()
        .ok()?;
    let body = JsFuture::from(response.text().ok()?)
        .await
        .ok()?
        .as_string()?;
    Some((response.status(), body))
}

/// Calls `target[name](argument)` and returns what it returned.
fn call_method(
    target: &JsValue,
    name: &str,
    argument: Option<&JsValue>,
) -> Result<JsValue, JsValue> {
    let function = Reflect::get(target, &JsValue::from_str(name))?
        .dyn_into::<Function>()
        .map_err(|_| JsValue::from_str("not a function"))?;
    match argument {
        Some(argument) => function.call1(target, argument),
        None => function.call0(target),
    }
}

/// Starts `navigator.clipboard.writeText` inside the click that asked for it (the browser only
/// allows it during a user gesture) and logs a refusal when it fails.
fn copy_text(window: &Window, text: &str) {
    let started = Reflect::get(&window.navigator(), &JsValue::from_str("clipboard"))
        .and_then(|clipboard| call_method(&clipboard, "writeText", Some(&JsValue::from_str(text))))
        .and_then(|promise| promise.dyn_into::<Promise>());
    match started {
        Ok(promise) => spawn_local(async move {
            if JsFuture::from(promise).await.is_err() {
                refused("clipboard");
            }
        }),
        Err(_) => refused("clipboard"),
    }
}

/// Hands a text file to the browser through a temporary object URL and anchor. The browser reports
/// nothing back about the download itself: `true` means the link was prepared and clicked, not
/// that a file was saved.
fn download_text(window: &Window, filename: &str, content: &str) -> bool {
    let parts = js_sys::Array::new();
    parts.push(&JsValue::from_str(content));
    let Ok(blob) = web_sys::Blob::new_with_str_sequence(&parts) else {
        refused("download");
        return false;
    };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else {
        refused("download");
        return false;
    };
    let anchor = window
        .document()
        .and_then(|document| document.create_element("a").ok())
        .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok());
    let is_started = anchor.is_some_and(|anchor| {
        let is_prepared = anchor.set_attribute("href", &url).is_ok()
            && anchor.set_attribute("download", filename).is_ok();
        if is_prepared {
            anchor.click();
        }
        is_prepared
    });
    if !is_started {
        refused("download");
    }
    let _ = web_sys::Url::revoke_object_url(&url);
    is_started
}

fn read_location(window: &Window) -> Location {
    let location = window.location();
    let read = |value: Result<String, JsValue>| {
        value.unwrap_or_else(|_| {
            refused("location");
            String::new()
        })
    };
    let search = read(location.search());
    let hash = read(location.hash());
    Location {
        path: read(location.pathname()),
        query: search.strip_prefix('?').unwrap_or(&search).to_owned(),
        fragment: hash.strip_prefix('#').unwrap_or(&hash).to_owned(),
    }
}

fn location_key(location: &Location) -> String {
    format!("{}?{}", location.path, location.query)
}

/// The `sessionStorage` key that keeps the language chosen by `?lang=` for the browser session.
const LANGUAGE_KEY: &str = "df-language";

struct BrowserHost {
    window: Window,
}

impl Host for BrowserHost {
    fn location(&self) -> Location {
        read_location(&self.window)
    }

    fn offset_east_minutes(&self) -> i32 {
        // `getTimezoneOffset` is minutes west of UTC and a whole number.
        (-Date::new_0().get_timezone_offset()).round() as i32
    }

    fn replace_state(&mut self, path: &str) {
        let result = self
            .window
            .history()
            .and_then(|history| history.replace_state_with_url(&JsValue::NULL, "", Some(path)));
        if result.is_err() {
            refused("history");
        }
    }

    fn install_panic_hook(&mut self) {
        std::panic::set_hook(Box::new(|info| {
            console_error(Log::Panicked {
                message: &info.to_string(),
            });
        }));
    }

    fn stored_language(&self) -> Option<crate::copy::Lang> {
        self.window
            .session_storage()
            .ok()
            .flatten()
            .and_then(|storage| storage.get_item(LANGUAGE_KEY).ok().flatten())
            .and_then(|code| crate::copy::Lang::from_code(&code))
    }

    fn remember_language(&mut self, language: crate::copy::Lang) {
        let kept = self
            .window
            .session_storage()
            .ok()
            .flatten()
            .is_some_and(|storage| storage.set_item(LANGUAGE_KEY, language.code()).is_ok());
        if !kept {
            refused("language");
        }
    }

    fn start_router(&mut self, started: Msg, language: crate::copy::Lang) {
        if let Msg::Started { route, .. } = &started {
            console::info_1(&JsValue::from_str(&diagnostics::line(Log::Booted {
                route: route.name(),
            })));
        }
        let mounted = self.window.document().and_then(|document| {
            document
                .get_element_by_id("app")
                .map(|mount| (document, mount))
        });
        let Some((document, mount)) = mounted else {
            refused("mount");
            return;
        };
        match App::start(self.window.clone(), document, mount) {
            Ok(app) => {
                APP.with(|slot| *slot.borrow_mut() = Some(Rc::clone(&app)));
                app.dispatch(Msg::LanguageChosen(language));
                app.dispatch(started);
            }
            Err(_) => refused("listener"),
        }
    }
}

/// The browser's UTC offset (minutes east) for one instant, so daylight saving is right for every
/// date shown or asked for, not just for today.
fn browser_offset_east_at(at_ms: u64) -> i32 {
    // `getTimezoneOffset` is minutes west of UTC and a whole number.
    (-Date::new(&JsValue::from_f64(at_ms as f64)).get_timezone_offset()).round() as i32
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
