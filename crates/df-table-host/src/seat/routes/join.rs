//! Room discovery, phone greeting (`PLAY_HELLO`), room-code verification (`PLAY_JOIN_CODE`),
//! seating and rejoining (`PLAY_JOIN`, `PLAY_JOIN_STATUS`), and session-cookie issuance.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, HeaderValue};
use axum::response::Response;
use serde::Deserialize;

use df_playground::overlay::Edit;
use df_playground::seat::wire::{
    CodeCheck, CodeTaken, HelloReply, JoinRequest, JoinStatus, RoomReply, RoomState, SeatCard,
};

use super::helpers::{
    admit_code, answer_code_route, answer_phone, caller_address, checked_name, gated, now_ms,
};
use super::view_builder::table_players;
use crate::dev_http::{read_body, reply};
use crate::engine::EngineHandle;
use crate::engine::request::AudienceSpec;
use crate::seat::HostTake;
use crate::seat::book::{Book, Books, Holder};
use crate::seat::key::KeyHash;
use crate::seat::request::SeatError;
use crate::seat::table;
use crate::state::AppState;

/// The body of `PLAY_HELLO`: nothing but the key in its header.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HelloBody {}

/// Initial Shared Session Compute Authorization automatically transferred from a Host's seeded
/// account credit balance when opening a session whose pool starts at zero (`$5.00`).
pub(crate) const HOST_AUTO_OPEN_POOL_MICRO_USD: u64 = 5_000_000;

/// Seeds a verified Host's closed-loop account credit balance (clamped to
/// [`crate::spend::MAX_SESSION_POOL_MICRO_USD`]) and, ONLY when this session's pool has never
/// been funded (`pool_balance_micro_usd == 0` and `total_contributed_micro_usd == 0`),
/// idempotently authorizes the initial Shared Session Compute Authorization
/// ([`HOST_AUTO_OPEN_POOL_MICRO_USD`]).
pub(crate) fn auto_open_host_pool_from_grant(
    state: &AppState,
    account_id: &str,
    balance_micro_usd: u64,
    source: &str,
) {
    let summary = state.spend().summary();
    if summary.pool_balance_micro_usd != 0 || summary.total_contributed_micro_usd != 0 {
        return;
    }
    let clamped = balance_micro_usd.min(crate::spend::MAX_SESSION_POOL_MICRO_USD);
    let initial_cents =
        clamped.min(HOST_AUTO_OPEN_POOL_MICRO_USD) / df_commerce::margin::MICRO_USD_PER_CENT;
    if initial_cents == 0 {
        return;
    }
    if state
        .spend()
        .seed_account_balance_if_unset(account_id, clamped)
    {
        state.record_line(format!(
            "SEAT account_balance_seeded source={source} payer={account_id} \
             balance_micro_usd={clamped}"
        ));
    }
    let op_id = format!("auto-open-host-{account_id}");
    match state
        .spend()
        .contribute_idempotent(account_id, initial_cents, Some(&op_id))
    {
        Ok(snapshot) => {
            state.record_line_and_echo(format!(
                "SEAT pool_auto_authorized source={source} payer={account_id} \
                 amount_cents={initial_cents} pool_balance_micro_usd={}",
                snapshot.pool_balance_micro_usd
            ));
        }
        Err(error) => {
            state.record_line(format!(
                "SEAT pool_auto_authorize_skipped source={source} payer={account_id} \
                 reason={error:?}"
            ));
        }
    }
}

/// Name assigned to ephemeral dev-only auto-seated Playground battle preview phones so they can be
/// vacated cleanly when switching back to `ui_home` or tabletop scenarios without touching real
/// players.
#[cfg(feature = "dev-surfaces")]
const EPHEMERAL_BATTLE_SEAT_NAME: &str = "Battle Player";

#[cfg(feature = "dev-surfaces")]
fn is_ephemeral_battle_seat(record: &crate::seat::book::SeatRecord) -> bool {
    record.holder == Holder::Guest
        && record.name == EPHEMERAL_BATTLE_SEAT_NAME
        && record.hero.is_none()
}

