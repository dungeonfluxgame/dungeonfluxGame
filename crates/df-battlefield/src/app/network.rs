//! Battle state streaming (`BattleService.WatchBattle` over gRPC-over-WebSocket), HTTP snapshot
//! fallback, reconnect backoff/wake listeners, and host dev/inspect HTTP actions.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Document, Window};

use df_protocol::battle::WatchBattleRequest;
use df_protocol::battle::battle_service_client::BattleServiceClient;
use df_rpc_bridge::BrowserConnection;

use crate::fetch;
use crate::wire::{
    BattleView, DevReply, InspectView, dev_address, inspect_address, path, state_address,
};

use super::hud::inspect_text;
use super::{
    App, BATTLE_RPC_MESSAGE_BYTES, GRPC_PATH, RECONNECT_BASE_MS, RECONNECT_MAX_MS,
    RECONNECT_WAKE_POLL_MS, performance_now_ms, sleep_ms,
};

fn grpc_url(window: &Window) -> Option<String> {
    let location = window.location();
    let protocol = location.protocol().ok()?;
    let host = location.host().ok()?;
    let scheme = if protocol == "https:" { "wss" } else { "ws" };
    let path = fetch::scoped(GRPC_PATH);
    Some(format!("{scheme}://{host}{path}"))
}

/// Full-jitter exponential backoff in `[0, min(RECONNECT_MAX_MS, RECONNECT_BASE_MS * 2^attempt)]`.
fn jittered_backoff_ms(attempt: u32) -> u32 {
    let shift = attempt.min(6);
    let ceiling = RECONNECT_BASE_MS
        .saturating_mul(1_u32 << shift)
        .min(RECONNECT_MAX_MS);
    let sample = (js_sys::Math::random() * f64::from(ceiling)).round() as u32;
    sample.clamp(RECONNECT_WAKE_POLL_MS, RECONNECT_MAX_MS)
}

/// Sleeps up to `duration_ms`, waking early if `wake` is signalled by `online` or
/// `visibilitychange`.
async fn sleep_until_woken(window: &Window, duration_ms: u32, wake: &Rc<Cell<bool>>) {
    let mut remaining = duration_ms;
    while remaining > 0 {
        if wake.replace(false) {
            return;
        }
        let step = remaining.min(RECONNECT_WAKE_POLL_MS);
        sleep_ms(window, step).await;
        remaining = remaining.saturating_sub(step);
    }
}

/// Attaches browser `online` and `visibilitychange` listeners (owned on `App::listeners`) so
/// transient network drops or screen wakes reconnect the battle stream immediately.
pub(super) fn install_reconnect_listeners(
    app: &Rc<RefCell<App>>,
    window: &Window,
    document: &Document,
) -> Rc<Cell<bool>> {
    let wake = Rc::new(Cell::new(false));
    let mut state = app.borrow_mut();

    let wake_online = Rc::clone(&wake);
    let on_online = Closure::<dyn FnMut(web_sys::Event)>::new(move |_event: web_sys::Event| {
        wake_online.set(true);
    });
    // Event listener registration on a live window/document only fails on torn-down pages.
    let _ = window.add_event_listener_with_callback("online", on_online.as_ref().unchecked_ref());
    state.listeners.push(on_online);

    let wake_vis = Rc::clone(&wake);
    let doc_vis = document.clone();
    let on_visibility = Closure::<dyn FnMut(web_sys::Event)>::new(move |_event: web_sys::Event| {
        crate::wake_lock::on_visibility_change();
        if !doc_vis.hidden() {
            wake_vis.set(true);
        }
    });
    let _ = document.add_event_listener_with_callback(
        "visibilitychange",
        on_visibility.as_ref().unchecked_ref(),
    );
    state.listeners.push(on_visibility);

    wake
}

