use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use futures::channel::oneshot;
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::Document;

use df_protocol::transport_fixture::Sample;
use df_rpc_bridge::{BrowserConnection, ConnectionSnapshot};

use crate::browser::{FixtureClient, request, require, sample};
use crate::qualification_verdict::{self, TerminalEvidence, Verdict};

use super::callback_progress;

pub(super) fn stop_on_resource_breach(
    connection: &BrowserConnection,
    snapshot: &ConnectionSnapshot,
    evidence: &Rc<RefCell<TerminalEvidence>>,
) -> Result<(), qualification_verdict::TerminalOutcome> {
    let verdict = qualification_verdict::evaluate(Some(snapshot), false, false);
    if verdict.stop_owned_run {
        evidence.borrow_mut().record_failure(
            verdict,
            format!(
                "{}\nFAIL · measured resource bound exceeded; owned browser connection \
                 closed immediately.\nSnapshot: {snapshot:?}\nBuild: {}\n",
                qualification_verdict::format_verdict(verdict),
                crate::BUILD_ID,
            ),
        );
        connection.close();
        return Err(qualification_verdict::TerminalOutcome::from_verdict(
            verdict,
            "Resource bound exceeded; owned browser connection closed immediately.",
        ));
    }
    Ok(())
}

pub(super) fn local_verdict(snapshot: &ConnectionSnapshot, observed: bool) -> Verdict {
    qualification_verdict::evaluate(Some(snapshot), observed, false)
}

pub(super) fn incomplete_observation(reason: &str) -> qualification_verdict::TerminalOutcome {
    qualification_verdict::TerminalOutcome::inconclusive(reason)
}

pub(super) fn memory_bytes() -> Result<usize, String> {
    let memory = wasm_bindgen::memory()
        .dyn_into::<js_sys::WebAssembly::Memory>()
        .map_err(|_| "WASM memory unavailable")?;
    let buffer = memory
        .buffer()
        .dyn_into::<js_sys::ArrayBuffer>()
        .map_err(|_| "WASM memory buffer unavailable")?;
    Ok(buffer.byte_length() as usize)
}

struct AnimationFrame {
    id: i32,
    _callback: Closure<dyn FnMut(f64)>,
}

impl Drop for AnimationFrame {
    fn drop(&mut self) {
        if let Some(window) = web_sys::window() {
            let _ = window.cancel_animation_frame(self.id);
        }
    }
}

async fn frame() -> Result<f64, String> {
    let (sender, receiver) = oneshot::channel();
    let mut sender = Some(sender);
    let callback = Closure::wrap(Box::new(move |time| {
        if let Some(sender) = sender.take() {
            let _ = sender.send(time);
        }
    }) as Box<dyn FnMut(f64)>);
    let id = web_sys::window()
        .ok_or("window unavailable")?
        .request_animation_frame(callback.as_ref().unchecked_ref())
        .map_err(|_| "animation frame unavailable")?;
    let _owner = AnimationFrame {
        id,
        _callback: callback,
    };
    receiver
        .await
        .map_err(|_| "animation frame owner dropped".to_owned())
}

pub(super) async fn heartbeat(
    connection: &BrowserConnection,
    done: Rc<Cell<bool>>,
    completed: Rc<Cell<u8>>,
    observations: &Rc<RefCell<callback_progress::CallbackProgress>>,
) -> Result<(), String> {
    loop {
        let time_ms = frame().await?;
        let snapshot = connection.snapshot().map_err(|error| error.to_string())?;
        observations
            .borrow_mut()
            .record(callback_progress::FramePoint {
                time_ms,
                callback_bytes: snapshot.callback_bytes.total,
                callback_items: snapshot.callback_items.total,
                decode_yields: snapshot.decode_yields,
                completed_classes: completed.get(),
            })
            .map_err(|error| error.to_string())?;
        if done.get() {
            return observations
                .borrow()
                .qualify()
                .map_err(|error| error.to_string());
        }
    }
}

pub(super) fn percentile(samples: &[f64], percentile: usize) -> f64 {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[(sorted.len() * percentile)
        .div_ceil(100)
        .saturating_sub(1)
        .min(sorted.len() - 1)]
}

pub(super) fn display(document: &Document, text: &str) {
    if let Some(element) = document.get_element_by_id("qualification") {
        element.set_text_content(Some(text));
    }
}

pub(super) fn display_callback_capacity(document: &Document, text: &str) {
    if let Some(element) = document.get_element_by_id("callback-capacity-report") {
        element.set_text_content(Some(text));
    }
}

pub(super) fn display_connection_credit(document: &Document, text: &str) {
    if let Some(element) = document.get_element_by_id("connection-credit-report") {
        element.set_text_content(Some(text));
    }
}

pub(super) async fn stats(client: &mut FixtureClient) -> Result<Sample, String> {
    client
        .unary(request(Sample {
            payload: b"stats".to_vec(),
            ..sample(0)
        })?)
        .await
        .map(|response| response.into_inner())
        .map_err(|error| error.to_string())
}

pub(crate) async fn save_report(kind: &str, text: &str) -> Result<(), String> {
    if kind == "qualification" && text.len() > 64 * 1024 {
        return Err(concat!(
            "qualification report exceeds its64KiB publication bound; ",
            "full page evidence was retained, not truncated"
        )
        .to_owned());
    }
    let options = web_sys::RequestInit::new();
    options.set_method("POST");
    options.set_body(&JsValue::from_str(text));
    let window = web_sys::window().ok_or("window unavailable")?;
    let response = wasm_bindgen_futures::JsFuture::from(
        window.fetch_with_str_and_init(&format!("/fixture-report/{kind}"), &options),
    )
    .await
    .map_err(|_| "loopback evidence report failed")?
    .dyn_into::<web_sys::Response>()
    .map_err(|_| "loopback evidence response unavailable")?;
    require(
        response.status() == 204,
        "loopback evidence report rejected",
    )
}
