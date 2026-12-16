use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use futures::{
    SinkExt,
    channel::{mpsc, oneshot},
};
use gloo_timers::future::TimeoutFuture;
use web_sys::Document;
use web_time::Instant;

use df_protocol::transport_fixture::Sample;
use df_rpc_bridge::{BrowserConnection, RPC_MESSAGE_BYTES};

use crate::browser::{FixtureClient, request, require, sample, tunnel_url};
use crate::qualification_verdict::{self, TerminalEvidence};

use super::callback_progress;
#[cfg(all(debug_assertions, feature = "browser-callback-overflow-fixture"))]
use super::probes::observe_callback_overflow;
use super::probes::probe;
use super::support::{
    display, heartbeat, local_verdict, memory_bytes, percentile, save_report, stats,
    stop_on_resource_breach,
};

#[derive(Debug)]
struct StreamObservation {
    payload_bytes: usize,
    memory_peak: usize,
    first_message_ms: f64,
    arrival_gaps_ms: Vec<f64>,
}

type FirstProgressGate = (oneshot::Sender<()>, oneshot::Receiver<()>);

fn record_pressure_result<T, E: std::fmt::Debug>(
    result: Result<T, E>,
    evidence: &Rc<RefCell<TerminalEvidence>>,
) -> Result<T, E> {
    if let Err(error) = &result {
        let verdict = qualification_verdict::evaluate(None, false, true);
        evidence.borrow_mut().record_failure(
            verdict,
            format!(
                "{}\nFAIL · unchanged simultaneous pressure workload\n\
                 First observed error: {error:?}\nBuild: {}\n",
                qualification_verdict::format_verdict(verdict),
                crate::BUILD_ID,
            ),
        );
    }
    result
}

async fn consume(
    mut client: FixtureClient,
    kind: &str,
    count: u32,
    pause: u32,
    connection: &BrowserConnection,
    evidence: &Rc<RefCell<TerminalEvidence>>,
    gate: FirstProgressGate,
) -> Result<StreamObservation, qualification_verdict::TerminalOutcome> {
    let started = Instant::now();
    let mut stream = client
        .server_stream(request(Sample {
            sequence: count,
            payload: format!("pressure:{kind}").into_bytes(),
            ..sample(0)
        })?)
        .await
        .map_err(|error| error.to_string())?
        .into_inner();
    let mut bytes = 0;
    let mut messages = 0;
    let mut memory_peak = memory_bytes()?;
    let mut first_message_ms = None;
    let mut previous = None;
    let mut arrival_gaps_ms = vec![];
    let mut first_gate = Some(gate);
    while let Some(message) = stream.message().await.map_err(|error| error.to_string())? {
        let arrived_ms = started.elapsed().as_secs_f64() * 1000.0;
        if let Some(previous) = previous {
            arrival_gaps_ms.push(arrived_ms - previous);
        } else {
            first_message_ms = Some(arrived_ms);
        }
        previous = Some(arrived_ms);
        require(message.sequence == messages, "pressure sequence mismatch")?;
        let expected_bytes = if kind == "paced" { 8 * 1024 } else { 48 * 1024 };
        require(
            message.payload.len() == expected_bytes
                && message.payload.iter().all(|byte| *byte == 0x5a),
            "pressure payload mismatch",
        )?;
        bytes += message.payload.len();
        messages += 1;
        memory_peak = memory_peak.max(memory_bytes()?);
        let snapshot = connection.snapshot().map_err(|error| error.to_string())?;
        stop_on_resource_breach(connection, &snapshot, evidence)?;
        require(
            snapshot.envelope_within_limit()
                && snapshot.callback_bytes.current <= 1024 * 1024
                && snapshot.callback_items.current <= 256,
            "owned resource bound exceeded",
        )?;
        if let Some((first_progress, resume)) = first_gate.take() {
            first_progress
                .send(())
                .map_err(|_| "pressure first-progress observer dropped")?;
            resume
                .await
                .map_err(|_| "pressure overlap release dropped")?;
        }
        if pause > 0 {
            TimeoutFuture::new(pause).await;
        }
    }
    require(messages == count, "pressure stream silently lost messages")?;
    require(
        bytes == count as usize * if kind == "paced" { 8 * 1024 } else { 48 * 1024 },
        "pressure payload total mismatch",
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
        "pressure terminal trailers missing",
    )?;
    Ok(StreamObservation {
        payload_bytes: bytes,
        memory_peak,
        first_message_ms: first_message_ms.ok_or("pressure stream never produced a message")?,
        arrival_gaps_ms,
    })
}

