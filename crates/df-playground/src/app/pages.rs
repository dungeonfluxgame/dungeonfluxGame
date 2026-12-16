//! A seated phone's live pages in play (`pages`): it asks the host's seat pages route beside each
//! seat view, keeps what the player has open (whom they speak to, the drafts, the Notebook's
//! filter), draws the page the kit's navigation is on (`phone_kit::draw::nav`) and sends the taps.
//!
//! A tap that answers the table (a way on the map, a thing to step up to) is the seat's own
//! suggested card (`seat::screen::SeatTap::Say`), so it takes the Act page's one path; a line from
//! Talk is the seat's line (`seat::say`); a note is the host's to keep. A newly painted study opens
//! on the phone once; the day's show opens the paintings. Nothing here decides a rule.
//!
//! Before play, a seat whose look is locked in builds its hero over the lobby (`pages::build`):
//! the build is begun once as a quick hero, each tap sends a pick, and I'm ready submits it, which
//! is the seat's Ready in the lobby.

use std::cell::RefCell;

use wasm_bindgen::prelude::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::spawn_local;
use web_sys::{Element, HtmlInputElement};

use super::seat::{act, outcome, player_words, refusal_words, seat_call, seat_error, seat_view};
use super::state::try_with_app;
use crate::clues::ClueBoard;
use crate::composer::Target;
use crate::limits::WORK_REQUEST_TIMEOUT_MS;
use crate::media::{MediaKind, media_kind};
use crate::net::{Call, CallError, NetError};
use crate::pages::build::{
    ACCOUNT_FIELD_ID, BACKSTORY_DETAILS_FIELD_ID, BACKSTORY_PROMPT_FIELD_ID,
    BACKSTORY_QUICK_FIELD_ID, BackstoryDraft, BuildBusyAction, BuildInput, BuildPart, BuildTap,
    BuildUi, build_panels,
};
use crate::pages::creation::{
    BuildChoose, BuildPick, BuildState, BuildStep, CreationErrorKind, CreationView,
};
use crate::pages::screens::{
    ClueViewer, GALLERY_PAGE, LookCard, MAP_PAGE, NOTE_FIELD_ID, NOTES_PAGE, NavHistory, PageTap,
    PagesInput, PagesUi, ROOM_LABEL, STORY_PAGE, StoryJournalInput, TALK_FIELD_ID, TALK_PAGE,
    TableWaits, TalkScrollAction, TalkScrollState, WayCard, clue_viewer, new_painting, newest_seq,
    painting_page, panels, speakable_of,
};
use crate::pages::sheet::{RollShown, check_label, roll_of, roll_refusal_words};
use crate::pages::wire::{BagAct, NoteAsk, PagesErrorKind, SeatPages};
use crate::path::{
    PLAY_CREATION, PLAY_CREATION_CHOOSE, PLAY_CREATION_SUBMIT, PLAY_CREATION_SURPRISE,
    PLAY_SEAT_PAGES, PLAY_SEAT_ROLL,
};
use crate::phone_kit::PhonePanels;
use crate::phone_kit::draw::nav;
use crate::phone_kit::nav::page_action;
use crate::seat::screen::SeatTap;
use crate::seat::wire::{
    AskKind, SayKind, SeatAction, SeatActionErrorKind, SeatAsk, SeatCard, SeatCheck, SeatErrorKind,
    SeatOutcome, SeatRoll, SeatRolled, SeatStt, SeatView, TableStage,
};
use crate::speaker_card::{Portrait, portrait_crop};

/// The line Talk opens with when the player picks a keeper to trade with; theirs to change.
const TRADE_LINE: &str = "I'd like to buy or trade with you.";

#[derive(Default)]
struct Pages {
    pages: Option<SeatPages>,
    ui: PagesUi,
    /// The newest memory the phone has seen; none until the first answer.
    seen: Option<u64>,
    /// Whether the day's show was up at the last answer.
    showing: bool,
    /// The pages changed while the player was typing: drawn once they leave the field.
    stale: bool,
    /// The seat's talking by voice, as the host last said.
    stt: SeatStt,
    /// What the table waits on from the seat, as its view last said.
    waits: TableWaits,
    /// The roll the shared screen showed at the last answer, by id: Act shows the seat's last roll
    /// in full only while it is up.
    tv_roll: Option<String>,
    /// Bounded in-app navigation history stack across live-play tabs and sub-pages.
    nav_history: NavHistory,
    /// True while a Back pop drives `nav::on_action`, preventing the observer from re-pushing it.
    nav_popping: bool,
    /// Most recent non-story/non-act page key requested through `live_panels`.
    last_other_page: String,
    /// Scroll pinning state for the Talk transcript container.
    talk_scroll: TalkScrollState,
    /// Number of story lines last observed so Talk refreshes promptly when new chat arrives.
    last_story_lines: usize,
}

thread_local! {
    static PAGES: RefCell<Pages> = RefCell::new(Pages::default());
}

fn with_pages<T>(act: impl FnOnce(&mut Pages) -> T) -> T {
    PAGES.with(|pages| act(&mut pages.borrow_mut()))
}

