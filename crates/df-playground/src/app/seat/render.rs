//! Join/lobby/creation screen rendering, live play synchronization, 3D battle overlay, and
//! browser history back-button guard for a real phone seat.

use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Document, Element};

use super::events::{back, on_action};
use super::queries::in_game;
use super::rpc::apply;
use super::state::{
    BROWSER_HISTORY_GUARD, CODE_FIELD_ID, SEAT, SeatPage, input_by_id, set_field_value_by_id,
    typed_name, with_seat, with_seat_view,
};
use super::taps::on_tap;
use crate::app::page::{RenderedPhone, redraw_part, render_tracking};
use crate::app::state::{ROOT_ID, log_error, with_app, with_app_mut};
use crate::dom::{append, clear, element, js_message, text_element};
use crate::draw_plan::Part;
use crate::phone_kit::shell::PhoneHeader;
use crate::seat::play::play_of;
use crate::seat::screen::{
    JoinScreen, LobbyTap, SeatTap, code_screen, hero_header, lobby_viewer, screen_of,
};
use crate::seat::wire::HostChoice;
use crate::seat::{SeatEvent, SeatState};
use crate::timeline::ErrorSource;
use crate::view::kit::kit_button;
use crate::view::seat::{NAME_FIELD_ID, build};

thread_local! {
    /// Shared click listener for `#phone-battle-host-exit` (mounted directly under `<body>`
    /// outside `#root`'s click delegation), avoiding a leaked `Closure` on every battle mount.
    static BATTLE_EXIT_CLICK: Closure<dyn FnMut(web_sys::Event)> =
        Closure::new(|event: web_sys::Event| {
            event.prevent_default();
            let _ = on_action(&SeatTap::HostBattleFinish.action());
        });
}

/// Pushes a single non-URL-changing `history.pushState` guard entry whenever the phone enters a
/// navigable sub-view so pressing the mobile OS Back / swipe-back gesture pops one in-app state
/// instead of accidentally leaving `/s/<sid>/play`.
pub(in crate::app) fn sync_browser_history_guard(can_go_back: bool) {
    if !can_go_back || BROWSER_HISTORY_GUARD.get() {
        return;
    }
    if let Some(history) = web_sys::window().and_then(|window| window.history().ok())
        && history
            .push_state_with_url(&JsValue::from_str("df-phone-nav"), "", None)
            .is_ok()
    {
        BROWSER_HISTORY_GUARD.set(true);
    }
}

/// Whether the phone currently has any active in-app Back target (live play or lobby/setup).
fn current_can_go_back() -> bool {
    let lobby_state = SEAT.with(|cell| {
        let borrowed = cell.borrow();
        let page = borrowed.as_ref()?;
        if page.viewing.is_some() || page.clue_ui.inspecting.is_some() {
            return Some((true, false));
        }
        let in_live = page.machine.view().is_some_and(|view| view.story.is_some());
        if in_live {
            return Some((false, true));
        }
        let building = matches!(
            page.machine.state(),
            SeatState::Seated {
                seat,
                view: Some(view),
            } if crate::app::pages::shows_build(seat, view)
        );
        Some((building || page.machine.can_go_back(), false))
    });
    match lobby_state {
        Some((true, _)) => true,
        Some((false, true)) => crate::app::pages::can_go_back(),
        _ => false,
    }
}

