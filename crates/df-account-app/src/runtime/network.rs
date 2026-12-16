use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    AbortController, AbortSignal, Headers, Request, RequestCache, RequestCredentials, RequestInit,
    Response, Window,
};

use crate::{
    api::{ApiCall, Guard, HttpRequest, Method, Reply},
    diagnostics::Event as Log,
    state::{Msg, OperationSlot},
    wire_campaign::TableSeenRequest,
};

use super::{
    App,
    browser::{Timeout, clock, console_error, console_warn, elapsed_ms, refused},
};

/// Requests allowed in flight at once; a seventeenth is refused as lost instead of queued.
const MAXIMUM_IN_FLIGHT: usize = 16;

#[derive(Clone, Copy)]
pub(super) enum Purpose {
    /// The answer is a `Msg::Replied`.
    Reply,
    /// The answer is an issued operation id for this form slot.
    Operation(OperationSlot),
    /// The answer to the report that a step was drawn: it only settles that report.
    Seen,
}

/// A request that has been sent and not yet answered, cancelled or timed out.
pub(super) struct InFlight {
    call: ApiCall,
    method: Method,
    generation: u64,
    purpose: Purpose,
    pub(super) controller: AbortController,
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

impl App {
    /// Tells the server which step of the table is now drawn, after the patch is applied (`Some`:
    /// whether the DOM took it) or when a retry timer fires (`None`): the only thing that lets a
    /// preview count a person as having seen it. A step is counted as told only once the server
    /// accepted the report; a lost one is sent again after a bounded, growing wait (`ack`).
    pub(super) fn acknowledge_rendered(&self, is_drawn: Option<bool>) {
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

    pub(super) fn start_request(&self, generation: u64, call: ApiCall, purpose: Purpose) {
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

    pub(super) fn cancel_pending(&self) {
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
    pub(super) fn cancel_timer(&self, id: u64) {
        let timer = self.state.borrow_mut().timers.remove(&id);
        if let Some(timer) = timer {
            self.retire(timer);
        }
    }

    pub(super) fn start_timer(&self, generation: u64, delay_ms: u32) -> Option<u64> {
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
