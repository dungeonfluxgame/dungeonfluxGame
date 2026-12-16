//! Clues panel, full-screen clue viewer, and interactive Phone Clues tab model.

use super::PagesInput;
use super::shared::{blocks, button, card, empty, heading, mark, notice, problem};
use super::tap::PageTap;
use crate::clues::{ClueBoard, ClueNote};
use crate::look::studio::{LookViewer, ViewItem};
use crate::phone_kit::PhonePanels;
use crate::phone_kit::page::{Block, PickCard};
use crate::phone_kit::shell::{ButtonKind, ButtonSpec, PillTone};

/// Element id for the optional merged clue title field in the Phone Clues combine bar.
pub const CLUE_COMBINE_TITLE_ID: &str = "ph-clue-combine-title";
/// Maximum visual evidence images that can be generated per clue via the Phone button.
pub const MAXIMUM_PHONE_CLUE_VISUALS: usize = 3;

const CLUE_TAP_PREFIX: &str = "seat:clue:";

/// The button that takes the clue the shared screen shows off it: any phone may, as the table is
/// shared.
fn take_off_button() -> ButtonSpec {
    button(
        "Take it off the table",
        ButtonKind::Secondary,
        PageTap::TakeClueOff.action(),
    )
}

/// The Clues page: every note of the shared screen's clue board, newest first, as a card with its
/// picture, name and what was found of it, each a tap that opens it full screen; and what the
/// table shows full screen now, with the way to take it off.
pub(super) fn clues(input: &PagesInput<'_>) -> PhonePanels {
    let mut page = vec![heading(
        "Clues",
        Some("What the table has found. Tap one to look at it closely.".to_owned()),
    )];
    if let (Some(board), Some(id)) = (input.clues, input.on_table)
        && let Some(shown) = board.note(id)
    {
        page.push(notice(
            PillTone::Accent,
            &format!("The main screen shows {} now.", shown.name),
        ));
        page.push(Block::Buttons {
            buttons: vec![take_off_button()],
        });
    }
    if input.ui.clue.is_none() {
        page.extend(problem(input));
    }
    let cards: Vec<PickCard> = input
        .clues
        .map(|board| {
            board
                .placed()
                .into_iter()
                .map(|placed| {
                    let note = placed.note;
                    let note_mark = if input.on_table == Some(note.id.as_str()) {
                        Some(mark("On the table", PillTone::Accent))
                    } else {
                        note.worked_out.then(|| mark("Worked out", PillTone::Good))
                    };
                    let primary = note.primary_picture().map(str::to_owned);
                    PickCard {
                        mark: note_mark,
                        action: Some(PageTap::Clue(note.id.clone()).action()),
                        ..card(
                            &note.name,
                            Some(note.detail.clone()).filter(|detail| !detail.is_empty()),
                            primary.as_ref(),
                        )
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let nothing = cards.is_empty();
    if !nothing {
        page.push(Block::Cards {
            cards,
            small: false,
        });
    }
    let mut panels = blocks(page);
    if nothing {
        panels.empty = Some(empty(
            "No clues yet",
            "What the table finds shows up here, to look at closely or show on the table.",
        ));
    }
    panels
}

/// The clue open full screen on the phone: the look studio's viewer on it, what was found of it,
/// and the last refusal to show.
#[derive(Debug, Clone, PartialEq)]
pub struct ClueViewer {
    pub id: String,
    pub viewer: LookViewer,
    /// What was found of the clue, or what it was worked out to mean.
    pub text: String,
    pub problem: Option<String>,
}

/// The viewer on the clue `open` of `board`, stepping through the clues in the board's order (the
/// newest first); none when the clue is no longer on the board. It offers to show the clue on the
/// shared screen, and to take off the one the screen shows (`on_table`).
pub fn clue_viewer(
    board: &ClueBoard,
    open: &str,
    on_table: Option<&str>,
    problem: Option<&str>,
) -> Option<ClueViewer> {
    let placed = board.placed();
    let index = placed.iter().position(|placed| placed.note.id == open)?;
    let note = placed.get(index)?.note;
    let step = |at: Option<usize>| {
        at.and_then(|at| placed.get(at))
            .map(|placed| PageTap::Clue(placed.note.id.clone()).action())
    };
    let mut buttons = Vec::new();
    if on_table != Some(open) {
        buttons.push(button(
            "Show on the table",
            ButtonKind::Primary,
            PageTap::ShowClue(note.id.clone()).action(),
        ));
    }
    if on_table.is_some() {
        buttons.push(take_off_button());
    }
    let label = if note.worked_out {
        format!("{} (worked out)", note.name)
    } else {
        note.name.clone()
    };
    Some(ClueViewer {
        id: note.id.clone(),
        viewer: LookViewer {
            item: ViewItem {
                picture: note.primary_picture().unwrap_or_default().to_owned(),
                label,
                buttons,
            },
            index,
            count: placed.len(),
            previous: step(index.checked_sub(1)),
            next: step(index.checked_add(1)),
            close: PageTap::CloseClue.action(),
        },
        text: note.detail.clone(),
        problem: problem.map(str::to_owned),
    })
}

/// Interactive tap actions on the Phone `Clues` tab and click-to-inspect gallery modal
/// (`ALPHA-125` / `ALPHA-126` / `ALPHA-135`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClueTap {
    Inspect { clue_id: String, image_index: usize },
    CloseInspect,
    ShowOnTv(String),
    TakeOffTv,
    ToggleSelect(String),
    CombineSelected,
    CancelCombine,
    ConfirmDelete(String),
    CancelDelete,
    Delete(String),
    Restore(String),
    DismissUndo,
    Illustrate(String),
}

impl ClueTap {
    /// Serializes this clue tap into a `data-action` string handled by `app::seat`.
    pub fn action(&self) -> String {
        let rest = match self {
            Self::Inspect {
                clue_id,
                image_index,
            } => format!("inspect:{image_index}:{clue_id}"),
            Self::CloseInspect => "close-inspect".to_owned(),
            Self::ShowOnTv(id) => format!("show:{id}"),
            Self::TakeOffTv => "take-off".to_owned(),
            Self::ToggleSelect(id) => format!("select:{id}"),
            Self::CombineSelected => "combine".to_owned(),
            Self::CancelCombine => "cancel-combine".to_owned(),
            Self::ConfirmDelete(id) => format!("confirm-delete:{id}"),
            Self::CancelDelete => "cancel-delete".to_owned(),
            Self::Delete(id) => format!("delete:{id}"),
            Self::Restore(id) => format!("restore:{id}"),
            Self::DismissUndo => "dismiss-undo".to_owned(),
            Self::Illustrate(id) => format!("illustrate:{id}"),
        };
        format!("{CLUE_TAP_PREFIX}{rest}")
    }

    /// Parses a `data-action` string back into a [`ClueTap`], or `None` if unrelated.
    pub fn from_action(action: &str) -> Option<Self> {
        let rest = action.strip_prefix(CLUE_TAP_PREFIX)?;
        let non_empty = |prefix: &str| {
            rest.strip_prefix(prefix)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        match rest {
            "close-inspect" => Some(Self::CloseInspect),
            "take-off" => Some(Self::TakeOffTv),
            "combine" => Some(Self::CombineSelected),
            "cancel-combine" => Some(Self::CancelCombine),
            "cancel-delete" => Some(Self::CancelDelete),
            "dismiss-undo" => Some(Self::DismissUndo),
            _ => {
                if let Some(tail) = rest.strip_prefix("inspect:") {
                    let (index_str, clue_id) = tail.split_once(':')?;
                    if clue_id.is_empty() {
                        return None;
                    }
                    let image_index = index_str.parse::<usize>().ok()?;
                    return Some(Self::Inspect {
                        clue_id: clue_id.to_owned(),
                        image_index,
                    });
                }
                non_empty("show:")
                    .map(Self::ShowOnTv)
                    .or_else(|| non_empty("select:").map(Self::ToggleSelect))
                    .or_else(|| non_empty("confirm-delete:").map(Self::ConfirmDelete))
                    .or_else(|| non_empty("delete:").map(Self::Delete))
                    .or_else(|| non_empty("restore:").map(Self::Restore))
                    .or_else(|| non_empty("illustrate:").map(Self::Illustrate))
            }
        }
    }
}

/// Client-local interactive UI state for the live Phone `Clues` tab.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClueTabUi {
    pub selected: Vec<String>,
    pub combine_title: String,
    pub confirm_delete: Option<String>,
    pub last_deleted: Option<(String, String)>,
    pub illustrating: Vec<String>,
    pub inspecting: Option<(String, usize)>,
    pub busy: bool,
    pub notice: Option<String>,
    pub problem: Option<String>,
}

/// One clue card rendered on the Phone `Clues` tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClueCardView {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub pictures: Vec<String>,
    pub worked_out: bool,
    pub on_table: bool,
    pub selected: bool,
    pub confirming_delete: bool,
    pub illustrating: bool,
    pub can_illustrate: bool,
    pub inspect_action: String,
    pub show_action: String,
    pub select_action: String,
    pub illustrate_action: String,
    pub delete_action: String,
    pub cancel_delete_action: String,
}

/// Multi-select consolidation bar shown once 2+ clues are selected (`ALPHA-135`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClueCombineBar {
    pub count: usize,
    pub title_draft: String,
    pub default_title: String,
    pub combine_action: String,
    pub cancel_action: String,
    pub busy: bool,
}

/// Click-to-inspect visual evidence gallery modal for a clue (`ALPHA-125`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClueGalleryModal {
    pub clue_id: String,
    pub title: String,
    pub detail: String,
    pub worked_out: bool,
    pub on_table: bool,
    pub pictures: Vec<String>,
    pub active_index: usize,
    pub previous_action: Option<String>,
    pub next_action: Option<String>,
    pub thumb_actions: Vec<String>,
    pub show_action: String,
    pub illustrating: bool,
    pub illustrate_action: Option<String>,
    pub confirming_delete: bool,
    pub delete_action: String,
    pub cancel_delete_action: String,
    pub close_action: String,
}

/// Complete pure presentation view of the interactive Phone `Clues` tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CluesTabView {
    pub cards: Vec<ClueCardView>,
    pub shown_on_table: Option<String>,
    pub take_off_action: Option<String>,
    pub undo_banner: Option<(String, String, String)>,
    pub combine_bar: Option<ClueCombineBar>,
    pub notice: Option<String>,
    pub problem: Option<String>,
    pub modal: Option<ClueGalleryModal>,
}

