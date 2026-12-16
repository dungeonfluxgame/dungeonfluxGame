use std::{cell::RefCell, rc::Rc};

use futures::{
    FutureExt,
    future::{Either, join_all, select},
};
use gloo_timers::future::TimeoutFuture;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::Document;
use web_time::Instant;

use df_protocol::transport_fixture::Sample;
use df_rpc_bridge::{BrowserConnection, ConnectionSnapshot, RPC_MESSAGE_BYTES};

use crate::browser::{FixtureClient, request, require, sample, tunnel_url};
use crate::qualification_verdict::{self, TerminalEvidence, Verdict};

use super::support::{
    display_connection_credit, local_verdict, memory_bytes, save_report, stats,
    stop_on_resource_breach,
};

struct CreditPoint {
    elapsed_ms: f64,
    snapshot: ConnectionSnapshot,
    wasm_buffer_bytes: usize,
}

fn credit_point(connection: &BrowserConnection, started: Instant) -> Result<CreditPoint, String> {
    Ok(CreditPoint {
        elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        snapshot: connection.snapshot().map_err(|error| error.to_string())?,
        wasm_buffer_bytes: memory_bytes()?,
    })
}

fn credit_line(label: &str, point: &CreditPoint) -> String {
    let credit = &point.snapshot.receive_credit;
    format!(
        "{label} at {:.1}ms: connection available={} DATA={} WINDOW_UPDATE={} \
         peak_grant={} peak_held={}; callback bytes={}/{} items={}/{} \
         retained Vec capacity={}/{}; WASM buffer={} bytes\n",
        point.elapsed_ms,
        credit.available,
        credit.data_bytes,
        credit.update_bytes,
        credit.peak_grant,
        credit.peak_held,
        point.snapshot.callback_bytes.current,
        point.snapshot.callback_bytes.peak,
        point.snapshot.callback_items.current,
        point.snapshot.callback_items.peak,
        point.snapshot.browser_callback_vec_capacity.current,
        point.snapshot.browser_callback_vec_capacity.peak,
        point.wasm_buffer_bytes,
    )
}

async fn consume_credit_stream(
    index: usize,
    mut stream: tonic::Streaming<Sample>,
) -> Result<usize, String> {
    let mut bytes = 0;
    for sequence in 0..8 {
        let message = stream
            .message()
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("credit stream {index} ended before eight replies"))?;
        require(
            message.sequence == sequence
                && message.payload.len() == 49_152
                && message.payload.iter().all(|byte| *byte == 0x5a),
            "credit stream sequence or payload changed",
        )?;
        bytes += message.payload.len();
    }
    require(
        stream
            .message()
            .await
            .map_err(|error| error.to_string())?
            .is_none(),
        "credit stream returned an extra reply",
    )?;
    require(
        stream
            .trailers()
            .await
            .map_err(|error| error.to_string())?
            .is_some_and(|trailers| {
                trailers
                    .get("fixture-terminal")
                    .is_some_and(|value| value == "observed")
            }),
        "credit stream terminal trailers missing",
    )?;
    Ok(bytes)
}

