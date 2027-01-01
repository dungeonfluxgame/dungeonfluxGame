//! The seat routes: the phone's (`df_playground::path::PLAY_*`, on the player listener and the
//! loopback listener) and the dev routes that manage the players books (`path`, loopback only).
//!
//! Every player route reads the seat key from its header and takes the seat from the book, never
//! from the body; every answer is a `SeatReply`. Each step writes one `SEAT` line with the seat,
//! the kind or the reason, never the key or its hash and never a name.

use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};

use df_playground::path::{
    PLAY_HELLO, PLAY_HERO_ACCOUNT, PLAY_HERO_CHRONICLE, PLAY_HERO_DELETE, PLAY_HERO_EXPORT,
    PLAY_HERO_IMPORT, PLAY_HERO_RENAME, PLAY_HEROES, PLAY_JOIN, PLAY_JOIN_CODE, PLAY_JOIN_STATUS,
    PLAY_ROOM, PLAY_SEAT_ACTION, PLAY_SEAT_HOST, PLAY_SEAT_HOST_BATTLE,
    PLAY_SEAT_HOST_BATTLE_FINISH, PLAY_SEAT_POOL, PLAY_SEAT_POOL_CONTRIBUTE, PLAY_SEAT_PRIVACY,
    PLAY_SEAT_TRANSCRIBE, PLAY_SEAT_VIEW,
};
use df_playground::seat::wire::{
    PLAY_SEAT_CLUES_COMBINE, PLAY_SEAT_CLUES_DELETE, PLAY_SEAT_CLUES_ILLUSTRATE,
    PLAY_SEAT_CLUES_RESTORE, PLAY_SEAT_VISUAL_MODE,
};

use crate::state::AppState;

mod clues_routes;
#[cfg(feature = "dev-surfaces")]
mod dev;
mod helpers;
mod heroes_routes;
mod host_routes;
mod join;
mod lobby_routes;
mod play_routes;
mod pool_routes;
mod saves_routes;
mod view_builder;

#[cfg(feature = "dev-surfaces")]
pub(crate) use self::dev::dev_router;
#[cfg(feature = "dev-surfaces")]
pub(crate) use self::join::release_ephemeral_battle_seats;

pub(crate) use self::clues_routes::auto_illustrate_clue;
pub(crate) use self::helpers::{check_sliding_window, holds, rate_limited_response, still_holds};
pub(crate) use self::join::auto_open_host_pool_from_grant;
#[cfg(test)]
pub(crate) use self::lobby_routes::start_party;
#[cfg(test)]
pub(crate) use self::play_routes::roleplay_indicator_edit;
pub(crate) use self::play_routes::show_player_action_indicator;
pub(crate) use self::view_builder::{
    build_seat_view, hero_name, known_to, label_for, party_personas, speaker_name, table_players,
    title_slug,
};

use self::clues_routes::{
    seat_clue_combine, seat_clue_delete, seat_clue_illustrate, seat_clue_restore,
};
use self::heroes_routes::{
    hero_account_link, hero_chronicle, hero_delete, hero_export, hero_import, hero_rename, heroes,
};
use self::host_routes::{
    host_claim, host_finish_battle, host_kick_seat, host_launch_battle, host_skip_seat,
    room_privacy, seat_roll_initiative, seat_visual_mode,
};
use self::join::{hello, join, join_code_check, join_status, room};
use self::play_routes::{seat_action, seat_transcribe};
use self::pool_routes::{seat_pool, seat_pool_contribute};
use self::view_builder::seat_view;

#[cfg(feature = "dev-surfaces")]
use self::helpers::checked_name;
#[cfg(any(feature = "dev-surfaces", test))]
use self::helpers::now_ms;
#[cfg(any(feature = "dev-surfaces", test))]
use self::host_routes::host_choice;
#[cfg(feature = "dev-surfaces")]
use self::join::record_seated;
#[cfg(feature = "dev-surfaces")]
use self::lobby_routes::leave;
#[cfg(feature = "dev-surfaces")]
use self::view_builder::seat_hero_name;
#[cfg(feature = "dev-surfaces")]
use super::scenario;

#[cfg(test)]
use self::helpers::{MAX_HERO_IMPORTS_PER_WINDOW, RATE_LIMIT_PRUNE_THRESHOLD, caller_address};
#[cfg(test)]
use self::host_routes::revoke_kicked_seat_in_play;
#[cfg(test)]
use self::join::{is_host_grant_authorized, rejoin};

#[cfg(all(test, feature = "dev-surfaces"))]
use self::join::seat_guest;
#[cfg(all(test, feature = "dev-surfaces"))]
use self::lobby_routes::{choose_hero, lobby_step};
#[cfg(all(test, feature = "dev-surfaces"))]
use self::play_routes::{act, once};
#[cfg(all(test, feature = "dev-surfaces"))]
use self::view_builder::story_of;

