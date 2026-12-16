//! Thread-local live-page state, composer target/draft helpers, and shared read projections.

use std::cell::RefCell;

use wasm_bindgen::JsCast;
use web_sys::HtmlInputElement;

use crate::app::state::try_with_app;
use crate::composer::Target;
use crate::pages::screens::{
    NOTE_FIELD_ID, NavHistory, PagesUi, ROOM_LABEL, TALK_FIELD_ID, TableWaits, TalkScrollState,
    speakable_of,
};
use crate::pages::wire::SeatPages;
use crate::phone_kit::draw::nav;
use crate::seat::wire::SeatStt;

/// The line Talk opens with when the player picks a keeper to trade with; theirs to change.
pub(super) const TRADE_LINE: &str = "I'd like to buy or trade with you.";

/// The id of the room's entry in the composer's picker: the line is said to no one in particular.
pub(in crate::app) const ROOM_TARGET: &str = "";

#[derive(Default)]
pub(super) struct Pages {
    pub(super) pages: Option<SeatPages>,
    pub(super) ui: PagesUi,
    /// The newest memory the phone has seen; none until the first answer.
    pub(super) seen: Option<u64>,
    /// Whether the day's show was up at the last answer.
    pub(super) showing: bool,
    /// The pages changed while the player was typing: drawn once they leave the field.
    pub(super) stale: bool,
    /// The seat's talking by voice, as the host last said.
    pub(super) stt: SeatStt,
    /// What the table waits on from the seat, as its view last said.
    pub(super) waits: TableWaits,
    /// The roll the shared screen showed at the last answer, by id: Act shows the seat's last roll
    /// in full only while it is up.
    pub(super) tv_roll: Option<String>,
    /// Bounded in-app navigation history stack across live-play tabs and sub-pages.
    pub(super) nav_history: NavHistory,
    /// True while a Back pop drives `nav::on_action`, preventing the observer from re-pushing it.
    pub(super) nav_popping: bool,
    /// Most recent non-story/non-act page key requested through `live_panels`.
    pub(super) last_other_page: String,
    /// Scroll pinning state for the Talk transcript container.
    pub(super) talk_scroll: TalkScrollState,
    /// Number of story lines last observed so Talk refreshes promptly when new chat arrives.
    pub(super) last_story_lines: usize,
}

thread_local! {
    static PAGES: RefCell<Pages> = RefCell::new(Pages::default());
}

pub(super) fn with_pages<T>(act: impl FnOnce(&mut Pages) -> T) -> T {
    PAGES.with(|pages| act(&mut pages.borrow_mut()))
}

/// The seat's last roll as the shared screen showed it, for the full card on Roll.
pub fn last_roll() -> Option<crate::fixture::RollView> {
    try_with_app(|app| {
        app.seat_play
            .as_ref()
            .and_then(|play| play.act.last_roll.clone())
    })
    .flatten()
}

/// What the table waits on from the seat, as its view last said: for the tab bar's dots and the
/// line on the other pages.
pub fn table_waits() -> TableWaits {
    with_pages(|state| state.waits.clone())
}

/// Whether the seat's pages, as last read, carry paintings (`screens::has_paintings`).
// TODO(DEV-12): test: the More menu lists Paintings with a kept painting or the show up, and omits
// it without.
pub fn has_paintings() -> bool {
    with_pages(|state| {
        state
            .pages
            .as_ref()
            .is_some_and(crate::pages::screens::has_paintings)
    })
}

/// The shops here as cards for the Act page, each opening its page; none before the first answer.
pub fn shop_cards() -> Vec<crate::phone_kit::page::PickCard> {
    with_pages(|state| {
        state
            .pages
            .as_ref()
            .map(crate::pages::screens::shop_cards)
            .unwrap_or_default()
    })
}

/// Whom the player speaks to, for the composer's picker: the room first, then the people here by
/// the names the character has learned. The seat's own character is never one of them.
pub(in crate::app) fn targets() -> Vec<Target> {
    let mut targets = vec![Target {
        id: ROOM_TARGET.to_owned(),
        name: ROOM_LABEL.to_owned(),
    }];
    with_pages(|state| {
        if let Some(pages) = &state.pages {
            targets.extend(speakable_of(pages).into_iter().map(|person| Target {
                id: person.id.clone(),
                name: person.name.clone(),
            }));
        }
    });
    targets
}

/// The seat's talking by voice, as the host last said: its switch, and whether the table writes
/// speech down at all.
pub(in crate::app) fn seat_stt() -> SeatStt {
    with_pages(|state| state.stt)
}

/// Puts the words the host wrote down from the player's recording in the Talk field, after what
/// is there: theirs to read and change before they say it.
pub(in crate::app) fn take_words(text: &str) {
    let current =
        typed(TALK_FIELD_ID).unwrap_or_else(|| with_pages(|state| state.ui.talk_draft.clone()));
    let words = if current.trim().is_empty() {
        text.to_owned()
    } else {
        format!("{} {text}", current.trim_end())
    };
    if let Some(input) = input_of(TALK_FIELD_ID) {
        input.set_value(&words);
    }
    with_pages(|state| {
        state.ui.talk_draft = words;
        state.ui.problem = None;
    });
    repaint();
}

/// The player speaks to `id` on the Talk page (the room's id for no one in particular); the Act
/// composer keeps its own choice. Picking a recipient clears any stale-recipient warning.
pub(in crate::app) fn address(id: &str) {
    let person = Some(id.to_owned()).filter(|id| id != ROOM_TARGET);
    with_pages(|state| {
        let name = person.as_deref().and_then(|target_id| {
            state.pages.as_ref().and_then(|pages| {
                speakable_of(pages)
                    .into_iter()
                    .find(|p| p.id == target_id)
                    .map(|p| p.name.clone())
            })
        });
        state.ui.addressing = person;
        state.ui.addressing_name = name;
        state.ui.problem = None;
    });
    repaint();
}

pub(super) fn input_of(id: &str) -> Option<HtmlInputElement> {
    crate::dom::document()
        .ok()?
        .get_element_by_id(id)?
        .dyn_into::<HtmlInputElement>()
        .ok()
}

/// What the player has typed in the field `id`, when it is on the page.
pub(super) fn typed(id: &str) -> Option<String> {
    input_of(id).map(|input| input.value())
}

/// Whether the player is typing in one of the pages' fields.
fn typing() -> bool {
    let focused = crate::dom::document()
        .ok()
        .and_then(|document| document.active_element())
        .map(|element| element.id());
    focused.is_some_and(|id| id == TALK_FIELD_ID || id == NOTE_FIELD_ID)
}

/// Keeps what the fields hold, then draws the open page again; while the player types, it waits.
pub(super) fn repaint() {
    if typing() {
        with_pages(|state| state.stale = true);
        return;
    }
    with_pages(|state| {
        state.stale = false;
        if let Some(text) = typed(TALK_FIELD_ID) {
            state.ui.talk_draft = text;
        }
        if let Some(text) = typed(NOTE_FIELD_ID) {
            state.ui.note_draft = text;
        }
    });
    nav::refresh();
}

/// Draws the open page again: the Talk page's microphone changed.
pub(in crate::app) fn refresh_talk() {
    repaint();
}

/// Shows on the live pages why the table did not take the last line, or clears it once one was
/// taken.
pub(in crate::app) fn note_problem(problem: Option<String>) {
    let changed = with_pages(|state| {
        let changed = state.ui.problem != problem;
        state.ui.problem = problem;
        changed
    });
    if changed {
        repaint();
    }
}
