//! Full-screen clue viewer overlay, Talk transcript scroll pinning, and header Back button sync.

use wasm_bindgen::prelude::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::Element;

use super::panels::table_clues;
use super::state::with_pages;
use crate::pages::screens::{
    ClueViewer, PageTap, STORY_PAGE, TALK_PAGE, TalkScrollAction, clue_viewer,
};

/// The clue open full screen on the phone, while the phone is on the Clues page and the clue is
/// still on the shared screen's board.
fn open_clue(on_clues_page: bool) -> Option<ClueViewer> {
    let open = with_pages(|state| state.ui.clue.clone()).filter(|_| on_clues_page)?;
    let (board, on_table) = table_clues();
    let problem = with_pages(|state| state.ui.problem.clone());
    clue_viewer(&board?, &open, on_table.as_deref(), problem.as_deref())
}

/// The attribute of the clue viewer that says what it shows, so an unchanged viewer is left as it
/// is (zoomed, say) when the page is drawn again.
const CLUE_VIEWER_MARK: &str = "data-clue-viewer";

thread_local! {
    /// The clue viewer's gestures, made once: a double tap zooms, a swipe steps (`look`).
    static CLUE_GESTURES: [Closure<dyn FnMut(web_sys::Event)>; 3] = [
        Closure::new(|event: web_sys::Event| {
            crate::app::look::on_double_tap(&event);
        }),
        Closure::new(|event: web_sys::Event| crate::app::look::on_press(&event)),
        Closure::new(|event: web_sys::Event| {
            crate::app::look::on_release(&event);
        }),
    ];
    /// Shared scroll listener for the Talk transcript container so redraws never leak closures.
    static TALK_SCROLL_LISTENER: Closure<dyn FnMut(web_sys::Event)> =
        Closure::new(|event: web_sys::Event| {
            if let Some(target) = event
                .current_target()
                .and_then(|target| target.dyn_into::<Element>().ok())
            {
                with_pages(|state| {
                    state.talk_scroll.on_scroll(
                        target.scroll_top(),
                        target.scroll_height(),
                        target.client_height(),
                    );
                });
            }
        });
}

fn apply_talk_scroll(sample: &Element, thread: &Element, action: TalkScrollAction) {
    match action {
        TalkScrollAction::None => {}
        TalkScrollAction::ScrollToBottom { reset_page_top } => {
            thread.set_scroll_top(thread.scroll_height());
            if reset_page_top {
                sample.set_scroll_top(0);
            }
        }
        TalkScrollAction::Restore(top) => {
            thread.set_scroll_top(top);
        }
    }
}

fn sync_talk_scroll(screen: &Element, is_talk: bool) -> Result<(), JsValue> {
    let action = with_pages(|state| state.talk_scroll.sync_page(is_talk));
    if !is_talk {
        return Ok(());
    }
    let Some(sample) = screen.query_selector(".ph-sample")? else {
        return Ok(());
    };
    let Some(thread) = sample.query_selector(".ph-thread")? else {
        return Ok(());
    };
    if thread.get_attribute("data-talk-scroll-bound").is_none() {
        let bound = TALK_SCROLL_LISTENER.with(|listener| {
            thread.add_event_listener_with_callback("scroll", listener.as_ref().unchecked_ref())
        });
        if bound.is_ok() {
            let _ = thread.set_attribute("data-talk-scroll-bound", "");
        }
    }
    if action != TalkScrollAction::None {
        apply_talk_scroll(&sample, &thread, action);
        if let Some(window) = web_sys::window() {
            let sample_next = sample.clone();
            let thread_next = thread.clone();
            let deferred = Closure::once_into_js(move || {
                apply_talk_scroll(&sample_next, &thread_next, action);
            });
            let _ = window.request_animation_frame(deferred.unchecked_ref());
        }
    }
    Ok(())
}

/// Draws the clue open full screen over the live phone's `screen` (the look studio's viewer, with
/// what was found of the clue), or takes it away when none is open. Also synchronizes the live
/// phone's bounded navigation history stack, header `← Back` button, and Talk auto-scroll.
pub fn paint_clue_viewer(
    document: &web_sys::Document,
    screen: &Element,
    on_clues_page: bool,
) -> Result<(), JsValue> {
    let active_page = match screen.get_attribute("data-page").as_deref() {
        Some("story") => STORY_PAGE.to_owned(),
        Some("act") => "act".to_owned(),
        _ => with_pages(|state| state.last_other_page.clone()),
    };
    let show_back = with_pages(|state| {
        if !active_page.is_empty() {
            if state.nav_popping {
                state.nav_popping = false;
                if state.nav_history.current() != active_page {
                    state.nav_history.visit(&active_page);
                }
            } else if active_page != state.nav_history.current() {
                state.nav_history.visit(&active_page);
            }
        }
        state.ui.clue.is_some()
            || (!crate::pages::screens::is_tab_root(state.nav_history.current())
                && state.nav_history.can_go_back())
    });
    let back_action = show_back.then(|| PageTap::NavBack.action());
    crate::view::phone::sync_header_back_button(document, screen, back_action.as_deref())?;
    crate::app::seat::sync_browser_history_guard(show_back);
    if let Some(sample) = screen.query_selector(".ph-sample")? {
        if active_page == STORY_PAGE || active_page == "act" || active_page.is_empty() {
            sample.remove_attribute("data-live-page")?;
        } else {
            sample.set_attribute("data-live-page", &active_page)?;
        }
    }
    sync_talk_scroll(screen, active_page == TALK_PAGE)?;

    let open = open_clue(on_clues_page);
    let mark = open.as_ref().map(|open| format!("{open:?}"));
    let shown = screen.query_selector(&format!("[{CLUE_VIEWER_MARK}]"))?;
    if let Some(old) = &shown {
        if old.get_attribute(CLUE_VIEWER_MARK) == mark {
            return Ok(());
        }
        old.remove();
    }
    let (Some(open), Some(mark)) = (open, mark) else {
        return Ok(());
    };
    let overlay = crate::view::look::viewer(document, &open.viewer)?;
    overlay.set_attribute("class", "ph-viewer ph-clue-viewer")?;
    overlay.set_attribute(CLUE_VIEWER_MARK, &mark)?;
    if shown.is_some() {
        // A step or a new button replaces the viewer in place, without its entrance again.
        overlay.set_attribute("data-redrawn", "")?;
    }
    let words = crate::dom::element(document, "div", "ph-clue-words")?;
    if !open.text.is_empty() {
        crate::dom::append(
            &words,
            &crate::dom::text_element(document, "p", "ph-clue-text", &open.text)?,
        )?;
    }
    if let Some(problem) = &open.problem {
        crate::dom::append(
            &words,
            &crate::dom::text_element(document, "p", "ph-clue-problem", problem)?,
        )?;
    }
    match overlay.query_selector(".ph-viewer-dock")? {
        Some(dock) => overlay.insert_before(&words, Some(&dock))?,
        None => overlay.append_child(&words)?,
    };
    CLUE_GESTURES.with(|[double_tap, press, release]| {
        overlay
            .add_event_listener_with_callback("dblclick", double_tap.as_ref().unchecked_ref())?;
        overlay.add_event_listener_with_callback("pointerdown", press.as_ref().unchecked_ref())?;
        overlay.add_event_listener_with_callback("pointerup", release.as_ref().unchecked_ref())
    })?;
    crate::dom::append(screen, &overlay)
}
