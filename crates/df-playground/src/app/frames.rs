//! Following the host: the frames it pushes (the page's only view stream: the canvas, the controls
//! and the revision of its files), the page's heartbeat and the loop that runs them.
//!
//! Two paths bring controls to the page (a frame and the answer to a change the page sent), and
//! they can arrive out of order, so both go through `apply_controls`, which asks
//! the page's `ReplyGate`: an answer from an older run of the host, or an older revision of this
//! one, is left. The canvas is ordered the same way (`canvas_accepts`). The decisions are in
//! `continuity` and `decisions`, where native tests cover them.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use gloo_timers::future::TimeoutFuture;
use wasm_bindgen_futures::spawn_local;

use df_rpc_bridge::BrowserProbe;

use super::assets::{load_selected_fixture, refresh_assets};
use super::page::{render, update_stage};
#[cfg(feature = "studio")]
use super::report::{schedule_forced_report, send_report};
use super::sound::{sync_audio, take_host_prefs};
use super::state::{PageError, log_error, set_problem, with_app, with_app_mut};
use super::voice;
use crate::audio;
use crate::backoff::retry_delay_ms;
use crate::continuity::{Admit, canvas_accepts};
#[cfg(feature = "studio")]
use crate::controls::ControlsChange;
use crate::controls::ControlsReply;
use crate::decisions::{controls_effect, fixture_load_needed};
use crate::dom::{js_message, with_continuity};
use crate::draw_plan::{frame_action, wants_live};
use crate::frame::{Frame, FrameCanvas, FrameReply, frame_address, parse_frame_reply};
use crate::limits::{FRAME_REQUEST_TIMEOUT_MS, HEARTBEAT_POLLS, LONGEST_BROWSER_TIMER_MS, POLL_MS};
use crate::net::{Call, NetError, text};
#[cfg(feature = "studio")]
use crate::net::{CallError, call};
use crate::page_log;
#[cfg(feature = "studio")]
use crate::path;
use crate::sound_plan::AudioPrefs;
use crate::timeline::ErrorSource;
#[cfg(feature = "studio")]
use crate::voice_wire::SpeechErrorKind;

/// What a look at the host's controls found.
#[derive(Debug, Clone, Copy, Default)]
pub struct ControlsUpdate {
    pub changed: bool,
    pub fixture_changed: bool,
    /// The answer is from another run of the host than the one the page was following.
    pub boot_changed: bool,
    /// The answer is from an older run than the one followed, and was left.
    pub stale_run: bool,
    /// The sound preferences the host now holds, when they are not the ones the page had from it.
    pub audio: Option<AudioPrefs>,
}

/// Takes the host's controls as the page's own when the gate lets them through: from a newer run
/// of the host or a newer revision of this one. An older answer, such as a slow one that was
/// overtaken, changes nothing.
pub fn apply_controls(reply: ControlsReply) -> ControlsUpdate {
    let following = with_app(|app| app.gate.is_started());
    let update = with_app_mut(|app| {
        let first = !app.gate.is_started();
        let new_run = match app.gate.admit(&reply.boot_id, reply.revision) {
            Admit::Refuse { older_run } => {
                return ControlsUpdate {
                    stale_run: older_run,
                    ..ControlsUpdate::default()
                };
            }
            Admit::Take { new_run } => new_run,
        };
        // A new run of the host numbers everything again, so what the page remembers by number
        // (moves, cues, the canvas) is dropped.
        let boot_changed = with_continuity(|continuity| continuity.note_boot(&reply.boot_id));
        let boot_changed = boot_changed || new_run;
        if boot_changed {
            audio::forget_cues();
            app.live = None;
            // Nothing drawn can be trusted to match the new run, so everything is drawn again.
            app.drawn = None;
        }
        let effect = controls_effect(
            app.controls.fixture.as_deref(),
            reply.controls.fixture.as_deref(),
            first,
            boot_changed,
        );
        #[cfg(feature = "studio")]
        super::toolbar::note_plate_reply(reply.controls.plate.now_ms);
        let audio_before = app.controls.audio;
        let audio_after = reply.controls.audio;
        app.controls = reply.controls;
        app.controls.device = app.role.shown_device(app.controls.device);
        app.scene = reply.scene;
        app.reshow();
        ControlsUpdate {
            audio: (audio_before != audio_after).then_some(audio_after),
            changed: true,
            fixture_changed: effect.fixture_changed,
            boot_changed,
            stale_run: false,
        }
    });
    #[cfg(feature = "studio")]
    if update.changed {
        super::toolbar::refresh_plate();
        sync_studio_url();
    }
    if update.boot_changed && following {
        // The host restarted: mark old media links stale (do not wipe them before fresh signed
        // links arrive, so existing DOM elements never fire unsigned 404 requests) and reconnect.
        crate::path::mark_media_links_stale();
        // The restarted host may offer different routes; it is asked again.
        with_app_mut(|app| {
            app.dev_host = None;
            app.dev_speech = None;
            app.room_code = None;
        });
        super::seat::host_restarted();
    }
    if let Some(prefs) = update.audio {
        take_host_prefs(prefs);
    }
    update
}