async fn observe_connection_credit(
    document: &Document,
    connection: &BrowserConnection,
    channel: df_rpc_bridge::BrowserChannel,
    report: &mut String,
    evidence: &Rc<RefCell<TerminalEvidence>>,
) -> Result<(String, Verdict), qualification_verdict::TerminalOutcome> {
    let started = Instant::now();
    let baseline = credit_point(connection, started)?;
    report.push_str(&credit_line("Baseline", &baseline));
    let opened = join_all((0..4).map(|_| {
        let mut client =
            FixtureClient::new(channel.clone()).max_decoding_message_size(RPC_MESSAGE_BYTES);
        async move {
            client
                .server_stream(request(Sample {
                    sequence: 8,
                    payload: b"pressure:slow".to_vec(),
                    ..sample(0)
                })?)
                .await
                .map(|response| response.into_inner())
                .map_err(|error| error.to_string())
        }
    }))
    .await;
    let mut streams = Vec::with_capacity(4);
    for opened_stream in opened {
        streams.push(opened_stream?);
    }
    // Retain all four response bodies without polling message() until sampling ends.
    let mut held = Vec::with_capacity(4);
    held.push(credit_point(connection, started)?);
    for _ in 0..3 {
        TimeoutFuture::new(250).await;
        held.push(credit_point(connection, started)?);
    }
    for (index, point) in held.iter().enumerate() {
        report.push_str(&credit_line(&format!("Held sample {index}"), point));
        stop_on_resource_breach(connection, &point.snapshot, evidence)?;
        require(
            point.snapshot.envelope_within_limit()
                && point.snapshot.callback_bytes.current <= 1024 * 1024
                && point.snapshot.callback_items.current <= 256
                && !point.snapshot.rejected
                && !point.snapshot.driver_failed,
            "held connection exceeded existing resource/protocol bounds",
        )?;
    }
    display_connection_credit(document, report);
    let last = held.last().ok_or("held credit sample missing")?;
    let previous = &held[held.len() - 2];
    let before_previous = &held[held.len() - 3];
    let stalled_data = last.snapshot.receive_credit.data_bytes
        == previous.snapshot.receive_credit.data_bytes
        && previous.snapshot.receive_credit.data_bytes
            == before_previous.snapshot.receive_credit.data_bytes
        && last.snapshot.receive_credit.data_bytes > baseline.snapshot.receive_credit.data_bytes;
    let stalled_updates = last.snapshot.receive_credit.update_bytes
        == previous.snapshot.receive_credit.update_bytes
        && previous.snapshot.receive_credit.update_bytes
            == before_previous.snapshot.receive_credit.update_bytes;
    let observed_exhaustion = stalled_data
        && stalled_updates
        && last.snapshot.receive_credit.available == 0
        && previous.snapshot.receive_credit.available == 0;
    let credit_verdict = local_verdict(&last.snapshot, observed_exhaustion);
    let credit_result = if credit_verdict.observed_subcase == qualification_verdict::Outcome::Pass {
        concat!(
            "PASS · directly observed zero connection DATA credit and no DATA/WINDOW_UPDATE ",
            "progress across two 250ms held intervals"
        )
    } else {
        concat!(
            "INCONCLUSIVE · held snapshots do not establish connection-credit exhaustion; ",
            "remaining credit, stream-level credit, scheduling, and pre-callback allocation ",
            "cannot be attributed from this connection snapshot"
        )
    };
    report.push_str(credit_result);
    report.push('\n');

    let mut unary_client = FixtureClient::new(channel).max_decoding_message_size(RPC_MESSAGE_BYTES);
    let unary_started = Instant::now();
    let unary = async move {
        let response = unary_client
            .unary(request(sample(77))?)
            .await
            .map_err(|error| error.to_string())?;
        require(
            response
                .metadata()
                .get("fixture-server")
                .is_some_and(|value| value == "native-tonic"),
            "same-connection unary metadata missing",
        )?;
        let output = response.into_inner();
        require(
            output.sequence == 77 && output.payload == b"synthetic protobuf",
            "same-connection unary response changed",
        )?;
        Ok::<f64, String>(unary_started.elapsed().as_secs_f64() * 1000.0)
    };
    let (early_unary, pending_unary) =
        match select(unary.boxed_local(), TimeoutFuture::new(200).boxed_local()).await {
            Either::Left((result, _)) => (Some(result), None),
            Either::Right(((), pending)) => (None, Some(pending)),
        };
    report.push_str(if early_unary.is_some() {
        "Unary completed while stream bodies remained unpolled.\n"
    } else {
        "Unary still pending after 200ms with stream bodies unpolled; resuming streams.\n"
    });
    display_connection_credit(document, report);
    let resumed = join_all(
        streams
            .into_iter()
            .enumerate()
            .map(|(index, stream)| consume_credit_stream(index, stream)),
    );
    let unary_done = async move {
        match pending_unary {
            Some(pending) => pending.await,
            None => early_unary.ok_or("unary result missing".to_owned())?,
        }
    };
    let (stream_results, unary_result) = futures::join!(resumed, unary_done);
    let mut payload_bytes = 0;
    for stream_result in stream_results {
        payload_bytes += stream_result?;
    }
    require(
        payload_bytes == 32 * 49_152,
        "credit stream byte count changed",
    )?;
    let unary_ms = unary_result?;
    let resumed_point = credit_point(connection, started)?;
    stop_on_resource_breach(connection, &resumed_point.snapshot, evidence)?;
    report.push_str(&credit_line("Resumed", &resumed_point));
    require(
        resumed_point.snapshot.envelope_within_limit()
            && !resumed_point.snapshot.rejected
            && !resumed_point.snapshot.driver_failed,
        "resumed connection exceeded existing resource/protocol bounds",
    )?;
    require(
        resumed_point.snapshot.receive_credit.data_bytes > last.snapshot.receive_credit.data_bytes
            && resumed_point.snapshot.receive_credit.update_bytes
                > last.snapshot.receive_credit.update_bytes,
        "resumption lacked directly observed connection DATA and WINDOW_UPDATE progress",
    )?;
    report.push_str(&format!(
        "PASS · four streams, 32 exact replies, {payload_bytes} payload bytes, all terminal \
         trailers; same-connection unary metadata/response in {unary_ms:.1}ms; directly \
         observed resumed DATA/WINDOW_UPDATE progress.\n"
    ));
    Ok((credit_result.to_owned(), credit_verdict))
}

