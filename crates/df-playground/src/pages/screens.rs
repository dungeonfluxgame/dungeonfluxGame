//! The live pages as the phone kit's panels: what each shows and what each tap asks for, decided
//! here from the host's `SeatPages`, the seat's story and what the table asks the seat now.
//!
//! A tap carries a `PageTap` as its `data-action`; moving between pages is the kit's navigation
//! (`phone_kit::nav::page_action`). A page that is not one of these is left to the kit's samples.

mod bag;
mod clues;
mod gallery;
mod map;
mod more;
mod nav;
mod notes;
mod shared;
mod story;
mod talk;
mod tap;

pub use bag::shop_cards;
pub use clues::{
    CLUE_COMBINE_TITLE_ID, ClueCardView, ClueCombineBar, ClueGalleryModal, ClueTabUi, ClueTap,
    ClueViewer, CluesTabView, MAXIMUM_PHONE_CLUE_VISUALS, build_clues_tab, clue_viewer,
};
pub use gallery::{has_paintings, new_painting, newest_seq};
pub use more::{
    ComputeConfirmModel, LiveMoreInputs, SESSION_COMPUTE_AUTH_CENTS, SESSION_COMPUTE_CAP_MICRO_USD,
    compute_confirm_model, credits_page, format_pool_balance, live_more_host_controls,
    live_more_links,
};
pub use nav::{
    ACT_PAGE, BAG_PAGE, CLUES_PAGE, CREDITS_PAGE, GALLERY_PAGE, LOOK_PAGE, MAP_PAGE,
    NAV_HISTORY_MAX, NOTES_PAGE, NavHistory, STORY_PAGE, TALK_PAGE, TableWaits, WaitBanner,
    is_tab_root, item_page, painting_page, shop_page, tab_of,
};
pub use notes::{NOTE_FIELD_ID, NotesFilter};
pub use shared::{ROOM_LABEL, speakable_of};
pub use story::{
    StoryJournalInput, StorySegment, resolve_character_portrait, story_journal_panels,
    story_journal_panels_for, storyteller_beats,
};
pub use talk::{TALK_FIELD_ID, TALK_SCROLL_SLACK_PX, TalkMic, TalkScrollAction, TalkScrollState};
pub use tap::PageTap;

use super::wire::SeatPages;
use crate::clues::ClueBoard;
use crate::phone_kit::PhonePanels;
use crate::seat::wire::StoryLine;
use crate::speaker_card::Portrait;

/// What the phone keeps of its pages: whom the hero speaks to, the drafts, the Notebook's filter,
/// and the last refusal or problem to show.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PagesUi {
    /// The person addressed; none is the room.
    pub addressing: Option<String>,
    /// Display name of the last explicitly addressed person, kept so if they leave the scene the
    /// Talk page can show `"<Name> has left — choose who to address."`.
    pub addressing_name: Option<String>,
    pub talk_draft: String,
    pub note_draft: String,
    pub filter: NotesFilter,
    /// Why the last map tap could not be gone to.
    pub refused: Option<String>,
    /// The place selected on the Living Atlas map for the inline detail card, by canonical id.
    pub selected_place: Option<String>,
    /// The host's sentence for the last thing it would not take.
    pub problem: Option<String>,
    /// The last roll asked for from the Roll page.
    pub roll: Option<super::sheet::RollShown>,
    /// The clue open full screen on this phone, by id.
    pub clue: Option<String>,
    /// Active segment on the Story tab (`Now | Journal | Leads`).
    pub story_segment: StorySegment,
}

/// A suggested card of what the table asks now: its index, and what it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WayCard {
    pub index: usize,
    pub label: String,
}

/// A suggested card that steps up to the thing `thing` (its id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookCard {
    pub index: usize,
    pub thing: String,
}

/// Everything the live pages are drawn from.
#[derive(Debug, Clone, Copy)]
pub struct PagesInput<'a> {
    pub pages: &'a SeatPages,
    /// The character's name.
    pub hero: &'a str,
    /// The lines the table heard, oldest first.
    pub lines: &'a [StoryLine],
    /// The faces of people here cut from the shared screen's room picture, by persona id.
    pub faces: &'a [(String, Portrait)],
    /// The ways to go, when the table asks where the hero goes next.
    pub ways: &'a [WayCard],
    /// The things to step up to, when the table asks what the hero looks at.
    pub looks: &'a [LookCard],
    /// The Talk lines sent that the table has not taken yet.
    pub talk_waiting: u32,
    pub mic: TalkMic,
    /// The roll the dungeon master calls for from this seat, if any.
    pub called: Option<&'a crate::seat::wire::PendingRoll>,
    /// The clue board the shared screen shows, and the clue it shows full screen, by id.
    pub clues: Option<&'a ClueBoard>,
    pub on_table: Option<&'a str>,
    pub ui: &'a PagesUi,
}

/// The panels of the live page `page`, or `None` when it is not one of these.
pub fn panels(page: &str, input: &PagesInput<'_>) -> Option<PhonePanels> {
    let panels = match page {
        BAG_PAGE => bag::bag(input),
        TALK_PAGE => talk::talk(input),
        NOTES_PAGE => notes::notes(input),
        MAP_PAGE => map::map(input),
        CLUES_PAGE => clues::clues(input),
        LOOK_PAGE => gallery::look(input),
        GALLERY_PAGE => gallery::gallery(input),
        CREDITS_PAGE => more::credits_page(),
        super::sheet::HERO_PAGE => {
            super::sheet::hero_page(input.pages, input.hero, input.ui.problem.as_deref())
        }
        super::sheet::ROLL_PAGE => {
            super::sheet::roll_page(input.pages, input.ui.roll.as_ref(), input.called)
        }
        _ => {
            if let Some(id) = page.strip_prefix(nav::ITEM_PREFIX) {
                bag::item(input, id)
            } else if let Some(id) = page.strip_prefix(nav::SHOP_PREFIX) {
                bag::shop(input, id)
            } else {
                gallery::painting(input, page.strip_prefix(nav::PAINTING_PREFIX)?)
            }
        }
    };
    Some(panels)
}