#[cfg(feature = "studio")]
/// Mirrors the active Playground Studio controls into the browser URL's query parameters via
/// `history.replaceState` without affecting `/tv` or `/play` routes.
fn sync_studio_url() {
    let controls = with_app(|app| {
        (app.role == crate::role::PageRole::Playground).then(|| app.controls.clone())
    });
    let Some(controls) = controls else {
        return;
    };
    let Some(window) = web_sys::window() else {
        return;
    };
    let location = window.location();
    let Ok(pathname) = location.pathname() else {
        return;
    };
    let search = location.search().unwrap_or_default();
    let hash = location.hash().unwrap_or_default();
    let current = format!("{pathname}{search}{hash}");
    let next = crate::controls::sync_controls_query(&pathname, &search, &hash, &controls);
    if next != current
        && let Ok(history) = window.history()
    {
        let _ = history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&next));
    }
}

/// Takes a canvas as the page's own when it is newer than the one it has, from the run of the
/// host it is following.
fn apply_canvas(boot_id: &str, canvas: FrameCanvas) -> bool {
    with_app_mut(|app| {
        let known = app
            .live
            .as_ref()
            .map(|live| (app.live_boot.as_str(), live.revision));
        if !canvas_accepts(known, boot_id, canvas.revision) {
            return false;
        }
        app.live = Some(canvas);
        app.live_boot = boot_id.to_owned();
        true
    })
}

#[cfg(feature = "studio")]
/// Sends one change to the host and draws what it answers: the controls after it, or the host's
/// sentence when it refused. An answer that is neither is noted.
pub async fn send_change(change: ControlsChange) {
    let address = path::CONTROLS_CHANGE;
    let answer = call::<Box<ControlsReply>, SpeechErrorKind>(Call::post(address, &change)).await;
    match answer {
        Ok(reply) => {
            // A new run of the host met here sends its canvas in the next frame, at once.
            let update = apply_controls(*reply);
            if update.fixture_changed {
                load_selected_fixture().await;
            } else if update.changed {
                sync_audio();
            }
        }
        Err(CallError::Refused(rejection)) => set_problem(PageError::Rejected {
            address,
            message: rejection.message,
        }),
        Err(CallError::Net(error)) => set_problem(error),
        Err(error @ (CallError::Unreadable { .. } | CallError::Unwritable { .. })) => {
            log_error(ErrorSource::Net, &error.to_string());
        }
    }
    render();
}

/// Takes the revision of the host's files a frame carries: a rebuilt package reloads the page, and
/// changed files read the theme and the fixture list again (the host hears of it at once). The
/// first revision is the one the page started with. Whether the files changed.
async fn follow_files(revision: String) -> bool {
    let known = with_app_mut(|app| std::mem::replace(&mut app.asset_revision, revision.clone()));
    if known.is_empty() || known == revision {
        return false;
    }
    if package_part(&known) != package_part(&revision) {
        if let Some(Err(error)) = web_sys::window().map(|window| window.location().reload()) {
            log_error(
                ErrorSource::Asset,
                &format!("could not reload the page: {}", js_message(&error)),
            );
        }
        return false;
    }
    refresh_assets().await;
    #[cfg(feature = "studio")]
    schedule_forced_report();
    true
}