pub(super) async fn save_credit_report(
    generation: u64,
    phase: u8,
    report: &str,
) -> Result<(), String> {
    save_report(
        &format!("connection-credit?generation={generation}&phase={phase}"),
        report,
    )
    .await
}

async fn require_stale_credit_report_rejected(
    generation: u64,
    expected_report: &str,
) -> Result<(), String> {
    let window = web_sys::window().ok_or("window unavailable")?;
    let older_generation = generation
        .checked_sub(1)
        .filter(|value| *value > 0)
        .ok_or("report generation has no older valid generation")?;
    for (stale_generation, stale_phase) in [(generation, 0), (older_generation, 2)] {
        let options = web_sys::RequestInit::new();
        options.set_method("POST");
        options.set_body(&JsValue::from_str(
            "STALE · must not replace current report",
        ));
        let response = wasm_bindgen_futures::JsFuture::from(window.fetch_with_str_and_init(
            &format!(
                "/fixture-report/connection-credit\
                        ?generation={stale_generation}&phase={stale_phase}"
            ),
            &options,
        ))
        .await
        .map_err(|_| "stale report request failed")?
        .dyn_into::<web_sys::Response>()
        .map_err(|_| "stale report response unavailable")?;
        require(
            response.status() == 409,
            "stale report was not refused with HTTP 409",
        )?;
    }
    let response = wasm_bindgen_futures::JsFuture::from(
        window.fetch_with_str("/fixture-report/connection-credit"),
    )
    .await
    .map_err(|_| "stored report request failed")?
    .dyn_into::<web_sys::Response>()
    .map_err(|_| "stored report response unavailable")?;
    require(response.status() == 200, "stored report GET failed")?;
    let stored = wasm_bindgen_futures::JsFuture::from(
        response
            .text()
            .map_err(|_| "stored report body unavailable")?,
    )
    .await
    .map_err(|_| "stored report body read failed")?
    .as_string()
    .ok_or("stored report was not text")?;
    require(
        stored == expected_report,
        "stale publication changed the stored report",
    )
}

async fn observe_browser_connection_drop() -> Result<String, String> {
    let (connection, channel) = BrowserConnection::connect(&tunnel_url("/tunnel")?)
        .await
        .map_err(|error| error.to_string())?;
    let mut monitor =
        FixtureClient::new(channel.clone()).max_decoding_message_size(RPC_MESSAGE_BYTES);
    let baseline = stats(&mut monitor).await?;
    let mut waiting_client =
        FixtureClient::new(channel).max_decoding_message_size(RPC_MESSAGE_BYTES);
    let waiting = waiting_client
        .unary(request(Sample {
            behavior: df_protocol::transport_fixture::sample::Behavior::Wait as i32,
            ..sample(0)
        })?)
        .boxed_local();
    let pending = match select(waiting, TimeoutFuture::new(40).boxed_local()).await {
        Either::Left((Ok(_), _)) => {
            return Err("waiting generated unary succeeded before owner drop".to_owned());
        }
        Either::Left((Err(error), _)) => {
            return Err(format!(
                "waiting generated unary failed before owner drop: {error}"
            ));
        }
        Either::Right(((), pending)) => pending,
    };
    let mut active_observed = false;
    for _ in 0..20 {
        if stats(&mut monitor).await?.active_calls > baseline.active_calls {
            active_observed = true;
            break;
        }
        TimeoutFuture::new(20).await;
    }
    require(
        active_observed,
        "waiting generated unary never became active on server",
    )?;
    let before_drop = connection.snapshot().map_err(|error| error.to_string())?;
    drop(connection);
    let terminal = match select(pending, TimeoutFuture::new(1000).boxed_local()).await {
        Either::Left((result, _)) => result
            .err()
            .ok_or("waiting generated unary succeeded after owner drop")?,
        Either::Right(((), pending)) => {
            drop(pending);
            return Err("waiting generated unary remained pending after owner drop".to_owned());
        }
    };
    let (replacement, replacement_channel) = BrowserConnection::connect(&tunnel_url("/tunnel")?)
        .await
        .map_err(|error| error.to_string())?;
    let mut replacement_client =
        FixtureClient::new(replacement_channel).max_decoding_message_size(RPC_MESSAGE_BYTES);
    let mut released = None;
    for _ in 0..30 {
        let point = stats(&mut replacement_client).await?;
        if point.sequence > baseline.sequence && point.active_calls <= baseline.active_calls {
            released = Some(point);
            break;
        }
        TimeoutFuture::new(20).await;
    }
    let released = released.ok_or("dropped connection did not release server call")?;
    let reply = replacement_client
        .unary(request(sample(9001))?)
        .await
        .map_err(|error| error.to_string())?
        .into_inner();
    require(
        reply.sequence == 9001,
        "replacement connection unary did not recover",
    )?;
    replacement.close();
    Ok(format!(
        "PASS · real generated Wait unary active on server, owner dropped implicitly, pending \
         future returned typed {terminal:?} before 1000ms; cancellation count {}→{}, active \
         calls {}→{}, replacement connection unary recovered. Pre-drop snapshot: \
         {before_drop:?}\n",
        baseline.sequence, released.sequence, baseline.active_calls, released.active_calls,
    ))
}

