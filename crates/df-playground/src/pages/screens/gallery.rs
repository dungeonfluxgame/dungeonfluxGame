//! Look closer, individual painting view, and paintings gallery screens.

use super::PagesInput;
use super::nav::GALLERY_PAGE;
use super::shared::{blocks, button, card, empty, heading, kept_card, mark, notice, problem};
use super::tap::PageTap;
use crate::pages::wire::{Kept, KeptKind, SeatPages};
use crate::phone_kit::PhonePanels;
use crate::phone_kit::nav::page_action;
use crate::phone_kit::page::{Block, PickCard};
use crate::phone_kit::shell::{ButtonKind, PillTone};

pub(super) fn look(input: &PagesInput<'_>) -> PhonePanels {
    let pages = input.pages;
    let mut page = Vec::new();
    if let Some(insert) = &pages.insert {
        page.push(Block::Inspect {
            picture: insert.picture.clone(),
            title: insert
                .caption
                .clone()
                .unwrap_or_else(|| "A close look".to_owned()),
            rarity: None,
            text: String::new(),
        });
        page.push(notice(PillTone::Accent, "The main screen shows this now."));
    }
    page.push(heading("What is in sight", pages.place.clone()));
    let cards = pages
        .things
        .iter()
        .map(|thing| {
            let step = input.looks.iter().find(|look| look.thing == thing.id);
            PickCard {
                mark: step.map(|_| mark("Step up", PillTone::Accent)),
                action: step.map(|look| PageTap::Say(look.index).action()),
                ..card(&thing.name, thing.look.clone(), thing.picture.as_ref())
            }
        })
        .collect::<Vec<_>>();
    let nothing = cards.is_empty();
    if !nothing {
        page.push(Block::Cards {
            cards,
            small: false,
        });
        if input.looks.is_empty() {
            page.push(notice(
                PillTone::Neutral,
                "When the table asks what you step up to, tap a thing here.",
            ));
        }
    }
    page.extend(problem(input));
    let mut panels = blocks(page);
    if nothing && pages.insert.is_none() {
        panels.empty = Some(empty(
            "Nothing to look at closely",
            "The things in sight here show up when you arrive somewhere.",
        ));
    }
    panels
}

fn paintings(pages: &SeatPages) -> impl Iterator<Item = &Kept> {
    pages
        .kept
        .iter()
        .filter(|kept| kept.kind == KeptKind::Painting)
}

/// Whether the seat's pages carry paintings: one kept, or the day's show up. The "more" sheet
/// offers the paintings only then.
pub fn has_paintings(pages: &SeatPages) -> bool {
    pages.show || paintings(pages).next().is_some()
}

pub(super) fn painting(input: &PagesInput<'_>, id: &str) -> PhonePanels {
    let Some(kept) = paintings(input.pages).find(|kept| kept.id == id) else {
        let mut panels = blocks(vec![Block::Buttons {
            buttons: vec![button(
                "All paintings",
                ButtonKind::Secondary,
                page_action(GALLERY_PAGE),
            )],
        }]);
        panels.empty = Some(empty("Not found", "This painting is not in your notebook."));
        return panels;
    };
    let mut page = match &kept.picture {
        Some(picture) => vec![Block::Inspect {
            picture: picture.clone(),
            title: kept.title.clone(),
            rarity: None,
            text: kept.text.clone(),
        }],
        None => vec![heading(&kept.title, Some(kept.text.clone()))],
    };
    page.push(notice(PillTone::Good, "Kept in your notebook."));
    page.push(Block::Buttons {
        buttons: vec![button(
            "All paintings",
            ButtonKind::Secondary,
            page_action(GALLERY_PAGE),
        )],
    });
    blocks(page)
}

pub(super) fn gallery(input: &PagesInput<'_>) -> PhonePanels {
    let caption = input
        .pages
        .show
        .then(|| "Your day's work is shown on the main screen.".to_owned());
    let cards = paintings(input.pages)
        .map(|kept| kept_card(kept, false))
        .collect::<Vec<_>>();
    let nothing = cards.is_empty();
    let mut page = vec![heading("Your paintings", caption)];
    if !nothing {
        page.push(Block::Cards {
            cards,
            small: false,
        });
    }
    let mut panels = blocks(page);
    if nothing {
        panels.empty = Some(empty(
            "No paintings yet",
            "Each study you finish shows up here.",
        ));
    }
    panels
}

/// The newest painting kept after `seen` (a memory `seq`), the one to reveal on the phone.
pub fn new_painting(pages: &SeatPages, seen: u64) -> Option<&Kept> {
    pages
        .kept
        .iter()
        .filter(|kept| kept.kind == KeptKind::Painting && kept.seq > seen)
        .max_by_key(|kept| kept.seq)
}

/// The highest `seq` the pages keep: what the phone has seen once it has drawn them.
pub fn newest_seq(pages: &SeatPages) -> u64 {
    pages.kept.iter().map(|kept| kept.seq).max().unwrap_or(0)
}
