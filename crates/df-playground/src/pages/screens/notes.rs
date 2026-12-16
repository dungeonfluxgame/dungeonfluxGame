//! Notebook screen and its filter model.

use super::PagesInput;
use super::shared::{blocks, button, chip, empty, kept_card, problem, simple_row, speaker_of};
use super::tap::PageTap;
use crate::pages::wire::{Kept, KeptKind};
use crate::phone_kit::PhonePanels;
use crate::phone_kit::page::{Block, Row};
use crate::phone_kit::shell::ButtonKind;

/// The element id of the Notebook's note.
pub const NOTE_FIELD_ID: &str = "pages-note";

/// What the Notebook shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotesFilter {
    #[default]
    All,
    Kind(KeptKind),
    /// The lines heard so far, each to keep.
    Recent,
}

impl NotesFilter {
    const CHOICES: [Self; 6] = [
        Self::All,
        Self::Kind(KeptKind::Place),
        Self::Kind(KeptKind::Painting),
        Self::Kind(KeptKind::Snap),
        Self::Kind(KeptKind::Note),
        Self::Recent,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Kind(kind) => kind.label(),
            Self::Recent => "Recent lines",
        }
    }

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Kind(kind) => kind.key(),
            Self::Recent => "recent",
        }
    }

    pub(super) fn from_key(key: &str) -> Option<Self> {
        Self::CHOICES.into_iter().find(|filter| filter.key() == key)
    }
}

pub(super) fn notes(input: &PagesInput<'_>) -> PhonePanels {
    let filter = input.ui.filter;
    let mut page = vec![Block::Chips {
        label: "Show".to_owned(),
        chips: NotesFilter::CHOICES
            .into_iter()
            .map(|choice| {
                chip(
                    choice.label(),
                    choice == filter,
                    PageTap::Filter(choice).action(),
                )
            })
            .collect(),
    }];
    let nothing = if filter == NotesFilter::Recent {
        let rows = input
            .lines
            .iter()
            .rev()
            .map(|line| Row {
                label: speaker_of(input, line).0,
                value: Some(line.text.clone()),
                because: None,
                change: Some("Keep".to_owned()),
                mark: None,
                picture: None,
                action: Some(PageTap::Keep(line.id).action()),
            })
            .collect::<Vec<_>>();
        let nothing = rows.is_empty();
        if !nothing {
            page.push(Block::Rows { rows });
        }
        nothing
    } else {
        let chosen = input
            .pages
            .kept
            .iter()
            .filter(|kept| match filter {
                NotesFilter::Kind(kind) => kept.kind == kind,
                NotesFilter::All | NotesFilter::Recent => true,
            })
            .collect::<Vec<_>>();
        let nothing = chosen.is_empty();
        let (pictured, words): (Vec<&Kept>, Vec<&Kept>) =
            chosen.into_iter().partition(|kept| kept.picture.is_some());
        if !pictured.is_empty() {
            page.push(Block::Cards {
                cards: pictured
                    .into_iter()
                    .map(|kept| kept_card(kept, true))
                    .collect(),
                small: true,
            });
        }
        if !words.is_empty() {
            page.push(Block::Rows {
                rows: words
                    .into_iter()
                    .map(|kept| simple_row(kept.title.clone(), Some(kept.text.clone())))
                    .collect(),
            });
        }
        nothing
    };
    page.push(Block::Field {
        label: "A note".to_owned(),
        value: input.ui.note_draft.clone(),
        placeholder: "What do you want to remember?".to_owned(),
        message: Some("Only you see your notebook.".to_owned()),
        tall: false,
        id: Some(NOTE_FIELD_ID.to_owned()),
    });
    page.push(Block::Buttons {
        buttons: vec![
            button(
                "Keep this note",
                ButtonKind::Primary,
                PageTap::Write.action(),
            ),
            button(
                "Snap the main screen",
                ButtonKind::Secondary,
                PageTap::Snap.action(),
            ),
        ],
    });
    page.extend(problem(input));
    let mut panels = blocks(page);
    if nothing {
        panels.empty = Some(empty(
            "Nothing here yet",
            "Places you reach, paintings you finish, snaps and notes you keep show up here.",
        ));
    }
    panels
}