pub(super) async fn run_connection_credit(
    document: &Document,
    generation: u64,
    evidence: &Rc<RefCell<TerminalEvidence>>,
) -> Result<(), qualification_verdict::TerminalOutcome> {
    let running_report = "RUNNING · connection-credit observation admitted";
    save_credit_report(generation, 0, running_report).await?;
    display_connection_credit(document, "RUNNING · opening four pressure:slow streams");
    let (connection, channel) = BrowserConnection::connect(&tunnel_url("/tunnel")?)
        .await
        .map_err(|error| error.to_string())?;
    let closed_channel = channel.clone();
    let mut observations = String::new();
    let outcome =
        observe_connection_credit(document, &connection, channel, &mut observations, evidence)
            .await;
    if let Err(error) = &outcome {
        let verdict = error.verdict();
        if verdict.full_g02 == qualification_verdict::Outcome::Fail {
            let measured_report = format!(
                "{}\n{}\n{}Build: {}\n",
                qualification_verdict::format_verdict(verdict),
                error.detail(),
                observations,
                crate::BUILD_ID,
            );
            let mut evidence = evidence.borrow_mut();
            evidence.record_failure(verdict, measured_report.clone());
            evidence.update_report(measured_report);
        }
    }
    connection.close();
    TimeoutFuture::new(20).await;
    let closed = connection.snapshot().map_err(|error| error.to_string());
    let cleaned = closed.as_ref().is_ok_and(|snapshot| {
        snapshot.closed
            && snapshot.callback_bytes.current == 0
            && snapshot.callback_items.current == 0
            && snapshot.browser_callback_vec_capacity.current == 0
    });
    require(cleaned, "explicit close did not release browser callbacks")?;
    let mut closed_client =
        FixtureClient::new(closed_channel).max_decoding_message_size(RPC_MESSAGE_BYTES);
    let closed_status = match select(
        closed_client.unary(request(sample(9002))?).boxed_local(),
        TimeoutFuture::new(1000).boxed_local(),
    )
    .await
    {
        Either::Left((result, _)) => result
            .err()
            .ok_or("generated unary succeeded after explicit close")?,
        Either::Right(((), pending)) => {
            drop(pending);
            return Err("generated unary remained pending after explicit close".into());
        }
    };
    let drop_observation = observe_browser_connection_drop().await?;
    require_stale_credit_report_rejected(generation, running_report).await?;
    let (status, verdict) = match outcome {
        Ok((credit_result, verdict)) => (credit_result, verdict),
        Err(error) => (error.detail().to_owned(), error.verdict()),
    };
    let browser = web_sys::window()
        .ok_or("window unavailable")?
        .navigator()
        .user_agent()
        .map_err(|_| "user agent unavailable")?;
    let report = format!(
        "{status}\n{}\n{observations}Callback cleanup observed: {cleaned}\n\
         Post-close snapshot: {closed:?}\nPASS · post-explicit-close generated unary \
         returned typed {closed_status:?} before 1000ms.\n{drop_observation}PASS · stale \
         phase/generation POST returned HTTP 409 and GET preserved the admitted report.\n\
         Browser: {browser}\nBuild: {}\nReport generation: {generation}\nScope: connection \
         wire DATA credit is not stream credit or memory allocation. WASM buffer length is \
         the whole allocated linear memory, not live heap or browser-engine storage. Hostile \
         over-credit bursts, full G02/D03, total 8 MiB, pre-callback allocation, \
         128-frame/256 KiB control queue and fairness, physical phones, audio, gameplay and \
         production remain pending.\n",
        qualification_verdict::format_verdict(verdict),
        crate::BUILD_ID,
    );
    evidence.borrow_mut().update_report(report.clone());
    save_credit_report(generation, 1, &report).await?;
    require_stale_credit_report_rejected(generation, &report).await?;
    display_connection_credit(document, &report);
    Ok(())
}
