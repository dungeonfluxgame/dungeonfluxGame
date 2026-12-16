//! Shared phone-kit block builders and person/speaker lookup helpers used across live screens.

use super::PagesInput;
use super::nav::painting_page;
use crate::lobby::model::BubbleTone;
use crate::pages::wire::{Kept, KeptKind, Person, SeatPages};
use crate::phone_kit::PhonePanels;
use crate::phone_kit::nav::page_action;
use crate::phone_kit::page::{Block, Chip, Mark, PickCard, Row};
use crate::phone_kit::shell::{ButtonKind, ButtonSpec, EmptyState, PillTone};
use crate::seat::wire::StoryLine;

/// What a picker of whom to speak to calls the room: no one in particular.
pub const ROOM_LABEL: &str = "No one in particular";

pub(super) fn blocks(blocks: Vec<Block>) -> PhonePanels {
    PhonePanels {
        blocks,
        ..PhonePanels::default()
    }
}

pub(super) fn empty(title: &str, text: &str) -> EmptyState {
    EmptyState {
        title: title.to_owned(),
        text: text.to_owned(),
        glyph: None,
    }
}

pub(super) fn heading(text: &str, caption: Option<String>) -> Block {
    Block::Heading {
        text: text.to_owned(),
        caption,
    }
}

pub(super) fn notice(tone: PillTone, text: &str) -> Block {
    Block::Notice {
        tone,
        text: text.to_owned(),
    }
}

pub(super) fn button(label: &str, kind: ButtonKind, action: String) -> ButtonSpec {
    ButtonSpec {
        label: label.to_owned(),
        kind,
        enabled: true,
        reason: None,
        action: Some(action),
    }
}

pub(super) fn mark(text: &str, tone: PillTone) -> Mark {
    Mark {
        text: text.to_owned(),
        tone,
    }
}

pub(super) fn chip(text: impl Into<String>, selected: bool, action: String) -> Chip {
    Chip {
        text: text.into(),
        selected,
        removable: false,
        action: Some(action),
    }
}

pub(super) fn simple_row(label: impl Into<String>, value: Option<String>) -> Row {
    Row {
        label: label.into(),
        value,
        because: None,
        change: None,
        mark: None,
        picture: None,
        action: None,
    }
}

pub(super) fn problem(input: &PagesInput<'_>) -> Option<Block> {
    input
        .ui
        .problem
        .as_deref()
        .map(|text| notice(PillTone::Warn, text))
}

pub(super) fn card(title: &str, sub: Option<String>, picture: Option<&String>) -> PickCard {
    PickCard {
        title: title.to_owned(),
        sub,
        picture: picture.cloned(),
        glyph: None,
        mark: None,
        rarity: None,
        selected: false,
        off: false,
        action: None,
        crop: None,
    }
}

pub(super) fn count_text(count: u64) -> String {
    if count == 1 {
        "One".to_owned()
    } else {
        format!("{count} of them")
    }
}

/// A kept thing as a card: its kind under the title where kinds are mixed (the notebook), none
/// where every card is the same kind (the paintings).
pub(super) fn kept_card(kept: &Kept, show_kind: bool) -> PickCard {
    PickCard {
        action: (kept.kind == KeptKind::Painting).then(|| page_action(&painting_page(&kept.id))),
        ..card(
            &kept.title,
            show_kind.then(|| kept.kind.label().to_owned()),
            kept.picture.as_ref(),
        )
    }
}

/// Everyone the hero may speak to: the people here and the keepers, each once. The host never
/// lists the seat's own character among them.
pub fn speakable_of(pages: &SeatPages) -> Vec<&Person> {
    let mut people: Vec<&Person> = Vec::new();
    for person in pages.people.iter().chain(&pages.keepers) {
        if !people.iter().any(|seen| seen.id == person.id) {
            people.push(person);
        }
    }
    people
}

pub(super) fn speakable<'a>(input: &'a PagesInput<'_>) -> Vec<&'a Person> {
    speakable_of(input.pages)
}

pub(super) fn person_named<'a>(input: &'a PagesInput<'_>, id: &str) -> Option<&'a Person> {
    input
        .pages
        .people
        .iter()
        .chain(&input.pages.keepers)
        .find(|person| person.id == id)
}

pub(super) fn person_matching<'a>(input: &'a PagesInput<'_>, label: &str) -> Option<&'a Person> {
    input
        .pages
        .people
        .iter()
        .chain(&input.pages.keepers)
        .find(|person| person.id == label || person.name.eq_ignore_ascii_case(label))
}

pub(super) fn hero_portrait_of_pages(pages: &SeatPages) -> Option<String> {
    pages.sheet.as_ref().and_then(|sheet| {
        sheet
            .pack
            .headshot
            .picture()
            .or_else(|| sheet.pack.portrait.picture())
            .map(str::to_owned)
    })
}

/// The name a line's speaker is shown by: the hero's own, a person's learned name, or the story's.
pub(super) fn speaker_of(input: &PagesInput<'_>, line: &StoryLine) -> (String, BubbleTone) {
    if line.you {
        return (input.hero.to_owned(), BubbleTone::Hero);
    }
    match &line.speaker {
        Some(label) => {
            let name = person_matching(input, label)
                .map(|person| person.name.clone())
                .unwrap_or_else(|| label.clone());
            (name, BubbleTone::Npc)
        }
        None => ("Storyteller".to_owned(), BubbleTone::Narrator),
    }
}