/// Takes one frame from the host as the page's own and draws what it changed.
async fn apply_frame(frame: Frame) {
    let was_down = with_app(|app| app.connection_problem.is_some());
    let boot_id = frame.controls.boot_id.clone();
    let update = apply_controls(frame.controls);
    if update.stale_run {
        // A frame of an older run of the host: nothing in it is newer than what the page has.
        return;
    }
    // Apply the frame's signed links after `apply_controls` so a boot-change handoff marks prior
    // links stale first and then immediately replaces them with this frame's fresh links.
    if let Some(links) = &frame.media_links {
        crate::path::remember_media_links(links);
    }
    let canvas_changed = apply_canvas(&boot_id, frame.canvas);
    let files_changed = follow_files(frame.asset_revision).await;
    with_app_mut(|app| app.frame = Some(frame.frame));
    if was_down {
        with_app_mut(|app| app.connection_problem = None);
        warn_conn("[df-frames] link_down=false (reconnected via frame)");
        super::seat::on_link_changed();
        // The link is back: the host hears it at once, and a tap waiting on it goes now.
        wake_waiters();
        spawn_local(voice::refresh_host_state());
    }
    let mut reloaded = false;
    if files_changed
        || with_app(|app| {
            fixture_load_needed(
                update.fixture_changed,
                app.fixture.is_some(),
                app.controls.fixture.is_some(),
            )
        })
    {
        load_selected_fixture().await;
        reloaded = true;
    }
    if update.changed && !reloaded {
        sync_audio();
    }
    let live_on_tv =
        with_app(|app| wants_live(app.shown.as_deref()) && app.controls.device.shows_tv());
    let action = frame_action(
        was_down,
        update.changed || files_changed,
        reloaded,
        canvas_changed,
        live_on_tv,
    );
    if action.redraw {
        render();
    }
    if action.stage {
        update_stage();
    }
}

const GRPC_PATH: &str = "/playground/grpc";
const PLAYGROUND_RPC_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
/// Consecutive frame poll failures before the TV shows its floating reconnect pill.
const TV_DISCONNECT_FAILURE_THRESHOLD: u32 = 2;

fn warn_conn(message: &str) {
    web_sys::console::warn_1(&wasm_bindgen::JsValue::from_str(message));
}

fn note_conn_error(message: &str) {
    warn_conn(message);
    page_log::note_error(ErrorSource::Net, message);
}

/// Extracts only the path portion of a WebSocket URL (stripping origin, query, and fragment) so
/// connection logs never carry secrets.
fn url_path_only(url: &str) -> &str {
    let no_query = url.split_once(['?', '#']).map_or(url, |(head, _)| head);
    if let Some(after_scheme) = no_query.split_once("://").map(|(_, rest)| rest)
        && let Some(slash) = after_scheme.find('/')
    {
        return &after_scheme[slash..];
    }
    no_query
}

fn grpc_url() -> Option<String> {
    let window = web_sys::window()?;
    let location = window.location();
    let protocol = location.protocol().ok()?;
    let host = location.host().ok()?;
    let scheme = if protocol == "https:" { "wss" } else { "ws" };
    let path = crate::path::scoped_path(GRPC_PATH);
    Some(format!("{scheme}://{host}{path}"))
}

/// Exchanges the TV display token header (`x-df-display`) for a session-path-scoped `HttpOnly`
/// display cookie (`POST /tv/auth` -> `/s/<session_id>/tv/auth`) so the WebSocket upgrade on
/// `/s/<session_id>/playground/grpc` carries display authorization automatically.
async fn ensure_tv_display_cookie() {
    if with_app(|app| app.role) != crate::role::PageRole::Tv {
        return;
    }
    if crate::net::display_token().is_none() {
        return;
    }
    #[derive(serde::Serialize)]
    struct Empty {}
    if let Err(error) = text(Call::post(crate::path::TV_AUTH, &Empty {})).await {
        note_conn_error(&format!("[df-frames] tv_auth_failed err={error}"));
    }
}

/// Unregisters an active gRPC tunnel liveness probe when its connection scope ends.
pub(super) struct ActiveProbeGuard {
    id: u64,
}

