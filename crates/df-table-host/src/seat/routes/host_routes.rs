//! Host controls and 3D battle routes: TV visual display mode, room privacy, host home-menu
//! navigation (`host_choice`), host claim, skip/kick seat moderation, host battle launch/finish,
//! and player-initiated battle initiative.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use df_playground::home::change::HomeEdit;
use df_playground::overlay::Edit;
use df_playground::scene::SceneChange;
use df_playground::seat::wire::{
    HostChoice, HostClaimReply, HostClaimRequest, RoomPrivacyReply, RoomPrivacyRequest,
    SeatIntentReply, TvScreen, VisualModeReply, VisualModeRequest,
};

use super::helpers::{
    admit, answer_code_route, answer_phone, authenticate_seat_or_cookie, authenticated_host_seat,
    authenticated_seat, caller_address, check_seat_custody, is_table_gathering,
    json_error_response, now_ms, read_json_or_error, refresh_existing_checkpoint, require_host,
};
use super::lobby_routes::leave;
use super::saves_routes::{ensure_checkpoint_saved_for_continue, pause_save_standalone};
use super::view_builder::seat_hero_name;
use crate::dev_http::{RouteError, read_body};
use crate::seat::HostTake;
use crate::seat::book::Book;
use crate::seat::request::SeatError;
use crate::seat::{scenario, table};
use crate::state::AppState;

/// `POST PLAY_SEAT_VISUAL_MODE`: switches the TV visual display mode (`full_frame`, `collage_pip`,
/// or `collage_strip`), persists it to `live-state.json` when active, and immediately updates the
/// TV storyboard overlay (`SceneChange::Storyboard`). Host-only (`not_host` otherwise).
pub(super) async fn seat_visual_mode(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let record = authenticated_seat(&state, &headers).await?;
        let ask: VisualModeRequest = read_body(body).map_err(SeatError::from)?;
        require_host(&state, "visual_mode", record.seat)?;
        let board = state.narrative().set_visual_mode(ask.mode);
        let _ = crate::playground::apply_scene_changes(
            &state,
            vec![SceneChange::Storyboard {
                board: board.clone(),
            }],
        )
        .await;
        refresh_existing_checkpoint(&state);
        state.announce_change();
        state.record_line_and_echo(format!(
            "SEAT visual_mode seat={} mode={} insets={}",
            record.seat,
            ask.mode.key(),
            board.insets.len()
        ));
        Ok::<_, SeatError>(VisualModeReply { mode: ask.mode })
    }
    .await;
    answer_phone(&state, result)
}

/// `POST PLAY_SEAT_PRIVACY`: toggles whether the TV lobby hides both the room join code and QR
/// code for private viewings or streaming.
pub(super) async fn room_privacy(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let record = authenticated_seat(&state, &headers).await?;
        let ask: RoomPrivacyRequest = read_body(body).map_err(SeatError::from)?;
        require_host(&state, "privacy", record.seat)?;
        let private = state.seats().set_room_private(ask.private);
        state.record_line(format!(
            "SEAT room_privacy seat={} private={private}",
            record.seat
        ));
        crate::seat::lobby::show(&state).await;
        Ok::<_, SeatError>(RoomPrivacyReply { private })
    }
    .await;
    answer_phone(&state, result)
}

/// The TV's focus moves to the home menu item `focus` (`nav:1` to `nav:5`), through the
/// playground's one change path. The TV's answer, for the caller's line.
async fn focus_home(state: &AppState, focus: &str) -> String {
    let edit = HomeEdit::Focus {
        id: Edit::Set(focus.to_owned()),
    };
    crate::playground::apply_scene_changes(state, vec![SceneChange::Home { edit }])
        .await
        .map_or_else(
            |error| error.status.as_u16().to_string(),
            |_| "shown".to_owned(),
        )
}

