//! Live phone panel projections, character portrait/crop resolution, and in-app Back navigation.

use super::state::{repaint, seat_stt, with_pages};
use crate::app::seat::seat_view;
use crate::app::state::try_with_app;
use crate::clues::ClueBoard;
use crate::media::{MediaKind, media_kind};
use crate::pages::screens::{
    LookCard, NOTES_PAGE, PagesInput, StoryJournalInput, TALK_PAGE, WayCard, panels, speakable_of,
};
use crate::pages::wire::SeatPages;
use crate::phone_kit::PhonePanels;
use crate::phone_kit::draw::nav;
use crate::phone_kit::nav::page_action;
use crate::seat::wire::{AskKind, SeatAsk, SeatView};
use crate::speaker_card::{Portrait, portrait_crop};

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
fn faces_of(pages: &SeatPages) -> Vec<(String, Portrait)> {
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
pub(super) fn table_clues() -> (Option<ClueBoard>, Option<String>) {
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
    let mic = crate::app::voice::talk_mic(seat_stt());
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
