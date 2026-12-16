//! The clue board down the left of the shared screen: a small card for each clue found so far, the
//! newest at the top with what was found, the older ones under it, smaller when the board is
//! crowded. A clue that is worked out is marked as resolved.
//!
//! What the board holds and how its notes are laid out is `clues`; the look is the kit's
//! (`kit::clue_board`), and this mounts it. The board is its own piece of the screen
//! (`Part::TvClues`), redrawn only when the board changes. It opens for `CLUE_BOARD_OPEN_MS` when
//! it changes and then folds to a slim strip of pictures under the logo; the fold is the theme's
//! (`.tv-clues.clue-shut`). A redraw keeps the notes that were already on screen still
//! (`carry_over`): only a note that is new fades in.

use std::cell::RefCell;
use std::collections::HashSet;

use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Document, Element};

use crate::clues::{
    BoardState, ClueBoard, Observed, Phase, redrawn_board_classes, shut_board_classes,
};
use crate::dom::{append, element, set_style, text_element};
use crate::fixture::TvScene;
use crate::kit::KitPanels;
use crate::kit::clue_board::KitClues;
use crate::limits::CLUE_BOARD_OPEN_MS;
use crate::page_log::{now_ms, with_log};
use crate::timeline::{EndReason, TimelineKind};
use crate::view::kit::photo;

/// The page's memory of the board between draws, and the timeline record that follows it (its
/// expanded stretch, then its shut one).
#[derive(Default)]
struct Driver {
    state: BoardState,
    record: Option<u64>,
}