/// `SeatAction::Host`: a choice of the host menu, from the host only (`not_host` otherwise). Each
/// moves the TV's focus to its item of the home menu while the home screen is up; Join session
/// opens the lobby (`room::open_lobby`); New adventure keeps the TV on the home screen while the
/// host chooses (`adventure`: a pick opens the lobby); Home takes the lobby off and shows the home
/// screen again, until the game starts (`game_started`); Continue has no saved adventure to open
/// yet (`nothing_to_continue`). Seats and the room code are never reset. One `SEAT host_choice
/// seat= choice= tv=` line, or `SEAT host_choice refused reason= seat= choice=`.
pub(super) async fn host_choice(
    state: &Arc<AppState>,
    seat: u64,
    choice: HostChoice,
    text: Option<String>,
) -> Result<HostChoice, SeatError> {
    let refuse = |error: SeatError| {
        state.record_line(format!(
            "SEAT host_choice refused reason={} seat={seat} choice={}",
            error.key(),
            choice.key()
        ));
        error
    };
    check_seat_custody(state, seat).await.map_err(refuse)?;
    if state.seats().host_seat() != Some(seat) {
        return Err(refuse(SeatError::NotHost));
    }
    let gathering = crate::seat::lobby::gathering(state).await;
    let on_home = crate::seat::lobby::tv_screen_of(state, gathering) == TvScreen::Home;
    let mut tv = String::new();
    match choice {
        HostChoice::Continue => {
            if !gathering {
                return Err(refuse(SeatError::GameStarted));
            }
            if on_home {
                focus_home(state, "nav:1").await;
            }
            let _ = ensure_checkpoint_saved_for_continue(state).await;
            crate::seat::adventure::open_continue(state)
                .await
                .map_err(refuse)?;
        }
        HostChoice::ResumeSave => {
            if !gathering {
                return Err(refuse(SeatError::GameStarted));
            }
            crate::seat::adventure::choose_resume(state, seat, text, on_home)
                .await
                .map_err(refuse)?;
        }
        HostChoice::DeleteSave => {
            if !gathering {
                return Err(refuse(SeatError::GameStarted));
            }
            crate::seat::adventure::delete_saved(state, seat, text)
                .await
                .map_err(refuse)?;
        }
        HostChoice::PauseSave => {
            if let Some(scenario) = state.seats().scenario() {
                if gathering && scenario.party().await.is_empty() {
                    return Err(refuse(SeatError::NothingToContinue));
                }
                scenario::pause_save(state, scenario)
                    .await
                    .map_err(refuse)?;
                crate::seat::live_state::clear_checkpoint(state);
            } else {
                pause_save_standalone(state, seat, gathering)
                    .await
                    .map_err(refuse)?;
            }
        }
        HostChoice::NewAdventure => {
            if !gathering {
                return Err(refuse(SeatError::GameStarted));
            }
            // The TV stays on the home screen, on New Adventure, while the host chooses.
            if on_home {
                focus_home(state, "nav:2").await;
            }
            crate::seat::adventure::new_adventure(state, seat, on_home)
                .await
                .map_err(refuse)?;
        }
        HostChoice::JoinSession => {
            if !gathering {
                return Err(refuse(SeatError::GameStarted));
            }
            if on_home {
                crate::seat::room::open_lobby(state).await;
            }
        }
        HostChoice::FreeRoam
        | HostChoice::Story
        | HostChoice::Sampler
        | HostChoice::RollA
        | HostChoice::RollB
        | HostChoice::Custom
        | HostChoice::AcceptStory
        | HostChoice::RewriteStory
        | HostChoice::Reroll
        | HostChoice::Back => {
            if !gathering {
                return Err(refuse(SeatError::GameStarted));
            }
            crate::seat::adventure::choose(state, seat, choice, text, on_home)
                .await
                .map_err(refuse)?;
        }
        HostChoice::Characters | HostChoice::Settings => {
            if on_home {
                let focus = if choice == HostChoice::Characters {
                    "nav:4"
                } else {
                    "nav:5"
                };
                tv = focus_home(state, focus).await;
            }
        }
        HostChoice::Home => {
            if !gathering {
                return Err(refuse(SeatError::GameStarted));
            }
            if !on_home {
                crate::seat::room::take_lobby_down(state).await;
                if let Err(error) = crate::seat::lobby::show_home(state).await {
                    tv = error.status().as_u16().to_string();
                }
            }
        }
    }
    let shown = crate::seat::lobby::tv_screen_of(state, crate::seat::lobby::gathering(state).await);
    state.record_line(format!(
        "SEAT host_choice seat={seat} choice={} tv={}",
        choice.key(),
        if tv.is_empty() || tv == "shown" {
            shown.key()
        } else {
            tv.as_str()
        }
    ));
    Ok(choice)
}

/// `POST PLAY_SEAT_HOST`: a seated phone sends the host key of the host link. A wrong key is
/// `host_key_mismatch` and a try inside the address's wait `too_many_guesses`, both counted as a
/// wrong room code is (`admit`); another seat hosting is `host_taken`; the host again is answered
/// as the first time. The TV stays on the home screen until the host chooses (`host_choice`). One
/// `SEAT host claimed seat=` or `SEAT host refused reason=wrong_key|taken|too_many_guesses` line.
pub(super) async fn host_claim(
    State(state): State<Arc<AppState>>,
    connection: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let address = caller_address(connection, &headers);
    let result = async {
        let record = authenticated_seat(&state, &headers).await?;
        let HostClaimRequest { key } = read_body(body).map_err(SeatError::from)?;
        admit(
            &state,
            "host",
            state.seats().check_host_key(&address, &key),
            ("wrong_key", SeatError::HostKeyMismatch),
        )?;
        match state.seats().claim_host(record.seat).await? {
            HostTake::Taken => {
                state.record_line(format!(
                    "SEAT host refused reason=taken seat={}",
                    record.seat
                ));
                return Err(SeatError::HostTaken);
            }
            HostTake::Already => {}
            HostTake::Claimed => {
                state.record_line(format!("SEAT host claimed seat={}", record.seat));
            }
        }
        Ok::<_, SeatError>(HostClaimReply {})
    }
    .await;
    answer_code_route(&state, result)
}

