//! What the page does when someone clicks, changes a control or presses a key, and when a picture
//! loads or fails.

use wasm_bindgen::JsCast;
#[cfg(feature = "studio")]
use wasm_bindgen_futures::spawn_local;
use web_sys::{Element, Event, HtmlImageElement, HtmlSelectElement};

#[cfg(feature = "studio")]
use super::frames::send_change;
use super::page::{on_animation_end, on_animation_start, place_bubbles, render};
#[cfg(feature = "studio")]
use super::report::schedule_report;
use super::sound;
#[cfg(feature = "studio")]
use super::state::{with_app, with_app_mut};
use super::voice;
use crate::audio;
#[cfg(feature = "studio")]
use crate::controls::{
    ControlsChange, Device, StageResolution, Switch, TransitionStyle, ZoomLimit,
};
#[cfg(feature = "studio")]
use crate::copy::ReadingPace;
use crate::page_log;
use crate::timeline::ErrorSource;

/// The element an event happened in that carries a `data-action`, and that action.
pub(super) fn action_of(event: &Event) -> Option<(Element, String)> {
    let target = event.target()?.dyn_into::<Element>().ok()?;
    let carrier = target.closest("[data-action]").ok()??;
    let action = carrier.get_attribute("data-action")?;
    Some((carrier, action))
}

/// A click or a key press is what lets the browser play sound. Redraws the toolbar when it is the
/// first one, so the sound button says so, and tells the host.
pub fn note_gesture() {
    crate::wake_lock::on_user_gesture();
    if audio::unlock() {
        render();
        #[cfg(feature = "studio")]
        schedule_report();
    }
}

/// A key press is a gesture too, and Enter in the composer's box sends.
pub fn on_key(event: &Event) {
    note_gesture();
    voice::on_enter(event);
}

/// Someone typed in the composer's box, or moved the volume slider.
pub fn on_input(event: &Event) {
    if sound::on_input(event) {
        return;
    }
    if let Some(target) = event
        .target()
        .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())
        && target.id() == crate::pages::screens::TALK_FIELD_ID
        && let Some(send) = web_sys::window().and_then(|w| w.document()).and_then(|d| {
            d.query_selector(".composer-talk .composer-send")
                .ok()
                .flatten()
        })
    {
        if target.value().trim().is_empty() {
            let _ = send.set_attribute("disabled", "");
        } else {
            let _ = send.remove_attribute("disabled");
        }
    }
    voice::on_input(event);
}

/// The page was hidden or shown. Shown again, it asks the host at once (`frames::wake`).
pub fn on_visibility_change() {
    crate::wake_lock::on_visibility_change();
    voice::on_visibility_change();
    #[cfg(feature = "studio")]
    super::toolbar::refresh_plate();
    let shown = web_sys::window()
        .and_then(|window| window.document())
        .is_some_and(|document| !document.hidden());
    if shown {
        super::frames::wake();
    }
}

pub fn on_media_event(event: &Event, failed: bool) {
    let Some(target) = event.target() else {
        return;
    };
    let Ok(image) = target.dyn_into::<HtmlImageElement>() else {
        return;
    };
    if failed && let Some(die) = image.get_attribute("data-die") {
        // The die keeps its plain shape and its face: the roll stays readable without the art.
        if let Err(error) = image.set_attribute("data-failed", "true") {
            page_log::note_error(ErrorSource::Draw, &crate::dom::js_message(&error));
        }
        page_log::note_error(
            ErrorSource::Asset,
            &format!("dice picture '{die}' did not load"),
        );
        #[cfg(feature = "studio")]
        schedule_report();
        return;
    }
    let Some(name) = image.get_attribute("data-media") else {
        return;
    };
    if let Err(error) = crate::view::plate_fade::on_image(&image, failed) {
        page_log::note_error(ErrorSource::Draw, &crate::dom::js_message(&error));
    }
    if failed {
        page_log::note_error(
            ErrorSource::Asset,
            &format!("picture '{name}' did not load"),
        );
    } else {
        // A speaker's portrait can change the size of the bubble that holds it.
        place_bubbles();
    }
    #[cfg(feature = "studio")]
    schedule_report();
}