thread_local! {
    static DRIVER: RefCell<Driver> = RefCell::new(Driver::default());
    /// Clue id opened locally on the TV by clicking/tapping a collapsed clue chip/icon.
    static LOCAL_OPEN_CLUE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Opens (or toggles closed if already open) the local clue detail popover for `clue_id`.
pub fn toggle_local_clue(clue_id: &str) {
    LOCAL_OPEN_CLUE.with(|cell| {
        let mut open = cell.borrow_mut();
        if open.as_deref() == Some(clue_id) {
            *open = None;
        } else {
            *open = Some(clue_id.to_owned());
        }
    });
}

/// Closes any locally opened TV clue detail popover.
pub fn close_local_clue() {
    LOCAL_OPEN_CLUE.with(|cell| *cell.borrow_mut() = None);
}

fn with_driver<R>(change: impl FnOnce(&mut Driver) -> R) -> R {
    DRIVER.with(|driver| change(&mut driver.borrow_mut()))
}

fn record_id(key: &str, phase: Phase) -> String {
    format!("{key}-{}", phase.suffix())
}

/// Closes the board's open record for `reason`.
fn close_record(driver: &mut Driver, now: u64, reason: EndReason) {
    if let Some(seq) = driver.record.take() {
        with_log(|log| log.close(seq, now, reason));
    }
}

/// Notes the board now drawn: a changed board opens, and its record is opened to match.
fn observe(key: Option<String>) -> (Option<Phase>, u64) {
    let now = now_ms();
    with_driver(|driver| {
        match driver.state.observe(key.clone(), now) {
            Observed::Changed => {
                close_record(driver, now, EndReason::Replaced);
                if let Some(key) = key {
                    driver.record = with_log(|log| {
                        log.open(
                            TimelineKind::Clues,
                            &record_id(&key, Phase::Open),
                            now,
                            Some(CLUE_BOARD_OPEN_MS),
                            None,
                        )
                    });
                }
            }
            Observed::Cleared => close_record(driver, now, EndReason::Removed),
            Observed::Continuing | Observed::Absent => {}
        }
        (driver.state.phase(), driver.state.open_for_ms(now))
    })
}

/// The board of `scene`, or `None` when it has none. A board that has just changed is open and
/// stays so for `CLUE_BOARD_OPEN_MS`; the same board drawn again is as it was left. The kit draws
/// every note whatever the phase: a shut board is the same elements folded by the theme.
pub fn board(document: &Document, scene: &TvScene) -> Result<Option<Element>, JsValue> {
    // The lobby shows no board: the last run's clues stay out of it.
    let clues = scene.clues.as_ref().filter(|_| scene.lobby.is_none());
    let identity = clues.map(ClueBoard::board_identity);
    let (phase, open_for_ms) = observe(identity.clone());
    let (Some(clues), Some(phase)) = (clues, phase) else {
        return Ok(None);
    };
    let layer = crate::kit::draw::panels(
        document,
        &KitPanels {
            clues: Some(KitClues {
                board: clues.clone(),
                open: true,
            }),
            ..KitPanels::default()
        },
        None,
    )?;
    layer.set_attribute(
        "class",
        match phase {
            Phase::Open => "kit tv-clues clue-open",
            Phase::Shut => "kit tv-clues clue-shut",
        },
    )?;
    layer.set_attribute("aria-label", "Clues found")?;
    if let Some(identity) = &identity {
        layer.set_attribute("data-board", identity)?;
    }
    if phase == Phase::Open {
        // The hold is a CSS animation whose end shuts the board (`on_animation_end`); a redraw
        // carries on from where it was instead of starting it again.
        set_style(
            &layer,
            &format!("--clue-hold:{CLUE_BOARD_OPEN_MS}ms;animation-delay:-{open_for_ms}ms;"),
        )?;
    }
    // The kit draws the notes in the order `placed` gives them; each is marked with its clue, so a
    // later draw can tell a note it showed already from a new one.
    let drawn = layer.query_selector_all(".kit-note")?;
    for (index, placed) in (0..drawn.length()).zip(clues.placed()) {
        if let Some(note) = drawn
            .item(index)
            .and_then(|node| node.dyn_into::<Element>().ok())
        {
            note.set_attribute("data-clue-id", &placed.note.id)?;
            note.set_attribute("data-action", &format!("tv-clue:open:{}", placed.note.id))?;
            note.set_attribute("role", "button")?;
            note.set_attribute("tabindex", "0")?;
            note.set_attribute("aria-label", &format!("Inspect clue: {}", placed.note.name))?;
        }
    }
    Ok(Some(layer))
}

/// The clue a phone put up full screen (`shown`, an id on `clues`): its picture fitted whole, its
/// name and what was found of it, over the whole screen until a phone takes it off or the scene
/// moves on. None when no clue is up or the id is no longer on the board.
pub fn shown(
    document: &Document,
    clues: Option<&ClueBoard>,
    shown: Option<&str>,
) -> Result<Option<Element>, JsValue> {
    let local = LOCAL_OPEN_CLUE.with(|cell| cell.borrow().clone());
    let is_local = shown.is_none() && local.is_some();
    let effective = shown.or(local.as_deref());
    let Some(note) = clues.zip(effective).and_then(|(board, id)| board.note(id)) else {
        return Ok(None);
    };
    let layer = element(document, "div", "tv-shown-clue")?;
    layer.set_attribute("role", "dialog")?;
    layer.set_attribute("aria-label", &note.name)?;
    layer.set_attribute("data-clue-id", &note.id)?;
    if is_local {
        layer.set_attribute("data-action", "tv-clue:close")?;
        layer.set_attribute("data-local-clue", "true")?;
    }
    let pictures = note.all_pictures();
    if pictures.len() > 1 {
        let gallery = element(document, "div", "tv-shown-clue-gallery")?;
        if let Some(primary) = photo(
            document,
            "tv-shown-clue-image",
            pictures.first().copied(),
            &note.name,
        )? {
            append(&gallery, &primary)?;
        }
        let strip = element(document, "div", "tv-shown-clue-strip")?;
        for (idx, media) in pictures.iter().enumerate() {
            if let Some(thumb) = photo(
                document,
                "tv-shown-clue-thumb",
                Some(media),
                &format!("{} evidence {}", note.name, idx + 1),
            )? {
                append(&strip, &thumb)?;
            }
        }
        append(&gallery, &strip)?;
        append(&layer, &gallery)?;
    } else if let Some(picture) = photo(
        document,
        "tv-shown-clue-image",
        pictures.first().copied(),
        &note.name,
    )? {
        append(&layer, &picture)?;
    }
    let words = element(document, "div", "tv-shown-clue-words")?;
    append(
        &words,
        &text_element(document, "h2", "tv-shown-clue-name", &note.name)?,
    )?;
    if !note.detail.is_empty() {
        append(
            &words,
            &text_element(document, "p", "tv-shown-clue-detail", &note.detail)?,
        )?;
    }
    if is_local {
        let close = text_element(document, "button", "tv-shown-clue-close", "Close")?;
        close.set_attribute("type", "button")?;
        close.set_attribute("data-action", "tv-clue:close")?;
        close.set_attribute("aria-label", "Close clue details")?;
        append(&words, &close)?;
    }
    append(&layer, &words)?;
    Ok(Some(layer))
}

/// Shuts the board when its hold has run out. Returns whether `target` was the board.
pub fn on_animation_end(target: &Element) -> Result<bool, JsValue> {
    if !crate::dom::class_attribute(target)
        .split_whitespace()
        .any(|name| name == "tv-clues")
        || target.closest(".scene-leaving")?.is_some()
    {
        return Ok(false);
    }
    let now = now_ms();
    let shut = with_driver(|driver| {
        let shut = driver.state.shut();
        if shut {
            close_record(driver, now, EndReason::Ended);
            if let Some(key) = driver.state.key().map(str::to_owned) {
                driver.record = with_log(|log| {
                    log.open(
                        TimelineKind::Clues,
                        &record_id(&key, Phase::Shut),
                        now,
                        None,
                        None,
                    )
                });
            }
        }
        shut
    });
    if shut {
        // Preserve modifiers (`clue-hidden`, `clue-redrawn`) when folding so the strip never
        // flashes visible for a frame before `place_bubbles()` runs.
        let next = shut_board_classes(&crate::dom::class_attribute(target));
        target.set_attribute("class", &next)?;
    }
    Ok(true)
}

/// Settles a draw of the board against the one on screen in `slot`: a note that was already shown
/// is marked settled so it does not fade in again, and any redrawn board keeps its glass still
/// (`clue-redrawn`) and preserves `clue-hidden` instead of flashing or replaying entrance
/// animations.
pub fn carry_over(slot: &Element, built: Option<Element>) -> Result<Option<Element>, JsValue> {
    let Some(root) = &built else {
        return Ok(built);
    };
    if let Some(previous) = slot.query_selector(".tv-clues")? {
        let next = redrawn_board_classes(
            &crate::dom::class_attribute(root),
            &crate::dom::class_attribute(&previous),
        );
        root.set_attribute("class", &next)?;
    }
    let shown = slot.query_selector_all(".kit-note")?;
    if shown.length() == 0 {
        return Ok(built);
    }
    let mut shown_ids = HashSet::with_capacity(shown.length() as usize);
    for index in 0..shown.length() {
        if let Some(id) = shown
            .item(index)
            .and_then(|node| node.dyn_into::<Element>().ok())
            .and_then(|old| old.get_attribute("data-clue-id"))
        {
            shown_ids.insert(id);
        }
    }
    if shown_ids.is_empty() {
        return Ok(built);
    }
    let notes = root.query_selector_all(".kit-note")?;
    for index in 0..notes.length() {
        if let Some(note) = notes
            .item(index)
            .and_then(|node| node.dyn_into::<Element>().ok())
            && let Some(id) = note.get_attribute("data-clue-id")
            && shown_ids.contains(&id)
        {
            note.set_attribute(
                "class",
                &format!("{} clue-settled", crate::dom::class_attribute(&note)),
            )?;
        }
    }
    Ok(built)
}
