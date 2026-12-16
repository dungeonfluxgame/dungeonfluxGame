use futures::{
    FutureExt,
    future::{Either, select},
};
use gloo_timers::future::TimeoutFuture;
use web_time::Instant;

use df_rpc_bridge::{BrowserConnection, ConnectionSnapshot, RPC_MESSAGE_BYTES};

use crate::browser::{FixtureClient, request, require, sample, tunnel_url};

#[cfg(all(debug_assertions, feature = "browser-callback-overflow-fixture"))]
use std::{cell::RefCell, rc::Rc};
#[cfg(all(debug_assertions, feature = "browser-callback-overflow-fixture"))]
use web_sys::Document;

#[cfg(all(debug_assertions, feature = "browser-callback-overflow-fixture"))]
use crate::qualification_verdict::{self, TerminalEvidence};

#[cfg(all(debug_assertions, feature = "browser-callback-overflow-fixture"))]
use super::callback_progress;
#[cfg(all(debug_assertions, feature = "browser-callback-overflow-fixture"))]
use super::support::{display, incomplete_observation};

pub(super) async fn probe(
    kind: &str,
) -> Result<(ConnectionSnapshot, ConnectionSnapshot, tonic::Code, f64), String> {
    let (connection, channel) =
        BrowserConnection::connect(&tunnel_url(&format!("/malicious/{kind}"))?)
            .await
            .map_err(|error| error.to_string())?;
    let mut client = FixtureClient::new(channel).max_decoding_message_size(RPC_MESSAGE_BYTES);
    let started = Instant::now();
    let result = select(
        client.unary(request(sample(0))?).boxed_local(),
        TimeoutFuture::new(2500).boxed_local(),
    )
    .await;
    let status = match result {
        Either::Left((result, _)) => result
            .err()
            .ok_or("malicious peer returned accepted RPC")?
            .code(),
        Either::Right(((), rpc)) => {
            drop(rpc);
            return Err(format!(
                "malicious {kind} peer did not terminate within 2500ms"
            ));
        }
    };
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    TimeoutFuture::new(10).await;
    let snapshot = connection.snapshot().map_err(|error| error.to_string())?;
    require(
        snapshot.rejected || snapshot.driver_failed || kind == "header",
        "no controlled adapter/HTTP2 rejection observed",
    )?;
    if kind == "websocket" {
        require(
            snapshot.rejected
                && snapshot.websocket_receive.peak == df_rpc_bridge::MESSAGE_BYTES + 1
                && snapshot.browser_callback_vec_capacity.total == 0
                && snapshot.callback_bytes.total == 0,
            "oversized engine receipt was not actually rejected before Rust copying",
        )?;
    }
    if kind == "header" {
        require(
            snapshot.received_frames >= 2 && elapsed_ms < 1000.0,
            "header-list probe ended through server timeout rather than bounded stream rejection",
        )?;
    }
    if kind == "control-rate" {
        require(
            snapshot.rejected
                && snapshot.received_control_frames == 100
                && snapshot.received_frames == 101
                && snapshot.incoming_control_window.len() == 100
                && snapshot
                    .rejected_control
                    .is_some_and(|frame| frame.kind == 4),
            "exact 101st incoming control did not trigger adapter rate rejection",
        )?;
    }
    connection.close();
    TimeoutFuture::new(20).await;
    let closed = connection.snapshot().map_err(|error| error.to_string())?;
    require(
        closed.closed
            && closed.callback_bytes.current == 0
            && closed.callback_items.current == 0
            && closed.browser_callback_vec_capacity.current == 0,
        "malicious probe left browser callback ownership after close",
    )?;
    Ok((snapshot, closed, status, elapsed_ms))
}

