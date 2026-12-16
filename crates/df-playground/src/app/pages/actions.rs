//! Live page polling, tap dispatch, and async seat action/roll submission.

use wasm_bindgen_futures::spawn_local;

use super::build_taps::on_build_tap;
use super::panels::pop_back;
use super::state::{ROOM_TARGET, TRADE_LINE, address, input_of, repaint, typed, with_pages};
use crate::app::seat::{
    act, outcome, player_words, refusal_words, seat_call, seat_error, seat_view,
};
use crate::app::state::try_with_app;
use crate::limits::WORK_REQUEST_TIMEOUT_MS;
use crate::net::{Call, CallError, NetError};
use crate::pages::build::BuildTap;
use crate::pages::screens::{
    GALLERY_PAGE, MAP_PAGE, NOTE_FIELD_ID, PageTap, TALK_FIELD_ID, TALK_PAGE, TableWaits,
    new_painting, newest_seq, painting_page, speakable_of,
};
use crate::pages::sheet::{RollShown, check_label, roll_of, roll_refusal_words};
use crate::pages::wire::{BagAct, NoteAsk, PagesErrorKind, SeatPages};
use crate::path::{PLAY_SEAT_PAGES, PLAY_SEAT_ROLL};
use crate::phone_kit::draw::nav;
use crate::phone_kit::nav::page_action;
use crate::seat::screen::SeatTap;
use crate::seat::wire::{
    SayKind, SeatAction, SeatActionErrorKind, SeatCheck, SeatErrorKind, SeatOutcome, SeatRoll,
    SeatRolled,
};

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

/// Asks the host for the seat's pages once, beside the seat's view, and draws them when they
/// changed. A new painting opens on the phone; the start of the show opens the paintings.
pub(in crate::app) async fn poll() {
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
        crate::app::voice::refresh();
    }
    if pages_changed {
        crate::app::page::redraw_part(crate::draw_plan::Part::PhoneNarration);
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
        crate::app::page::redraw_part(crate::draw_plan::Part::PhoneChoices);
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
            crate::app::seat::dispatch(&SeatTap::Say(index).action());
        }
        PageTap::Address(person) => {
            address(person.as_deref().unwrap_or(ROOM_TARGET));
            crate::app::voice::refresh();
        }
        PageTap::Send => {
            let line = typed(TALK_FIELD_ID).unwrap_or_default();
            let to = with_pages(|state| state.ui.addressing.clone());
            // A Talk line is a turn of its own, never the answer to what the table asks.
            let said = crate::app::seat::say(&line, to, SayKind::Talk, None).await;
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
        PageTap::Mic => crate::app::voice::talk_mic_pressed(),
        PageTap::MicCancel => {
            let _ = crate::app::voice::on_action("mic-cancel");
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
                crate::app::state::log_error(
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
        crate::app::voice::on_action("mic-cancel");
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
    crate::app::voice::refresh();
    repaint();
}

/// Takes a tap on a live page or the hero build; whether it was one.
pub(in crate::app) fn dispatch(action: &str) -> bool {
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
    let Some(key) = crate::app::seat::seat_key() else {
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
