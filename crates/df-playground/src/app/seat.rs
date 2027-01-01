//! A real phone's way to a seat: the seat key it keeps, the seat machine (`seat`) it follows, the
//! asks it makes of the host's seat routes and the join screens it draws in the phone page's place.
//!
//! The key is 256 random bits from the browser's cryptographic source, kept in the browser's
//! storage apart from the page's name and sent only in `path::SEAT_KEY_HEADER`. The machine moves
//! on the host's answers; a tap only sends the player's choice and draws what comes back. A join
//! screen takes the phone page's place (the page is hidden while it shows, so the phone has one
//! screen and one scrolling body), with its own listeners kept for the page's life; once the
//! seat's table moves on from the lobby it hides and the play screen shows. Every ask goes through
//! `seat_call` (`net::call` with the seat key). A failed ask keeps the screen as it is and is
//! noted; one that did not reach the host shows the link line until a seat route answers again,
//! and the next poll waits longer after each failure (`backoff`), but no longer than until the page
//! is woken (`frames::wake`: shown again, back online, or the link back). A seat action (`act`)
//! whose answer did not come is never dropped: it is sent again with its own `said` id until the
//! host answers it, so a tap made while the link is down is done once when the link is back.
//!
//! A new way in (Guest, Friend, Sign in) carries the room code the table shows: the phone asks for
//! it first ("Room code", its field drawn here), unless the page's link carried it (`?code=`). Next
//! asks the host whether the code is the table's (`path::PLAY_JOIN_CODE`, under the same wait after
//! a wrong code as a join), so a wrong one is asked again before the player names themselves; a
//! code a join still refuses (`code_mismatch`, a new code since Next) is forgotten and asked again.
//! The name typed is kept while the code screen shows. Coming back to the seat the key holds needs
//! none.

mod clues;
mod events;
mod poll;
mod queries;
mod render;
mod rpc;
mod state;
mod taps;

pub use events::start;
pub(super) use events::{
    back, dispatch, reopen_look, submit_scanned_code, switch_hero, take_seat_hero,
};
pub(super) use poll::host_restarted;
pub(crate) use queries::{
    battle_active, clues_tab_view, host_seat_more_links, in_game, is_host, roll_initiative_card,
    session_pool_micro_usd, session_pool_status, visual_mode,
};
pub(crate) use render::on_link_changed;
pub(super) use render::{redraw, sync_browser_history_guard};
pub use rpc::say;
pub(super) use rpc::{
    act, outcome, player_words, refusal_words, seat_call, seat_error, seat_refused,
};
pub(super) use state::seat_key;
pub(crate) use state::{seat_view, with_seat_view};
