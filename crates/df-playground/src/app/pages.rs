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

mod actions;
mod build;
mod build_taps;
mod clue_viewer;
mod panels;
mod state;

pub(super) use actions::{dispatch, poll};
pub(super) use build::{
    build_back_action, build_loading, draw_build, may_build, poll_build, pop_build_back,
    reset_build, shows_build,
};
pub(super) use build_taps::reopen_build_for_edit;
pub use clue_viewer::paint_clue_viewer;
pub(crate) use panels::{
    can_go_back, on_story_updated, pop_back, resolve_called_check_caller, resolve_live_portrait,
};
pub use panels::{live_panels, story_journal_panels};
pub(super) use state::{
    ROOM_TARGET, note_problem, refresh_talk, seat_stt, take_words, targets,
};
pub use state::{has_paintings, last_roll, shop_cards, table_waits};