/// Vacates any ephemeral auto-seated Playground battle preview seats so switching away from
/// `battle_scene` (e.g. to `ui_home` / `painters_day`) immediately restores the regular mobile
/// controls without leaving a synthetic `"Battle Player"` seat behind.
#[cfg(feature = "dev-surfaces")]
pub(crate) async fn release_ephemeral_battle_seats(state: &AppState) -> usize {
    let Ok(mut open) = state.seats().open().await else {
        return 0;
    };
    let targets: Vec<u64> = open
        .books()
        .records()
        .iter()
        .filter(|record| is_ephemeral_battle_seat(record))
        .map(|record| record.seat)
        .collect();
    if targets.is_empty() {
        return 0;
    }
    let engine = state.engine().ok();
    let mut released = 0usize;
    for seat in &targets {
        if let Some(engine) = &engine
            && let Ok(view) = table::quiet_view(engine, *seat).await
            && table::is_seated(&view)
        {
            let _ = table::act(engine, *seat, df_table::lobby::LobbyAction::Leave).await;
        }
        open.books().free(*seat);
        state.seats().release_host(*seat);
        released += 1;
    }
    let _ = state.seats().promote_fifo_host(open.books());
    let _ = open.save(Book::Seats).await;
    drop(open);
    for seat in targets {
        state.seats().talk().forget_seat(seat);
        let _ = crate::creation::release_seat(state, seat).await;
    }
    state.announce_change();
    state.record_line(format!("SEAT ephemeral_battle_released count={released}"));
    released
}

/// The adventure the TV's landing page shows now: its title and picture.
fn adventure(state: &AppState) -> (Option<String>, Option<String>) {
    let Edit::Set(home) = state.playground().snapshot().scene.home else {
        return (None, None);
    };
    let Some(adventure) = home.adventure else {
        return (None, None);
    };
    let title = Some(adventure.title).filter(|title| !title.is_empty());
    (title, adventure.picture)
}

/// `GET PLAY_ROOM`.
pub(super) async fn room(State(state): State<Arc<AppState>>) -> Response {
    let result = async {
        let records = state.seats().open().await?.books().records().to_vec();
        // A table that cannot be read has nobody at it: the room then says it is closed.
        let players = table_players(&state, &records, None)
            .await
            .map(|players| {
                players
                    .into_iter()
                    .filter(|player| player.present)
                    .map(|player| player.name)
                    .collect()
            })
            .unwrap_or_default();
        // `closed` says one thing only: no table was opened in this run. A table that ran and
        // stopped is refused `TableClosed`, and one whose state cannot be read is refused as the
        // engine's trouble: the phone never takes either for a table not open yet.
        let room = match state.engine() {
            Ok(engine) => match engine.intent_view(AudienceSpec::Tv).await {
                Ok(view) if table::is_gathering(&view) => RoomState::Gathering,
                Ok(_) => RoomState::Playing,
                Err(cause) => return Err(SeatError::from(cause)),
            },
            Err(crate::engine::report::EngineError::Stopped) => RoomState::Closed,
            Err(cause) => return Err(SeatError::Engine { cause }),
        };
        let (adventure, picture) = adventure(&state);
        Ok::<_, SeatError>(RoomReply {
            adventure,
            picture,
            players,
            state: room,
        })
    }
    .await;
    answer_phone(&state, result)
}