/// Pops one in-app mobile navigation state in response to a browser `popstate` (OS Back) event.
fn handle_in_app_back() -> bool {
    let closed_viewer = with_seat(|page| {
        if page.viewing.is_some() {
            page.viewing = None;
            true
        } else {
            false
        }
    }) == Some(true);
    if closed_viewer {
        draw();
        return true;
    }
    let closed_clue_modal = with_seat(|page| {
        if page.clue_ui.inspecting.is_some() {
            page.clue_ui.inspecting = None;
            true
        } else {
            false
        }
    }) == Some(true);
    if closed_clue_modal {
        crate::phone_kit::draw::nav::refresh();
        return true;
    }
    if in_game() {
        return crate::app::pages::pop_back();
    }
    enum LobbyBack {
        Build,
        HostBack,
        Creation,
        MachineBack,
        None,
    }
    let next = SEAT
        .with(|cell| {
            let borrowed = cell.borrow();
            let page = borrowed.as_ref()?;
            if let SeatState::Seated {
                seat,
                view: Some(view),
            } = page.machine.state()
                && crate::app::pages::shows_build(seat, view)
            {
                return Some(LobbyBack::Build);
            }
            if page.machine.back_uses_host_choice() {
                return Some(LobbyBack::HostBack);
            }
            if matches!(page.machine.state(), SeatState::Creation { .. }) {
                return Some(LobbyBack::Creation);
            }
            if page.machine.can_go_back() {
                return Some(LobbyBack::MachineBack);
            }
            Some(LobbyBack::None)
        })
        .unwrap_or(LobbyBack::None);
    match next {
        LobbyBack::Build => crate::app::pages::pop_build_back(),
        LobbyBack::HostBack => {
            spawn_local(on_tap(SeatTap::Host(HostChoice::Back)));
            true
        }
        LobbyBack::Creation => {
            back();
            true
        }
        LobbyBack::MachineBack => {
            apply(SeatEvent::Back);
            true
        }
        LobbyBack::None => false,
    }
}

pub(super) fn on_popstate() {
    BROWSER_HISTORY_GUARD.set(false);
    if handle_in_app_back() {
        sync_browser_history_guard(current_can_go_back());
    }
}

/// Keep the link indicator current during loading and in the lobby.
pub(crate) fn on_link_changed() {
    draw();
}

/// Draws the join layer again: the look studio changed.
pub(in crate::app) fn redraw() {
    draw();
}

/// Whether the screen of `page` asks for the room code first: a new way in is chosen (or about to
/// be, with no seat to continue as) and no code or signed account grant is known.
fn needs_code(page: &SeatPage) -> bool {
    page.code.is_none()
        && page.account_token.is_none()
        && match page.machine.state() {
            SeatState::WhoAreYou => page.machine.returning().is_none(),
            SeatState::Guest | SeatState::Friend | SeatState::SigningIn { .. } => true,
            _ => false,
        }
}

/// The room code field, put in the code screen's body after its words.
fn code_field(document: &Document, drawn: &Element) -> Result<(), JsValue> {
    let Some(body) = drawn.query_selector(".ph-join-body")? else {
        return Ok(());
    };
    let label = element(document, "label", "ph-join-field")?;
    append(
        &label,
        &text_element(document, "span", "ph-join-field-label", "Code")?,
    )?;
    let input = element(document, "input", "ph-join-name")?;
    for (name, value) in [
        ("id", CODE_FIELD_ID),
        ("type", "text"),
        ("autocomplete", "off"),
        ("autocapitalize", "characters"),
        ("spellcheck", "false"),
        ("enterkeyhint", "go"),
        ("placeholder", "ABC234"),
    ] {
        input.set_attribute(name, value)?;
    }
    append(&label, &input)?;
    append(&body, &label)
}

/// Shows `shown` and hides `hidden`, so one screen (and its one scrolling body) is on the phone.
fn swap(shown: &Element, hidden: &Element) -> Result<(), JsValue> {
    hidden.set_attribute("hidden", "")?;
    shown.remove_attribute("hidden")
}