async fn small_calls(
    mut client: FixtureClient,
    count: usize,
    mut first_gate: Option<FirstProgressGate>,
) -> Result<Vec<f64>, String> {
    let mut latencies = vec![];
    for sequence in 0..count {
        let start = Instant::now();
        let output = client
            .unary(request(sample(sequence as u32))?)
            .await
            .map_err(|error| error.to_string())?
            .into_inner();
        require(
            output == sample(sequence as u32),
            "small RPC mismatch under pressure",
        )?;
        latencies.push(start.elapsed().as_secs_f64() * 1000.0);
        if let Some((first_progress, resume)) = first_gate.take() {
            first_progress
                .send(())
                .map_err(|_| "unary first-progress observer dropped")?;
            resume.await.map_err(|_| "unary overlap release dropped")?;
        }
        TimeoutFuture::new(10).await;
    }
    Ok(latencies)
}

pub(super) async fn run(
    document: &Document,
    evidence: &Rc<RefCell<TerminalEvidence>>,
    observations: &Rc<RefCell<callback_progress::CallbackProgress>>,
    measured: &Rc<RefCell<Option<callback_progress::PressureReport>>>,
) -> Result<(), qualification_verdict::TerminalOutcome> {
    display(
        document,
        "RUNNING · simultaneous slow consumer / paced synthetic media / bulk / small RPC",
    );
    let memory_before = memory_bytes()?;
    let cold_start = Instant::now();
    let (connection, channel) = BrowserConnection::connect(&tunnel_url("/tunnel")?)
        .await
        .map_err(|error| error.to_string())?;
    let cold_ms = cold_start.elapsed().as_secs_f64() * 1000.0;
    let mut client = FixtureClient::new(channel).max_decoding_message_size(RPC_MESSAGE_BYTES);
    let baseline = stats(&mut client).await?;
    let warm = small_calls(client.clone(), 30, None).await?;
    let done = Rc::new(Cell::new(false));
    let pressure_done = done.clone();
    let completed = Rc::new(Cell::new(0u8));
    let (slow_progress, slow_observed) = oneshot::channel();
    let (slow_release, slow_resume) = oneshot::channel();
    let (paced_progress, paced_observed) = oneshot::channel();
    let (paced_release, paced_resume) = oneshot::channel();
    let (bulk_progress, bulk_observed) = oneshot::channel();
    let (bulk_release, bulk_resume) = oneshot::channel();
    let (unary_progress, unary_observed) = oneshot::channel();
    let (unary_release, unary_resume) = oneshot::channel();
    let pressure_started = Instant::now();
    let pressure = async {
        let result = futures::join!(
            async {
                let result = record_pressure_result(
                    consume(
                        client.clone(),
                        "slow",
                        64,
                        20,
                        &connection,
                        evidence,
                        (slow_progress, slow_resume),
                    )
                    .await,
                    evidence,
                );
                completed.set(completed.get() | 0b0001);
                result
            },
            async {
                let result = record_pressure_result(
                    consume(
                        client.clone(),
                        "paced",
                        80,
                        0,
                        &connection,
                        evidence,
                        (paced_progress, paced_resume),
                    )
                    .await,
                    evidence,
                );
                completed.set(completed.get() | 0b0010);
                result
            },
            async {
                let result = record_pressure_result(
                    consume(
                        client.clone(),
                        "bulk",
                        128,
                        0,
                        &connection,
                        evidence,
                        (bulk_progress, bulk_resume),
                    )
                    .await,
                    evidence,
                );
                completed.set(completed.get() | 0b0100);
                result
            },
            async {
                let result = record_pressure_result(
                    small_calls(client.clone(), 60, Some((unary_progress, unary_resume))).await,
                    evidence,
                );
                completed.set(completed.get() | 0b1000);
                result
            }
        );
        pressure_done.set(true);
        result
    };
    let bidi_early = async {
        for (kind, observed) in [
            ("slow", slow_observed),
            ("paced", paced_observed),
            ("bulk", bulk_observed),
            ("unary", unary_observed),
        ] {
            observed
                .await
                .map_err(|_| format!("{kind} made no first progress under mixed load"))?;
        }
        require(
            completed.get() == 0,
            "mixed class completed before bidi began",
        )?;
        let (mut sender, receiver) = mpsc::channel(1);
        sender
            .send(sample(10))
            .await
            .map_err(|error| error.to_string())?;
        for release in [slow_release, paced_release, bulk_release, unary_release] {
            release
                .send(())
                .map_err(|_| "mixed class ended before bidi overlap")?;
        }
        let mut bidi_client = client.clone();
        let mut stream = bidi_client
            .bidi(request(receiver)?)
            .await
            .map_err(|error| error.to_string())?
            .into_inner();
        let first = stream
            .message()
            .await
            .map_err(|error| error.to_string())?
            .ok_or("bidi ended before its first response")?;
        require(
            first == sample(10),
            "bidi first response changed under mixed load",
        )?;
        require(
            completed.get() == 0,
            "mixed class completed before the bidi response",
        )?;
        let snapshot = connection.snapshot().map_err(|error| error.to_string())?;
        stop_on_resource_breach(&connection, &snapshot, evidence)?;
        Ok::<_, qualification_verdict::TerminalOutcome>((
            sender,
            stream,
            pressure_started.elapsed().as_secs_f64() * 1000.0,
        ))
    };
    let mixed = async {
        futures::join!(pressure, async {
            record_pressure_result(bidi_early.await, evidence)
        })
    };
    let (((slow, paced, bulk, latencies), bidi_early), frames) = futures::join!(
        mixed,
        heartbeat(&connection, done, completed.clone(), observations)
    );
    let observation_report = observations.borrow().report();
    if slow.is_err()
        || paced.is_err()
        || bulk.is_err()
        || latencies.is_err()
        || bidi_early.is_err()
        || frames.is_err()
    {
        let verdict = qualification_verdict::evaluate(None, false, true);
        evidence.borrow_mut().record_failure(
            verdict,
            format!(
                concat!(
                    "{}\nFAIL · simultaneous pressure and bidi workload\n",
                    "Slow: {:?}; paced: {:?}; bulk: {:?}; unary: {:?}; bidi: {:?}; ",
                    "animation: {:?}\nBuild: {}\n"
                ),
                qualification_verdict::format_verdict(verdict),
                slow.as_ref().err(),
                paced.as_ref().err(),
                bulk.as_ref().err(),
                latencies.as_ref().err(),
                bidi_early.as_ref().err(),
                frames.as_ref().err(),
                crate::BUILD_ID,
            ),
        );
        connection.close();
        let pressure_snapshot = connection.snapshot().map_err(|error| error.to_string())?;
        TimeoutFuture::new(20).await;
        let closed_snapshot = connection.snapshot().map_err(|error| error.to_string())?;
        let report = format!(
            concat!(
                "{}\nFAIL · simultaneous pressure and bidi workload\n",
                "Slow: {:?}; paced: {:?}; bulk: {:?}; unary: {:?}; bidi: {:?}; ",
                "animation: {:?}\nBuild: {}\n",
                "Incoming controls admitted: {}; outgoing controls observed: {}\n",
                "Incoming rolling frame type/stream/relative-ns observations: {:?}\n",
                "Rejected incoming control: {:?}\nPressure snapshot: {:?}\n",
                "Post-close snapshot: {:?}\n",
                "The five original malicious probes and new 101-control probe did not execute ",
                "after pressure failure. G02 and control-rate repair remain unqualified.\n"
            ),
            qualification_verdict::format_verdict(verdict),
            slow.as_ref().err(),
            paced.as_ref().err(),
            bulk.as_ref().err(),
            latencies.as_ref().err(),
            bidi_early.as_ref().err(),
            frames.as_ref().err(),
            crate::BUILD_ID,
            pressure_snapshot.received_control_frames,
            pressure_snapshot.sent_control_frames,
            pressure_snapshot.incoming_control_window,
            pressure_snapshot.rejected_control,
            pressure_snapshot,
            closed_snapshot,
        );
        evidence.borrow_mut().update_report(report.clone());
        *measured.borrow_mut() = Some(callback_progress::PressureReport {
            text: report.clone(),
            retained_in_failure: true,
        });
        let report = format!("{report}\n{observation_report}");
        display(document, &report);
        save_report("qualification", &report).await?;
        return Err(qualification_verdict::TerminalOutcome::retain_current_report(verdict));
    }
    let slow = slow?;
    let paced = paced?;
    let bulk = bulk?;
    let latencies = latencies?;
    let (mut bidi_sender, mut bidi_stream, bidi_first_response_ms) = bidi_early?;
    frames?;
    let frames = observations.borrow().gaps();
    require(
        completed.get() == 0b1111,
        "mixed classes did not all complete",
    )?;
    bidi_sender
        .send(sample(11))
        .await
        .map_err(|error| error.to_string())?;
    drop(bidi_sender);
    require(
        bidi_stream
            .message()
            .await
            .map_err(|error| error.to_string())?
            .is_some_and(|response| response == sample(11)),
        "bidi second response changed after mixed load",
    )?;
    require(
        bidi_stream
            .message()
            .await
            .map_err(|error| error.to_string())?
            .is_none(),
        "bidi returned extra response after request half-close",
    )?;
    require(
        bidi_stream
            .trailers()
            .await
            .map_err(|error| error.to_string())?
            .is_some_and(|trailers| {
                trailers
                    .get("fixture-terminal")
                    .is_some_and(|value| value == "observed")
            }),
        "bidi terminal trailers missing",
    )?;
    require(
        !frames.is_empty(),
        "no animation frame responsiveness observations",
    )?;
    let snapshot = connection.snapshot().map_err(|error| error.to_string())?;
    stop_on_resource_breach(&connection, &snapshot, evidence)?;
    require(
        snapshot.receive_credit.data_bytes > 8 * 1024 * 1024
            && snapshot.receive_credit.update_bytes > 0
            && snapshot.decode_yields > 0,
        "pressure did not exercise DATA credit and time slicing",
    )?;
    // Drop an active server-owned stream and require the server's real counter to return.
    let mut waiting = client
        .server_stream(request(Sample {
            behavior: df_protocol::transport_fixture::sample::Behavior::Wait as i32,
            ..sample(0)
        })?)
        .await
        .map_err(|error| error.to_string())?
        .into_inner();
    require(
        waiting
            .message()
            .await
            .map_err(|error| error.to_string())?
            .is_some(),
        "cancellation stream never started",
    )?;
    drop(waiting);
    let mut cleaned = false;
    for _ in 0..100 {
        let current = stats(&mut client).await?;
        if current.active_calls == 1 && current.sequence > baseline.sequence {
            cleaned = true;
            break;
        }
        TimeoutFuture::new(5).await;
    }
    require(
        cleaned,
        "server work failed to terminate after cancellation",
    )?;
    connection.close();
    TimeoutFuture::new(20).await;
    let closed = connection.snapshot().map_err(|error| error.to_string())?;
    require(
        closed.closed
            && closed.callback_bytes.current == 0
            && closed.callback_items.current == 0
            && closed.browser_callback_vec_capacity.current == 0,
        "browser callbacks/queues remained after owner cancellation",
    )?;
    let resource_measurements_observed = snapshot.callback_bytes.total > 0
        && snapshot.callback_items.total > 0
        && snapshot.receive_credit.data_bytes > 8 * 1024 * 1024
        && snapshot.receive_credit.update_bytes > 0;
    let mut text = format!(
        "{}\nPASS · desktop pressure streams complete with generated OK trailers\n\
         Slow: {} bytes; paced media: {} bytes; bulk: {} bytes\n\
         PASS · same-connection bidi echoed exact sample 10 before request half-close while \
         all four mixed classes were active; held request input open until all four \
         completed; exact sample 11, EOF and terminal trailer followed half-close\n\
         Bidi first response from pressure start: {bidi_first_response_ms:.3}ms\n\
         Cold connection: {cold_ms:.3}ms\nWarm RPC p95/p99: {:.3}/{:.3}ms\n\
         Pressure RPC p95/p99: {:.3}/{:.3}ms\n\
         Sampled adjacent rAF gaps p95/p99: {:.3}/{:.3}ms; frames={}\n\
         WASM linear memory allocated: before={memory_before}, peak={}, after={} bytes \
         (not live heap or engine memory)\nPressure resource snapshot: {snapshot:?}\n\
         PASS · cancellation/server owner cleanup + browser callback cleanup\n\
         Closed snapshot: {closed:?}\nWarm samples ms: {warm:?}\n\
         Pressure samples ms: {latencies:?}\n\
         Sampled adjacent rAF gap samples ms: {frames:?}\n",
        qualification_verdict::format_verdict(local_verdict(
            &snapshot,
            resource_measurements_observed,
        )),
        slow.payload_bytes,
        paced.payload_bytes,
        bulk.payload_bytes,
        percentile(&warm, 95),
        percentile(&warm, 99),
        percentile(&latencies, 95),
        percentile(&latencies, 99),
        percentile(&frames, 95),
        percentile(&frames, 99),
        frames.len(),
        slow.memory_peak
            .max(paced.memory_peak)
            .max(bulk.memory_peak),
        memory_bytes()?
    );
    text.push_str(&format!(
        "Paced first message: {:.3}ms; arrival interval p95/p99: {:.3}/{:.3}ms; samples ms: {:?}\n",
        paced.first_message_ms,
        percentile(&paced.arrival_gaps_ms, 95),
        percentile(&paced.arrival_gaps_ms, 99),
        paced.arrival_gaps_ms
    ));
    *measured.borrow_mut() = Some(callback_progress::PressureReport {
        text: text.clone(),
        retained_in_failure: false,
    });
    display(document, &format!("{text}\n{observation_report}"));
    for kind in [
        "websocket",
        "frame",
        "header",
        "continuation",
        "flood",
        "control-rate",
    ] {
        let result = probe(kind).await?;
        text.push_str(&format!(
            "PASS · malicious {kind} controlled rejection: {result:?}\n"
        ));
        *measured.borrow_mut() = Some(callback_progress::PressureReport {
            text: text.clone(),
            retained_in_failure: false,
        });
        display(document, &format!("{text}\n{observation_report}"));
    }
    #[cfg(all(debug_assertions, feature = "browser-callback-overflow-fixture"))]
    observe_callback_overflow(document, evidence, measured, &observation_report, &mut text).await?;
    let user_agent = web_sys::window()
        .ok_or("window unavailable")?
        .navigator()
        .user_agent()
        .map_err(|_| "user agent unavailable")?;
    text.push_str(&format!(
        "Engine identity: {user_agent}\nBuild: {}\nG02 INCONCLUSIVE · required physical \
         iOS/Android, network matrix, whole-process CPU/memory and browser pre-callback \
         allocations remain unqualified. Local latency observations have no approved \
         production budget.\n",
        crate::BUILD_ID
    ));
    *measured.borrow_mut() = Some(callback_progress::PressureReport {
        text: text.clone(),
        retained_in_failure: false,
    });
    display(document, &format!("{text}\n{observation_report}"));
    save_report("qualification", &format!("{text}\n{observation_report}")).await?;
    Ok(())
}