pub fn on_click(event: &Event) {
    let action = action_of(event);
    note_gesture();
    let Some((_, action)) = action else {
        return;
    };
    if let Some(clue_id) = action.strip_prefix("tv-clue:open:") {
        crate::view::clues::toggle_local_clue(clue_id);
        super::page::redraw_tv_shown_clue();
        return;
    }
    if action == "tv-clue:close" {
        crate::view::clues::close_local_clue();
        super::page::redraw_tv_shown_clue();
        return;
    }
    if crate::phone_kit::draw::nav::on_action(&action) {
        return;
    }
    if sound::on_action(&action) {
        crate::phone_kit::draw::nav::close_more();
        return;
    }
    if super::seat::dispatch(&action) {
        crate::phone_kit::draw::nav::close_more();
        return;
    }
    if super::pages::dispatch(&action) {
        crate::phone_kit::draw::nav::close_more();
        return;
    }
    let handled = voice::on_action(&action);
    // The studio's controls change what the development host shows; the release client has none.
    #[cfg(feature = "studio")]
    if !handled {
        if action == "battle:cam:cinematic" {
            super::toolbar::set_battle_camera_wide(false);
            return;
        }
        if action == "battle:cam:battlefield" {
            super::toolbar::set_battle_camera_wide(true);
            return;
        }
        if action == "lua:reload" {
            super::toggles::reload_lua();
            return;
        }
        if action == "toggles:drawer" {
            super::toggles::toggle_drawer();
            return;
        }
        if action == "toggles:refresh" {
            super::toggles::refresh_toggles();
            return;
        }
        if let Some(key) = action.strip_prefix("runtime-toggle:") {
            super::toggles::flip_runtime_toggle(key);
            return;
        }
        let change = with_app(|app| match action.split_once(':') {
            Some(("device", key)) => Device::from_key(key).map(ControlsChange::Device),
            Some(("pace", key)) => ReadingPace::from_key(key).map(ControlsChange::Pace),
            Some(("transition", key)) => {
                TransitionStyle::from_key(key).map(ControlsChange::TransitionStyle)
            }
            Some(("zoom", key)) => ZoomLimit::from_key(key).map(ControlsChange::ZoomLimit),
            Some(("resolution", key)) => {
                StageResolution::from_key(key).map(ControlsChange::StageResolution)
            }
            Some(("fps", key)) => {
                crate::controls::FrameLimit::from_key(key).map(ControlsChange::FrameLimit)
            }
            Some(("toggle", key)) => {
                Switch::from_key(key).map(|switch| switch.toggled(&app.controls))
            }
            _ => None,
        });
        if let Some(change) = change {
            // Apply local audio switches immediately so Mute (Sound) and Music respond
            // instantaneously even if the host is busy or restarting.
            match &change {
                ControlsChange::Sound(on) => {
                    let next = with_app_mut(|app| {
                        app.controls.audio.sound_on = *on;
                        app.controls.audio
                    });
                    audio::set_prefs(next);
                    sound::sync_audio();
                    render();
                }
                ControlsChange::Music(on) => {
                    let next = with_app_mut(|app| {
                        app.controls.audio.music_on = *on;
                        app.controls.audio
                    });
                    audio::set_prefs(next);
                    sound::sync_audio();
                    render();
                }
                ControlsChange::TransitionStyle(style) => {
                    with_app_mut(|app| {
                        app.controls.transition.style = *style;
                    });
                    super::toolbar::refresh_stage_controls();
                }
                ControlsChange::ZoomLimit(limit) => {
                    with_app_mut(|app| {
                        app.controls.zoom_limit = *limit;
                    });
                    super::toolbar::refresh_stage_controls();
                    render();
                }
                ControlsChange::MaintainAspect16x9(on) => {
                    with_app_mut(|app| {
                        app.controls.maintain_aspect_16_9 = *on;
                    });
                    super::toolbar::refresh_stage_controls();
                    render();
                }
                ControlsChange::StageResolution(resolution) => {
                    with_app_mut(|app| {
                        app.controls.stage_resolution = *resolution;
                        app.controls.maintain_aspect_16_9 = true;
                    });
                    super::toolbar::refresh_stage_controls();
                    render();
                }
                ControlsChange::FrameLimit(limit) => {
                    with_app_mut(|app| {
                        app.controls.frame_limit = *limit;
                    });
                    super::toolbar::refresh_stage_controls();
                }
                _ => {}
            }
            spawn_local(send_change(change));
        }
    }
    #[cfg(not(feature = "studio"))]
    let _ = handled;
}

pub fn on_change(event: &Event) {
    if sound::on_release(event) {
        return;
    }
    let Some((carrier, action)) = action_of(event) else {
        return;
    };
    let Ok(select) = carrier.dyn_into::<HtmlSelectElement>() else {
        return;
    };
    let value = select.value();
    match action.as_str() {
        "talk-to" => voice::select(value),
        #[cfg(feature = "studio")]
        "fixture" => spawn_local(send_change(ControlsChange::Fixture(value))),
        #[cfg(feature = "studio")]
        "battle:level" => super::toolbar::select_battle_level(value),
        #[cfg(feature = "studio")]
        "status" => spawn_local(send_change(ControlsChange::Status(value))),
        _ => {}
    }
}

pub fn on_animation_started(event: &Event) {
    if let Some(target) = event
        .target()
        .and_then(|target| target.dyn_into::<Element>().ok())
    {
        on_animation_start(&target);
    }
}

pub fn on_animation_ended(event: &Event) {
    if let Some(target) = event
        .target()
        .and_then(|target| target.dyn_into::<Element>().ok())
    {
        on_animation_end(&target);
    }
}

/// Whether `element` has the class `name` (`dom::class_attribute`, safe on an SVG element).
pub(super) fn has_class(element: &Element, name: &str) -> bool {
    crate::dom::class_attribute(element)
        .split_whitespace()
        .any(|class| class == name)
}

/// The clue board's fold has settled at its new width: the bubbles are placed for that size. Any
/// element's transition ends here, an SVG icon's too.
pub fn on_transition_ended(event: &Event) {
    let on_board = event
        .target()
        .and_then(|target| target.dyn_into::<Element>().ok())
        .is_some_and(|target| has_class(&target, "kit-clues"));
    if on_board {
        place_bubbles();
    }
}
