//! Host polling loop, gRPC-over-WebSocket `WatchSeat` stream, host-seat claim, and host restart
//! recovery for a real phone seat.

use serde::Serialize;
use wasm_bindgen_futures::spawn_local;

use super::events::join;
use super::render::draw;
use super::rpc::{apply, change_machine, get, post, refusal_words, settle};
use super::state::{WS_LAST_PAGES_SYNC, WS_SEAT_HEALTHY, code_now, seat_key, seat_view, with_seat};
use crate::app::frames::{register_probe, seat_link_back, wait_or_wake, wake_waiters};
use crate::backoff::retry_delay_ms;
use crate::net::CallError;
use crate::page_log;
use crate::path::{
    PLAY_HELLO, PLAY_HEROES, PLAY_JOIN_STATUS, PLAY_ROOM, PLAY_SEAT_HOST, PLAY_SEAT_VIEW,
};
use crate::seat::wire::{
    HelloReply, HeroesReply, HostClaimReply, HostClaimRequest, JoinRequest, JoinStatus, RoomReply,
    SeatPollDecision, SeatView, seat_background_poll_decision, seat_poll_wait_ms,
};
use crate::seat::{SeatEvent, SeatMachine, SeatPoll, SeatState};
use crate::timeline::ErrorSource;

fn warn_seat_conn(message: &str) {
    web_sys::console::warn_1(&wasm_bindgen::JsValue::from_str(message));
}

fn note_seat_conn_error(message: &str) {
    warn_seat_conn(message);
    page_log::note_error(ErrorSource::Net, message);
}

fn url_path_only(url: &str) -> &str {
    let no_query = url.split_once(['?', '#']).map_or(url, |(head, _)| head);
    if let Some(after_scheme) = no_query.split_once("://").map(|(_, rest)| rest)
        && let Some(slash) = after_scheme.find('/')
    {
        return &after_scheme[slash..];
    }
    no_query
}

/// The body of `PLAY_HELLO`: nothing but the key in its header.
#[derive(Serialize)]
struct HelloBody {}

/// The host restarted: what the phone follows is of the old run, so it asks the room, says hello
/// and reads its seat's view again, and only then draws: a phone whose key holds a seat (the host
/// seats it again by itself) goes straight back to its seated view, without the join screens in
/// between. A step that fails leaves the machine where it got to, and the poll loop goes on from
/// there.
pub(in crate::app) fn host_restarted() {
    if seat_key().is_none() {
        // Not a phone: there is no seat to follow.
        return;
    }
    spawn_local(async {
        let mut machine = SeatMachine::default();
        if let Ok(room) = get::<RoomReply>(PLAY_ROOM).await {
            machine.apply(SeatEvent::RoomLoaded(room));
        }
        if machine.poll() == Some(SeatPoll::Room)
            && let Ok(hello) = post::<_, HelloReply>(PLAY_HELLO, &HelloBody {}).await
        {
            machine.apply(SeatEvent::HelloAnswered(hello));
        }
        if machine.poll() == Some(SeatPoll::SeatView)
            && let Ok(view) = get::<SeatView>(PLAY_SEAT_VIEW).await
        {
            machine.apply(SeatEvent::ViewLoaded(Box::new(view)));
        }
        change_machine(|kept| *kept = machine);
    });
}