/// The addresses of the seat dev routes (loopback only).
pub mod path {
    /// The seat book, the friends book and the requests waiting (GET).
    pub const PLAYERS: &str = "/dev/players";
    /// POST a `FriendAdd`.
    pub const FRIEND_ADD: &str = "/dev/players/friends/add";
    /// POST a `FriendRemove`.
    pub const FRIEND_REMOVE: &str = "/dev/players/friends/remove";
    /// POST an `ApprovalAnswer`: the friend takes a seat.
    pub const APPROVE: &str = "/dev/players/approve";
    /// POST an `ApprovalAnswer`: the friend is told no.
    pub const REFUSE: &str = "/dev/players/refuse";
    /// POST a `HeroAdd`.
    pub const HERO_ADD: &str = "/dev/players/heroes/add";
    /// POST a `PersonaBind`: the character the hero at a seat plays.
    pub const PERSONA: &str = "/dev/players/persona";
    /// POST an `AskSet`: what the table asks a seat now.
    pub const ASK: &str = "/dev/players/ask";
    /// POST an `AskClear`: the table stops asking a seat.
    pub const ASK_CLEAR: &str = "/dev/players/ask/clear";
    /// POST a `SeatNote`: a word from the table for a seat, until its next ask.
    pub const NOTE: &str = "/dev/players/note";
    /// POST an `InboxWait`: the next line a seat says (a long poll).
    pub const INBOX: &str = "/dev/players/inbox";
    /// POST a `SeatRemove`: the seat leaves the table and the book.
    pub const SEAT_REMOVE: &str = "/dev/players/seats/remove";
    /// POST: seeds 6 ready-to-play shared starter heroes for instant 1-6 player onboarding.
    #[cfg(feature = "dev-surfaces")]
    pub const SEED_STARTERS: &str = "/dev/players/seed-starters";
    /// POST a `HostPromote`: promotes a seated player to host (dev only).
    #[cfg(feature = "dev-surfaces")]
    pub const HOST: &str = "/dev/players/host";
    /// POST a `StartAdventure`: starts a new adventure as the current host (dev only).
    #[cfg(feature = "dev-surfaces")]
    pub const START_ADVENTURE: &str = "/dev/players/start";
    /// POST a `HostSeatTarget`: host phone skips an AFK seat's open ask/roll.
    pub const PLAY_SEAT_HOST_SKIP: &str = "/play/seat/host/skip";
    /// POST a `HostSeatTarget`: host phone removes/kicks another seat from the table.
    pub const PLAY_SEAT_HOST_KICK: &str = "/play/seat/host/kick";
    /// POST optional battle launch JSON: any seated player rolls initiative to launch a 3D battle.
    pub const PLAY_SEAT_BATTLE_INITIATIVE: &str = "/play/seat/battle/initiative";
    /// POST a `RunnerResumeState`: checkpoints the running story adventure on disk.
    pub const SAVE: &str = "/dev/players/save";
    /// GET: lists saved adventures and their available dev rewind points.
    pub const SAVES: &str = "/dev/players/saves";
    /// POST a `RewindRequest`: rewinds a saved adventure to an earlier turn snapshot (dev only).
    pub const REWIND: &str = "/dev/players/rewind";
}

/// The phone's seat routes, for the player listener and the loopback listener.
pub(crate) fn player_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route(PLAY_ROOM, get(room))
        .route(PLAY_HELLO, post(hello))
        .route(PLAY_JOIN, post(join))
        .route(PLAY_JOIN_CODE, post(join_code_check))
        .route(PLAY_JOIN_STATUS, get(join_status))
        .route(PLAY_HEROES, get(heroes))
        .route(PLAY_HERO_CHRONICLE, post(hero_chronicle))
        .route(PLAY_HERO_RENAME, post(hero_rename))
        .route(PLAY_HERO_DELETE, post(hero_delete))
        .route(PLAY_HERO_EXPORT, post(hero_export))
        .route(PLAY_HERO_IMPORT, post(hero_import))
        .route(PLAY_HERO_ACCOUNT, post(hero_account_link))
        .route(PLAY_SEAT_VIEW, get(seat_view))
        .route(PLAY_SEAT_ACTION, post(seat_action))
        .route(PLAY_SEAT_POOL, get(seat_pool))
        .route(PLAY_SEAT_POOL_CONTRIBUTE, post(seat_pool_contribute))
        .route(PLAY_SEAT_PRIVACY, post(room_privacy))
        .route(PLAY_SEAT_VISUAL_MODE, post(seat_visual_mode))
        .route(PLAY_SEAT_HOST, post(host_claim))
        .route(path::PLAY_SEAT_HOST_SKIP, post(host_skip_seat))
        .route(path::PLAY_SEAT_HOST_KICK, post(host_kick_seat))
        .route(PLAY_SEAT_HOST_BATTLE, post(host_launch_battle))
        .route(PLAY_SEAT_HOST_BATTLE_FINISH, post(host_finish_battle))
        .route(
            path::PLAY_SEAT_BATTLE_INITIATIVE,
            post(seat_roll_initiative),
        )
        .route(PLAY_SEAT_CLUES_DELETE, post(seat_clue_delete))
        .route(PLAY_SEAT_CLUES_RESTORE, post(seat_clue_restore))
        .route(PLAY_SEAT_CLUES_COMBINE, post(seat_clue_combine))
        .route(PLAY_SEAT_CLUES_ILLUSTRATE, post(seat_clue_illustrate))
        // A recording is larger than any other body a phone sends: its route takes the speech
        // service's own bound.
        .route(
            PLAY_SEAT_TRANSCRIBE,
            post(seat_transcribe).layer(axum::extract::DefaultBodyLimit::max(
                crate::guard::recording_limit(PLAY_SEAT_TRANSCRIBE),
            )),
        )
        .with_state(Arc::clone(&state))
        // A seat's hero build after Lock in, on both listeners like the seat's other routes.
        .merge(crate::creation::routes::player_router(Arc::clone(&state)))
        // A seat's roll of its hero sheet's checks, likewise.
        .merge(crate::persona::check::seat_router(state))
}

#[cfg(all(test, feature = "dev-surfaces"))]
mod holder_tests;
#[cfg(all(test, not(feature = "dev-surfaces")))]
mod production_tests;
#[cfg(test)]
mod rate_limit_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod routes_tests;