/// Draws the screen of the machine's state when it changed: a join screen in place of the phone
/// page, or the phone page once the seat's table has moved on from the lobby. The name a guest
/// typed is kept.
pub(super) fn draw() {
    let typed = typed_name();
    let typed_code = input_by_id(CODE_FIELD_ID).map(|field| field.value());
    let result = with_seat(|page| -> Result<(), JsValue> {
        if typed.is_some() {
            page.name.clone_from(&typed);
        }
        let asks_code = needs_code(page);
        if !asks_code {
            crate::app::qr_scan::stop();
        }
        let mut screen = if asks_code {
            Some(code_screen(&page.machine, page.code_problem.as_deref()))
        } else {
            screen_of(&page.machine)
        };
        if matches!(page.machine.state(), SeatState::Seated { view: None, .. })
            && let Some(reason) = page.seat_load_error.as_deref()
            && let Some(join) = screen.as_mut()
        {
            join.loading = None;
            join.notice = Some(crate::phone_kit::shell::Pill {
                text: reason.to_owned(),
                tone: crate::phone_kit::shell::PillTone::Danger,
                glyph: Some(crate::phone_kit::glyph::PhoneGlyph::Warning),
            });
            join.buttons = vec![
                crate::seat::screen::JoinButton {
                    label: "Try again".to_owned(),
                    kind: crate::phone_kit::shell::ButtonKind::Primary,
                    tap: SeatTap::Retry,
                },
                crate::seat::screen::JoinButton {
                    label: "Leave table".to_owned(),
                    kind: crate::phone_kit::shell::ButtonKind::Danger,
                    tap: SeatTap::Act(crate::seat::wire::LobbyStep::Leave),
                },
            ];
        }
        // Friends and sign-in are the development host's stand-ins for accounts: a production host
        // has no approval to wait for and no accounts yet (#1848), so its phones are not offered
        // either.
        if !with_app(|app| app.dev_host == Some(true))
            && let Some(screen) = screen.as_mut()
        {
            screen
                .cards
                .retain(|card| !matches!(card.tap, SeatTap::Friend | SeatTap::SignIn));
        }
        if let (
            Some(picture),
            SeatState::Seated {
                view: Some(view), ..
            },
        ) = (page.viewing.as_deref(), page.machine.state())
        {
            // From the play screen's header the viewer opens over the play page, alone.
            screen.get_or_insert_with(JoinScreen::default).viewer = lobby_viewer(view, picture);
        }
        let document = crate::dom::document()?;
        let phone_page = document
            .get_element_by_id(ROOT_ID)
            .ok_or_else(|| JsValue::from_str("the page has no root"))?;
        // A locked-in hero not yet submitted builds over the lobby (`pages::build`).
        if let SeatState::Seated {
            seat,
            view: Some(view),
        } = page.machine.state()
            && crate::app::pages::shows_build(seat, view)
        {
            let scene = page.machine.room().and_then(|room| room.picture.clone());
            crate::app::pages::draw_build(&page.layer, scene.as_deref())?;
            if let Some(existing) = page.layer.query_selector(".ph-viewer")? {
                existing.remove();
            }
            if let Some(picture) = page.viewing.as_deref() {
                let open = lobby_viewer(view, picture).unwrap_or_else(|| {
                    crate::look::studio::LookViewer {
                        item: crate::look::studio::ViewItem {
                            picture: picture.to_owned(),
                            label: "Hero photo".to_owned(),
                            buttons: Vec::new(),
                        },
                        index: 0,
                        count: 1,
                        previous: None,
                        next: None,
                        close: LobbyTap::Close.action(),
                    }
                });
                append(&page.layer, &crate::view::look::viewer(&document, &open)?)?;
            }
            let action = crate::app::pages::build_back_action();
            crate::view::phone::sync_header_back_button(&document, &page.layer, Some(&action))?;
            sync_browser_history_guard(true);
            swap(&page.layer, &phone_page)?;
            page.drawn = None;
            page.look_drawn = None;
            return Ok(());
        }
        if let SeatState::Creation { seat } = page.machine.state() {
            let revision = crate::app::look::revision();
            if page.drawn.as_ref() == Some(&screen) && page.look_drawn == Some(revision) {
                return Ok(());
            }
            let header = PhoneHeader {
                name: seat.name.clone(),
                subtitle: Some("Making your hero".to_owned()),
                portrait: None,
                hp: None,
            };
            let scene = page.machine.room().and_then(|room| room.picture.clone());
            crate::app::look::draw_into(&page.layer, &header, scene.as_deref())?;
            let action = SeatTap::Back.action();
            crate::view::phone::sync_header_back_button(&document, &page.layer, Some(&action))?;
            sync_browser_history_guard(true);
            swap(&page.layer, &phone_page)?;
            page.drawn = Some(screen);
            page.look_drawn = Some(revision);
            return Ok(());
        }
        page.look_drawn = None;
        if page.drawn.as_ref() == Some(&screen) {
            return Ok(());
        }
        clear(&page.layer);
        match &screen {
            None => {
                swap(&phone_page, &page.layer)?;
                sync_browser_history_guard(
                    crate::app::pages::can_go_back() || page.viewing.is_some(),
                );
            }
            Some(join) => {
                let drawn = build(&document, join)?;
                if asks_code {
                    code_field(&document, &drawn)?;
                }
                let lobby_back = if asks_code {
                    None
                } else if page.machine.back_uses_host_choice() {
                    Some(SeatTap::Host(HostChoice::Back).action())
                } else if page.machine.can_go_back() {
                    Some(SeatTap::Back.action())
                } else {
                    None
                };
                crate::view::phone::sync_header_back_button(
                    &document,
                    &drawn,
                    lobby_back.as_deref(),
                )?;
                sync_browser_history_guard(lobby_back.is_some() || page.viewing.is_some());
                append(&page.layer, &drawn)?;
                swap(&page.layer, &phone_page)?;
            }
        }
        page.drawn = Some(screen);
        Ok(())
    });
    if let Some(Err(error)) = result {
        log_error(ErrorSource::Draw, &js_message(&error));
    }
    let kept_name = with_seat(|page| page.name.clone()).flatten();
    if let Some(name) = kept_name {
        set_field_value_by_id(NAME_FIELD_ID, &name);
    }
    if let (Some(code), Some(field)) = (typed_code, input_by_id(CODE_FIELD_ID)) {
        field.set_value(&code);
    }
}