/// Asks the host what the machine's state needs. `false` when the ask failed.
pub(super) async fn poll_once() -> bool {
    match with_seat(|page| page.machine.poll()).flatten() {
        Some(SeatPoll::Room) => {
            let room = get::<RoomReply>(PLAY_ROOM).await;
            if let Err(error) = &room {
                warn_seat_conn(&format!(
                    "[df-seat] poll_once_failed route={PLAY_ROOM} err={error}"
                ));
            }
            if !settle(room, SeatEvent::RoomLoaded) {
                return false;
            }
            let still_in_room = with_seat(|page| page.machine.poll() == Some(SeatPoll::Room));
            if still_in_room != Some(true) {
                return true;
            }
            let hello = post::<_, HelloReply>(PLAY_HELLO, &HelloBody {}).await;
            if let Err(error) = &hello {
                warn_seat_conn(&format!(
                    "[df-seat] poll_once_failed route={PLAY_HELLO} err={error}"
                ));
            }
            let settled = settle(hello, SeatEvent::HelloAnswered);
            // When launched from `/app/dashboard` with a signed `#account_token=DFACCT1:...`,
            // automatically join this session without asking the user to paste tokens or codes.
            let auto_token = with_seat(|page| {
                matches!(page.machine.state(), SeatState::WhoAreYou)
                    .then(|| page.account_token.clone())
                    .flatten()
            })
            .flatten();
            if let Some(token) = auto_token {
                join(&JoinRequest::Account {
                    code: code_now(),
                    token: Some(token),
                })
                .await;
            }
            settled
        }
        Some(SeatPoll::JoinStatus) => {
            let status = get::<JoinStatus>(PLAY_JOIN_STATUS).await;
            if let Err(error) = &status {
                warn_seat_conn(&format!(
                    "[df-seat] poll_once_failed route={PLAY_JOIN_STATUS} err={error}"
                ));
            }
            settle(status, SeatEvent::JoinAnswered)
        }
        Some(SeatPoll::Heroes) => {
            let heroes = get::<HeroesReply>(PLAY_HEROES).await;
            if let Err(error) = &heroes {
                warn_seat_conn(&format!(
                    "[df-seat] poll_once_failed route={PLAY_HEROES} err={error}"
                ));
            }
            settle(heroes, |reply| SeatEvent::HeroesLoaded(reply.heroes))
        }
        Some(SeatPoll::SeatView) => {
            let reply = get::<SeatView>(PLAY_SEAT_VIEW).await;
            match &reply {
                Ok(_) => {
                    with_seat(|page| page.seat_load_error = None);
                }
                Err(error) => {
                    warn_seat_conn(&format!(
                        "[df-seat] poll_once_failed route={PLAY_SEAT_VIEW} err={error}"
                    ));
                    let reason = match error {
                        CallError::Refused(rejection) => {
                            let msg = rejection.message.trim();
                            if msg.is_empty() {
                                refusal_words(rejection.kind)
                            } else {
                                msg.to_owned()
                            }
                        }
                        CallError::Net(_) => {
                            "The table is unreachable right now (reconnecting...).".to_owned()
                        }
                        CallError::Unreadable { .. } | CallError::Unwritable { .. } => {
                            "Received an invalid seat response from the table.".to_owned()
                        }
                    };
                    let needs_draw = with_seat(|page| {
                        let waiting =
                            matches!(page.machine.state(), SeatState::Seated { view: None, .. });
                        if waiting {
                            page.seat_load_error = Some(reason);
                        }
                        waiting
                    });
                    if needs_draw == Some(true) {
                        draw();
                    }
                }
            }
            let viewed = settle(reply, |v| SeatEvent::ViewLoaded(Box::new(v)));
            sync_seat_side_pages().await;
            viewed
        }
        None => true,
    }
}

fn is_document_hidden() -> bool {
    web_sys::window()
        .and_then(|window| window.document())
        .is_some_and(|document| document.hidden())
}

fn waiting_for_initial_build() -> bool {
    crate::app::pages::build_loading()
        && with_seat(|page| match page.machine.state() {
            SeatState::Seated {
                seat,
                view: Some(view),
            } => crate::app::pages::may_build(seat, view),
            _ => false,
        }) == Some(true)
}

async fn sync_seat_side_pages() {
    if seat_view().is_some_and(|view| view.story.is_some()) {
        crate::app::pages::poll().await;
    }
    let building = with_seat(|page| match page.machine.state() {
        SeatState::Seated {
            seat,
            view: Some(view),
        } => crate::app::pages::may_build(seat, view),
        _ => false,
    });
    if building == Some(true) {
        crate::app::pages::poll_build().await;
    }
}