fn note_pictures(note: &ClueNote) -> Vec<String> {
    note.all_pictures().into_iter().map(str::to_owned).collect()
}

fn inspect_action(clue_id: &str, image_index: usize) -> String {
    ClueTap::Inspect {
        clue_id: clue_id.to_owned(),
        image_index,
    }
    .action()
}

fn tv_show_action(clue_id: &str, on_tv: bool) -> String {
    if on_tv {
        ClueTap::TakeOffTv.action()
    } else {
        ClueTap::ShowOnTv(clue_id.to_owned()).action()
    }
}

fn clue_delete_action(clue_id: &str, confirming: bool) -> String {
    if confirming {
        ClueTap::Delete(clue_id.to_owned()).action()
    } else {
        ClueTap::ConfirmDelete(clue_id.to_owned()).action()
    }
}

fn build_clue_modal(
    note: &ClueNote,
    requested_idx: usize,
    on_table: Option<&str>,
    ui: &ClueTabUi,
) -> ClueGalleryModal {
    let pictures = note_pictures(note);
    let active_index = if pictures.is_empty() {
        0
    } else {
        requested_idx.min(pictures.len().saturating_sub(1))
    };
    let previous_action = active_index
        .checked_sub(1)
        .map(|prev| inspect_action(&note.id, prev));
    let next_action =
        (active_index + 1 < pictures.len()).then(|| inspect_action(&note.id, active_index + 1));
    let thumb_actions = (0..pictures.len())
        .map(|idx| inspect_action(&note.id, idx))
        .collect();
    let on_tv = on_table == Some(note.id.as_str());
    let illustrating = ui.illustrating.iter().any(|id| id == &note.id);
    let illustrate_action = (pictures.len() < MAXIMUM_PHONE_CLUE_VISUALS && !illustrating)
        .then(|| ClueTap::Illustrate(note.id.clone()).action());
    let confirming_delete = ui.confirm_delete.as_deref() == Some(note.id.as_str());
    ClueGalleryModal {
        clue_id: note.id.clone(),
        title: note.name.clone(),
        detail: note.detail.clone(),
        worked_out: note.worked_out,
        on_table: on_tv,
        pictures,
        active_index,
        previous_action,
        next_action,
        thumb_actions,
        show_action: tv_show_action(&note.id, on_tv),
        illustrating,
        illustrate_action,
        confirming_delete,
        delete_action: clue_delete_action(&note.id, confirming_delete),
        cancel_delete_action: ClueTap::CancelDelete.action(),
        close_action: ClueTap::CloseInspect.action(),
    }
}