/// `POST PLAY_HELLO`.
pub(super) async fn hello(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let key = KeyHash::from_headers(&headers)?;
        let HelloBody {} = read_body(bytes)?;
        let mut open = state.seats().open().await?;
        // The friends book is the dev stand-in for accounts (#1848): a production host offers none.
        #[cfg(feature = "dev-surfaces")]
        let friends = open.books().friend_cards();
        #[cfg(not(feature = "dev-surfaces"))]
        let friends = Vec::new();
        let Some(record) = open.books().seat_of(&key).cloned() else {
            #[cfg(feature = "dev-surfaces")]
            if state.battle_session().status().active {
                drop(open);
                if let Ok(JoinStatus::Seated { seat }) =
                    seat_guest(&state, &key, EPHEMERAL_BATTLE_SEAT_NAME).await
                {
                    state.record_line(format!(
                        "SEAT hello auto_seated_for_battle seat={}",
                        seat.seat
                    ));
                    return Ok(HelloReply::Seated { seat });
                }
                return Ok(HelloReply::Unknown { friends });
            }
            state.record_line("SEAT hello known=no".to_owned());
            return Ok(HelloReply::Unknown { friends });
        };
        #[cfg(feature = "dev-surfaces")]
        if !state.battle_session().status().active && is_ephemeral_battle_seat(&record) {
            drop(open);
            let _ = release_ephemeral_battle_seats(&state).await;
            state.record_line("SEAT hello ephemeral_battle_cleared".to_owned());
            return Ok(HelloReply::Unknown { friends });
        }
        let seat = record.seat;
        let unknown = HelloReply::Unknown {
            friends: friends.clone(),
        };
        let built = async {
            let view = table::quiet_view(state.engine()?, record.seat).await?;
            let seated = table::is_seated(&view);
            state.record_line(format!(
                "SEAT hello known=yes seat={} seated={}",
                record.seat,
                if seated { "yes" } else { "no" }
            ));
            // A phone whose key holds a seat goes straight back to it: the table seats it again by
            // itself (the host restarted). Only when that is refused does it ask to continue.
            if !seated {
                drop(open);
                return match rejoin(&state, &key).await {
                    Ok(JoinStatus::Seated { seat }) => Ok(HelloReply::Seated { seat }),
                    // A seat that is held is not a refusal to seat it: the phone is told to wait.
                    Err(error @ SeatError::Engine { .. }) if error.is_withheld() => Err(error),
                    refused => {
                        state.record_line(format!(
                            "SEAT hello rejoin_refused seat={} error={}",
                            record.seat,
                            refused.err().map_or("not_seated", |error| error.key())
                        ));
                        let mut open = state.seats().open().await?;
                        Ok(HelloReply::Returning {
                            seat: open.books().card_of(&record),
                            friends,
                        })
                    }
                };
            }
            open.books().touch(&key, now_ms());
            open.save(Book::Seats).await?;
            Ok::<_, SeatError>(HelloReply::Seated {
                seat: open.books().card_of(&record),
            })
        }
        .await;
        match gated(&state, &key, seat, built).await {
            // The seat changed hands while the welcome was made: the key holds none now.
            Err(SeatError::UnknownKey) => {
                state.record_line("SEAT hello known=no".to_owned());
                Ok(unknown)
            }
            answer => answer,
        }
    }
    .await;
    let is_seated = matches!(result, Ok(HelloReply::Seated { .. }));
    let mut response = answer_phone(&state, result);
    if is_seated {
        attach_seat_key_cookie(&state, &headers, &mut response);
    }
    response
}

/// Sets a session-scoped `HttpOnly; SameSite=Strict` `df_seat_key` cookie on seated `PLAY_HELLO`
/// and `PLAY_JOIN` responses so browser WebSocket upgrades (`WatchFrame`, `WatchSeat`) authenticate
/// as the player's seat instead of sharing the per-IP unauthenticated tunnel bucket (`ALPHA-024`).
fn attach_seat_key_cookie(state: &AppState, headers: &HeaderMap, response: &mut Response) {
    let Some(raw_key) = crate::state::seat_key_from_headers(headers) else {
        return;
    };
    if !df_playground::seat::wire::is_seat_key(raw_key) {
        return;
    }
    let path = match state.session_id() {
        Some(sid) => format!("/s/{sid}"),
        None => "/".to_owned(),
    };
    let secure = if state.audience_is_https() {
        "; Secure"
    } else {
        ""
    };
    let cookie = format!(
        "{}={raw_key}; Path={path}; HttpOnly; SameSite=Strict{secure}",
        crate::state::SEAT_KEY_COOKIE
    );
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response
            .headers_mut()
            .append(axum::http::header::SET_COOKIE, value);
    }
}

fn join_kind(request: &JoinRequest) -> &'static str {
    match request {
        JoinRequest::Returning => "returning",
        JoinRequest::Guest { .. } => "guest",
        JoinRequest::Friend { .. } => "friend",
        JoinRequest::Account { .. } => "account",
    }
}