/// Request body for host seat controls (`PLAY_SEAT_HOST_SKIP` and `PLAY_SEAT_HOST_KICK`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HostSeatTarget {
    seat: u64,
}

/// Reply for host seat controls (`PLAY_SEAT_HOST_SKIP` and `PLAY_SEAT_HOST_KICK`).
#[derive(Debug, serde::Serialize)]
struct HostSeatActionReply {
    seat: u64,
    cleared_ask: bool,
    withdrew_roll: bool,
}

/// `POST PLAY_SEAT_HOST_SKIP`: lets the host seat skip an AFK player's pending ask and roll so
/// a 2-6 player table never stalls for `LEAVE_AFTER`.
pub(super) async fn host_skip_seat(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let record = authenticated_host_seat(&state, &headers).await?;
        let HostSeatTarget { seat } = read_body(body).map_err(SeatError::from)?;
        let known = state
            .seats()
            .open()
            .await?
            .books()
            .record_at(seat)
            .is_some();
        if !known {
            return Err(SeatError::UnknownSeat { seat });
        }
        let cleared_ask = state.seats().talk().skip_seat(seat, now_ms());
        let withdrew_roll = crate::persona::check::withdraw_pending_roll(&state, seat);
        state.seats().notify_said();
        state.record_line_and_echo(format!(
            "SEAT host_skip host={} seat={seat} cleared_ask={cleared_ask} \
             withdrew_roll={withdrew_roll}",
            record.seat
        ));
        Ok::<_, SeatError>(HostSeatActionReply {
            seat,
            cleared_ask,
            withdrew_roll,
        })
    }
    .await;
    answer_phone(&state, result)
}

/// Revokes a kicked seat's bearer key, battle mapping, and live stream sessions during active
/// play while keeping the seat's slot and hero record intact in the story.
pub(super) async fn revoke_kicked_seat_in_play(
    state: &AppState,
    seat: u64,
) -> Result<(), SeatError> {
    {
        let mut open = state.seats().open().await?;
        open.books().revoke_seat_key(seat)?;
        open.save(Book::Seats).await?;
    }
    state.battle_session().remove_seat(seat);
    state.seats().notify_said();
    state.announce_change();
    Ok(())
}

/// `POST PLAY_SEAT_HOST_KICK`: lets the host seat remove a dropped or AFK seat from the table.
pub(super) async fn host_kick_seat(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let record = authenticated_host_seat(&state, &headers).await?;
        let HostSeatTarget { seat } = read_body(body).map_err(SeatError::from)?;
        if seat == record.seat {
            return Err(SeatError::NotApplied);
        }
        let known = state
            .seats()
            .open()
            .await?
            .books()
            .record_at(seat)
            .is_some();
        if !known {
            return Err(SeatError::UnknownSeat { seat });
        }
        let gathering = is_table_gathering(&state).await;
        if gathering {
            match leave(&state, None, seat).await? {
                SeatIntentReply::Applied | SeatIntentReply::Left => {}
                SeatIntentReply::Declined { .. } => return Err(SeatError::NotApplied),
            }
            state.battle_session().remove_seat(seat);
            state.announce_change();
        } else {
            crate::seat::presence::leave_play(&state, seat, now_ms()).await?;
            let _ = crate::persona::check::withdraw_pending_roll(&state, seat);
            revoke_kicked_seat_in_play(&state, seat).await?;
        }
        state.record_line_and_echo(format!(
            "SEAT host_kick host={} seat={seat} gathering={gathering}",
            record.seat
        ));
        Ok::<_, SeatError>(HostSeatActionReply {
            seat,
            cleared_ask: true,
            withdrew_roll: true,
        })
    }
    .await;
    answer_phone(&state, result)
}

/// Optional JSON request body for `POST PLAY_SEAT_HOST_BATTLE`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct HostBattleLaunchBody {
    #[serde(default)]
    scene: Option<String>,
    #[serde(default)]
    preset: Option<String>,
    #[serde(default)]
    title: Option<String>,
}