/// Builds the complete Phone `Clues` tab view from the live `ClueBoard`, projected `on_table`
/// clue id, and client-local [`ClueTabUi`] state.
pub fn build_clues_tab(
    board: Option<&ClueBoard>,
    on_table: Option<&str>,
    ui: &ClueTabUi,
) -> CluesTabView {
    let shown_on_table = board
        .zip(on_table)
        .and_then(|(board, id)| board.note(id))
        .map(|note| note.name.clone());
    let take_off_action = shown_on_table.as_ref().map(|_| ClueTap::TakeOffTv.action());

    let cards: Vec<ClueCardView> = board
        .map(|board| {
            board
                .placed()
                .into_iter()
                .map(|placed| {
                    let note = placed.note;
                    let pictures = note_pictures(note);
                    let on_tv = on_table == Some(note.id.as_str());
                    let selected = ui.selected.iter().any(|id| id == &note.id);
                    let confirming_delete = ui.confirm_delete.as_deref() == Some(note.id.as_str());
                    let illustrating = ui.illustrating.iter().any(|id| id == &note.id);
                    let can_illustrate =
                        pictures.len() < MAXIMUM_PHONE_CLUE_VISUALS && !illustrating;
                    ClueCardView {
                        id: note.id.clone(),
                        name: note.name.clone(),
                        detail: note.detail.clone(),
                        pictures,
                        worked_out: note.worked_out,
                        on_table: on_tv,
                        selected,
                        confirming_delete,
                        illustrating,
                        can_illustrate,
                        inspect_action: inspect_action(&note.id, 0),
                        show_action: tv_show_action(&note.id, on_tv),
                        select_action: ClueTap::ToggleSelect(note.id.clone()).action(),
                        illustrate_action: ClueTap::Illustrate(note.id.clone()).action(),
                        delete_action: clue_delete_action(&note.id, confirming_delete),
                        cancel_delete_action: ClueTap::CancelDelete.action(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let selected_cards: Vec<&ClueCardView> = cards.iter().filter(|card| card.selected).collect();
    let combine_bar = if selected_cards.len() >= 2 {
        let default_title = selected_cards
            .iter()
            .take(2)
            .map(|card| card.name.as_str())
            .collect::<Vec<_>>()
            .join(" + ");
        Some(ClueCombineBar {
            count: selected_cards.len(),
            title_draft: ui.combine_title.clone(),
            default_title,
            combine_action: ClueTap::CombineSelected.action(),
            cancel_action: ClueTap::CancelCombine.action(),
            busy: ui.busy,
        })
    } else {
        None
    };

    let undo_banner = ui.last_deleted.as_ref().map(|(id, title)| {
        (
            title.clone(),
            ClueTap::Restore(id.clone()).action(),
            ClueTap::DismissUndo.action(),
        )
    });

    let modal = ui.inspecting.as_ref().and_then(|(clue_id, requested_idx)| {
        let note = board?.note(clue_id)?;
        Some(build_clue_modal(note, *requested_idx, on_table, ui))
    });

    CluesTabView {
        cards,
        shown_on_table,
        take_off_action,
        undo_banner,
        combine_bar,
        notice: ui.notice.clone(),
        problem: ui.problem.clone(),
        modal,
    }
}