/// The room code a new way in carries; none for coming back to the key's own seat.
fn join_code(request: &JoinRequest) -> Option<&str> {
    match request {
        JoinRequest::Returning => None,
        JoinRequest::Guest { code, .. }
        | JoinRequest::Friend { code, .. }
        | JoinRequest::Account { code, .. } => Some(code),
    }
}

/// `POST PLAY_JOIN_CODE`: whether the room code typed at Next is the table's, checked as a join
/// checks it (`admit_code`), so the phone asks again before the player names themselves. One
/// `SEAT code taken` line when it is.
pub(super) async fn join_code_check(
    State(state): State<Arc<AppState>>,
    connection: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let address = caller_address(connection, &headers);
    let result = read_body::<CodeCheck>(bytes)
        .map_err(SeatError::from)
        .and_then(|CodeCheck { code }| admit_code(&state, "code", &address, &code))
        .map(|()| {
            state.record_line("SEAT code taken".to_owned());
            CodeTaken {}
        });
    answer_code_route(&state, result)
}

/// `POST PLAY_JOIN`. A new way in must carry the room code (unless presenting a signed `DFACCT1:`
/// account grant explicitly bound to this exact session): a wrong code, or any inside the
/// address's wait after one, is refused at once (`admit_code`).
pub(super) async fn join(
    State(state): State<Arc<AppState>>,
    connection: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let address = caller_address(connection, &headers);
    let result = async {
        let key = KeyHash::from_headers(&headers)?;
        let request: JoinRequest = read_body(bytes)?;
        state.record_line(format!("SEAT join_requested kind={}", join_kind(&request)));
        match request {
            JoinRequest::Account { code, token } => {
                let Some(secret) = state.account_secret() else {
                    return Err(SeatError::AccountsNotAvailable);
                };
                let raw_token = token
                    .filter(|text| !text.trim().is_empty())
                    .or_else(|| {
                        headers
                            .get(df_playground::path::LINK_HEADER)
                            .and_then(|value| value.to_str().ok())
                            .map(str::to_owned)
                    })
                    .ok_or(SeatError::NotApplied)?;
                let claims = df_campaign::account_grant::verify(&secret, &raw_token, now_ms())
                    .map_err(|_| SeatError::NotApplied)?;
                let expected = expected_table_id(&state);
                let bound_to_this_session = match (expected.as_deref(), claims.table_id.as_deref())
                {
                    (Some(expected_id), Some(claimed_id)) => {
                        if !crate::seat::room::constant_time_eq(
                            expected_id.as_bytes(),
                            claimed_id.as_bytes(),
                        ) {
                            // Strictly refuse a grant minted for a different session.
                            return Err(SeatError::NotApplied);
                        }
                        true
                    }
                    (None, Some(_)) => false,
                    (_, None) => false,
                };
                if !bound_to_this_session || !code.trim().is_empty() {
                    admit_code(&state, "join", &address, &code)?;
                }
                let name = checked_name(&claims.display_name)?;
                seat_account(
                    &state,
                    &key,
                    name,
                    claims.account_id,
                    claims.role,
                    claims.table_id.as_deref(),
                    claims.account_balance_micro_usd,
                )
                .await
            }
            other => {
                if let Some(code) = join_code(&other) {
                    admit_code(&state, "join", &address, code)?;
                }
                match other {
                    JoinRequest::Returning => rejoin(&state, &key).await,
                    JoinRequest::Guest { name, .. } => {
                        seat_guest(&state, &key, checked_name(&name)?).await
                    }
                    // A friend's profile waits for the host's approval, which only the dev routes
                    // give; the production host has no approval to wait for until accounts exist
                    // (#1848).
                    #[cfg(feature = "dev-surfaces")]
                    JoinRequest::Friend { profile, .. } => {
                        let mut open = state.seats().open().await?;
                        let request = open.books().ask_as_friend(&key, profile, now_ms())?;
                        Ok(JoinStatus::AwaitingApproval { request })
                    }
                    #[cfg(not(feature = "dev-surfaces"))]
                    JoinRequest::Friend { .. } => Err(SeatError::AccountsNotAvailable),
                    JoinRequest::Account { .. } => unreachable!("handled above"),
                }
            }
        }
    }
    .await;
    let is_seated = matches!(result, Ok(JoinStatus::Seated { .. }));
    let mut response = answer_code_route(&state, result);
    if is_seated {
        attach_seat_key_cookie(&state, &headers, &mut response);
    }
    response
}