/// The ways to go of `ask`, when it asks where the hero goes next.
fn ways_of(ask: Option<&SeatAsk>) -> Vec<WayCard> {
    ask.filter(|ask| ask.kind == AskKind::Move)
        .map(|ask| {
            ask.cards
                .iter()
                .enumerate()
                .map(|(index, card)| WayCard {
                    index,
                    label: card.label.clone(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The things to step up to of `ask`, when it asks what the hero looks at closely.
fn looks_of(ask: Option<&SeatAsk>) -> Vec<LookCard> {
    ask.filter(|ask| ask.kind == AskKind::Look)
        .map(|ask| {
            ask.cards
                .iter()
                .enumerate()
                .filter_map(|(index, card)| {
                    card.thing.clone().map(|thing| LookCard { index, thing })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The faces of the people here cut from the room picture the shared screen shows, as its speaker
/// cards cut them: each by the region its scan has for them (`speaker_card::portrait_crop`).
fn faces_of(pages: &crate::pages::wire::SeatPages) -> Vec<(String, Portrait)> {
    try_with_app(|app| {
        let Some(Ok(fixture)) = app.shown.as_deref() else {
            return Vec::new();
        };
        let Some(layout) = fixture.tv.cast_layout() else {
            return Vec::new();
        };
        let picture = layout.picture();
        if media_kind(&picture.name) != Some(MediaKind::Image) {
            return Vec::new();
        }
        speakable_of(pages)
            .into_iter()
            .filter_map(|person| {
                let region = layout.region(&person.id)?;
                Some((
                    person.id.clone(),
                    Portrait {
                        media: picture.name.clone(),
                        crop: portrait_crop(region, picture),
                    },
                ))
            })
            .collect()
    })
    .unwrap_or_default()
}

/// The clue board the shared screen shows now, and the clue it shows full screen, by id.
fn table_clues() -> (Option<ClueBoard>, Option<String>) {
    try_with_app(|app| match app.shown.as_deref() {
        Some(Ok(fixture)) => (fixture.tv.clues.clone(), fixture.tv.shown_clue.clone()),
        _ => (None, None),
    })
    .unwrap_or_default()
}

/// Resolves a character's display name, portrait media, and optional room-plate face crop from
/// the live seat state for attributions (Wait strip, Act prompts, `"To"` target chip).
pub(crate) fn resolve_live_portrait(
    needle: &str,
) -> Option<(String, String, Option<crate::speaker_card::PortraitCrop>)> {
    let view = seat_view()?;
    with_pages(|state| {
        let pages = state.pages.as_ref();
        if let Some(pages) = pages {
            let faces = faces_of(pages);
            let lower = needle.to_ascii_lowercase();
            for person in crate::pages::screens::speakable_of(pages) {
                let lower_name = person.name.to_ascii_lowercase();
                let first_match = lower_name
                    .split_whitespace()
                    .next()
                    .is_some_and(|first| first.len() >= 4 && lower.contains(first));
                let matches = person.id.eq_ignore_ascii_case(needle)
                    || person.name.eq_ignore_ascii_case(needle)
                    || lower.contains(&lower_name)
                    || first_match;
                if matches {
                    if let Some((_, face)) = faces.iter().find(|(id, _)| *id == person.id) {
                        return Some((person.name.clone(), face.media.clone(), Some(face.crop)));
                    }
                    if let Some(portrait) = person.portrait.as_deref() {
                        return Some((person.name.clone(), portrait.to_owned(), None));
                    }
                }
            }
        }
        crate::pages::screens::resolve_character_portrait(&view, pages, needle)
            .map(|(name, media)| (name, media, None))
    })
}

/// Resolves the caller portrait for an active called check (from the current prompt/ask context,
/// falling back to `None` so callers render the Storyteller emblem).
pub(crate) fn resolve_called_check_caller()
-> Option<(String, String, Option<crate::speaker_card::PortraitCrop>)> {
    let view = seat_view()?;
    let prompt = view.ask.as_ref().map(|ask| ask.prompt.as_str())?;
    resolve_live_portrait(prompt)
}

/// The spoiler-free Adventure Journal panels for the live Story tab, built from the latest
/// `SeatView` and `SeatPages`.
pub fn story_journal_panels() -> Option<PhonePanels> {
    let view = seat_view()?;
    view.story.as_ref()?;
    Some(with_pages(|state| {
        let mut panels = crate::pages::screens::story_journal_panels_for(
            &StoryJournalInput {
                view: &view,
                pages: state.pages.as_ref(),
            },
            state.ui.story_segment,
        );
        // Enrich any Story feed line missing a standalone portrait with its room-plate face crop.
        if let Some(pages) = state.pages.as_ref() {
            let faces = faces_of(pages);
            for block in &mut panels.blocks {
                if let crate::phone_kit::page::Block::Feed { lines } = block {
                    for line in lines {
                        if line.portrait.is_none()
                            && line.voice != crate::lobby::model::BubbleTone::Narrator
                            && let Some((_, media, crop)) =
                                resolve_face_in_pages(pages, &faces, &line.speaker)
                        {
                            line.portrait = Some(media);
                            line.crop = crop;
                        }
                    }
                }
            }
        }
        panels
    }))
}

fn resolve_face_in_pages(
    pages: &SeatPages,
    faces: &[(String, crate::speaker_card::Portrait)],
    speaker: &str,
) -> Option<(String, String, Option<crate::speaker_card::PortraitCrop>)> {
    for person in crate::pages::screens::speakable_of(pages) {
        if person.id.eq_ignore_ascii_case(speaker) || person.name.eq_ignore_ascii_case(speaker) {
            if let Some((_, face)) = faces.iter().find(|(id, _)| *id == person.id) {
                return Some((person.name.clone(), face.media.clone(), Some(face.crop)));
            }
            if let Some(portrait) = person.portrait.as_deref() {
                return Some((person.name.clone(), portrait.to_owned(), None));
            }
        }
    }
    None
}

/// Whether the live phone currently has a pushed sub-page or full-screen overlay to step back
/// from. Peer tab roots never show Back in the header so identity geometry never shifts sideways.
pub(crate) fn can_go_back() -> bool {
    with_pages(|state| {
        state.ui.clue.is_some()
            || (!crate::pages::screens::is_tab_root(state.nav_history.current())
                && state.nav_history.can_go_back())
    })
}

/// Pops one live-play overlay or bounded navigation history entry, returning `true` if handled.
pub(crate) fn pop_back() -> bool {
    let closed_clue = with_pages(|state| {
        if state.ui.clue.is_some() {
            state.ui.clue = None;
            state.ui.problem = None;
            true
        } else {
            false
        }
    });
    if closed_clue {
        repaint();
        return true;
    }
    let previous = with_pages(|state| {
        let target = state.nav_history.pop()?;
        state.nav_popping = true;
        Some(target)
    });
    if let Some(target) = previous {
        nav::on_action(&page_action(&target));
        return true;
    }
    nav::close_more();
    false
}

/// Refreshes the open live page when `SeatView::story.lines` updates while Talk or Notes is open.
pub(crate) fn on_story_updated() {
    let line_count = seat_view()
        .and_then(|view| view.story)
        .map_or(0, |story| story.lines.len());
    let should_repaint = with_pages(|state| {
        let lines_changed = state.last_story_lines != line_count;
        state.last_story_lines = line_count;
        let current = state.nav_history.current();
        lines_changed && (current == TALK_PAGE || current == NOTES_PAGE)
    });
    if should_repaint {
        repaint();
    }
}

/// The panels of the live page `page` from the last answer and the seat's view, or `None` when it
/// is not a live page or nothing has come yet.
pub fn live_panels(page: &str) -> Option<PhonePanels> {
    with_pages(|state| state.last_other_page = page.to_owned());
    if page == crate::pages::screens::CREDITS_PAGE {
        return Some(crate::pages::screens::credits_page());
    }
    let view: SeatView = seat_view()?;
    let story = view.story.as_ref()?;
    let mic = super::voice::talk_mic(seat_stt());
    let (clues, on_table) = table_clues();
    with_pages(|state| {
        let pages = state.pages.as_ref()?;
        let ask = view.ask.as_ref();
        let (ways, looks) = (ways_of(ask), looks_of(ask));
        let mut result = panels(
            page,
            &PagesInput {
                pages,
                hero: &story.hero,
                lines: &story.lines,
                faces: &faces_of(pages),
                ways: &ways,
                looks: &looks,
                talk_waiting: view.talk_waiting,
                mic,
                called: view.pending_roll.as_deref(),
                clues: clues.as_ref(),
                on_table: on_table.as_deref(),
                ui: &state.ui,
            },
        )?;
        // Seat portraits fill gaps in the Talk thread when the sheet pack is empty.
        if let Some(talk) = result.talk.as_mut() {
            for line in &mut talk.thread {
                if line.portrait.is_none()
                    && line.voice != crate::lobby::model::BubbleTone::Narrator
                    && let Some((_, media)) = crate::pages::screens::resolve_character_portrait(
                        &view,
                        Some(pages),
                        &line.speaker,
                    )
                {
                    line.portrait = Some(media);
                }
            }
        }
        Some(result)
    })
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
            super::look::on_double_tap(&event);
        }),
        Closure::new(|event: web_sys::Event| super::look::on_press(&event)),
        Closure::new(|event: web_sys::Event| {
            super::look::on_release(&event);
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
    apply_talk_scroll(&sample, &thread, action);
    if let Some(window) = web_sys::window() {
        let sample_next = sample.clone();
        let thread_next = thread.clone();
        let deferred = Closure::once_into_js(move || {
            apply_talk_scroll(&sample_next, &thread_next, action);
        });
        let _ = window.request_animation_frame(deferred.unchecked_ref());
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
    super::seat::sync_browser_history_guard(show_back);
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

/// Shows the clue `clue` on the shared screen, or takes the shown one off it (`None`), as the
/// seat; a refusal is shown in the viewer and on the Clues page.
async fn send_clue(clue: Option<String>) {
    let action = match clue {
        Some(clue) => SeatAction::ShowClue { said: 0, clue },
        None => SeatAction::CloseClue { said: 0 },
    };
    let problem = problem_of(act(action, None).await);
    with_pages(|state| state.ui.problem = problem);
    repaint();
}

/// The player's words for why the table did not take an action, or none when it did.
fn problem_of(answer: Result<SeatOutcome, CallError<SeatActionErrorKind>>) -> Option<String> {
    match answer {
        Ok(_) => None,
        // The rules' own reason a cast was refused.
        Err(CallError::Refused(rejection)) => Some(match rejection.kind {
            Some(SeatActionErrorKind::Cast(kind)) => kind.player_words().to_owned(),
            kind => pages_words(kind.map(SeatActionErrorKind::pages)),
        }),
        Err(_) => Some("The table could not be reached. Try again.".to_owned()),
    }
}

/// Casts the spell `spell` at `level`, as a ritual when `as_ritual`, as the seat: the host checks
/// the spell and the slot, spends it and hands the cast to the dungeon master, which may take a
/// while. A refusal is shown on the Hero page; the slots left follow from the next answer.
async fn send_cast(spell: String, level: u8, as_ritual: bool, source: String) {
    let action = SeatAction::Cast {
        said: 0,
        spell,
        level,
        as_ritual,
        source: Some(source),
    };
    let problem = problem_of(act(action, Some(WORK_REQUEST_TIMEOUT_MS)).await);
    with_pages(|state| state.ui.problem = problem);
    poll().await;
    repaint();
}

/// Buys `qty` of `item` at the shop `shop`, as the seat: the host moves the coins and the goods
/// together or not at all, and refuses with a reason (no room, past the capacity, short of coin).
/// The refusal shows on the shop's page; the purse and the load follow from the next answer.
async fn send_buy(shop: String, item: String, qty: u32) {
    let action = SeatAction::Buy {
        said: 0,
        shop,
        item,
        qty,
    };
    let problem = problem_of(act(action, None).await);
    with_pages(|state| state.ui.problem = problem);
    poll().await;
    repaint();
}

/// Submits a Living Atlas travel request to `place_id` (`SeatAction::Travel`).
async fn send_travel(place_id: String) {
    let action = SeatAction::Travel { said: 0, place_id };
    let problem = problem_of(act(action, None).await);
    with_pages(|state| {
        if problem.is_none() {
            state.ui.selected_place = None;
            state.ui.refused = None;
        }
        state.ui.problem = problem;
    });
    poll().await;
    repaint();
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

/// The id of the room's entry in the composer's picker: the line is said to no one in particular.
pub(super) const ROOM_TARGET: &str = "";

/// Whom the player speaks to, for the composer's picker: the room first, then the people here by
/// the names the character has learned. The seat's own character is never one of them.
pub(super) fn targets() -> Vec<Target> {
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
pub(super) fn seat_stt() -> SeatStt {
    with_pages(|state| state.stt)
}

/// Puts the words the host wrote down from the player's recording in the Talk field, after what
/// is there: theirs to read and change before they say it.
pub(super) fn take_words(text: &str) {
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
pub(super) fn address(id: &str) {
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

fn input_of(id: &str) -> Option<HtmlInputElement> {
    crate::dom::document()
        .ok()?
        .get_element_by_id(id)?
        .dyn_into::<HtmlInputElement>()
        .ok()
}

/// What the player has typed in the field `id`, when it is on the page.
fn typed(id: &str) -> Option<String> {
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
fn repaint() {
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

/// Asks the host for the seat's pages once, beside the seat's view, and draws them when they
/// changed. A new painting opens on the phone; the start of the show opens the paintings.
pub(super) async fn poll() {
    let pages = match seat_call::<SeatPages, PagesErrorKind>(Call::get(PLAY_SEAT_PAGES)).await {
        Ok(pages) => pages,
        // A refusal is the seat's (it plays no character yet): there is nothing to show.
        Err(_) => return,
    };
    let view = seat_view();
    let stt = view.as_ref().map(|view| view.stt).unwrap_or_default();
    let waits = view.as_ref().map(TableWaits::of).unwrap_or_default();
    let story_lines = view
        .as_ref()
        .and_then(|view| view.story.as_deref())
        .map_or(0, |story| story.lines.len());
    let (changed, pages_changed, open, stale, shops_changed) = with_pages(|state| {
        let pages_changed = state.pages.as_ref() != Some(&pages);
        let lines_changed = state.last_story_lines != story_lines;
        let changed = pages_changed || state.stt != stt || state.waits != waits || lines_changed;
        state.last_story_lines = story_lines;
        state.waits = waits;
        let shops_changed = state
            .pages
            .as_ref()
            .is_none_or(|known| known.shops != pages.shops);
        state.stt = stt;
        let mut open = None;
        if let Some(seen) = state.seen
            && let Some(painting) = new_painting(&pages, seen)
        {
            open = Some(painting_page(&painting.id));
        }
        if pages.show && !state.showing {
            open = Some(GALLERY_PAGE.to_owned());
        }
        state.seen = Some(newest_seq(&pages));
        state.showing = pages.show;
        if let Some(target_id) = state.ui.addressing.as_deref()
            && let Some(person) = speakable_of(&pages)
                .into_iter()
                .find(|p| p.id == target_id)
        {
            state.ui.addressing_name = Some(person.name.clone());
        }
        state.pages = Some(pages);
        (changed, pages_changed, open, state.stale, shops_changed)
    });
    if changed {
        super::voice::refresh();
    }
    if pages_changed {
        super::page::redraw_part(crate::draw_plan::Part::PhoneNarration);
    }
    // Act shows the seat's last roll in full only while the shared screen shows it.
    let tv_roll = try_with_app(|app| match app.shown.as_deref() {
        Some(Ok(fixture)) => fixture.tv.roll.as_ref().map(|shown| shown.view.id.clone()),
        _ => None,
    })
    .flatten();
    let roll_moved = with_pages(|state| {
        let moved = state.tv_roll != tv_roll;
        state.tv_roll = tv_roll;
        moved
    });
    // Act offers the shops here.
    if shops_changed || roll_moved {
        super::page::redraw_part(crate::draw_plan::Part::PhoneChoices);
    }
    match open {
        Some(page) => {
            nav::on_action(&page_action(&page));
        }
        None if changed || stale => repaint(),
        None => {}
    }
}

/// The player's words for a refusal of a pages route of kind `kind`: the seat's own refusals read
/// as the seat routes' do.
fn pages_words(kind: Option<PagesErrorKind>) -> String {
    match kind {
        Some(kind) => kind.player_words().to_owned(),
        None => refusal_words(None),
    }
}

/// Sends what the hands do with a thing the hero carries, then asks again so the bag shows it.
/// Giving and selling go to the one the player speaks to; with nobody, nothing is sent.
async fn send_bag(bag: impl FnOnce(Option<String>) -> Option<BagAct>) {
    let to = with_pages(|state| state.ui.addressing.clone());
    let Some(bag) = bag(to) else {
        return;
    };
    let problem = match act(SeatAction::Bag { said: 0, bag }, None).await {
        Ok(_) => None,
        Err(CallError::Refused(rejection)) => {
            Some(pages_words(rejection.kind.map(SeatActionErrorKind::pages)))
        }
        Err(_) => Some("The table could not be reached. Try again.".to_owned()),
    };
    with_pages(|state| state.ui.problem = problem);
    poll().await;
    repaint();
}

/// Keeps a note and asks again, so it shows at once.
async fn send_note(note: NoteAsk) -> bool {
    let kept = match act(SeatAction::Note { said: 0, note }, None).await {
        Ok(_) => {
            with_pages(|state| state.ui.problem = None);
            true
        }
        Err(CallError::Refused(rejection)) => {
            let message = pages_words(rejection.kind.map(SeatActionErrorKind::pages));
            with_pages(|state| state.ui.problem = Some(message));
            false
        }
        Err(_) => false,
    };
    poll().await;
    repaint();
    kept
}

async fn on_tap(tap: PageTap) {
    match tap {
        PageTap::Say(index) => {
            super::seat::dispatch(&SeatTap::Say(index).action());
        }
        PageTap::Address(person) => {
            address(person.as_deref().unwrap_or(ROOM_TARGET));
            super::voice::refresh();
        }
        PageTap::Send => {
            let line = typed(TALK_FIELD_ID).unwrap_or_default();
            let to = with_pages(|state| state.ui.addressing.clone());
            // A Talk line is a turn of its own, never the answer to what the table asks.
            let said = super::seat::say(&line, to, SayKind::Talk, None).await;
            let taken = said.is_ok();
            with_pages(|state| match said {
                Ok(()) => {
                    state.ui.talk_draft.clear();
                    state.ui.problem = None;
                    state.talk_scroll.pin_to_bottom();
                }
                Err(error) => {
                    state.ui.talk_draft = line;
                    state.ui.problem = Some(player_words(&error));
                }
            });
            if let Some(input) = input_of(TALK_FIELD_ID) {
                // A line the host took leaves the field; a refused one stays to send again.
                if taken {
                    input.set_value("");
                }
                input.blur().ok();
            }
            repaint();
        }
        PageTap::Filter(filter) => {
            with_pages(|state| state.ui.filter = filter);
            repaint();
        }
        PageTap::Write => {
            let text = typed(NOTE_FIELD_ID).unwrap_or_default();
            if let Some(input) = input_of(NOTE_FIELD_ID) {
                input.blur().ok();
            }
            if send_note(NoteAsk::Write { text }).await {
                with_pages(|state| state.ui.note_draft.clear());
                repaint();
            }
        }
        PageTap::Snap => {
            send_note(NoteAsk::Snap).await;
        }
        PageTap::Keep(line) => {
            send_note(NoteAsk::Keep { line }).await;
        }
        PageTap::Refused(place) => {
            let reason = with_pages(|state| {
                state
                    .pages
                    .as_ref()?
                    .places
                    .iter()
                    .find(|known| known.id == place)?
                    .refused
                    .clone()
            });
            with_pages(|state| state.ui.refused = reason);
            repaint();
        }
        PageTap::SelectPlace(place_id) => {
            with_pages(|state| {
                state.ui.selected_place = Some(place_id);
                state.ui.refused = None;
                state.ui.problem = None;
            });
            repaint();
        }
        PageTap::Travel(place_id) => send_travel(place_id).await,
        PageTap::Trade(keeper) => {
            with_pages(|state| {
                let name = state.pages.as_ref().and_then(|pages| {
                    speakable_of(pages)
                        .into_iter()
                        .find(|p| p.id == keeper)
                        .map(|p| p.name.clone())
                });
                state.ui.addressing = Some(keeper);
                state.ui.addressing_name = name;
                state.ui.talk_draft = TRADE_LINE.to_owned();
                state.ui.problem = None;
            });
            nav::on_action(&page_action(TALK_PAGE));
        }
        PageTap::Use(item) => send_bag(|_| Some(BagAct::Use { item })).await,
        PageTap::Drop(item) => send_bag(|_| Some(BagAct::Drop { item })).await,
        PageTap::Give(item) => send_bag(|to| to.map(|to| BagAct::Give { item, to })).await,
        PageTap::Sell(item) => send_bag(|to| to.map(|to| BagAct::Sell { item, to })).await,
        PageTap::Mic => super::voice::talk_mic_pressed(),
        PageTap::MicCancel => {
            let _ = super::voice::on_action("mic-cancel");
        }
        PageTap::Speaking(on) => turn_voice(on).await,
        PageTap::Clue(id) => {
            with_pages(|state| {
                state.ui.clue = Some(id);
                state.ui.problem = None;
            });
            repaint();
        }
        PageTap::CloseClue => {
            with_pages(|state| {
                state.ui.clue = None;
                state.ui.problem = None;
            });
            repaint();
        }
        PageTap::ShowClue(id) => send_clue(Some(id)).await,
        PageTap::TakeClueOff => send_clue(None).await,
        PageTap::NavBack => {
            let _ = pop_back();
        }
        PageTap::TalkWith(person) => {
            with_pages(|state| {
                let name = state.pages.as_ref().and_then(|pages| {
                    speakable_of(pages)
                        .into_iter()
                        .find(|p| p.id == person)
                        .map(|p| p.name.clone())
                });
                state.ui.addressing = Some(person);
                state.ui.addressing_name = name;
                state.ui.problem = None;
            });
            nav::on_action(&page_action(TALK_PAGE));
        }
        PageTap::OpenPlace(place_id) => {
            with_pages(|state| {
                state.ui.selected_place = Some(place_id);
                state.ui.refused = None;
                state.ui.problem = None;
            });
            nav::on_action(&page_action(MAP_PAGE));
        }
        PageTap::StorySegment(segment) => {
            with_pages(|state| state.ui.story_segment = segment);
            if let Err(error) = crate::view::phone::repaint_story_journal() {
                super::state::log_error(
                    crate::timeline::ErrorSource::Draw,
                    &crate::dom::js_message(&error),
                );
            }
            repaint();
        }
        PageTap::Cast {
            spell,
            level,
            ritual,
            source,
        } => send_cast(spell, level, ritual, source).await,
        PageTap::Buy { shop, item, qty } => send_buy(shop, item, qty).await,
    }
}

/// Turns the seat's talking by voice on or off; off ends a recording not written down yet.
async fn turn_voice(on: bool) {
    if !on {
        super::voice::on_action("mic-cancel");
    }
    let answer = act(SeatAction::Voice { said: 0, on }, None).await;
    let voice = outcome(answer, |done| match done {
        SeatOutcome::Voice { stt } => Some(stt),
        _ => None,
    });
    let problem = match voice {
        Ok(stt) => {
            with_pages(|state| state.stt = stt);
            None
        }
        Err(error @ CallError::Refused(_)) => Some(player_words(&seat_error(error))),
        Err(_) => Some("The table could not be reached. Try again.".to_owned()),
    };
    with_pages(|state| state.ui.problem = problem);
    super::voice::refresh();
    repaint();
}

/// Draws the open page again: the Talk page's microphone changed.
pub(super) fn refresh_talk() {
    repaint();
}

/// Shows on the live pages why the table did not take the last line, or clears it once one was
/// taken.
pub(super) fn note_problem(problem: Option<String>) {
    let changed = with_pages(|state| {
        let changed = state.ui.problem != problem;
        state.ui.problem = problem;
        changed
    });
    if changed {
        repaint();
    }
}

/// Takes a tap on a live page or the hero build; whether it was one.
pub(super) fn dispatch(action: &str) -> bool {
    if let Some(tap) = BuildTap::from_action(action) {
        spawn_local(on_build_tap(tap));
        return true;
    }
    if let Some(check) = roll_of(action) {
        spawn_local(send_roll(check));
        return true;
    }
    let Some(tap) = PageTap::from_action(action) else {
        return false;
    };
    if let PageTap::Say(_) = tap {
        with_pages(|state| state.ui.refused = None);
    }
    spawn_local(on_tap(tap));
    true
}

/// The seat's hero build after Lock in (`pages::build`): its last answer, what the phone has open,
/// monotonic mutation epoch, in-flight request count, and whether a poll updated while typing.
#[derive(Default)]
struct Build {
    view: Option<CreationView>,
    ui: BuildUi,
    asked_to_begin: bool,
    /// Monotonic counter bumped on every local mutation or hero reset so stale poll responses
    /// never overwrite fresher server replies.
    epoch: u64,
    /// Number of build requests currently in flight; `ui.busy` is derived from `in_flight > 0`.
    in_flight: u32,
    /// A background poll updated `view` while the player was focused inside a build text field.
    stale: bool,
}

thread_local! {
    static BUILD: RefCell<Build> = RefCell::new(Build::default());
}

fn with_build<T>(act: impl FnOnce(&mut Build) -> T) -> T {
    BUILD.with(|build| act(&mut build.borrow_mut()))
}

/// The attribute the build's screen carries, so a redraw knows whether it is the one on the layer.
const BUILD_MARK: &str = "data-build";

/// Whether the player is currently focused inside one of the build screen's text fields.
fn typing_in_build() -> bool {
    let focused = crate::dom::document()
        .ok()
        .and_then(|document| document.active_element())
        .map(|element| element.id());
    focused.is_some_and(|id| {
        matches!(
            id.as_str(),
            BACKSTORY_PROMPT_FIELD_ID
                | BACKSTORY_QUICK_FIELD_ID
                | BACKSTORY_DETAILS_FIELD_ID
                | ACCOUNT_FIELD_ID
        )
    })
}

/// Captures any live text currently typed into the backstory fields into `build.ui.backstory_draft`
/// so a redraw never discards unsaved typing.
fn snapshot_backstory_fields(build: &mut Build) {
    if build.ui.part != Some(BuildPart::Backstory) {
        return;
    }
    if let Some(prompt) = read_field_opt(BACKSTORY_PROMPT_FIELD_ID) {
        build.ui.backstory_draft.prompt = prompt;
    }
    let server_quick = build
        .view
        .as_ref()
        .map(|view| view.backstory.quick.as_str())
        .unwrap_or("");
    if let Some(quick) = read_field_opt(BACKSTORY_QUICK_FIELD_ID)
        && (quick != server_quick || build.ui.backstory_draft.quick.is_some())
    {
        build.ui.backstory_draft.quick = Some(quick);
    }
    let server_details = build
        .view
        .as_ref()
        .map(|view| view.backstory.details.as_str())
        .unwrap_or("");
    if let Some(details) = read_field_opt(BACKSTORY_DETAILS_FIELD_ID)
        && (details != server_details || build.ui.backstory_draft.details.is_some())
    {
        build.ui.backstory_draft.details = Some(details);
    }
}

/// Whether the seat builds a hero: its look is locked in, it plays no character, and the table
/// still gathers in the lobby.
pub(super) fn may_build(seat: &SeatCard, view: &SeatView) -> bool {
    seat.hero_locked
        && seat.plays.is_none()
        && view.story.is_none()
        && view.stage == TableStage::Gathering
}

/// Whether the build shows over the lobby now: it may build and its build is not submitted.
pub(super) fn shows_build(seat: &SeatCard, view: &SeatView) -> bool {
    may_build(seat, view)
        && with_build(|build| {
            build
                .view
                .as_ref()
                .is_none_or(|view| view.state != BuildState::Ready)
        })
}

/// Whether the build screen is still waiting for its initial `CreationView` ("Getting your hero
/// ready") with no error shown.
pub(super) fn build_loading() -> bool {
    with_build(|build| build.view.is_none() && build.ui.problem.is_none())
}

/// Clears cached hero-build state when entering the look studio or switching heroes so stale build
/// data from another hero can never linger or suppress `shows_build`.
pub(super) fn reset_build() {
    with_build(|build| {
        build.epoch = build.epoch.wrapping_add(1);
        build.in_flight = 0;
        build.asked_to_begin = false;
        build.stale = false;
        build.view = None;
        build.ui = BuildUi::default();
    });
    LAST_BUILD.with(|last| *last.borrow_mut() = None);
}

/// The header `← Back` action while the Hero Build screen is up: returns from a part editor to
/// the build review sheet, or from the review sheet back to the hero picker.
pub(super) fn build_back_action() -> String {
    if with_build(|build| build.ui.part.is_some()) {
        BuildTap::Open(None).action()
    } else {
        BuildTap::SwitchHero.action()
    }
}

/// Steps back one level inside the Hero Build screen (used by the OS Back `popstate` handler).
pub(super) fn pop_build_back() -> bool {
    let in_part = with_build(|build| build.ui.part.is_some());
    if in_part {
        spawn_local(on_build_tap(BuildTap::Open(None)));
    } else {
        spawn_local(on_build_tap(BuildTap::SwitchHero));
    }
    true
}

/// Draws the build into `layer`, over the room's picture `scene`, unless the same screen is up.
pub(super) fn draw_build(layer: &Element, scene: Option<&str>) -> Result<(), JsValue> {
    let shown = layer.query_selector(&format!("[{BUILD_MARK}]"))?;
    let (panels, current_part, dock_problem) = with_build(|build| {
        if shown.is_some() {
            snapshot_backstory_fields(build);
        }
        build.stale = false;
        let panels = build_panels(&BuildInput {
            view: build.view.as_ref(),
            ui: &build.ui,
            scene,
        });
        (panels, build.ui.part, build.ui.problem.clone())
    });
    if shown.is_some() && LAST_BUILD.with(|last| last.borrow().as_ref() == Some(&panels)) {
        return Ok(());
    }
    let same_part = LAST_BUILD_PART.with(|last| last.replace(current_part) == current_part);
    let document = crate::dom::document()?;
    let focused_id = document
        .active_element()
        .filter(|active| layer.contains(Some(active)))
        .map(|active| active.id())
        .filter(|id| !id.is_empty());
    let scrolled = layer
        .query_selector(".ph-body")?
        .filter(|_| shown.is_some() && same_part)
        .map(|body| body.scroll_top());
    let screen = crate::phone_kit::draw::docked_screen(&document, &panels, "")?;
    if let Some(problem) = dock_problem.as_deref().filter(|t| !t.trim().is_empty())
        && let Some(dock) = screen.query_selector(".ph-dock")?
    {
        let banner = crate::dom::text_element(
            &document,
            "div",
            "ph-notice ph-notice-warn ph-dock-notice",
            problem,
        )?;
        banner.set_attribute("role", "alert")?;
        let first = dock.first_child();
        let _ = dock.insert_before(&banner, first.as_ref());
    }
    screen.set_attribute(BUILD_MARK, "")?;
    crate::dom::clear(layer);
    crate::dom::append(layer, &screen)?;
    if let (Some(top), Some(body)) = (scrolled, layer.query_selector(".ph-body")?) {
        body.set_scroll_top(top);
    }
    if let Some(id) = focused_id
        && let Some(element) = document.get_element_by_id(&id)
        && let Ok(focus_fn) = js_sys::Reflect::get(&element, &JsValue::from_str("focus"))
        && let Ok(func) = focus_fn.dyn_into::<js_sys::Function>()
    {
        let opts = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&opts, &JsValue::from_str("preventScroll"), &JsValue::TRUE);
        let _ = func.call1(&element, &opts);
    }
    LAST_BUILD.with(|last| *last.borrow_mut() = Some(panels));
    Ok(())
}

thread_local! {
    /// The build screen last drawn.
    static LAST_BUILD: RefCell<Option<PhonePanels>> = const { RefCell::new(None) };
    /// The last drawn `BuildPart` so scroll position is preserved across toggles on the same part.
    static LAST_BUILD_PART: std::cell::Cell<Option<crate::pages::build::BuildPart>> =
        const { std::cell::Cell::new(None) };
}

/// Begins a guarded build mutation, bumping the epoch and marking `busy`; returns `false` if
/// another build mutation is already in flight so rapid taps never race.
fn begin_build_request(action: BuildBusyAction) -> bool {
    let started = with_build(|build| {
        if build.in_flight > 0 {
            return false;
        }
        snapshot_backstory_fields(build);
        build.epoch = build.epoch.wrapping_add(1);
        build.in_flight = 1;
        build.ui.busy = true;
        build.ui.busy_action = Some(action);
        build.ui.problem = None;
        build.ui.notice = None;
        true
    });
    if started {
        super::seat::redraw();
    }
    started
}

/// Finishes an in-flight build mutation, guaranteeing `in_flight` and `busy` always reset.
fn finish_build_request(build: &mut Build) {
    build.in_flight = build.in_flight.saturating_sub(1);
    build.ui.busy = build.in_flight > 0;
    if !build.ui.busy {
        build.ui.busy_action = None;
    }
}

/// Keeps a creation route's answer, or why it was refused; draws the join layer again.
fn settle_build(
    answer: Result<CreationView, CallError<CreationErrorKind>>,
    on_success: impl FnOnce(&mut Build),
) {
    let problem = match answer {
        Ok(view) => {
            with_build(|build| {
                build.view = Some(view);
                on_success(build);
            });
            None
        }
        // A refused pick says which pick and why, in the rules' own sentence.
        Err(CallError::Refused(rejection)) => Some(match rejection.kind {
            Some(CreationErrorKind::PickRefused) if !rejection.message.is_empty() => {
                rejection.message
            }
            kind => kind
                .map_or("The table did not take that. Try again.", |kind| {
                    kind.words()
                })
                .to_owned(),
        }),
        Err(_) => Some("The table could not be reached. Try again.".to_owned()),
    };
    with_build(|build| {
        build.ui.problem = problem;
        if build.ui.problem.is_some() {
            build.ui.notice = None;
        }
        finish_build_request(build);
    });
    LAST_BUILD.with(|last| *last.borrow_mut() = None);
    super::seat::redraw();
}

/// Asks the host for the seat's build beside its view, and begins it once (a quick hero, every
/// slot chosen at random) when it has not begun.
pub(super) async fn poll_build() {
    let Some(start_epoch) = with_build(|build| (build.in_flight == 0).then_some(build.epoch))
    else {
        return;
    };
    let answer = seat_call::<CreationView, CreationErrorKind>(Call::get(PLAY_CREATION)).await;
    let view = match answer {
        Ok(view) => view,
        // A saved hero the table can no longer read says so, instead of a build that never loads.
        Err(CallError::Refused(rejection)) => {
            if rejection.kind == Some(CreationErrorKind::CatalogChanged) {
                with_build(|build| {
                    build.ui.problem = Some(CreationErrorKind::CatalogChanged.words().to_owned());
                });
                super::seat::redraw();
            }
            return;
        }
        Err(_) => return,
    };
    // Discard stale poll responses if any local mutation started or finished while we awaited.
    let still_current = with_build(|build| build.epoch == start_epoch && build.in_flight == 0);
    if !still_current {
        return;
    }
    // A build that has begun lets the next one begin too: after a change of hero, or at the next
    // start, the host shows the seat's build as not begun again.
    if view.hero.is_some() {
        with_build(|build| build.asked_to_begin = false);
    }
    let begin = view.hero.is_none() && !with_build(|build| build.asked_to_begin);
    let (changed, stale) = with_build(|build| {
        let changed = build.view.as_ref() != Some(&view);
        build.view = Some(view);
        (changed, build.stale)
    });
    if begin {
        if !begin_build_request(BuildBusyAction::Other) {
            return;
        }
        with_build(|build| build.asked_to_begin = true);
        let request = Call::post(PLAY_CREATION_CHOOSE, &BuildChoose::default());
        let answer = seat_call(request).await;
        if answer.is_err() {
            // Asked again at the next poll.
            with_build(|build| build.asked_to_begin = false);
        }
        settle_build(answer, |_| {});
        return;
    }
    if changed || stale {
        if typing_in_build() {
            with_build(|build| build.stale = true);
        } else {
            super::seat::redraw();
        }
    }
}

async fn on_build_tap(tap: BuildTap) {
    match tap {
        BuildTap::Open(part) => {
            with_build(|build| {
                // Preserve unsaved backstory drafts across Back & reopen instead of discarding.
                snapshot_backstory_fields(build);
                if let Some(prev) = build.ui.part {
                    build.ui.mark_reviewed(prev);
                }
                if let Some(next) = part {
                    build.ui.mark_reviewed(next);
                }
                build.ui.part = part;
                build.ui.open_drawer = None;
                build.ui.swap_note = None;
                build.ui.problem = None;
                build.ui.notice = None;
            });
            LAST_BUILD.with(|last| *last.borrow_mut() = None);
            super::seat::redraw();
        }
        BuildTap::SelectAbility(slot) => {
            with_build(|build| {
                build.ui.focused_ability = Some(slot);
                build.ui.swap_note = None;
            });
            LAST_BUILD.with(|last| *last.borrow_mut() = None);
            super::seat::redraw();
        }
        BuildTap::BackstorySpark(index) => {
            with_build(|build| {
                snapshot_backstory_fields(build);
                if let Some(spark) = build
                    .view
                    .as_ref()
                    .and_then(|view| view.backstory_sparks.get(index))
                {
                    build.ui.backstory_draft.prompt = spark.prompt.clone();
                    build.ui.notice = Some(format!("Spark ready: {} — tap Generate.", spark.label));
                    build.ui.problem = None;
                }
            });
            LAST_BUILD.with(|last| *last.borrow_mut() = None);
            super::seat::redraw();
        }
        BuildTap::BackstoryCue(cue) => {
            with_build(|build| {
                snapshot_backstory_fields(build);
                let current = build
                    .ui
                    .backstory_draft
                    .details
                    .clone()
                    .or_else(|| build.view.as_ref().map(|v| v.backstory.details.clone()))
                    .unwrap_or_default();
                let prefix = cue.heading_prefix();
                if !current.contains(prefix) {
                    let next = if current.trim().is_empty() {
                        prefix.to_owned()
                    } else {
                        format!("{}\n{prefix}", current.trim_end())
                    };
                    build.ui.backstory_draft.details = Some(next);
                }
            });
            LAST_BUILD.with(|last| *last.borrow_mut() = None);
            super::seat::redraw();
        }
        BuildTap::ToggleDrawer(drawer) => {
            with_build(|build| {
                build.ui.open_drawer = if build.ui.open_drawer == Some(drawer) {
                    None
                } else {
                    Some(drawer)
                };
            });
            LAST_BUILD.with(|last| *last.borrow_mut() = None);
            super::seat::redraw();
        }
        BuildTap::SwitchHero => {
            with_build(|build| {
                build.epoch = build.epoch.wrapping_add(1);
                build.in_flight = 0;
                build.asked_to_begin = false;
                build.stale = false;
                build.view = None;
                build.ui = BuildUi::default();
            });
            LAST_BUILD.with(|last| *last.borrow_mut() = None);
            super::seat::switch_hero();
        }
        BuildTap::EditLook => {
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            let answer = seat_call::<
                crate::look::wire::LookStudioView,
                crate::look::wire::LookErrorKind,
            >(Call::post(
                crate::path::PLAY_LOOK_REOPEN,
                &crate::look::wire::LookReopenAsk {},
            ))
            .await;
            match answer {
                Ok(_) => {
                    with_build(|build| {
                        build.epoch = build.epoch.wrapping_add(1);
                        build.in_flight = 0;
                        build.asked_to_begin = false;
                        build.stale = false;
                        build.view = None;
                        build.ui = BuildUi::default();
                    });
                    LAST_BUILD.with(|last| *last.borrow_mut() = None);
                    super::seat::reopen_look();
                }
                Err(CallError::Refused(rejection)) => {
                    with_build(|build| {
                        finish_build_request(build);
                        build.ui.problem = Some(if rejection.message.is_empty() {
                            "Could not reopen the look studio right now.".to_owned()
                        } else {
                            rejection.message
                        });
                    });
                    super::seat::redraw();
                }
                Err(_) => {
                    with_build(|build| {
                        finish_build_request(build);
                        build.ui.problem = Some("The host could not be reached.".to_owned());
                    });
                    super::seat::redraw();
                }
            }
        }
        BuildTap::GeneratePack => {
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            let _ =
                seat_call::<Vec<crate::look::wire::PackItem>, crate::look::wire::LookErrorKind>(
                    Call::post(
                        crate::path::PLAY_LOOK_PACK,
                        &crate::look::wire::LookPackAsk { item: None },
                    ),
                )
                .await;
            let refreshed =
                seat_call::<CreationView, CreationErrorKind>(Call::get(PLAY_CREATION)).await;
            with_build(|build| {
                if let Ok(view) = refreshed {
                    build.view = Some(view);
                }
                finish_build_request(build);
            });
            LAST_BUILD.with(|last| *last.borrow_mut() = None);
            super::seat::redraw();
        }
        BuildTap::SaveBackstory => {
            let quick = backstory_field(BACKSTORY_QUICK_FIELD_ID);
            let details = backstory_field(BACKSTORY_DETAILS_FIELD_ID);
            if !begin_build_request(BuildBusyAction::SaveBackstory) {
                return;
            }
            let request = Call::post(
                crate::path::PLAY_CREATION_BACKSTORY,
                &crate::pages::creation::BackstorySave { quick, details },
            );
            let answered = seat_call(request).await;
            settle_build(answered, |build| {
                build.ui.backstory_draft.quick = None;
                build.ui.backstory_draft.details = None;
                build.ui.notice = Some("Backstory saved.".to_owned());
            });
        }
        BuildTap::GenerateBackstory => {
            let prompt_raw = backstory_field(BACKSTORY_PROMPT_FIELD_ID);
            let dom_details = read_field_opt(BACKSTORY_DETAILS_FIELD_ID);
            let had_unsaved_details = with_build(|build| {
                let server_details = build
                    .view
                    .as_ref()
                    .map(|view| view.backstory.details.as_str())
                    .unwrap_or("");
                dom_details
                    .as_deref()
                    .is_some_and(|typed| typed != server_details)
            });
            if !begin_build_request(BuildBusyAction::GenerateBackstory) {
                return;
            }
            let prompt = (!prompt_raw.trim().is_empty()).then_some(prompt_raw);
            let request = Call::post(
                crate::path::PLAY_CREATION_BACKSTORY_GENERATE,
                &crate::pages::creation::BackstoryGenerate { prompt },
            )
            .within(crate::limits::WORK_REQUEST_TIMEOUT_MS);
            let answered = seat_call(request).await;
            settle_build(answered, |build| {
                build.ui.backstory_draft.quick = None;
                if !had_unsaved_details {
                    build.ui.backstory_draft.details = None;
                }
                build.ui.notice = Some("Quick-hit backstory generated.".to_owned());
            });
        }
        BuildTap::ResetBackstory => {
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            let request = Call::post(crate::path::PLAY_CREATION_BACKSTORY_RESET, &BuildStep {});
            let answered = seat_call(request).await;
            settle_build(answered, |build| {
                build.ui.backstory_draft = BackstoryDraft::default();
                build.ui.notice = Some("Backstory reset to your saved base.".to_owned());
            });
        }
        BuildTap::PromoteBackstory => {
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            let request = Call::post(crate::path::PLAY_CREATION_BACKSTORY_PROMOTE, &BuildStep {});
            let answered = seat_call(request).await;
            settle_build(answered, |build| {
                build.ui.backstory_draft = BackstoryDraft::default();
                build.ui.notice =
                    Some("Saved as your base backstory for future campaigns.".to_owned());
            });
        }
        BuildTap::ResetHeroToBase => {
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            let request = Call::post(crate::path::PLAY_CREATION_HERO_RESET, &BuildStep {});
            let answered = seat_call(request).await;
            settle_build(answered, |build| {
                build.ui.backstory_draft = BackstoryDraft::default();
                build.ui.notice = Some("Hero reset to saved base snapshot.".to_owned());
            });
        }
        BuildTap::LinkAccount => {
            let account_id = backstory_field(ACCOUNT_FIELD_ID);
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            let request = Call::post(
                crate::path::PLAY_CREATION_ACCOUNT,
                &crate::pages::creation::AccountLinkAsk { account_id },
            );
            let answered = seat_call(request).await;
            settle_build(answered, |build| {
                build.ui.notice = Some("Account link updated.".to_owned());
            });
        }
        BuildTap::Pick { set, clear } => {
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            let swap_note = if set.len() == 2 {
                let first = set[0].0.as_str();
                let second = set[1].0.as_str();
                let ab_short = |slot: &str| match slot {
                    "strength" => Some("STR"),
                    "dexterity" => Some("DEX"),
                    "constitution" => Some("CON"),
                    "intelligence" => Some("INT"),
                    "wisdom" => Some("WIS"),
                    "charisma" => Some("CHA"),
                    _ => None,
                };
                match (ab_short(first), ab_short(second)) {
                    (Some(a), Some(b)) => Some(format!("Swapped {a} ↔ {b}")),
                    _ => None,
                }
            } else {
                None
            };
            let request = Call::post(
                PLAY_CREATION_CHOOSE,
                &BuildChoose {
                    picks: set
                        .into_iter()
                        .map(|(slot, option)| BuildPick { slot, option })
                        .collect(),
                    clear,
                },
            );
            let answered = seat_call(request).await;
            settle_build(answered, move |build| {
                if let Some(part) = build.ui.part {
                    build.ui.mark_reviewed(part);
                }
                build.ui.swap_note = swap_note;
            });
        }
        BuildTap::Surprise => {
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            let request = Call::post(PLAY_CREATION_SURPRISE, &BuildStep {});
            let answered = seat_call(request).await;
            settle_build(answered, |build| {
                build.ui.backstory_draft = BackstoryDraft::default();
                build.ui.reviewed_parts.clear();
            });
        }
        BuildTap::Submit => {
            if !begin_build_request(BuildBusyAction::Other) {
                return;
            }
            with_build(|build| build.ui.part = None);
            let request = Call::post(PLAY_CREATION_SUBMIT, &BuildStep {});
            let answered = seat_call(request).await;
            settle_build(answered, |_| {});
        }
    }
}

/// Reopens the character build overview from the waiting lobby so a ready player can inspect or
/// edit their hero without leaving the table.
pub(super) async fn reopen_build_for_edit() {
    if !begin_build_request(BuildBusyAction::Other) {
        return;
    }
    with_build(|build| {
        build.ui.part = None;
        build.ui.notice = None;
    });
    let request = Call::post(crate::path::PLAY_CREATION_REOPEN, &BuildStep {});
    let answered = seat_call(request).await;
    settle_build(answered, |_| {});
}

/// Reads an input or textarea by DOM id if it is currently mounted.
fn read_field_opt(id: &str) -> Option<String> {
    let document = crate::dom::document().ok()?;
    let element = document.get_element_by_id(id)?;
    js_sys::Reflect::get(&element, &JsValue::from_str("value"))
        .ok()
        .and_then(|value| value.as_string())
}

/// Reads a backstory input or textarea by DOM id.
fn backstory_field(id: &str) -> String {
    read_field_opt(id).unwrap_or_default()
}

/// Asks the table to roll `check` from the Roll page, as the seat, and shows the answer: the roll,
/// the table's reason for not calling it, or why it could not be asked. The check judge may take
/// a while, so the ask waits as long as a lobby action does. Until the host serves the route, its
/// absence reads as rolls not being open yet.
async fn send_roll(check: SeatCheck) {
    let label = with_pages(|state| state.pages.as_ref().map(|pages| check_label(pages, &check)))
        .unwrap_or_else(|| "The check".to_owned());
    with_pages(|state| {
        state.ui.roll = Some(RollShown::Rolling {
            check: label.clone(),
        });
    });
    let Some(key) = super::seat::seat_key() else {
        with_pages(|state| {
            state.ui.roll = Some(RollShown::Told {
                check: label,
                words: refusal_words(None),
            });
        });
        repaint();
        return;
    };
    repaint();
    let request = Call::post(PLAY_SEAT_ROLL, &SeatRoll { check, about: None })
        .with_seat_key(&key)
        .within(WORK_REQUEST_TIMEOUT_MS);
    let shown = match crate::net::call::<SeatRolled, SeatErrorKind>(request).await {
        Ok(rolled) => RollShown::Rolled {
            check: label,
            rolled,
        },
        Err(CallError::Net(NetError::Status { status: 404, .. })) => RollShown::Told {
            check: label,
            words: ROLLS_NOT_OPEN.to_owned(),
        },
        Err(CallError::Refused(rejection)) => RollShown::Told {
            check: label,
            words: roll_refusal_words(&rejection),
        },
        Err(_) => RollShown::Told {
            check: label,
            words: "The table could not be reached. Try again.".to_owned(),
        },
    };
    with_pages(|state| state.ui.roll = Some(shown));
    repaint();
}

/// What the Roll page says while the host does not serve rolls yet.
const ROLLS_NOT_OPEN: &str = "Rolls are not open yet.";