/// Streams `BattleView` snapshots from `BattleService.WatchBattle` over WebSocket for as long as
/// the page lives, falling back to a one-shot HTTP refresh and reconnecting with full-jitter
/// exponential backoff (`500ms -> 15s`) plus immediate `online`/`visibilitychange` wake.
pub(super) async fn watch_battle(app: Weak<RefCell<App>>, window: Window, wake: Rc<Cell<bool>>) {
    let mut attempt: u32 = 0;
    loop {
        wake.set(false);
        let Some(level) = app.upgrade().map(|app| app.borrow().level.id.clone()) else {
            return;
        };
        if let Some(url) = grpc_url(&window)
            && let Ok((_connection, channel)) = BrowserConnection::connect(&url).await
        {
            let mut client = BattleServiceClient::new(channel)
                .max_decoding_message_size(BATTLE_RPC_MESSAGE_BYTES)
                .max_encoding_message_size(BATTLE_RPC_MESSAGE_BYTES);
            if let Ok(response) = client.watch_battle(WatchBattleRequest { level }).await {
                let mut stream = response.into_inner();
                while let Ok(Some(event)) = stream.message().await {
                    attempt = 0;
                    let Some(strong) = app.upgrade() else {
                        return;
                    };
                    if let Ok(battle) =
                        serde_json::from_slice::<BattleView>(&event.battle_view_json)
                    {
                        let now_ms = performance_now_ms(&window);
                        strong.borrow_mut().show_battle(battle, now_ms);
                    }
                }
            }
        }
        if app.upgrade().is_none() {
            return;
        }
        // Graceful HTTP fallback when the WebSocket stream is unavailable or drops.
        refresh_battle(&app, &window).await;
        let delay_ms = jittered_backoff_ms(attempt);
        attempt = attempt.saturating_add(1);
        sleep_until_woken(&window, delay_ms, &wake).await;
    }
}

/// Reads the battle now and shows it.
pub(super) async fn refresh_battle(app: &Weak<RefCell<App>>, window: &Window) {
    let Some(level) = app.upgrade().map(|app| app.borrow().level.id.clone()) else {
        return;
    };
    let read: Result<BattleView, _> = fetch::json(&state_address(&level)).await;
    let Some(app) = app.upgrade() else {
        return;
    };
    let mut app = app.borrow_mut();
    match read {
        Ok(battle) => {
            let now_ms = performance_now_ms(window);
            app.show_battle(battle, now_ms);
        }
        Err(error) => app
            .hud
            .show_connection_problem(&format!("Cannot read the battle: {error}")),
    }
}

impl App {
    /// Asks the host for dev action `route` on this level, then reads the battle again.
    pub(super) fn dev_action(&self, route: &'static str) {
        self.post_dev(dev_address(route, &self.level.id));
    }

    /// Asks the host to pause this level's battle, or to run it again.
    pub(super) fn hold_battle(&self, paused: bool) {
        let address = dev_address(path::PAUSE, &self.level.id);
        self.post_dev(format!("{address}&paused={paused}"));
    }

    /// Posts dev request `address`, then reads the battle again.
    fn post_dev(&self, address: String) {
        let (app, window) = (self.this.clone(), self.window.clone());
        spawn_local(async move {
            let reply: Result<DevReply, _> = fetch::post_json(&address).await;
            if let Err(error) = &reply
                && let Some(app) = app.upgrade()
            {
                app.borrow()
                    .hud
                    .show_connection_problem(&format!("The host refused: {error}"));
                return;
            }
            refresh_battle(&app, &window).await;
        });
    }

    /// Asks the host about `square` seen from the active combatant, and shows the answer while
    /// the square is still the one inspected.
    pub(super) fn ask_inspect(&self, square: [u16; 2]) {
        let app = self.this.clone();
        let address = inspect_address(&self.level.id, square[0], square[1]);
        spawn_local(async move {
            let read: Result<InspectView, _> = fetch::json(&address).await;
            let Some(app) = app.upgrade() else {
                return;
            };
            let app = app.borrow();
            if !app.inspecting || app.effects.inspected() != Some(square) {
                return;
            }
            let text = match read {
                Ok(seen) => inspect_text(&seen, app.battle.as_ref()),
                Err(error) => format!("Cannot inspect the square: {error}"),
            };
            app.hud.set_inspect(Some(&text));
        });
    }
}