/// Puts the seat's live story and asks on the phone's play screen when they changed: the Story
/// page through the page's own redraw, the Act page in its slot.
pub(super) fn follow_play() {
    let play = with_seat(|page| match page.machine.state() {
        SeatState::Seated {
            view: Some(view), ..
        } => {
            let roll_current = page.roll_seen.still_current(view);
            play_of(view).map(|mut play| {
                if !roll_current {
                    play.act.last_roll = None;
                }
                play
            })
        }
        _ => None,
    })
    .flatten();
    let header = with_seat_view(hero_header).flatten();
    let header_changed = with_app_mut(|app| {
        if app.seat_header == header {
            return false;
        }
        app.seat_header = header;
        true
    });
    if header_changed {
        redraw_part(Part::PhoneHead);
    }
    let (changed, act_changed) = with_app_mut(|app| {
        if app.seat_play == play {
            return (false, false);
        }
        let act_changed =
            app.seat_play.as_ref().map(|play| &play.act) != play.as_ref().map(|play| &play.act);
        app.seat_play = play;
        app.reshow();
        (true, act_changed)
    });
    let mut rendered = RenderedPhone::default();
    if changed {
        rendered = render_tracking();
        crate::app::voice::refresh();
        crate::app::pages::on_story_updated();
    }
    if act_changed {
        if !rendered.choices {
            redraw_part(Part::PhoneChoices);
        }
        if !rendered.narration {
            redraw_part(Part::PhoneNarration);
        }
    }
    sync_phone_battle_overlay();
    sync_host_table_bar();
    let clue_board_id = crate::app::state::try_with_app(|app| match app.shown.as_deref() {
        Some(Ok(fixture)) => fixture
            .tv
            .clues
            .as_ref()
            .map(crate::clues::ClueBoard::board_identity),
        _ => None,
    })
    .flatten();
    let battle_or_clues_changed = with_seat(|page| {
        let mut needs_refresh = false;
        let active = page
            .machine
            .view()
            .is_some_and(|view| view.active_battle.is_some());
        if page.last_battle_active != active {
            page.last_battle_active = active;
            if active {
                page.initiative_rolling = false;
                page.initiative_error = None;
            }
            needs_refresh = true;
        }
        let current_visual_mode = page
            .machine
            .view()
            .map(|view| view.visual_mode)
            .unwrap_or_default();
        if page.last_visual_mode != current_visual_mode {
            page.last_visual_mode = current_visual_mode;
            needs_refresh = true;
        }
        if page.last_clue_board_id != clue_board_id {
            page.last_clue_board_id = clue_board_id;
            page.clue_ui.illustrating.clear();
            needs_refresh = true;
        }
        needs_refresh
    });
    if battle_or_clues_changed == Some(true) {
        crate::phone_kit::draw::nav::refresh();
    }
}