/// Streams `SeatView` updates over gRPC-over-WebSocket (`PlaygroundService.WatchSeat`) while the
/// phone is seated, pushing real-time updates without waiting for the HTTP poll timer. While the
/// stream is live and healthy (`WS_SEAT_HEALTHY`), `run()` suppresses redundant 2s background REST
/// polling and automatically falls back whenever this stream disconnects.
async fn watch_seat_grpc() {
    let mut ws_failures = 0_u32;
    loop {
        let ready = with_seat(|page| {
            (page.machine.poll() == Some(SeatPoll::SeatView)).then(|| page.key.clone())
        })
        .flatten();
        let Some(key) = ready else {
            if WS_SEAT_HEALTHY.replace(false) {
                warn_seat_conn("[df-seat] ws_seat_healthy=false (left seated state)");
                WS_LAST_PAGES_SYNC.set(None);
                wake_waiters();
            }
            ws_failures = 0;
            gloo_timers::future::TimeoutFuture::new(500).await;
            continue;
        };
        let url = web_sys::window().and_then(|w| {
            let loc = w.location();
            let proto = loc.protocol().ok()?;
            let host = loc.host().ok()?;
            let scheme = if proto == "https:" { "wss" } else { "ws" };
            let path = crate::path::scoped_path("/playground/grpc");
            Some(format!("{scheme}://{host}{path}"))
        });
        let mut received_message = false;
        if let Some(url) = url {
            let path = url_path_only(&url);
            match df_rpc_bridge::BrowserConnection::connect(&url).await {
                Ok((conn, channel)) => {
                    let _probe_guard = register_probe(conn.probe_handle());
                    let mut client =
                        df_protocol::playground::playground_service_client::PlaygroundServiceClient::new(
                            channel,
                        )
                        .max_decoding_message_size(4 * 1024 * 1024)
                        .max_encoding_message_size(4 * 1024 * 1024);
                    let started_ms = page_log::now_ms();
                    match client
                        .watch_seat(df_protocol::playground::WatchSeatRequest { seat_key: key })
                        .await
                    {
                        Ok(response) => {
                            if !WS_SEAT_HEALTHY.replace(true) {
                                warn_seat_conn("[df-seat] ws_seat_healthy=true");
                            }
                            let mut stream = response.into_inner();
                            let mut received = 0_u64;
                            loop {
                                match stream.message().await {
                                    Ok(Some(event)) => {
                                        received = received.saturating_add(1);
                                        received_message = true;
                                        ws_failures = 0;
                                        #[derive(serde::Deserialize)]
                                        struct StreamMediaLinks {
                                            #[serde(default)]
                                            media_links: Option<String>,
                                        }
                                        if let Ok(extra) = serde_json::from_slice::<StreamMediaLinks>(
                                            &event.seat_view_json,
                                        ) && let Some(links) = extra.media_links.as_deref()
                                        {
                                            crate::path::remember_media_links(links);
                                        }
                                        if let Ok(view) = serde_json::from_slice::<SeatView>(
                                            &event.seat_view_json,
                                        ) {
                                            seat_link_back();
                                            let fingerprint = (
                                                view.revision,
                                                view.story
                                                    .as_ref()
                                                    .map_or(0, |story| story.lines.len()),
                                                view.active_battle.is_some(),
                                            );
                                            apply(SeatEvent::ViewLoaded(Box::new(view)));
                                            if WS_LAST_PAGES_SYNC.get() != Some(fingerprint)
                                                || waiting_for_initial_build()
                                            {
                                                WS_LAST_PAGES_SYNC.set(Some(fingerprint));
                                                sync_seat_side_pages().await;
                                            }
                                        }
                                    }
                                    Ok(None) => {
                                        let elapsed_ms =
                                            page_log::now_ms().saturating_sub(started_ms);
                                        warn_seat_conn(&format!(
                                            "[df-seat] watch_seat_stream_eof received={received} elapsed_ms={elapsed_ms}"
                                        ));
                                        break;
                                    }
                                    Err(status) => {
                                        let elapsed_ms =
                                            page_log::now_ms().saturating_sub(started_ms);
                                        note_seat_conn_error(&format!(
                                            "[df-seat] watch_seat_stream_error code={:?} msg={:?} received={received} elapsed_ms={elapsed_ms}",
                                            status.code(),
                                            status.message()
                                        ));
                                        break;
                                    }
                                }
                            }
                        }
                        Err(status) => {
                            note_seat_conn_error(&format!(
                                "[df-seat] watch_seat_start_failed code={:?} msg={:?}",
                                status.code(),
                                status.message()
                            ));
                        }
                    }
                    drop(_probe_guard);
                    drop(conn);
                }
                Err(error) => {
                    note_seat_conn_error(&format!(
                        "[df-seat] grpc_connect_failed path={path} failures={} err={error}",
                        ws_failures.saturating_add(1)
                    ));
                }
            }
        }
        let was_healthy = WS_SEAT_HEALTHY.replace(false);
        WS_LAST_PAGES_SYNC.set(None);
        if was_healthy {
            warn_seat_conn("[df-seat] ws_seat_healthy=false (falling back to HTTP polling)");
            // Stream disconnected: wake `run()` immediately so REST fallback resumes without delay,
            // without forcing a probe on the independent `follow_frames` tunnel.
            wake_waiters();
        }
        ws_failures = if received_message {
            1
        } else {
            ws_failures.saturating_add(1)
        };
        wait_or_wake(retry_delay_ms(ws_failures)).await;
    }
}