impl Drop for ActiveProbeGuard {
    fn drop(&mut self) {
        ACTIVE_PROBES.with(|slot| slot.borrow_mut().retain(|(id, _)| *id != self.id));
    }
}

/// Registers a live gRPC tunnel liveness probe so `wake()` (on `visibilitychange` -> visible or
/// browser `online`) probes every active tunnel immediately for silent carrier drops.
pub(super) fn register_probe(probe: BrowserProbe) -> ActiveProbeGuard {
    let id = NEXT_PROBE_ID.with(|next| {
        let id = next.get();
        next.set(id.wrapping_add(1));
        id
    });
    ACTIVE_PROBES.with(|slot| slot.borrow_mut().push((id, probe)));
    ActiveProbeGuard { id }
}

/// Streams tabletop frames over gRPC-over-WebSocket (`PlaygroundService.WatchFrame`), falling
/// back to one-shot HTTP long-poll and reconnecting with full-jitter backoff if the tunnel drops.
async fn follow_frames() {
    ensure_tv_display_cookie().await;
    loop {
        let audience = with_app(|app| match app.role {
            crate::role::PageRole::Phone => "player".to_owned(),
            _ => "shared".to_owned(),
        });
        if let Some(url) = grpc_url() {
            let path = url_path_only(&url);
            match df_rpc_bridge::BrowserConnection::connect(&url).await {
                Ok((connection, channel)) => {
                    let _probe_guard = register_probe(connection.probe_handle());
                    let mut client =
                        df_protocol::playground::playground_service_client::PlaygroundServiceClient::new(
                            channel,
                        )
                        .max_decoding_message_size(PLAYGROUND_RPC_MESSAGE_BYTES)
                        .max_encoding_message_size(PLAYGROUND_RPC_MESSAGE_BYTES);
                    let started_ms = page_log::now_ms();
                    match client
                        .watch_frame(df_protocol::playground::WatchFrameRequest {
                            audience: audience.clone(),
                        })
                        .await
                    {
                        Ok(response) => {
                            let mut stream = response.into_inner();
                            let mut received = 0_u64;
                            loop {
                                match stream.message().await {
                                    Ok(Some(event)) => {
                                        received = received.saturating_add(1);
                                        if let Ok(text) = std::str::from_utf8(&event.frame_json)
                                            && let Ok(FrameReply::Frame(frame)) =
                                                parse_frame_reply(text)
                                        {
                                            let cleared_tv_pill = with_app_mut(|app| {
                                                app.failures = 0;
                                                std::mem::replace(&mut app.tv_disconnected, false)
                                            });
                                            if cleared_tv_pill {
                                                warn_conn(
                                                    "[df-frames] tv_disconnected=false (reconnected via grpc)",
                                                );
                                                super::page::sync_tv_disconnect_pill();
                                            }
                                            apply_frame(*frame).await;
                                        }
                                    }
                                    Ok(None) => {
                                        let elapsed_ms =
                                            page_log::now_ms().saturating_sub(started_ms);
                                        warn_conn(&format!(
                                            "[df-frames] watch_frame_stream_eof audience={audience} received={received} elapsed_ms={elapsed_ms}"
                                        ));
                                        break;
                                    }
                                    Err(status) => {
                                        let elapsed_ms =
                                            page_log::now_ms().saturating_sub(started_ms);
                                        note_conn_error(&format!(
                                            "[df-frames] watch_frame_stream_error audience={audience} code={:?} msg={:?} received={received} elapsed_ms={elapsed_ms}",
                                            status.code(),
                                            status.message()
                                        ));
                                        break;
                                    }
                                }
                            }
                        }
                        Err(status) => {
                            let code = status.code();
                            note_conn_error(&format!(
                                "[df-frames] watch_frame_start_failed audience={audience} code={code:?} msg={:?}",
                                status.message()
                            ));
                            if format!("{code:?}") == "PermissionDenied" {
                                ensure_tv_display_cookie().await;
                            }
                        }
                    }
                    drop(_probe_guard);
                    drop(connection);
                }
                Err(error) => {
                    note_conn_error(&format!(
                        "[df-frames] grpc_connect_failed path={path} err={error}"
                    ));
                }
            }
        }
        // Graceful HTTP fallback when the WebSocket stream is unavailable or drops.
        let (route, address) = with_app(|app| {
            let route = app.role.frame_path();
            (route, frame_address(route, app.frame, app.gate.boot_id()))
        });
        let answer = text(Call::get(&address).within(FRAME_REQUEST_TIMEOUT_MS))
            .await
            .map_err(PageError::from)
            .and_then(|text| {
                parse_frame_reply(&text).map_err(PageError::not_read(route, "a frame"))
            });
        match answer {
            Ok(FrameReply::Frame(frame)) => {
                let cleared_tv_pill = with_app_mut(|app| {
                    app.failures = 0;
                    std::mem::replace(&mut app.tv_disconnected, false)
                });
                if cleared_tv_pill {
                    warn_conn("[df-frames] tv_disconnected=false (reconnected via http)");
                    super::page::sync_tv_disconnect_pill();
                }
                apply_frame(*frame).await;
            }
            Ok(FrameReply::NoChange) => {
                let (was_down, cleared_tv_pill) = with_app_mut(|app| {
                    app.failures = 0;
                    (
                        app.connection_problem.take().is_some(),
                        std::mem::replace(&mut app.tv_disconnected, false),
                    )
                });
                if cleared_tv_pill {
                    warn_conn("[df-frames] tv_disconnected=false (reconnected via http_no_change)");
                    super::page::sync_tv_disconnect_pill();
                }
                if was_down {
                    warn_conn("[df-frames] link_down=false (reconnected via http_no_change)");
                    render();
                    super::seat::on_link_changed();
                    wake_waiters();
                    spawn_local(voice::refresh_host_state());
                }
            }
            Err(error) => {
                let (failures, showed_tv_pill) = with_app_mut(|app| {
                    app.failures = app.failures.saturating_add(1);
                    let newly_disconnected =
                        app.failures >= TV_DISCONNECT_FAILURE_THRESHOLD && !app.tv_disconnected;
                    if newly_disconnected {
                        app.tv_disconnected = true;
                    }
                    (app.failures, newly_disconnected)
                });
                let first_failure = with_app(|app| app.connection_problem.is_none());
                let detail = error.to_string();
                note_conn_error(&format!(
                    "[df-frames] http_fallback_error route={route} failures={failures} err={detail}"
                ));
                set_problem(error);
                if showed_tv_pill {
                    note_conn_error(&format!(
                        "[df-frames] tv_disconnected=true failures={failures}"
                    ));
                    super::page::sync_tv_disconnect_pill();
                }
                if first_failure {
                    warn_conn(&format!(
                        "[df-frames] link_down=true source=frame_fallback err={detail}"
                    ));
                    voice::on_host_lost();
                    render();
                    super::seat::on_link_changed();
                    #[cfg(feature = "studio")]
                    schedule_forced_report();
                }
                wait_or_wake(retry_delay_ms(failures)).await;
            }
        }
    }
}