/// The key's own seat again, seated through the lobby if the table lost it (a restart).
pub(super) async fn rejoin(state: &AppState, key: &KeyHash) -> Result<JoinStatus, SeatError> {
    let mut open = state.seats().open().await?;
    let record = open
        .books()
        .seat_of(key)
        .cloned()
        .ok_or(SeatError::UnknownKey)?;
    let joined = table::sit_down(state.engine()?, record.seat).await?;
    open.books().touch(key, now_ms());
    open.save(Book::Seats).await?;
    state.record_line(format!("SEAT rejoined seat={}", record.seat));
    crate::seat::presence::returned(state, record.seat);
    table::withheld_gate(state.engine()?, record.seat, joined).await?;
    Ok(JoinStatus::Seated {
        seat: open.books().card_of(&record),
    })
}

/// Reclaims the seat already held by `key`, or allocates the first free seat at the table.
async fn allocate_or_reclaim_seat(
    state: &AppState,
    books: &Books,
    engine: &EngineHandle,
    key: &KeyHash,
) -> Result<u64, SeatError> {
    match books.seat_of(key).map(|record| record.seat) {
        Some(seat) => {
            table::sit_down(engine, seat).await?;
            Ok(seat)
        }
        None => {
            let free = books.free_seats();
            let seat = table::take_free_seat(engine, &free).await?;
            state.seats().talk().forget_seat(seat);
            Ok(seat)
        }
    }
}

/// A guest named `name`: the key's own seat when it holds one, else the first free seat.
pub(super) async fn seat_guest(
    state: &AppState,
    key: &KeyHash,
    name: &str,
) -> Result<JoinStatus, SeatError> {
    let mut open = state.seats().open().await?;
    let engine = state.engine()?;
    let seat = allocate_or_reclaim_seat(state, open.books(), engine, key).await?;
    let card = open.books().seat(key, seat, Holder::Guest, name, now_ms());
    open.save(Book::Seats).await?;
    drop(open);
    if state.seats().host_seat().is_none()
        && let Ok(HostTake::Claimed) = state.seats().claim_host(seat).await
    {
        state.record_line(format!("SEAT host claimed seat={seat} source=first_player"));
    }
    if state.playground().snapshot().controls.stt_on {
        state.seats().talk().set_stt(seat, true);
    }
    record_seated(state, &card);
    // Update the TV lobby immediately when a guest takes a seat, before they pick a hero.
    crate::seat::lobby::show(state).await;
    // The book now holds the seat whatever the table did, so the answer is withheld as applied.
    table::withheld_gate(engine, seat, true).await?;
    Ok(JoinStatus::Seated { seat: card })
}

/// Returns this table's configured audience identifier (`DF_TABLE_ID`), if non-empty.
fn local_table_id() -> Option<String> {
    std::env::var(df_campaign::account_grant::TABLE_ID_ENV)
        .ok()
        .map(|raw| raw.trim().to_owned())
        .filter(|id| !id.is_empty())
}

/// Returns the expected table/session identifier for `state`: the per-session `session_id` when
/// running under `/s/<session_id>/...`, else `DF_TABLE_ID` for single-table hosts.
fn expected_table_id(state: &AppState) -> Option<String> {
    state
        .session_id()
        .map(str::to_owned)
        .or_else(local_table_id)
}

/// Whether a verified account grant authorizes taking the host seat on this table: fails closed
/// unless `role == Host` AND the grant carries a non-empty `table_id` matching this table's
/// `DF_TABLE_ID`.
pub(super) fn is_host_grant_authorized(
    role: df_campaign::account_grant::AccountRole,
    token_table_id: Option<&str>,
    expected_table_id: Option<&str>,
) -> bool {
    if role != df_campaign::account_grant::AccountRole::Host {
        return false;
    }
    let Some(expected) = expected_table_id.map(str::trim).filter(|id| !id.is_empty()) else {
        return false;
    };
    let Some(claimed) = token_table_id.map(str::trim).filter(|id| !id.is_empty()) else {
        return false;
    };
    crate::seat::room::constant_time_eq(expected.as_bytes(), claimed.as_bytes())
}