/// Polls the host when needed, suppressing redundant 2s REST polls while `watch_seat_grpc()` is
/// live and healthy, slowing fallback polls while `document.hidden == true`, and resyncing
/// immediately when woken (`visibilitychange` -> visible, `online`, or stream disconnect).
pub(super) async fn run() {
    #[cfg(feature = "studio")]
    if with_seat(|page| page.code.is_none()).unwrap_or(false)
        && let Some(code) = crate::app::assets::prefill_dev_room_code().await
    {
        with_seat(|page| {
            if page.code.is_none() {
                page.code = Some(code);
            }
        });
        draw();
    }
    spawn_local(watch_seat_grpc());
    let mut failures = 0_u32;
    let mut woken = false;
    loop {
        claim_host().await;
        let poll_kind = with_seat(|page| page.machine.poll()).flatten();
        let has_poll = poll_kind.is_some();
        let polling_seat_view = poll_kind == Some(SeatPoll::SeatView);
        let grpc_healthy = WS_SEAT_HEALTHY.get();
        let hidden = is_document_hidden();
        let decision =
            seat_background_poll_decision(has_poll, polling_seat_view, grpc_healthy, hidden, woken);
        if decision == SeatPollDecision::Poll {
            failures = if poll_once().await {
                0
            } else {
                failures.saturating_add(1)
            };
        } else if waiting_for_initial_build() {
            crate::app::pages::poll_build().await;
        }
        let poll_kind_after = with_seat(|page| page.machine.poll()).flatten();
        let build_waiting = waiting_for_initial_build();
        let wait_ms = seat_poll_wait_ms(
            poll_kind_after == Some(SeatPoll::SeatView),
            WS_SEAT_HEALTHY.get() && !build_waiting,
            is_document_hidden() && !build_waiting,
            retry_delay_ms(failures),
        );
        woken = wait_or_wake(wait_ms).await;
        if woken {
            failures = 0;
        }
    }
}

/// Once the phone holds a seat and its link carried a host key, claims the host seat with it
/// (`path::PLAY_SEAT_HOST`). The host's refusal shows as any seat refusal does; a claim that did
/// not reach the host is asked again with the next poll.
async fn claim_host() {
    let key = with_seat(|page| {
        let seated = matches!(
            page.machine.state(),
            SeatState::ChooseHero { .. } | SeatState::Creation { .. } | SeatState::Seated { .. }
        );
        if seated && !page.host_asked {
            page.host_key.clone()
        } else {
            None
        }
    })
    .flatten();
    let Some(key) = key else {
        return;
    };
    match post::<_, HostClaimReply>(PLAY_SEAT_HOST, &HostClaimRequest { key }).await {
        Ok(HostClaimReply {}) => {
            with_seat(|page| {
                page.host_asked = true;
                page.host_key = None;
            });
        }
        Err(CallError::Refused(rejection)) => {
            with_seat(|page| {
                page.host_asked = true;
                page.host_key = None;
            });
            apply(SeatEvent::Refused {
                kind: rejection.kind,
                message: refusal_words(rejection.kind),
            });
        }
        Err(CallError::Net(_) | CallError::Unreadable { .. } | CallError::Unwritable { .. }) => {}
    }
}