#[cfg(all(debug_assertions, feature = "browser-callback-overflow-fixture"))]
pub(super) async fn observe_callback_overflow(
    document: &Document,
    evidence: &Rc<RefCell<TerminalEvidence>>,
    measured: &Rc<RefCell<Option<callback_progress::PressureReport>>>,
    observation_report: &str,
    text: &mut String,
) -> Result<(), qualification_verdict::TerminalOutcome> {
    let pending_report_start = text.len();
    text.push_str(concat!(
        "INCONCLUSIVE · callback overflow observation pending. Overflow socket snapshot and ",
        "cleanup: UNPERFORMED until the bounded observer returns; earlier closed snapshot ",
        "belongs only to the pressure connection.\n"
    ));
    *measured.borrow_mut() = Some(callback_progress::PressureReport {
        text: text.clone(),
        retained_in_failure: false,
    });
    display(document, &format!("{text}\n{observation_report}"));
    let url = tunnel_url("/malicious/callback-overflow")
        .map_err(|error| incomplete_observation(&error))?;
    let (result, before, closed) = df_rpc_bridge::observe_callback_overflow_fixture(&url).await;
    let complete_receipts = before.as_ref().is_some_and(|snapshot| {
        snapshot.websocket_receive.total == 5 * df_rpc_bridge::MESSAGE_BYTES
            && snapshot.websocket_receive_items.total == 5
    });
    let overflow_observed = before.as_ref().is_some_and(|snapshot| {
        snapshot.rejected
            && complete_receipts
            && snapshot.websocket_receive.peak == df_rpc_bridge::MESSAGE_BYTES
            && snapshot.websocket_receive_items.peak == 1
            && snapshot.callback_bytes.total == df_rpc_bridge::RECEIVE_BYTES
            && snapshot.callback_bytes.peak == df_rpc_bridge::RECEIVE_BYTES
            && snapshot.callback_items.total == 4
            && snapshot.callback_items.peak == 4
            && snapshot.browser_callback_vec_capacity.total == df_rpc_bridge::RECEIVE_BYTES
            && snapshot.callback_bytes.current == 0
            && snapshot.callback_items.current == 0
            && snapshot.browser_callback_vec_capacity.current == 0
            && snapshot.websocket_receive.current == 0
            && snapshot.websocket_receive_items.current == 0
            && snapshot.received_frames == 0
            && snapshot.decode_yields == 0
    });
    let owner_cleanup_observed = closed.as_ref().is_ok_and(|snapshot| {
        snapshot.closed
            && snapshot.callback_bytes.current == 0
            && snapshot.callback_items.current == 0
            && snapshot.browser_callback_vec_capacity.current == 0
            && snapshot.websocket_receive.current == 0
            && snapshot.websocket_receive_items.current == 0
    });
    let resource_breach = before
        .iter()
        .chain(closed.as_ref().ok())
        .map(|snapshot| qualification_verdict::evaluate(Some(snapshot), false, false))
        .find(|verdict| verdict.stop_owned_run);
    let qualified = result.is_ok() && overflow_observed && owner_cleanup_observed;
    let missing_observation = !complete_receipts || closed.is_err();
    let disposition = if resource_breach.is_some() {
        "FAIL"
    } else if missing_observation {
        "INCONCLUSIVE"
    } else if qualified {
        "PASS"
    } else {
        "FAIL"
    };
    text.truncate(pending_report_start);
    text.push_str(&format!(
        "{disposition} · callback queue overflow witness. Expected: engine callbacks=5 \
         × 256KiB; accepted Rust queue=4 × 256KiB; fifth refused before copy; incoming \
         reads unpolled.\nObservation result: {result:?}\n\
         Last pre-close callback snapshot: {before:?}\n\
         Callback overflow post-close snapshot: {closed:?}\n"
    ));
    // Keep the typed disposition and actual partial snapshots before publication.
    *measured.borrow_mut() = Some(callback_progress::PressureReport {
        text: text.clone(),
        retained_in_failure: resource_breach.is_some(),
    });
    display(document, &format!("{text}\n{observation_report}"));
    if let Some(verdict) = resource_breach {
        let failure_report =
            format!("{}\n{text}", qualification_verdict::format_verdict(verdict));
        evidence
            .borrow_mut()
            .record_failure(verdict, failure_report);
        return Err(qualification_verdict::TerminalOutcome::from_verdict(
            verdict,
            "Measured callback overflow resource breach; owned socket already dropped.",
        ));
    }
    if missing_observation {
        let deadline = result
            .as_ref()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::TimedOut);
        return Err(incomplete_observation(if deadline {
            "Callback overflow deadline expired without the complete actual witness."
        } else {
            "Callback overflow delivery or cleanup metrics are incomplete."
        }));
    }
    if !qualified {
        return Err(qualification_verdict::TerminalOutcome::from_verdict(
            qualification_verdict::Verdict {
                observed_subcase: qualification_verdict::Outcome::Fail,
                full_g02: qualification_verdict::Outcome::Inconclusive,
                stop_owned_run: false,
                block_dependents: true,
            },
            "Complete actual callback overflow witness or owner cleanup mismatched.",
        ));
    }
    Ok(())
}
