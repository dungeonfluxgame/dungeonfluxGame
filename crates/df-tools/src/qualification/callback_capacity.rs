use std::{cell::RefCell, rc::Rc};

use gloo_timers::future::TimeoutFuture;
use web_sys::Document;

use df_protocol::transport_fixture::Sample;
use df_rpc_bridge::{BrowserConnection, RPC_MESSAGE_BYTES};

use crate::browser::{FixtureClient, request, require, sample, tunnel_url};
use crate::qualification_verdict::{self, TerminalEvidence};

use super::probes::probe;
use super::support::{
    display_callback_capacity, local_verdict, memory_bytes, save_report, stop_on_resource_breach,
};

pub(super) async fn run_callback_capacity(
    document: &Document,
    evidence: &Rc<RefCell<TerminalEvidence>>,
) -> Result<(), qualification_verdict::TerminalOutcome> {
    display_callback_capacity(
        document,
        "RUNNING · eight slow replies and one same-connection unary",
    );
    let memory_before = memory_bytes()?;
    let (connection, channel) = BrowserConnection::connect(&tunnel_url("/tunnel")?)
        .await
        .map_err(|error| error.to_string())?;
    let initial = connection.snapshot().map_err(|error| error.to_string())?;
    stop_on_resource_breach(&connection, &initial, evidence)?;
    let mut slow_client =
        FixtureClient::new(channel.clone()).max_decoding_message_size(RPC_MESSAGE_BYTES);
    let mut unary_client = FixtureClient::new(channel).max_decoding_message_size(RPC_MESSAGE_BYTES);
    let slow = async {
        let mut stream = slow_client
            .server_stream(request(Sample {
                sequence: 8,
                payload: b"pressure:slow".to_vec(),
                ..sample(0)
            })?)
            .await
            .map_err(|error| error.to_string())?
            .into_inner();
        let mut payload_bytes = 0;
        for sequence in 0..8 {
            let message = stream
                .message()
                .await
                .map_err(|error| error.to_string())?
                .ok_or("slow stream ended before eight replies")?;
            require(
                message.sequence == sequence
                    && message.payload.len() == 49_152
                    && message.payload.iter().all(|byte| *byte == 0x5a),
                "slow stream response changed",
            )?;
            payload_bytes += message.payload.len();
            let progress = connection.snapshot().map_err(|error| error.to_string())?;
            stop_on_resource_breach(&connection, &progress, evidence)?;
            display_callback_capacity(
                document,
                &format!(
                    concat!(
                        "RUNNING · slow replies {}/8; payload {} bytes; ",
                        "retained callback Vec capacity {} bytes; peak {} bytes"
                    ),
                    sequence + 1,
                    payload_bytes,
                    progress.browser_callback_vec_capacity.current,
                    progress.browser_callback_vec_capacity.peak,
                ),
            );
            TimeoutFuture::new(20).await;
        }
        require(
            stream
                .message()
                .await
                .map_err(|error| error.to_string())?
                .is_none(),
            "slow stream returned an extra reply",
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
            "slow stream terminal trailers missing",
        )?;
        Ok::<usize, qualification_verdict::TerminalOutcome>(payload_bytes)
    };
    let unary = async {
        TimeoutFuture::new(25).await;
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
        Ok::<(), qualification_verdict::TerminalOutcome>(())
    };
    let (slow_result, unary_result) = futures::join!(slow, unary);
    let payload_bytes = slow_result?;
    unary_result?;
    let peak = connection.snapshot().map_err(|error| error.to_string())?;
    stop_on_resource_breach(&connection, &peak, evidence)?;
    connection.close();
    TimeoutFuture::new(20).await;
    let closed = connection.snapshot().map_err(|error| error.to_string())?;
    require(
        closed.closed
            && closed.callback_bytes.current == 0
            && closed.callback_items.current == 0
            && closed.browser_callback_vec_capacity.current == 0,
        "slow observation retained callback owners after close",
    )?;
    let (oversized, oversized_closed, status, elapsed_ms) = probe("websocket").await?;
    require(
        oversized.websocket_receive.peak == 262_145
            && oversized.browser_callback_vec_capacity.total == 0
            && oversized_closed.browser_callback_vec_capacity.current == 0,
        "oversized ArrayBuffer copied into a Rust callback Vec",
    )?;
    let user_agent = web_sys::window()
        .ok_or("window unavailable")?
        .navigator()
        .user_agent()
        .map_err(|_| "user agent unavailable")?;
    let capacity_measurements_observed = peak.callback_bytes.total > 0
        && peak.callback_items.total > 0
        && peak.browser_callback_vec_capacity.total > 0;
    let report = format!(
        "{}\nPASS · eight exact 49,152-byte slow responses ({payload_bytes} bytes), generated \
         terminal trailers and one same-connection unary response\n\
         Initial snapshot: {initial:?}\nPeak/finished snapshot: {peak:?}\n\
         Closed snapshot: {closed:?}\nPASS · oversized 262,145-byte engine ArrayBuffer \
         rejected before Uint8Array::to_vec; copied callback Vec capacity total={} bytes, \
         callback queue total={} bytes; RPC status {status:?} in {elapsed_ms:.3}ms\n\
         Oversized snapshot: {oversized:?}\nOversized closed snapshot: {oversized_closed:?}\n\
         WASM linear memory buffer length before={} after={} bytes (whole instance, not \
         live heap)\nBrowser: {user_agent}\nBuild: {}\nScope: callback Vec capacity is \
         original Rust Vec::capacity at the copy boundary, retained through Bytes aliases. It \
         excludes engine/pre-callback storage, allocator and Bytes metadata, h2 buffers and \
         other allocations. Native capacity is unobserved/not applicable. D03/full G02, total \
         8MiB per-connection allocation, reserved control queue/fairness, physical phones and \
         audio remain pending.\n",
        qualification_verdict::format_verdict(local_verdict(&peak, capacity_measurements_observed)),
        oversized.browser_callback_vec_capacity.total,
        oversized.callback_bytes.total,
        memory_before,
        memory_bytes()?,
        crate::BUILD_ID,
    );
    display_callback_capacity(document, &report);
    save_report("callback-capacity", &report).await?;
    Ok(())
}