/// The package half of a revision (`<assets>.<package>`).
fn package_part(revision: &str) -> Option<&str> {
    revision.split_once('.').map(|(_, package)| package)
}

/// The page's heartbeat: it reports what it shows when that changed, and every `HEARTBEAT_POLLS`
/// looks even when nothing did, so the host can tell the page is alive; with that beat it asks
/// whether speech and the personas changed.
async fn heartbeat() {
    let beat = with_app_mut(|app| {
        app.polls_since_report += 1;
        if app.polls_since_report >= HEARTBEAT_POLLS {
            app.polls_since_report = 0;
            true
        } else {
            false
        }
    });
    #[cfg(feature = "studio")]
    send_report(beat).await;
    if beat {
        voice::refresh_host_state().await;
    }
}

/// Reads the theme and the scenario list, then follows the frames (the first answers at once,
/// with the controls, the canvas and the files' revision) and beats.
pub async fn run() {
    refresh_assets().await;
    render();
    spawn_local(follow_frames());
    loop {
        wait_or_wake(POLL_MS.max(retry_delay_ms(with_app(|app| app.failures)))).await;
        heartbeat().await;
    }
}

/// Waits `ms` milliseconds, held at the longest wait a browser timer takes.
pub(super) fn wait_ms(ms: u64) -> TimeoutFuture {
    let held = ms.min(LONGEST_BROWSER_TIMER_MS);
    TimeoutFuture::new(u32::try_from(held).unwrap_or(u32::MAX))
}