/// An authenticated DungeonFlux account caller (Host or Player): binds `account_id` to their
/// seat so all heroes saved under that account across devices are immediately visible, seeds
/// their closed-loop account credit balance from the signed `DFACCT1:` grant (clamped strictly to
/// the FinCEN pilot cap), automatically authorizes an initial Shared Session Compute Authorization
/// for the Host when the session pool starts at zero, and claims the host seat ONLY when
/// `role == AccountRole::Host`, `token_table_id` matches this table's `DF_TABLE_ID`, and no host
/// is seated yet.
async fn seat_account(
    state: &AppState,
    key: &KeyHash,
    name: &str,
    account_id: String,
    role: df_campaign::account_grant::AccountRole,
    token_table_id: Option<&str>,
    account_balance_micro_usd: Option<u64>,
) -> Result<JoinStatus, SeatError> {
    let mut open = state.seats().open().await?;
    let engine = state.engine()?;
    let seat = if let Some(existing) = open.books().seat_of_account(&account_id) {
        existing.seat
    } else {
        allocate_or_reclaim_seat(state, open.books(), engine, key).await?
    };
    let card = open
        .books()
        .seat_with_account(key, seat, name, account_id.clone(), now_ms());
    open.save(Book::Seats).await?;
    drop(open);
    if state.playground().snapshot().controls.stt_on {
        state.seats().talk().set_stt(seat, true);
    }
    record_seated(state, &card);
    if let Some(balance_micro_usd) = account_balance_micro_usd {
        let clamped = balance_micro_usd.min(crate::spend::MAX_SESSION_POOL_MICRO_USD);
        let seeded = state
            .spend()
            .seed_account_balance_if_unset(&account_id, clamped);
        if seeded {
            let seat = card.seat;
            state.record_line(format!(
                "SEAT account_balance_seeded seat={seat} payer={account_id} \
                 balance_micro_usd={clamped}"
            ));
        }
        if role == df_campaign::account_grant::AccountRole::Host {
            auto_open_host_pool_from_grant(state, &account_id, balance_micro_usd, "host_join");
        }
    }
    let host_authorized =
        is_host_grant_authorized(role, token_table_id, expected_table_id(state).as_deref());
    let claimed_host = if state.seats().host_seat().is_none()
        && let Ok(HostTake::Claimed) = state.seats().claim_host(card.seat).await
    {
        let source = if host_authorized {
            "host_grant"
        } else {
            "first_player"
        };
        state.record_line(format!(
            "SEAT host claimed seat={} source={source}",
            card.seat
        ));
        true
    } else {
        false
    };
    let _ = state.seats().import_account_heroes(key).await;
    state.record_line(format!(
        "SEAT account_seated seat={} role={}",
        card.seat,
        if host_authorized || claimed_host {
            "host"
        } else {
            "player"
        }
    ));
    crate::seat::lobby::show(state).await;
    table::withheld_gate(engine, seat, true).await?;
    Ok(JoinStatus::Seated { seat: card })
}

pub(super) fn record_seated(state: &AppState, card: &SeatCard) {
    state.record_line(format!(
        "SEAT seated seat={} kind={}",
        card.seat,
        card.kind.key()
    ));
}

/// `GET PLAY_JOIN_STATUS`.
pub(super) async fn join_status(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    let result = async {
        let key = KeyHash::from_headers(&headers)?;
        let status = state.seats().open().await?.books().status(&key);
        // A seated answer is a delivery to that seat: held or revoked, it is withheld.
        if let JoinStatus::Seated { seat } = &status
            && let Ok(engine) = state.engine()
        {
            table::withheld_gate(engine, seat.seat, false).await?;
        }
        Ok::<_, SeatError>(status)
    }
    .await;
    reply(result)
}
