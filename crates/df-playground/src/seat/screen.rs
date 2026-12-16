//! The join screens as the phone draws them: one `JoinScreen` for each state of the seat machine,
//! in the phone kit's regions (header, status, a scrolling body, a dock of buttons). The words and
//! the taps are decided here, so native tests cover them; `view::seat` only draws the result.

mod heroes;
mod host;
mod join;
mod lobby;
mod model;
mod taps;

pub use join::{code_screen, screen_of};
pub use model::{
    HeroHeader, JoinButton, JoinCard, JoinScreen, RoomBanner, Showcase, TableCard, hero_header,
    lobby_viewer,
};
pub use taps::{LobbyTap, SeatTap};