const MAXIMUM_WAKE_WAITERS: usize = 32;

thread_local! {
    /// How many times the page has been woken (`wake` / `wake_waiters`).
    static WAKES: Cell<u64> = const { Cell::new(0) };
    /// Pending `wait_or_wake` futures woken immediately on `online`, `visibilitychange`, or recovery.
    static WAKE_WAITERS: RefCell<Vec<Waker>> = const { RefCell::new(Vec::new()) };
    /// Monotonic id for registered gRPC tunnel probes.
    static NEXT_PROBE_ID: Cell<u64> = const { Cell::new(1) };
    /// Liveness probes for all currently connected `BrowserConnection`s (`WatchFrame`, `WatchSeat`).
    static ACTIVE_PROBES: RefCell<Vec<(u64, BrowserProbe)>> = const { RefCell::new(Vec::new()) };
}

/// Wakes every loop waiting out a backoff in `wait_or_wake` and clears consecutive failure counts
/// without forcing network PING probes on already-healthy gRPC tunnels.
pub(super) fn wake_waiters() {
    WAKES.with(|wakes| wakes.set(wakes.get().wrapping_add(1)));
    with_app_mut(|app| app.failures = 0);
    let waiters = WAKE_WAITERS.with(|slot| std::mem::take(&mut *slot.borrow_mut()));
    for waiter in waiters {
        waiter.wake();
    }
    #[cfg(feature = "studio")]
    schedule_forced_report();
}

/// The page is in front again (a phone back from its lock screen or another app) or back online:
/// every loop waiting out a backoff in `wait_or_wake` wakes at once, every live gRPC tunnel is
/// probed immediately for silent carrier drops, consecutive failures are cleared, and a report
/// goes at once.
pub(super) fn wake() {
    wake_waiters();
    let probes: Vec<BrowserProbe> = ACTIVE_PROBES.with(|slot| {
        slot.borrow()
            .iter()
            .map(|(_, probe)| probe.clone())
            .collect()
    });
    for probe in probes {
        probe.probe();
    }
}

/// A seat route could not reach the host: the link line shows, as when the frame loop fails, and
/// the host hears of it if the report gets through.
pub(super) fn seat_link_lost(error: NetError) {
    let first = with_app(|app| app.connection_problem.is_none());
    let detail = error.to_string();
    set_problem(error);
    if first {
        warn_conn(&format!(
            "[df-frames] link_down=true source=seat_http err={detail}"
        ));
        render();
        super::seat::on_link_changed();
        #[cfg(feature = "studio")]
        schedule_forced_report();
    }
}

/// A seat route answered: the link line, when it shows, is over, and what waited on the link goes.
pub(super) fn seat_link_back() {
    let was_down = with_app_mut(|app| app.connection_problem.take().is_some());
    if was_down {
        warn_conn("[df-frames] link_down=false (reconnected via seat)");
        render();
        super::seat::on_link_changed();
        wake_waiters();
    }
}

struct WaitOrWake {
    timer: TimeoutFuture,
    wakes_before: u64,
}

impl Future for WaitOrWake {
    type Output = bool;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        if WAKES.with(Cell::get) != self.wakes_before {
            return Poll::Ready(true);
        }
        if Pin::new(&mut self.timer).poll(context).is_ready() {
            return Poll::Ready(false);
        }
        WAKE_WAITERS.with(|slot| {
            let mut waiters = slot.borrow_mut();
            if waiters.len() < MAXIMUM_WAKE_WAITERS
                && !waiters
                    .iter()
                    .any(|existing| existing.will_wake(context.waker()))
            {
                waiters.push(context.waker().clone());
            }
        });
        Poll::Pending
    }
}

/// Waits `ms` milliseconds, or resolves immediately when `wake()` fires (for example on browser
/// `online` or `visibilitychange` back to visible). Returns whether it was woken early.
pub(super) async fn wait_or_wake(ms: u64) -> bool {
    let wakes_before = WAKES.with(Cell::get);
    if ms == 0 {
        return false;
    }
    WaitOrWake {
        timer: wait_ms(ms),
        wakes_before,
    }
    .await
}