/// `POST PLAY_SEAT_HOST_BATTLE`: lets the host seat launch a live 3D tactical battle directly from
/// their phone's Host controls drawer.
pub(super) async fn host_launch_battle(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let auth_and_req = async {
        let record = authenticated_host_seat(&state, &headers).await?;
        let parsed: HostBattleLaunchBody = match body {
            Ok(raw) if raw.iter().all(u8::is_ascii_whitespace) => HostBattleLaunchBody::default(),
            other => read_body(other).map_err(SeatError::from)?,
        };
        Ok::<_, SeatError>((record.seat, parsed))
    }
    .await;
    let (host_seat, req) = match auth_and_req {
        Ok(pair) => pair,
        Err(error) => return answer_phone::<()>(&state, Err(error)),
    };
    let launch_req = crate::battle_session::resolve_quick_battle_request(
        req.scene.as_deref(),
        req.preset.as_deref(),
        req.title.as_deref(),
    );
    let level = launch_req.level.clone();
    let preset = launch_req
        .preset
        .as_deref()
        .unwrap_or(crate::battle_session::DEFAULT_BATTLE_PRESET)
        .to_owned();
    match crate::battle_session::launch_battle(&state, launch_req).await {
        Ok(reply) => {
            state.record_line_and_echo(format!(
                "SEAT host_battle_launch host={host_seat} level={level} preset={preset}"
            ));
            (StatusCode::OK, axum::Json(reply)).into_response()
        }
        Err(error) => {
            state.record_line_and_echo(format!(
                "SEAT host_battle_launch_failed host={host_seat} level={level} cause={error}"
            ));
            json_error_response(StatusCode::BAD_GATEWAY, error.to_string())
        }
    }
}

/// `POST PLAY_SEAT_HOST_BATTLE_FINISH`: lets the host seat close an active 3D tactical battle
/// overlay and return TV + phones to tabletop play.
pub(super) async fn host_finish_battle(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    let host_seat = match authenticated_host_seat(&state, &headers).await {
        Ok(record) => record.seat,
        Err(error) => return answer_phone::<()>(&state, Err(error)),
    };
    let reply = crate::battle_session::finish_battle(&state, None).await;
    state.record_line_and_echo(format!("SEAT host_battle_finish host={host_seat}"));
    (StatusCode::OK, axum::Json(reply)).into_response()
}

/// `POST path::PLAY_SEAT_BATTLE_INITIATIVE`: allows any seated player in live play to roll
/// initiative and launch a 3D tactical battle immediately (`ALPHA-129`).
pub(super) async fn seat_roll_initiative(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let caller = match authenticate_seat_or_cookie(&state, &headers).await {
        Ok(caller) => caller,
        Err((status, msg)) => return json_error_response(status, msg),
    };
    let seat = caller.record.seat;
    let engine = match state.engine() {
        Ok(engine) => engine,
        Err(_) => {
            return json_error_response(
                StatusCode::CONFLICT,
                "The table is not playing right now.",
            );
        }
    };
    let view = match table::quiet_view(engine, seat).await {
        Ok(view) => view,
        Err(error) => {
            state.record_line(format!("SEAT refused reason={}", error.key()));
            return json_error_response(StatusCode::FORBIDDEN, error.to_string());
        }
    };
    if table::is_gathering(&view) {
        return json_error_response(
            StatusCode::CONFLICT,
            "Start the adventure before rolling initiative.",
        );
    }
    if !table::is_seated(&view) {
        return json_error_response(
            StatusCode::FORBIDDEN,
            "Your seat is not currently seated at the table.",
        );
    }
    let req: HostBattleLaunchBody = match body {
        Ok(raw) if raw.iter().all(u8::is_ascii_whitespace) => HostBattleLaunchBody::default(),
        other => match read_json_or_error(&state, other) {
            Ok(parsed) => parsed,
            Err((status, msg)) => return json_error_response(status, msg),
        },
    };
    let hero = match state.seats().open().await {
        Ok(mut open) => seat_hero_name(open.books(), seat),
        Err(_) => caller.record.name.clone(),
    };
    let opening_beat = format!("{hero} rolls Initiative — steel flashes as combat erupts!");
    match crate::battle_session::launch_quick_battle(
        &state,
        req.scene.as_deref(),
        req.preset.as_deref(),
        req.title.as_deref(),
        Some(&opening_beat),
    )
    .await
    {
        Ok(reply) => {
            let level = reply
                .battle
                .as_ref()
                .map_or("-", |battle| battle.level.as_str());
            state.record_line_and_echo(format!("SEAT battle_initiative seat={seat} level={level}"));
            (StatusCode::OK, axum::Json(reply)).into_response()
        }
        Err(crate::battle_session::BattleSessionError::AlreadyActive) => {
            json_error_response(StatusCode::CONFLICT, "A 3D battle is already in progress.")
        }
        Err(error) => {
            state.record_line_and_echo(format!(
                "SEAT battle_initiative_failed seat={seat} cause={error}"
            ));
            json_error_response(StatusCode::BAD_GATEWAY, error.to_string())
        }
    }
}