/// Host controls (TV display mode, Launch/End 3D battle, Pause & Save, and per-seat Skip/Remove)
/// now live exclusively inside `More -> Host` so no floating 32px pill sits above the header or
/// More-sheet dimming. Removes any legacy `#phone-host-controls` element if present.
fn sync_host_table_bar() {
    if let Some(node) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.get_element_by_id("phone-host-controls"))
    {
        node.remove();
    }
}

/// Keeps a persistent full-viewport 3D battle handset iframe mounted on the phone while the table
/// is inside an active 3D tactical encounter, and removes it cleanly when combat finishes.
/// Uses `machine.view()` (not only `SeatState::Seated`) so a freshly seated phone in `ChooseHero`
/// — such as a Playground dev phone entering `battle_scene` — connects immediately.
fn sync_phone_battle_overlay() {
    let battle_state = with_seat(|page| {
        page.machine.view().and_then(|view| {
            view.active_battle
                .clone()
                .map(|battle| (battle, view.is_host))
        })
    })
    .flatten();
    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(document) = window.document() else {
        return;
    };
    let existing = document.get_element_by_id("phone-battle-overlay");
    let Some((battle, is_host)) = battle_state else {
        if let Some(node) = existing {
            node.remove();
        }
        return;
    };
    let Some(src) = crate::scene_apply::safe_battle_phone_iframe_src(&battle) else {
        if let Some(node) = existing {
            node.remove();
        }
        return;
    };
    let host_flag = if is_host { "1" } else { "0" };
    if let Some(node) = existing {
        if node.get_attribute("data-src").as_deref() == Some(src.as_str())
            && node.get_attribute("data-host").as_deref() == Some(host_flag)
        {
            return;
        }
        node.remove();
    }
    let Ok(overlay) = document.create_element("div") else {
        return;
    };
    let _ = overlay.set_attribute("id", "phone-battle-overlay");
    let _ = overlay.set_attribute("class", "phone-battle-overlay");
    let _ = overlay.set_attribute("data-src", &src);
    let _ = overlay.set_attribute("data-host", host_flag);
    let _ = overlay.set_attribute("data-battle-level", &battle.level);
    let Ok(frame) = document.create_element("iframe") else {
        return;
    };
    let _ = frame.set_attribute("class", "phone-battle-frame");
    let _ = frame.set_attribute("src", &src);
    let _ = frame.set_attribute("title", &battle.title);
    let _ = frame.set_attribute("allow", "autoplay");
    let _ = overlay.append_child(&frame);
    let finish_action = SeatTap::HostBattleFinish.action();
    if is_host
        && let Ok(exit_btn) = kit_button(
            &document,
            "phone-host-btn phone-host-btn-danger phone-battle-finish-btn",
            "Return to tabletop",
            Some(&finish_action),
            false,
        )
    {
        let _ = exit_btn.set_attribute("id", "phone-battle-host-exit");
        // `#phone-battle-overlay` is appended to `<body>` outside `#root`, so root click
        // delegation does not receive clicks here; attach the shared click listener.
        BATTLE_EXIT_CLICK.with(|handler| {
            let _ = exit_btn
                .add_event_listener_with_callback("click", handler.as_ref().unchecked_ref());
        });
        let _ = overlay.append_child(&exit_btn);
    }
    if let Some(body) = document.body() {
        let _ = body.append_child(&overlay);
    }
}
